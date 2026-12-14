//! @file `completer.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Bounded filesystem path ghost completion relative to the active working directory.
//!
//! @since 14/12/2026

// ---------- IMPORTS
use std::path::{Path, PathBuf};

// ---------- CONSTANTS
/// Maximum directory entries inspected per keystroke so completion stays sub-millisecond.
const MAX_DIR_SCAN: usize = 256;

// ---------- FUNCTIONS
/// Returns a ghost-completion suffix for a partial filesystem path at the end of `input`.
#[must_use]
pub fn complete_path_in_cwd(input: &str, cwd: &Path, cursor_byte: usize) -> Option<String> {
    if cursor_byte != input.len() || input.is_empty() {
        return None;
    }
    let token_start = input.rfind(char::is_whitespace).map_or(0, |idx| idx + 1);
    if token_start == 0 {
        return None;
    }
    let token = input.get(token_start..)?;
    if token.is_empty() || token.starts_with('-') {
        return None;
    }

    let (dir_prefix, name_prefix) = split_dir_and_partial(token);
    let search_dir = resolve_search_dir(cwd, dir_prefix);
    let entries = std::fs::read_dir(&search_dir).ok()?;

    let mut best: Option<(String, bool)> = None;
    for entry in entries.take(MAX_DIR_SCAN).flatten() {
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        if name_str.starts_with('.') && !name_prefix.starts_with('.') {
            continue;
        }
        if name_str.starts_with(name_prefix) && name_str.len() > name_prefix.len() {
            let is_dir = entry.file_type().is_ok_and(|ft| ft.is_dir());
            let candidate_better = best
                .as_ref()
                .is_none_or(|(prev, _)| name_str < prev.as_str());
            if candidate_better {
                best = Some((name_str.to_string(), is_dir));
            }
        }
    }

    let (matched, is_dir) = best?;
    let remainder = matched.strip_prefix(name_prefix)?;
    if is_dir {
        let sep = if dir_prefix.contains('\\') { '\\' } else { '/' };
        Some(format!("{remainder}{sep}"))
    } else {
        Some(remainder.to_string())
    }
}

/// Splits `token` at the final path separator into `(dir_part, partial_name)`.
fn split_dir_and_partial(token: &str) -> (&str, &str) {
    match token.rfind(['/', '\\']) {
        Some(idx) => (
            token.get(..=idx).unwrap_or(""),
            token.get(idx + 1..).unwrap_or(""),
        ),
        None => ("", token),
    }
}

/// Resolves the directory to scan from `cwd` and an optional typed prefix.
fn resolve_search_dir(cwd: &Path, dir_prefix: &str) -> PathBuf {
    if dir_prefix.is_empty() {
        return cwd.to_path_buf();
    }
    let prefix_path = Path::new(dir_prefix);
    if prefix_path.is_absolute() {
        prefix_path.to_path_buf()
    } else {
        cwd.join(prefix_path)
    }
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::complete_path_in_cwd;

    // HAPPY PATH
    #[test]
    fn completes_matching_directory_and_file_in_cwd() -> Result<(), Box<dyn std::error::Error>> {
        let base = std::env::temp_dir().join("bs_completer_test_dir");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("alpha_sub"))?;
        std::fs::write(base.join("readme.md"), "hi")?;

        let dir_hint = complete_path_in_cwd("cd al", &base, 5);
        assert_eq!(dir_hint.as_deref(), Some("pha_sub/"));

        let file_hint = complete_path_in_cwd("cat read", &base, 8);
        assert_eq!(file_hint.as_deref(), Some("me.md"));

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    }
}
