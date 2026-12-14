//! @file `input.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Keyboard shortcut routing, `TUI` byte forwarding, custom titlebar, and hit-testing.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use bs_core::{BackendDriver, BackendTarget, PortablePtyPool};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::layout::CockpitLayout;
use crate::state::{CockpitAction, CockpitState, PendingDispatch};

// ---------- TYPES
/// Outcome emitted by keyboard or mouse input handling for the app loop.
pub enum InputOutcome {
    /// No backend or window action needed.
    None,
    /// Dispatch a wrapped command to the target backend.
    Dispatch(PendingDispatch),
    /// Copy clean text to the OS clipboard.
    CopyClipboard(String),
    /// Begin dragging the frameless window from the custom titlebar.
    WindowDrag,
    /// Minimize the application window.
    WindowMinimize,
    /// Toggle maximized/restored window state.
    WindowToggleMaximize,
    /// Gracefully shut down backends and close the window.
    WindowClose,
}

/// Borrowed state passed into keyboard and pointer handlers.
pub struct InputEnv<'a> {
    /// Mutable cockpit state machine.
    pub state: &'a mut CockpitState,
    /// Active `PTY` pool for raw `TUI` forwarding and `SIGINT` interrupts.
    pub pty_pool: &'a mut PortablePtyPool,
    /// Current keyboard modifier flags.
    pub modifiers: ModifiersState,
}

// ---------- FUNCTIONS
/// Handles a pressed keyboard event across `TUI` pass-through, shortcuts, and prompt editing.
pub fn handle_key_press(
    env: &mut InputEnv<'_>,
    logical_key: &Key,
    text: Option<&str>,
) -> InputOutcome {
    if env.state.alt_screen_active() {
        forward_raw_tui_key(env.state, env.pty_pool, logical_key, text);
        return InputOutcome::None;
    }

    if env.modifiers.control_key() {
        return handle_ctrl_shortcut(env, logical_key, env.modifiers.shift_key());
    }

    match logical_key {
        Key::Named(NamedKey::Enter) => {
            if env.state.history_search_open() {
                env.state.apply(CockpitAction::ApplySearchSelection);
                InputOutcome::None
            } else if let Some(dispatch) = env.state.submit_command() {
                InputOutcome::Dispatch(dispatch)
            } else {
                InputOutcome::None
            }
        }
        Key::Named(NamedKey::ArrowUp) => {
            if env.state.history_search_open() {
                env.state.apply(CockpitAction::MoveSearchSelection(-1));
            } else {
                env.state.apply(CockpitAction::HistoryPrev);
            }
            InputOutcome::None
        }
        Key::Named(NamedKey::ArrowDown) => {
            if env.state.history_search_open() {
                env.state.apply(CockpitAction::MoveSearchSelection(1));
            } else {
                env.state.apply(CockpitAction::HistoryNext);
            }
            InputOutcome::None
        }
        Key::Named(NamedKey::PageUp) => {
            env.state.apply(CockpitAction::ScrollBy(-240.0));
            InputOutcome::None
        }
        Key::Named(NamedKey::PageDown) => {
            env.state.apply(CockpitAction::ScrollBy(240.0));
            InputOutcome::None
        }
        Key::Named(NamedKey::Tab) => {
            env.state.apply(CockpitAction::AcceptGhost);
            InputOutcome::None
        }
        Key::Named(NamedKey::Escape) => {
            env.state.apply(CockpitAction::DismissOverlay);
            InputOutcome::None
        }
        Key::Named(NamedKey::Backspace) => {
            env.state.apply(CockpitAction::Backspace);
            InputOutcome::None
        }
        Key::Named(NamedKey::Delete) => {
            env.state.apply(CockpitAction::Delete);
            InputOutcome::None
        }
        Key::Named(NamedKey::ArrowLeft) => {
            env.state.apply(CockpitAction::MoveLeft);
            InputOutcome::None
        }
        Key::Named(NamedKey::ArrowRight) => {
            env.state.apply(CockpitAction::MoveRight);
            InputOutcome::None
        }
        Key::Named(NamedKey::Home) => {
            env.state.apply(CockpitAction::MoveHome);
            InputOutcome::None
        }
        Key::Named(NamedKey::End) => {
            env.state.apply(CockpitAction::MoveEnd);
            InputOutcome::None
        }
        _ => {
            if let Some(raw_text) = text {
                for ch in raw_text.chars().filter(|c| !c.is_control()) {
                    env.state.apply(CockpitAction::InsertChar(ch));
                }
            }
            InputOutcome::None
        }
    }
}

