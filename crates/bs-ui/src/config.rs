//! @file `config.rs`
//!
//! @version 1.0.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary User configuration loaded from `~/.beaudy.toml` (fonts, backend, `WSL` distros).
//!
//! @description
//! Parses the optional per-user `~/.beaudy.toml` file. A missing file, a malformed
//! value, or an unknown key never blocks startup: `load_or_default` logs the problem
//! and falls back to the built-in defaults field by field.
//!
//! @since 14/12/2026
//! @updated 17/12/2026

// ---------- IMPORTS
use bs_core::BackendTarget;
use serde::Deserialize;

// ---------- CONSTANTS
/// File name of the per-user configuration inside the home directory.
pub const CONFIG_FILE_NAME: &str = ".beaudy.toml";

/// Lower bound for the configured base font size in logical pixels.
pub(crate) const MIN_FONT_SIZE: f32 = 8.0;

/// Upper bound for the configured base font size in logical pixels.
pub(crate) const MAX_FONT_SIZE: f32 = 32.0;

/// Top-level keys [`RawConfig`] understands; anything else is reported and skipped.
const KNOWN_CONFIG_KEYS: [&str; 4] = ["font_family", "font_size", "default_backend", "wsl_distros"];

// ---------- TYPES
/// Raw `~/.beaudy.toml` schema; every field optional with serde defaults.
///
/// Unknown keys are deliberately tolerated: an older `BeaudyShell` wrote tables
/// such as `[aliases]` that this build no longer reads, and dropping the whole
/// file over one stale key would silently discard the user's real settings.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawConfig {
    /// Preferred monospace font family name (e.g. `"JetBrains Mono"`).
    font_family: Option<String>,
    /// Base (prompt) font size in logical pixels; other sizes derive from it.
    font_size: Option<f32>,
    /// Default shell backend id (`"pwsh"`, `"cmd"`, `"bash"`, `"wsl"`, `"wsl:Ubuntu"`).
    default_backend: Option<String>,
    /// Extra `WSL` distributions to show in the backend picker beyond `"default"`.
    wsl_distros: Vec<String>,
}

/// Validated user configuration applied to the cockpit at startup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BeaudyConfig {
    /// Preferred monospace font family, or `None` to use the built-in probe list.
    pub font_family: Option<String>,
    /// Base (prompt) font size in logical pixels, or `None` for the design default.
    pub font_size: Option<f32>,
    /// Default shell backend selected on startup, or `None` for the host default.
    pub default_backend: Option<BackendTarget>,
    /// Extra `WSL` distribution names shown in the backend picker.
    pub wsl_distros: Vec<String>,
}

// ---------- METHODS
impl BeaudyConfig {
    /// Loads `~/.beaudy.toml`, returning defaults when the file is missing.
    #[must_use]
    pub fn load_or_default() -> Self {
        let Some(path) = config_file_path() else {
            tracing::debug!("no home directory; using default BeaudyShell config");
            return Self::default();
        };
        Self::load_from(&path)
    }

    /// Loads configuration from `path`, falling back per-field on any problem.
    #[must_use]
    pub fn load_from(path: &std::path::Path) -> Self {
        let Ok(contents) = std::fs::read_to_string(path) else {
            tracing::debug!(path = %path.display(), "no user config file; using defaults");
            return Self::default();
        };
        // Parse permissively first so one unsupported key can be named in the log
        // instead of failing the parse and discarding every valid setting.
        let table = match toml::from_str::<toml::Table>(&contents) {
            Ok(table) => table,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "invalid user config; using defaults");
                return Self::default();
            }
        };
        let unsupported: Vec<&str> = table
            .keys()
            .map(String::as_str)
            .filter(|key| !KNOWN_CONFIG_KEYS.contains(key))
            .collect();
        if !unsupported.is_empty() {
            tracing::info!(
                path = %path.display(),
                keys = ?unsupported,
                "ignoring unsupported config keys"
            );
        }
        match toml::Value::Table(table).try_into::<RawConfig>() {
            Ok(raw) => {
                tracing::info!(path = %path.display(), "loaded BeaudyShell user config");
                Self::from_raw(raw)
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "invalid user config; using defaults");
                Self::default()
            }
        }
    }

    /// Validates and converts the raw parsed table into the typed configuration.
    fn from_raw(raw: RawConfig) -> Self {
        let font_size = raw
            .font_size
            .map(|size| size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE));
        let wsl_distros: Vec<String> = raw
            .wsl_distros
            .into_iter()
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty() && !d.eq_ignore_ascii_case("default"))
            .collect();
        Self {
            font_family: raw
                .font_family
                .map(|f| f.trim().to_string())
                .filter(|f| !f.is_empty()),
            font_size,
            default_backend: raw.default_backend.as_deref().and_then(parse_backend_id),
            wsl_distros,
        }
    }

    /// Folds host-detected `WSL` distributions into the configured extras.
    ///
    /// Detected names come first so the picker reflects what the host actually
    /// has installed, and a configured name that detection already found is not
    /// duplicated. A host without `WSL` contributes nothing, leaving the
    /// configured list intact.
    #[must_use]
    pub fn merged_wsl_distros(&self, detected: Vec<String>) -> Vec<String> {
        let mut distros = detected;
        for extra in &self.wsl_distros {
            if !distros.iter().any(|found| found == extra) {
                distros.push(extra.clone());
            }
        }
        distros
    }
}

