//! @file `updater.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Automatic `GitHub` release updater for `beaudyshell`.
//!
//! @since 18/12/2026
//! @updated 18/12/2026
//!
//! @description
//! Checks for newer releases on `GitHub` and, when available, downloads the
//! release asset and replaces the running executable through a `PowerShell`
//! helper that waits for the parent process to exit before swapping
//! binaries.

// ---------- IMPORTS
use std::env;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use serde::Deserialize;

// ---------- CONSTANTS
/// Default `GitHub` API base URL; overridable via `BEAUDY_GITHUB_API_BASE`.
const DEFAULT_API_BASE: &str = "https://api.github.com";
/// `GitHub` repository owner (constant for this build).
const REPO_OWNER: &str = "BleckWolf25";
/// `GitHub` repository name (constant for this build).
const REPO_NAME: &str = "BeaudyShell";
/// Executable asset name expected in release assets.
const ASSET_NAME: &str = "beaudyshell.exe";
/// Environment variable overriding the `GitHub` API base URL (for tests).
const ENV_API_BASE: &str = "BEAUDY_GITHUB_API_BASE";

// ---------- TYPES
#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

/// Outcome of an update check.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateStatus {
    /// No newer release available.
    UpToDate,
    /// A newer release exists; carries the tag and asset URL.
    UpdateAvailable {
        /// Release tag (e.g. `v1.0.0`).
        latest_tag: String,
        /// URL of the new `beaudyshell.exe` asset.
        asset_url: String,
    },
}

/// Internal updater state for one build.
#[derive(Clone, Debug)]
pub struct Updater {
    /// `GitHub` API base URL.
    api_base: String,
    /// Repository owner.
    repo_owner: String,
    /// Repository name.
    repo_name: String,
    /// Version of the running build.
    current_version: String,
}

