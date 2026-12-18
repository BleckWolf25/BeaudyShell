//! @file `host.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
// ---------- IMPORTS
use std::path::{Path, PathBuf};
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

/// Upper size cap for a single `.wasm` module loaded from disk (`16 MiB`).
const MAX_PLUGIN_BYTES: u64 = 16 * 1024 * 1024;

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
    // LIFECYCLE

    /// Creates an empty [`PluginHost`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads or replaces a `.wasm` plugin from raw bytes with network/host access disabled.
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

        let loaded = LoadedPlugin {
            name,
            capabilities,
            inner: plugin,
        };
        if let Some(existing) = self.plugins.iter_mut().find(|p| p.name == loaded.name) {
            *existing = loaded;
        } else {
            self.plugins.push(loaded);
        }
        Ok(())
    }

    /// Scans `dir` in sorted filename order and loads valid `.wasm` modules.
    ///
    /// # Errors
    /// Returns [`PluginError::Io`] if reading an existing plugin directory fails.
    pub fn load_dir(&mut self, dir: &Path, config: &PluginConfig) -> Result<usize, PluginError> {
        if !dir.exists() {
            return Ok(0);
        }

        let paths = collect_sorted_wasm_paths(dir)?;
        let mut loaded = 0_usize;
        for path in paths {
            if self.try_load_wasm_file(&path, config)? {
                loaded += 1;
            }
        }
        Ok(loaded)
    }

    /// Rebuilds the plugin set from `dir`, keeping existing plugins intact if scanning fails.
    ///
    /// # Errors
    /// Returns [`PluginError::Io`] if reading `dir` fails.
    pub fn reload_dir(&mut self, dir: &Path, config: &PluginConfig) -> Result<usize, PluginError> {
        let mut staged = Self::new();
        let count = staged.load_dir(dir, config)?;
        self.plugins = staged.plugins;
        Ok(count)
    }

    /// Unloads the plugin matching `name`, returning `true` when one was removed.
    pub fn unload(&mut self, name: &str) -> bool {
        let before = self.plugins.len();
        self.plugins.retain(|p| p.name != name);
        self.plugins.len() != before
    }

    /// Unloads all active plugins from the host.
    pub fn clear(&mut self) {
        self.plugins.clear();
    }

    // INVOCATION

    /// Invokes `bs_render_prompt` across all capable plugins without panicking on errors.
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

    /// Invokes `bs_annotate_block` across all capable plugins and collects valid badges.
    pub fn annotate_block_all(&mut self, input: &BlockRenderInput) -> Vec<BlockAnnotation> {
        let Ok(payload) = serde_json::to_string(input) else {
            return Vec::new();
        };

        let mut annotations = Vec::new();
        for plugin in &mut self.plugins {
            if !plugin
                .capabilities
                .contains(&PluginCapability::BlockRenderer)
            {
                continue;
            }
            match plugin
                .inner
                .call::<&str, &str>(EXPORT_ANNOTATE_BLOCK, &payload)
            {
                Ok(raw_json) => match serde_json::from_str::<BlockAnnotation>(raw_json) {
                    Ok(annotation) => annotations.push(annotation),
                    Err(err) => {
                        tracing::warn!(
                            plugin = %plugin.name,
                            error = %err,
                            "bad block annotation JSON"
                        );
                    }
                },
                Err(err) => {
                    tracing::warn!(
                        plugin = %plugin.name,
                        error = %err,
                        "block annotation plugin failed"
                    );
                }
            }
        }
        annotations
    }

    /// Invokes `bs_annotate_block` and returns the first valid badge for compatibility.
    pub fn annotate_block(&mut self, input: &BlockRenderInput) -> Option<BlockAnnotation> {
        self.annotate_block_all(input).into_iter().next()
    }

    // INSPECTION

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

    /// Attempts to read and instantiate a single `.wasm` file, skipping invalid modules.
    fn try_load_wasm_file(
        &mut self,
        path: &Path,
        config: &PluginConfig,
    ) -> Result<bool, PluginError> {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("plugin")
            .to_string();
        let meta = std::fs::metadata(path).map_err(|source| PluginError::Io {
            context: "inspecting plugin wasm module",
            source,
        })?;
        if !meta.is_file() {
            return Ok(false);
        }
        if meta.len() > MAX_PLUGIN_BYTES {
            tracing::warn!(
                plugin = %name,
                bytes = meta.len(),
                max_bytes = MAX_PLUGIN_BYTES,
                "skipping oversized plugin"
            );
            return Ok(false);
        }

        let bytes = std::fs::read(path).map_err(|source| PluginError::Io {
            context: "reading plugin wasm module",
            source,
        })?;
        if let Err(err) = self.load_bytes(&name, &bytes, config) {
            tracing::warn!(plugin = %name, error = %err, "skipping invalid plugin");
            return Ok(false);
        }
        Ok(true)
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

/// Collects regular `.wasm` files in `dir` sorted lexicographically for deterministic loading.
fn collect_sorted_wasm_paths(dir: &Path) -> Result<Vec<PathBuf>, PluginError> {
    let entries = std::fs::read_dir(dir).map_err(|source| PluginError::Io {
        context: "reading plugin directory",
        source,
    })?;

    let mut paths = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|source| PluginError::Io {
            context: "iterating plugin directory",
            source,
        })?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("wasm") {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Path, PluginConfig, PluginError, PluginHost};

    /// Temporary directory removed automatically when dropped.
    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(suffix: &str) -> Result<Self, std::io::Error> {
            let path = std::env::temp_dir().join(format!(
                "beaudyshell_bs_plugin_test_{}_{}",
                std::process::id(),
                suffix
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path)?;
            Ok(Self { path })
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    // HAPPY PATH
    #[test]
    fn missing_plugin_directory_loads_zero_plugins_without_error()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut host = PluginHost::new();

        let count = host.load_dir(
            Path::new("./nonexistent_beaudy_plugins_dir_xyz"),
            &PluginConfig::default(),
        )?;

        assert_eq!(
            count, 0,
            "missing directory must report zero loaded plugins"
        );
        assert_eq!(host.summaries().len(), 0, "host should hold no summaries");
        Ok(())
    }

    #[test]
    fn unload_and_clear_return_expected_state_on_empty_host() {
        let mut host = PluginHost::new();

        assert!(
            !host.unload("missing"),
            "unloading an absent plugin should return false"
        );
        host.clear();
        assert!(host.summaries().is_empty(), "host summaries stay empty");
    }

    // EDGE CASES
    #[test]
    fn load_dir_ignores_non_wasm_files_and_wasm_named_directories()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDirGuard::new("skip_invalid")?;
        std::fs::write(tmp.path.join("notes.txt"), "not a plugin")?;
        std::fs::create_dir_all(tmp.path.join("subdir.wasm"))?;
        std::fs::write(tmp.path.join("broken.wasm"), b"corrupt-bytes")?;

        let mut host = PluginHost::new();
        let count = host.load_dir(&tmp.path, &PluginConfig::default())?;

        assert_eq!(
            count, 0,
            "corrupt modules and directories should be skipped without aborting"
        );
        Ok(())
    }

    // ERRORS
    #[test]
    fn rejects_corrupt_wasm_bytes_cleanly() {
        let mut host = PluginHost::new();

        let err = host.load_bytes("corrupt", b"not-wasm", &PluginConfig::default());

        assert!(
            matches!(err, Err(PluginError::Load { .. })),
            "corrupt bytes should return PluginError::Load"
        );
    }
}
