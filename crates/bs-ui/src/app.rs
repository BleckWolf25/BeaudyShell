//! @file `app.rs`
//!
//! @version 0.4.4
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Frameless `winit` desktop loop wiring custom chrome, clipboard paste, selection, and `PTY`.
//!
//! @since 13/12/2026
//! @updated 17/12/2026

// ---------- IMPORTS
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use accesskit_winit::{
    Adapter as AccessKitAdapter, Event as AccessKitEvent, WindowEvent as AkWindowEvent,
};
use bs_core::{
    BackendDriver, BackendEvent, Clock, MouseReportingMode, PortablePtyPool, PtySizeSpec,
    SystemClock, detect_wsl_distros, wsl_to_windows,
};
use bs_intellisense::{FlagCache, FlagEntry, HistoryStore};
use bs_plugin::{BlockRenderInput, PluginConfig, PluginHost, PromptContext};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
#[cfg(target_os = "windows")]
use winit::platform::windows::{WindowAttributesExtWindows, WindowExtWindows};
use winit::window::{CursorIcon, Icon, ResizeDirection, Window, WindowId};

use crate::a11y::A11yTreeBuilder;
use crate::config::BeaudyConfig;
use crate::error::UiError;
use crate::input::{
    InputEnv, InputOutcome, TUI_CELL_H, TUI_CELL_W, TuiMouseEvent, TuiPointer, forward_tui_mouse,
    handle_key_press, handle_left_click, tui_mouse_button_code,
};
use crate::layout::{CockpitLayout, compute_layout};
use crate::renderer::WgpuRenderer;
use crate::state::{CockpitAction, CockpitState, TextSelection};
use crate::theme::Typography;

// ---------- CONSTANTS
/// Embedded `32x32` `RGBA` hardware emblem icon bytes (`32 * 32 * 4 = 4096`).
const WINDOW_ICON_RGBA: &[u8] = include_bytes!("../assets/icon_32x32.rgba");
const _: () = assert!(WINDOW_ICON_RGBA.len() == 32 * 32 * 4);

/// Logical edge thickness in pixels for frameless border resize hit-testing.
const RESIZE_EDGE_PX: f32 = 6.0;

// ---------- TYPES
/// Custom `winit` event loop message carrying `AccessKit`, `PTY`, and help-scrape signals.
#[derive(Debug)]
pub enum AppUserEvent {
    /// Accessibility event emitted by `accesskit_winit`.
    AccessKit(AccessKitEvent),
    /// Non-blocking wakeup signal sent by a background `PTY` reader thread.
    BackendWake,
    /// Result of an asynchronous `<command> --help` scrape finished off-thread.
    HelpScraped {
        /// Command name that was scraped.
        command: String,
        /// Parsed flag entries (empty when the scrape produced nothing usable).
        entries: Vec<FlagEntry>,
    },
    /// Distribution names reported by the background `wsl.exe --list` probe.
    WslDistrosDetected(Vec<String>),
}

/// Active window, renderer, accessibility adapter, and `PTY` session bundle.
struct ActiveSession {
    window: Arc<Window>,
    renderer: WgpuRenderer,
    a11y_adapter: AccessKitAdapter,
    a11y_builder: A11yTreeBuilder,
}

/// A background cockpit tab: an independent block stream plus its own `PTY` pool.
struct BackgroundTab {
    state: CockpitState,
    pool: PortablePtyPool,
}

/// Top-level `winit` application handler.
struct BeaudyApp {
    proxy: EventLoopProxy<AppUserEvent>,
    clock: Arc<dyn Clock>,
    /// State of the focused tab. Background tabs live in [`Self::tabs`].
    state: CockpitState,
    /// `PTY` pool of the focused tab. Background pools live in [`Self::tabs`].
    pty_pool: PortablePtyPool,
    /// Inactive tabs indexed by strip slot; the focused slot holds `None`.
    tabs: Vec<Option<BackgroundTab>>,
    /// Strip slot whose state and pool are currently mirrored into the fields above.
    active_slot: usize,
    config: BeaudyConfig,
    /// `WSL` distributions found on the host plus the configured extras.
    wsl_distros: Vec<String>,
    history_path: PathBuf,
    plugins: PluginHost,
    preferred_font_family: Option<String>,
    modifiers: ModifiersState,
    cursor_logical: (f32, f32),
    mouse_dragging: bool,
    /// `X11` button code currently held inside a mouse-reporting `TUI`, if any.
    tui_pointer_down: Option<u8>,
    last_titlebar_click: Option<Instant>,
    session: Option<ActiveSession>,
    last_key_press: Option<Instant>,
}

