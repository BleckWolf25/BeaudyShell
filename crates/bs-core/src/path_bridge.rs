//! @file `path_bridge.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Bidirectional `C:\ <-> /mnt/c/` and `\\wsl.localhost` path translator.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- IMPORTS
use crate::types::BackendTarget;

// ---------- CONSTANTS
/// Default `WSL2` distribution name used for UNC `\\wsl.localhost` paths.
const DEFAULT_WSL_DISTRO: &str = "Ubuntu";

// ---------- FUNCTIONS
/// Converts a Windows drive or `WSL` UNC path into its `WSL2` POSIX path.
#[must_use]
pub fn windows_to_wsl(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if let Some(wsl_rest) = strip_wsl_unc_prefix(trimmed) {
        let normalized = wsl_rest.replace('\\', "/");
        if normalized.starts_with('/') {
            return normalized;
        }
        return format!("/{normalized}");
    }

    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        let drive = char::from(bytes[0].to_ascii_lowercase());
        let rest = trimmed.get(2..).unwrap_or("").replace('\\', "/");
        let clean_rest = rest.trim_start_matches('/');
        if clean_rest.is_empty() {
            return format!("/mnt/{drive}");
        }
        return format!("/mnt/{drive}/{clean_rest}");
    }

    trimmed.replace('\\', "/")
}

/// Converts a `WSL2` POSIX path into a Windows drive or `\\wsl.localhost` UNC path.
#[must_use]
pub fn wsl_to_windows(path: &str) -> String {
    wsl_to_windows_with_distro(path, DEFAULT_WSL_DISTRO)
}

/// Converts a `WSL2` POSIX path into a Windows path naming `distro` for Linux-root paths.
#[must_use]
pub fn wsl_to_windows_with_distro(path: &str, distro: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if let Some(after_mnt) = trimmed.strip_prefix("/mnt/") {
        let mut chars = after_mnt.chars();
        if let Some(drive) = chars.next()
            && drive.is_ascii_alphabetic()
        {
            let rest = chars.as_str();
            if rest.is_empty() {
                return format!("{}:\\", drive.to_ascii_uppercase());
            }
            if let Some(sub) = rest.strip_prefix('/') {
                let win_sub = sub.replace('/', "\\");
                return format!("{}:\\{win_sub}", drive.to_ascii_uppercase());
            }
        }
    }

    if trimmed.starts_with('/') {
        let win_tail = trimmed.trim_start_matches('/').replace('/', "\\");
        return format!("\\\\wsl.localhost\\{distro}\\{win_tail}");
    }

    trimmed.replace('/', "\\")
}

/// Translates embedded filesystem paths in `command` when routing from `from` to `to`.
#[must_use]
pub fn translate_command_paths(command: &str, from: &BackendTarget, to: &BackendTarget) -> String {
    if from.is_posix() == to.is_posix() {
        return command.to_string();
    }

    let tokens = split_preserving_quotes(command);
    let distro = match to {
        BackendTarget::Wsl { distro } => distro.as_str(),
        _ => DEFAULT_WSL_DISTRO,
    };

    let translated: Vec<String> = tokens
        .into_iter()
        .map(|tok| translate_single_token(&tok, to.is_posix(), distro))
        .collect();

    translated.join(" ")
}

/// Strips `\\wsl$\<distro>\` or `\\wsl.localhost\<distro>\` UNC prefixes.
fn strip_wsl_unc_prefix(path: &str) -> Option<&str> {
    let after_prefix = path
        .strip_prefix("\\\\wsl.localhost\\")
        .or_else(|| path.strip_prefix("\\\\wsl$\\"))?;
    let sep_idx = after_prefix.find('\\')?;
    after_prefix.get(sep_idx + 1..)
}

/// Splits a shell line on whitespace while keeping quoted segments intact.
fn split_preserving_quotes(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;

    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                current.push(ch);
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                current.push(ch);
            }
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            // `Some(_) | None` both fall through to pushing the character.
            Some(_) | None => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Translates one token if it resembles a Windows or `WSL` path.
fn translate_single_token(token: &str, to_posix: bool, distro: &str) -> String {
    let (quote_char, inner) = unwrap_quotes(token);
    let converted = if to_posix && looks_like_windows_path(inner) {
        windows_to_wsl(inner)
    } else if !to_posix && inner.starts_with("/mnt/") {
        wsl_to_windows_with_distro(inner, distro)
    } else {
        return token.to_string();
    };

    match quote_char {
        Some(q) => format!("{q}{converted}{q}"),
        None => converted,
    }
}

/// Extracts matching outer quotes from a token when present.
fn unwrap_quotes(token: &str) -> (Option<char>, &str) {
    let bytes = token.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        let q = char::from(bytes[0]);
        return (Some(q), token.get(1..token.len() - 1).unwrap_or(""));
    }
    (None, token)
}

/// Returns `true` when `s` starts with a Windows drive letter or `WSL` UNC prefix.
fn looks_like_windows_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
        || s.starts_with("\\\\wsl$")
        || s.starts_with("\\\\wsl.localhost")
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{BackendTarget, translate_command_paths, windows_to_wsl, wsl_to_windows};

    // HAPPY PATH
    #[test]
    fn converts_between_windows_and_wsl_paths() {
        assert_eq!(
            windows_to_wsl(r"C:\Users\Joao\BeaudyShell"),
            "/mnt/c/Users/Joao/BeaudyShell"
        );
        assert_eq!(wsl_to_windows("/mnt/d/projects/demo"), r"D:\projects\demo");
        assert_eq!(
            windows_to_wsl(r"\\wsl.localhost\Ubuntu\home\joao"),
            "/home/joao"
        );
        assert_eq!(
            wsl_to_windows("/home/joao/src"),
            r"\\wsl.localhost\Ubuntu\home\joao\src"
        );
    }

    #[test]
    fn translates_paths_inside_cross_backend_commands() {
        let wsl = BackendTarget::Wsl {
            distro: String::from("Ubuntu"),
        };
        let cmd = translate_command_paths(
            r#"grep -rn "TODO" "C:\My Work\src""#,
            &BackendTarget::Pwsh,
            &wsl,
        );
        assert_eq!(cmd, r#"grep -rn "TODO" "/mnt/c/My Work/src""#);
    }
}
