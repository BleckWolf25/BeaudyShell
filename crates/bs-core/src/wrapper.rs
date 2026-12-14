//! @file `wrapper.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Shell startup initialization and `ConPTY`-safe command marker wrapping.
//!
//! @since 14/12/2026

// ---------- IMPORTS
use crate::types::BackendTarget;

// ---------- FUNCTIONS
/// Returns an optional one-shot shell initialization string run right after session spawn.
///
/// Suppressing native child prompts keeps `ConPTY`/`PTY` streams clean inside atomic blocks.
#[must_use]
pub const fn session_init_command(backend: &BackendTarget) -> Option<&'static str> {
    match backend {
        BackendTarget::Pwsh => Some("function global:prompt { '' }\r\n"),
        BackendTarget::Cmd => Some("@echo off\r\n"),
        BackendTarget::Wsl { .. } | BackendTarget::Bash => Some("export PS1='' PS2=''\n"),
    }
}

/// Wraps a command with `ConPTY`-safe runtime-constructed `__BSC:` and `__BSD:` markers.
///
/// The marker prefix is constructed dynamically (`[char]67`, `\x43`, `%_bs%`) so `PTY`
/// stdin echoes do not falsely trigger start/end detection.
#[must_use]
pub fn wrap_command_with_markers(backend: &BackendTarget, command: &str, seq: u64) -> String {
    let clean = command.trim_end_matches(['\r', '\n']);
    match backend {
        BackendTarget::Pwsh => {
            let body = strip_trailing_comment(clean);
            format!(
                "Write-Host \"__BS$([char]67):{seq}__\"; \
                 $global:LASTEXITCODE = 0; \
                 try {{ {body}; $bsOk = $? }} \
                 catch {{ [Console]::Error.WriteLine($_.Exception.Message); $bsOk = $false }}; \
                 $bsEc = if ($LASTEXITCODE) {{ $LASTEXITCODE }} elseif ($bsOk) {{ 0 }} else {{ 1 }}; \
                 Write-Host \"\"; \
                 Write-Host \"__BS$([char]68):{seq}:${{bsEc}}:$($PWD.Path)__\"\r\n"
            )
        }
        BackendTarget::Cmd => {
            // `&` runs unconditionally even when the user command returns a non-zero exit code,
            // and `call` defers `%ERRORLEVEL%` and `%CD%` expansion until after execution.
            format!(
                "set _bsc=C& set _bsd=D& call echo __BS%_bsc%:{seq}__& \
                 ({clean})& call echo __BS%_bsd%:{seq}:%%ERRORLEVEL%%:%%CD%%__\r\n"
            )
        }
        BackendTarget::Wsl { .. } | BackendTarget::Bash => {
            let body = strip_trailing_comment(clean).trim_end();
            let sep = if body.ends_with('&') && !body.ends_with("&&") {
                ""
            } else {
                ";"
            };
            format!(
                "printf '__BS\\x43:{seq}__\\n'; {body}{sep} \
                 printf '\\n__BS\\x44:{seq}:%d:%s__\\n' \"$?\" \"$PWD\"\n"
            )
        }
    }
}

/// Backward-compatible alias calling [`wrap_command_with_markers`] with sequence `1`.
#[must_use]
pub fn wrap_command_with_osc133(backend: &BackendTarget, command: &str) -> String {
    wrap_command_with_markers(backend, command, 1)
}

/// Strips a trailing unquoted `#` comment so appended `;` trailers remain executable.
fn strip_trailing_comment(command: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut prev_ws = true;

    for (idx, ch) in command.char_indices() {
        if escaped {
            escaped = false;
            prev_ws = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            prev_ws = false;
            continue;
        }
        match quote {
            Some(q) if ch == q => quote = None,
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch == '#' && prev_ws => {
                return command.get(..idx).unwrap_or(command).trim_end();
            }
            _ => {}
        }
        prev_ws = ch.is_whitespace();
    }
    command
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

    // EDGE CASES
    #[test]
    fn strips_unquoted_comments_and_uses_unconditional_cmd_separator() {
        let pwsh = wrap_command_with_markers(&BackendTarget::Pwsh, "echo \"#keep\" # drop", 2);
        assert!(pwsh.contains("\"#keep\""));
        assert!(!pwsh.contains("# drop"));

        let cmd = wrap_command_with_markers(&BackendTarget::Cmd, "dir missing", 3);
        assert!(!cmd.contains(" && "));
        assert!(cmd.contains("%%ERRORLEVEL%%"));

        let bg_bash = wrap_command_with_markers(&BackendTarget::Bash, "sleep 1 &", 4);
        assert!(!bg_bash.contains("&;"));
    }
}