// ---------- METHODS
impl BeaudyApp {
    /// Creates application state before the OS window is realized.
    fn new(proxy: EventLoopProxy<AppUserEvent>) -> Result<Self, UiError> {
        let clock = Arc::new(SystemClock);
        let history_path = HistoryStore::default_db_path();
        let history = HistoryStore::open(&history_path)?;
        let mut state = CockpitState::with_history(clock.clone(), history)?;

        let config = BeaudyConfig::load_or_default();
        let wsl_distros = config.wsl_distros.clone();
        apply_config(&config, &wsl_distros, &mut state);

        let mut plugins = PluginHost::new();
        if let Some(plugin_dir) =
            dirs::data_local_dir().map(|d| d.join("BeaudyShell").join("plugins"))
            && let Err(err) = plugins.load_dir(&plugin_dir, &PluginConfig::default())
        {
            tracing::warn!(error = %err, "failed to load plugins");
        }
        refresh_plugin_prompt(&mut plugins, &mut state);

        // Probing `wsl.exe` can take a few hundred milliseconds, so run it off-thread
        // and fold the result into the picker once it lands.
        let detect_proxy = proxy.clone();
        let spawned = std::thread::Builder::new()
            .name(String::from("bs-wsl-detect"))
            .spawn(move || {
                let _ =
                    detect_proxy.send_event(AppUserEvent::WslDistrosDetected(detect_wsl_distros()));
            });
        if let Err(err) = spawned {
            tracing::warn!(error = %err, "failed to spawn WSL distro detection");
        }

        let pty_pool = new_pty_pool(proxy.clone());
        let preferred_font_family = config.font_family.clone();

        Ok(Self {
            proxy,
            clock,
            state,
            pty_pool,
            tabs: vec![None],
            active_slot: 0,
            config,
            wsl_distros,
            history_path,
            plugins,
            preferred_font_family,
            modifiers: ModifiersState::empty(),
            cursor_logical: (0.0, 0.0),
            mouse_dragging: false,
            tui_pointer_down: None,
            last_titlebar_click: None,
            session: None,
            last_key_press: None,
        })
    }

    /// Builds a freshly configured cockpit state for a newly opened tab.
    fn build_tab_state(&self) -> Result<CockpitState, UiError> {
        let history = HistoryStore::open(&self.history_path)?;
        let mut state = CockpitState::with_history(self.clock.clone(), history)?;
        apply_config(&self.config, &self.wsl_distros, &mut state);
        Ok(state)
    }

    /// Opens a new cockpit tab with its own block stream and `PTY` pool.
    fn open_tab(&mut self) {
        let state = match self.build_tab_state() {
            Ok(state) => state,
            Err(err) => {
                tracing::warn!(error = %err, "failed to open a new tab");
                return;
            }
        };
        let mut incoming = BackgroundTab {
            state,
            pool: new_pty_pool(self.proxy.clone()),
        };

        let mut titles = self.state.tab_titles().to_vec();
        let parked_slot = self.active_slot;
        let new_label = incoming.state.tab_titles().first().cloned();
        std::mem::swap(&mut self.state, &mut incoming.state);
        std::mem::swap(&mut self.pty_pool, &mut incoming.pool);

        let new_slot = self.tabs.len();
        titles.push(new_label.unwrap_or_else(|| String::from("Tab")));
        self.tabs[parked_slot] = Some(incoming);
        self.tabs.push(None);
        self.active_slot = new_slot;

        let active = self.active_slot;
        self.state.set_tabs(titles, active);
        self.adopt_active_tab();
    }

    /// Closes the focused tab, keeping at least one tab alive.
    fn close_tab(&mut self) {
        self.close_tab_at(self.active_slot);
    }

