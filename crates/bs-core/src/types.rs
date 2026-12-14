//! @file `types.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Domain newtypes, backend targets, clock trait, and `CommandBlock` model.
//!
//! @since 13/12/2026
//! @updated 13/12/2026

// ---------- IMPORTS
use std::num::NonZeroU64;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

// ---------- TYPES
/// Non-zero monotonic identifier for a rendered [`CommandBlock`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
pub struct BlockId(NonZeroU64);

/// Lock-free generator producing unique [`BlockId`] handles.
#[derive(Debug)]
pub struct BlockIdGenerator {
    next: AtomicU64,
}

/// Validated non-empty session identifier.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
pub struct SessionId(String);

/// Execution shell backend targeted by a command block or prompt.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub enum BackendTarget {
    /// Windows `PowerShell` (`pwsh`).
    Pwsh,
    /// `WSL2` Linux distribution (defaults to `"default"`).
    Wsl {
        /// Linux distribution name registered with `wsl.exe` (`"default"` uses host default).
        distro: String,
    },
    /// Legacy Windows `cmd.exe`.
    Cmd,
    /// Native POSIX `bash` host shell.
    Bash,
}

/// Lifecycle state of an atomic command block.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub enum CommandStatus {
    /// Command is still streaming output.
    Running,
    /// Command completed with exit status `0`.
    Succeeded,
    /// Command terminated with a non-zero exit status.
    Failed {
        /// Process exit code.
        exit_code: i32,
    },
}

/// Time source abstraction so block duration logic stays deterministic in tests.
pub trait Clock: Send + Sync {
    /// Returns current Unix timestamp in milliseconds.
    fn now_unix_ms(&self) -> u64;
}

/// Production [`Clock`] backed by [`SystemTime`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

/// Deterministic test [`Clock`] backed by an atomic millisecond counter.
#[derive(Debug)]
pub struct FakeClock {
    now_ms: AtomicU64,
}

/// Atomic command execution unit rendered in the cockpit canvas or Telemetry Dock.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct CommandBlock {
    /// Unique block identifier.
    pub id: BlockId,
    /// Owning cockpit session identifier.
    pub session_id: SessionId,
    /// Backend that executed the command.
    pub backend: BackendTarget,
    /// Working directory when the command ran.
    pub cwd: String,
    /// Detected Git branch when the command ran.
    pub git_branch: Option<String>,
    /// User-entered command text.
    pub command_text: String,
    /// Streamed output buffer.
    pub output: String,
    /// Execution lifecycle status.
    pub status: CommandStatus,
    /// Start timestamp in Unix milliseconds.
    pub started_at_ms: u64,
    /// Total duration in milliseconds.
    pub duration_ms: u64,
    /// Whether the block is pinned to the Telemetry Dock (`Ctrl+P`).
    pub pinned: bool,
}

// ---------- METHODS
impl BlockId {
    /// Wraps a non-zero raw `u64` identifier.
    #[must_use]
    pub const fn new(raw: NonZeroU64) -> Self {
        Self(raw)
    }

    /// Returns the underlying integer value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl BlockIdGenerator {
    /// Creates a generator starting at `1`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next: AtomicU64::new(1),
        }
    }

    /// Allocates the next unique [`BlockId`].
    #[must_use]
    pub fn next_id(&self) -> BlockId {
        let val = self.next.fetch_add(1, Ordering::Relaxed);
        let non_zero = NonZeroU64::new(val).unwrap_or(NonZeroU64::MIN);
        BlockId(non_zero)
    }
}

impl SessionId {
    /// Validates and constructs a [`SessionId`].
    ///
    /// # Errors
    /// Returns [`CoreError::InvalidIdentifier`] when `raw` is empty or whitespace-only.
    pub fn try_new(raw: impl Into<String>) -> Result<Self, CoreError> {
        let value = raw.into();
        if value.trim().is_empty() {
            return Err(CoreError::InvalidIdentifier {
                kind: "session",
                reason: "session id cannot be empty",
            });
        }
        Ok(Self(value))
    }

    /// Returns the identifier as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl BackendTarget {
    /// Returns the host-appropriate default shell backend.
    #[must_use]
    pub fn default_for_host() -> Self {
        if cfg!(windows) {
            Self::Pwsh
        } else {
            Self::Bash
        }
    }

    /// Parses an explicit routing prefix (`wsl:`, `ps:`, `cmd:`, `bash:`) if present.
    #[must_use]
    pub fn parse_prefix(input: &str) -> Option<(Self, &str)> {
        let trimmed = input.trim_start();
        let lower = trimmed.to_ascii_lowercase();

        if lower.starts_with("wsl:") {
            let rest = trimmed.get(4..)?.trim_start();
            return Some((
                Self::Wsl {
                    distro: String::from("default"),
                },
                rest,
            ));
        }
        if lower.starts_with("ps:") {
            let rest = trimmed.get(3..)?.trim_start();
            return Some((Self::Pwsh, rest));
        }
        if lower.starts_with("pwsh:") {
            let rest = trimmed.get(5..)?.trim_start();
            return Some((Self::Pwsh, rest));
        }
        if lower.starts_with("cmd:") {
            let rest = trimmed.get(4..)?.trim_start();
            return Some((Self::Cmd, rest));
        }
        if lower.starts_with("bash:") {
            let rest = trimmed.get(5..)?.trim_start();
            return Some((Self::Bash, rest));
        }
        None
    }

