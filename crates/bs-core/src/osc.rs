//! @file `osc.rs`
//!
//! @version 0.3.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `VTE` parser extracting `OSC 133`, `ConPTY` markers, `OSC 9;9`, `SGR` styles, and alt-screen events.
//!
//! @since 13/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use vte::{Params, Parser, Perform};

use crate::types::{AnsiColor, AnsiStyle, MouseReporting, MouseReportingMode};

// ---------- CONSTANTS
/// Prefix of in-band command-executed sentinel lines emitted alongside `OSC 133;C`.
const SENTINEL_START_PREFIX: &str = "__BSC:";

/// Prefix of in-band command-finished sentinel lines emitted alongside `OSC 133;D`.
const SENTINEL_END_PREFIX: &str = "__BSD:";

/// Private mode bit for `CSI ? 1000h` (press/release reporting).
const MOUSE_MODE_PRESS_RELEASE: u8 = 0b001;
/// Private mode bit for `CSI ? 1002h` (button-event / drag reporting).
const MOUSE_MODE_BUTTON_EVENT: u8 = 0b010;
/// Private mode bit for `CSI ? 1003h` (any-motion reporting).
const MOUSE_MODE_ANY_EVENT: u8 = 0b100;

// ---------- TYPES
/// Semantic events emitted from raw `ConPTY`/`PTY` byte streams.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TerminalEvent {
    /// Printable output text chunk.
    Text(String),
    /// Active `ANSI` `SGR` foreground/bold style changed for subsequent [`TerminalEvent::Text`].
    StyleChanged(AnsiStyle),
    /// `OSC 133;A` prompt start marker.
    PromptStart,
    /// `OSC 133;B` command input start marker.
    CommandStart,
    /// `OSC 133;C` or `__BSC:<seq>__` command execution start marker.
    CommandExecuted,
    /// `OSC 133;D[;exit_code]` or `__BSD:<seq>:<exit>:<cwd>__` command completion marker.
    CommandFinished {
        /// Exit code reported by the shell hook (defaults to `0`).
        exit_code: i32,
    },
    /// `OSC 9;9;<cwd>` or `OSC 7;file://...` current directory change.
    WorkingDirectoryChanged(String),
    /// Alternate screen buffer entered (`\x1b[?1049h` / `47h` / `1047h`).
    AltScreenEntered,
    /// Alternate screen buffer exited (`\x1b[?1049l` / `47l` / `1047l`).
    AltScreenExited,
    /// Pointer reporting reconfigured by the application (`CSI ? 1000/1002/1003/1006 h/l`).
    MouseReportingChanged(MouseReporting),
    /// Terminal window title update (`OSC 0` / `OSC 2`).
    TitleChanged(String),
    /// Device Status Report request (`CSI 6n`) expecting a cursor-position reply.
    CursorPositionRequested,
}

/// Stateful `VTE` parser translating byte slices into [`TerminalEvent`] items.
pub struct VtStreamParser {
    parser: Parser,
    collector: EventCollector,
}

/// Internal `vte::Perform` sink accumulating buffered text between control sequences.
#[derive(Default)]
struct EventCollector {
    text_buf: String,
    pending_cr: bool,
    current_style: AnsiStyle,
    events: Vec<TerminalEvent>,
    alt_screen_active: bool,
    /// Enabled `CSI ? 1000/1002/1003` private mode bits.
    mouse_mode_bits: u8,
    /// Whether `CSI ? 1006h` (`SGR` extended coordinates) is enabled.
    mouse_sgr_coords: bool,
}

/// Classification result of scanning a potential in-band sentinel token.
enum TokenScan {
    Complete(usize),
    Malformed(usize),
    Incomplete,
}

// ---------- METHODS
impl VtStreamParser {
    /// Creates a fresh [`VtStreamParser`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            parser: Parser::new(),
            collector: EventCollector::default(),
        }
    }

    /// Feeds raw `PTY` bytes and returns all parsed [`TerminalEvent`] items in order.
    pub fn advance(&mut self, bytes: &[u8]) -> Vec<TerminalEvent> {
        self.parser.advance(&mut self.collector, bytes);
        self.collector.flush_ready_text();
        std::mem::take(&mut self.collector.events)
    }
}

