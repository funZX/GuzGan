<!-- Context: guzgan/examples | Priority: high | Version: 1.1 | Updated: 2026-12-23 -->

# Mock-Engine Testing

**Purpose**: Test the real UCI bridge end-to-end without installing an external UCI engine on the dev machine.

**Last Updated**: 2026-12-23

## Use Case

Engine handshake/option parsing, initialization-time config options, the exact game-start wire sequence, eval-based draw offers, and full e2e games — all against `src/bin/mock_engine.rs`, a std-only UCI-subset speaker.

## Code (from tests/engine_mock.rs)

```rust
// Binary-only crate: no lib target to link — compile modules by path.
#[path = "../src/config.rs"] mod config;
#[path = "../src/engine.rs"] mod engine;
use config::EngineOption;

const MOCK_ENGINE: &str = env!("CARGO_BIN_EXE_mock_engine"); // set for tests/ targets

fn spawn_mock(extra_args: &str, options: &[EngineOption]) -> UciEngine {
    let command = if extra_args.is_empty() {
        MOCK_ENGINE.to_owned()
    } else {
        format!("{MOCK_ENGINE} {extra_args}")
    };
    UciEngine::spawn_with_options(&command, options)
        .expect("mock engine starts and completes initialization")
}

#[test]
fn start_new_game_sends_the_exact_sequence_with_elo_clamped_to_max() {
    let log = TempLog::new("start-max");        // unique --log file, removed on Drop
    let options = [
        EngineOption { name: "Hash".into(), value: "128".into() },
        EngineOption { name: "Threads".into(), value: "2".into() },
    ];
    let mut engine = spawn_mock(&log.arg(), &options);
    engine.start_new_game(5000).expect("strength limiting is supported");
    let sent: Vec<&str> = log.read().lines().collect();
    assert_eq!(sent, [
        "uci",
        "setoption name Hash value 128",
        "setoption name Threads value 2",
        "isready",
        "setoption name UCI_LimitStrength value true",
        "setoption name UCI_Elo value 3190",    // clamped from 5000
        "ucinewgame",
        "isready",
    ]);
}
```

## Explanation

- Mock flags: `--moves a,b,c` (scripted bestmoves; `ucinewgame` resets; `bestmove 0000` when exhausted), `--no-limit-strength` (handshake omits the strength options — GuzGan must refuse), `--score-cp N` / `--score-mate M` (eval scripting; with both, the mate line goes LAST = standing eval, mirroring real searches), `--log FILE` (wire observability).
- Every test spawns its own mock; `UciEngine`'s `Drop` kills and reaps it. Waits are generous (10 s) — expiry means broken, not slow.
- `TempLog` gives per-test unique log paths, removed on Drop — tests stay independent.
- Unit tests inside `src/` cannot use `env!("CARGO_BIN_EXE_…")` — see `../errors/cargo-bin-exe-in-tests.md`.

## 📂 Codebase References

**Implementation**:
- `src/bin/mock_engine.rs` - The mock engine

**Examples**:
- `tests/engine_mock.rs` - Bridge integration tests
- `tests/e2e_mock_game.rs` - Full-game integration tests

## Related

- `../errors/cargo-bin-exe-in-tests.md` - The unit-test spawn variant
- `../concepts/immediate-mode-architecture.md` - The architecture under test
