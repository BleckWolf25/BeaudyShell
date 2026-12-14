//! @file `lib.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Sandboxed `Extism` (`Wasmtime`) plugin host for prompts and block renderers.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![deny(rustdoc::broken_intra_doc_links)]

// ---------- IMPORTS
pub mod abi;
pub mod error;
pub mod host;

// ---------- RE-EXPORTS
pub use abi::{
    BlockAnnotation, BlockRenderInput, PluginCapability, PluginConfig, PluginSummary,
    PromptContext, PromptSegment,
};
pub use error::PluginError;
pub use host::PluginHost;
