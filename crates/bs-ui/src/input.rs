//! @file `input.rs`
//!
//! @version 0.3.3
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Keyboard shortcut routing, clipboard paste, `TUI` byte forwarding, and hit-testing.
//!
//! @since 14/12/2026
//! @updated 18/12/2026

// ---------- IMPORTS
use bs_core::{BackendDriver, MouseReporting, MouseReportingMode, PortablePtyPool};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::layout::{CockpitLayout, tab_close_rect};
use crate::state::{CockpitAction, CockpitState, PendingDispatch};

// ---------- CONSTANTS
/// Logical width of one `PTY` cell used when sizing the `TUI` grid (`app.rs` resize math).
pub const TUI_CELL_W: f32 = 8.0;
/// Logical height of one `PTY` cell used when sizing the `TUI` grid (`app.rs` resize math).
pub const TUI_CELL_H: f32 = 20.0;

// ---------- TYPES
/// Outcome emitted by keyboard or mouse input handling for the app loop.
pub enum InputOutcome {
    /// No backend or window action needed.
    None,
    /// Dispatch a wrapped command to the target backend.
    Dispatch(PendingDispatch),
    /// Copy clean text to the OS clipboard.
    CopyClipboard(String),
    /// Read text from the OS clipboard and paste into prompt (or raw `TUI`).
    PasteRequested,
    /// Begin mouse text selection inside the prompt input at logical `(x, y)`.
    BeginPromptSelect((f32, f32)),
    /// Begin mouse text selection inside a block card's output at logical `(x, y)`.
    BeginBlockSelect {
        /// Target block index in [`CockpitState::blocks`].
        block_index: usize,
        /// Logical pointer coordinates.
        pos: (f32, f32),
    },
    /// Forward the left-button press to a mouse-reporting `TUI`.
    TuiMousePress,
    /// Switch focus to the cockpit tab at the given strip slot.
    SwitchTab(usize),
    /// Open a new cockpit tab.
    NewTab,
    /// Close the focused cockpit tab.
    CloseTab,
    /// Close the cockpit tab parked at the given strip slot.
    CloseTabAt(usize),
    /// Cycle focus to the next (`true`) or previous (`false`) tab.
    CycleTab {
        /// Direction of travel through the tab strip.
        forward: bool,
    },
    /// Begin dragging the frameless window from the custom titlebar.
    WindowDrag,
    /// Minimize the application window.
    WindowMinimize,
    /// Toggle maximized/restored window state.
    WindowToggleMaximize,
    /// Gracefully shut down backends and close the window.
    WindowClose,
}

/// Pointer event forwarded to a `TUI` that enabled `X11`/`SGR` mouse reporting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TuiMouseEvent {
    /// Button pressed (`0` left, `1` middle, `2` right).
    Press(u8),
    /// Button released (`0` left, `1` middle, `2` right).
    Release(u8),
    /// Pointer moved; `Some(button)` while a button is held, `None` for hover.
    Motion(Option<u8>),
    /// Wheel scrolled (`true` = up, `false` = down).
    Wheel(bool),
}

/// Logical pointer position paired with the live `TUI` cell grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TuiPointer {
    /// Logical cursor position in viewport pixels.
    pub pos: (f32, f32),
    /// Active `PTY` cell grid as `(cols, rows)`.
    pub grid: (u16, u16),
}

