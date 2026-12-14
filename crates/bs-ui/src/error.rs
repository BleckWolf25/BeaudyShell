//! @file `error.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Typed error definitions for `bs-ui`.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- IMPORTS
use bs_core::CoreError;
use bs_intellisense::IntellisenseError;
use thiserror::Error;

// ---------- TYPES
/// Errors raised during `wgpu` rendering, windowing, or UI integration.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum UiError {
    /// Window creation or event loop failure.
    #[error("windowing error: {reason}")]
    Window {
        /// Failure detail.
        reason: String,
    },

    /// GPU adapter, device, or surface configuration failure.
    #[error("GPU initialization error: {reason}")]
    Gpu {
        /// Failure detail.
        reason: String,
    },

    /// System clipboard integration failure.
    #[error("clipboard error: {reason}")]
    Clipboard {
        /// Failure detail.
        reason: String,
    },

    /// Propagated `bs-core` error.
    #[error(transparent)]
    Core(#[from] CoreError),

    /// Propagated `bs-intellisense` error.
    #[error(transparent)]
    Intellisense(#[from] IntellisenseError),
}
