//! @file `prompt.rs`
//!
//! @version 0.2.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Prompt editing, clipboard paste, selection ranges, history cycling, and intellisense.
//!
//! @since 14/12/2026
//! @updated 17/12/2026

// ---------- IMPORTS
use bs_intellisense::{AnalyzeRequest, complete_path_in_cwd};

use super::{
    ArgumentLensState, CockpitState, MAX_LENS_ENTRIES, MAX_SEARCH_RESULTS, PendingDispatch,
    TextSelection, meta, ordered_range,
};

// ---------- METHODS
impl CockpitState {
    /// Inserts a single character at the caret (replacing any active prompt selection).
    pub fn insert_char(&mut self, ch: char) {
        self.delete_prompt_selection();
        self.history_index = None;
        self.prompt.insert(self.cursor_byte, ch);
        self.cursor_byte += ch.len_utf8();
        self.refresh_intellisense();
        if ch == ' ' {
            self.argument_lens = None;
        }
    }

    /// Inserts pasted clipboard text into the prompt safely (collapsing line breaks).
    pub fn insert_str(&mut self, raw: &str) {
        let sanitized = sanitize_paste_text(raw);
        if sanitized.is_empty() {
            return;
        }
        self.delete_prompt_selection();
        self.history_index = None;
        self.prompt.insert_str(self.cursor_byte, &sanitized);
        self.cursor_byte += sanitized.len();
        self.refresh_intellisense();
    }

    /// Starts a mouse selection inside the prompt input at `byte_idx`.
    pub fn begin_prompt_selection(&mut self, byte_idx: usize) {
        let clamped = clamp_prompt_boundary(&self.prompt, byte_idx);
        self.cursor_byte = clamped;
        self.selection = Some(TextSelection::Prompt {
            anchor: clamped,
            focus: clamped,
        });
        self.refresh_intellisense();
    }

    /// Starts a mouse selection inside block `block_index`'s `output` at `byte_idx`.
    pub fn begin_block_selection(&mut self, block_index: usize, byte_idx: usize) {
        let Some(block) = self.blocks.get(block_index) else {
            return;
        };
        let clamped = clamp_prompt_boundary(&block.output, byte_idx);
        self.selection = Some(TextSelection::BlockOutput {
            block_index,
            anchor: clamped,
            focus: clamped,
        });
    }

    /// Updates the moving endpoint (`focus`) of the active selection while dragging.
    pub fn update_selection_focus(&mut self, byte_idx: usize) {
        match self.selection {
            Some(TextSelection::Prompt { anchor, .. }) => {
                let clamped = clamp_prompt_boundary(&self.prompt, byte_idx);
                self.cursor_byte = clamped;
                self.selection = Some(TextSelection::Prompt {
                    anchor,
                    focus: clamped,
                });
            }
            Some(TextSelection::BlockOutput {
                block_index,
                anchor,
                ..
            }) => {
                if let Some(block) = self.blocks.get(block_index) {
                    let clamped = clamp_prompt_boundary(&block.output, byte_idx);
                    self.selection = Some(TextSelection::BlockOutput {
                        block_index,
                        anchor,
                        focus: clamped,
                    });
                }
            }
            None => {}
        }
    }

    /// Clears zero-width selections after mouse button release.
    pub fn collapse_empty_selection(&mut self) {
        let is_empty = match self.selection {
            Some(
                TextSelection::Prompt { anchor, focus }
                | TextSelection::BlockOutput { anchor, focus, .. },
            ) => anchor == focus,
            None => false,
        };
        if is_empty {
            self.selection = None;
        }
    }

    /// Clears any active text selection.
    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Returns the currently selected text across prompt or block output, if non-empty.
    #[must_use]
    pub fn selected_text(&self) -> Option<String> {
        match self.selection? {
            TextSelection::Prompt { anchor, focus } => {
                let (s, e) = ordered_range(anchor, focus, self.prompt.len());
                (s < e).then(|| self.prompt.get(s..e).unwrap_or("").to_string())
            }
            TextSelection::BlockOutput {
                block_index,
                anchor,
                focus,
            } => {
                let block = self.blocks.get(block_index)?;
                let (s, e) = ordered_range(anchor, focus, block.output.len());
                (s < e).then(|| block.output.get(s..e).unwrap_or("").to_string())
            }
        }
    }

