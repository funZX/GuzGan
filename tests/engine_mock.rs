//! Integration tests: the real [`UciEngine`] bridge driving the real mock
//! engine binary (auto-discovered from `src/bin/mock_engine.rs`, hence no
//! Cargo.toml changes).
//!
//! The package is a binary-only crate, so there is no library target an
//! integration test could link against. Instead, the modules under test
//! are compiled straight into this test binary by path — no duplicate
//! sources to keep in sync and no Cargo.toml edits. (A side effect of the
//! `#[path]` inclusion is that the in-file unit tests of both modules run
//! in this binary as well; they are pure and deterministic, so this only
//! duplicates work, it cannot fail differently.)
//!
//! Every test spawns its own mock process (killed and reaped by
//! `UciEngine`'s `Drop`, so nothing leaks) and reads what the mock
//! received through its `--log` file, which makes the exact wire sequence
//! assertable without timing guesswork. All waits are generous: the mock
//! replies instantly, so an expired wait means something is broken, not
//! slow.

#[path = "../src/config.rs"]
mod config;
#[path = "../src/engine.rs"]
mod engine;

use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use config::EngineOption;
use engine::{EngineError, EngineEvent, OptionType, UciEngine};

/// Absolute path of the mock binary, provided by cargo for this package.
const MOCK_ENGINE: &str = env!("CARGO_BIN_EXE_mock_engine");
/// Generous wait for one engine event (see module docs).
const EVENT_WAIT: Duration = Duration::from_secs(10);

/// Start the mock (handshake and initialization barrier included) with
/// extra CLI flags.
fn spawn_mock(extra_args: &str) -> UciEngine {
    spawn_mock_with_options(extra_args, &[])
}

/// Start the mock and apply the supplied config options during initialization.
fn spawn_mock_with_options(extra_args: &str, options: &[EngineOption]) -> UciEngine {
    let command = if extra_args.is_empty() {
        MOCK_ENGINE.to_owned()
    } else {
        format!("{MOCK_ENGINE} {extra_args}")
    };
    UciEngine::spawn_with_options(&command, options)
        .expect("mock engine starts and completes initialization")
}

/// Receive the next engine event, bounded by [`EVENT_WAIT`].
fn next_event(engine: &UciEngine) -> EngineEvent {
    let deadline = Instant::now() + EVENT_WAIT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "no engine event within {EVENT_WAIT:?}");
        match engine.events().recv_timeout(remaining) {
            Ok(event) => return event,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                panic!("mock engine exited before sending an event")
            }
        }
    }
}

/// Unique log file per test, removed on drop — tests stay independent and
/// leave nothing behind (same pattern as the config module's TempDir).
struct TempLog(PathBuf);

impl TempLog {
    /// A fresh path; stale files from earlier runs are removed eagerly.
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "guzgan-engine-test-{tag}-{}.log",
            process::id()
        ));
        let _ = fs::remove_file(&path);
        Self(path)
    }

    /// The `--log` argument for the mock. Test paths never contain spaces.
    fn arg(&self) -> String {
        format!("--log {}", self.0.display())
    }

    /// The lines the mock received so far.
    fn read(&self) -> String {
        fs::read_to_string(&self.0).unwrap_or_default()
    }
}

