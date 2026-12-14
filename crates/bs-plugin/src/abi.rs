//! @file `abi.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `JSON` ABI contracts and sandbox resource limits for `BeaudyShell` plugins.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- IMPORTS
use serde::{Deserialize, Serialize};

// ---------- TYPES
/// Capability exported by a `Wasm` plugin.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub enum PluginCapability {
    /// Contributes segments to the cockpit prompt bar (`bs_render_prompt`).
    CustomPrompt,
    /// Contributes summary badges or annotations to a command block (`bs_annotate_block`).
    BlockRenderer,
}

/// Sandbox execution limits enforced on every loaded `Extism` manifest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PluginConfig {
    /// Maximum linear `Wasm` memory in `64 KiB` pages.
    pub max_memory_pages: u32,
    /// Maximum per-call execution timeout in milliseconds.
    pub timeout_ms: u64,
    /// Whether `WASI` preopens are allowed (`false` by default for strict isolation).
    pub allow_wasi: bool,
}

/// Context serialized to `bs_render_prompt`.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct PromptContext {
    /// Active backend badge (`"pwsh"`, `"wsl:ubuntu"`, `"cmd"`, `"bash"`).
    pub backend: String,
    /// Current working directory.
    pub cwd: String,
    /// Detected Git branch, if any.
    pub git_branch: Option<String>,
}

/// Rendered prompt badge returned from `bs_render_prompt`.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct PromptSegment {
    /// Display text for the custom prompt segment.
    pub text: String,
    /// Optional semantic tone (`"phosphor"`, `"cobalt"`, `"amber"`, `"crimson"`).
    pub tone: Option<String>,
}

/// Block snapshot serialized to `bs_annotate_block`.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct BlockRenderInput {
    /// Executed command string.
    pub command_text: String,
    /// Backend identifier.
    pub backend: String,
    /// Process exit code.
    pub exit_code: i32,
    /// Elapsed duration in milliseconds.
    pub duration_ms: u64,
}

/// Custom annotation returned by a block renderer plugin.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct BlockAnnotation {
    /// Concise badge text displayed alongside block metadata.
    pub badge: String,
    /// Optional semantic tone (`"phosphor"`, `"cobalt"`, `"amber"`, `"crimson"`).
    pub tone: Option<String>,
}

/// Metadata summary for a loaded plugin.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginSummary {
    /// Plugin name derived from filename or registration.
    pub name: String,
    /// Detected capabilities.
    pub capabilities: Vec<PluginCapability>,
}

// ---------- TRAIT IMPLEMENTATIONS
impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            // 128 pages = 8 MiB linear memory ceiling per plugin.
            max_memory_pages: 128,
            timeout_ms: 25,
            allow_wasi: false,
        }
    }
}
