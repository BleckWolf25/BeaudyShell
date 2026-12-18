//! @file `blocks.rs`
//!
//! @version 0.1.2
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Command block execution lifecycle, `PTY` event reduction, focus, pinning, and scroll sync.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::path::PathBuf;

use bs_core::{
    AnsiStyle, BackendTarget, CommandBlock, CommandStatus, TerminalEvent, detect_git_branch,
    wsl_to_windows,
};
use bs_intellisense::NewBlockRecord;

use super::{CockpitState, MAX_RECENT_HISTORY, PendingDispatch, StreamMode, TextSelection};

// ---------- METHODS
impl CockpitState {
    /// Submits the prompt (resolving explicit prefixes like `wsl:`) and allocates a block.
    ///
    /// Lines carrying the `beaudy:` prefix are answered by the cockpit's
    /// `run_meta_command` and rendered locally, so they return `None` without
    /// ever reaching a shell.
    #[must_use]
    pub fn submit_command(&mut self) -> Option<PendingDispatch> {
        let raw = self.prompt.trim().to_string();
        if raw.is_empty() {
            return None;
        }

        // `beaudy:` lines are answered by the cockpit itself and never reach a shell.
        if let Some(response) = self.run_meta_command(&raw) {
            self.push_builtin_block(&raw, &response);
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
        self.copy_block_stdout(idx)
    }

    /// Copies clean `stdout` from a specific block index and updates the status notice.
    #[must_use]
    pub fn copy_block_stdout(&mut self, index: usize) -> Option<String> {
        let block = self.blocks.get(index)?;
        let clean = block.clean_stdout();
        self.last_copied_stdout = Some(clean.clone());
        self.status_notice = Some(format!(
            "Copied {} bytes from block #{}",
            clean.len(),
            block.id.get()
        ));
        Some(clean)
    }

    /// Focuses block `index` if valid.
    pub fn select_block(&mut self, index: usize) {
        if index < self.blocks.len() {
            self.focused_block = Some(index);
        }
    }

    /// Toggles pin state for block `index`.
    pub fn toggle_pin_block(&mut self, index: usize) {
        if let Some(block) = self.blocks.get_mut(index) {
            block.pinned = !block.pinned;
        }
    }

    /// Toggles full output expansion for block `index`.
    pub fn toggle_expand_block(&mut self, index: usize) {
        if let Some(block) = self.blocks.get_mut(index) {
            block.expanded = !block.expanded;
        }
    }

    /// Applies incoming parsed `PTY` events for `backend` to the active block and state.
    pub fn handle_terminal_events(&mut self, _backend: &BackendTarget, events: &[TerminalEvent]) {
        for event in events {
            match event {
                TerminalEvent::CommandExecuted => {
                    self.stream_mode = StreamMode::CapturingBlock;
                    self.active_output_style = AnsiStyle::default();
                    if let Some(target_id) = self.active_running_block
                        && let Some(block) = self.blocks.iter_mut().find(|b| b.id == target_id)
                    {
                        block.output.clear();
                        block.style_spans.clear();
                    }
                }
                TerminalEvent::StyleChanged(style) => {
                    self.active_output_style = *style;
                }
                TerminalEvent::Text(chunk) => {
                    if !matches!(self.stream_mode, StreamMode::Idle) {
                        self.append_to_active_block(chunk);
                    }
                }
                TerminalEvent::CommandFinished { exit_code } => {
                    self.stream_mode = StreamMode::Idle;
                    self.active_output_style = AnsiStyle::default();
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
                    self.stream_mode = StreamMode::AltScreenTui;
                }
                TerminalEvent::AltScreenExited => {
                    tracing::debug!("alt screen exited");
                    self.stream_mode = if self.active_running_block.is_some() {
                        StreamMode::CapturingBlock
                    } else {
                        StreamMode::Idle
                    };
                }
                TerminalEvent::MouseReportingChanged(reporting) => {
                    self.mouse_reporting = *reporting;
                }
                _ => {}
            }
        }
    }

    /// Finalizes any running block when its child shell exits unexpectedly or via `exit`.
    pub fn handle_backend_exited(&mut self, backend: &BackendTarget, reason: &str) {
        self.stream_mode = StreamMode::Idle;
        let is_active_backend = self
            .active_running_block
            .and_then(|id| self.blocks.iter().find(|b| b.id == id))
            .is_some_and(|b| &b.backend == backend);
        if is_active_backend {
            self.append_to_active_block(&format!("\n[session exited: {reason}]\n"));
            self.finish_active_block(0);
        }
    }

    /// Clears unpinned canvas blocks (`clear` / `cls`) and resets scroll offset.
    pub fn clear_blocks(&mut self) {
        self.blocks.retain(|b| b.pinned);
        self.focused_block = None;
        if matches!(self.selection, Some(TextSelection::BlockOutput { .. })) {
            self.selection = None;
        }
        self.scroll_offset_px = 0.0;
        self.auto_follow_scroll = true;
        self.clear_prompt();
        self.history_search_open = false;
    }

    /// Records a backend spawn/exit failure message directly onto the running block.
    pub fn mark_active_block_error(&mut self, message: &str) {
        self.stream_mode = StreamMode::Idle;
        self.append_to_active_block(message);
        self.finish_active_block(1);
    }

    /// Synchronizes `scroll_offset_px` with layout bounds when auto-follow is active.
    pub fn sync_scroll_bounds(&mut self, max_scroll_px: f32) {
        if self.auto_follow_scroll {
            self.scroll_offset_px = max_scroll_px;
        } else {
            self.scroll_offset_px = self.scroll_offset_px.clamp(0.0, max_scroll_px);
            if max_scroll_px > 0.0 && (self.scroll_offset_px - max_scroll_px).abs() < 2.0 {
                self.auto_follow_scroll = true;
            }
        }
    }

    /// Creates the block, clears the prompt, and returns a dispatch request.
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
        self.stream_mode = StreamMode::Idle;
        self.active_output_style = AnsiStyle::default();
        self.auto_follow_scroll = true;
        self.status_notice = None;

        self.recent_commands.retain(|c| c != &command);
        self.recent_commands.insert(0, command.clone());
        self.recent_commands.truncate(MAX_RECENT_HISTORY);

        self.clear_prompt();
        self.history_search_open = false;

        PendingDispatch {
            block_id: id,
            backend,
            command,
        }
    }

