//! @file `state.rs`
//!
//! @version 0.2.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Pure cockpit state machine handling prompt editing, blocks, lens, and history.
//!
//! @since 13/12/2026
//! @updated 13/12/2026

// ---------- IMPORTS
use std::path::PathBuf;
use std::sync::Arc;

use bs_core::{
    BackendTarget, BlockId, BlockIdGenerator, Clock, CommandBlock, CommandStatus, SessionId,
    TerminalEvent, detect_git_branch, wsl_to_windows,
};
use bs_intellisense::{
    AnalysisResult, AnalyzeRequest, CommandAnalyzer, FlagCache, FlagEntry, HistoryEntry,
    HistoryStore, NewBlockRecord,
};

use crate::error::UiError;

// ---------- CONSTANTS
/// Maximum number of flag suggestions shown inside the Argument Lens popover.
const MAX_LENS_ENTRIES: usize = 6;

/// Maximum FTS5 search matches displayed in the history overlay.
const MAX_SEARCH_RESULTS: usize = 5;

// ---------- TYPES
/// State for the border-snapped inline Argument Lens popover.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArgumentLensState {
    /// Command whose flags are being inspected.
    pub command: String,
    /// Current partial flag under the cursor.
    pub flag_prefix: String,
    /// Matching flag help rows.
    pub entries: Vec<FlagEntry>,
    /// Byte offset where the flag token begins.
    pub anchor_byte: usize,
}

/// Dispatched command request handed to the `BackendDriver` by the event loop.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingDispatch {
    /// Block allocated for this command execution.
    pub block_id: BlockId,
    /// Target shell backend.
    pub backend: BackendTarget,
    /// Command text to execute.
    pub command: String,
}

/// High-level user interactions handled by [`CockpitState::apply`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum CockpitAction {
    /// Insert one character at the caret.
    InsertChar(char),
    /// Delete the character before the caret.
    Backspace,
    /// Delete the character after the caret.
    Delete,
    /// Move the caret one character left.
    MoveLeft,
    /// Move the caret one character right.
    MoveRight,
    /// Move the caret to the start of the prompt.
    MoveHome,
    /// Move the caret to the end of the prompt.
    MoveEnd,
    /// Accept the inline ghost completion (`Tab` / `Right` at end / `End`).
    AcceptGhost,
    /// Focus the previous command block (`Ctrl+Up`).
    FocusPrevBlock,
    /// Focus the next command block (`Ctrl+Down`).
    FocusNextBlock,
    /// Toggle pinning the focused block to the Telemetry Dock (`Ctrl+P`).
    TogglePinFocused,
    /// Toggle the `FTS5` history search overlay (`Ctrl+R`).
    ToggleHistorySearch,
    /// Dismiss Argument Lens or history search (`Esc`).
    DismissOverlay,
    /// Scroll the main block canvas vertically in pixels.
    ScrollBy(f32),
}

/// Complete mutable application model for the `BeaudyShell` GPU cockpit.
pub struct CockpitState {
    session_id: SessionId,
    id_gen: BlockIdGenerator,
    clock: Arc<dyn Clock>,
    active_backend: BackendTarget,
    cwd: PathBuf,
    git_branch: Option<String>,
    blocks: Vec<CommandBlock>,
    focused_block: Option<usize>,
    active_running_block: Option<BlockId>,
    capturing_command_output: bool,
    prompt: String,
    cursor_byte: usize,
    ghost_text: Option<String>,
    analyzer: CommandAnalyzer,
    analysis: AnalysisResult,
    flag_cache: FlagCache,
    argument_lens: Option<ArgumentLensState>,
    history: HistoryStore,
    history_search_open: bool,
    search_results: Vec<HistoryEntry>,
    alt_screen_active: bool,
    scroll_offset_px: f32,
    last_copied_stdout: Option<String>,
    status_notice: Option<String>,
}

// ---------- METHODS
impl CockpitState {
    /// Creates a [`CockpitState`] backed by an in-memory history database (useful for tests).
    ///
    /// # Errors
    /// Returns [`UiError`] if `Tree-sitter` or `SQLite` initialization fails.
    pub fn new(clock: Arc<dyn Clock>) -> Result<Self, UiError> {
        let history = HistoryStore::open_in_memory()?;
        Self::with_history(clock, history)
    }

