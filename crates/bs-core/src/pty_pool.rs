//! @file `pty_pool.rs`
//!
//! @version 0.2.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Persistent `ConPTY`/`PTY` backend pool driving `pwsh`, `wsl`, `cmd`, and `bash`.
//!
//! @since 13/12/2026
//! @updated 13/12/2026

// ---------- IMPORTS
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::error::CoreError;
use crate::osc::{TerminalEvent, VtStreamParser};
use crate::types::BackendTarget;

// ---------- CONSTANTS
/// Read buffer chunk size for PTY output threads.
const PTY_READ_BUF_BYTES: usize = 8192;

/// Monotonic command sequence number embedded into sentinel wrappers.
static NEXT_CMD_SEQ: AtomicU64 = AtomicU64::new(1);

// ---------- TYPES
/// Callback invoked by background PTY reader threads to wake the UI event loop.
pub type WakeCallback = Arc<dyn Fn() + Send + Sync>;

/// PTY viewport dimensions in terminal character cells.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PtySizeSpec {
    /// Visible terminal row count.
    pub rows: u16,
    /// Visible terminal column count.
    pub cols: u16,
}

/// Asynchronous events emitted by a [`BackendDriver`] to the UI event loop.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum BackendEvent {
    /// Persistent backend spawned and is ready for commands.
    Ready {
        /// Backend that became ready.
        backend: BackendTarget,
    },
    /// Parsed terminal output or semantic `OSC` state transition.
    Output {
        /// Source backend.
        backend: BackendTarget,
        /// Ordered events extracted from the stream chunk.
        events: Vec<TerminalEvent>,
    },
    /// Backend child shell exited.
    Exited {
        /// Backend that terminated.
        backend: BackendTarget,
        /// Termination description.
        reason: String,
    },
}

/// Host-agnostic backend router interface for real `ConPTY`/`PTY` pools and test mocks.
pub trait BackendDriver {
    /// Dispatches a command line to `backend`, spawning the persistent shell lazily if needed.
    ///
    /// # Errors
    /// Returns [`CoreError`] when spawning or writing to the backend fails.
    fn send_command(&mut self, backend: &BackendTarget, command: &str) -> Result<(), CoreError>;

    /// Forwards raw keystroke bytes directly to an active alternate-screen TUI.
    ///
    /// # Errors
    /// Returns [`CoreError`] when the target backend is not active or write fails.
    fn send_raw_bytes(&mut self, backend: &BackendTarget, bytes: &[u8]) -> Result<(), CoreError>;

    /// Propagates window cell size changes across all active PTY handles.
    ///
    /// # Errors
    /// Returns [`CoreError`] if resizing any active PTY fails.
    fn resize(&mut self, size: PtySizeSpec) -> Result<(), CoreError>;

    /// Non-blocking poll for the next [`BackendEvent`].
    fn try_recv_event(&mut self) -> Option<BackendEvent>;

    /// Requests graceful shutdown of active child sessions.
    fn shutdown(&mut self);
}

/// Handle to one persistent shell session managed by [`PortablePtyPool`].
struct BackendSession {
    master: Box<dyn MasterPty + Send>,
    /// Shared with the reader thread so it can answer terminal queries (DSR/CPR).
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    _reader_thread: JoinHandle<()>,
}

/// Production [`BackendDriver`] backed by `portable-pty` (`ConPTY` on Windows, `PTY` on Unix).
pub struct PortablePtyPool {
    size: PtySizeSpec,
    sessions: HashMap<BackendTarget, BackendSession>,
    event_tx: Sender<BackendEvent>,
    event_rx: Receiver<BackendEvent>,
    wake_hook: Option<WakeCallback>,
}

// ---------- METHODS
impl PortablePtyPool {
    /// Creates an empty [`PortablePtyPool`]; shells spawn lazily so startup stays under `60ms`.
    #[must_use]
    pub fn new(size: PtySizeSpec) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        Self {
            size,
            sessions: HashMap::new(),
            event_tx,
            event_rx,
            wake_hook: None,
        }
    }

    /// Creates a [`PortablePtyPool`] that invokes `wake_hook` whenever PTY output arrives.
    #[must_use]
    pub fn with_wake_hook(size: PtySizeSpec, wake_hook: WakeCallback) -> Self {
        let mut pool = Self::new(size);
        pool.wake_hook = Some(wake_hook);
        pool
    }

    /// Ensures a persistent shell session exists for `backend`, spawning it if absent.
    fn ensure_session(
        &mut self,
        backend: &BackendTarget,
    ) -> Result<&mut BackendSession, CoreError> {
        if !self.sessions.contains_key(backend) {
            let session = spawn_backend_session(
                backend,
                self.size,
                self.event_tx.clone(),
                self.wake_hook.clone(),
            )?;
            self.sessions.insert(backend.clone(), session);
        }
        self.sessions
            .get_mut(backend)
            .ok_or_else(|| CoreError::PtySpawn {
                backend: backend.stable_id(),
                reason: String::from("session vanished immediately after insert"),
            })
    }
}

