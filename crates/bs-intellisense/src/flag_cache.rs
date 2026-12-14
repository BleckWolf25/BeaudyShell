//! @file `flag_cache.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Local `--help` flag parser and curated Argument Lens summary cache.
//!
//! @since 13/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::collections::HashMap;
use std::process::Command;

// ---------- TYPES
/// Concise summary for a single `CLI` flag displayed in the Argument Lens popover.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FlagEntry {
    /// Flag token (e.g. `"-x"`, `"--extract"`, `"--rebase"`).
    pub flag: String,
    /// Concise single-line description.
    pub summary: String,
}

/// Cache mapping command names to scraped or seeded [`FlagEntry`] records.
#[derive(Clone, Debug, Default)]
pub struct FlagCache {
    by_command: HashMap<String, Vec<FlagEntry>>,
}

// ---------- METHODS
impl FlagCache {
    /// Creates an empty [`FlagCache`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a [`FlagCache`] pre-populated with common developer command flags.
    #[must_use]
    pub fn with_builtin_seeds() -> Self {
        let mut cache = Self::new();
        cache.insert_entries(
            "tar",
            vec![
                FlagEntry::new("-c", "Create a new archive"),
                FlagEntry::new("-x", "Extract files from an archive"),
                FlagEntry::new("-z", "Filter archive through gzip"),
                FlagEntry::new("-v", "Verbosely list files processed"),
                FlagEntry::new("-f", "Use archive file or device"),
            ],
        );
        cache.insert_entries(
            "git",
            vec![
                FlagEntry::new("--rebase", "Reapply commits on top of another base tip"),
                FlagEntry::new("--hard", "Reset index and working tree (destructive)"),
                FlagEntry::new("--staged", "Operate on staged index changes"),
                FlagEntry::new("--amend", "Replace tip of current branch"),
                FlagEntry::new("-m", "Specify commit or tag message"),
            ],
        );
        cache.insert_entries(
            "cargo",
            vec![
                FlagEntry::new("--workspace", "Check or test all workspace members"),
                FlagEntry::new(
                    "--all-targets",
                    "Check binaries, tests, examples, and benches",
                ),
                FlagEntry::new(
                    "--release",
                    "Build optimized artifacts with release profile",
                ),
                FlagEntry::new("-p", "Target a specific workspace package"),
            ],
        );
        cache.insert_entries(
            "ls",
            vec![
                FlagEntry::new("-a", "Include entries starting with ."),
                FlagEntry::new("-l", "Use a long listing format"),
                FlagEntry::new("-h", "Print human-readable sizes"),
                FlagEntry::new("-R", "List subdirectories recursively"),
            ],
        );
        cache.insert_entries(
            "grep",
            vec![
                FlagEntry::new("-r", "Read all files under each directory recursively"),
                FlagEntry::new("-n", "Prefix each line with its line number"),
                FlagEntry::new("-i", "Ignore case distinctions in patterns"),
                FlagEntry::new("-E", "Interpret patterns as extended regular expressions"),
            ],
        );
        cache.insert_entries(
            "rg",
            vec![
                FlagEntry::new("-i", "Case-insensitive search"),
                FlagEntry::new("--files", "Print each file that would be searched"),
                FlagEntry::new("-t", "Only search files matching TYPE"),
                FlagEntry::new("-n", "Show line numbers"),
            ],
        );
        cache.insert_entries(
            "docker",
            vec![
                FlagEntry::new("-d", "Run container in background and print container ID"),
                FlagEntry::new("-it", "Allocate a pseudo-TTY and keep STDIN open"),
                FlagEntry::new("--rm", "Automatically remove the container when it exits"),
                FlagEntry::new("-p", "Publish container port(s) to the host"),
            ],
        );
        cache.insert_entries(
            "curl",
            vec![
                FlagEntry::new("-X", "Specify HTTP request method"),
                FlagEntry::new("-H", "Pass custom header(s) to server"),
                FlagEntry::new("-L", "Follow HTTP redirects"),
                FlagEntry::new("-s", "Silent or quiet mode"),
            ],
        );
        cache
    }

    /// Inserts or replaces cached flag descriptions for `command`.
    pub fn insert_entries(&mut self, command: impl Into<String>, entries: Vec<FlagEntry>) {
        self.by_command.insert(command.into(), entries);
    }

    /// Returns `true` when `command` already has cached entries.
    #[must_use]
    pub fn contains_command(&self, command: &str) -> bool {
        self.by_command.contains_key(command)
    }

    /// Looks up cached flags for `command` matching `partial_flag`, bounded by `limit`.
    #[must_use]
    pub fn lookup(&self, command: &str, partial_flag: &str, limit: usize) -> Vec<FlagEntry> {
        let Some(entries) = self.by_command.get(command) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter(|entry| entry.flag.starts_with(partial_flag))
            .take(limit)
            .cloned()
            .collect()
    }

    /// Invokes `<command> --help` locally (only for simple binary names) and caches results.
    pub fn scrape_help(&mut self, command: &str) -> usize {
        if !is_safe_binary_name(command) {
            return 0;
        }
        let Ok(output) = Command::new(command).arg("--help").output() else {
            return 0;
        };
        let combined = if output.stdout.is_empty() {
            String::from_utf8_lossy(&output.stderr).into_owned()
        } else {
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        let parsed = parse_help_output(&combined);
        let count = parsed.len();
        if !parsed.is_empty() {
            self.by_command.insert(command.to_string(), parsed);
        }
        count
    }
}

impl FlagEntry {
    /// Creates a [`FlagEntry`] from flag token and description text.
    #[must_use]
    pub fn new(flag: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            flag: flag.into(),
            summary: summary.into(),
        }
    }
}

// ---------- FUNCTIONS
/// Extracts `-f` / `--flag` rows from standard `--help` text.
#[must_use]
pub fn parse_help_output(help_text: &str) -> Vec<FlagEntry> {
    let mut entries = Vec::new();
    for line in help_text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('-') {
            continue;
        }
        if let Some((flag_part, desc_part)) = split_flag_and_description(trimmed) {
            for raw_flag in flag_part.split(',') {
                let token = raw_flag.split_whitespace().next().unwrap_or("").trim();
                if token.starts_with('-') && !desc_part.is_empty() {
                    entries.push(FlagEntry::new(token, desc_part));
                }
            }
        }
    }
    entries
}

/// Splits a `--help` option line at a double-space boundary separating flags from prose.
fn split_flag_and_description(line: &str) -> Option<(&str, &str)> {
    let gap = line.find("  ")?;
    let flags = line.get(..gap)?.trim();
    let desc = line.get(gap..)?.trim();
    Some((flags, desc))
}

/// Ensures `command` is a bare executable token with no shell metacharacters.
fn is_safe_binary_name(command: &str) -> bool {
    !command.is_empty()
        && command
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{FlagCache, parse_help_output};

    // HAPPY PATH
    #[test]
    fn parses_standard_help_text_and_filters_by_prefix() {
        let sample = "\
Usage: demo [OPTIONS]
  -a, --all      Show hidden files
  -l, --long     Use long listing format
";
        let entries = parse_help_output(sample);
        assert_eq!(entries.len(), 4);

        let mut cache = FlagCache::new();
        cache.insert_entries("demo", entries);
        let hits = cache.lookup("demo", "--a", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].summary, "Show hidden files");
    }
}