// ---------- METHODS
impl Updater {
    /// Creates an updater for the current build's version.
    #[must_use]
    pub fn new() -> Self {
        let api_base = env::var(ENV_API_BASE).unwrap_or_else(|_| DEFAULT_API_BASE.to_string());
        Self {
            api_base,
            repo_owner: REPO_OWNER.to_string(),
            repo_name: REPO_NAME.to_string(),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    /// Creates an updater with a custom API base (used by tests).
    #[must_use]
    pub fn with_api_base(base: &str) -> Self {
        Self {
            api_base: base.to_string(),
            repo_owner: REPO_OWNER.to_string(),
            repo_name: REPO_NAME.to_string(),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    /// Builds the latest-release API endpoint URL.
    fn latest_release_url(&self) -> String {
        format!(
            "{}/repos/{}/{}/releases/latest",
            self.api_base, self.repo_owner, self.repo_name
        )
    }

    /// Fetches the latest release metadata from `GitHub` via `PowerShell`.
    fn fetch_latest_release(&self) -> Result<Release> {
        let url = escape_ps_single_quoted(&self.latest_release_url());
        let ps_cmd = format!(
            "if ($PSVersionTable.PSVersion.Major -lt 6) {{ \
             [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 \
             }}; \
             (Invoke-WebRequest -Uri '{url}' \
             -Headers @{{ 'User-Agent' = 'BeaudyShell-Updater' }} \
             -UseBasicParsing).Content"
        );
        let output = Command::new(resolve_powershell())
            .args(["-NoProfile", "-Command", &ps_cmd])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .context("failed to execute PowerShell for GitHub API request")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            anyhow::bail!("GitHub API request failed: {}", stderr.trim());
        }

        let json = String::from_utf8_lossy(&output.stdout);
        serde_json::from_str(&json).context("failed to parse GitHub release JSON")
    }

    /// Checks whether a newer release is available.
    ///
    /// Returns [`UpdateStatus::UpdateAvailable`] when a newer release with
    /// the expected asset exists, or [`UpdateStatus::UpToDate`] otherwise.
    ///
    /// # Errors
    /// Returns an error if querying the release endpoint or parsing `JSON` fails.
    pub fn check_update(&self) -> Result<UpdateStatus> {
        let release = self.fetch_latest_release()?;
        let latest_tag = release
            .tag_name
            .strip_prefix('v')
            .unwrap_or(&release.tag_name);
        let current = self
            .current_version
            .strip_prefix('v')
            .unwrap_or(&self.current_version);

        if compare_versions(latest_tag, current) == std::cmp::Ordering::Greater {
            let asset = release
                .assets
                .iter()
                .find(|a| a.name == ASSET_NAME)
                .with_context(|| "release does not contain expected asset `beaudyshell.exe`")?;
            Ok(UpdateStatus::UpdateAvailable {
                latest_tag: release.tag_name,
                asset_url: asset.browser_download_url.clone(),
            })
        } else {
            Ok(UpdateStatus::UpToDate)
        }
    }

    /// Applies the update by spawning a `PowerShell` helper that waits for
    /// the parent process to exit, downloads the new binary, replaces the
    /// current executable, and relaunches it.
    ///
    /// This method never returns on success: the current process exits and
    /// the updated binary takes over.
    ///
    /// # Errors
    /// Returns an error if writing or spawning the update helper fails.
    pub fn apply_update(&self, asset_url: &str) -> Result<()> {
        let exe_path = env::current_exe()
            .context("failed to determine current executable path")?
            .to_string_lossy()
            .into_owned();
        let parent_pid = std::process::id();

        let script = make_update_script(&exe_path, asset_url, parent_pid);
        let script_path = env::temp_dir().join("beaudy_update.ps1");
        std::fs::write(&script_path, script).with_context(|| {
            format!("failed to write update script at {}", script_path.display())
        })?;

        Command::new(resolve_powershell())
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to spawn update helper")?;

        // Exit cleanly so the helper can release and replace the executable.
        std::process::exit(0);
    }
}

// ---------- TRAIT IMPLEMENTATIONS
impl Default for Updater {
    fn default() -> Self {
        Self::new()
    }
}

// ---------- FUNCTIONS
/// CLI entry: print update status and exit; exits 1 when an update is available.
///
/// # Errors
/// Returns an error if checking for the latest release fails.
pub fn run_check_update() -> Result<()> {
    let updater = Updater::new();
    match updater.check_update()? {
        UpdateStatus::UpToDate => {
            println!("BeaudyShell {} is up to date.", updater.current_version);
            Ok(())
        }
        UpdateStatus::UpdateAvailable { latest_tag, .. } => {
            println!(
                "Update available: {} (current: {})",
                latest_tag, updater.current_version
            );
            std::process::exit(1);
        }
    }
}

/// CLI entry: apply the update; never returns on success.
///
/// # Errors
/// Returns an error if checking, downloading, or applying the update fails.
pub fn run_apply_update() -> Result<()> {
    let updater = Updater::new();
    match updater.check_update()? {
        UpdateStatus::UpToDate => {
            println!("Already up to date.");
            Ok(())
        }
        UpdateStatus::UpdateAvailable { asset_url, .. } => {
            println!("Applying update...");
            updater.apply_update(&asset_url)
        }
    }
}

/// Resolves `pwsh` when available on `PATH`, falling back to `powershell.exe` on Windows.
fn resolve_powershell() -> &'static str {
    let has_pwsh = env::var_os("PATH").is_some_and(|paths| {
        let bin = if cfg!(windows) { "pwsh.exe" } else { "pwsh" };
        env::split_paths(&paths).any(|dir| dir.join(bin).is_file())
    });
    if has_pwsh || !cfg!(windows) {
        "pwsh"
    } else {
        "powershell.exe"
    }
}

/// Doubles single quotes so arbitrary paths or URLs stay safe inside `'...'` `PowerShell` strings.
fn escape_ps_single_quoted(value: &str) -> String {
    value.replace('\'', "''")
}

/// Parses a version string into numeric segments and an optional pre-release tag.
///
/// Accepts both plain (`1.2.3`) and `v`-prefixed (`v1.2.3`) forms.
fn parse_version(version: &str) -> (Vec<u64>, Option<String>) {
    let version = version.strip_prefix('v').unwrap_or(version);
    let (nums_part, pre) = match version.split_once('-') {
        Some((nums, pre)) => (nums, Some(pre.to_string())),
        None => (version, None),
    };
    let nums = nums_part
        .split('.')
        .map(|seg| seg.parse::<u64>().unwrap_or(0))
        .collect();
    (nums, pre)
}

/// Compares two version strings: `Less`, `Equal`, or `Greater`.
///
/// Numeric segments compare numerically; when equal, a release (no
/// pre-release tag) is greater than any pre-release of the same number.
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let (a_nums, a_pre) = parse_version(a);
    let (b_nums, b_pre) = parse_version(b);

    let max_len = a_nums.len().max(b_nums.len());
    for idx in 0..max_len {
        match a_nums
            .get(idx)
            .copied()
            .unwrap_or(0)
            .cmp(&b_nums.get(idx).copied().unwrap_or(0))
        {
            std::cmp::Ordering::Equal => {}
            ordering => return ordering,
        }
    }

    match (&a_pre, &b_pre) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(a_pre), Some(b_pre)) => a_pre.cmp(b_pre),
    }
}