    /// Copies active selected text (if non-empty) and sets a status notice.
    #[must_use]
    pub fn copy_active_selection(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        self.last_copied_stdout = Some(text.clone());
        self.status_notice = Some(format!("Copied {} bytes", text.len()));
        Some(text)
    }

    /// Selects a specific `Ctrl+R` search result row and populates the prompt.
    pub fn select_search_at(&mut self, idx: usize) {
        if let Some(entry) = self.search_results.get(idx) {
            self.prompt.clone_from(&entry.command_text);
            self.cursor_byte = self.prompt.len();
            self.selection = None;
            self.history_search_open = false;
            self.history_index = None;
            self.refresh_intellisense();
        }
    }

    /// Recomputes `Tree-sitter` spans, ghost suggestion, and Argument Lens after a prompt edit.
    pub(super) fn refresh_intellisense(&mut self) {
        self.analysis = self.analyzer.analyze(&AnalyzeRequest {
            input: &self.prompt,
            backend: &self.active_backend,
            cwd: &self.cwd,
            cursor_byte: self.cursor_byte,
        });

        self.ghost_text = if meta::is_meta_line(&self.prompt) {
            // A `beaudy:` line reaches no shell, so neither recorded history nor a
            // filesystem path can complete it: only the built-in's own names can.
            meta::ghost_suffix(&self.prompt, self.cursor_byte)
        } else {
            let backend_id = self.active_backend.stable_id();
            self.history
                .ghost_suggestion(&self.prompt, Some(&backend_id))
                .ok()
                .flatten()
                .and_then(|full| full.strip_prefix(&self.prompt).map(ToString::to_string))
                .or_else(|| complete_path_in_cwd(&self.prompt, &self.cwd, self.cursor_byte))
        };

        let previous_lens = self.argument_lens.clone();
        // A lens suppressed for the current prefix stays closed until the prefix changes.
        let dismissed = self.lens_dismissed_prefix.take().filter(|prefix| {
            self.analysis
                .active_flag
                .as_ref()
                .is_some_and(|active| active.flag_prefix == *prefix)
        });
        self.argument_lens = if dismissed.is_some() {
            None
        } else {
            self.analysis.active_flag.as_ref().and_then(|active| {
                let entries =
                    self.flag_cache
                        .lookup(&active.command, &active.flag_prefix, MAX_LENS_ENTRIES);
                if entries.is_empty() {
                    return None;
                }
                // Preserve the highlighted row while the same command/prefix lens stays open.
                let selected = previous_lens
                    .filter(|prev| {
                        prev.command == active.command && prev.flag_prefix == active.flag_prefix
                    })
                    .map_or(0, |prev| prev.selected)
                    .min(entries.len() - 1);
                Some(ArgumentLensState {
                    command: active.command.clone(),
                    flag_prefix: active.flag_prefix.clone(),
                    entries,
                    anchor_byte: active.byte_range.start,
                    selected,
                })
            })
        };

        // Queue on-demand `--help` scraping for commands missing from the flag cache.
        if let Some(active) = &self.analysis.active_flag
            && !self.flag_cache.contains_command(&active.command)
            && !self.help_scrape_inflight.contains(&active.command)
            && !self.help_scrape_queued.contains(&active.command)
        {
            self.help_scrape_queued.push(active.command.clone());
        }

        if self.history_search_open {
            self.refresh_search_results();
        }
    }

    /// Updates `FTS5` search results from the current prompt query.
    pub(super) fn refresh_search_results(&mut self) {
        self.search_results = self
            .history
            .search_fts(&self.prompt, MAX_SEARCH_RESULTS)
            .unwrap_or_default();
        if self.search_results.is_empty() {
            self.search_selected = 0;
        } else {
            self.search_selected = self.search_selected.min(self.search_results.len() - 1);
        }
    }

