//! @file `app.rs`
//!
//! @version 0.4.2
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Frameless `winit` desktop loop wiring custom chrome, `WgpuRenderer`, `AccessKit`, and `PTY`.
//!
//! @since 13/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use accesskit_winit::{
    Adapter as AccessKitAdapter, Event as AccessKitEvent, WindowEvent as AkWindowEvent,
};
use bs_core::{
    BackendDriver, BackendEvent, Clock, PortablePtyPool, PtySizeSpec, SystemClock, wsl_to_windows,
};
use bs_intellisense::HistoryStore;
use bs_plugin::{BlockRenderInput, PluginConfig, PluginHost, PromptContext};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
#[cfg(target_os = "windows")]
use winit::platform::windows::{WindowAttributesExtWindows, WindowExtWindows};
use winit::window::{CursorIcon, Icon, ResizeDirection, Window, WindowId};

use crate::a11y::A11yTreeBuilder;
use crate::error::UiError;
use crate::input::{InputEnv, InputOutcome, handle_key_press, handle_left_click};
use crate::layout::{CockpitLayout, compute_layout};
use crate::renderer::WgpuRenderer;
use crate::state::{CockpitAction, CockpitState};

// ---------- CONSTANTS
/// Embedded `32x32` `RGBA` hardware emblem icon bytes (`32 * 32 * 4 = 4096`).
const WINDOW_ICON_RGBA: &[u8] = include_bytes!("../assets/icon_32x32.rgba");
const _: () = assert!(WINDOW_ICON_RGBA.len() == 32 * 32 * 4);

/// Logical edge thickness in pixels for frameless border resize hit-testing.
const RESIZE_EDGE_PX: f32 = 6.0;

// ---------- TYPES
/// Custom `winit` event loop message carrying `AccessKit` and `PTY` wake signals.
#[derive(Debug)]
pub enum AppUserEvent {
    /// Accessibility event emitted by `accesskit_winit`.
    AccessKit(AccessKitEvent),
    /// Non-blocking wakeup signal sent by a background `PTY` reader thread.
    BackendWake,
}

/// Active window, renderer, accessibility adapter, and `PTY` session bundle.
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
    cursor_logical: (f32, f32),
    last_titlebar_click: Option<Instant>,
    session: Option<ActiveSession>,
    last_key_press: Option<Instant>,
}