/// Borrowed state passed into keyboard and pointer handlers.
pub struct InputEnv<'a> {
    /// Mutable cockpit state machine.
    pub state: &'a mut CockpitState,
    /// Active `PTY` driver for raw input forwarding and `SIGINT` interrupts.
    pub pty_pool: &'a mut dyn BackendDriver,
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
    let ctrl = env.modifiers.control_key();
    let shift = env.modifiers.shift_key();

    if env.state.alt_screen_active() {
        if ctrl && matches!(logical_key, Key::Character(c) if c.eq_ignore_ascii_case("v")) {
            return InputOutcome::PasteRequested;
        }
        forward_raw_tui_key(env.state, env.pty_pool, logical_key, text);
        return InputOutcome::None;
    }

    if ctrl {
        return handle_ctrl_shortcut(env, logical_key, shift);
    }

    // While a command runs, keys answer its interactive prompts (`y/n`, `Read-Host`)
    // instead of editing the cockpit prompt bar.
    if env.state.is_running() {
        forward_raw_tui_key(env.state, env.pty_pool, logical_key, text);
        return InputOutcome::None;
    }

    if let Key::Named(named) = logical_key {
        return handle_named_key(env.state, *named, shift);
    }

    if let Some(raw_text) = text {
        for ch in raw_text.chars().filter(|c| !c.is_control()) {
            env.state.apply(CockpitAction::InsertChar(ch));
        }
    }
    InputOutcome::None
}

/// Handles left mouse clicks against custom window controls, pills, blocks, and prompt input.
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

    for (slot, tab_rect) in &layout.top_bar.tab_strip.tabs {
        // The `×` zone sits inside the chip, so it must be tested first.
        if tab_close_rect(*tab_rect).contains(px, py) {
            return InputOutcome::CloseTabAt(*slot);
        }
        if tab_rect.contains(px, py) {
            return InputOutcome::SwitchTab(*slot);
        }
    }
    if let Some(new_tab_rect) = layout.top_bar.tab_strip.new_tab_rect
        && new_tab_rect.contains(px, py)
    {
        return InputOutcome::NewTab;
    }

    if layout.top_bar.bar_rect.contains(px, py) {
        return InputOutcome::WindowDrag;
    }

    // A mouse-reporting `TUI` owns the canvas: forward presses instead of cockpit hit-testing.
    if state.alt_screen_active() && state.mouse_reporting().mode != MouseReportingMode::Disabled {
        return InputOutcome::TuiMousePress;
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

    if layout.prompt.input_rect.contains(px, py) {
        return InputOutcome::BeginPromptSelect(pos);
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
        if block_layout.body_rect.contains(px, py) {
            state.select_block(block_layout.block_index);
            return InputOutcome::BeginBlockSelect {
                block_index: block_layout.block_index,
                pos,
            };
        }
        if block_layout.card_rect.contains(px, py) {
            state.select_block(block_layout.block_index);
            state.clear_selection();
            return InputOutcome::None;
        }
    }

    state.clear_selection();
    InputOutcome::None
}

/// Processes non-`Ctrl` named keys (navigation, selection extension, Enter, Tab, Space, Esc).
fn handle_named_key(state: &mut CockpitState, named: NamedKey, shift: bool) -> InputOutcome {
    let lens_open = state.argument_lens().is_some();
    match named {
        NamedKey::Enter => {
            if state.history_search_open() {
                state.apply(CockpitAction::ApplySearchSelection);
            } else if let Some(dispatch) = state.submit_command() {
                return InputOutcome::Dispatch(dispatch);
            }
        }
        NamedKey::ArrowUp => {
            if state.history_search_open() {
                state.apply(CockpitAction::MoveSearchSelection(-1));
            } else if lens_open {
                state.apply(CockpitAction::MoveLensSelection(-1));
            } else {
                state.apply(CockpitAction::HistoryPrev);
            }
        }
        NamedKey::ArrowDown => {
            if state.history_search_open() {
                state.apply(CockpitAction::MoveSearchSelection(1));
            } else if lens_open {
                state.apply(CockpitAction::MoveLensSelection(1));
            } else {
                state.apply(CockpitAction::HistoryNext);
            }
        }
        NamedKey::PageUp => state.apply(CockpitAction::ScrollBy(-240.0)),
        NamedKey::PageDown => state.apply(CockpitAction::ScrollBy(240.0)),
        NamedKey::Tab => {
            if lens_open {
                state.apply(CockpitAction::AcceptLensSelection);
            } else if state.history_search_open() {
                if let Some(dispatch) = state.apply_search_fill_and_execute() {
                    return InputOutcome::Dispatch(dispatch);
                }
            } else {
                state.apply(CockpitAction::AcceptGhost);
            }
        }
        NamedKey::Escape => state.apply(CockpitAction::DismissOverlay),
        NamedKey::Space => state.apply(CockpitAction::InsertChar(' ')),
        NamedKey::Backspace => state.apply(CockpitAction::Backspace),
        NamedKey::Delete => state.apply(CockpitAction::Delete),
        NamedKey::ArrowLeft => state.apply(if shift {
            CockpitAction::ExtendPromptLeft
        } else {
            CockpitAction::MoveLeft
        }),
        NamedKey::ArrowRight => state.apply(if shift {
            CockpitAction::ExtendPromptRight
        } else {
            CockpitAction::MoveRight
        }),
        NamedKey::Home => state.apply(if shift {
            CockpitAction::ExtendPromptHome
        } else {
            CockpitAction::MoveHome
        }),
        NamedKey::End => state.apply(if shift {
            CockpitAction::ExtendPromptEnd
        } else {
            CockpitAction::MoveEnd
        }),
        _ => {}
    }
    InputOutcome::None
}