    /// Moves selection in the `Ctrl+R` history overlay.
    pub(super) fn move_search_selection(&mut self, delta: isize) {
        let len = self.search_results.len();
        if len == 0 {
            self.search_selected = 0;
            return;
        }
        let max_idx = isize::try_from(len - 1).unwrap_or(0);
        let cur = isize::try_from(self.search_selected).unwrap_or(0);
        let next = (cur + delta).clamp(0, max_idx);
        self.search_selected = usize::try_from(next).unwrap_or(0);
    }

    /// Populates the prompt from the active `Ctrl+R` selection.
    pub(super) fn apply_search_selection(&mut self) {
        self.select_search_at(self.search_selected);
    }

    /// Fills the prompt from the active `Ctrl+R` selection and returns a dispatch for it.
    #[must_use]
    pub fn apply_search_fill_and_execute(&mut self) -> Option<PendingDispatch> {
        self.apply_search_selection();
        self.submit_command()
    }

    /// Moves the highlighted row inside the open Argument Lens popover.
    pub(super) fn move_lens_selection(&mut self, delta: isize) {
        let Some(lens) = self.argument_lens.as_ref() else {
            return;
        };
        let len = lens.entries.len();
        if len == 0 {
            return;
        }
        let max_idx = isize::try_from(len - 1).unwrap_or(0);
        let cur = isize::try_from(lens.selected).unwrap_or(0);
        let next = (cur + delta).clamp(0, max_idx);
        if let Some(lens) = self.argument_lens.as_mut() {
            lens.selected = usize::try_from(next).unwrap_or(0);
        }
    }

    /// Replaces the partial flag token under the cursor with the highlighted lens entry.
    pub(super) fn accept_lens_selection(&mut self) {
        let Some(lens) = self.argument_lens.clone() else {
            return;
        };
        let Some(entry) = lens.entries.get(lens.selected) else {
            return;
        };
        let Some(rest) = self.prompt.get(lens.anchor_byte..) else {
            self.argument_lens = None;
            return;
        };
        let token_end = lens.anchor_byte + rest.find(char::is_whitespace).unwrap_or(rest.len());
        self.prompt
            .replace_range(lens.anchor_byte..token_end, &entry.flag);
        self.cursor_byte = lens.anchor_byte + entry.flag.len();
        self.selection = None;
        self.argument_lens = None;
        self.lens_dismissed_prefix = Some(entry.flag.clone());
        self.refresh_intellisense();
    }

    /// Cycles backward into older recorded commands (`Up`).
    pub(super) fn history_prev(&mut self) {
        if self.recent_commands.is_empty() {
            return;
        }
        let next_idx = match self.history_index {
            None => {
                self.history_draft.clone_from(&self.prompt);
                0
            }
            Some(i) => (i + 1).min(self.recent_commands.len().saturating_sub(1)),
        };
        if let Some(cmd) = self.recent_commands.get(next_idx) {
            self.history_index = Some(next_idx);
            self.prompt.clone_from(cmd);
            self.cursor_byte = self.prompt.len();
            self.selection = None;
            self.refresh_intellisense();
        }
    }

    /// Cycles forward toward newer commands or the unsent draft (`Down`).
    pub(super) fn history_next(&mut self) {
        let Some(idx) = self.history_index else {
            return;
        };
        if idx == 0 {
            self.history_index = None;
            self.prompt = std::mem::take(&mut self.history_draft);
        } else if let Some(cmd) = self.recent_commands.get(idx - 1) {
            self.history_index = Some(idx - 1);
            self.prompt.clone_from(cmd);
        }
        self.cursor_byte = self.prompt.len();
        self.selection = None;
        self.refresh_intellisense();
    }

    /// Selects the entire prompt buffer (`Ctrl+A`).
    pub(super) fn select_all_prompt(&mut self) {
        if self.prompt.is_empty() {
            self.selection = None;
            return;
        }
        self.cursor_byte = self.prompt.len();
        self.selection = Some(TextSelection::Prompt {
            anchor: 0,
            focus: self.prompt.len(),
        });
    }

