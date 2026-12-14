//! @file `osc.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `VTE` parser extracting `OSC 133`, `ConPTY` markers, `OSC 9;9`, and alt-screen events.
//!
//! @since 13/12/2026
//! @updated 13/12/2026

// ---------- IMPORTS
use vte::{Params, Parser, Perform};

// ---------- CONSTANTS
/// Prefix of in-band command-executed sentinel lines emitted alongside `OSC 133;C`.
const SENTINEL_START_PREFIX: &str = "__BSC:";

/// Prefix of in-band command-finished sentinel lines emitted alongside `OSC 133;D`.
const SENTINEL_END_PREFIX: &str = "__BSD:";

// ---------- TYPES
/// Semantic events emitted from raw `ConPTY`/`PTY` byte streams.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TerminalEvent {
    /// Printable output text chunk.
    Text(String),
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
    events: Vec<TerminalEvent>,
    /// Full-screen TUI mode detected from absolute cursor positioning, since
    /// `ConPTY` strips the alternate-screen sequences (`CSI ?1049h/l`).
    tui_active: bool,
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

    /// Feeds raw PTY bytes and returns all parsed [`TerminalEvent`] items in order.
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
                    self.exit_tui_if_active();
                }
            } else {
                self.events.push(TerminalEvent::Text(line));
            }
        }
    }

    /// Flushes printable text while holding partial `__BS...` marker lines until `\n` arrives.
    fn flush_ready_text(&mut self) {
        self.drain_complete_lines();
        if self.text_buf.is_empty() {
            return;
        }
        if !self.text_buf.starts_with("__BS") && !self.text_buf.starts_with('_') {
            let chunk = std::mem::take(&mut self.text_buf);
            self.events.push(TerminalEvent::Text(chunk));
        }
    }

    /// Pushes a semantic control event after flushing preceding ready text.
    fn push_event(&mut self, event: TerminalEvent) {
        self.flush_ready_text();
        if matches!(event, TerminalEvent::CommandFinished { .. }) {
            self.exit_tui_if_active();
        }
        self.events.push(event);
    }

    /// Ends TUI detection when the wrapped command completes.
    fn exit_tui_if_active(&mut self) {
        if self.tui_active {
            self.tui_active = false;
            self.events.push(TerminalEvent::AltScreenExited);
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
            "C" => self.push_event(TerminalEvent::CommandExecuted),
            "D" => {
                let exit_code = params
                    .get(2)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(0);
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
            let line_start = self.text_buf.rfind('\n').map_or(0, |idx| idx + 1);
            self.text_buf.truncate(line_start);
            self.pending_cr = false;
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
            let is_alt_screen = params
                .iter()
                .flatten()
                .any(|&mode| matches!(mode, 1049 | 1047 | 47));
            if is_alt_screen {
                match action {
                    'h' => self.push_event(TerminalEvent::AltScreenEntered),
                    'l' => self.push_event(TerminalEvent::AltScreenExited),
                    _ => {}
                }
            }
            return;
        }

        if intermediates.is_empty() {
            match action {
                // ConPTY emits DSR 6n as an output synchronization handshake and
                // stalls rendering until the terminal answers with a CPR report.
                'n' => {
                    // `CSI n` and `CSI 6n` both request the cursor position.
                    let flat: Vec<u16> = params.iter().flatten().copied().collect();
                    if flat.is_empty() || flat == [6_u16] {
                        self.push_event(TerminalEvent::CursorPositionRequested);
                    }
                }
                // ConPTY emits CUP (`H`/`f`) between logical lines instead of `\n`.
                // An explicit two-parameter CUP (`row;col`) is the signature of a
                // full-screen TUI redrawing itself (`ConPTY` hides `?1049h`).
                'H' | 'f' => {
                    self.pending_cr = false;
                    let explicit_position = params.iter().take(2).count() == 2;
                    if explicit_position && !self.tui_active {
                        self.tui_active = true;
                        self.push_event(TerminalEvent::AltScreenEntered);
                    }
                    if !self.tui_active
                        && !self.text_buf.is_empty()
                        && !self.text_buf.ends_with('\n')
                    {
                        self.text_buf.push('\n');
                        self.drain_complete_lines();
                    }
                }
                // ConPTY emits CUF (`C`) instead of runs of spaces.
                'C' => {
                    let count = params
                        .iter()
                        .next()
                        .and_then(|s| s.first().copied())
                        .unwrap_or(1)
                        .clamp(1, 32);
                    for _ in 0..count {
                        self.text_buf.push(' ');
                    }
                }
                _ => {}
            }
        }
    }
}

// ---------- FUNCTIONS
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
    use crate::osc;

    use super::{TerminalEvent, VtStreamParser};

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

    // EDGE CASES
    #[test]
    fn detects_conpty_tui_from_two_parameter_cup_and_exits_on_sentinel() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(
            concat!(
                "__BSC:1__\r\n",
                // top-style redraw: absolute home + explicit row;col positioning
                "\x1b[Htop - 00:14:39 up 0 min\x1b[K\r\n",
                "\x1b[30;122H",
                "q\r\n__BSD:1:0:/mnt/c__\r\n"
            )
            .as_bytes(),
        );

        assert_eq!(
            events,
            vec![
                TerminalEvent::CommandExecuted,
                TerminalEvent::Text(String::from("top - 00:14:39 up 0 min\n")),
                TerminalEvent::AltScreenEntered,
                TerminalEvent::Text(String::from("q\n")),
                TerminalEvent::WorkingDirectoryChanged(String::from("/mnt/c")),
                TerminalEvent::CommandFinished { exit_code: 0 },
                TerminalEvent::AltScreenExited,
            ]
        );
    }

    #[test]
    fn emits_cursor_position_request_for_conpty_handshake() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"\x1b[6n");
        assert_eq!(events, vec![TerminalEvent::CursorPositionRequested]);
    }

    #[test]
    fn treats_single_parameter_cup_as_line_separator_not_tui() {
        let mut parser = VtStreamParser::new();
        let events = parser.advance(b"line one\x1b[Hline two\x1b[5Hmore\n");
        assert!(!events.contains(&TerminalEvent::AltScreenEntered));
    }

    #[test]
    fn parses_in_band_conpty_sentinels_across_split_reads() {
        let mut parser = VtStreamParser::new();
        assert_eq!(parser.advance(b"__BS"), [] as [osc::TerminalEvent; 0]);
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