/// Generates the `PowerShell` update helper script.
///
/// The script waits for the parent process to exit, downloads the new
/// binary to a temp file, moves the current executable to `.old`,
/// moves the new executable into place, removes the `.old` file, and
/// relaunches the updated binary with `--version`.
fn make_update_script(exe_path: &str, asset_url: &str, parent_pid: u32) -> String {
    let exe_ps = escape_ps_single_quoted(exe_path);
    let old_exe_ps = escape_ps_single_quoted(&format!("{exe_path}.old"));
    let url_ps = escape_ps_single_quoted(asset_url);

    format!(
        r#"param(
    [int]$parentPid = {parent_pid},
    [string]$exePath = '{exe_ps}',
    [string]$oldExe = '{old_exe_ps}',
    [string]$assetUrl = '{url_ps}'
)

# Wait for the parent process to exit so Windows releases the executable file lock.
try {{
    $proc = Get-Process -Id $parentPid -ErrorAction Stop
    $proc.WaitForExit()
}} catch {{
    # Parent already gone.
}}
Start-Sleep -Milliseconds 500

if ($PSVersionTable.PSVersion.Major -lt 6) {{
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
}}

$guid = [Guid]::NewGuid().ToString("N")
$tempExe = Join-Path ([System.IO.Path]::GetTempPath()) "beaudy_update_$guid.exe"
$dlParams = @{{
    Uri             = $assetUrl
    OutFile         = $tempExe
    Headers         = @{{ 'User-Agent' = 'BeaudyShell-Updater' }}
    UseBasicParsing = $true
    ErrorAction     = 'Stop'
}}
try {{
    Invoke-WebRequest @dlParams
}} catch {{
    Remove-Item $tempExe -Force -ErrorAction SilentlyContinue
    Write-Error "Failed to download update: $_"
    exit 1
}}

try {{
    if (Test-Path $oldExe) {{ Remove-Item $oldExe -Force -ErrorAction SilentlyContinue }}
    Move-Item -Path $exePath -Destination $oldExe -Force -ErrorAction Stop
    Move-Item -Path $tempExe -Destination $exePath -Force -ErrorAction Stop
    Remove-Item $oldExe -Force -ErrorAction SilentlyContinue
}} catch {{
    if (-not (Test-Path $exePath) -and (Test-Path $oldExe)) {{
        Move-Item -Path $oldExe -Destination $exePath -Force -ErrorAction SilentlyContinue
    }}
    Remove-Item $tempExe -Force -ErrorAction SilentlyContinue
    Write-Error "Failed to replace executable: $_"
    exit 1
}}

Start-Process -FilePath $exePath -ArgumentList "--version" -NoNewWindow
"#
    )
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::Duration;

    use super::{
        ASSET_NAME, Result, UpdateStatus, Updater, compare_versions, make_update_script,
        parse_version,
    };

    // HAPPY PATH
    #[test]
    fn version_compare_release_is_greater_than_prerelease() {
        assert_eq!(
            compare_versions("1.0.0", "1.0.0-alpha.1"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_versions("1.0.0-alpha.1", "1.0.0"),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn version_compare_numeric_segments() {
        assert_eq!(
            compare_versions("1.1.0", "1.0.9"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(compare_versions("1.0.0", "1.0.1"), std::cmp::Ordering::Less);
        assert_eq!(
            compare_versions("1.0.0", "1.0.0"),
            std::cmp::Ordering::Equal
        );
    }

    #[test]
    fn version_compare_prerelease_ordering() {
        assert_eq!(
            compare_versions("1.0.0-beta", "1.0.0-alpha"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_versions("1.0.0-alpha.1", "1.0.0-alpha.2"),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn parse_version_accepts_v_prefix_and_prerelease() {
        let (nums, pre) = parse_version("v1.2.3-alpha.1");
        assert_eq!(nums, vec![1, 2, 3]);
        assert_eq!(pre.as_deref(), Some("alpha.1"));
    }

    #[test]
    fn make_update_script_contains_paths_and_url() {
        let script = make_update_script(
            "C:\\BeaudyShell\\beaudyshell.exe",
            "https://example.com/beaudyshell.exe",
            4242,
        );
        assert!(script.contains("C:\\BeaudyShell\\beaudyshell.exe"));
        assert!(script.contains("https://example.com/beaudyshell.exe"));
        assert!(script.contains("4242"));
        assert!(script.contains("beaudyshell.exe.old"));
    }

    // EDGE CASES
    #[test]
    fn check_update_against_local_http_server() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let base_url = format!("http://{addr}");

        let json = serde_json::json!({
            "tag_name": "v1.0.0",
            "assets": [{
                "name": ASSET_NAME,
                "browser_download_url": format!("{base_url}/download/{ASSET_NAME}")
            }]
        });
        let json_bytes = serde_json::to_vec(&json)?;

        let server_handle = thread::spawn(move || {
            if let Some(mut s) = listener.incoming().flatten().next() {
                serve_once(&mut s, &json_bytes);
            }
        });
        thread::sleep(Duration::from_millis(50));

        let updater = Updater::with_api_base(&base_url);
        let status = updater.check_update()?;

        assert!(
            server_handle.join().is_ok(),
            "local mock HTTP server thread panicked"
        );

        match status {
            UpdateStatus::UpdateAvailable {
                latest_tag,
                asset_url,
            } => {
                assert_eq!(latest_tag, "v1.0.0");
                assert!(asset_url.contains("/download/beaudyshell.exe"));
            }
            UpdateStatus::UpToDate => panic!("expected update available"),
        }
        Ok(())
    }

    #[test]
    fn check_update_reports_up_to_date_for_same_version() -> Result<(), anyhow::Error> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let base_url = format!("http://{addr}");

        let json = serde_json::json!({
            "tag_name": "v1.0.0-alpha.1",
            "assets": [{
                "name": ASSET_NAME,
                "browser_download_url": format!("{base_url}/download/{ASSET_NAME}")
            }]
        });
        let json_bytes = serde_json::to_vec(&json)?;

        let server_handle = thread::spawn(move || {
            if let Some(mut s) = listener.incoming().flatten().next() {
                serve_once(&mut s, &json_bytes);
            }
        });
        thread::sleep(Duration::from_millis(50));

        let updater = Updater::with_api_base(&base_url);
        let status = updater.check_update()?;

        assert!(
            server_handle.join().is_ok(),
            "local mock HTTP server thread panicked"
        );

        assert_eq!(status, UpdateStatus::UpToDate);
        Ok(())
    }

    // Minimal HTTP/1.1 single-response server used by the tests.
    fn serve_once(stream: &mut TcpStream, body: &[u8]) {
        use std::io::{Read, Write};
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    }
}
