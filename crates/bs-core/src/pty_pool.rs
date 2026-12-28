//! @file `pty_pool.rs`
//!
//! @version 0.4.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Persistent `ConPTY`/`PTY` backend pool driving `pwsh`, `wsl`, `cmd`, and `bash`.
//!
//! @since 13/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::error::CoreError;
use crate::osc::{TerminalEvent, VtStreamParser};
use crate::types::BackendTarget;
use crate::wrapper::{session_init_command, wrap_command_with_markers};

// ---------- CONSTANTS
/// Read buffer chunk size for `PTY` output threads.
const PTY_READ_BUF_BYTES: usize = 8192;

/// Monotonic command sequence number embedded into sentinel wrappers.
static NEXT_CMD_SEQ: AtomicU64 = AtomicU64::new(1);

// ---------- TYPES
/// Callback invoked by background `PTY` reader threads to wake the UI event loop.
pub type WakeCallback = Arc<dyn Fn() + Send + Sync>;

/// `PTY` viewport dimensions in terminal character cells.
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

    /// Sends an interrupt (`Ctrl+C` / `ETX`) byte to an active `backend` session.
    ///
    /// # Errors
    /// Returns [`CoreError`] when writing to an active session fails.
    fn interrupt(&mut self, backend: &BackendTarget) -> Result<(), CoreError>;

    /// Forwards raw keystroke bytes directly to an active `TUI` or running interactive command.
    ///
    /// # Errors
    /// Returns [`CoreError`] when the target backend is not active or write fails.
    fn send_raw_bytes(&mut self, backend: &BackendTarget, bytes: &[u8]) -> Result<(), CoreError>;

    /// Propagates window cell size changes across all active `PTY` handles.
    ///
    /// # Errors
    /// Returns [`CoreError`] if resizing any active `PTY` fails.
    fn resize(&mut self, size: PtySizeSpec) -> Result<(), CoreError>;

    /// Non-blocking poll for the next [`BackendEvent`].
    fn try_recv_event(&mut self) -> Option<BackendEvent>;

    /// Requests graceful shutdown of active child sessions.
    fn shutdown(&mut self);
}

/// Handle to one persistent shell session managed by [`PortablePtyPool`].
struct BackendSession {
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    /// Child shell process id, captured at spawn for console interrupts.
    #[cfg_attr(not(windows), allow(dead_code))]
    child_pid: Option<u32>,
    /// Set by [`PortablePtyPool::shutdown`] so the exit watcher kills the child.
    kill_switch: Arc<AtomicBool>,
    _reader_thread: JoinHandle<()>,
    _watcher_thread: JoinHandle<()>,
}

/// Parameters moved into the background `PTY` reader thread.
struct ReaderThreadArgs {
    backend: BackendTarget,
    reader: Box<dyn Read + Send>,
    event_tx: Sender<BackendEvent>,
    wake_hook: Option<WakeCallback>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
}

/// Parameters moved into the background child exit watcher thread.
struct ChildExitWatcherArgs {
    backend: BackendTarget,
    child: Box<dyn Child + Send + Sync>,
    event_tx: Sender<BackendEvent>,
    wake_hook: Option<WakeCallback>,
    kill_switch: Arc<AtomicBool>,
}

/// Spawn context passed to [`spawn_backend_session`].
struct SpawnArgs<'a> {
    backend: &'a BackendTarget,
    size: PtySizeSpec,
    cwd: &'a Path,
    event_tx: Sender<BackendEvent>,
    wake_hook: Option<WakeCallback>,
}

/// Production [`BackendDriver`] backed by `portable-pty` (`ConPTY` on Windows, `PTY` on Unix).
pub struct PortablePtyPool {
    size: PtySizeSpec,
    spawn_cwd: PathBuf,
    sessions: HashMap<BackendTarget, BackendSession>,
    event_tx: Sender<BackendEvent>,
    event_rx: Receiver<BackendEvent>,
    wake_hook: Option<WakeCallback>,
}

