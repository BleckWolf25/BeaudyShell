//! @file `pty_probe.rs`
//!
//! @summary Dogfood probe: spawns the real `ConPTY` backend, runs a command,
//!          and prints every parsed `TerminalEvent` to stdout.

use bs_core::{
    BackendDriver, BackendEvent, BackendTarget, PortablePtyPool, PtySizeSpec, TerminalEvent,
};
use std::time::{Duration, Instant};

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

    if let Err(e) = pool.send_command(&backend, "echo probe-marker-123") {
        eprintln!("dispatch failed: {e}");
        pool.shutdown();
        return;
    }

    let start = Instant::now();
    let mut got_exit = false;
    while start.elapsed() < Duration::from_secs(15) && !got_exit {
        while let Some(event) = pool.try_recv_event() {
            match event {
                BackendEvent::Output { backend: b, events } => {
                    for e in events {
                        println!("[{b:?}] {e:?}");
                        if matches!(e, TerminalEvent::CommandFinished { .. }) {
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
        std::thread::sleep(Duration::from_millis(50));
    }
    if !got_exit {
        println!("TIMEOUT: no CommandFinished within 15s");
    }
    pool.shutdown();
}