// ---------- TRAIT IMPLEMENTATIONS
impl Default for PtySizeSpec {
    fn default() -> Self {
        Self {
            rows: 36,
            cols: 120,
        }
    }
}

impl BackendDriver for PortablePtyPool {
    fn send_command(&mut self, backend: &BackendTarget, command: &str) -> Result<(), CoreError> {
        let seq = NEXT_CMD_SEQ.fetch_add(1, Ordering::Relaxed);
        let wrapped = wrap_command_with_markers(backend, command, seq);
        let session = self.ensure_session(backend)?;
        let mut writer = session
            .writer
            .lock()
            .map_err(|_| CoreError::ChannelClosed)?;
        writer
            .write_all(wrapped.as_bytes())
            .and_then(|()| writer.flush())
            .map_err(|err| CoreError::PtyIo {
                backend: backend.stable_id(),
                reason: err.to_string(),
            })
    }

    fn send_raw_bytes(&mut self, backend: &BackendTarget, bytes: &[u8]) -> Result<(), CoreError> {
        let session = self.ensure_session(backend)?;
        let mut writer = session
            .writer
            .lock()
            .map_err(|_| CoreError::ChannelClosed)?;
        writer
            .write_all(bytes)
            .and_then(|()| writer.flush())
            .map_err(|err| CoreError::PtyIo {
                backend: backend.stable_id(),
                reason: err.to_string(),
            })
    }

    fn resize(&mut self, size: PtySizeSpec) -> Result<(), CoreError> {
        self.size = size;
        let pty_size = PtySize {
            rows: size.rows,
            cols: size.cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        for (backend, session) in &self.sessions {
            session
                .master
                .resize(pty_size)
                .map_err(|err| CoreError::PtyIo {
                    backend: backend.stable_id(),
                    reason: err.to_string(),
                })?;
        }
        Ok(())
    }

    fn try_recv_event(&mut self) -> Option<BackendEvent> {
        self.event_rx.try_recv().ok()
    }

    fn shutdown(&mut self) {
        for (_, session) in self.sessions.drain() {
            if let Ok(mut writer) = session.writer.lock() {
                let _ = writer.write_all(b"exit\n");
                let _ = writer.flush();
            }
        }
    }
}

// ---------- FUNCTIONS
/// Spawns one persistent `ConPTY`/`PTY` child shell and starts its non-blocking reader thread.
fn spawn_backend_session(
    backend: &BackendTarget,
    size: PtySizeSpec,
    event_tx: Sender<BackendEvent>,
    wake_hook: Option<WakeCallback>,
) -> Result<BackendSession, CoreError> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: size.rows,
            cols: size.cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|err| CoreError::PtySpawn {
            backend: backend.stable_id(),
            reason: err.to_string(),
        })?;

    let cmd = build_shell_command(backend);
    let _child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|err| CoreError::PtySpawn {
            backend: backend.stable_id(),
            reason: err.to_string(),
        })?;
    // Drop the slave handle immediately so EOF fires when the child exits.
    drop(pair.slave);

    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|err| CoreError::PtySpawn {
            backend: backend.stable_id(),
            reason: err.to_string(),
        })?;
    let writer = Arc::new(Mutex::new(pair.master.take_writer().map_err(|err| {
        CoreError::PtySpawn {
            backend: backend.stable_id(),
            reason: err.to_string(),
        }
    })?));

    let backend_clone = backend.clone();
    let thread_name = format!("bs-pty-{}", backend.stable_id());
    let reader_writer = Arc::clone(&writer);
    let reader_thread = thread::Builder::new()
        .name(thread_name)
        .spawn(move || {
            run_pty_reader_loop(
                backend_clone,
                reader,
                &event_tx,
                wake_hook.as_ref(),
                &reader_writer,
            );
        })
        .map_err(|err| CoreError::Io {
            context: "spawning PTY reader thread",
            source: err,
        })?;

    Ok(BackendSession {
        master: pair.master,
        writer,
        _reader_thread: reader_thread,
    })
}

/// Continuously reads raw bytes from `reader`, parses events, and wakes the UI thread.
#[allow(clippy::too_many_arguments)]
fn run_pty_reader_loop(
    backend: BackendTarget,
    mut reader: Box<dyn Read + Send>,
    event_tx: &Sender<BackendEvent>,
    wake_hook: Option<&WakeCallback>,
    writer: &Mutex<Box<dyn Write + Send>>,
) {
    let _ = event_tx.send(BackendEvent::Ready {
        backend: backend.clone(),
    });
    notify_wake(wake_hook);

    let mut parser = VtStreamParser::new();
    let mut buf = [0_u8; PTY_READ_BUF_BYTES];

    loop {
        match reader.read(&mut buf) {
            Ok(0) => {
                let _ = event_tx.send(BackendEvent::Exited {
                    backend,
                    reason: String::from("EOF"),
                });
                notify_wake(wake_hook);
                break;
            }
            Ok(n) => {
                if let Some(slice) = buf.get(..n) {
                    let events = parser.advance(slice);
                    for event in &events {
                        // ConPTY stalls all output until its `CSI 6n` handshake is
                        // answered with a cursor-position report.
                        if matches!(event, TerminalEvent::CursorPositionRequested)
                            && let Ok(mut w) = writer.lock()
                        {
                            let _ = w.write_all(b"\x1b[1;1R");
                            let _ = w.flush();
                        }
                    }
                    if !events.is_empty() {
                        let _ = event_tx.send(BackendEvent::Output {
                            backend: backend.clone(),
                            events,
                        });
                        notify_wake(wake_hook);
                    }
                }
            }
            Err(err) => {
                let _ = event_tx.send(BackendEvent::Exited {
                    backend,
                    reason: err.to_string(),
                });
                notify_wake(wake_hook);
                break;
            }
        }
    }
}