    /// Closes the tab at strip slot `closing`, keeping at least one tab alive.
    ///
    /// The focused tab keeps its state outside [`Self::tabs`], so closing it first
    /// swaps a neighbour into focus; a background tab is dropped in place. The slot
    /// is removed only after that swap succeeded, which keeps [`Self::active_slot`],
    /// the slot vector, and the title list moving together.
    fn close_tab_at(&mut self, closing: usize) {
        if self.tabs.len() < 2 || closing >= self.tabs.len() {
            return;
        }
        if closing == self.active_slot {
            let fallback = usize::from(closing == 0);
            self.switch_tab(fallback);
            if self.active_slot == closing {
                // The neighbour refused focus, so the live state still sits in this
                // slot; removing it now would leave the strip pointing at a ghost.
                return;
            }
        }
        if self.tabs[closing].is_none() {
            // Only the focused slot is empty, and focus has moved away above, so an
            // empty slot here means the strip already drifted. Bail out rather than
            // removing a title for a tab that is still alive.
            return;
        }

        let mut titles = self.state.tab_titles().to_vec();
        if closing < titles.len() {
            titles.remove(closing);
        }
        if let Some(mut removed) = self.tabs.remove(closing) {
            removed.pool.shutdown();
        }
        if self.active_slot > closing {
            self.active_slot -= 1;
        }

        let active = self.active_slot;
        self.state.set_tabs(titles, active);
        self.adopt_active_tab();
    }

    /// Moves focus to the inactive tab parked at `index`.
    fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active_slot {
            return;
        }
        let Some(mut incoming) = self.tabs[index].take() else {
            return;
        };

        let titles = self.state.tab_titles().to_vec();
        let parked_slot = self.active_slot;
        std::mem::swap(&mut self.state, &mut incoming.state);
        std::mem::swap(&mut self.pty_pool, &mut incoming.pool);

