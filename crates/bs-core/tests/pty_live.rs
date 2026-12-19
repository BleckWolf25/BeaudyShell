//! @file `pty_live.rs`
//!
//! @version 1.0.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Live end-to-end `ConPTY`/`PTY` tests: command execution, interrupt, `TUI` pass-through, exit, `WSL`.
//!
//! @description
//! Spawns the real backend pool against the host shell (plus the default `WSL`
//! distro when installed) and drives actual command execution through the
//! sentinel-wrapped dispatch path, the same route the cockpit uses. Every test
//! bounds itself with a generous timeout so a hung child fails the assertion
//! instead of blocking `cargo test` forever.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bs_core::{
    BackendDriver, BackendEvent, BackendTarget, PortablePtyPool, PtySizeSpec, TerminalEvent,
    detect_wsl_distros,
};

// ---------- CONSTANTS
/// Upper bound for one live `PTY` round-trip, shell startup included.
const EVENT_TIMEOUT: Duration = Duration::from_secs(60);

/// Poll interval while draining backend events.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Serializes live sessions: interrupts attach the whole test process to the
/// child console on Windows, which is unsafe while other sessions run.
static LIVE_LOCK: Mutex<()> = Mutex::new(());

/// Takes the cross-test lock, recovering from a poisoned mutex after a failure.
fn lock_live() -> MutexGuard<'static, ()> {
    LIVE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------- TYPES
/// Alternate-screen transitions observed from the `VT` stream.
#[derive(Clone, Copy, Debug, Default)]
struct AltScreenSeen {
    /// `[?1049h` observed at least once.
    entered: bool,
    /// `[?1049l` observed after entering.
    exited: bool,
}

/// Live backend session accumulating parsed terminal state for assertions.
struct LiveSession {
    pool: PortablePtyPool,
    backend: BackendTarget,
    text: String,
    executed: bool,
    finished: Option<i32>,
    exited: bool,
    alt_seen: AltScreenSeen,
}

// ---------- METHODS
impl LiveSession {
    /// Spawns an empty session; the child shell starts on the first dispatch.
    fn spawn(backend: BackendTarget) -> Self {
        Self {
            pool: PortablePtyPool::new(PtySizeSpec::default()),
            backend,
            text: String::new(),
            executed: false,
            finished: None,
            exited: false,
            alt_seen: AltScreenSeen::default(),
        }
    }

    /// Dispatches one wrapped command and waits for its completion marker or backend exit.
    fn run_command(&mut self, command: &str) -> Result<(), Box<dyn std::error::Error>> {
        self.text.clear();
        self.executed = false;
        self.finished = None;
        self.pool.send_command(&self.backend, command)?;
        self.wait_for(|s| s.finished.is_some() || s.exited);
        Ok(())
    }

    /// Writes raw bytes straight to the active `PTY` (the `TUI` pass-through path).
    fn send_raw(&mut self, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        self.pool.send_raw_bytes(&self.backend, bytes)?;
        Ok(())
    }

    /// Sends the `Ctrl+C` interrupt byte to the active session.
    fn interrupt(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        self.pool.interrupt(&self.backend)?;
        Ok(())
    }

    /// Drains backend events, tracking text, lifecycle markers, and alt-screen flips.
    fn pump(&mut self) {
        while let Some(event) = self.pool.try_recv_event() {
            match event {
                BackendEvent::Output { events, .. } => {
                    for ev in events {
                        match ev {
                            TerminalEvent::Text(chunk) => self.text.push_str(&chunk),
                            TerminalEvent::CommandExecuted => self.executed = true,
                            TerminalEvent::CommandFinished { exit_code } => {
                                self.finished = Some(exit_code);
                            }
                            TerminalEvent::AltScreenEntered => self.alt_seen.entered = true,
                            TerminalEvent::AltScreenExited => self.alt_seen.exited = true,
                            _ => {}
                        }
                    }
                }
                BackendEvent::Exited { .. } => self.exited = true,
                _ => {}
            }
        }
    }

    /// Pumps until `done` holds or [`EVENT_TIMEOUT`] elapses (the caller then asserts).
    fn wait_for(&mut self, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) && start.elapsed() < EVENT_TIMEOUT {
            std::thread::sleep(POLL_INTERVAL);
            self.pump();
        }
    }

    /// Requests graceful shutdown of the child shell.
    fn shutdown(&mut self) {
        self.pool.shutdown();
    }
}

