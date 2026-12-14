## Summary

Describe what changed and why.

## Review Checklist

### House style
- [ ] File header present (`//!`), `@version` and `@updated` in sync, `@license` matches `LICENSE`.
- [ ] Section separators present in fixed order (`CONSTANTS`, `TYPES`, `METHODS`, `TRAIT IMPLEMENTATIONS`, `FUNCTIONS`, `MACROS`, `RE-EXPORTS`, `TESTS`).
- [ ] Group comments (`ALL-CAPS`) divide large `impl` / `mod` blocks by responsibility.
- [ ] Inline comments explain WHY, not WHAT; none between `///` and its item.
- [ ] Structural changes and behavioural changes are in separate commits.

### Correctness & Safety
- [ ] Edge cases handled (`empty`, `None`, concurrent access, unicode input).
- [ ] `cargo clippy --workspace --all-targets --all-features -- -D warnings` passes.
- [ ] No `unwrap()` in library code; `expect()` avoided or justified by invariant.
- [ ] Errors preserve their source chain via `#[source]` / `#[from]`.
- [ ] `cargo fmt --all --check`, `cargo test --workspace`, and `cargo doc --workspace --no-deps` pass.