// ---------- METHODS
impl BeaudyApp {
    /// Creates application state before the OS window is realized.
    fn new(proxy: EventLoopProxy<AppUserEvent>) -> Result<Self, UiError> {
        let clock = Arc::new(SystemClock);
        let db_path = HistoryStore::default_db_path();
        let history = HistoryStore::open(&db_path)?;
        let mut state = CockpitState::with_history(clock.clone(), history)?;

        let mut plugins = PluginHost::new();
        if let Some(plugin_dir) =
            dirs::data_local_dir().map(|d| d.join("BeaudyShell").join("plugins"))
            && let Err(err) = plugins.load_dir(&plugin_dir, &PluginConfig::default())
        {
            tracing::warn!(error = %err, "failed to load plugins");
        }
        refresh_plugin_prompt(&mut plugins, &mut state);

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
            cursor_logical: (0.0, 0.0),
            last_titlebar_click: None,
            session: None,
            last_key_press: None,
        })
    }

    /// Computes logical viewport layout from physical window size and `scale_factor`.
    fn current_layout(&mut self) -> Option<CockpitLayout> {
        let session = self.session.as_ref()?;
        let size = session.window.inner_size();
        #[allow(clippy::cast_possible_truncation)]
        let scale = (session.window.scale_factor() as f32).clamp(0.5, 4.0);
        let w = u16::try_from(size.width).map_or(1280.0, f32::from) / scale;
        let h = u16::try_from(size.height).map_or(800.0, f32::from) / scale;
        let layout = compute_layout(&self.state, w, h);
        self.state.sync_scroll_bounds(layout.max_scroll_px);
        Some(layout)
    }

    /// Processes all pending `PTY` backend output events and updates accessibility/plugin state.
    fn pump_backend_events(&mut self) {
        let mut received = false;
        while let Some(event) = self.pty_pool.try_recv_event() {
            match event {
                BackendEvent::Output { backend, events } => {
                    self.state.handle_terminal_events(&backend, &events);
                    received = true;
                }
                BackendEvent::Exited { backend, reason } => {
                    tracing::info!(backend = %backend.stable_id(), reason = %reason, "backend exited");
                    self.state.handle_backend_exited(&backend, &reason);
                    received = true;
                }
                _ => {}
            }
        }
        if received {
            if let Some(finished) = self.state.take_last_finished_block() {
                if let Some(ann) = self.plugins.annotate_block(&BlockRenderInput {
                    command_text: finished.command_text,
                    backend: finished.backend.stable_id(),
                    exit_code: match finished.status {
                        bs_core::CommandStatus::Succeeded => 0,
                        bs_core::CommandStatus::Failed { exit_code } => exit_code,
                        _ => -1,
                    },
                    duration_ms: finished.duration_ms,
                }) {
                    self.state.set_block_annotation(finished.id, ann);
                }
                refresh_plugin_prompt(&mut self.plugins, &mut self.state);
            }
            self.sync_a11y_and_redraw();
        }
    }

    /// Synchronizes the `AccessKit` tree and requests a redraw.
    fn sync_a11y_and_redraw(&mut self) {
        let Some(layout) = self.current_layout() else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let now_ms = self.clock.now_unix_ms();
        let a11y_builder = &mut session.a11y_builder;
        let state = &self.state;
        session
            .a11y_adapter
            .update_if_active(|| a11y_builder.build_tree_update(state, &layout, now_ms));
        session.window.request_redraw();
    }

    /// Dispatches an [`InputOutcome`] to the `PTY` pool, clipboard, or window controls.
    fn apply_input_outcome(&mut self, event_loop: &ActiveEventLoop, outcome: InputOutcome) {
        match outcome {
            InputOutcome::None => {}
            InputOutcome::Dispatch(dispatch) => {
                let host_cwd = resolve_host_cwd(Path::new(&self.state.cwd_display()));
                self.pty_pool.set_spawn_cwd(host_cwd);
                if let Err(err) = self
                    .pty_pool
                    .send_command(&dispatch.backend, &dispatch.command)
                {
                    tracing::error!(error = %err, "failed to dispatch command");
                    self.state.mark_active_block_error(&format!("{err}\n"));
                }
            }
            InputOutcome::CopyClipboard(text) => push_system_clipboard(&text),
            InputOutcome::WindowMinimize => {
                if let Some(session) = self.session.as_ref() {
                    session.window.set_minimized(true);
                }
            }
            InputOutcome::WindowToggleMaximize => {
                if let Some(session) = self.session.as_ref() {
                    let next = !session.window.is_maximized();
                    session.window.set_maximized(next);
                }
            }
            InputOutcome::WindowClose => {
                self.pty_pool.shutdown();
                event_loop.exit();
            }
            InputOutcome::WindowDrag => self.handle_titlebar_drag(),
        }
    }

    /// Starts native window dragging or toggles maximize on a double-click.
    fn handle_titlebar_drag(&mut self) {
        let now = Instant::now();
        let is_double = self
            .last_titlebar_click
            .is_some_and(|prev| now.duration_since(prev) <= Duration::from_millis(400));

        if is_double {
            self.last_titlebar_click = None;
            if let Some(session) = self.session.as_ref() {
                session.window.set_maximized(!session.window.is_maximized());
            }
        } else {
            self.last_titlebar_click = Some(now);
            if let Some(session) = self.session.as_ref() {
                let _ = session.window.drag_window();
            }
        }
    }

    /// Resizes the `GPU` swapchain and active `PTY` cell grid.
    fn on_resized(&mut self, size: PhysicalSize<u32>) {
        if let Some(session) = self.session.as_mut() {
            let scale = session.window.scale_factor();
            session.renderer.resize(size.width, size.height, scale);
            #[allow(clippy::cast_possible_truncation)]
            let scale_f = (scale as f32).clamp(0.5, 4.0);
            let logical_w = u16::try_from(size.width).map_or(1280.0, f32::from) / scale_f;
            let logical_h = u16::try_from(size.height).map_or(800.0, f32::from) / scale_f;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let cols = (logical_w / 8.0).max(20.0) as u16;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let rows = (logical_h / 20.0).max(10.0) as u16;
            let _ = self.pty_pool.resize(PtySizeSpec { rows, cols });
        }
        self.sync_a11y_and_redraw();
    }

    /// Tracks logical cursor coordinates and updates frameless border resize cursors.
    fn on_cursor_moved(&mut self, position: PhysicalPosition<f64>) {
        if let Some(layout) = self.current_layout()
            && let Some(session) = self.session.as_ref()
        {
            #[allow(clippy::cast_possible_truncation)]
            let scale = (session.window.scale_factor() as f32).clamp(0.5, 4.0);
            #[allow(clippy::cast_possible_truncation)]
            let pos = (position.x as f32 / scale, position.y as f32 / scale);
            self.cursor_logical = pos;
            let cursor = resize_direction_at(pos, layout.viewport_size)
                .map_or(CursorIcon::Default, resize_cursor_icon);
            session.window.set_cursor(cursor);
            session.window.request_redraw();
        }
    }

    /// Handles left mouse clicks across frameless resize edges, chrome buttons, and blocks.
    fn on_left_mouse_down(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(layout) = self.current_layout() {
            if let Some(dir) = resize_direction_at(self.cursor_logical, layout.viewport_size)
                && let Some(session) = self.session.as_ref()
            {
                let _ = session.window.drag_resize_window(dir);
                return;
            }
            let outcome = handle_left_click(&mut self.state, &layout, self.cursor_logical);
            self.apply_input_outcome(event_loop, outcome);
            self.sync_a11y_and_redraw();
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
        let icon = load_window_icon();
        #[allow(unused_mut)]
        let mut attrs = Window::default_attributes()
            .with_title("BeaudyShell")
            .with_decorations(false)
            .with_inner_size(LogicalSize::new(1280.0_f64, 800.0_f64))
            .with_min_inner_size(LogicalSize::new(560.0_f64, 360.0_f64))
            .with_window_icon(icon.clone())
            .with_visible(false);
        #[cfg(target_os = "windows")]
        {
            attrs = attrs.with_taskbar_icon(icon.clone());
        }

        let Ok(window) = event_loop.create_window(attrs) else {
            tracing::error!("failed to create BeaudyShell window");
            event_loop.exit();
            return;
        };
        window.set_window_icon(icon.clone());
        #[cfg(target_os = "windows")]
        window.set_taskbar_icon(icon);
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
                if matches!(ak_event.window_event, AkWindowEvent::InitialTreeRequested) {
                    self.sync_a11y_and_redraw();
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
            WindowEvent::Resized(size) => self.on_resized(size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(session) = self.session.as_mut() {
                    let size = session.window.inner_size();
                    session
                        .renderer
                        .resize(size.width, size.height, scale_factor);
                }
                self.sync_a11y_and_redraw();
            }
            WindowEvent::ModifiersChanged(mods) => self.modifiers = mods.state(),
            WindowEvent::CursorMoved { position, .. } => self.on_cursor_moved(position),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => self.on_left_mouse_down(event_loop),
            WindowEvent::KeyboardInput { event: key_ev, .. }
                if key_ev.state == ElementState::Pressed =>
            {
                self.last_key_press = Some(Instant::now());
                let mut env = InputEnv {
                    state: &mut self.state,
                    pty_pool: &mut self.pty_pool,
                    modifiers: self.modifiers,
                };
                let outcome =
                    handle_key_press(&mut env, &key_ev.logical_key, key_ev.text.as_deref());
                self.apply_input_outcome(event_loop, outcome);
                self.sync_a11y_and_redraw();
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
                let hover = self.cursor_logical;
                if let Some(layout) = self.current_layout()
                    && let Some(session) = self.session.as_mut()
                    && let Err(err) = session.renderer.render(&self.state, &layout, hover)
                {
                    tracing::warn!(error = %err, "frame render failed");
                }
                if let Some(pressed_at) = self.last_key_press.take() {
                    #[allow(clippy::cast_possible_truncation)]
                    let latency_us = pressed_at.elapsed().as_micros() as u64;
                    tracing::debug!(latency_us, "keystroke-to-frame latency");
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

/// Decodes the embedded `32x32` `RGBA` window icon for the taskbar and alt-tab switcher.
fn load_window_icon() -> Option<Icon> {
    Icon::from_rgba(WINDOW_ICON_RGBA.to_vec(), 32, 32).ok()
}

/// Returns the frameless border [`ResizeDirection`] when the cursor sits near an edge.
fn resize_direction_at(pos: (f32, f32), viewport: (f32, f32)) -> Option<ResizeDirection> {
    let (px, py) = pos;
    let (w, h) = viewport;
    let left = px <= RESIZE_EDGE_PX;
    let right = px >= w - RESIZE_EDGE_PX;
    let top = py <= RESIZE_EDGE_PX;
    let bottom = py >= h - RESIZE_EDGE_PX;

    match (left, right, top, bottom) {
        (true, _, true, _) => Some(ResizeDirection::NorthWest),
        (_, true, true, _) => Some(ResizeDirection::NorthEast),
        (true, _, _, true) => Some(ResizeDirection::SouthWest),
        (_, true, _, true) => Some(ResizeDirection::SouthEast),
        (true, _, _, _) => Some(ResizeDirection::West),
        (_, true, _, _) => Some(ResizeDirection::East),
        (_, _, true, _) => Some(ResizeDirection::North),
        (_, _, _, true) => Some(ResizeDirection::South),
        _ => None,
    }
}

/// Maps a [`ResizeDirection`] to the corresponding OS resize cursor icon.
const fn resize_cursor_icon(dir: ResizeDirection) -> CursorIcon {
    match dir {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::NsResize,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::EwResize,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::NeswResize,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::NwseResize,
    }
}

/// Resolves a host-native directory path for lazily spawned child shells.
fn resolve_host_cwd(cwd: &Path) -> PathBuf {
    let raw = cwd.to_string_lossy();
    if cfg!(windows) && raw.starts_with('/') {
        PathBuf::from(wsl_to_windows(&raw))
    } else {
        cwd.to_path_buf()
    }
}

/// Refreshes custom prompt segments from loaded `Extism` plugins.
fn refresh_plugin_prompt(plugins: &mut PluginHost, state: &mut CockpitState) {
    let ctx = PromptContext {
        backend: state.active_backend().stable_id(),
        cwd: state.cwd_display(),
        git_branch: state.git_branch().map(ToString::to_string),
    };
    let segments = plugins.render_prompt_segments(&ctx);
    state.set_plugin_segments(segments);
}

/// Copies `text` to the system clipboard, logging any headless environment error cleanly.
fn push_system_clipboard(text: &str) {
    match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())) {
        Ok(()) => {}
        Err(err) => tracing::warn!(error = %err, "clipboard write unavailable"),
    }
}