    /// Extends prompt selection one scalar left (`Shift+Left`).
    pub(super) fn extend_prompt_left(&mut self) {
        let anchor = self.prompt_anchor();
        if let Some(before) = self.prompt.get(..self.cursor_byte)
            && let Some((prev_idx, _)) = before.char_indices().next_back()
        {
            self.cursor_byte = prev_idx;
            self.selection = Some(TextSelection::Prompt {
                anchor,
                focus: prev_idx,
            });
            self.refresh_intellisense();
        }
    }

    /// Extends prompt selection one scalar right (`Shift+Right`).
    pub(super) fn extend_prompt_right(&mut self) {
        let anchor = self.prompt_anchor();
        if let Some(after) = self.prompt.get(self.cursor_byte..)
            && let Some(ch) = after.chars().next()
        {
            self.cursor_byte += ch.len_utf8();
            self.selection = Some(TextSelection::Prompt {
                anchor,
                focus: self.cursor_byte,
            });
            self.refresh_intellisense();
        }
    }

    /// Extends prompt selection to index `0` (`Shift+Home`).
    pub(super) fn extend_prompt_home(&mut self) {
        let anchor = self.prompt_anchor();
        self.cursor_byte = 0;
        self.selection = Some(TextSelection::Prompt { anchor, focus: 0 });
        self.refresh_intellisense();
    }

    /// Extends prompt selection to prompt end (`Shift+End`).
    pub(super) fn extend_prompt_end(&mut self) {
        let anchor = self.prompt_anchor();
        self.cursor_byte = self.prompt.len();
        self.selection = Some(TextSelection::Prompt {
            anchor,
            focus: self.prompt.len(),
        });
        self.refresh_intellisense();
    }

    /// Deletes the active prompt selection if non-empty; returns `true` if deleted.
    fn delete_prompt_selection(&mut self) -> bool {
        let Some(range) = self.prompt_selection_range() else {
            self.selection = None;
            return false;
        };
        self.prompt.replace_range(range.clone(), "");
        self.cursor_byte = range.start;
        self.selection = None;
        true
    }

    /// Returns the existing prompt selection anchor or falls back to `cursor_byte`.
    const fn prompt_anchor(&self) -> usize {
        if let Some(TextSelection::Prompt { anchor, .. }) = self.selection {
            anchor
        } else {
            self.cursor_byte
        }
    }

    /// Deletes the `UTF-8` scalar immediately preceding `cursor_byte`, or the prompt selection.
    pub(super) fn backspace(&mut self) {
        if self.delete_prompt_selection() {
            self.history_index = None;
            self.refresh_intellisense();
            return;
        }
        if self.cursor_byte == 0 {
            return;
        }
        if let Some(before) = self.prompt.get(..self.cursor_byte)
            && let Some((prev_idx, _)) = before.char_indices().next_back()
        {
            self.prompt.remove(prev_idx);
            self.cursor_byte = prev_idx;
            self.history_index = None;
            self.refresh_intellisense();
        }
    }

    /// Deletes the `UTF-8` scalar at `cursor_byte`, or the prompt selection.
    pub(super) fn delete_forward(&mut self) {
        if self.delete_prompt_selection() {
            self.history_index = None;
            self.refresh_intellisense();
            return;
        }
        if self.cursor_byte >= self.prompt.len() {
            return;
        }
        let _ = self.prompt.remove(self.cursor_byte);
        self.history_index = None;
        self.refresh_intellisense();
    }

    /// Deletes the word immediately preceding `cursor_byte`.
    pub(super) fn delete_word_back(&mut self) {
        if self.delete_prompt_selection() {
            self.history_index = None;
            self.refresh_intellisense();
            return;
        }
        let target = prev_word_boundary(&self.prompt, self.cursor_byte);
        if target < self.cursor_byte {
            self.prompt.replace_range(target..self.cursor_byte, "");
            self.cursor_byte = target;
            self.history_index = None;
            self.refresh_intellisense();
        }
    }

