//! @file `main.rs`
//!
//! @version 0.1.2
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Binary entrypoint for `BeaudyShell` desktop GPU cockpit.
//!
//! @since 13/12/2026
//! @updated 18/12/2026

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![deny(rustdoc::broken_intra_doc_links)]
// Launch as a GUI app so Windows does not open a console window behind the cockpit.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

// ---------- IMPORTS
use anyhow::Context;
use tracing_subscriber::EnvFilter;

// ---------- FUNCTIONS
/// Initializes structured `tracing` diagnostics and launches the `BeaudyShell` UI.
fn main() -> anyhow::Result<()> {
    // Silence noisy third-party fontdb system-font scans and Vulkan loader probes by default;
    // setting `RUST_LOG` overrides this filter.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,fontdb=error,wgpu_hal=error,wgpu_core=warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let arg = std::env::args().nth(1);
    let arg = arg.as_deref();

    if arg == Some("--version") || arg == Some("-v") {
        tracing::info!(version = env!("CARGO_PKG_VERSION"), "BeaudyShell version");
        return Ok(());
    }

    if arg == Some("--check-update") {
        bs_ui::updater::run_check_update()?;
        return Ok(());
    }

    if arg == Some("--update") {
        bs_ui::updater::run_apply_update()?;
        return Ok(());
    }

    bs_ui::run_desktop().context("failed to run BeaudyShell desktop cockpit")?;
    Ok(())
}