impl EventCollector {
    /// Processes any complete `\n`-terminated lines in `text_buf`, extracting sentinel markers.
    fn drain_complete_lines(&mut self) {
        while let Some(nl_idx) = self.text_buf.find('\n') {
            let line: String = self.text_buf.drain(..=nl_idx).collect();
            let trimmed = line.trim();
            if let Some(marker_events) = parse_sentinel_line(trimmed) {
                let finished = marker_events
                    .iter()
                    .any(|e| matches!(e, TerminalEvent::CommandFinished { .. }));
                self.events.extend(marker_events);
                if finished {
                    self.exit_alt_screen_if_active();
                }
            } else if find_sentinel_token(trimmed).is_some() {
                let held = std::mem::take(&mut self.text_buf);
                self.text_buf = line;
                self.text_buf.push_str(&held);
                self.extract_inline_sentinels();
            } else {
                self.events.push(TerminalEvent::Text(line));
            }
        }
    }

    /// Flushes printable text, holding partial `__BS...` markers until they complete.
    fn flush_ready_text(&mut self) {
        self.drain_complete_lines();
        if self.extract_inline_sentinels() || self.text_buf.is_empty() {
            return;
        }
        if let Some(hold_from) = self.partial_sentinel_hold() {
            if hold_from > 0 {
                let chunk = self.text_buf.drain(..hold_from).collect::<String>();
                self.events.push(TerminalEvent::Text(chunk));
            }
        } else {
            let chunk = std::mem::take(&mut self.text_buf);
            self.events.push(TerminalEvent::Text(chunk));
        }
    }

    /// Emits events for complete `__BS...__` sentinels embedded mid-line.
    fn extract_inline_sentinels(&mut self) -> bool {
        while let Some(token_start) = find_sentinel_token(&self.text_buf) {
            match classify_sentinel_token(&self.text_buf[token_start..]) {
                TokenScan::Complete(len) => {
                    let preceding = self.text_buf.drain(..token_start).collect::<String>();
                    let sentinel = self.text_buf.drain(..len).collect::<String>();
                    if !preceding.is_empty() {
                        self.events.push(TerminalEvent::Text(preceding));
                    }
                    if let Some(marker_events) = parse_sentinel_line(&sentinel) {
                        let finished = marker_events
                            .iter()
                            .any(|e| matches!(e, TerminalEvent::CommandFinished { .. }));
                        self.events.extend(marker_events);
                        if finished {
                            self.exit_alt_screen_if_active();
                        }
                    }
                }
                TokenScan::Malformed(len) => {
                    let chunk = self.text_buf.drain(..len).collect::<String>();
                    self.events.push(TerminalEvent::Text(chunk));
                }
                TokenScan::Incomplete => {
                    let preceding = self.text_buf.drain(..token_start).collect::<String>();
                    if !preceding.is_empty() {
                        self.events.push(TerminalEvent::Text(preceding));
                    }
                    return true;
                }
            }
        }
        false
    }

    /// Byte offset from which the tail may be a partial sentinel start, if any.
    fn partial_sentinel_hold(&self) -> Option<usize> {
        (0..self.text_buf.len())
            .filter(|&idx| self.text_buf.is_char_boundary(idx))
            .find(|&idx| {
                let suffix = &self.text_buf[idx..];
                !suffix.is_empty()
                    && [SENTINEL_START_PREFIX, SENTINEL_END_PREFIX]
                        .iter()
                        .any(|prefix| prefix.starts_with(suffix))
            })
    }

    /// Pushes a semantic control event after flushing preceding ready text.
    fn push_event(&mut self, event: TerminalEvent) {
        self.flush_ready_text();
        if matches!(event, TerminalEvent::CommandFinished { .. }) {
            self.exit_alt_screen_if_active();
        }
        self.events.push(event);
    }

    /// Emits `AltScreenExited` if a wrapped command exits while alt screen is active.
    fn exit_alt_screen_if_active(&mut self) {
        if self.alt_screen_active {
            self.alt_screen_active = false;
            self.events.push(TerminalEvent::AltScreenExited);
        }
    }

