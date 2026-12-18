## Summary

Describe what changed and why.

## Review Checklist

### House style

- [ ] File header present (`//!`), `@version` and `@updated` in sync, `@license` matches `LICENSE`.
- [ ] Section separators present in fixed order (`CONSTANTS`, `TYPES`, `METHODS`, `TRAIT IMPLEMENTATIONS`, `FUNCTIONS`, `MACROS`, `RE-EXPORTS`, `TESTS`).
- [ ] Group comments (`ALL-CAPS`) divide large `impl` / `mod` blocks by responsibility.
- [ ] Inline comments explain WHY, not WHAT; none between `///` and its item.
- [ ] Structural changes and behavioural changes are in separate commits.
- [ ] No `dbg!`, commented-out code, or unowned `TODO`s.

### Design, Correctness & Safety

- [ ] Edge cases handled (`empty`, `None`, single element, max size, concurrent access, unicode input).
- [ ] Illegal states made unrepresentable via newtypes/enums; `#[non_exhaustive]` on growing public types.
- [ ] `cargo clippy --workspace --all-targets --all-features -- -D warnings` passes.
- [ ] No `unwrap()` in library code; `expect()` avoided or justified by invariant; `unsafe` (if any) has `// SAFETY:` + Miri check.
- [ ] Errors preserve their source chain via `#[source]` / `#[from]`.
- [ ] `cargo fmt --all --check`, `cargo test --workspace --all-features`, `cargo deny check`, and `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` pass.

### CI/CD & Workflows (if touching `.github/`)

- [ ] `permissions: {}` at workflow top; minimal per-job opt-in.
- [ ] Third-party `uses:` pinned to 40-char commit SHA with `# vX.Y.Z` comment; runner images pinned.
- [ ] `timeout-minutes` set on every job; `concurrency` configured on PR workflows.
- [ ] No untrusted `${{ github.event.* }}` interpolation in `run:`; secrets passed via `env:`.
- [ ] `zizmor` workflow lint passes.
