//! @file `mod.rs`
//!
//! @version 0.3.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Modular cockpit state machine coordinating prompt editing, blocks, lens, and history.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use bs_core::{
    AnsiStyle, BackendTarget, BlockId, BlockIdGenerator, Clock, CommandBlock, SessionId,
    detect_git_branch,
};
use bs_intellisense::{
    AnalysisResult, AnalyzeRequest, CommandAnalyzer, FlagCache, FlagEntry, HistoryEntry,
    HistoryStore,
};
use bs_plugin::{BlockAnnotation, PromptSegment};

use crate::error::UiError;

mod blocks;
mod prompt;

// ---------- CONSTANTS
/// Maximum number of flag suggestions shown inside the Argument Lens popover.
pub(super) const MAX_LENS_ENTRIES: usize = 6;

/// Maximum `FTS5` search matches displayed in the history overlay.
pub(super) const MAX_SEARCH_RESULTS: usize = 5;

/// Maximum recent history commands cached for `Up`/`Down` prompt cycling.
pub(super) const MAX_RECENT_HISTORY: usize = 200;

// ---------- TYPES
/// Active `PTY` output capture and `TUI` pass-through state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum StreamMode {
    #[default]
    Idle,
    CapturingBlock,
    AltScreenTui,
}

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
    /// Delete the word immediately before the caret (`Ctrl+Backspace` / `Ctrl+W`).
    DeleteWordBack,
    /// Clear prompt contents before the caret (`Ctrl+U`).
    ClearToStart,
    /// Clear prompt contents after the caret (`Ctrl+K`).
    ClearToEnd,
    /// Clear the entire prompt line.
    ClearPrompt,
    /// Move the caret one character left.
    MoveLeft,
    /// Move the caret one character right.
    MoveRight,
    /// Move the caret one word left (`Ctrl+Left`).
    MoveWordLeft,
    /// Move the caret one word right (`Ctrl+Right`).
    MoveWordRight,
    /// Move the caret to the start of the prompt.
    MoveHome,
    /// Move the caret to the end of the prompt.
    MoveEnd,
    /// Accept the inline ghost completion (`Tab` / `Right` at end).
    AcceptGhost,
    /// Cycle backward into older command history (`Up`).
    HistoryPrev,
    /// Cycle forward toward newer command history / unsent draft (`Down`).
    HistoryNext,
    /// Focus the previous command block (`Ctrl+Up`).
    FocusPrevBlock,
    /// Focus the next command block (`Ctrl+Down`).
    FocusNextBlock,
    /// Toggle pinning the focused block to the Telemetry Dock (`Ctrl+P`).
    TogglePinFocused,
    /// Toggle full output expansion on the focused block (`Ctrl+E`).
    ToggleExpandFocused,
    /// Toggle the `FTS5` history search overlay (`Ctrl+R`).
    ToggleHistorySearch,
    /// Move selection up or down inside the open `Ctrl+R` search overlay.
    MoveSearchSelection(isize),
    /// Populate prompt with the currently highlighted `Ctrl+R` result.
    ApplySearchSelection,
    /// Dismiss Argument Lens or history search (`Esc`).
    DismissOverlay,
    /// Scroll the main block canvas vertically in pixels.
    ScrollBy(f32),
}

