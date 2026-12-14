//! @file `prompt.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Prompt editing, word navigation, history cycling, `FTS5` search, and intellisense updates.
//!
//! @since 14/12/2026

// ---------- IMPORTS
use bs_intellisense::{AnalyzeRequest, complete_path_in_cwd};

use super::{ArgumentLensState, CockpitState, MAX_LENS_ENTRIES, MAX_SEARCH_RESULTS};

// ---------- METHODS
impl CockpitState {
    /// Inserts a single character at the caret and refreshes syntax/lens/history hints.
    pub fn insert_char(&mut self, ch: char) {
        self.history_index = None;
        self.prompt.insert(self.cursor_byte, ch);
        self.cursor_byte += ch.len_utf8();
        self.refresh_intellisense();
        if ch == ' ' {
            self.argument_lens = None;
        }
    }

    /// Selects a specific `Ctrl+R` search result row and populates the prompt.
    pub fn select_search_at(&mut self, idx: usize) {
        if let Some(entry) = self.search_results.get(idx) {
            self.prompt.clone_from(&entry.command_text);
            self.cursor_byte = self.prompt.len();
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

        let backend_id = self.active_backend.stable_id();
        let history_ghost = self
            .history
            .ghost_suggestion(&self.prompt, Some(&backend_id))
            .ok()
            .flatten()
            .and_then(|full| full.strip_prefix(&self.prompt).map(ToString::to_string));

        self.ghost_text = history_ghost
            .or_else(|| complete_path_in_cwd(&self.prompt, &self.cwd, self.cursor_byte));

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
        self.refresh_intellisense();
    }

    /// Deletes the `UTF-8` scalar immediately preceding `cursor_byte`.
    pub(super) fn backspace(&mut self) {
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

    /// Deletes the `UTF-8` scalar at `cursor_byte`.
    pub(super) fn delete_forward(&mut self) {
        if self.cursor_byte >= self.prompt.len() {
            return;
        }
        let _ = self.prompt.remove(self.cursor_byte);
        self.history_index = None;
        self.refresh_intellisense();
    }

    /// Deletes the word immediately preceding `cursor_byte`.
    pub(super) fn delete_word_back(&mut self) {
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
        if self.cursor_byte > 0 {
            self.prompt.replace_range(..self.cursor_byte, "");
            self.cursor_byte = 0;
            self.refresh_intellisense();
        }
    }

    /// Clears prompt contents from `cursor_byte` to the end (`Ctrl+K`).
    pub(super) fn clear_to_end(&mut self) {
        if self.cursor_byte < self.prompt.len() {
            self.prompt.truncate(self.cursor_byte);
            self.refresh_intellisense();
        }
    }

    /// Clears the entire prompt line.
    pub(super) fn clear_prompt(&mut self) {
        self.prompt.clear();
        self.cursor_byte = 0;
        self.history_index = None;
        self.argument_lens = None;
        self.refresh_intellisense();
    }

    /// Moves caret one `UTF-8` scalar left.
    pub(super) fn move_left(&mut self) {
        if let Some(before) = self.prompt.get(..self.cursor_byte)
            && let Some((prev_idx, _)) = before.char_indices().next_back()
        {
            self.cursor_byte = prev_idx;
            self.refresh_intellisense();
        }
    }

    /// Moves caret one `UTF-8` scalar right (or accepts ghost text when at end).
    pub(super) fn move_right(&mut self) {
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
        self.cursor_byte = prev_word_boundary(&self.prompt, self.cursor_byte);
        self.refresh_intellisense();
    }

    /// Moves caret to the end of the next word.
    pub(super) fn move_word_right(&mut self) {
        self.cursor_byte = next_word_boundary(&self.prompt, self.cursor_byte);
        self.refresh_intellisense();
    }

    /// Accepts inline ghost completion if available.
    pub(super) fn accept_ghost(&mut self) {
        if let Some(suffix) = self.ghost_text.take() {
            self.prompt.push_str(&suffix);
            self.cursor_byte = self.prompt.len();
            self.refresh_intellisense();
        }
    }
}

// ---------- FUNCTIONS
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