/// Handles left mouse clicks against custom window controls, pills, block cards, and search rows.
pub fn handle_left_click(
    state: &mut CockpitState,
    layout: &CockpitLayout,
    pos: (f32, f32),
) -> InputOutcome {
    let (px, py) = pos;

    if layout.top_bar.close_btn_rect.contains(px, py) {
        return InputOutcome::WindowClose;
    }
    if layout.top_bar.max_btn_rect.contains(px, py) {
        return InputOutcome::WindowToggleMaximize;
    }
    if layout.top_bar.min_btn_rect.contains(px, py) {
        return InputOutcome::WindowMinimize;
    }

    for (backend, pill_rect) in &layout.top_bar.backend_pills {
        if pill_rect.contains(px, py) {
            state.set_backend(backend.clone());
            return InputOutcome::None;
        }
    }

    if layout.top_bar.bar_rect.contains(px, py) {
        return InputOutcome::WindowDrag;
    }

    if state.history_search_open() {
        for (idx, row_rect) in layout.prompt.history_item_rects.iter().enumerate() {
            if row_rect.contains(px, py) {
                state.select_search_at(idx);
                return InputOutcome::None;
            }
        }
    }

    if let Some(pill_rect) = layout.prompt.routing_pill_rect
        && pill_rect.contains(px, py)
        && let Some(dispatch) = state.route_cross_backend()
    {
        return InputOutcome::Dispatch(dispatch);
    }

    for block_layout in layout.blocks.iter().chain(layout.pinned_blocks.iter()) {
        if block_layout.copy_btn_rect.contains(px, py) {
            state.select_block(block_layout.block_index);
            if let Some(clean) = state.copy_block_stdout(block_layout.block_index) {
                return InputOutcome::CopyClipboard(clean);
            }
            return InputOutcome::None;
        }
        if block_layout.pin_btn_rect.contains(px, py) {
            state.select_block(block_layout.block_index);
            state.toggle_pin_block(block_layout.block_index);
            return InputOutcome::None;
        }
        if let Some(expand_rect) = block_layout.expand_btn_rect
            && expand_rect.contains(px, py)
        {
            state.select_block(block_layout.block_index);
            state.toggle_expand_block(block_layout.block_index);
            return InputOutcome::None;
        }
        if block_layout.card_rect.contains(px, py) {
            state.select_block(block_layout.block_index);
            return InputOutcome::None;
        }
    }

    InputOutcome::None
}

/// Processes `Ctrl+...` shortcuts and prompt editing chords.
fn handle_ctrl_shortcut(env: &mut InputEnv<'_>, logical_key: &Key, shift: bool) -> InputOutcome {
    match logical_key {
        Key::Named(NamedKey::ArrowUp) => env.state.apply(CockpitAction::FocusPrevBlock),
        Key::Named(NamedKey::ArrowDown) => env.state.apply(CockpitAction::FocusNextBlock),
        Key::Named(NamedKey::ArrowLeft) => env.state.apply(CockpitAction::MoveWordLeft),
        Key::Named(NamedKey::ArrowRight) => env.state.apply(CockpitAction::MoveWordRight),
        Key::Named(NamedKey::Backspace) => env.state.apply(CockpitAction::DeleteWordBack),
        Key::Named(NamedKey::Enter) => {
            if let Some(dispatch) = env.state.route_cross_backend() {
                return InputOutcome::Dispatch(dispatch);
            }
        }
        Key::Character(c) if shift && c.eq_ignore_ascii_case("c") => {
            if let Some(clean) = env.state.copy_focused_stdout() {
                return InputOutcome::CopyClipboard(clean);
            }
        }
        Key::Character(c) if c.eq_ignore_ascii_case("c") => {
            if env.state.is_running() {
                if let Err(err) = env.pty_pool.interrupt(env.state.active_backend()) {
                    tracing::warn!(error = %err, "failed to send SIGINT to backend");
                }
            } else {
                env.state.apply(CockpitAction::ClearPrompt);
            }
        }
        Key::Character(c) if c.eq_ignore_ascii_case("d") && env.state.is_running() => {
            let _ = env
                .pty_pool
                .send_raw_bytes(env.state.active_backend(), &[0x04]);
        }
        Key::Character(c) if c.eq_ignore_ascii_case("p") => {
            env.state.apply(CockpitAction::TogglePinFocused);
        }
        Key::Character(c) if c.eq_ignore_ascii_case("e") => {
            env.state.apply(CockpitAction::ToggleExpandFocused);
        }
        Key::Character(c) if c.eq_ignore_ascii_case("r") => {
            env.state.apply(CockpitAction::ToggleHistorySearch);
        }
        Key::Character(c) if c.eq_ignore_ascii_case("l") => env.state.clear_blocks(),
        Key::Character(c) if c.eq_ignore_ascii_case("u") => {
            env.state.apply(CockpitAction::ClearToStart);
        }
        Key::Character(c) if c.eq_ignore_ascii_case("k") => {
            env.state.apply(CockpitAction::ClearToEnd);
        }
        Key::Character(c) if c.eq_ignore_ascii_case("w") => {
            env.state.apply(CockpitAction::DeleteWordBack);
        }
        Key::Character(c) => {
            if let Some(index) = c.chars().next().and_then(|ch| ch.to_digit(10))
                && (1..=4).contains(&index)
                && let Ok(slot) = usize::try_from(index - 1)
                && let Some(target) = BackendTarget::all_for_host().get(slot).cloned()
            {
                env.state.set_backend(target);
            }
        }
        _ => {}
    }
    InputOutcome::None
}

/// Forwards raw keystrokes directly to the active `PTY` when an alternate-screen `TUI` is running.
fn forward_raw_tui_key(
    state: &CockpitState,
    pty_pool: &mut PortablePtyPool,
    logical_key: &Key,
    text: Option<&str>,
) {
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
        && let Err(err) = pty_pool.send_raw_bytes(state.active_backend(), &bytes)
    {
        tracing::warn!(error = %err, "failed to forward raw TUI bytes");
    }
}