    /// Renders a built-in `beaudy:` response into an already-completed block.
    ///
    /// No `PTY` is involved, so the block is finished synchronously and skipped by
    /// the `SQLite` history: built-ins are cockpit actions rather than commands a
    /// shell ever ran, and keeping them out of history keeps `Ctrl+R` filled with
    /// things that were actually executed.
    fn push_builtin_block(&mut self, command: &str, output: &str) {
        let id = self.id_gen.next_id();
        let now_ms = self.clock.now_unix_ms();
        let mut block = CommandBlock::new(
            id,
            self.session_id.clone(),
            self.active_backend.clone(),
            command.to_string(),
        );
        block.cwd = self.cwd_display();
        block.git_branch.clone_from(&self.git_branch);
        block.started_at_ms = now_ms;
        block.append_styled_output(output, AnsiStyle::default());
        block.finish(0, now_ms);

        self.blocks.push(block);
        let idx = self.blocks.len().saturating_sub(1);
        self.focused_block = Some(idx);
        self.auto_follow_scroll = true;
        self.status_notice = None;

        self.clear_prompt();
        self.history_search_open = false;
    }

    /// Appends styled text to the currently running block.
    fn append_to_active_block(&mut self, chunk: &str) {
        if let Some(target_id) = self.active_running_block
            && let Some(block) = self.blocks.iter_mut().find(|b| b.id == target_id)
        {
            block.append_styled_output(chunk, self.active_output_style);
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
        self.last_finished_block = Some(target_id);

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

    /// Moves keyboard focus to the previous block (`Ctrl+Up`).
    pub(super) fn focus_prev_block(&mut self) {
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
    pub(super) fn focus_next_block(&mut self) {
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
    pub(super) fn toggle_pin_focused(&mut self) {
        if let Some(idx) = self.focused_block {
            self.toggle_pin_block(idx);
        }
    }

    /// Expands or collapses long output on the currently focused block (`Ctrl+E`).
    pub(super) fn toggle_expand_focused(&mut self) {
        if let Some(idx) = self.focused_block {
            self.toggle_expand_block(idx);
        }
    }

    /// Scrolls the main canvas vertically and disables auto-follow when scrolling upward.
    pub(super) fn scroll_by(&mut self, delta: f32) {
        if delta < 0.0 {
            self.auto_follow_scroll = false;
        }
        self.scroll_offset_px = (self.scroll_offset_px + delta).max(0.0);
    }
}
