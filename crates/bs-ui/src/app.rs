//! @file `app.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `winit` desktop event loop wiring `WgpuRenderer`, `AccessKit`, and `PortablePtyPool`.
//!
//! @since 13/12/2026
//! @updated 13/12/2026

// ---------- IMPORTS
use std::sync::Arc;

use accesskit_winit::{
    Adapter as AccessKitAdapter, Event as AccessKitEvent, WindowEvent as AkWindowEvent,
};
use bs_core::{BackendDriver, BackendEvent, Clock, PortablePtyPool, PtySizeSpec, SystemClock};
use bs_intellisense::HistoryStore;
use bs_plugin::{PluginConfig, PluginHost};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use crate::a11y::A11yTreeBuilder;
use crate::error::UiError;
use crate::layout::compute_layout;
use crate::renderer::WgpuRenderer;
use crate::state::{CockpitAction, CockpitState};

// ---------- TYPES
/// Custom `winit` event loop message carrying `AccessKit` and PTY wake signals.
#[derive(Debug)]
pub enum AppUserEvent {
    /// Accessibility event emitted by `accesskit_winit`.
    AccessKit(AccessKitEvent),
    /// Non-blocking wakeup signal sent by a background PTY reader thread.
    BackendWake,
}

/// Active window, renderer, accessibility adapter, and PTY session bundle.
struct ActiveSession {
    window: Arc<Window>,
    renderer: WgpuRenderer,
    a11y_adapter: AccessKitAdapter,
    a11y_builder: A11yTreeBuilder,
}

/// Top-level `winit` application handler.
struct BeaudyApp {
    proxy: EventLoopProxy<AppUserEvent>,
    clock: Arc<dyn Clock>,
    state: CockpitState,
    pty_pool: PortablePtyPool,
    plugins: PluginHost,
    modifiers: ModifiersState,
    session: Option<ActiveSession>,
}

// ---------- METHODS
impl BeaudyApp {
    /// Creates application state before the OS window is realized.
    fn new(proxy: EventLoopProxy<AppUserEvent>) -> Result<Self, UiError> {
        let clock = Arc::new(SystemClock);
        let db_path = HistoryStore::default_db_path();
        let history = HistoryStore::open(&db_path)?;
        let state = CockpitState::with_history(clock.clone(), history)?;

        let mut plugins = PluginHost::new();
        if let Some(plugin_dir) =
            dirs::data_local_dir().map(|d| d.join("BeaudyShell").join("plugins"))
            && let Err(err) = plugins.load_dir(&plugin_dir, &PluginConfig::default())
        {
            tracing::warn!(error = %err, "failed to load plugins");
        }

        let wake_proxy = proxy.clone();
        let pty_pool = PortablePtyPool::with_wake_hook(
            PtySizeSpec::default(),
            Arc::new(move || {
                let _ = wake_proxy.send_event(AppUserEvent::BackendWake);
            }),
        );

        Ok(Self {
            proxy,
            clock,
            state,
            pty_pool,
            plugins,
            modifiers: ModifiersState::empty(),
            session: None,
        })
    }

    /// Processes all pending PTY backend output events and updates accessibility state.
    fn pump_backend_events(&mut self) {
        let mut received = false;
        while let Some(event) = self.pty_pool.try_recv_event() {
            match event {
                BackendEvent::Output { backend, events } => {
                    self.state.handle_terminal_events(&backend, &events);
                    received = true;
                }
                BackendEvent::Exited { backend, reason } => {
                    tracing::info!(
                        backend = %backend.stable_id(),
                        reason = %reason,
                        "backend exited"
                    );
                }
                // `BackendEvent::Ready` carries no cockpit state changes.
                _ => {}
            }
        }
        if received {
            self.sync_a11y_and_redraw();
        }
    }

    /// Synchronizes the `AccessKit` tree and requests a redraw.
    fn sync_a11y_and_redraw(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let size = session.window.inner_size();
        let w = u16::try_from(size.width).map_or(1280.0, f32::from);
        let h = u16::try_from(size.height).map_or(800.0, f32::from);
        let layout = compute_layout(&self.state, w, h);
        let now_ms = self.clock.now_unix_ms();

        let a11y_builder = &mut session.a11y_builder;
        let state = &self.state;
        session
            .a11y_adapter
            .update_if_active(|| a11y_builder.build_tree_update(state, &layout, now_ms));
        session.window.request_redraw();
    }

