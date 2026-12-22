<!-- Context: guzgan/errors | Priority: high | Version: 1.0 | Updated: 2026-12-22 -->

# CARGO_BIN_EXE Unset in Unit Tests

**Purpose**: Why `env!("CARGO_BIN_EXE_…")` breaks inside `src/` unit tests — and the approved fallback.

**Last Updated**: 2026-12-22

**Symptom**: `env!("CARGO_BIN_EXE_mock_engine")` fails to compile (variable not set) in unit tests under `src/`, though the same line works in `tests/*.rs`.

**Cause**: Cargo sets `CARGO_BIN_EXE_<name>` ONLY when compiling integration tests or benchmarks (per the Cargo Book). Unit-test targets never receive it.

**Solution** (approved deviation): `option_env!` plus a sibling-path fallback —

```rust
fn mock_engine_command(extra_args: &str) -> String {
    let path = option_env!("CARGO_BIN_EXE_mock_engine")
        .map(str::to_owned)
        .unwrap_or_else(mock_engine_sibling_path);
    if extra_args.is_empty() { path } else { format!("{path} {extra_args}") }
}

// The test exe lives in <profile>/deps/; cargo placed the mock binary in
// the <profile>/ directory itself — walk up one level to find it.
fn mock_engine_sibling_path() -> String { /* current_exe() → profile dir */ }
```

**Prevention**: Spawn helper binaries from integration tests (`tests/`) where plain `env!` is guaranteed; keep ONE shared `option_env!`+fallback helper for unit-level needs.

**Frequency**: common when testing binary helpers of a binary-only crate.

## 📂 Codebase References

**Implementation**:
- `src/app.rs` - mock_engine_command() / mock_engine_sibling_path() with full doc rationale

**Integration side**:
- `tests/engine_mock.rs` - plain env! usage (works there)
- `tests/e2e_mock_game.rs` - plain env! usage (works there)

## Related

- `../examples/mock-engine-testing.md` - The testing pattern this unblocks