// ---------- METHODS
impl PortablePtyPool {
    /// Creates an empty [`PortablePtyPool`]; shells spawn lazily in the host current directory.
    #[must_use]
    pub fn new(size: PtySizeSpec) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        let spawn_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            size,
            spawn_cwd,
            sessions: HashMap::new(),
            event_tx,
            event_rx,
            wake_hook: None,
        }
    }

    /// Creates a [`PortablePtyPool`] that invokes `wake_hook` whenever `PTY` output arrives.
    #[must_use]
    pub fn with_wake_hook(size: PtySizeSpec, wake_hook: WakeCallback) -> Self {
        let mut pool = Self::new(size);
        pool.wake_hook = Some(wake_hook);
        pool
    }

    /// Updates the working directory used when lazily spawning subsequent backend sessions.
    pub fn set_spawn_cwd(&mut self, cwd: PathBuf) {
        if cwd.is_dir() {
            self.spawn_cwd = cwd;
        }
    }

    /// Ensures a persistent shell session exists for `backend`, spawning it if absent.
    fn ensure_session(
        &mut self,
        backend: &BackendTarget,
    ) -> Result<&mut BackendSession, CoreError> {
        if !self.sessions.contains_key(backend) {
            let session = spawn_backend_session(SpawnArgs {
                backend,
                size: self.size,
                cwd: &self.spawn_cwd,
                event_tx: self.event_tx.clone(),
                wake_hook: self.wake_hook.clone(),
            })?;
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

    fn interrupt(&mut self, backend: &BackendTarget) -> Result<(), CoreError> {
        let Some(session) = self.sessions.get(backend) else {
            return Ok(());
        };
        {
            let mut writer = session
                .writer
                .lock()
                .map_err(|_| CoreError::ChannelClosed)?;
            writer
                .write_all(&[0x03])
                .and_then(|()| writer.flush())
                .map_err(|err| CoreError::PtyIo {
                    backend: backend.stable_id(),
                    reason: err.to_string(),
                })?;
        }
        // A raw `0x03` byte only reaches `PSReadLine`; while a command runs, the
        // child shell (spawned in its own process group) ignores the synthesized
        // `CTRL_C_EVENT`. Deliver the console control event directly instead.
        #[cfg(windows)]
        if let Some(pid) = session.child_pid {
            send_windows_console_interrupt(pid);
        }
        Ok(())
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
        let event = self.event_rx.try_recv().ok()?;
        // Drop dead sessions immediately so the next command spawns a fresh shell.
        if let BackendEvent::Exited { ref backend, .. } = event {
            self.sessions.remove(backend);
        }
        Some(event)
    }

    fn shutdown(&mut self) {
        for (_, session) in self.sessions.drain() {
            session.kill_switch.store(true, Ordering::SeqCst);
            if let Ok(mut writer) = session.writer.lock() {
                let _ = writer.write_all(b"exit\r\n");
                let _ = writer.flush();
            }
        }
    }
}

// ---------- FUNCTIONS
/// Spawns one persistent `ConPTY`/`PTY` child shell and starts its non-blocking reader thread.
fn spawn_backend_session(args: SpawnArgs<'_>) -> Result<BackendSession, CoreError> {
    let backend = args.backend;
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: args.size.rows,
            cols: args.size.cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|err| CoreError::PtySpawn {
            backend: backend.stable_id(),
            reason: err.to_string(),
        })?;

    // The "ignore `Ctrl+C`" flag is inherited across `CreateProcess`: a host
    // that ignores `Ctrl+C` would pass that state to the shell, which would
    // then ignore the `CTRL_C_EVENT` behind the raw `0x03` interrupt byte.
    #[cfg(windows)]
    let _ = bs_win32::ensure_ctrl_c_delivery();

    let cmd = build_shell_command(backend, args.cwd);
    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|err| CoreError::PtySpawn {
            backend: backend.stable_id(),
            reason: err.to_string(),
        })?;
    let child_pid = child.process_id();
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

    if let Some(init_cmd) = session_init_command(backend)
        && let Ok(mut w) = writer.lock()
    {
        let _ = w.write_all(init_cmd.as_bytes());
        let _ = w.flush();
    }

    let thread_name = format!("bs-pty-{}", backend.stable_id());
    let reader_args = ReaderThreadArgs {
        backend: backend.clone(),
        reader,
        event_tx: args.event_tx.clone(),
        wake_hook: args.wake_hook.clone(),
        writer: Arc::clone(&writer),
    };
    let reader_thread = thread::Builder::new()
        .name(thread_name)
        .spawn(move || run_pty_reader_loop(reader_args))
        .map_err(|err| CoreError::Io {
            context: "spawning PTY reader thread",
            source: err,
        })?;

    // `ConPTY` output pipes do not reliably EOF when the client shell exits, so a
    // dedicated watcher polls the child handle and emits `Exited` directly.
    let kill_switch = Arc::new(AtomicBool::new(false));
    let watcher_args = ChildExitWatcherArgs {
        backend: backend.clone(),
        child,
        event_tx: args.event_tx,
        wake_hook: args.wake_hook,
        kill_switch: Arc::clone(&kill_switch),
    };
    let watcher_thread = thread::Builder::new()
        .name(format!("bs-pty-watch-{}", backend.stable_id()))
        .spawn(move || run_child_exit_watcher(watcher_args))
        .map_err(|err| CoreError::Io {
            context: "spawning child exit watcher thread",
            source: err,
        })?;

    Ok(BackendSession {
        master: pair.master,
        writer,
        child_pid,
        kill_switch,
        _reader_thread: reader_thread,
        _watcher_thread: watcher_thread,
    })
}