impl Drop for TempLog {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn handshake_collects_name_options_and_elo_bounds() {
    // Arrange — a plain mock run (default flags).
    // Act — spawn() runs the full initialization lifecycle.
    let mut engine = spawn_mock("");
    // Assert — everything the handshake collected is queryable.
    assert_eq!(engine.engine_name(), Some("MockGuzganEngine"));
    let hash = engine.find_option("Hash").expect("Hash is declared");
    assert_eq!(hash.option_type, OptionType::Spin);
    assert!(hash.min.is_some() && hash.max.is_some(), "spin declares bounds");
    let threads = engine.find_option("Threads").expect("Threads is declared");
    assert_eq!(threads.option_type, OptionType::Spin);
    let limit = engine.limit_strength_option().expect("UCI_LimitStrength is a check");
    assert_eq!(limit.option_type, OptionType::Check);
    assert_eq!(limit.default.as_deref(), Some("false"));
    assert_eq!(engine.elo_bounds(), Some((1320, 3190)));
    let elo = engine.elo_option().expect("UCI_Elo is a bounded spin");
    assert_eq!(elo.default.as_deref(), Some("1500"));
    engine.quit().expect("mock exits cleanly on quit");
}

#[test]
fn config_options_are_initialized_once_before_each_strength_limited_game() {
    // Arrange — initialization and each game command are recorded.
    let log = TempLog::new("start-max");
    let options = vec![
        EngineOption { name: "Hash".to_owned(), value: "128".to_owned() },
        EngineOption { name: "Threads".to_owned(), value: "2".to_owned() },
    ];
    let mut engine = spawn_mock_with_options(&log.arg(), &options);
    // Act — 5000 exceeds the mock's declared UCI_Elo max of 3190.
    engine.start_new_game(5000).expect("strength limiting is supported");
    engine.start_new_game(2000).expect("the next game starts successfully");
    // Assert — config options follow uciok and precede the initialization
    // barrier. They are never resent; each game sets strength before
    // ucinewgame and waits for readyok.
    let received = log.read();
    let sent: Vec<&str> = received.lines().collect();
    assert_eq!(
        sent,
        [
            "uci",
            "setoption name Hash value 128",
            "setoption name Threads value 2",
            "isready",
            "setoption name UCI_LimitStrength value true",
            "setoption name UCI_Elo value 3190",
            "ucinewgame",
            "isready",
            "setoption name UCI_LimitStrength value true",
            "setoption name UCI_Elo value 2000",
            "ucinewgame",
            "isready",
        ]
    );
    assert_eq!(
        sent.iter().filter(|line| **line == "setoption name Hash value 128").count(),
        1,
        "config options are applied once at initialization"
    );
}

#[test]
fn start_new_game_clamps_elo_to_the_declared_minimum() {
    // Arrange
    let log = TempLog::new("start-min");
    let mut engine = spawn_mock(&log.arg());
    // Act — 1000 sits below the mock's declared UCI_Elo min of 1320.
    engine.start_new_game(1000).expect("strength limiting is supported");
    // Assert — no config options, so only the two strength lines appear.
    let received = log.read();
    let sent: Vec<&str> = received.lines().collect();
    assert_eq!(
        sent,
        [
            "uci",
            "isready",
            "setoption name UCI_LimitStrength value true",
            "setoption name UCI_Elo value 1320",
            "ucinewgame",
            "isready",
        ]
    );
}

#[test]
fn start_new_game_refuses_when_strength_limiting_is_undeclared() {
    // Arrange — the mock hides both strength options.
    let log = TempLog::new("refusal");
    let mut engine = spawn_mock(&format!("--no-limit-strength {}", log.arg()));
    // Act
    let error = engine.start_new_game(2000).unwrap_err();
    // Assert — a refusal naming both required options…
    let EngineError::StrengthLimitingUnsupported(message) = &error else {
        panic!("expected StrengthLimitingUnsupported, got {error:?}");
    };
    assert!(
        message.contains("UCI_LimitStrength"),
        "message names UCI_LimitStrength: {message}"
    );
    assert!(message.contains("UCI_Elo"), "message names UCI_Elo: {message}");
    // …and it fails fast: the only command after handshake is the
    // initialization readiness barrier; no game command was sent.
    assert_eq!(log.read(), "uci\nisready\n");
}

#[test]
fn request_move_roundtrips_scripted_bestmoves_with_measured_elapsed() {
    // Arrange — a two-move script; the log captures the exact wire lines.
    // The engine "plays Black" in this scenario, so its own clock goes
    // into the btime/binc fields (request_move passes values through).
    let log = TempLog::new("go");
    let mut engine = spawn_mock(&format!("--moves e7e5,d8h4 {}", log.arg()));
    engine.start_new_game(1500).expect("strength limiting is supported");
    // Act — first move request.
    engine
        .request_move(&["e2e4"], 300_000, 295_000, 2_000, 3_000)
        .expect("move request is sent");
    // Assert — the scripted reply arrives with a positive measured latency.
    match next_event(&engine) {
        EngineEvent::BestMove { uci, elapsed } => {
            assert_eq!(uci, "e7e5");
            assert!(elapsed >= Duration::ZERO);
            assert!(elapsed.as_nanos() > 0, "elapsed measures go -> bestmove");
        }
        other => panic!("expected BestMove, got {other:?}"),
    }
    let received = log.read();
    let sent: Vec<&str> = received.lines().collect();
    assert!(sent.contains(&"position startpos moves e2e4"));
    assert!(sent.contains(&"go wtime 300000 btime 295000 winc 2000 binc 3000"));

    // Act — the second request follows the script…
    engine
        .request_move(&["e2e4", "e7e5"], 300_000, 290_000, 2_000, 3_000)
        .expect("move request is sent");
    match next_event(&engine) {
        EngineEvent::BestMove { uci, .. } => assert_eq!(uci, "d8h4"),
        other => panic!("expected BestMove, got {other:?}"),
    }
    // …and the third finds the script exhausted (null move).
    engine
        .request_move(&["e2e4", "e7e5", "g2g4"], 300_000, 285_000, 2_000, 3_000)
        .expect("move request is sent");
    match next_event(&engine) {
        EngineEvent::BestMove { uci, .. } => assert_eq!(uci, "0000"),
        other => panic!("expected BestMove, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Score events: draw-offer judgment input (design decision 8)
// ---------------------------------------------------------------------------

#[test]
fn request_move_with_score_cp_delivers_the_score_before_bestmove() {
    // Arrange — the mock scripts a static cp evaluation into every go.
    let mut engine = spawn_mock("--score-cp 25");
    engine.start_new_game(1500).expect("strength limiting is supported");
    // Act — a move request exactly like the app issues it.
    engine
        .request_move(&[], 300_000, 295_000, 2_000, 3_000)
        .expect("move request is sent");
    // Assert — the Score event arrives first…
    match next_event(&engine) {
        EngineEvent::Score { cp, mate } => assert_eq!((cp, mate), (25, None)),
        other => panic!("expected Score, got {other:?}"),
    }
    // …and the scripted reply ends the go.
    match next_event(&engine) {
        EngineEvent::BestMove { uci, .. } => assert_eq!(uci, "e2e4"),
        other => panic!("expected BestMove, got {other:?}"),
    }
}

#[test]
fn request_move_with_score_mate_delivers_mate_before_bestmove() {
    // Arrange — a negative mate: the engine is getting mated in 3.
    let mut engine = spawn_mock("--score-mate -3");
    engine.start_new_game(1500).expect("strength limiting is supported");
    // Act
    engine
        .request_move(&[], 300_000, 295_000, 2_000, 3_000)
        .expect("move request is sent");
    // Assert — the mate arrives with the documented cp placeholder of 0…
    match next_event(&engine) {
        EngineEvent::Score { cp, mate } => assert_eq!((cp, mate), (0, Some(-3))),
        other => panic!("expected Score, got {other:?}"),
    }
    // …before the reply.
    match next_event(&engine) {
        EngineEvent::BestMove { .. } => {}
        other => panic!("expected BestMove, got {other:?}"),
    }
}

#[test]
fn multiple_score_lines_in_one_go_are_last_known_wins() {
    // Arrange — both eval flags: the mock streams a cp line and then a
    // mate line before its reply, like a search whose cp score is
    // promoted into a mate announcement.
    let mut engine = spawn_mock("--score-cp 25 --score-mate 3");
    engine.start_new_game(1500).expect("strength limiting is supported");
    // Act — request a move and consume the go's events the way the app
    // will: every Score supersedes the previous one.
    engine
        .request_move(&[], 300_000, 295_000, 2_000, 3_000)
        .expect("move request is sent");
    let mut standing = None;
    let reply = loop {
        match next_event(&engine) {
            event @ EngineEvent::Score { .. } => standing = Some(event),
            EngineEvent::BestMove { uci, .. } => break uci,
            other => panic!("unexpected event during the go: {other:?}"),
        }
    };
    // Assert — the go ended with its scripted reply, and the standing
    // evaluation is the LATEST score line (the mate), not the earlier cp.
    assert_eq!(reply, "e2e4");
    assert_eq!(standing, Some(EngineEvent::Score { cp: 0, mate: Some(3) }));
}

// ---------------------------------------------------------------------------
// Optional engine-output log
// ---------------------------------------------------------------------------

#[test]
fn engine_output_is_logged_when_a_log_path_is_given() {
    // Arrange — a stale file at the target path must be replaced, and the
    // mock replies to a move request after the handshake.
    let log = TempLog::new("engine-output");
    fs::write(&log.0, "stale output\n").expect("seed stale log");
    let command = format!("{MOCK_ENGINE} --moves e2e4");
    let mut engine = UciEngine::spawn_with_options_and_log(&command, &[], Some(&log.0))
        .expect("mock starts with logging enabled");

    // Act — drive one move request so the log receives gameplay traffic.
    engine.start_new_game(1500).expect("strength limiting is supported");
    engine
        .request_move(&[], 300_000, 295_000, 2_000, 3_000)
        .expect("move request is sent");
    match next_event(&engine) {
        EngineEvent::BestMove { uci, .. } => assert_eq!(uci, "e2e4"),
        other => panic!("expected BestMove, got {other:?}"),
    }

    // Assert — the log holds the engine's raw output for this run only.
    let content = log.read();
    assert!(!content.contains("stale output"), "log is truncated per run");
    assert!(content.contains("id name MockGuzganEngine"), "{content}");
    assert!(content.contains("uciok"), "{content}");
    assert!(content.contains("bestmove e2e4"), "{content}");
}

#[test]
fn mock_rejects_a_malformed_score_flag_before_any_uci_traffic() {
    // Arrange/Act — run the mock with a non-integer eval value; it must
    // refuse to start rather than silently ignore the flag.
    let output = process::Command::new(MOCK_ENGINE)
        .args(["--score-cp", "banana"])
        .output()
        .expect("the mock binary runs");
    // Assert — usage error (exit code 2), the flag named on stderr, and
    // no UCI traffic on stdout.
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--score-cp"), "error names the flag: {stderr}");
    assert!(stderr.contains("usage"), "error shows the usage: {stderr}");
    assert!(output.stdout.is_empty(), "no protocol output on a refused start");
}