    /// Truncates the current uncommitted line when `\r` or `CSI G` rewinds the cursor.
    fn rewind_current_line(&mut self) {
        let line_start = self.text_buf.rfind('\n').map_or(0, |idx| idx + 1);
        self.text_buf.truncate(line_start);
        self.pending_cr = false;
    }

    /// Handles `DEC` private mode sequences (`CSI ? ... h/l`).
    ///
    /// Pointer modes `1000`/`1002`/`1003` are tracked as independent bits, matching
    /// `xterm`: `1002` implies `1000`, `1003` implies both, and the reported
    /// [`MouseReporting`] is the finest bit still set.
    fn handle_dec_private_csi(&mut self, params: &Params, action: char) {
        let modes: Vec<u16> = params.iter().flatten().copied().collect();

        let is_alt_screen = modes.iter().any(|&mode| matches!(mode, 1049 | 1047 | 47));
        if is_alt_screen {
            match action {
                'h' => {
                    self.alt_screen_active = true;
                    self.push_event(TerminalEvent::AltScreenEntered);
                }
                'l' => {
                    self.alt_screen_active = false;
                    self.push_event(TerminalEvent::AltScreenExited);
                }
                _ => {}
            }
        }

        let previous = self.mouse_reporting();
        for &mode in &modes {
            match (action, mode) {
                ('h', 1000) => self.mouse_mode_bits |= MOUSE_MODE_PRESS_RELEASE,
                ('h', 1002) => self.mouse_mode_bits |= MOUSE_MODE_BUTTON_EVENT,
                ('h', 1003) => self.mouse_mode_bits |= MOUSE_MODE_ANY_EVENT,
                ('h', 1006) => self.mouse_sgr_coords = true,
                ('l', 1000) => self.mouse_mode_bits &= !MOUSE_MODE_PRESS_RELEASE,
                ('l', 1002) => self.mouse_mode_bits &= !MOUSE_MODE_BUTTON_EVENT,
                ('l', 1003) => self.mouse_mode_bits &= !MOUSE_MODE_ANY_EVENT,
                ('l', 1006) => self.mouse_sgr_coords = false,
                _ => {}
            }
        }
        let next = self.mouse_reporting();
        if next != previous {
            self.push_event(TerminalEvent::MouseReportingChanged(next));
        }
    }

    /// Derives the effective [`MouseReporting`] from the enabled private mode bits.
    fn mouse_reporting(&self) -> MouseReporting {
        let mode = if self.mouse_mode_bits & MOUSE_MODE_ANY_EVENT != 0 {
            MouseReportingMode::AnyEvent
        } else if self.mouse_mode_bits & MOUSE_MODE_BUTTON_EVENT != 0 {
            MouseReportingMode::ButtonEvent
        } else if self.mouse_mode_bits & MOUSE_MODE_PRESS_RELEASE != 0 {
            MouseReportingMode::PressRelease
        } else {
            MouseReportingMode::Disabled
        };
        MouseReporting {
            mode,
            sgr_coords: self.mouse_sgr_coords,
        }
    }

    /// Handles standard `CSI` sequences with no intermediate bytes.
    fn handle_standard_csi(&mut self, params: &Params, action: char) {
        match action {
            'n' => {
                let flat: Vec<u16> = params.iter().flatten().copied().collect();
                if flat.is_empty() || flat == [6_u16] {
                    self.push_event(TerminalEvent::CursorPositionRequested);
                }
            }
            'm' => {
                let next_style = apply_sgr_params(self.current_style, params);
                if next_style != self.current_style {
                    self.current_style = next_style;
                    self.push_event(TerminalEvent::StyleChanged(next_style));
                }
            }
            // ConPTY emits CUP (`H`/`f`) between logical lines instead of `\n`.
            'H' | 'f' => {
                self.pending_cr = false;
                if !self.text_buf.is_empty() && !self.text_buf.ends_with('\n') {
                    self.text_buf.push('\n');
                    self.drain_complete_lines();
                }
            }
            'G' => {
                let col = first_csi_param(params, 1);
                if col <= 1 {
                    self.pending_cr = true;
                }
            }
            'K' => {
                let mode = first_csi_param(params, 0);
                if mode == 2 || (mode == 0 && self.pending_cr) {
                    self.rewind_current_line();
                }
            }
            'C' => {
                let count = first_csi_param(params, 1).clamp(1, 32);
                for _ in 0..count {
                    self.text_buf.push(' ');
                }
            }
            _ => {}
        }
    }

