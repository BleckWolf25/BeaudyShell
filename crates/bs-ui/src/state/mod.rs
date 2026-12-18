//! @file `mod.rs`
//!
//! @version 0.3.4
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Modular cockpit state machine coordinating prompt editing, blocks, selection, and history.
//!
//! @since 14/12/2026
//! @updated 18/12/2026

// ---------- IMPORTS
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bs_core::{
    AnsiStyle, BackendTarget, BlockId, BlockIdGenerator, Clock, CommandBlock, MouseReporting,
    SessionId, detect_git_branch,
};
use bs_intellisense::{
    AnalysisResult, AnalyzeRequest, CommandAnalyzer, FlagCache, FlagEntry, HistoryEntry,
    HistoryStore,
};
use bs_plugin::{BlockAnnotation, PromptSegment};

use crate::error::UiError;
use crate::theme::Typography;

mod blocks;
mod meta;
mod prompt;

pub(crate) use meta::SHORTCUTS;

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

/// Active mouse/keyboard text selection in either the prompt or a block output buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TextSelection {
    /// Byte selection inside [`CockpitState::prompt_text`].
    Prompt {
        /// Selection start byte offset.
        anchor: usize,
        /// Active drag/caret byte offset.
        focus: usize,
    },
    /// Byte selection inside a specific block's `output` buffer.
    BlockOutput {
        /// Index into [`CockpitState::blocks`].
        block_index: usize,
        /// Selection start byte offset.
        anchor: usize,
        /// Active drag byte offset.
        focus: usize,
    },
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
    /// Currently highlighted row index inside `entries`.
    pub selected: usize,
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
    /// Delete the character (or active selection) before the caret.
    Backspace,
    /// Delete the character (or active selection) after the caret.
    Delete,
    /// Delete the word immediately before the caret (`Ctrl+Backspace` / `Ctrl+W`).
    DeleteWordBack,
    /// Clear prompt contents before the caret (`Ctrl+U`).
    ClearToStart,
    /// Clear prompt contents after the caret (`Ctrl+K`).
    ClearToEnd,
    /// Clear the entire prompt line.
    ClearPrompt,
    /// Select all text in the prompt (`Ctrl+A`).
    SelectAllPrompt,
    /// Move the caret one character left.
    MoveLeft,
    /// Move the caret one character right.
    MoveRight,
    /// Extend prompt selection one character left (`Shift+Left`).
    ExtendPromptLeft,
    /// Extend prompt selection one character right (`Shift+Right`).
    ExtendPromptRight,
    /// Extend prompt selection to the start of the prompt (`Shift+Home`).
    ExtendPromptHome,
    /// Extend prompt selection to the end of the prompt (`Shift+End`).
    ExtendPromptEnd,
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
    /// Populate the prompt from the highlighted `Ctrl+R` result and execute it (`Tab`).
    SearchFillAndExecute,
    /// Move the highlighted row up or down inside the open Argument Lens.
    MoveLensSelection(isize),
    /// Insert the highlighted Argument Lens flag into the prompt (`Tab`).
    AcceptLensSelection,
    /// Dismiss Argument Lens, history search, or active text selection (`Esc`).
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
    pub(super) selection: Option<TextSelection>,
    pub(super) ghost_text: Option<String>,
    pub(super) analyzer: CommandAnalyzer,
    pub(super) analysis: AnalysisResult,
    pub(super) flag_cache: FlagCache,
    pub(super) argument_lens: Option<ArgumentLensState>,
    /// Flag prefix whose lens the user explicitly dismissed (Tab-accept or `Esc`).
    pub(super) lens_dismissed_prefix: Option<String>,
    pub(super) help_scrape_queued: Vec<String>,
    pub(super) help_scrape_inflight: HashSet<String>,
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
    pub(super) typography: Typography,
    pub(super) wsl_distros: Vec<String>,
    pub(super) mouse_reporting: MouseReporting,
    /// Titles of every open cockpit tab, indexed by tab-strip slot.
    ///
    /// The list is mirrored into whichever tab currently owns the focus so that
    /// layout and rendering always see the whole strip from the active state.
    pub(super) tab_titles: Vec<String>,
    /// Strip slot of the focused tab inside [`Self::tab_titles`].
    pub(super) active_tab: usize,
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
        let tab_titles = vec![active_backend.tab_label()];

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
            selection: None,
            ghost_text: None,
            analyzer,
            analysis,
            flag_cache: FlagCache::with_builtin_seeds(),
            argument_lens: None,
            lens_dismissed_prefix: None,
            help_scrape_queued: Vec::new(),
            help_scrape_inflight: HashSet::new(),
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
            typography: Typography::DEFAULT,
            wsl_distros: Vec::new(),
            mouse_reporting: MouseReporting::default(),
            tab_titles,
            active_tab: 0,
        })
    }

    /// Returns the active shell backend.
    #[must_use]
    pub const fn active_backend(&self) -> &BackendTarget {
        &self.active_backend
    }

    /// Switches the active backend and refreshes live syntax/ghost hints.
    ///
    /// The focused tab's strip title follows the backend so a tab keeps naming
    /// the shell it is actually driving.
    pub fn set_backend(&mut self, backend: BackendTarget) {
        if let Some(title) = self.tab_titles.get_mut(self.active_tab) {
            *title = backend.tab_label();
        }
        self.active_backend = backend;
        self.refresh_intellisense();
    }

    /// Returns `true` when a command is actively running in a child backend.
    #[must_use]
    pub const fn is_running(&self) -> bool {
        self.active_running_block.is_some()
    }

    /// Returns the current working directory as a [`Path`].
    #[must_use]
    pub fn cwd_path(&self) -> &Path {
        &self.cwd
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

    /// Returns active text selection state, if any.
    #[must_use]
    pub const fn selection(&self) -> Option<TextSelection> {
        self.selection
    }

    /// Returns the non-empty prompt byte selection range when prompt text is selected.
    #[must_use]
    pub fn prompt_selection_range(&self) -> Option<Range<usize>> {
        if let Some(TextSelection::Prompt { anchor, focus }) = self.selection {
            let (s, e) = ordered_range(anchor, focus, self.prompt.len());
            if s < e {
                return Some(s..e);
            }
        }
        None
    }

    /// Returns the non-empty byte selection range inside block `block_index`'s `output`.
    #[must_use]
    pub fn block_selection_range(&self, block_index: usize) -> Option<Range<usize>> {
        if let Some(TextSelection::BlockOutput {
            block_index: idx,
            anchor,
            focus,
        }) = self.selection
            && idx == block_index
            && let Some(block) = self.blocks.get(idx)
        {
            let (s, e) = ordered_range(anchor, focus, block.output.len());
            if s < e {
                return Some(s..e);
            }
        }
        None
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

    /// Returns the pointer-reporting configuration the active `TUI` requested.
    #[must_use]
    pub const fn mouse_reporting(&self) -> MouseReporting {
        self.mouse_reporting
    }

    /// Returns the tab-strip titles of every open cockpit tab, in strip order.
    #[must_use]
    pub fn tab_titles(&self) -> &[String] {
        &self.tab_titles
    }

    /// Returns the strip slot of the focused tab inside [`Self::tab_titles`].
    #[must_use]
    pub const fn active_tab(&self) -> usize {
        self.active_tab
    }

    /// Replaces the tab strip model with `titles`, focusing `active`.
    ///
    /// An out-of-range `active` is clamped to the last slot so a stale index can
    /// never leave the strip pointing past the end of `titles`.
    pub fn set_tabs(&mut self, titles: Vec<String>, active: usize) {
        if titles.is_empty() {
            return;
        }
        self.active_tab = active.min(titles.len() - 1);
        self.tab_titles = titles;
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

    /// Returns the active typography scale used for layout and rendering metrics.
    #[must_use]
    pub const fn typography(&self) -> &Typography {
        &self.typography
    }

    /// Replaces the typography scale and invalidates cached layout geometry.
    pub fn set_typography(&mut self, typography: Typography) {
        self.typography = typography;
    }

    /// Returns the ordered list of selectable backends, including configured `WSL` distros.
    #[must_use]
    pub fn available_backends(&self) -> Vec<BackendTarget> {
        let mut targets = BackendTarget::all_for_host();
        if !self.wsl_distros.is_empty() {
            // Named distros replace the generic `"default"` pill.
            targets.retain(
                |target| !matches!(target, BackendTarget::Wsl { distro } if distro == "default"),
            );
        }
        for distro in &self.wsl_distros {
            let target = BackendTarget::Wsl {
                distro: distro.clone(),
            };
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        targets
    }

    /// Replaces the configured `WSL` distribution names shown in the backend picker.
    pub fn set_wsl_distros(&mut self, distros: Vec<String>) {
        self.wsl_distros = distros;
    }

    /// Drains queued `--help` scrape requests, marking them in-flight to avoid duplicate spawns.
    pub fn take_pending_help_scrapes(&mut self) -> Vec<String> {
        let queued = std::mem::take(&mut self.help_scrape_queued);
        self.help_scrape_inflight.extend(queued.iter().cloned());
        if let Some(first) = queued.first() {
            self.status_notice = Some(format!("Scraping --help for {first}..."));
        }
        queued
    }

    /// Applies scraped `--help` entries and re-opens the Argument Lens when the command is active.
    pub fn apply_help_scrape_result(&mut self, command: &str, entries: Vec<FlagEntry>) {
        self.help_scrape_inflight.remove(command);
        if !entries.is_empty() {
            self.flag_cache.insert_entries(command, entries);
        }
        self.refresh_intellisense();
    }

    /// Records a failed `--help` scrape so the command can be retried on the next keystroke.
    pub fn abandon_help_scrape(&mut self, command: &str) {
        self.help_scrape_inflight.remove(command);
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
            CockpitAction::SelectAllPrompt => self.select_all_prompt(),
            CockpitAction::MoveLeft => self.move_left(),
            CockpitAction::MoveRight => self.move_right(),
            CockpitAction::ExtendPromptLeft => self.extend_prompt_left(),
            CockpitAction::ExtendPromptRight => self.extend_prompt_right(),
            CockpitAction::ExtendPromptHome => self.extend_prompt_home(),
            CockpitAction::ExtendPromptEnd => self.extend_prompt_end(),
            CockpitAction::MoveWordLeft => self.move_word_left(),
            CockpitAction::MoveWordRight => self.move_word_right(),
            CockpitAction::MoveHome => {
                self.selection = None;
                self.cursor_byte = 0;
                self.refresh_intellisense();
            }
            CockpitAction::MoveEnd => {
                self.selection = None;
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
            CockpitAction::SearchFillAndExecute => {}
            CockpitAction::MoveLensSelection(delta) => self.move_lens_selection(delta),
            CockpitAction::AcceptLensSelection => self.accept_lens_selection(),
            CockpitAction::DismissOverlay => {
                // Keep the lens closed until the flag prefix changes again.
                self.lens_dismissed_prefix = self
                    .analysis
                    .active_flag
                    .as_ref()
                    .map(|active| active.flag_prefix.clone());
                self.argument_lens = None;
                self.history_search_open = false;
                self.selection = None;
            }
            CockpitAction::ScrollBy(delta) => self.scroll_by(delta),
        }
    }
}

// ---------- FUNCTIONS
/// Returns normalized `(start, end)` clamped to `max_len`.
pub(super) fn ordered_range(anchor: usize, focus: usize, max_len: usize) -> (usize, usize) {
    let a = anchor.min(max_len);
    let b = focus.min(max_len);
    if a <= b { (a, b) } else { (b, a) }
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{Arc, CockpitAction, CockpitState};
    use bs_core::{AnsiColor, AnsiStyle, BackendTarget, FakeClock, TerminalEvent};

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
    fn beaudy_prompt_lines_complete_their_own_built_ins() -> Result<(), Box<dyn std::error::Error>>
    {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock)?;

        for ch in "beaudy:he".chars() {
            state.apply(CockpitAction::InsertChar(ch));
        }
        assert_eq!(state.ghost_text(), Some("lp"));
        state.apply(CockpitAction::AcceptGhost);
        assert_eq!(state.prompt_text(), "beaudy:help");

        // Once `help` carries its argument the topic list completes instead;
        // history and path completion stand down on `beaudy:` lines.
        for ch in " t".chars() {
            state.apply(CockpitAction::InsertChar(ch));
        }
        assert_eq!(state.ghost_text(), Some("heme"));
        Ok(())
    }

    #[test]
    fn select_all_and_paste_replaces_prompt_and_copies_block_selection()
    -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock)?;

        state.insert_str("echo old");
        state.apply(CockpitAction::SelectAllPrompt);
        assert_eq!(state.selected_text().as_deref(), Some("echo old"));

        state.insert_str("echo new\n");
        assert_eq!(state.prompt_text(), "echo new");

        let dispatch = state.submit_command().ok_or("expected dispatch")?;
        state.handle_terminal_events(
            &dispatch.backend,
            &[
                TerminalEvent::CommandExecuted,
                TerminalEvent::Text(String::from("alpha beta gamma\n")),
                TerminalEvent::CommandFinished { exit_code: 0 },
            ],
        );

        state.begin_block_selection(0, 6);
        state.update_selection_focus(10);
        let copied = state
            .copy_active_selection()
            .ok_or("expected selected slice")?;
        assert_eq!(copied, "beta");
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

    #[test]
    fn lens_selection_moves_and_tab_inserts_highlighted_flag()
    -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(500));
        let mut state = CockpitState::new(clock)?;

        for ch in "tar -".chars() {
            state.apply(CockpitAction::InsertChar(ch));
        }
        let lens = state.argument_lens().ok_or("expected open lens")?;
        assert!(lens.entries.len() >= 3, "tar seed flags should match '-'");

        state.apply(CockpitAction::MoveLensSelection(2));
        let selected_flag = state.argument_lens().ok_or("expected open lens")?.entries[2]
            .flag
            .clone();

        state.apply(CockpitAction::AcceptLensSelection);
        assert_eq!(state.prompt_text(), format!("tar {selected_flag}"));
        assert_eq!(state.cursor_byte(), state.prompt_text().len());
        assert!(state.argument_lens().is_none());
        Ok(())
    }

    #[test]
    fn history_search_tab_fills_and_executes() -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(500));
        let mut state = CockpitState::new(clock)?;

        for ch in "echo history-tab-marker".chars() {
            state.apply(CockpitAction::InsertChar(ch));
        }
        let dispatch = state.submit_command().ok_or("expected dispatch")?;
        // FTS5 history rows are written when the block finishes; simulate completion.
        state.handle_terminal_events(
            &dispatch.backend,
            &[
                TerminalEvent::CommandExecuted,
                TerminalEvent::CommandFinished { exit_code: 0 },
            ],
        );
        state.apply(CockpitAction::ToggleHistorySearch);
        assert!(state.history_search_open());
        for ch in "marker".chars() {
            state.apply(CockpitAction::InsertChar(ch));
        }
        let first_hit = state.search_results().first();
        assert!(first_hit.is_some(), "expected FTS5 hits");

        let dispatch = state.apply_search_fill_and_execute();
        let dispatch = dispatch.ok_or("expected fill-and-execute dispatch")?;
        assert_eq!(dispatch.command, "echo history-tab-marker");
        assert!(!state.history_search_open());
        // Submitting a dispatch clears the prompt into a new command block.
        assert_eq!(state.prompt_text(), "");
        Ok(())
    }

    #[test]
    fn configured_wsl_distros_extend_the_backend_picker() -> Result<(), Box<dyn std::error::Error>>
    {
        let clock = Arc::new(FakeClock::new(500));
        let mut state = CockpitState::new(clock)?;

        state.set_wsl_distros(vec![String::from("Ubuntu-22.04"), String::from("Debian")]);
        let backends = state.available_backends();
        assert!(backends.contains(&BackendTarget::Wsl {
            distro: String::from("Ubuntu-22.04")
        }));
        assert!(backends.contains(&BackendTarget::Wsl {
            distro: String::from("Debian")
        }));

        // Re-configuring with the same distro must not duplicate the pill.
        state.set_wsl_distros(vec![String::from("Debian")]);
        let debian_pills = state
            .available_backends()
            .into_iter()
            .filter(|target| matches!(target, BackendTarget::Wsl { distro } if distro == "Debian"))
            .count();
        assert_eq!(debian_pills, 1);
        Ok(())
    }

    #[test]
    fn carries_the_tab_strip_model_across_focus_changes() -> Result<(), Box<dyn std::error::Error>>
    {
        let clock = Arc::new(FakeClock::new(500));
        let mut state = CockpitState::new(clock)?;

        // A single tab starts with a derived title and no strip entry to click.
        assert_eq!(state.tab_titles().len(), 1);
        assert_eq!(state.active_tab(), 0);

        state.set_tabs(
            vec![String::from("PWSH"), String::from("WSL Ubuntu-24.04")],
            1,
        );
        assert_eq!(state.active_tab(), 1);

        // A stale index clamps instead of pointing past the end of the strip.
        state.set_tabs(vec![String::from("PWSH"), String::from("CMD")], 9);
        assert_eq!(state.active_tab(), 1);

        // An empty model can never blank the strip out from under the renderer.
        state.set_tabs(Vec::new(), 0);
        assert_eq!(state.tab_titles().len(), 2);
        Ok(())
    }

    #[test]
    fn retitles_the_focused_tab_when_its_backend_changes() -> Result<(), Box<dyn std::error::Error>>
    {
        let clock = Arc::new(FakeClock::new(500));
        let mut state = CockpitState::new(clock)?;
        state.set_tabs(vec![String::from("PWSH"), String::from("CMD")], 0);

        state.set_backend(BackendTarget::Wsl {
            distro: String::from("Ubuntu-24.04"),
        });
        assert_eq!(state.tab_titles()[0], "WSL Ubuntu-24.04");
        // Only the focused tab is retitled; the parked one keeps its label.
        assert_eq!(state.tab_titles()[1], "CMD");
        Ok(())
    }
}
