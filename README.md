# BeaudyShell

A Windows-first, host-agnostic Meta-Shell and GPU cockpit built in Rust (`wgpu` + `cosmic-text` + `AccessKit`).

## Workspace Layout

| Crate | Responsibility |
| --- | --- |
| `crates/bs-core` | `ConPTY`/`PTY` backend pool (`pwsh`, `wsl`, `cmd`, `bash`), `OSC 133`/`OSC 9;9` stream parser, bidirectional `C:\ <-> /mnt/c/` path bridge |
| `crates/bs-intellisense` | `Tree-sitter` Bash & PowerShell AST highlighter, destructive guardrail detector, `SQLite` `WAL` + `FTS5` history store, `--help` flag cache |
| `crates/bs-plugin` | Sandboxed `Extism` (`Wasmtime`) plugin host for custom prompt segments and block annotations |
| `crates/bs-ui` | `wgpu` + `cosmic-text` Tactile Hardware Console renderer, block layout engine, `AccessKit` semantic tree, and `beaudyshell` binary |

## Keybindings

| Shortcut | Action |
| --- | --- |
| `Ctrl + Up` / `Ctrl + Down` | Jump focus between Atomic Command Blocks |
| `Ctrl + Shift + C` | Copy clean `stdout` of the focused block |
| `Ctrl + P` | Pin or unpin focused block to the right-hand Telemetry Dock |
| `Ctrl + R` | Toggle `SQLite` `FTS5` command & output search |
| `Ctrl + Enter` | Accept cross-backend routing pill (`[Route to WSL2 Ubuntu]`) |
| `Tab` / `Right` (at end) | Accept inline ghost completion |
| `Esc` | Dismiss inline Argument Lens or search overlay |

## Building & Verification

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo doc --workspace --no-deps
cargo run -p bs-ui --bin beaudyshell
```
