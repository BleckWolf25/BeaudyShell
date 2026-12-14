//! @file `error.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Typed error definitions for `bs-plugin`.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- IMPORTS
use thiserror::Error;

// ---------- TYPES
/// Errors raised while loading or executing sandboxed `Wasm` plugins.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PluginError {
    /// Failure loading or compiling a `.wasm` plugin module.
    #[error("failed to load plugin '{name}': {reason}")]
    Load {
        /// Plugin identifier.
        name: String,
        /// Underlying runtime error.
        reason: String,
    },

    /// Failure invoking a plugin export function.
    #[error("plugin '{name}' export '{export}' failed: {reason}")]
    Call {
        /// Plugin identifier.
        name: String,
        /// Exported function name.
        export: &'static str,
        /// Failure reason.
        reason: String,
    },

    /// `JSON` serialization or deserialization error across the plugin ABI.
    #[error("plugin JSON ABI error: {0}")]
    Json(#[from] serde_json::Error),

    /// Filesystem I/O failure scanning the local plugin directory.
    #[error("I/O error while {context}: {source}")]
    Io {
        /// Operation label.
        context: &'static str,
        /// Source error.
        #[source]
        source: std::io::Error,
    },
}
