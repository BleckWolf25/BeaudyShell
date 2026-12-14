//! @file `host.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Sandboxed `Extism` host loading local `.wasm` modules with strict isolation.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- IMPORTS
use std::path::Path;
use std::time::Duration;

use extism::{Manifest, Plugin, Wasm};

use crate::abi::{
    BlockAnnotation, BlockRenderInput, PluginCapability, PluginConfig, PluginSummary,
    PromptContext, PromptSegment,
};
use crate::error::PluginError;

// ---------- CONSTANTS
/// Exported function name for custom prompt segment plugins.
const EXPORT_RENDER_PROMPT: &str = "bs_render_prompt";

/// Exported function name for custom block annotation plugins.
const EXPORT_ANNOTATE_BLOCK: &str = "bs_annotate_block";

// ---------- TYPES
/// Loaded sandboxed plugin instance paired with discovered capabilities.
struct LoadedPlugin {
    name: String,
    capabilities: Vec<PluginCapability>,
    inner: Plugin,
}

/// Manager hosting all sandboxed `Extism` plugins loaded from local disk.
#[derive(Default)]
pub struct PluginHost {
    plugins: Vec<LoadedPlugin>,
}

// ---------- METHODS
impl PluginHost {
    /// Creates an empty [`PluginHost`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads a `.wasm` plugin from raw bytes with network/host access disabled.
    ///
    /// # Errors
    /// Returns [`PluginError::Load`] if compilation or instantiation fails.
    pub fn load_bytes(
        &mut self,
        name: impl Into<String>,
        wasm_bytes: &[u8],
        config: &PluginConfig,
    ) -> Result<(), PluginError> {
        let name = name.into();
        let manifest = build_sandboxed_manifest(Wasm::data(wasm_bytes.to_vec()), config);
        let plugin =
            Plugin::new(&manifest, [], config.allow_wasi).map_err(|err| PluginError::Load {
                name: name.clone(),
                reason: err.to_string(),
            })?;

        let mut capabilities = Vec::new();
        if plugin.function_exists(EXPORT_RENDER_PROMPT) {
            capabilities.push(PluginCapability::CustomPrompt);
        }
        if plugin.function_exists(EXPORT_ANNOTATE_BLOCK) {
            capabilities.push(PluginCapability::BlockRenderer);
        }

        self.plugins.push(LoadedPlugin {
            name,
            capabilities,
            inner: plugin,
        });
        Ok(())
    }

    /// Scans `dir` for `.wasm` files and loads each one; returns loaded count.
    ///
    /// # Errors
    /// Returns [`PluginError::Io`] if reading an existing plugin directory fails.
    pub fn load_dir(&mut self, dir: &Path, config: &PluginConfig) -> Result<usize, PluginError> {
        if !dir.exists() {
            return Ok(0);
        }

        let entries = std::fs::read_dir(dir).map_err(|source| PluginError::Io {
            context: "reading plugin directory",
            source,
        })?;

        let mut loaded = 0_usize;
        for entry_res in entries {
            let entry = entry_res.map_err(|source| PluginError::Io {
                context: "iterating plugin directory",
                source,
            })?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("wasm") {
                continue;
            }
            let bytes = std::fs::read(&path).map_err(|source| PluginError::Io {
                context: "reading plugin wasm module",
                source,
            })?;
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("plugin")
                .to_string();
            if let Err(err) = self.load_bytes(&name, &bytes, config) {
                tracing::warn!(plugin = %name, error = %err, "skipping invalid plugin");
            } else {
                loaded += 1;
            }
        }
        Ok(loaded)
    }

    /// Invokes `bs_render_prompt` across all capable plugins without panicking on plugin errors.
    pub fn render_prompt_segments(&mut self, ctx: &PromptContext) -> Vec<PromptSegment> {
        let Ok(payload) = serde_json::to_string(ctx) else {
            return Vec::new();
        };

        let mut segments = Vec::new();
        for plugin in &mut self.plugins {
            if !plugin
                .capabilities
                .contains(&PluginCapability::CustomPrompt)
            {
                continue;
            }
            match plugin
                .inner
                .call::<&str, &str>(EXPORT_RENDER_PROMPT, &payload)
            {
                Ok(raw_json) => match serde_json::from_str::<PromptSegment>(raw_json) {
                    Ok(seg) => segments.push(seg),
                    Err(err) => {
                        tracing::warn!(plugin = %plugin.name, error = %err, "bad prompt JSON");
                    }
                },
                Err(err) => {
                    tracing::warn!(plugin = %plugin.name, error = %err, "prompt plugin failed");
                }
            }
        }
        segments
    }

    /// Invokes `bs_annotate_block` on the first capable plugin returning a valid badge.
    pub fn annotate_block(&mut self, input: &BlockRenderInput) -> Option<BlockAnnotation> {
        let payload = serde_json::to_string(input).ok()?;
        for plugin in &mut self.plugins {
            if !plugin
                .capabilities
                .contains(&PluginCapability::BlockRenderer)
            {
                continue;
            }
            if let Ok(raw_json) = plugin
                .inner
                .call::<&str, &str>(EXPORT_ANNOTATE_BLOCK, &payload)
                && let Ok(annotation) = serde_json::from_str::<BlockAnnotation>(raw_json)
            {
                return Some(annotation);
            }
        }
        None
    }

    /// Lists loaded plugin summaries.
    #[must_use]
    pub fn summaries(&self) -> Vec<PluginSummary> {
        self.plugins
            .iter()
            .map(|p| PluginSummary {
                name: p.name.clone(),
                capabilities: p.capabilities.clone(),
            })
            .collect()
    }
}

// ---------- FUNCTIONS
/// Constructs a locked-down `Extism` [`Manifest`] with zero network access and tight timeouts.
#[must_use]
pub fn build_sandboxed_manifest(wasm: Wasm, config: &PluginConfig) -> Manifest {
    Manifest::new([wasm])
        .disallow_all_hosts()
        .with_timeout(Duration::from_millis(config.timeout_ms))
        .with_memory_max(config.max_memory_pages)
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{Path, PluginConfig, PluginError, PluginHost};

    // HAPPY PATH
    #[test]
    fn missing_plugin_directory_loads_zero_plugins_without_error()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut host = PluginHost::new();
        let count = host.load_dir(
            Path::new("./nonexistent_beaudy_plugins_dir_xyz"),
            &PluginConfig::default(),
        )?;
        assert_eq!(count, 0);
        assert_eq!(host.summaries().len(), 0);
        Ok(())
    }

    // ERRORS
    #[test]
    fn rejects_corrupt_wasm_bytes_cleanly() {
        let mut host = PluginHost::new();
        let err = host.load_bytes("corrupt", b"not-wasm", &PluginConfig::default());
        assert!(matches!(err, Err(PluginError::Load { .. })));
    }
}
