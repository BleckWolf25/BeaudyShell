# BeaudyShell — System & Product Specification

> **Version:** 1.0.0-draft  
> **Status:** Architecture & Product Spec  
> **Tagline:** A Windows-first, Linux & MacOS later, host-agnostic Meta-Shell and GPU cockpit built in Rust.

---

## 1. Core Premise & Non-Goals

### 1.1 Premise

Modern command-line friction does not come from shell syntax; it comes from **context fragmentation** (juggling PowerShell, WSL2, and `cmd.exe` in isolated tabs), **unstructured text streams** (scrolling past thousands of raw lines to find an exit code), and **inaccessible GPU canvases** that blind OS screen readers.

**BeaudyShell** sits *above* native shells as a unified execution router and `wgpu` canvas. It owns line editing, syntax validation, history indexing, and block rendering while delegating execution to persistent underlying ConPTY/PTY backends.

### 1.2 Explicit Non-Goals

* **No New Scripting Language:** BeaudyShell never forces users to rewrite `.bashrc`, PowerShell profiles, or POSIX scripts.
* **No Tab-Siloed Shells:** Users dispatch commands across `pwsh`, `wsl`, and `cmd` from a single unified prompt via prefixes (`wsl:`, `ps:`) or automatic binary detection.
* **No Cloud Sync or Telemetry:** All history, path mappings, and Wasm plugins stay local on disk.
* **No Inaccessible Canvas Rendering:** Every visual block maps 1:1 to a native OS accessibility node via `AccessKit`.

---

## 2. Workspace Architecture (Rust)

```text
beaudyshell/
├── Cargo.toml
└── crates/
    ├── bs-core/          # ConPTY/PTY backend pool, OSC 133 parser, C:\ <-> /mnt/c/ path bridge
    ├── bs-intellisense/  # Tree-sitter live AST highlighter, SQLite FTS5 history, --help flag scraper
    ├── bs-plugin/        # Sandboxed Extism/Wasmtime host for custom prompts & block renderers
    └── bs-ui/            # wgpu + cosmic-text renderer, Command-Block layout, AccessKit tree
