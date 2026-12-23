<!-- Context: guzgan/errors | Priority: high | Version: 1.1 | Updated: 2026-12-23 -->

# CARGO_BIN_EXE Unset in Unit Tests

**Purpose**: Why unit tests need a mock-engine fallback, and how CI supplies its path.

**Last Updated**: 2026-12-23

**Symptom**: `env!("CARGO_BIN_EXE_mock_engine")` fails to compile in unit tests under `src/`, although it works in `tests/*.rs`.

**Cause**: Cargo provides `CARGO_BIN_EXE_<name>` to integration tests and benchmarks, not unit-test targets.

**Solution**: Unit-test lookup checks the compile-time `option_env!("CARGO_BIN_EXE_mock_engine")`, then the runtime `GUZGAN_MOCK_ENGINE` override, then a sibling binary path.

```rust
option_env!("CARGO_BIN_EXE_mock_engine")
    .map(str::to_owned)
    .or_else(|| std::env::var("GUZGAN_MOCK_ENGINE").ok())
    .unwrap_or_else(mock_engine_sibling_path)
```

**CI setup**: Build the binary before tests, then set the runtime override to the built executable:

```sh
cargo build --locked --bin mock_engine
# Linux:   target/debug/mock_engine
# Windows: target/debug/mock_engine.exe
```

The Windows workflow sets `GUZGAN_MOCK_ENGINE` to `target\debug\mock_engine.exe`. The sibling fallback also adds `std::env::consts::EXE_SUFFIX`, so it resolves `.exe` on Windows.

**Key Points**:
- Integration tests retain Cargo’s `CARGO_BIN_EXE_mock_engine` path.
- Unit tests use the runtime override when CI places the binary outside the sibling location.
- Locally, the sibling fallback finds the binary in `target/<profile>/` next to the test executable’s `deps/` directory.

**Prevention**: Keep one shared unit-test helper and explicitly prebuild the mock binary in CI before `cargo test`.

**Frequency**: Common when unit tests spawn a binary target.

## Codebase References

**Implementation**:
- `src/app.rs` — override precedence, sibling lookup, and platform executable suffix.

**CI**:
- `.github/workflows/release.yml` — prebuilds the mock and sets the Linux and Windows paths.

**Integration tests**:
- `tests/engine_mock.rs` — uses Cargo’s integration-test binary path.
- `tests/e2e_mock_game.rs` — uses Cargo’s integration-test binary path.

## Related

- `../examples/mock-engine-testing.md` — mock-engine test patterns.
