//! @file `lib.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Minimal Windows console `FFI` helpers for delivering `Ctrl+C` to `ConPTY` child shells.
//!
//! @description
//! `ConPTY` input translation turns a raw `0x03` byte into a `CTRL_C_EVENT`
//! addressed to the console's process group. Two failure modes are covered
//! here: a child shell that inherited the "ignore `Ctrl+C`" flag never reacts
//! to the event, so `ensure_ctrl_c_delivery` clears the flag in this process
//! before the child is spawned (the flag is inherited across `CreateProcess`);
//! and a shell spawned with `CREATE_NEW_PROCESS_GROUP` ignores the synthesized
//! event while a command runs, so `send_console_interrupt` attaches to the
//! child's console and signals its process group directly, the same approach
//! used by mature terminal emulators. Kept separate from `bs-core` because
//! that crate forbids `unsafe` code. The crate is empty on non-Windows hosts,
//! so the module docs avoid intra-doc links that cannot resolve there.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

#![cfg(windows)]
#![warn(missing_docs)]

// ---------- CONSTANTS
/// `CTRL_C_EVENT` control-event identifier for `GenerateConsoleCtrlEvent`.
const CTRL_C_EVENT: u32 = 0;

/// `AttachConsole` pseudo process id attaching to the parent process console.
const ATTACH_PARENT_PROCESS: u32 = u32::MAX;

// ---------- FFI
#[link(name = "kernel32")]
unsafe extern "system" {
    fn FreeConsole() -> i32;
    fn AttachConsole(process_id: u32) -> i32;
    fn GenerateConsoleCtrlEvent(event: u32, process_group: u32) -> i32;
    fn GetConsoleWindow() -> isize;
    fn SetConsoleCtrlHandler(
        handler: Option<unsafe extern "system" fn(u32) -> i32>,
        add: i32,
    ) -> i32;
}

/// Control-event handler that swallows events while an interrupt is forwarded.
///
/// Returns nonzero so Windows treats the event as handled and does not
/// terminate this process.
unsafe extern "system" fn swallow_control_event(_event: u32) -> i32 {
    1
}

// ---------- FUNCTIONS
/// Clears the inherited "ignore `Ctrl+C`" flag so spawned children receive it.
///
/// The flag is inherited across `CreateProcess`: a host process launched with
/// `Ctrl+C` ignored (common for test runners and automation harnesses) passes
/// that state down to the `ConPTY` shell, which then silently ignores the
/// `CTRL_C_EVENT` that `ConPTY` synthesizes from a raw `0x03` input byte.
/// Calling this once before spawning the shell restores default delivery.
/// Returns `true` when the flag is now cleared.
#[must_use]
pub fn ensure_ctrl_c_delivery() -> bool {
    // SAFETY: `SetConsoleCtrlHandler` with a `NULL` handler only toggles this
    // process's own ignore flag; it installs no callback and cannot unwind.
    unsafe { SetConsoleCtrlHandler(None, 0) != 0 }
}
/// Delivers a `CTRL_C_EVENT` to the child shell's process group.
///
/// Temporarily detaches this process from its console, attaches to the console
/// of `child_pid`, and signals that process group. The foreground command in
/// the child shell is interrupted without signalling this process, which never
/// joins the child's process group. Returns `true` when the event was sent.
///
/// This function is only meaningful on Windows; callers gate it themselves.
#[must_use]
pub fn send_console_interrupt(child_pid: u32) -> bool {
    // SAFETY: the four console APIs are thread-safe. The detach/attach window
    // only moves this process between consoles; the original console (when one
    // exists) is restored best-effort afterwards.
    unsafe {
        // The forwarded event can also reach this process once it attaches to
        // the child's console. Swallow it here so the host is never terminated
        // by the interrupt it sends on the user's behalf.
        let guarded = SetConsoleCtrlHandler(Some(swallow_control_event), 1) != 0;
        let had_console = GetConsoleWindow() != 0;
        if FreeConsole() == 0 {
            if guarded {
                let _ = SetConsoleCtrlHandler(Some(swallow_control_event), 0);
            }
            if had_console {
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
            return false;
        }
        let attached = AttachConsole(child_pid);
        let sent = if attached != 0 {
            GenerateConsoleCtrlEvent(CTRL_C_EVENT, child_pid) != 0
        } else {
            false
        };
        if guarded {
            let _ = SetConsoleCtrlHandler(Some(swallow_control_event), 0);
        }
        let _ = FreeConsole();
        if had_console {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
        sent
    }
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{ensure_ctrl_c_delivery, send_console_interrupt};

    // EDGE CASES
    #[test]
    fn interrupting_a_nonexistent_process_fails_without_panicking() {
        // Process id 0 is reserved by the system and never a live console child,
        // so the attach step must fail cleanly and report `false`.
        assert!(!send_console_interrupt(0));
    }

    #[test]
    fn clearing_the_ctrl_c_ignore_flag_succeeds() {
        // Toggling the ignore flag off is a plain process-local state change and
        // must always be accepted by the OS.
        assert!(ensure_ctrl_c_delivery());
    }
}
