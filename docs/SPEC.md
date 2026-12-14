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
```

### 2.1 The Shadow-Shell Execution Loop

| Mode | Input Owner | Behavior |
| --- | --- | --- |
| **Prompt Edit** | BeaudyShell (`bs-ui`) | Local zero-latency editing, Tree-sitter highlighting, ghost completions, SQLite history. |
| **Block Stream** | BeaudyShell (`bs-core`) | Streams `stdout`/`stderr` into an atomic block; parses `OSC 133;D;<code>` & `OSC 9;9;<cwd>`. |
| **TUI Pass-Through** | Raw ConPTY | Triggered automatically on alternate screen (`\x1b[?1049h`); forwards raw keystrokes directly to `nvim`, `htop`, or `fzf`. |

---

## 3. Local Data Model (SQLite WAL)

Stored at `%LOCALAPPDATA%\BeaudyShell\history.db`:

```sql
CREATE TABLE command_blocks (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id      TEXT NOT NULL,
    ts_start        INTEGER NOT NULL,
    duration_ms     INTEGER NOT NULL,
    backend         TEXT NOT NULL,    -- 'pwsh' | 'wsl:ubuntu' | 'cmd' | 'bash'
    cwd             TEXT NOT NULL,
    git_branch      TEXT,
    command_text    TEXT NOT NULL,
    exit_code       INTEGER NOT NULL,
    output_preview  TEXT              -- First 16KB for FTS5 search
);

CREATE VIRTUAL TABLE command_fts USING fts5(command_text, output_preview, content='command_blocks');
```

---

## 4. Performance Budgets

* **Cold Launch to Interactive Prompt:** `< 60ms` (backends spawn asynchronously in background).
* **Keystroke-to-Photon Latency:** `< 4ms` (`wgpu` partial-damage rendering).
* **Idle Memory Ceiling:** `< 45MB` RSS (excluding child shell processes).

