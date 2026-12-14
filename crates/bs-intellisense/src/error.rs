//! @file `error.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Typed error definitions for `bs-intellisense`.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- IMPORTS
use thiserror::Error;

// ---------- TYPES
/// Errors raised by `Tree-sitter` analysis, `SQLite` history, or flag scraping.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum IntellisenseError {
    /// Underlying `SQLite` query or schema initialization error.
    #[error("SQLite history store error: {0}")]
    Database(#[from] rusqlite::Error),

    /// `Tree-sitter` parser configuration error.
    #[error("Tree-sitter initialization error: {reason}")]
    TreeSitter {
        /// Failure reason.
        reason: String,
    },

    /// Filesystem I/O failure.
    #[error("I/O error while {context}: {source}")]
    Io {
        /// Operation label.
        context: &'static str,
        /// Source error.
        #[source]
        source: std::io::Error,
    },
}