    /// Handles `OSC 133;A|B|C|D;<code>` shell integration sequences.
    fn handle_osc_133(&mut self, params: &[&[u8]]) {
        let Some(kind) = params.get(1).and_then(|b| std::str::from_utf8(b).ok()) else {
            return;
        };
        match kind {
            "A" => self.push_event(TerminalEvent::PromptStart),
            "B" => self.push_event(TerminalEvent::CommandStart),
            "C" => {
                self.current_style = AnsiStyle::default();
                self.push_event(TerminalEvent::CommandExecuted);
            }
            "D" => {
                let exit_code = params
                    .get(2)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(0);
                self.current_style = AnsiStyle::default();
                self.push_event(TerminalEvent::CommandFinished { exit_code });
            }
            _ => {}
        }
    }

    /// Handles `OSC 9;9;cwd` `ConPTY` working directory notifications.
    fn handle_osc_9(&mut self, params: &[&[u8]]) {
        let Some(sub) = params.get(1).and_then(|b| std::str::from_utf8(b).ok()) else {
            return;
        };
        if sub == "9"
            && let Some(cwd) = params.get(2).and_then(|b| std::str::from_utf8(b).ok())
            && !cwd.is_empty()
        {
            self.push_event(TerminalEvent::WorkingDirectoryChanged(cwd.to_string()));
        }
    }

    /// Handles `OSC 7;file://host/path` POSIX working directory notifications.
    fn handle_osc_7(&mut self, params: &[&[u8]]) {
        let Some(url) = params.get(1).and_then(|b| std::str::from_utf8(b).ok()) else {
            return;
        };
        if let Some(after_scheme) = url.strip_prefix("file://")
            && let Some(slash_idx) = after_scheme.find('/')
            && let Some(path) = after_scheme.get(slash_idx..)
        {
            let decoded = percent_decode(path);
            self.push_event(TerminalEvent::WorkingDirectoryChanged(decoded));
        }
    }
}

// ---------- TRAIT IMPLEMENTATIONS
impl Default for VtStreamParser {
    fn default() -> Self {
        Self::new()
    }
}

