# Change Log

All notable changes to this project will be documented in this file.

---

## [Unreleased]

### Fixed

- **ConPTY output deadlock (`bs-core`)**: Windows `ConPTY` stalls all backend output until its `CSI 6n` device-status handshake is answered. `VtStreamParser` now surfaces `TerminalEvent::CursorPositionRequested` and the PTY reader thread replies with a cursor-position report, unblocking `pwsh`, `wsl`, and `cmd` backends. Previously every dispatched command hung in the `running` state with no streamed output.
- **TUI pass-through on `ConPTY` (`bs-core`)**: `ConPTY` strips the alternate-screen sequences (`CSI ?1049h/l`), so the spec's alt-screen trigger never fired and keystrokes never reached full-screen apps like `top` or `vim`. TUI mode is now detected from two-parameter absolute CUP sequences (the signature of full-screen redraws) and ends when the wrapped command completes.
- **Stuck TUI state (`bs-ui`)**: `alt_screen_active` now clears when a command finishes, preventing raw key forwarding from lingering after a TUI exits.

### Changed

- **Workspace Architecture Reboot (`1.0.0-draft`)**: Restructured BeaudyShell into four workspace crates (`bs-core`, `bs-intellisense`, `bs-plugin`, `bs-ui`) aligned with `docs/SPEC.md` and `design.md`.
- **Developer Tooling & House Style**: Added `Cargo.toml` workspace lints, `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `deny.toml`, CI workflow, PR checklist, and updated `.vscode/shared.code-snippets` to use `//!` inner-doc headers.

### Added

- **`bs-core`**: Persistent `portable-pty` backend pool (`pwsh`, `wsl`, `cmd`, `bash`), `vte`-based `OSC 133`/`OSC 9;9`/`CSI ?1049` parser, bidirectional `C:\ <-> /mnt/c/` command path bridge, and `Clock` abstraction.
- **`bs-intellisense`**: `Tree-sitter` Bash and PowerShell live AST syntax analyzer, `--bs-crimson` destructive command guardrails, `--bs-amber` missing path checks, `SQLite` `WAL` + `FTS5` command block history store, and `--help` Argument Lens flag cache.
- **`bs-plugin`**: Sandboxed `Extism` WebAssembly plugin host with host-disallowed isolation, memory caps, and timeouts.
- **`bs-ui`**: `wgpu` + `cosmic-text` Tactile Hardware Console renderer, Telemetry Dock layout engine, `AccessKit` semantic tree with `250ms` stream debounce, and `beaudyshell` desktop binary.

## [0.2.1] - 24/07/2026

### Added

- **Native `clear` & `cls` Built-in Support**: Added built-in screen clearing commands (`clear` and `cls`) to clear terminal view cleanly without depending on external host binaries.
- **Auto-completion & Highlighting for `clear`/`cls`**: Registered `clear` and `cls` in built-in arrays, autocompletion suggestion engine, and cyan syntax highlighter.

### Fixed

- **PTY Master Handle Deadlock & Timeout Guard**: Resolved a bug in `beaudy-router` where output threads could hang on process exit. Replaced blocking reader thread `join()` with a 200ms channel timeout and added a 15-second process timeout guard to prevent infinite test hangs during CI runs.
- **Non-Interactive Windows Subshell Execution**: Added `-NoProfile` and `-NonInteractive` flags when spawning `powershell.exe` / `pwsh` subshells on Windows to prevent PTY input locks in automated tests and non-interactive shell environments.
- **Graceful Subprocess Error Recovery**: Handled shell spawn failures safely to output `beaudy: command not found or shell error: ...` with exit code `127` instead of crashing the REPL loop.
- **Raw-Mode Line Ending Normalization**: Converted isolated `\n` line breaks in subprocess output to `\r\n` to maintain clean terminal formatting under crossterm raw mode.

## [0.2.0] - 23/07/2026

### Added

- **Signal & Exit Handling**:
  - `Ctrl+C` clears current input prompt instead of terminating shell process.
  - `Ctrl+D` on an empty prompt cleanly exits BeaudyShell.
- **Persistent History**: Command history automatically saved to and loaded from `~/.beaudy_history`.
- **Subdirectory Path Autocompletion**: Tab completion now searches subdirectories, parent paths (`..`), and home shorthand (`~`).
- **Pipeline & Redirection Support**: Builtin and external commands support piping (`|`), overwriting (`>`), and appending (`>>`).
- **Environment Variable Management & Expansion**:
  - Added `export` builtin to list and set environment variables.
  - Automatic `$VAR` and `${VAR}` variable expansion before command execution.