/// Continuously reads raw bytes from `reader`, parses events, and wakes the UI thread.
fn run_pty_reader_loop(mut args: ReaderThreadArgs) {
    let _ = args.event_tx.send(BackendEvent::Ready {
        backend: args.backend.clone(),
    });
    notify_wake(args.wake_hook.as_ref());

    let mut parser = VtStreamParser::new();
    let mut buf = [0_u8; PTY_READ_BUF_BYTES];

    loop {
        match args.reader.read(&mut buf) {
            Ok(0) => {
                let _ = args.event_tx.send(BackendEvent::Exited {
                    backend: args.backend,
                    reason: String::from("EOF"),
                });
                notify_wake(args.wake_hook.as_ref());
                break;
            }
            Ok(n) => {
                if let Some(slice) = buf.get(..n) {
                    let events = parser.advance(slice);
                    for event in &events {
                        // ConPTY stalls all output until its `CSI 6n` handshake is
                        // answered with a cursor-position report.
                        if matches!(event, TerminalEvent::CursorPositionRequested)
                            && let Ok(mut w) = args.writer.lock()
                        {
                            let _ = w.write_all(b"\x1b[1;1R");
                            let _ = w.flush();
                        }
                    }
                    if !events.is_empty() {
                        let _ = args.event_tx.send(BackendEvent::Output {
                            backend: args.backend.clone(),
                            events,
                        });
                        notify_wake(args.wake_hook.as_ref());
                    }
                }
            }
            Err(err) => {
                let _ = args.event_tx.send(BackendEvent::Exited {
                    backend: args.backend,
                    reason: err.to_string(),
                });
                notify_wake(args.wake_hook.as_ref());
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

// ---------- WINDOWS CONSOLE INTERRUPT
/// Delivers a `CTRL_C_EVENT` to the child shell's process group on Windows.
///
/// See [`bs_win32::send_console_interrupt`]: the raw `0x03` byte written above
/// only reaches `PSReadLine`, while the child spawned with
/// `CREATE_NEW_PROCESS_GROUP` ignores the synthesized event while a command
/// runs. This is the no-`unsafe` bridge to the small `FFI` helper crate.
#[cfg(windows)]
fn send_windows_console_interrupt(child_pid: u32) {
    // Best-effort: when the event cannot be delivered (child already gone) the
    // shell keeps running and the user can interrupt again.
    let _ = bs_win32::send_console_interrupt(child_pid);
}

/// Polls the child shell until it terminates and emits [`BackendEvent::Exited`].
///
/// Honors the kill switch so [`PortablePtyPool::shutdown`] can terminate a child
/// that ignores a graceful exit request.
fn run_child_exit_watcher(mut args: ChildExitWatcherArgs) {
    loop {
        match args.child.try_wait() {
            Ok(Some(status)) => {
                let reason = format!("child exited with code {}", status.exit_code());
                let _ = args.event_tx.send(BackendEvent::Exited {
                    backend: args.backend,
                    reason,
                });
                notify_wake(args.wake_hook.as_ref());
                break;
            }
            Ok(None) => {
                if args.kill_switch.load(Ordering::SeqCst) {
                    let _ = args.child.kill();
                    let _ = args.child.wait();
                    let _ = args.event_tx.send(BackendEvent::Exited {
                        backend: args.backend,
                        reason: String::from("child killed during pool shutdown"),
                    });
                    notify_wake(args.wake_hook.as_ref());
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            Err(err) => {
                let _ = args.event_tx.send(BackendEvent::Exited {
                    backend: args.backend,
                    reason: err.to_string(),
                });
                notify_wake(args.wake_hook.as_ref());
                break;
            }
        }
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

/// Builds the OS shell launch [`CommandBuilder`] for `backend` rooted at `cwd`.
fn build_shell_command(backend: &BackendTarget, cwd: &Path) -> CommandBuilder {
    let mut cmd = match backend {
        BackendTarget::Pwsh => {
            let mut c = CommandBuilder::new(resolve_pwsh_executable());
            // Prompt suppression lives on the command line: a written init
            // paste can be swallowed by `PSReadLine` before it reads input.
            c.args([
                "-NoLogo",
                "-NoProfile",
                "-NoExit",
                "-Command",
                "function global:prompt { '' }",
            ]);
            c
        }
        BackendTarget::Cmd => {
            let mut c = CommandBuilder::new("cmd.exe");
            c.args(["/Q", "/K", "@echo off"]);
            c
        }
        BackendTarget::Wsl { distro } => {
            let mut c = CommandBuilder::new("wsl.exe");
            c.env("WSL_UTF8", "1");
            if !distro.is_empty() && !distro.eq_ignore_ascii_case("default") {
                c.args(["-d", distro]);
            }
            c
        }
        BackendTarget::Bash => {
            // A parent that ignored `SIGINT` passes that disposition through
            // `exec`, which makes `bash` and its children ignore `Ctrl+C`.
            // GNU `env` restores the default disposition before starting bash.
            #[cfg(target_os = "linux")]
            let mut c = {
                let mut c = CommandBuilder::new("env");
                c.args(["--default-signal=SIGINT", "bash", "--noprofile", "--norc"]);
                c
            };
            #[cfg(not(target_os = "linux"))]
            let mut c = {
                let mut c = CommandBuilder::new("bash");
                c.args(["--noprofile", "--norc"]);
                c
            };
            // Empty `PS1`/`PS2` from the environment suppress the prompts
            // without a written init line.
            c.env("PS1", "");
            c.env("PS2", "");
            c
        }
    };
    if cwd.is_dir() {
        cmd.cwd(cwd);
    }
    cmd
}