impl Perform for EventCollector {
    fn print(&mut self, c: char) {
        if self.pending_cr {
            self.rewind_current_line();
        }
        self.text_buf.push(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => {
                self.pending_cr = false;
                self.text_buf.push('\n');
                self.drain_complete_lines();
            }
            b'\t' => {
                self.pending_cr = false;
                self.text_buf.push('\t');
            }
            b'\r' => {
                self.pending_cr = true;
            }
            0x08 => {
                let _ = self.text_buf.pop();
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        let Some(first) = params.first() else {
            return;
        };
        let Ok(code_str) = std::str::from_utf8(first) else {
            return;
        };

        match code_str {
            "133" => self.handle_osc_133(params),
            "9" => self.handle_osc_9(params),
            "7" => self.handle_osc_7(params),
            "0" | "2" => {
                if let Some(title) = params.get(1).and_then(|b| std::str::from_utf8(b).ok()) {
                    self.push_event(TerminalEvent::TitleChanged(title.to_string()));
                }
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        if intermediates == *b"?" {
            self.handle_dec_private_csi(params, action);
        } else if intermediates.is_empty() {
            self.handle_standard_csi(params, action);
        }
    }
}

// ---------- FUNCTIONS
/// Returns the first `CSI` scalar parameter or `default` when absent.
fn first_csi_param(params: &Params, default: u16) -> u16 {
    params
        .iter()
        .next()
        .and_then(|s| s.first().copied())
        .unwrap_or(default)
}

/// Updates an [`AnsiStyle`] according to `CSI ... m` `SGR` parameters.
fn apply_sgr_params(mut style: AnsiStyle, params: &Params) -> AnsiStyle {
    let flat: Vec<u16> = params.iter().flatten().copied().collect();
    if flat.is_empty() {
        return AnsiStyle::default();
    }

    let mut idx = 0;
    while let Some(&code) = flat.get(idx) {
        match code {
            0 => style = AnsiStyle::default(),
            1 => style.bold = true,
            22 => style.bold = false,
            30..=37 | 90..=97 => style.fg = sgr_code_to_color(code),
            39 => style.fg = None,
            38 => {
                // Handle 256-color (`38;5;n`) and truecolor (`38;2;r;g;b`).
                if flat.get(idx + 1) == Some(&5)
                    && let Some(&palette_idx) = flat.get(idx + 2)
                {
                    if palette_idx < 16 {
                        style.fg = palette_index_to_color(palette_idx);
                    } else {
                        let (r, g, b) = palette_256_to_rgb(palette_idx);
                        style.fg = Some(AnsiColor::Rgb { r, g, b });
                    }
                    idx += 2;
                } else if flat.get(idx + 1) == Some(&2) {
                    if let (Some(&r), Some(&g), Some(&b)) =
                        (flat.get(idx + 2), flat.get(idx + 3), flat.get(idx + 4))
                    {
                        style.fg = Some(AnsiColor::Rgb {
                            r: r.min(255) as u8,
                            g: g.min(255) as u8,
                            b: b.min(255) as u8,
                        });
                    }
                    idx += 4;
                }
            }
            48 => {
                // Background truecolor (`48;2;r;g;b`) — store as fg for now since
                // AnsiStyle only tracks foreground; full bg support needs renderer work.
                if flat.get(idx + 1) == Some(&2) {
                    if let (Some(&r), Some(&g), Some(&b)) =
                        (flat.get(idx + 2), flat.get(idx + 3), flat.get(idx + 4))
                    {
                        let _ = (r, g, b);
                    }
                    idx += 4;
                } else if flat.get(idx + 1) == Some(&5) {
                    idx += 2;
                }
            }
            _ => {}
        }
        idx += 1;
    }
    style
}

/// Maps `SGR` foreground color codes `30..=37` and `90..=97` to [`AnsiColor`].
const fn sgr_code_to_color(code: u16) -> Option<AnsiColor> {
    match code {
        30 => Some(AnsiColor::Black),
        31 => Some(AnsiColor::Red),
        32 => Some(AnsiColor::Green),
        33 => Some(AnsiColor::Yellow),
        34 => Some(AnsiColor::Blue),
        35 => Some(AnsiColor::Magenta),
        36 => Some(AnsiColor::Cyan),
        37 => Some(AnsiColor::White),
        90 => Some(AnsiColor::BrightBlack),
        91 => Some(AnsiColor::BrightRed),
        92 => Some(AnsiColor::BrightGreen),
        93 => Some(AnsiColor::BrightYellow),
        94 => Some(AnsiColor::BrightBlue),
        95 => Some(AnsiColor::BrightMagenta),
        96 => Some(AnsiColor::BrightCyan),
        97 => Some(AnsiColor::BrightWhite),
        _ => None,
    }
}

/// Maps 16-color `256`-palette indices (`0..16`) to [`AnsiColor`].
const fn palette_index_to_color(idx: u16) -> Option<AnsiColor> {
    if idx < 8 {
        sgr_code_to_color(30 + idx)
    } else if idx < 16 {
        sgr_code_to_color(90 + (idx - 8))
    } else {
        None
    }
}

/// Converts a 256-color palette index to its `(r, g, b)` channels.
///
/// Indices `16..232` are the 6×6×6 color cube; `232..256` is the grayscale ramp.
/// Indices `0..16` are the standard named colors, handled by
/// [`palette_index_to_color`], so this function returns black for them.
fn palette_256_to_rgb(idx: u16) -> (u8, u8, u8) {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

    if idx < 16 {
        (0, 0, 0)
    } else if idx < 232 {
        let n = idx - 16;
        (
            LEVELS[(n / 36) as usize],
            LEVELS[((n / 6) % 6) as usize],
            LEVELS[(n % 6) as usize],
        )
    } else if idx < 256 {
        let gray = (8 + (idx - 232) * 10).min(255) as u8;
        (gray, gray, gray)
    } else {
        (0, 0, 0)
    }
}

/// Finds the earliest `__BSC:` / `__BSD:` token start in `buf`, if any.
fn find_sentinel_token(buf: &str) -> Option<usize> {
    match (
        buf.find(SENTINEL_START_PREFIX),
        buf.find(SENTINEL_END_PREFIX),
    ) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Classifies the sentinel token starting at `token`'s beginning.
fn classify_sentinel_token(token: &str) -> TokenScan {
    let Some(rest) = token.get(SENTINEL_START_PREFIX.len()..) else {
        return TokenScan::Incomplete;
    };
    let Some(closing) = rest.find("__") else {
        return TokenScan::Incomplete;
    };
    let len = SENTINEL_START_PREFIX.len() + closing + "__".len();
    if token
        .get(..len)
        .is_some_and(|candidate| parse_sentinel_line(candidate).is_some())
    {
        TokenScan::Complete(len)
    } else {
        TokenScan::Malformed(len)
    }
}

/// Parses `__BSC:<seq>__` or `__BSD:<seq>:<exit>:<cwd>__` sentinel lines emitted by wrappers.
fn parse_sentinel_line(trimmed: &str) -> Option<Vec<TerminalEvent>> {
    if let Some(rest) = trimmed.strip_prefix(SENTINEL_START_PREFIX)
        && let Some(seq) = rest.strip_suffix("__")
        && !seq.is_empty()
        && seq.chars().all(|c| c.is_ascii_digit())
    {
        return Some(vec![TerminalEvent::CommandExecuted]);
    }

    if let Some(rest) = trimmed.strip_prefix(SENTINEL_END_PREFIX)
        && let Some(body) = rest.strip_suffix("__")
    {
        let mut parts = body.splitn(3, ':');
        let seq = parts.next()?;
        let rc_str = parts.next()?;
        let cwd = parts.next()?;
        if seq.chars().all(|c| c.is_ascii_digit())
            && let Ok(exit_code) = rc_str.parse::<i32>()
        {
            let mut out = Vec::new();
            if !cwd.is_empty() {
                out.push(TerminalEvent::WorkingDirectoryChanged(cwd.to_string()));
            }
            out.push(TerminalEvent::CommandFinished { exit_code });
            return Some(out);
        }
    }

    None
}

/// Decodes basic `%XX` sequences in `OSC 7` file URLs.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while let Some(&b) = bytes.get(i) {
        if b == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex_nibble(hi), hex_nibble(lo))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(b);
        i += 1;
    }

    String::from_utf8_lossy(&out).into_owned()
}

/// Parses one ASCII hex digit into `0..16`.
const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{AnsiColor, AnsiStyle, TerminalEvent, VtStreamParser};
    use crate::types::{MouseReporting, MouseReportingMode};

    // HAPPY PATH
    #[test]
    fn parses_osc_133_osc_9_9_and_alt_screen_transitions() {
        let mut parser = VtStreamParser::new();
        let stream = concat!(
            "\x1b]133;C\x07hello\r\n",
            "\x1b]9;9;C:\\src\\app\x07",
            "\x1b[?1049h\x1b[?1049l\x1b]133;D;2\x07"
        )
        .as_bytes();
        let events = parser.advance(stream);

        assert_eq!(
            events,
            vec![
                TerminalEvent::CommandExecuted,
                TerminalEvent::Text(String::from("hello\n")),
                TerminalEvent::WorkingDirectoryChanged(String::from(r"C:\src\app")),
                TerminalEvent::AltScreenEntered,
                TerminalEvent::AltScreenExited,
                TerminalEvent::CommandFinished { exit_code: 2 },
            ]
        );
    }

    #[test]
    fn parses_sgr_ansi_colors_and_reset() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"\x1b[1;32mPASS\x1b[0m\n");
        assert_eq!(
            events,
            vec![
                TerminalEvent::StyleChanged(AnsiStyle {
                    fg: Some(AnsiColor::Green),
                    bold: true,
                }),
                TerminalEvent::Text(String::from("PASS")),
                TerminalEvent::StyleChanged(AnsiStyle::default()),
                TerminalEvent::Text(String::from("\n")),
            ]
        );
    }

    #[test]
    fn parses_truecolor_sgr_sequences() {
        let mut parser = VtStreamParser::new();
        // The background sequence must be consumed without disturbing the
        // foreground or emitting a redundant style event (the style is unchanged).
        let events = parser.advance(b"\x1b[38;2;12;34;56mx\x1b[48;2;200;100;50m\x1b[0m");
        assert_eq!(
            events,
            vec![
                TerminalEvent::StyleChanged(AnsiStyle {
                    fg: Some(AnsiColor::Rgb {
                        r: 12,
                        g: 34,
                        b: 56
                    }),
                    bold: false,
                }),
                TerminalEvent::Text(String::from("x")),
                TerminalEvent::StyleChanged(AnsiStyle::default()),
            ]
        );
    }

    #[test]
    fn clamps_out_of_range_truecolor_channels() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"\x1b[38;2;300;999;0mx");
        assert_eq!(
            events,
            vec![
                TerminalEvent::StyleChanged(AnsiStyle {
                    fg: Some(AnsiColor::Rgb {
                        r: 255,
                        g: 255,
                        b: 0
                    }),
                    bold: false,
                }),
                TerminalEvent::Text(String::from("x")),
            ]
        );
    }

    #[test]
    fn converts_256_color_cube_indices_to_rgb() {
        let mut parser = VtStreamParser::new();
        // Index 16 is the cube origin (0,0,0); 231 is the cube corner (255,255,255);
        // 232 is the darkest gray (8,8,8).
        let events = parser.advance(b"\x1b[38;5;16ma\x1b[38;5;231mb\x1b[38;5;232mc");
        assert_eq!(
            events,
            vec![
                TerminalEvent::StyleChanged(AnsiStyle {
                    fg: Some(AnsiColor::Rgb { r: 0, g: 0, b: 0 }),
                    bold: false,
                }),
                TerminalEvent::Text(String::from("a")),
                TerminalEvent::StyleChanged(AnsiStyle {
                    fg: Some(AnsiColor::Rgb {
                        r: 255,
                        g: 255,
                        b: 255
                    }),
                    bold: false,
                }),
                TerminalEvent::Text(String::from("b")),
                TerminalEvent::StyleChanged(AnsiStyle {
                    fg: Some(AnsiColor::Rgb { r: 8, g: 8, b: 8 }),
                    bold: false,
                }),
                TerminalEvent::Text(String::from("c")),
            ]
        );
    }

    #[test]
    fn reports_mouse_reporting_mode_transitions() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"\x1b[?1000;1006h\x1b[?1002h\x1b[?1000;1002;1006l");
        assert_eq!(
            events,
            vec![
                TerminalEvent::MouseReportingChanged(MouseReporting {
                    mode: MouseReportingMode::PressRelease,
                    sgr_coords: true,
                }),
                TerminalEvent::MouseReportingChanged(MouseReporting {
                    mode: MouseReportingMode::ButtonEvent,
                    sgr_coords: true,
                }),
                TerminalEvent::MouseReportingChanged(MouseReporting::default()),
            ]
        );
    }

    #[test]
    fn keeps_finer_mouse_mode_when_coarser_one_is_disabled() {
        let mut parser = VtStreamParser::new();
        // 1002 and 1003 are independent bits: disabling 1003 falls back to 1002,
        // and disabling 1002 while 1003 is set keeps AnyEvent.
        let events = parser.advance(b"\x1b[?1002;1003h\x1b[?1003l\x1b[?1002;1003l");
        assert_eq!(
            events,
            vec![
                TerminalEvent::MouseReportingChanged(MouseReporting {
                    mode: MouseReportingMode::AnyEvent,
                    sgr_coords: false,
                }),
                TerminalEvent::MouseReportingChanged(MouseReporting {
                    mode: MouseReportingMode::ButtonEvent,
                    sgr_coords: false,
                }),
                TerminalEvent::MouseReportingChanged(MouseReporting::default()),
            ]
        );
    }

    #[test]
    fn does_not_emit_mouse_event_for_unrelated_private_modes() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"\x1b[?25h\x1b[?1049h");
        assert_eq!(events, vec![TerminalEvent::AltScreenEntered,]);
    }

    // EDGE CASES
    #[test]
    fn does_not_treat_conpty_cup_as_alt_screen() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"line one\x1b[1;1Hline two\x1b[2;10Hmore\n");
        assert!(!events.contains(&TerminalEvent::AltScreenEntered));
    }

    #[test]
    fn emits_cursor_position_request_for_conpty_handshake() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"\x1b[6n");
        assert_eq!(events, vec![TerminalEvent::CursorPositionRequested]);
    }

    #[test]
    fn parses_in_band_conpty_sentinels_across_split_reads() {
        let mut parser = VtStreamParser::new();
        assert_eq!(parser.advance(b"__BS"), [] as [TerminalEvent; 0]);
        let ev1 = parser.advance(b"C:1__\r\nok\r\n__BSD:1:0:C:\\repo__\r\n");
        assert_eq!(
            ev1,
            vec![
                TerminalEvent::CommandExecuted,
                TerminalEvent::Text(String::from("ok\n")),
                TerminalEvent::WorkingDirectoryChanged(String::from(r"C:\repo")),
                TerminalEvent::CommandFinished { exit_code: 0 },
            ]
        );
    }

    #[test]
    fn parses_end_sentinel_glued_to_output_and_next_prompt() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"probe-marker-123 __BSD:1:0:C:\\Users\\dev__C:\\Users\\dev>");
        assert_eq!(
            events,
            vec![
                TerminalEvent::Text(String::from("probe-marker-123 ")),
                TerminalEvent::WorkingDirectoryChanged(String::from(r"C:\Users\dev")),
                TerminalEvent::CommandFinished { exit_code: 0 },
                TerminalEvent::Text(String::from(r"C:\Users\dev>")),
            ]
        );
    }

    #[test]
    fn parses_end_sentinel_mid_line_before_newline() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"out __BSD:1:3:/tmp__\r\nnext ");
        assert_eq!(
            events,
            vec![
                TerminalEvent::Text(String::from("out ")),
                TerminalEvent::WorkingDirectoryChanged(String::from("/tmp")),
                TerminalEvent::CommandFinished { exit_code: 3 },
                TerminalEvent::Text(String::from("\n")),
                TerminalEvent::Text(String::from("next ")),
            ]
        );
    }

    #[test]
    fn holds_unterminated_end_sentinel_until_closing_delimiter() {
        let mut parser = VtStreamParser::new();
        let ev1 = parser.advance(b"ok __BSD:1:0:C:\\re");
        assert_eq!(ev1, vec![TerminalEvent::Text(String::from("ok "))]);
        let ev2 = parser.advance(b"po__\r\n");
        assert_eq!(
            ev2,
            vec![
                TerminalEvent::WorkingDirectoryChanged(String::from(r"C:\repo")),
                TerminalEvent::CommandFinished { exit_code: 0 },
            ]
        );
    }

    #[test]
    fn emits_sentinel_lookalike_with_invalid_body_as_text() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"__BSC:x__ tail");
        assert_eq!(
            events,
            vec![
                TerminalEvent::Text(String::from("__BSC:x__")),
                TerminalEvent::Text(String::from(" tail")),
            ]
        );
    }

    #[test]
    fn rewinds_bare_carriage_return_progress_lines() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"10%\r50%\r100%\n");
        assert_eq!(events, vec![TerminalEvent::Text(String::from("100%\n"))]);
    }

    #[test]
    fn decodes_percent_encoded_osc_7_paths() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"\x1b]7;file://localhost/home/user/My%20Repo\x07");
        assert_eq!(
            events,
            vec![TerminalEvent::WorkingDirectoryChanged(String::from(
                "/home/user/My Repo"
            ))]
        );
    }
}
