//! @file `error.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Typed error definitions for `bs-core`.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- IMPORTS
use thiserror::Error;

// ---------- TYPES
/// Domain and I/O errors surfaced by `bs-core`.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CoreError {
    /// Filesystem or OS pipe I/O failure with context.
    #[error("I/O error while {context}: {source}")]
    Io {
        /// Human-readable operation label.
        context: &'static str,
        /// Underlying OS I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Failure while allocating or spawning a `ConPTY`/`PTY` shell process.
    #[error("failed to spawn {backend} PTY backend: {reason}")]
    PtySpawn {
        /// Backend identifier.
        backend: String,
        /// Failure cause from `portable-pty`.
        reason: String,
    },

    /// Failure while writing to or resizing an active `PTY` master handle.
    #[error("PTY I/O failure on {backend}: {reason}")]
    PtyIo {
        /// Backend identifier.
        backend: String,
        /// Failure reason.
        reason: String,
    },

    /// Validation error for empty or malformed domain identifiers.
    #[error("invalid {kind} identifier: {reason}")]
    InvalidIdentifier {
        /// Identifier category.
        kind: &'static str,
        /// Validation failure reason.
        reason: &'static str,
    },

    /// Backend event channel closed unexpectedly.
    #[error("backend event channel closed")]
    ChannelClosed,
}