    /// Clears prompt contents before `cursor_byte` (`Ctrl+U`).
    pub(super) fn clear_to_start(&mut self) {
        self.selection = None;
        if self.cursor_byte > 0 {
            self.prompt.replace_range(..self.cursor_byte, "");
            self.cursor_byte = 0;
            self.refresh_intellisense();
        }
    }

    /// Clears prompt contents from `cursor_byte` to the end (`Ctrl+K`).
    pub(super) fn clear_to_end(&mut self) {
        self.selection = None;
        if self.cursor_byte < self.prompt.len() {
            self.prompt.truncate(self.cursor_byte);
            self.refresh_intellisense();
        }
    }

    /// Clears the entire prompt line.
    pub(super) fn clear_prompt(&mut self) {
        self.prompt.clear();
        self.cursor_byte = 0;
        self.selection = None;
        self.history_index = None;
        self.argument_lens = None;
        self.refresh_intellisense();
    }

    /// Moves caret one `UTF-8` scalar left.
    pub(super) fn move_left(&mut self) {
        self.selection = None;
        if let Some(before) = self.prompt.get(..self.cursor_byte)
            && let Some((prev_idx, _)) = before.char_indices().next_back()
        {
            self.cursor_byte = prev_idx;
            self.refresh_intellisense();
        }
    }

    /// Moves caret one `UTF-8` scalar right (or accepts ghost text when at end).
    pub(super) fn move_right(&mut self) {
        self.selection = None;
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

    /// Moves caret to the start of the previous word.
    pub(super) fn move_word_left(&mut self) {
        self.selection = None;
        self.cursor_byte = prev_word_boundary(&self.prompt, self.cursor_byte);
        self.refresh_intellisense();
    }

    /// Moves caret to the end of the next word.
    pub(super) fn move_word_right(&mut self) {
        self.selection = None;
        self.cursor_byte = next_word_boundary(&self.prompt, self.cursor_byte);
        self.refresh_intellisense();
    }

    /// Accepts inline ghost completion if available.
    pub(super) fn accept_ghost(&mut self) {
        self.selection = None;
        if let Some(suffix) = self.ghost_text.take() {
            self.prompt.push_str(&suffix);
            self.cursor_byte = self.prompt.len();
            self.refresh_intellisense();
        }
    }
}

// ---------- FUNCTIONS
/// Normalizes pasted clipboard text so line breaks become spaces and control bytes are stripped.
fn sanitize_paste_text(raw: &str) -> String {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_nl = false;
    for ch in trimmed.chars() {
        if ch == '\r' || ch == '\n' {
            if !prev_nl {
                out.push(' ');
                prev_nl = true;
            }
        } else if !ch.is_control() || ch == '\t' {
            prev_nl = false;
            out.push(ch);
        }
    }
    out
}

/// Clamps `byte_idx` onto a valid `UTF-8` scalar boundary inside `text`.
fn clamp_prompt_boundary(text: &str, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Computes the byte offset of the previous word boundary before `cursor`.
fn prev_word_boundary(text: &str, cursor: usize) -> usize {
    let Some(before) = text.get(..cursor.min(text.len())) else {
        return 0;
    };
    let trimmed_len = before.trim_end().len();
    before
        .get(..trimmed_len)
        .and_then(|s| s.rfind(char::is_whitespace))
        .map_or(0, |idx| idx + 1)
}

/// Computes the byte offset of the next word boundary after `cursor`.
fn next_word_boundary(text: &str, cursor: usize) -> usize {
    let clamped = cursor.min(text.len());
    let Some(after) = text.get(clamped..) else {
        return text.len();
    };
    let mut seen_non_ws = false;
    for (rel, ch) in after.char_indices() {
        if ch.is_whitespace() {
            if seen_non_ws {
                return clamped + rel;
            }
        } else {
            seen_non_ws = true;
        }
    }
    text.len()
}