// ---------- FUNCTIONS
/// Returns the absolute path of `~/.beaudy.toml`, or `None` without a home directory.
#[must_use]
pub fn config_file_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|home| home.join(CONFIG_FILE_NAME))
}

/// Parses a backend id string into a [`BackendTarget`].
///
/// Accepts `"pwsh"`, `"cmd"`, `"bash"`, `"wsl"` (host default distro), and
/// `"wsl:<distro>"` for a specific distribution. Unknown ids return `None`.
#[must_use]
pub fn parse_backend_id(raw: &str) -> Option<BackendTarget> {
    let id = raw.trim().to_ascii_lowercase();
    match id.as_str() {
        "pwsh" | "ps" | "powershell" => Some(BackendTarget::Pwsh),
        "cmd" => Some(BackendTarget::Cmd),
        "bash" => Some(BackendTarget::Bash),
        "wsl" => Some(BackendTarget::Wsl {
            distro: String::from("default"),
        }),
        _ => {
            // WSL distro names are case-sensitive, so preserve the original casing.
            let trimmed = raw.trim();
            if !trimmed.to_ascii_lowercase().starts_with("wsl:") {
                return None;
            }
            let distro = trimmed.get(4..).unwrap_or("").trim();
            (!distro.is_empty()).then(|| BackendTarget::Wsl {
                distro: distro.to_string(),
            })
        }
    }
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{BeaudyConfig, RawConfig, parse_backend_id};
    use bs_core::BackendTarget;

    // HAPPY PATH
    #[test]
    fn parses_full_config_table() -> Result<(), Box<dyn std::error::Error>> {
        let raw: RawConfig = toml::from_str(
            r#"
            font_family = "Cascadia Code"
            font_size = 16.0
            default_backend = "wsl:Ubuntu-22.04"
            wsl_distros = ["Ubuntu-22.04", "Debian"]
            "#,
        )?;
        let config = BeaudyConfig::from_raw(raw);

        assert_eq!(config.font_family.as_deref(), Some("Cascadia Code"));
        assert_eq!(config.font_size, Some(16.0));
        assert_eq!(
            config.default_backend,
            Some(BackendTarget::Wsl {
                distro: String::from("Ubuntu-22.04")
            })
        );
        assert_eq!(config.wsl_distros, vec!["Ubuntu-22.04", "Debian"]);
        Ok(())
    }

    #[test]
    fn parses_backend_ids() {
        assert_eq!(parse_backend_id("pwsh"), Some(BackendTarget::Pwsh));
        assert_eq!(
            parse_backend_id("wsl"),
            Some(BackendTarget::Wsl {
                distro: String::from("default")
            })
        );
        assert_eq!(
            parse_backend_id("WSL:Debian"),
            Some(BackendTarget::Wsl {
                distro: String::from("Debian")
            })
        );
        assert_eq!(parse_backend_id("fish"), None);
    }

    // HAPPY PATH
    #[test]
    fn merges_detected_wsl_distros_with_the_configured_ones() {
        let raw: RawConfig =
            toml::from_str(r#"wsl_distros = ["Debian", "Ubuntu"]"#).unwrap_or_default();
        let config = BeaudyConfig::from_raw(raw);

        let merged = config.merged_wsl_distros(vec![String::from("Ubuntu"), String::from("Kali")]);
        // Detected order is preserved and a duplicate configured name is dropped.
        assert_eq!(merged, vec!["Ubuntu", "Kali", "Debian"]);
    }

    #[test]
    fn an_empty_detection_still_shows_the_configured_distros() {
        let config = BeaudyConfig {
            wsl_distros: vec![String::from("Debian")],
            ..BeaudyConfig::default()
        };
        assert_eq!(config.merged_wsl_distros(Vec::new()), vec!["Debian"]);
    }

    // EDGE CASES
    #[test]
    fn clamps_font_size_and_filters_distro_entries() -> Result<(), Box<dyn std::error::Error>> {
        let raw: RawConfig = toml::from_str(
            r#"
            font_size = 99.0
            wsl_distros = ["", "default", "Ubuntu"]
            "#,
        )?;
        let config = BeaudyConfig::from_raw(raw);

        assert_eq!(config.font_size, Some(32.0));
        assert_eq!(config.wsl_distros, vec!["Ubuntu"]);
        Ok(())
    }

    #[test]
    fn keeps_the_valid_settings_when_the_file_has_unsupported_tables()
    -> Result<(), Box<dyn std::error::Error>> {
        // A config written by an older BeaudyShell carries tables this build no
        // longer reads; they must be skipped, not poison the whole file.
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(".beaudy.toml");
        std::fs::write(
            &path,
            "font_size = 18.0\nwsl_distros = [\"Debian\"]\n\n[aliases]\nll = \"ls -l\"\n",
        )?;

        let config = BeaudyConfig::load_from(&path);
        assert_eq!(config.font_size, Some(18.0));
        assert_eq!(config.wsl_distros, vec!["Debian"]);
        Ok(())
    }

    // ERRORS
    #[test]
    fn falls_back_to_defaults_on_invalid_file() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(".beaudy.toml");
        std::fs::write(&path, "font_size = \"not-a-number\"\n")?;

        let config = BeaudyConfig::load_from(&path);
        assert_eq!(config, BeaudyConfig::default());
        Ok(())
    }
}