/// Returns the shell command that sleeps long enough to be interrupted.
fn sleep_command(backend: &BackendTarget) -> &'static str {
    if backend.is_posix() {
        "sleep 60"
    } else {
        "Start-Sleep -Seconds 60"
    }
}

/// Returns `true` when at least one `WSL` distro is installed.
///
/// `wsl.exe --status` exits successfully even on a host with no distro, so the
/// distribution list is the reliable probe.
fn wsl_available() -> bool {
    cfg!(windows) && !detect_wsl_distros().is_empty()
}

// ---------- TESTS
// HAPPY PATH
#[test]
fn live_host_shell_executes_command_and_reports_exit_code_zero()
-> Result<(), Box<dyn std::error::Error>> {
    let _guard = lock_live();
    let backend = BackendTarget::default_for_host();
    let mut session = LiveSession::spawn(backend);
    session.run_command("echo pty-live-marker-123")?;

    assert!(
        !session.exited,
        "backend exited early; output: {}",
        session.text
    );
    assert!(
        session.text.contains("pty-live-marker-123"),
        "expected marker in stdout, got: {}",
        session.text
    );
    assert_eq!(session.finished, Some(0), "echo should exit cleanly");
    session.shutdown();
    Ok(())
}

#[test]
fn live_host_shell_tui_pass_through_enters_alt_screen_and_forwards_bytes()
-> Result<(), Box<dyn std::error::Error>> {
    let _guard = lock_live();
    let backend = BackendTarget::default_for_host();
    let mut session = LiveSession::spawn(backend);
    let (enter, leave) = if session.backend.is_posix() {
        (r"printf '\033[?1049h'", r"printf '\033[?1049l'")
    } else {
        (
            "Write-Host ([char]27 + '[?1049h')",
            "Write-Host ([char]27 + '[?1049l')",
        )
    };

    session.run_command(enter)?;
    assert!(
        session.alt_seen.entered,
        "expected AltScreenEntered, got: {}",
        session.text
    );

    // Raw bytes must travel the TUI pass-through write path without error.
    session.send_raw(b"\x1b[B")?;

    session.run_command(leave)?;
    assert!(
        session.alt_seen.exited,
        "expected AltScreenExited after leaving alt screen"
    );
    session.shutdown();
    Ok(())
}

#[test]
fn live_wsl_distro_executes_command_and_reports_exit_code_zero()
-> Result<(), Box<dyn std::error::Error>> {
    let _guard = lock_live();
    if !wsl_available() {
        println!("skipping: no WSL distro installed on this host");
        return Ok(());
    }
    let backend = BackendTarget::Wsl {
        distro: String::from("default"),
    };
    let mut session = LiveSession::spawn(backend);
    session.run_command("echo wsl-live-marker-42")?;

    assert!(
        session.text.contains("wsl-live-marker-42"),
        "expected marker in WSL stdout, got: {}",
        session.text
    );
    assert_eq!(session.finished, Some(0), "echo should exit cleanly");
    session.shutdown();
    Ok(())
}

// EDGE CASES
#[test]
fn live_host_shell_interrupt_stops_running_command() -> Result<(), Box<dyn std::error::Error>> {
    let _guard = lock_live();
    let backend = BackendTarget::default_for_host();
    let mut session = LiveSession::spawn(backend);
    session
        .pool
        .send_command(&session.backend, sleep_command(&session.backend))?;
    session.wait_for(|s| s.executed || s.finished.is_some() || s.exited);
    assert!(
        session.executed,
        "long sleep should reach the execution marker; output: {}",
        session.text
    );

    session.interrupt()?;
    // A working interrupt reports the finish marker in about a second; a full
    // sixty-second wait would mean the sleep simply ran to completion.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !(session.finished.is_some() || session.exited) && Instant::now() < deadline {
        std::thread::sleep(POLL_INTERVAL);
        session.pump();
    }
    assert!(
        session.finished.is_some() || session.exited,
        "Ctrl+C should terminate the running command; output: {}",
        session.text
    );
    session.shutdown();
    Ok(())
}

#[test]
fn live_host_shell_exit_command_terminates_session() -> Result<(), Box<dyn std::error::Error>> {
    let _guard = lock_live();
    let backend = BackendTarget::default_for_host();
    let mut session = LiveSession::spawn(backend);
    session.pool.send_command(&session.backend, "exit")?;
    session.wait_for(|s| s.exited);

    assert!(
        session.exited,
        "exit should EOF the PTY; output: {}",
        session.text
    );
    Ok(())
}
