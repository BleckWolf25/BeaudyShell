//! @file `lib.rs`
//!
//! @version 0.3.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Core execution engine: `ConPTY`/`PTY` pool, `OSC 133` parser, and path bridge.
//!
//! @since 13/12/2026
//! @updated 14/12/2026

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![deny(rustdoc::broken_intra_doc_links)]

// ---------- IMPORTS
pub mod error;
pub mod osc;
pub mod path_bridge;
pub mod pty_pool;
pub mod types;
pub mod wrapper;
pub mod wsl;

// ---------- RE-EXPORTS
pub use error::CoreError;
pub use osc::{TerminalEvent, VtStreamParser};
pub use path_bridge::{translate_command_paths, windows_to_wsl, wsl_to_windows};
pub use pty_pool::{BackendDriver, BackendEvent, PortablePtyPool, PtySizeSpec, WakeCallback};
pub use types::{
    AnsiColor, AnsiStyle, BackendTarget, BlockId, BlockIdGenerator, Clock, CommandBlock,
    CommandStatus, FakeClock, MouseReporting, MouseReportingMode, OutputStyleSpan, SessionId,
    SystemClock, detect_git_branch,
};
pub use wrapper::{wrap_command_with_markers, wrap_command_with_osc133};
pub use wsl::detect_wsl_distros;