/// Complete mutable application model for the `BeaudyShell` GPU cockpit.
pub struct CockpitState {
    pub(super) session_id: SessionId,
    pub(super) id_gen: BlockIdGenerator,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) active_backend: BackendTarget,
    pub(super) cwd: PathBuf,
    pub(super) git_branch: Option<String>,
    pub(super) blocks: Vec<CommandBlock>,
    pub(super) focused_block: Option<usize>,
    pub(super) active_running_block: Option<BlockId>,
    pub(super) stream_mode: StreamMode,
    pub(super) active_output_style: AnsiStyle,
    pub(super) prompt: String,
    pub(super) cursor_byte: usize,
    pub(super) ghost_text: Option<String>,
    pub(super) analyzer: CommandAnalyzer,
    pub(super) analysis: AnalysisResult,
    pub(super) flag_cache: FlagCache,
    pub(super) argument_lens: Option<ArgumentLensState>,
    pub(super) history: HistoryStore,
    pub(super) recent_commands: Vec<String>,
    pub(super) history_index: Option<usize>,
    pub(super) history_draft: String,
    pub(super) history_search_open: bool,
    pub(super) search_results: Vec<HistoryEntry>,
    pub(super) search_selected: usize,
    pub(super) scroll_offset_px: f32,
    pub(super) auto_follow_scroll: bool,
    pub(super) last_copied_stdout: Option<String>,
    pub(super) status_notice: Option<String>,
    pub(super) plugin_segments: Vec<PromptSegment>,
    pub(super) block_annotations: HashMap<u64, BlockAnnotation>,
    pub(super) last_finished_block: Option<BlockId>,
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
        let recent_commands = history
            .recent_commands(MAX_RECENT_HISTORY)
            .unwrap_or_default();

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
            stream_mode: StreamMode::Idle,
            active_output_style: AnsiStyle::default(),
            prompt: String::new(),
            cursor_byte: 0,
            ghost_text: None,
            analyzer,
            analysis,
            flag_cache: FlagCache::with_builtin_seeds(),
            argument_lens: None,
            history,
            recent_commands,
            history_index: None,
            history_draft: String::new(),
            history_search_open: false,
            search_results: Vec::new(),
            search_selected: 0,
            scroll_offset_px: 0.0,
            auto_follow_scroll: true,
            last_copied_stdout: None,
            status_notice: None,
            plugin_segments: Vec::new(),
            block_annotations: HashMap::new(),
            last_finished_block: None,
        })
    }

    /// Returns the active shell backend.
    #[must_use]
    pub const fn active_backend(&self) -> &BackendTarget {
        &self.active_backend
    }

    /// Switches the active backend and refreshes live syntax/ghost hints.
    pub fn set_backend(&mut self, backend: BackendTarget) {
        self.active_backend = backend;
        self.refresh_intellisense();
    }

    /// Returns `true` when a command is actively running in a child backend.
    #[must_use]
    pub const fn is_running(&self) -> bool {
        self.active_running_block.is_some()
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

    /// Returns the currently highlighted row index inside the `Ctrl+R` overlay.
    #[must_use]
    pub const fn search_selected_index(&self) -> usize {
        self.search_selected
    }

    /// Returns `true` when raw `TUI` pass-through mode is active (`\x1b[?1049h`).
    #[must_use]
    pub const fn alt_screen_active(&self) -> bool {
        matches!(self.stream_mode, StreamMode::AltScreenTui)
    }

    /// Returns the current vertical scroll offset in logical pixels.
    #[must_use]
    pub const fn scroll_offset_px(&self) -> f32 {
        self.scroll_offset_px
    }

    /// Returns whether new commands/output keep the viewport pinned to the bottom.
    #[must_use]
    pub const fn auto_follow_scroll(&self) -> bool {
        self.auto_follow_scroll
    }

    /// Returns the last status notice shown to the user, if any.
    #[must_use]
    pub fn status_notice(&self) -> Option<&str> {
        self.status_notice.as_deref()
    }

    /// Returns the most recently copied `stdout` string.
    #[must_use]
    pub fn last_copied_stdout(&self) -> Option<&str> {
        self.last_copied_stdout.as_deref()
    }

    /// Returns active plugin prompt segments rendered in the cockpit header.
    #[must_use]
    pub fn plugin_segments(&self) -> &[PromptSegment] {
        &self.plugin_segments
    }

    /// Replaces cached plugin prompt segments.
    pub fn set_plugin_segments(&mut self, segments: Vec<PromptSegment>) {
        self.plugin_segments = segments;
    }

    /// Returns the plugin annotation attached to `block_id`, if any.
    #[must_use]
    pub fn block_annotation(&self, block_id: BlockId) -> Option<&BlockAnnotation> {
        self.block_annotations.get(&block_id.get())
    }

    /// Takes the most recently finished block ready for plugin annotation.
    pub fn take_last_finished_block(&mut self) -> Option<CommandBlock> {
        let id = self.last_finished_block.take()?;
        self.blocks.iter().find(|b| b.id == id).cloned()
    }

    /// Attaches a plugin annotation badge to `block_id`.
    pub fn set_block_annotation(&mut self, block_id: BlockId, annotation: BlockAnnotation) {
        self.block_annotations.insert(block_id.get(), annotation);
    }

    /// Returns a mutable reference to the underlying [`FlagCache`].
    pub fn flag_cache_mut(&mut self) -> &mut FlagCache {
        &mut self.flag_cache
    }

    /// Applies a [`CockpitAction`] transition.
    pub fn apply(&mut self, action: CockpitAction) {
        match action {
            CockpitAction::InsertChar(ch) => self.insert_char(ch),
            CockpitAction::Backspace => self.backspace(),
            CockpitAction::Delete => self.delete_forward(),
            CockpitAction::DeleteWordBack => self.delete_word_back(),
            CockpitAction::ClearToStart => self.clear_to_start(),
            CockpitAction::ClearToEnd => self.clear_to_end(),
            CockpitAction::ClearPrompt => self.clear_prompt(),
            CockpitAction::MoveLeft => self.move_left(),
            CockpitAction::MoveRight => self.move_right(),
            CockpitAction::MoveWordLeft => self.move_word_left(),
            CockpitAction::MoveWordRight => self.move_word_right(),
            CockpitAction::MoveHome => {
                self.cursor_byte = 0;
                self.refresh_intellisense();
            }
            CockpitAction::MoveEnd => {
                self.cursor_byte = self.prompt.len();
                self.refresh_intellisense();
            }
            CockpitAction::AcceptGhost => self.accept_ghost(),
            CockpitAction::HistoryPrev => self.history_prev(),
            CockpitAction::HistoryNext => self.history_next(),
            CockpitAction::FocusPrevBlock => self.focus_prev_block(),
            CockpitAction::FocusNextBlock => self.focus_next_block(),
            CockpitAction::TogglePinFocused => self.toggle_pin_focused(),
            CockpitAction::ToggleExpandFocused => self.toggle_expand_focused(),
            CockpitAction::ToggleHistorySearch => {
                self.history_search_open = !self.history_search_open;
                self.search_selected = 0;
                self.refresh_search_results();
            }
            CockpitAction::MoveSearchSelection(delta) => self.move_search_selection(delta),
            CockpitAction::ApplySearchSelection => self.apply_search_selection(),
            CockpitAction::DismissOverlay => {
                self.argument_lens = None;
                self.history_search_open = false;
            }
            CockpitAction::ScrollBy(delta) => self.scroll_by(delta),
        }
    }
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{Arc, CockpitAction, CockpitState};
    use bs_core::{AnsiColor, AnsiStyle, FakeClock, TerminalEvent};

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
                TerminalEvent::StyleChanged(AnsiStyle {
                    fg: Some(AnsiColor::Green),
                    bold: true,
                }),
                TerminalEvent::Text(String::from("Finished dev target(s)\n")),
                TerminalEvent::CommandFinished { exit_code: 0 },
            ],
        );

        let block = state.blocks().first().ok_or("expected block")?;
        assert_eq!(block.style_spans.len(), 1);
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

    #[test]
    fn cycles_prompt_history_and_restores_unsent_draft() -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock)?;

        for cmd in ["echo one", "echo two"] {
            for ch in cmd.chars() {
                state.apply(CockpitAction::InsertChar(ch));
            }
            let _ = state.submit_command();
        }
        for ch in "draft".chars() {
            state.apply(CockpitAction::InsertChar(ch));
        }

        state.apply(CockpitAction::HistoryPrev);
        assert_eq!(state.prompt_text(), "echo two");
        state.apply(CockpitAction::HistoryPrev);
        assert_eq!(state.prompt_text(), "echo one");
        state.apply(CockpitAction::HistoryNext);
        assert_eq!(state.prompt_text(), "echo two");
        state.apply(CockpitAction::HistoryNext);
        assert_eq!(state.prompt_text(), "draft");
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