/// Processes `Ctrl+...` shortcuts and prompt editing chords.
fn handle_ctrl_shortcut(env: &mut InputEnv<'_>, logical_key: &Key, shift: bool) -> InputOutcome {
    match logical_key {
        Key::Named(NamedKey::Tab) => return InputOutcome::CycleTab { forward: !shift },
        Key::Character(c) if c.eq_ignore_ascii_case("t") && !shift => {
            return InputOutcome::NewTab;
        }
        // `Ctrl+W` stays "delete word"; closing a tab needs the shift modifier.
        Key::Character(c) if c.eq_ignore_ascii_case("w") && shift => {
            return InputOutcome::CloseTab;
        }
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
        Key::Character(c) if c.eq_ignore_ascii_case("a") => {
            env.state.apply(CockpitAction::SelectAllPrompt);
        }
        Key::Character(c) if c.eq_ignore_ascii_case("v") => {
            return InputOutcome::PasteRequested;
        }
        Key::Character(c) if shift && c.eq_ignore_ascii_case("c") => {
            if let Some(selected) = env.state.copy_active_selection() {
                return InputOutcome::CopyClipboard(selected);
            }
            if let Some(clean) = env.state.copy_focused_stdout() {
                return InputOutcome::CopyClipboard(clean);
            }
        }
        Key::Character(c) if c.eq_ignore_ascii_case("c") => {
            if env.state.is_running() {
                if let Err(err) = env.pty_pool.interrupt(env.state.active_backend()) {
                    tracing::warn!(error = %err, "failed to send SIGINT to backend");
                }
            } else if let Some(selected) = env.state.copy_active_selection() {
                return InputOutcome::CopyClipboard(selected);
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
                && (1..=9).contains(&index)
                && let Ok(slot) = usize::try_from(index - 1)
                && let Some(target) = env.state.available_backends().get(slot).cloned()
            {
                env.state.set_backend(target);
            }
        }
        _ => {}
    }
    InputOutcome::None
}

/// Forwards raw keystrokes directly to the active `PTY` for a running `TUI` or interactive command.
fn forward_raw_tui_key(
    state: &CockpitState,
    pty_pool: &mut dyn BackendDriver,
    logical_key: &Key,
    text: Option<&str>,
) {
    let bytes: Vec<u8> = match logical_key {
        Key::Named(NamedKey::Enter) => b"\r".to_vec(),
        Key::Named(NamedKey::Escape) => b"\x1b".to_vec(),
        Key::Named(NamedKey::Backspace) => b"\x7f".to_vec(),
        Key::Named(NamedKey::Tab) => b"\t".to_vec(),
        Key::Named(NamedKey::Space) => b" ".to_vec(),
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

/// Forwards a pointer event to the active `PTY` when a `TUI` enabled mouse reporting
/// (`CSI ? 1000/1002/1003 h`) while the alternate screen is active.
///
/// Returns `true` when the event was consumed by the `TUI` and must not drive
/// cockpit selection, scrolling, or hit-testing.
pub fn forward_tui_mouse(
    state: &CockpitState,
    pty_pool: &mut PortablePtyPool,
    event: TuiMouseEvent,
    pointer: TuiPointer,
) -> bool {
    let reporting = state.mouse_reporting();
    if !state.alt_screen_active() || reporting.mode == MouseReportingMode::Disabled {
        return false;
    }
    match event {
        // Hover motion is only reported in `1003`; held-drag motion needs `1002` or `1003`.
        TuiMouseEvent::Motion(None) if reporting.mode != MouseReportingMode::AnyEvent => {
            return false;
        }
        TuiMouseEvent::Motion(Some(_)) if reporting.mode == MouseReportingMode::PressRelease => {
            return false;
        }
        _ => {}
    }

    let (col, row) = cell_coords(pointer.pos, pointer.grid);
    let bytes = encode_tui_mouse(reporting, event, col, row);
    if let Err(err) = pty_pool.send_raw_bytes(state.active_backend(), &bytes) {
        tracing::warn!(error = %err, "failed to forward TUI mouse event");
        return false;
    }
    true
}

/// Encodes a pointer event as `X11` (`ESC [ M ...`) or `SGR` (`ESC [ < b;x;y M/m`) bytes.
fn encode_tui_mouse(
    reporting: MouseReporting,
    event: TuiMouseEvent,
    col: u16,
    row: u16,
) -> Vec<u8> {
    let (button, release, motion) = match event {
        TuiMouseEvent::Press(button) => (button, false, false),
        TuiMouseEvent::Release(button) => (button, true, false),
        TuiMouseEvent::Motion(button) => (button.unwrap_or(3), false, true),
        TuiMouseEvent::Wheel(up) => (if up { 64 } else { 65 }, false, false),
    };

    if reporting.sgr_coords {
        let code = if motion { button + 32 } else { button };
        let terminator = if release { b'm' } else { b'M' };
        let mut bytes = format!("\x1b[<{code};{col};{row}").into_bytes();
        bytes.push(terminator);
        bytes
    } else {
        // `X11` packing is one byte per field: coordinates must stay within `1..=223`.
        let col = u8::try_from(col).unwrap_or(255).min(223);
        let row = u8::try_from(row).unwrap_or(255).min(223);
        let code = if release {
            button + 3
        } else if motion {
            button + 32
        } else {
            button
        };
        vec![0x1b, b'[', b'M', code + 32, col + 32, row + 32]
    }
}

/// Maps logical pointer pixels to 1-based `TUI` grid coordinates, clamped to `grid`.
fn cell_coords(pos: (f32, f32), grid: (u16, u16)) -> (u16, u16) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let col = (pos.0 / TUI_CELL_W).floor().max(0.0) as u16 + 1;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let row = (pos.1 / TUI_CELL_H).floor().max(0.0) as u16 + 1;
    (col.min(grid.0), row.min(grid.1))
}

/// Maps a [`winit`] mouse button to its `X11` button code, or `None` for extra buttons.
#[must_use]
pub const fn tui_mouse_button_code(button: winit::event::MouseButton) -> Option<u8> {
    match button {
        winit::event::MouseButton::Left => Some(0),
        winit::event::MouseButton::Middle => Some(1),
        winit::event::MouseButton::Right => Some(2),
        _ => None,
    }
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use bs_core::{
        BackendDriver, BackendEvent, BackendTarget, CoreError, FakeClock, MouseReporting,
        MouseReportingMode, PortablePtyPool, PtySizeSpec,
    };
    use std::sync::Arc;

    use super::{
        InputEnv, InputOutcome, Key, ModifiersState, TuiMouseEvent, cell_coords, encode_tui_mouse,
        handle_key_press, handle_left_click, tui_mouse_button_code,
    };
    use crate::layout::{compute_layout, tab_close_rect};
    use crate::state::CockpitState;

    // HAPPY PATH
    #[test]
    fn encodes_sgr_press_release_and_motion() {
        let reporting = MouseReporting {
            mode: MouseReportingMode::AnyEvent,
            sgr_coords: true,
        };
        assert_eq!(
            encode_tui_mouse(reporting, TuiMouseEvent::Press(0), 12, 34),
            b"\x1b[<0;12;34M"
        );
        assert_eq!(
            encode_tui_mouse(reporting, TuiMouseEvent::Release(0), 12, 34),
            b"\x1b[<0;12;34m"
        );
        assert_eq!(
            encode_tui_mouse(reporting, TuiMouseEvent::Motion(Some(2)), 5, 6),
            b"\x1b[<34;5;6M"
        );
        assert_eq!(
            encode_tui_mouse(reporting, TuiMouseEvent::Motion(None), 5, 6),
            b"\x1b[<35;5;6M"
        );
        assert_eq!(
            encode_tui_mouse(reporting, TuiMouseEvent::Wheel(true), 1, 2),
            b"\x1b[<64;1;2M"
        );
    }

    #[test]
    fn encodes_x11_bytes_when_sgr_is_disabled() {
        let reporting = MouseReporting {
            mode: MouseReportingMode::PressRelease,
            sgr_coords: false,
        };
        // Button 0 at column 1 row 1: `32 + 0`, `32 + 1`, `32 + 1`.
        assert_eq!(
            encode_tui_mouse(reporting, TuiMouseEvent::Press(0), 1, 1),
            vec![0x1b, b'[', b'M', 32, 33, 33]
        );
        // Left release is encoded as button + 3.
        assert_eq!(
            encode_tui_mouse(reporting, TuiMouseEvent::Release(0), 1, 1),
            vec![0x1b, b'[', b'M', 35, 33, 33]
        );
    }

    #[test]
    fn maps_pointer_pixels_to_clamped_cell_coordinates() {
        assert_eq!(cell_coords((0.0, 0.0), (80, 24)), (1, 1));
        assert_eq!(cell_coords((8.0, 20.0), (80, 24)), (2, 2));
        assert_eq!(cell_coords((-5.0, -5.0), (80, 24)), (1, 1));
        // Out-of-window positions clamp to the grid edge.
        assert_eq!(cell_coords((9999.0, 9999.0), (80, 24)), (80, 24));
    }

    #[test]
    fn maps_winit_buttons_to_x11_codes() {
        assert_eq!(
            tui_mouse_button_code(winit::event::MouseButton::Left),
            Some(0)
        );
        assert_eq!(
            tui_mouse_button_code(winit::event::MouseButton::Middle),
            Some(1)
        );
        assert_eq!(
            tui_mouse_button_code(winit::event::MouseButton::Right),
            Some(2)
        );
        assert_eq!(tui_mouse_button_code(winit::event::MouseButton::Back), None);
    }

    #[test]
    fn sends_a_click_on_the_close_zone_to_its_own_tab() -> Result<(), Box<dyn std::error::Error>> {
        let mut state = CockpitState::new(Arc::new(FakeClock::new(1_000)))?;
        state.set_tabs(vec![String::from("PWSH"), String::from("CMD")], 0);
        let layout = compute_layout(&state, 1280.0, 800.0);
        let (slot, chip) = layout.top_bar.tab_strip.tabs[1];

        let close = tab_close_rect(chip);
        let outcome = handle_left_click(&mut state, &layout, (close.x + 2.0, close.y + 2.0));
        assert!(
            matches!(outcome, InputOutcome::CloseTabAt(found) if found == slot),
            "the `×` zone must close its own tab"
        );

        // The rest of the chip still switches focus instead of closing it.
        let outcome = handle_left_click(&mut state, &layout, (chip.x + 4.0, chip.y + 4.0));
        assert!(
            matches!(outcome, InputOutcome::SwitchTab(found) if found == slot),
            "the chip body must still focus its tab"
        );
        Ok(())
    }

    #[test]
    fn ctrl_shift_w_closes_a_tab_and_ctrl_w_keeps_deleting_words()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut state = CockpitState::new(Arc::new(FakeClock::new(1_000)))?;
        let mut pool = PortablePtyPool::new(PtySizeSpec { rows: 24, cols: 80 });

        let outcome = {
            let mut env = InputEnv {
                state: &mut state,
                pty_pool: &mut pool,
                modifiers: ModifiersState::CONTROL | ModifiersState::SHIFT,
            };
            handle_key_press(&mut env, &Key::Character("w".into()), None)
        };
        assert!(
            matches!(outcome, InputOutcome::CloseTab),
            "Ctrl+Shift+W must close the focused tab"
        );

        // Plain `Ctrl+W` keeps its shell meaning: drop the word before the cursor.
        state.insert_str("hello world");
        let outcome = {
            let mut env = InputEnv {
                state: &mut state,
                pty_pool: &mut pool,
                modifiers: ModifiersState::CONTROL,
            };
            handle_key_press(&mut env, &Key::Character("w".into()), None)
        };
        assert!(matches!(outcome, InputOutcome::None));
        assert_eq!(state.prompt_text(), "hello ");
        Ok(())
    }

    #[test]
    fn forwards_typing_to_a_running_command_instead_of_the_prompt()
    -> Result<(), Box<dyn std::error::Error>> {
        struct RecordingDriver {
            raw: Vec<(BackendTarget, Vec<u8>)>,
        }
        impl BackendDriver for RecordingDriver {
            fn send_command(
                &mut self,
                _backend: &BackendTarget,
                _command: &str,
            ) -> Result<(), CoreError> {
                Ok(())
            }
            fn interrupt(&mut self, _backend: &BackendTarget) -> Result<(), CoreError> {
                Ok(())
            }
            fn send_raw_bytes(
                &mut self,
                backend: &BackendTarget,
                bytes: &[u8],
            ) -> Result<(), CoreError> {
                self.raw.push((backend.clone(), bytes.to_vec()));
                Ok(())
            }
            fn resize(&mut self, _size: PtySizeSpec) -> Result<(), CoreError> {
                Ok(())
            }
            fn try_recv_event(&mut self) -> Option<BackendEvent> {
                None
            }
            fn shutdown(&mut self) {}
        }

        let mut state = CockpitState::new(Arc::new(FakeClock::new(1_000)))?;
        state.insert_str("Read-Host");
        let dispatch = state.submit_command();
        assert!(dispatch.is_some());
        assert!(state.is_running());

        let mut driver = RecordingDriver { raw: Vec::new() };
        let mut env = InputEnv {
            state: &mut state,
            pty_pool: &mut driver,
            modifiers: ModifiersState::empty(),
        };
        let _ = handle_key_press(&mut env, &Key::Character("y".into()), Some("y"));
        let _ = handle_key_press(
            &mut env,
            &Key::Named(winit::keyboard::NamedKey::Enter),
            None,
        );

        let backend = state.active_backend().clone();
        assert_eq!(
            driver.raw,
            vec![(backend.clone(), b"y".to_vec()), (backend, b"\r".to_vec())]
        );
        assert_eq!(state.prompt_text(), "");
        Ok(())
    }

    // EDGE CASES
    #[test]
    fn clamps_x11_coordinates_to_protocol_limit() {
        let reporting = MouseReporting {
            mode: MouseReportingMode::AnyEvent,
            sgr_coords: false,
        };
        let bytes = encode_tui_mouse(reporting, TuiMouseEvent::Press(0), 500, 500);
        // `col`/`row` clamp to 223 so `+ 32` still fits in one byte.
        assert_eq!(bytes, vec![0x1b, b'[', b'M', 32, 255, 255]);
    }
}