    /// Creates a [`CockpitState`] with an explicit [`HistoryStore`].
    ///
    /// # Errors
    /// Returns [`UiError`] if `Tree-sitter` initialization fails.
    pub fn with_history(clock: Arc<dyn Clock>, history: HistoryStore) -> Result<Self, UiError> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let git_branch = detect_git_branch(&cwd);
        let session_id = SessionId::try_new("main-session")?;
        let active_backend = BackendTarget::default_for_host();
        let mut analyzer = CommandAnalyzer::new()?;
        let analysis = analyzer.analyze(&AnalyzeRequest {
            input: "",
            backend: &active_backend,
            cwd: &cwd,
            cursor_byte: 0,
        });

        Ok(Self {
            session_id,
            id_gen: BlockIdGenerator::new(),
            clock,
            active_backend,
            cwd,
            git_branch,
            blocks: Vec::new(),
            focused_block: None,
            active_running_block: None,
            capturing_command_output: false,
            prompt: String::new(),
            cursor_byte: 0,
            ghost_text: None,
            analyzer,
            analysis,
            flag_cache: FlagCache::with_builtin_seeds(),
            argument_lens: None,
            history,
            history_search_open: false,
            search_results: Vec::new(),
            alt_screen_active: false,
            scroll_offset_px: 0.0,
            last_copied_stdout: None,
            status_notice: None,
        })
    }

    /// Returns the active shell backend.
    #[must_use]
    pub const fn active_backend(&self) -> &BackendTarget {
        &self.active_backend
    }

    /// Returns the current working directory.
    #[must_use]
    pub fn cwd_display(&self) -> String {
        self.cwd.to_string_lossy().into_owned()
    }

    /// Returns the active Git branch if known.
    #[must_use]
    pub fn git_branch(&self) -> Option<&str> {
        self.git_branch.as_deref()
    }

    /// Returns all command blocks in chronological order.
    #[must_use]
    pub fn blocks(&self) -> &[CommandBlock] {
        &self.blocks
    }

    /// Returns the index of the currently focused block, if any.
    #[must_use]
    pub const fn focused_block_index(&self) -> Option<usize> {
        self.focused_block
    }

    /// Returns the current prompt buffer text.
    #[must_use]
    pub fn prompt_text(&self) -> &str {
        &self.prompt
    }

    /// Returns the caret byte index inside [`Self::prompt_text`].
    #[must_use]
    pub const fn cursor_byte(&self) -> usize {
        self.cursor_byte
    }

    /// Returns the inline ghost completion suffix, if any.
    #[must_use]
    pub fn ghost_text(&self) -> Option<&str> {
        self.ghost_text.as_deref()
    }

    /// Returns the latest `Tree-sitter` analysis result.
    #[must_use]
    pub const fn analysis(&self) -> &AnalysisResult {
        &self.analysis
    }

    /// Returns active Argument Lens popover state, if open.
    #[must_use]
    pub const fn argument_lens(&self) -> Option<&ArgumentLensState> {
        self.argument_lens.as_ref()
    }

    /// Returns whether the `FTS5` history search overlay is open.
    #[must_use]
    pub const fn history_search_open(&self) -> bool {
        self.history_search_open
    }

    /// Returns the active `FTS5` search results.
    #[must_use]
    pub fn search_results(&self) -> &[HistoryEntry] {
        &self.search_results
    }

    /// Returns `true` when raw TUI pass-through mode is active (`\x1b[?1049h`).
    #[must_use]
    pub const fn alt_screen_active(&self) -> bool {
        self.alt_screen_active
    }

    /// Returns the current vertical scroll offset in logical pixels.
    #[must_use]
    pub const fn scroll_offset_px(&self) -> f32 {
        self.scroll_offset_px
    }

    /// Returns the last status notice shown to the user, if any.
    #[must_use]
    pub fn status_notice(&self) -> Option<&str> {
        self.status_notice.as_deref()
    }

    /// Inserts a single character at the caret and refreshes syntax/lens/history hints.
    pub fn insert_char(&mut self, ch: char) {
        self.prompt.insert(self.cursor_byte, ch);
        self.cursor_byte += ch.len_utf8();
        self.refresh_intellisense();
        if ch == ' ' {
            self.argument_lens = None;
        }
    }

    /// Applies a [`CockpitAction`] transition.
    pub fn apply(&mut self, action: CockpitAction) {
        match action {
            CockpitAction::InsertChar(ch) => self.insert_char(ch),
            CockpitAction::Backspace => self.backspace(),
            CockpitAction::Delete => self.delete_forward(),
            CockpitAction::MoveLeft => self.move_left(),
            CockpitAction::MoveRight => self.move_right(),
            CockpitAction::MoveHome => {
                self.cursor_byte = 0;
                self.refresh_intellisense();
            }
            CockpitAction::MoveEnd => {
                self.cursor_byte = self.prompt.len();
                self.refresh_intellisense();
            }
            CockpitAction::AcceptGhost => self.accept_ghost(),
            CockpitAction::FocusPrevBlock => self.focus_prev_block(),
            CockpitAction::FocusNextBlock => self.focus_next_block(),
            CockpitAction::TogglePinFocused => self.toggle_pin_focused(),
            CockpitAction::ToggleHistorySearch => {
                self.history_search_open = !self.history_search_open;
                self.refresh_search_results();
            }
            CockpitAction::DismissOverlay => {
                self.argument_lens = None;
                self.history_search_open = false;
            }
            CockpitAction::ScrollBy(delta) => {
                self.scroll_offset_px = (self.scroll_offset_px + delta).max(0.0);
            }
        }
    }

    /// Submits the prompt (resolving explicit prefixes like `wsl:`) and allocates a block.
    #[must_use]
    pub fn submit_command(&mut self) -> Option<PendingDispatch> {
        let raw = self.prompt.trim().to_string();
        if raw.is_empty() {
            return None;
        }

        let (target_backend, command) = match BackendTarget::parse_prefix(&raw) {
            Some((target, rest)) => (target, rest.to_string()),
            None => (self.active_backend.clone(), raw),
        };
        if command.is_empty() {
            return None;
        }
        if command.eq_ignore_ascii_case("clear") || command.eq_ignore_ascii_case("cls") {
            self.clear_blocks();
            return None;
        }

        self.active_backend = target_backend.clone();
        Some(self.dispatch_internal(target_backend, command))
    }

    /// Routes the current prompt through the cross-backend pill (`Ctrl+Enter`).
    #[must_use]
    pub fn route_cross_backend(&mut self) -> Option<PendingDispatch> {
        let suggestion = self.analysis.routing.clone()?;
        self.active_backend = suggestion.target.clone();
        Some(self.dispatch_internal(suggestion.target, suggestion.translated_command))
    }

    /// Copies clean `stdout` from the focused block (`Ctrl+Shift+C`) and returns it.
    #[must_use]
    pub fn copy_focused_stdout(&mut self) -> Option<String> {
        let idx = self.focused_block?;
        let block = self.blocks.get(idx)?;
        let clean = block.clean_stdout();
        self.last_copied_stdout = Some(clean.clone());
        let notice = format!(
            "Copied {} bytes from block #{}",
            clean.len(),
            block.id.get()
        );
        self.status_notice = Some(notice);
        Some(clean)
    }

    /// Returns the most recently copied `stdout` string (for assertions without system clipboard).
    #[must_use]
    pub fn last_copied_stdout(&self) -> Option<&str> {
        self.last_copied_stdout.as_deref()
    }

    /// Applies incoming parsed PTY events for `backend` to the active block and state.
    pub fn handle_terminal_events(&mut self, _backend: &BackendTarget, events: &[TerminalEvent]) {
        for event in events {
            match event {
                TerminalEvent::CommandExecuted => {
                    self.capturing_command_output = true;
                    if let Some(target_id) = self.active_running_block
                        && let Some(block) = self.blocks.iter_mut().find(|b| b.id == target_id)
                    {
                        block.output.clear();
                    }
                }
                TerminalEvent::Text(chunk) => {
                    if self.capturing_command_output || self.alt_screen_active {
                        self.append_to_active_block(chunk);
                    }
                }
                TerminalEvent::CommandFinished { exit_code } => {
                    self.capturing_command_output = false;
                    self.alt_screen_active = false;
                    self.finish_active_block(*exit_code);
                }
                TerminalEvent::WorkingDirectoryChanged(new_cwd) => {
                    let host_path = if cfg!(windows) && new_cwd.starts_with('/') {
                        PathBuf::from(wsl_to_windows(new_cwd))
                    } else {
                        PathBuf::from(new_cwd)
                    };
                    self.git_branch = detect_git_branch(&host_path);
                    self.cwd = PathBuf::from(new_cwd);
                }
                TerminalEvent::AltScreenEntered => {
                    tracing::debug!("alt screen entered");
                    self.alt_screen_active = true;
                }
                TerminalEvent::AltScreenExited => {
                    tracing::debug!("alt screen exited");
                    self.alt_screen_active = false;
                }
                _ => {}
            }
        }
    }

    /// Clears unpinned canvas blocks (`clear` / `cls`) and resets scroll offset.
    pub fn clear_blocks(&mut self) {
        self.blocks.retain(|b| b.pinned);
        self.focused_block = None;
        self.scroll_offset_px = 0.0;
        self.prompt.clear();
        self.cursor_byte = 0;
        self.argument_lens = None;
        self.history_search_open = false;
        self.refresh_intellisense();
    }

    /// Records a backend spawn/exit failure message directly onto the running block.
    pub fn mark_active_block_error(&mut self, message: &str) {
        self.capturing_command_output = false;
        self.append_to_active_block(message);
        self.finish_active_block(1);
    }

    /// Returns a reference to the underlying [`FlagCache`] for help ingestion.
    pub fn flag_cache_mut(&mut self) -> &mut FlagCache {
        &mut self.flag_cache
    }

    /// Internal helper creating the block, clearing the prompt, and returning a dispatch request.
    fn dispatch_internal(&mut self, backend: BackendTarget, command: String) -> PendingDispatch {
        let id = self.id_gen.next_id();
        let mut block = CommandBlock::new(
            id,
            self.session_id.clone(),
            backend.clone(),
            command.clone(),
        );
        block.cwd = self.cwd_display();
        block.git_branch.clone_from(&self.git_branch);
        block.started_at_ms = self.clock.now_unix_ms();

        self.blocks.push(block);
        let idx = self.blocks.len().saturating_sub(1);
        self.focused_block = Some(idx);
        self.active_running_block = Some(id);
        self.capturing_command_output = false;
        self.status_notice = None;

        self.prompt.clear();
        self.cursor_byte = 0;
        self.argument_lens = None;
        self.history_search_open = false;
        self.refresh_intellisense();

        PendingDispatch {
            block_id: id,
            backend,
            command,
        }
    }

    /// Appends text to the currently running block (or creates one if detached output arrives).
    fn append_to_active_block(&mut self, chunk: &str) {
        if let Some(target_id) = self.active_running_block
            && let Some(block) = self.blocks.iter_mut().find(|b| b.id == target_id)
        {
            block.append_output(chunk);
        }
    }

    /// Finalizes the active block and persists it to `SQLite` `FTS5`.
    fn finish_active_block(&mut self, exit_code: i32) {
        let Some(target_id) = self.active_running_block.take() else {
            return;
        };
        let now_ms = self.clock.now_unix_ms();
        let Some(block) = self.blocks.iter_mut().find(|b| b.id == target_id) else {
            return;
        };
        if matches!(block.status, CommandStatus::Running) {
            block.finish(exit_code, now_ms);
        }

        let record = NewBlockRecord {
            session_id: block.session_id.as_str(),
            ts_start: i64::try_from(block.started_at_ms).unwrap_or(i64::MAX),
            duration_ms: i64::try_from(block.duration_ms).unwrap_or(i64::MAX),
            backend: &block.backend.stable_id(),
            cwd: &block.cwd,
            git_branch: block.git_branch.as_deref(),
            command_text: &block.command_text,
            exit_code,
            output_preview: &block.output,
        };
        if let Err(err) = self.history.record_block(&record) {
            tracing::warn!(error = %err, "failed to persist command block to SQLite history");
        }
    }

    /// Recomputes `Tree-sitter` spans, ghost suggestion, and Argument Lens after a prompt edit.
    fn refresh_intellisense(&mut self) {
        self.analysis = self.analyzer.analyze(&AnalyzeRequest {
            input: &self.prompt,
            backend: &self.active_backend,
            cwd: &self.cwd,
            cursor_byte: self.cursor_byte,
        });

        let backend_id = self.active_backend.stable_id();
        self.ghost_text = self
            .history
            .ghost_suggestion(&self.prompt, Some(&backend_id))
            .ok()
            .flatten()
            .and_then(|full| full.strip_prefix(&self.prompt).map(ToString::to_string));

        self.argument_lens = self.analysis.active_flag.as_ref().and_then(|active| {
            let entries =
                self.flag_cache
                    .lookup(&active.command, &active.flag_prefix, MAX_LENS_ENTRIES);
            if entries.is_empty() {
                None
            } else {
                Some(ArgumentLensState {
                    command: active.command.clone(),
                    flag_prefix: active.flag_prefix.clone(),
                    entries,
                    anchor_byte: active.byte_range.start,
                })
            }
        });

        if self.history_search_open {
            self.refresh_search_results();
        }
    }

    /// Updates `FTS5` search results from the current prompt query.
    fn refresh_search_results(&mut self) {
        self.search_results = self
            .history
            .search_fts(&self.prompt, MAX_SEARCH_RESULTS)
            .unwrap_or_default();
    }

    /// Deletes the UTF-8 scalar immediately preceding `cursor_byte`.
    fn backspace(&mut self) {
        if self.cursor_byte == 0 {
            return;
        }
        if let Some(before) = self.prompt.get(..self.cursor_byte)
            && let Some((prev_idx, _)) = before.char_indices().next_back()
        {
            self.prompt.remove(prev_idx);
            self.cursor_byte = prev_idx;
            self.refresh_intellisense();
        }
    }

    /// Deletes the UTF-8 scalar at `cursor_byte`.
    fn delete_forward(&mut self) {
        if self.cursor_byte >= self.prompt.len() {
            return;
        }
        let _ = self.prompt.remove(self.cursor_byte);
        self.refresh_intellisense();
    }

    /// Moves caret one UTF-8 scalar left.
    fn move_left(&mut self) {
        if let Some(before) = self.prompt.get(..self.cursor_byte)
            && let Some((prev_idx, _)) = before.char_indices().next_back()
        {
            self.cursor_byte = prev_idx;
            self.refresh_intellisense();
        }
    }

    /// Moves caret one UTF-8 scalar right (or accepts ghost text when at end).
    fn move_right(&mut self) {
        if self.cursor_byte >= self.prompt.len() {
            self.accept_ghost();
            return;
        }
        if let Some(after) = self.prompt.get(self.cursor_byte..)
            && let Some(ch) = after.chars().next()
        {
            self.cursor_byte += ch.len_utf8();
            self.refresh_intellisense();
        }
    }

    /// Accepts inline ghost completion if available.
    fn accept_ghost(&mut self) {
        if let Some(suffix) = self.ghost_text.take() {
            self.prompt.push_str(&suffix);
            self.cursor_byte = self.prompt.len();
            self.refresh_intellisense();
        }
    }

    /// Moves keyboard focus to the previous block (`Ctrl+Up`).
    fn focus_prev_block(&mut self) {
        if self.blocks.is_empty() {
            self.focused_block = None;
            return;
        }
        self.focused_block = Some(match self.focused_block {
            Some(idx) => idx.saturating_sub(1),
            None => self.blocks.len().saturating_sub(1),
        });
    }

    /// Moves keyboard focus to the next block (`Ctrl+Down`).
    fn focus_next_block(&mut self) {
        if self.blocks.is_empty() {
            self.focused_block = None;
            return;
        }
        let last = self.blocks.len().saturating_sub(1);
        self.focused_block = Some(match self.focused_block {
            Some(idx) => (idx + 1).min(last),
            None => 0,
        });
    }

    /// Pins or unpins the currently focused block (`Ctrl+P`).
    fn toggle_pin_focused(&mut self) {
        if let Some(idx) = self.focused_block
            && let Some(block) = self.blocks.get_mut(idx)
        {
            block.pinned = !block.pinned;
        }
    }
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{Arc, CockpitAction, CockpitState, TerminalEvent};
    use bs_core::FakeClock;

    // HAPPY PATH
    #[test]
    fn executes_command_records_history_and_suggests_ghost_completion()
    -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock.clone())?;

        for ch in "cargo check --workspace".chars() {
            state.apply(CockpitAction::InsertChar(ch));
        }
        let dispatch = state
            .submit_command()
            .ok_or("expected pending command dispatch")?;

        clock.advance(184);
        state.handle_terminal_events(
            &dispatch.backend,
            &[
                TerminalEvent::Text(String::from("startup noise")),
                TerminalEvent::CommandExecuted,
                TerminalEvent::Text(String::from("Finished dev target(s)\n")),
                TerminalEvent::CommandFinished { exit_code: 0 },
            ],
        );

        let copied = state
            .copy_focused_stdout()
            .ok_or("expected copied stdout")?;
        assert_eq!(copied, "Finished dev target(s)");

        for ch in "cargo ch".chars() {
            state.apply(CockpitAction::InsertChar(ch));
        }
        assert_eq!(state.ghost_text(), Some("eck --workspace"));
        state.apply(CockpitAction::AcceptGhost);
        assert_eq!(state.prompt_text(), "cargo check --workspace");
        Ok(())
    }

    // EDGE CASES
    #[test]
    fn argument_lens_opens_on_flag_and_dismisses_on_space() -> Result<(), Box<dyn std::error::Error>>
    {
        let clock = Arc::new(FakeClock::new(500));
        let mut state = CockpitState::new(clock)?;

        for ch in "tar -x".chars() {
            state.apply(CockpitAction::InsertChar(ch));
        }
        assert!(state.argument_lens().is_some());

        state.apply(CockpitAction::InsertChar(' '));
        assert!(state.argument_lens().is_none());
        Ok(())
    }
}