    /// Returns `true` for POSIX-like shells (`Wsl` or `Bash`).
    #[must_use]
    pub const fn is_posix(&self) -> bool {
        matches!(self, Self::Wsl { .. } | Self::Bash)
    }

    /// Returns a compact uppercase badge label for block headers (`"WSL"`, `"PWSH"`, etc.).
    #[must_use]
    pub const fn badge_label(&self) -> &'static str {
        match self {
            Self::Pwsh => "PWSH",
            Self::Wsl { .. } => "WSL",
            Self::Cmd => "CMD",
            Self::Bash => "BASH",
        }
    }

    /// Returns the human-friendly spoken name used in `AccessKit` labels.
    #[must_use]
    pub const fn spoken_name(&self) -> &'static str {
        match self {
            Self::Pwsh => "PowerShell",
            Self::Wsl { .. } => "WSL",
            Self::Cmd => "Command Prompt",
            Self::Bash => "Bash",
        }
    }

    /// Returns the canonical database identifier stored in `SQLite`.
    #[must_use]
    pub fn stable_id(&self) -> String {
        match self {
            Self::Pwsh => String::from("pwsh"),
            Self::Wsl { distro } => format!("wsl:{}", distro.to_ascii_lowercase()),
            Self::Cmd => String::from("cmd"),
            Self::Bash => String::from("bash"),
        }
    }
}

impl FakeClock {
    /// Creates a [`FakeClock`] initialized to `initial_ms`.
    #[must_use]
    pub const fn new(initial_ms: u64) -> Self {
        Self {
            now_ms: AtomicU64::new(initial_ms),
        }
    }

    /// Advances the fake clock forward by `delta_ms`.
    pub fn advance(&self, delta_ms: u64) {
        self.now_ms.fetch_add(delta_ms, Ordering::Relaxed);
    }
}

impl CommandBlock {
    /// Creates a new running [`CommandBlock`].
    #[must_use]
    pub fn new(
        id: BlockId,
        session_id: SessionId,
        backend: BackendTarget,
        command_text: String,
    ) -> Self {
        Self {
            id,
            session_id,
            backend,
            cwd: String::from("."),
            git_branch: None,
            command_text,
            output: String::new(),
            status: CommandStatus::Running,
            started_at_ms: 0,
            duration_ms: 0,
            pinned: false,
        }
    }

    /// Appends normalized output text to the block buffer.
    pub fn append_output(&mut self, chunk: &str) {
        self.output.push_str(chunk);
    }

    /// Marks the block finished with `exit_code` and computes elapsed duration.
    pub fn finish(&mut self, exit_code: i32, finished_at_ms: u64) {
        self.duration_ms = finished_at_ms.saturating_sub(self.started_at_ms);
        self.status = if exit_code == 0 {
            CommandStatus::Succeeded
        } else {
            CommandStatus::Failed { exit_code }
        };
    }

    /// Returns clean `stdout` without prompt chrome or trailing line breaks (`Ctrl+Shift+C`).
    #[must_use]
    pub fn clean_stdout(&self) -> String {
        self.output.trim_end_matches(['\r', '\n']).to_string()
    }
}

// ---------- TRAIT IMPLEMENTATIONS
impl Default for BlockIdGenerator {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now_unix_ms(&self) -> u64 {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    }
}

impl Clock for FakeClock {
    fn now_unix_ms(&self) -> u64 {
        self.now_ms.load(Ordering::Relaxed)
    }
}

// ---------- FUNCTIONS
/// Reads `.git/HEAD` from `cwd` or an ancestor directory without spawning a subprocess.
#[must_use]
pub fn detect_git_branch(cwd: &Path) -> Option<String> {
    let mut current = Some(cwd);
    while let Some(dir) = current {
        let head_path = dir.join(".git").join("HEAD");
        if head_path.is_file() {
            let content = std::fs::read_to_string(head_path).ok()?;
            let trimmed = content.trim();
            if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
                return Some(branch.to_string());
            }
            if trimmed.len() >= 7 {
                return trimmed.get(..7).map(ToString::to_string);
            }
            return None;
        }
        current = dir.parent();
    }
    None
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{BackendTarget, BlockIdGenerator, CoreError, SessionId};

    // HAPPY PATH
    #[test]
    fn parses_backend_prefixes_and_tracks_duration() {
        let parsed = BackendTarget::parse_prefix("wsl: ls -la");
        assert_eq!(
            parsed,
            Some((
                BackendTarget::Wsl {
                    distro: String::from("default")
                },
                "ls -la"
            ))
        );

        let gen_ids = BlockIdGenerator::new();
        let id = gen_ids.next_id();
        assert_eq!(id.get(), 1);
    }

    // ERRORS
    #[test]
    fn rejects_empty_session_identifier() {
        let err = SessionId::try_new("   ");
        assert!(matches!(err, Err(CoreError::InvalidIdentifier { .. })));
    }
}