/// Invokes the optional UI event-loop wakeup callback.
fn notify_wake(wake_hook: Option<&WakeCallback>) {
    if let Some(cb) = wake_hook {
        cb();
    }
}

/// Resolves `pwsh.exe` when installed on Windows, falling back to `powershell.exe`.
fn resolve_pwsh_executable() -> &'static str {
    if !cfg!(windows) {
        return "pwsh";
    }
    let has_pwsh = std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| dir.join("pwsh.exe").is_file())
    });
    if has_pwsh {
        "pwsh.exe"
    } else {
        "powershell.exe"
    }
}

/// Builds the OS shell launch [`CommandBuilder`] for `backend`.
fn build_shell_command(backend: &BackendTarget) -> CommandBuilder {
    match backend {
        BackendTarget::Pwsh => {
            let mut cmd = CommandBuilder::new(resolve_pwsh_executable());
            cmd.args(["-NoLogo", "-NoProfile"]);
            cmd
        }
        BackendTarget::Wsl { distro } => {
            let mut cmd = CommandBuilder::new("wsl.exe");
            if !distro.is_empty() && !distro.eq_ignore_ascii_case("default") {
                cmd.args(["-d", distro]);
            }
            cmd
        }
        BackendTarget::Cmd => {
            let mut cmd = CommandBuilder::new("cmd.exe");
            cmd.arg("/Q");
            cmd
        }
        BackendTarget::Bash => {
            let mut cmd = CommandBuilder::new("bash");
            cmd.args(["--noprofile", "--norc"]);
            cmd
        }
    }
}

/// Wraps a command with ConPTY-safe runtime-constructed `__BSC:` and `__BSD:` markers.
///
/// The marker prefix is constructed dynamically (`[char]67`, `\x43`, `%_bs%`) so PTY
/// stdin echoes do not falsely trigger start/end detection.
#[must_use]
pub fn wrap_command_with_markers(backend: &BackendTarget, command: &str, seq: u64) -> String {
    let clean = command.trim_end_matches(['\r', '\n']);
    match backend {
        BackendTarget::Pwsh => format!(
            "Write-Host \"__BS$([char]67):{seq}__\"; \
             $global:LASTEXITCODE = 0; {clean}; \
             $bsEc = if ($LASTEXITCODE) {{ $LASTEXITCODE }} elseif ($?) {{ 0 }} else {{ 1 }}; \
             Write-Host \"\"; \
             Write-Host \"__BS$([char]68):{seq}:${{bsEc}}:$($PWD.Path)__\"\r\n"
        ),
        BackendTarget::Cmd => format!(
            "set _bsc=C&& set _bsd=D&& call echo __BS%_bsc%:{seq}__&& \
             {clean} && call echo.&& call echo __BS%_bsd%:{seq}:%ERRORLEVEL%:%CD%__\r\n"
        ),
        BackendTarget::Wsl { .. } | BackendTarget::Bash => format!(
            "printf '__BS\\x43:{seq}__\\n'; {clean}; \
             printf '\\n__BS\\x44:{seq}:%d:%s__\\n' \"$?\" \"$PWD\"\n"
        ),
    }
}

/// Backward-compatible alias calling [`wrap_command_with_markers`] with sequence `1`.
#[must_use]
pub fn wrap_command_with_osc133(backend: &BackendTarget, command: &str) -> String {
    wrap_command_with_markers(backend, command, 1)
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{BackendTarget, wrap_command_with_markers};

    // HAPPY PATH
    #[test]
    fn wraps_commands_without_literal_marker_in_stdin_echo() {
        let bash_cmd = wrap_command_with_markers(&BackendTarget::Bash, "cargo test", 7);
        assert!(!bash_cmd.contains("__BSC:"));
        assert!(!bash_cmd.contains("__BSD:"));
        assert!(bash_cmd.contains(r"\x43:7__"));
        assert!(bash_cmd.contains("cargo test"));

        let pwsh_cmd = wrap_command_with_markers(&BackendTarget::Pwsh, "Get-Location", 9);
        assert!(!pwsh_cmd.contains("__BSC:"));
        assert!(!pwsh_cmd.contains("__BSD:"));
        assert!(pwsh_cmd.contains("[char]67):9__"));
        assert!(pwsh_cmd.contains("${bsEc}"));
    }
}
