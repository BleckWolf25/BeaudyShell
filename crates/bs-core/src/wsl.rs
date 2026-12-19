//! @file `wsl.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Auto-detection of installed `WSL` distributions through `wsl.exe --list --quiet`.
//!
//! @description
//! The backend picker used to show only the distributions spelled out in
//! `~/.beaudy.toml`, so a fresh machine with three installed distros offered a
//! single generic `WSL` pill. [`detect_wsl_distros`] queries the host for the
//! real list and merges it with whatever the user configured. Every failure mode
//! — no `wsl.exe`, a non-zero exit, a host without `WSL` — collapses to an empty
//! vector, because auto-detection must never block startup.
//!
//! @since 17/12/2026
//! @updated 17/12/2026

// ---------- CONSTANTS
/// Executable queried for the installed distribution list.
const WSL_EXE: &str = "wsl.exe";

/// Arguments that print distribution names only, one per line.
const LIST_QUIET_ARGS: [&str; 2] = ["--list", "--quiet"];

/// Header line emitted by `wsl.exe` builds that ignore `--quiet`.
const LIST_HEADER_PREFIX: &str = "Windows Subsystem for Linux";

/// Notice printed by `wsl.exe --list` when this host has no distribution.
const NO_DISTROS_PREFIX: &str = "Windows Subsystem for Linux has no installed distributions";

/// `UTF-16LE` byte-order mark written by `wsl.exe` when its output is redirected.
const UTF16_LE_BOM: [u8; 2] = [0xFF, 0xFE];

// ---------- FUNCTIONS
/// Queries `wsl.exe` for every installed distribution, preserving list order.
///
/// Returns an empty vector when `WSL` is not installed, the query fails, or the
/// host is not Windows, so callers may treat "no distributions" and "no `WSL`"
/// identically.
#[must_use]
pub fn detect_wsl_distros() -> Vec<String> {
    let output = std::process::Command::new(WSL_EXE)
        .args(LIST_QUIET_ARGS)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() => parse_wsl_distro_list(&out.stdout),
        _ => Vec::new(),
    }
}

/// Parses raw `wsl.exe --list --quiet` bytes into distribution names.
///
/// Blank lines and the header printed by older builds are dropped, and a leading
/// `* ` default-distro marker is stripped.
#[must_use]
pub fn parse_wsl_distro_list(bytes: &[u8]) -> Vec<String> {
    let decoded = decode_wsl_output(bytes);
    // `wsl.exe` can report "no installed distributions" on stdout with exit
    // code 0; its help lines must not turn into fake distribution names.
    if decoded.contains(NO_DISTROS_PREFIX) {
        return Vec::new();
    }
    decoded
        .lines()
        .map(|line| line.trim().trim_start_matches("* ").trim())
        .filter(|line| !line.is_empty() && !line.starts_with(LIST_HEADER_PREFIX))
        .map(str::to_string)
        .collect()
}

/// Decodes `wsl.exe` output as `UTF-16LE` when it looks like it, otherwise `UTF-8`.
///
/// `wsl.exe` silently switches to `UTF-16LE` as soon as its stdout is a pipe, so
/// reading the bytes as `UTF-8` would yield `\0`-separated garbage. In `UTF-16LE`
/// every ASCII character keeps its high byte at zero, which never happens in
/// `UTF-8`, giving a reliable encoding tell.
fn decode_wsl_output(bytes: &[u8]) -> String {
    let body = bytes.strip_prefix(&UTF16_LE_BOM[..]).unwrap_or(bytes);
    if body.len() >= 2 && body.len().is_multiple_of(2) && body[1] == 0 {
        let (pairs, _) = body.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(body).into_owned()
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{UTF16_LE_BOM, decode_wsl_output, detect_wsl_distros, parse_wsl_distro_list};

    /// Encodes `text` the way a redirected `wsl.exe` does: `UTF-16LE` behind a BOM.
    fn utf16le_with_bom(text: &str) -> Vec<u8> {
        let mut bytes = UTF16_LE_BOM.to_vec();
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    // HAPPY PATH
    #[test]
    fn parses_a_utf8_distro_list() {
        let names = parse_wsl_distro_list(b"Ubuntu-24.04\nDebian\n");
        assert_eq!(names, vec!["Ubuntu-24.04", "Debian"]);
    }

    #[test]
    fn parses_a_utf16le_distro_list_behind_a_bom() {
        let bytes = utf16le_with_bom("Ubuntu-24.04\r\nopenSUSE-Leap-15.5\r\n");
        assert_eq!(
            parse_wsl_distro_list(&bytes),
            vec!["Ubuntu-24.04", "openSUSE-Leap-15.5"]
        );
    }

    #[test]
    fn decodes_utf16le_output_that_has_no_bom() {
        let mut bytes = Vec::new();
        for unit in "Debian\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_wsl_output(&bytes), "Debian\n");
    }

    // EDGE CASES
    #[test]
    fn drops_the_header_line_and_default_marker() {
        let bytes = utf16le_with_bom(
            "Windows Subsystem for Linux Distributions:\r\n* Ubuntu-22.04\r\nKali Linux\r\n",
        );
        assert_eq!(
            parse_wsl_distro_list(&bytes),
            vec!["Ubuntu-22.04", "Kali Linux"]
        );
    }

    #[test]
    fn returns_no_names_for_blank_or_unrelated_output() {
        assert_eq!(parse_wsl_distro_list(b""), Vec::<String>::new());
        assert_eq!(parse_wsl_distro_list(b"\r\n\r\n"), Vec::<String>::new());
        assert_eq!(
            parse_wsl_distro_list(b"Windows Subsystem for Linux Distributions:\n"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn returns_no_names_when_wsl_reports_no_installed_distributions() {
        let bytes = utf16le_with_bom(
            "Windows Subsystem for Linux has no installed distributions.\r\n\
             You can resolve this by installing a distribution with the instructions below:\r\n\
             Use 'wsl.exe --list --online' to list available distributions\r\n\
             and 'wsl.exe --install <Distro>' to install.\r\n",
        );
        assert_eq!(parse_wsl_distro_list(&bytes), Vec::<String>::new());
        assert_eq!(
            parse_wsl_distro_list(b"Windows Subsystem for Linux has no installed distributions.\nYou can resolve this by installing a distribution\n"),
            Vec::<String>::new()
        );
    }

    // ERRORS
    #[test]
    fn a_missing_or_failing_wsl_query_never_panics() {
        // Either `wsl.exe` is absent or it refuses the query; both happen during
        // startup, so the call has to return a list (possibly empty) instead of
        // unwinding or blocking on a prompt.
        let _distros = detect_wsl_distros();
    }
}
