//! @file `lib.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `Tree-sitter` AST highlighting, `SQLite` `FTS5` history, path completion, and flag cache.
//!
//! @since 13/12/2026
//! @updated 14/12/2026

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![deny(rustdoc::broken_intra_doc_links)]

// ---------- IMPORTS
pub mod completer;
pub mod error;
pub mod flag_cache;
pub mod highlighter;
pub mod history;

// ---------- RE-EXPORTS
pub use completer::complete_path_in_cwd;
pub use error::IntellisenseError;
pub use flag_cache::{FlagCache, FlagEntry};
pub use highlighter::{
    ActiveFlagToken, AnalysisResult, AnalyzeRequest, CommandAnalyzer, RiskAssessment, RiskLevel,
    RoutingSuggestion, SyntaxSpan, TokenKind, TokenWarning,
};
pub use history::{HistoryEntry, HistoryStore, NewBlockRecord};