        self.tabs[parked_slot] = Some(incoming);
        self.active_slot = index;
        self.state.set_tabs(titles, index);
        self.adopt_active_tab();
    }

    /// Moves focus one slot forward (wrapping) or backward through the strip.
    fn cycle_tab(&mut self, forward: bool) {
        let len = self.tabs.len();
        if len < 2 {
            return;
        }
        let current = self.active_slot;
        let next = if forward {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        self.switch_tab(next);
    }

    /// Sizes the freshly focused tab to the live window grid after a switch.
    fn adopt_active_tab(&mut self) {
        if self.session.is_some() {
            let (cols, rows) = self.tui_grid();
            let _ = self.pty_pool.resize(PtySizeSpec { rows, cols });
        }
    }

    /// Shuts down every tab's `PTY` pool during application exit.
    fn shutdown_all_tabs(&mut self) {
        self.pty_pool.shutdown();
        for tab in self.tabs.iter_mut().flatten() {
            tab.pool.shutdown();
        }
    }

    /// Folds host-detected `WSL` distributions into every open tab's backend picker.
    fn apply_detected_wsl(&mut self, detected: Vec<String>) {
        let distros = self.config.merged_wsl_distros(detected);
        tracing::debug!(
            distros = distros.len(),
            "wsl distro auto-detection complete"
        );
        self.wsl_distros = distros;
        let distros = self.wsl_distros.clone();
        self.state.set_wsl_distros(distros.clone());
        for tab in self.tabs.iter_mut().flatten() {
            tab.state.set_wsl_distros(distros.clone());
        }
        self.sync_a11y_and_redraw();
    }

    /// Drains parked `PTY` pools so background tabs keep reducing their own output.
    fn pump_background_tabs(&mut self) -> bool {
        let mut received = false;
        for tab in self.tabs.iter_mut().flatten() {
            while let Some(event) = tab.pool.try_recv_event() {
                match event {
                    BackendEvent::Output { backend, events } => {
                        tab.state.handle_terminal_events(&backend, &events);
                        received = true;
                    }
                    BackendEvent::Exited { backend, reason } => {
                        tracing::info!(
                            backend = %backend.stable_id(),
                            reason = %reason,
                            "background backend exited"
                        );
                        tab.state.handle_backend_exited(&backend, &reason);
                        received = true;
                    }
                    _ => {}
                }
            }
        }
        received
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

    /// Spawns background `<command> --help` scrapes queued by [`CockpitState`].
    fn pump_help_scrapes(&mut self) {
        for command in self.state.take_pending_help_scrapes() {
            let proxy = self.proxy.clone();
            let scrape_command = command.clone();
            let spawned = std::thread::Builder::new()
                .name(String::from("bs-help-scrape"))
                .spawn(move || {
                    let mut cache = FlagCache::new();
                    let _count = cache.scrape_help(&scrape_command);
                    let entries = cache.lookup(&scrape_command, "", usize::MAX);
                    let _ = proxy.send_event(AppUserEvent::HelpScraped {
                        command: scrape_command,
                        entries,
                    });
                });
            if let Err(err) = spawned {
                tracing::warn!(error = %err, command = %command, "failed to spawn help scrape");
                self.state.abandon_help_scrape(&command);
            }
        }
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
        // Parked tabs keep their own pools running, so drain those too before painting.
        received |= self.pump_background_tabs();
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

    /// Dispatches an [`InputOutcome`] to the `PTY` pool, clipboard, selection, or window controls.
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
            InputOutcome::PasteRequested => self.paste_from_clipboard(),
            InputOutcome::BeginPromptSelect((px, _)) => self.start_prompt_select(px),
            InputOutcome::BeginBlockSelect { block_index, pos } => {
                self.start_block_select(block_index, pos);
            }
            InputOutcome::TuiMousePress => {
                let pos = self.cursor_logical;
                let grid = self.tui_grid();
                if forward_tui_mouse(
                    &self.state,
                    &mut self.pty_pool,
                    TuiMouseEvent::Press(0),
                    TuiPointer { pos, grid },
                ) {
                    self.tui_pointer_down = Some(0);
                }
            }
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
                self.shutdown_all_tabs();
                event_loop.exit();
            }
            InputOutcome::WindowDrag => self.handle_titlebar_drag(),
            InputOutcome::SwitchTab(slot) => self.switch_tab(slot),
            InputOutcome::NewTab => self.open_tab(),
            InputOutcome::CloseTab => self.close_tab(),
            InputOutcome::CloseTabAt(slot) => self.close_tab_at(slot),
            InputOutcome::CycleTab { forward } => self.cycle_tab(forward),
        }
    }

    /// Routes a pressed key through the input layer and applies the resulting outcome.
    fn on_key_pressed(&mut self, event_loop: &ActiveEventLoop, key_ev: &KeyEvent) {
        self.last_key_press = Some(Instant::now());
        let mut env = InputEnv {
            state: &mut self.state,
            pty_pool: &mut self.pty_pool,
            modifiers: self.modifiers,
        };
        let outcome = handle_key_press(&mut env, &key_ev.logical_key, key_ev.text.as_deref());
        self.apply_input_outcome(event_loop, outcome);
        self.sync_a11y_and_redraw();
    }

    /// Pastes clipboard text into the prompt or forwards raw bytes to an active `TUI`.
    fn paste_from_clipboard(&mut self) {
        let Some(text) = pull_system_clipboard() else {
            return;
        };
        if self.state.alt_screen_active() || self.state.is_running() {
            let _ = self
                .pty_pool
                .send_raw_bytes(self.state.active_backend(), text.as_bytes());
        } else {
            self.state.insert_str(&text);
        }
    }

    /// Starts prompt drag-selection at logical horizontal coordinate `px`.
    fn start_prompt_select(&mut self, px: f32) {
        let Some(layout) = self.current_layout() else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let byte_idx = session
            .renderer
            .hit_test_prompt(&self.state, &layout.prompt, px);
        self.state.begin_prompt_selection(byte_idx);
        self.mouse_dragging = true;
    }

    /// Starts output drag-selection inside `block_index` at logical `(px, py)`.
    fn start_block_select(&mut self, block_index: usize, pos: (f32, f32)) {
        let Some(layout) = self.current_layout() else {
            return;
        };
        let Some(block_layout) = layout
            .blocks
            .iter()
            .chain(layout.pinned_blocks.iter())
            .find(|b| b.block_index == block_index)
            .copied()
        else {
            return;
        };
        let Some(block) = self.state.blocks().get(block_index) else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Some(byte_idx) = session
            .renderer
            .hit_test_block_output(block, &block_layout, pos)
        {
            self.state.begin_block_selection(block_index, byte_idx);
            self.mouse_dragging = true;
        }
    }

    /// Extends the active prompt or block drag selection during pointer movement.
    fn update_drag_selection(&mut self, layout: &CockpitLayout, pos: (f32, f32)) {
        let Some(sel) = self.state.selection() else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match sel {
            TextSelection::Prompt { .. } => {
                let byte_idx = session
                    .renderer
                    .hit_test_prompt(&self.state, &layout.prompt, pos.0);
                self.state.update_selection_focus(byte_idx);
            }
            TextSelection::BlockOutput { block_index, .. } => {
                let Some(block_layout) = layout
                    .blocks
                    .iter()
                    .chain(layout.pinned_blocks.iter())
                    .find(|b| b.block_index == block_index)
                    .copied()
                else {
                    return;
                };
                if let Some(block) = self.state.blocks().get(block_index)
                    && let Some(byte_idx) =
                        session
                            .renderer
                            .hit_test_block_output(block, &block_layout, pos)
                {
                    self.state.update_selection_focus(byte_idx);
                }
            }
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
            // Parked tabs keep running against the same window, so keep their grids in step.
            for tab in self.tabs.iter_mut().flatten() {
                let _ = tab.pool.resize(PtySizeSpec { rows, cols });
            }
        }
        self.sync_a11y_and_redraw();
    }

    /// Returns the active `PTY` cell grid `(cols, rows)` using the same math as [`Self::on_resized`].
    fn tui_grid(&self) -> (u16, u16) {
        let Some(session) = self.session.as_ref() else {
            return (20, 10);
        };
        let scale = session.window.scale_factor();
        let size = session.window.inner_size();
        #[allow(clippy::cast_possible_truncation)]
        let scale_f = (scale as f32).clamp(0.5, 4.0);
        let logical_w = u16::try_from(size.width).map_or(1280.0, f32::from) / scale_f;
        let logical_h = u16::try_from(size.height).map_or(800.0, f32::from) / scale_f;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let cols = (logical_w / TUI_CELL_W).max(20.0) as u16;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rows = (logical_h / TUI_CELL_H).max(10.0) as u16;
        (cols, rows)
    }

    /// Tracks logical cursor coordinates, updates drag selection, and sets cursor icon.
    fn on_cursor_moved(&mut self, position: PhysicalPosition<f64>) {
        let Some(layout) = self.current_layout() else {
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        #[allow(clippy::cast_possible_truncation)]
        let scale = (session.window.scale_factor() as f32).clamp(0.5, 4.0);
        #[allow(clippy::cast_possible_truncation)]
        let pos = (position.x as f32 / scale, position.y as f32 / scale);
        self.cursor_logical = pos;

        let cursor = cursor_icon_for_pos(pos, &layout);
        session.window.set_cursor(cursor);

        // A mouse-reporting `TUI` consumes pointer motion (and drags) instead of cockpit selection.
        if self.state.alt_screen_active()
            && self.state.mouse_reporting().mode != MouseReportingMode::Disabled
        {
            let grid = self.tui_grid();
            if forward_tui_mouse(
                &self.state,
                &mut self.pty_pool,
                TuiMouseEvent::Motion(self.tui_pointer_down),
                TuiPointer { pos, grid },
            ) {
                if let Some(s) = self.session.as_ref() {
                    s.window.request_redraw();
                }
                return;
            }
        }

        if self.mouse_dragging {
            self.update_drag_selection(&layout, pos);
        }
        if let Some(s) = self.session.as_ref() {
            s.window.request_redraw();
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

    /// Forwards a middle/right button press to a mouse-reporting `TUI`.
    fn on_tui_aux_mouse_down(&mut self, button: MouseButton) {
        // Middle-clicking a tab chip closes it, the convention every tab strip follows.
        if button == MouseButton::Middle
            && let Some(slot) = self.tab_slot_at(self.cursor_logical)
        {
            self.close_tab_at(slot);
            self.sync_a11y_and_redraw();
            return;
        }
        let Some(code) = tui_mouse_button_code(button) else {
            return;
        };
        let pos = self.cursor_logical;
        let grid = self.tui_grid();
        if forward_tui_mouse(
            &self.state,
            &mut self.pty_pool,
            TuiMouseEvent::Press(code),
            TuiPointer { pos, grid },
        ) {
            self.tui_pointer_down = Some(code);
        }
    }

    /// Returns the strip slot of the tab under `pos`, or `None` outside the strip.
    fn tab_slot_at(&mut self, pos: (f32, f32)) -> Option<usize> {
        let layout = self.current_layout()?;
        let (px, py) = pos;
        layout
            .top_bar
            .tab_strip
            .tabs
            .iter()
            .find(|(_, rect)| rect.contains(px, py))
            .map(|(slot, _)| *slot)
    }

    /// Forwards a middle/right button release to a mouse-reporting `TUI`.
    fn on_tui_aux_mouse_up(&mut self, button: MouseButton) {
        let Some(code) = tui_mouse_button_code(button) else {
            return;
        };
        if self.tui_pointer_down == Some(code) {
            self.tui_pointer_down = None;
            let pos = self.cursor_logical;
            let grid = self.tui_grid();
            let _ = forward_tui_mouse(
                &self.state,
                &mut self.pty_pool,
                TuiMouseEvent::Release(code),
                TuiPointer { pos, grid },
            );
        }
    }

    /// Forwards wheel scrolling to a mouse-reporting `TUI`; returns `true` when consumed.
    fn forward_tui_wheel(&mut self, delta: MouseScrollDelta) -> bool {
        if !self.state.alt_screen_active()
            || self.state.mouse_reporting().mode == MouseReportingMode::Disabled
        {
            return false;
        }
        let up = match delta {
            MouseScrollDelta::LineDelta(_, y) => y > 0.0,
            MouseScrollDelta::PixelDelta(pos) => pos.y > 0.0,
        };
        let pos = self.cursor_logical;
        let grid = self.tui_grid();
        forward_tui_mouse(
            &self.state,
            &mut self.pty_pool,
            TuiMouseEvent::Wheel(up),
            TuiPointer { pos, grid },
        )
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

        match WgpuRenderer::new(window.clone(), self.preferred_font_family.as_deref()) {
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
            AppUserEvent::HelpScraped { command, entries } => {
                self.state.apply_help_scrape_result(&command, entries);
                self.sync_a11y_and_redraw();
            }
            AppUserEvent::WslDistrosDetected(detected) => self.apply_detected_wsl(detected),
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
                self.shutdown_all_tabs();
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
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(code) = self.tui_pointer_down.take() {
                    let pos = self.cursor_logical;
                    let grid = self.tui_grid();
                    let _ = forward_tui_mouse(
                        &self.state,
                        &mut self.pty_pool,
                        TuiMouseEvent::Release(code),
                        TuiPointer { pos, grid },
                    );
                }
                self.mouse_dragging = false;
                self.state.collapse_empty_selection();
                self.sync_a11y_and_redraw();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } if button != MouseButton::Left => self.on_tui_aux_mouse_down(button),
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button,
                ..
            } if button != MouseButton::Left => self.on_tui_aux_mouse_up(button),
            WindowEvent::KeyboardInput { event: key_ev, .. }
                if key_ev.state == ElementState::Pressed =>
            {
                self.on_key_pressed(event_loop, &key_ev);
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
                if self.forward_tui_wheel(delta) {
                    self.sync_a11y_and_redraw();
                    return;
                }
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
        self.pump_help_scrapes();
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

/// Builds a `PTY` pool whose reader threads wake the shared `winit` event loop.
fn new_pty_pool(proxy: EventLoopProxy<AppUserEvent>) -> PortablePtyPool {
    PortablePtyPool::with_wake_hook(
        PtySizeSpec::default(),
        Arc::new(move || {
            let _ = proxy.send_event(AppUserEvent::BackendWake);
        }),
    )
}

/// Applies persisted [`BeaudyConfig`] preferences to a freshly built cockpit state.
fn apply_config(config: &BeaudyConfig, wsl_distros: &[String], state: &mut CockpitState) {
    state.set_typography(
        config
            .font_size
            .map_or(Typography::DEFAULT, Typography::from_base_font_size),
    );
    state.set_wsl_distros(wsl_distros.to_vec());
    if let Some(backend) = config.default_backend.clone() {
        state.set_backend(backend);
    }
}

/// Selects resize, I-beam text, or default cursor icon for pointer position `pos`.
fn cursor_icon_for_pos(pos: (f32, f32), layout: &CockpitLayout) -> CursorIcon {
    if let Some(dir) = resize_direction_at(pos, layout.viewport_size) {
        return resize_cursor_icon(dir);
    }
    let (px, py) = pos;
    if layout.prompt.input_rect.contains(px, py) {
        return CursorIcon::Text;
    }
    let over_block_body = layout
        .blocks
        .iter()
        .chain(layout.pinned_blocks.iter())
        .any(|b| b.body_rect.contains(px, py));
    if over_block_body {
        CursorIcon::Text
    } else {
        CursorIcon::Default
    }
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

/// Reads plain text from the system clipboard, logging any headless environment error cleanly.
fn pull_system_clipboard() -> Option<String> {
    match arboard::Clipboard::new().and_then(|mut cb| cb.get_text()) {
        Ok(text) => Some(text),
        Err(err) => {
            tracing::warn!(error = %err, "clipboard read unavailable");
            None
        }
    }
}