    /// Dispatches a command to `pty_pool`, surfacing spawn errors directly on the active block.
    fn dispatch_to_pty(&mut self, backend: &bs_core::BackendTarget, command: &str) {
        if let Err(err) = self.pty_pool.send_command(backend, command) {
            tracing::error!(error = %err, "failed to dispatch command");
            self.state.mark_active_block_error(&format!("{err}\n"));
        }
    }

    /// Handles a pressed keyboard event across cockpit shortcuts and prompt editing.
    fn handle_key_press(&mut self, logical_key: &Key, text: Option<&str>) {
        if self.state.alt_screen_active() {
            self.forward_raw_tui_key(logical_key, text);
            return;
        }

        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();

        match logical_key {
            Key::Named(NamedKey::ArrowUp) if ctrl => {
                self.state.apply(CockpitAction::FocusPrevBlock);
            }
            Key::Named(NamedKey::ArrowDown) if ctrl => {
                self.state.apply(CockpitAction::FocusNextBlock);
            }
            Key::Character(c) if ctrl && shift && c.eq_ignore_ascii_case("c") => {
                if let Some(clean) = self.state.copy_focused_stdout() {
                    push_system_clipboard(&clean);
                }
            }
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("p") => {
                self.state.apply(CockpitAction::TogglePinFocused);
            }
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("r") => {
                self.state.apply(CockpitAction::ToggleHistorySearch);
            }
            Key::Named(NamedKey::Enter) if ctrl => {
                if let Some(dispatch) = self.state.route_cross_backend() {
                    self.dispatch_to_pty(&dispatch.backend, &dispatch.command);
                }
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(dispatch) = self.state.submit_command() {
                    self.dispatch_to_pty(&dispatch.backend, &dispatch.command);
                }
            }
            Key::Named(NamedKey::Tab) => self.state.apply(CockpitAction::AcceptGhost),
            Key::Named(NamedKey::Escape) => self.state.apply(CockpitAction::DismissOverlay),
            Key::Named(NamedKey::Backspace) => self.state.apply(CockpitAction::Backspace),
            Key::Named(NamedKey::Delete) => self.state.apply(CockpitAction::Delete),
            Key::Named(NamedKey::ArrowLeft) => self.state.apply(CockpitAction::MoveLeft),
            Key::Named(NamedKey::ArrowRight) => self.state.apply(CockpitAction::MoveRight),
            Key::Named(NamedKey::Home) => self.state.apply(CockpitAction::MoveHome),
            Key::Named(NamedKey::End) => self.state.apply(CockpitAction::MoveEnd),
            _ if !ctrl => {
                if let Some(raw_text) = text {
                    for ch in raw_text.chars().filter(|c| !c.is_control()) {
                        self.state.apply(CockpitAction::InsertChar(ch));
                    }
                }
            }
            _ => {}
        }
        self.sync_a11y_and_redraw();
    }

    /// Forwards keystrokes directly to the active PTY when an alternate-screen TUI is running.
    fn forward_raw_tui_key(&mut self, logical_key: &Key, text: Option<&str>) {
        let bytes: Vec<u8> = match logical_key {
            Key::Named(NamedKey::Enter) => b"\r".to_vec(),
            Key::Named(NamedKey::Escape) => b"\x1b".to_vec(),
            Key::Named(NamedKey::Backspace) => b"\x7f".to_vec(),
            Key::Named(NamedKey::Tab) => b"\t".to_vec(),
            Key::Named(NamedKey::ArrowUp) => b"\x1b[A".to_vec(),
            Key::Named(NamedKey::ArrowDown) => b"\x1b[B".to_vec(),
            Key::Named(NamedKey::ArrowRight) => b"\x1b[C".to_vec(),
            Key::Named(NamedKey::ArrowLeft) => b"\x1b[D".to_vec(),
            _ => text.map_or_else(Vec::new, |s| s.as_bytes().to_vec()),
        };

        if !bytes.is_empty()
            && let Err(err) = self
                .pty_pool
                .send_raw_bytes(self.state.active_backend(), &bytes)
        {
            tracing::warn!(error = %err, "failed to forward raw TUI bytes");
        }
    }
}

// ---------- TRAIT IMPLEMENTATIONS
impl From<AccessKitEvent> for AppUserEvent {
    fn from(event: AccessKitEvent) -> Self {
        Self::AccessKit(event)
    }
}