- **Command Aliasing**:
  - Added `alias` and `unalias` builtins.
  - Saved aliases persist automatically in `~/.beaudy.toml`.
- **Reverse History Search**: `Ctrl+R` interactive reverse-i-search mode through command history.
- **Configurable Default Subshell**: `default_shell` setting in `~/.beaudy.toml` (e.g. `pwsh`, `powershell.exe`, `bash`, `zsh`, `sh`).
- **Built-in Tool Enhancements**:
  - `bls`: Added `-a`/`--all` (hidden dotfiles), `-R`/`--recursive` (directory tree view), and colorized output (Cyan for dirs, Green for executables, Magenta for symlinks).
  - `btrash`: Added `list`/`--list`, `restore <file>`/`--restore <file>`, and `empty`/`--empty` subcommands with cross-filesystem fallback handling (`EXDEV`).
  - `bmemo`: Formatted timestamps to `[YYYY-MM-DD HH:MM]` and added `bmemo list` subcommand.
  - Directory Stack: Added `pushd`, `popd`, and `dirs` builtins backed by thread-safe `DIR_STACK`.
- **Prompt UX & Editing Shortcuts**:
  - Active Git branch and dirty state indicator in prompt (`[main*]`).
  - Command exit status indicator: `➜` in green on success (`0`) or red `➜ [code]` on error.
  - Terminal shortcuts: `Ctrl+L` (clear screen), `Ctrl+W` (delete previous word), `Ctrl+U` (clear line before cursor), `Ctrl+K` (clear line after cursor), `Alt+B` / `Ctrl+Left` (jump back one word), `Alt+F` / `Ctrl+Right` (jump forward one word).
- **Documentation & Unit Tests**:
  - 78 unit tests covering REPL, autocomplete, history, prompt, config, builtins, and router logic.
  - 14 executable documentation tests (`Doc-tests`) across `beaudy-a11y`, `beaudy-builtins`, and `beaudy-router`. Total: 92 tests passing.
- **Build Automation**: Added `make dev` target to `Makefile`.

## [0.1.1], 16/07/2026

### Fixed

- Fixed workflow permissions and action versions in CI and Release configurations.

## [0.1.0], 16/07/2026

### Added

- **Interactive REPL** with full raw-mode keystroke handling (crossterm).
- **Syntax highlighting**, cyan for builtins, green for known commands, red for unknown.
- **Inline autocomplete** suggestions shown in grey; accepted with `→` or `End`.
- **Tab cycling** through all matching completion candidates.
- **Command history** navigation with `↑` / `↓`; restores draft input on `↓` past end.
- **`cd` builtin** with full state tracking:
  - `cd`, `cd ~` → home directory.
  - `cd -` → previous directory (`OLDPWD`).
  - `~/prefix` path expansion.
- **`bls`**, accessible directory listing with name, type, size, and relative mtime.
- **`bhelp`**, built-in help screen listing all commands and keyboard shortcuts.
- **OSC 133** semantic shell markers (`A`/`B`/`C`/`D`) for screen-reader jump navigation.
- **Configuration file** (`~/.beaudy.toml`) with auto-generation of defaults:
  - `prompt_style`: `"path"`, `"compact"`, `"static"`.
  - `prompt_color`: `"cyan"`, `"green"`, `"blue"`, `"magenta"`, `"yellow"`, `"white"`, `"red"`.
- **Dynamic prompt** showing the current working directory, tildified for home paths.
- **PATH command caching** via `OnceLock<HashSet<String>>`, eliminates repeated disk scans on every keystroke.
- **PTY process execution** via `portable-pty` with bidirectional I/O threading; terminal size propagated to child processes so full-screen TUIs (e.g. `vim`, `htop`) render correctly.
- **Release build profile** with `opt-level = 3`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`.
- **GitHub Actions workflows**:
  - `ci.yml`, format check, clippy, test suite, and release build on every push/PR.
  - `release.yml`, cross-platform binary release (Linux x86_64 + aarch64, Windows x86_64) with SHA-256 checksums, triggered by `v*.*.*` tags.
- **`install.sh`**, one-line Unix installer with OS/arch detection and checksum verification.
- **`Makefile`** targets: `setup`, `build`, `release`, `run`, `test`, `lint`, `fmt`, `fmt-check`, `clean`, `package`.
