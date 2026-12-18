//! @file `pty_probe.rs`
//!
//! @version 0.1.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Dogfood probe running a command on the real `PTY` backend and printing events.
// ---------- IMPORTS
use std::time::{Duration, Instant};

use bs_core::{
    BackendDriver, BackendEvent, BackendTarget, PortablePtyPool, PtySizeSpec, TerminalEvent,
};

// ---------- CONSTANTS
/// Maximum duration to wait for a single probe command completion.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Polling interval while draining backend events.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

// ---------- FUNCTIONS
/// Entry point spawning a host shell backend and printing streamed `TerminalEvent` items.
fn main() {
    let mut pool = PortablePtyPool::new(PtySizeSpec::default());
    let backend = match std::env::args().nth(1).as_deref() {
        Some("cmd") => BackendTarget::Cmd,
        Some("wsl") => BackendTarget::Wsl {
            distro: String::from("default"),
        },
        Some("bash") => BackendTarget::Bash,
        _ => BackendTarget::default_for_host(),
    };
    println!("backend: {}", backend.stable_id());

    if let Err(err) = pool.send_command(&backend, "echo probe-marker-123") {
        eprintln!("dispatch failed: {err}");
        pool.shutdown();
        return;
    }

    let start = Instant::now();
    let mut got_exit = false;
    while start.elapsed() < PROBE_TIMEOUT && !got_exit {
        while let Some(event) = pool.try_recv_event() {
            match event {
                BackendEvent::Output { backend: b, events } => {
                    for ev in events {
                        println!("[{b:?}] {ev:?}");
                        if matches!(ev, TerminalEvent::CommandFinished { .. }) {
                            got_exit = true;
                        }
                    }
                }
                BackendEvent::Exited { backend: b, reason } => {
                    println!("[{b:?}] EXITED: {reason}");
                    got_exit = true;
                }
                other => println!("other: {other:?}"),
            }
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    if !got_exit {
        println!(
            "TIMEOUT: no CommandFinished within {}s",
            PROBE_TIMEOUT.as_secs()
        );
    }
    pool.shutdown();
}