impl ApplicationHandler<AppUserEvent> for BeaudyApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.session.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("BeaudyShell")
            .with_inner_size(LogicalSize::new(1280.0_f64, 800.0_f64))
            .with_visible(false);

        let Ok(window) = event_loop.create_window(attrs) else {
            tracing::error!("failed to create BeaudyShell window");
            event_loop.exit();
            return;
        };
        let window = Arc::new(window);
        let a11y_adapter =
            AccessKitAdapter::with_event_loop_proxy(event_loop, &window, self.proxy.clone());
        window.set_visible(true);

        match WgpuRenderer::new(window.clone()) {
            Ok(renderer) => {
                self.session = Some(ActiveSession {
                    window,
                    renderer,
                    a11y_adapter,
                    a11y_builder: A11yTreeBuilder::new(),
                });
                tracing::info!(
                    plugins = self.plugins.summaries().len(),
                    "BeaudyShell cockpit ready"
                );
            }
            Err(err) => {
                tracing::error!(error = %err, "failed to initialize wgpu renderer");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppUserEvent) {
        match event {
            AppUserEvent::AccessKit(ak_event) => {
                if let Some(session) = self.session.as_mut()
                    && let AkWindowEvent::InitialTreeRequested = ak_event.window_event
                {
                    let size = session.window.inner_size();
                    let w = u16::try_from(size.width).map_or(1280.0, f32::from);
                    let h = u16::try_from(size.height).map_or(800.0, f32::from);
                    let layout = compute_layout(&self.state, w, h);
                    let now_ms = self.clock.now_unix_ms();
                    let a11y_builder = &mut session.a11y_builder;
                    let state = &self.state;
                    session.a11y_adapter.update_if_active(|| {
                        a11y_builder.build_tree_update(state, &layout, now_ms)
                    });
                }
            }
            AppUserEvent::BackendWake => self.pump_backend_events(),
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        if let Some(session) = self.session.as_mut() {
            session.a11y_adapter.process_event(&session.window, &event);
        }

        match event {
            WindowEvent::CloseRequested => {
                self.pty_pool.shutdown();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(session) = self.session.as_mut() {
                    session.renderer.resize(size.width, size.height);
                }
                let cols = u16::try_from((size.width / 8).max(20)).unwrap_or(120);
                let rows = u16::try_from((size.height / 20).max(10)).unwrap_or(36);
                let _ = self.pty_pool.resize(PtySizeSpec { rows, cols });
                self.sync_a11y_and_redraw();
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::KeyboardInput { event: key_ev, .. }
                if key_ev.state == ElementState::Pressed =>
            {
                self.handle_key_press(&key_ev.logical_key, key_ev.text.as_deref());
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let delta_px = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y * 36.0,
                    MouseScrollDelta::PixelDelta(pos) => {
                        #[allow(clippy::cast_possible_truncation)]
                        {
                            -(pos.y as f32)
                        }
                    }
                };
                self.state.apply(CockpitAction::ScrollBy(delta_px));
                self.sync_a11y_and_redraw();
            }
            WindowEvent::RedrawRequested => {
                if let Some(session) = self.session.as_mut() {
                    let size = session.window.inner_size();
                    let w = u16::try_from(size.width).map_or(1280.0, f32::from);
                    let h = u16::try_from(size.height).map_or(800.0, f32::from);
                    let layout = compute_layout(&self.state, w, h);
                    if let Err(err) = session.renderer.render(&self.state, &layout) {
                        tracing::warn!(error = %err, "frame render failed");
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(ControlFlow::Wait);
        self.pump_backend_events();
    }
}

// ---------- FUNCTIONS
/// Launches the `BeaudyShell` desktop `winit` + `wgpu` + `AccessKit` event loop.
///
/// # Errors
/// Returns [`UiError::Window`] if the OS event loop cannot be created or executed.
pub fn run_desktop() -> Result<(), UiError> {
    let event_loop = EventLoop::<AppUserEvent>::with_user_event()
        .build()
        .map_err(|err| UiError::Window {
            reason: err.to_string(),
        })?;
    let proxy = event_loop.create_proxy();
    let mut app = BeaudyApp::new(proxy)?;
    event_loop.run_app(&mut app).map_err(|err| UiError::Window {
        reason: err.to_string(),
    })
}

/// Copies `text` to the system clipboard, logging any headless environment error cleanly.
fn push_system_clipboard(text: &str) {
    match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())) {
        Ok(()) => {}
        Err(err) => tracing::warn!(error = %err, "clipboard write unavailable"),
    }
}
