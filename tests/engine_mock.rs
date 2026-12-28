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
#[path = "../src/clock.rs"]
mod clock;
#[path = "../src/engine.rs"]
mod engine;
#[path = "../src/game.rs"]
mod game;
#[path = "../src/design.rs"]
#[allow(dead_code)]
mod design;
#[path = "../src/rodent.rs"]
#[allow(dead_code)]
mod rodent;

use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use config::EngineOption;
use clock::{adaptive_time_cap, TimeControl};
use engine::{EngineClockTimes, EngineError, EngineEvent, OptionType, UciEngine};
use game::GameState;
use rodent::PersonalitySelection;
use shakmaty::CastlingMode;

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

    /// A unique relative-log target inside the mock executable's directory.
    fn in_engine_directory(tag: &str) -> Self {
        let directory = Path::new(MOCK_ENGINE)
            .parent()
            .expect("mock engine executable has a parent directory");
        let path = directory.join(format!(
            "guzgan-engine-cwd-{tag}-{}.log",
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
    let chess960 = engine
        .chess960_option()
        .expect("UCI_Chess960 is declared as a check");
    assert_eq!(chess960.option_type, OptionType::Check);
    assert_eq!(chess960.default.as_deref(), Some("false"));
    let own_book = engine
        .own_book_option()
        .expect("OwnBook is declared as a check");
    assert_eq!(own_book.default.as_deref(), Some("false"));
    engine.quit().expect("mock exits cleanly on quit");
}

#[test]
fn engine_starts_in_the_directory_containing_its_executable() {
    // Arrange — the mock writes received UCI lines to a relative path.
    // That file appears beside the mock only if its cwd is correct.
    let log = TempLog::in_engine_directory("working-directory");
    let file_name = log
        .0
        .file_name()
        .and_then(|name| name.to_str())
        .expect("log file name is valid UTF-8");
    let command = format!("{MOCK_ENGINE} --log {file_name}");

    // Act — spawning completes the UCI handshake and initialization barrier.
    let engine = UciEngine::spawn_with_options(&command, &[])
        .expect("mock starts in its executable directory");

    // Assert — the relative output path resolved beside the executable.
    let content = log.read();
    assert!(content.contains("uci"), "mock log was not created: {content}");
    assert!(content.contains("isready"), "mock log: {content}");
    drop(engine);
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
    // barrier. They are never resent; each game sets the variant before
    // strength, then sends ucinewgame and waits for readyok.
    let received = log.read();
    let sent: Vec<&str> = received.lines().collect();
    assert_eq!(
        sent,
        [
            "uci",
            "setoption name Hash value 128",
            "setoption name Threads value 2",
            "isready",
            "setoption name UCI_Chess960 value false",
            "setoption name UCI_Elo value 3190",
            "setoption name UCI_LimitStrength value true",
            "ucinewgame",
            "isready",
            "setoption name UCI_Chess960 value false",
            "setoption name UCI_Elo value 2000",
            "setoption name UCI_LimitStrength value true",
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
    // Assert — no config options; the variant option is reset to standard.
    let received = log.read();
    let sent: Vec<&str> = received.lines().collect();
    assert_eq!(
        sent,
        [
            "uci",
            "isready",
            "setoption name UCI_Chess960 value false",
            "setoption name UCI_Elo value 1320",
            "setoption name UCI_LimitStrength value true",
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
fn chess960_start_requires_a_declared_check_option() {
    let log = TempLog::new("chess960-unsupported");
    let mut engine = spawn_mock(&format!("--no-chess960 {}", log.arg()));

    let error = engine
        .start_new_game_for_variant(1500, true)
        .expect_err("the mock omits UCI_Chess960");
    assert!(matches!(error, EngineError::Chess960Unsupported(_)));
    assert!(
        error.to_string().contains("UCI_Chess960"),
        "unsupported error names the required option: {error}"
    );
    assert_eq!(
        log.read(),
        "uci\nisready\n",
        "unsupported Chess960 is refused before game-start commands"
    );
}

#[test]
fn variant_game_start_and_castling_history_use_mode_correct_uci() {
    // Arrange — construct castling histories from real positions so their
    // UCI encodings are produced by each game's castling mode.
    let log = TempLog::new("chess960-wire");
    let mut engine = spawn_mock(&format!("--moves e2e4 {}", log.arg()));
    let mut chess960 = GameState::from_fen(
        "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1",
        CastlingMode::Chess960,
    )
    .expect("Chess960 castling FEN is valid");
    chess960
        .apply_uci("b1g1")
        .expect("Chess960 castle uses king-to-rook UCI");
    let chess960_fen = chess960.initial_fen();
    let chess960_moves: Vec<&str> = chess960.uci_history().iter().map(String::as_str).collect();

    // Act — start Chess960, pass its retained FEN and history through the
    // bridge, then start standard mode and pass its corresponding history.
    engine
        .start_new_game_for_variant(1500, true)
        .expect("declared Chess960 option enables the variant");
    engine
        .request_move_from_fen(
            Some(&chess960_fen),
            &chess960_moves,
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 295_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
        )
        .expect("Chess960 FEN and castling history are sent");
    assert!(matches!(next_event(&engine), EngineEvent::BestMove { .. }));

    let mut standard = GameState::from_fen(
        "4k3/8/8/8/8/8/8/4K2R w K - 0 1",
        CastlingMode::Standard,
    )
    .expect("standard castling FEN is valid");
    standard
        .apply_uci("e1g1")
        .expect("standard castle uses king-destination UCI");
    let standard_fen = standard.initial_fen();
    let standard_moves: Vec<&str> = standard.uci_history().iter().map(String::as_str).collect();
    engine
        .start_new_game_for_variant(1500, false)
        .expect("the declared option can be reset for standard chess");
    engine
        .request_move_from_fen(
            Some(&standard_fen),
            &standard_moves,
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 295_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
        )
        .expect("standard FEN and castling history are sent");
    assert!(matches!(next_event(&engine), EngineEvent::BestMove { .. }));

    // Assert — the option is set before strength options and each
    // ucinewgame, with false explicitly restoring standard mode; both
    // exact FENs and mode-correct castling tokens reach the mock.
    let received = log.read();
    let sent: Vec<&str> = received.lines().collect();
    assert_eq!(
        sent,
        [
            "uci",
            "isready",
            "setoption name UCI_Chess960 value true",
            "setoption name UCI_Elo value 1500",
            "setoption name UCI_LimitStrength value true",
            "ucinewgame",
            "isready",
            "position fen 4k3/8/8/8/8/8/8/RK4R1 w KQ - 0 1 moves b1g1",
            "go wtime 300000 btime 295000 winc 2000 binc 3000",
            "setoption name UCI_Chess960 value false",
            "setoption name UCI_Elo value 1500",
            "setoption name UCI_LimitStrength value true",
            "ucinewgame",
            "isready",
            "position fen 4k3/8/8/8/8/8/8/4K2R w K - 0 1 moves e1g1",
            "go wtime 300000 btime 295000 winc 2000 binc 3000",
        ]
    );
}

#[test]
fn standard_game_without_chess960_option_remains_supported() {
    // Arrange — the mock omits the optional variant declaration.
    let log = TempLog::new("standard-no-chess960");
    let mut engine = spawn_mock(&format!("--no-chess960 {}", log.arg()));

    // Act — standard mode does not require the Chess960 option.
    engine
        .start_new_game_for_variant(1500, false)
        .expect("standard game works with an engine that omits UCI_Chess960");

    // Assert — no undeclared option is sent and the legacy start sequence
    // remains intact.
    assert_eq!(
        log.read(),
        concat!(
            "uci\n",
            "isready\n",
            "setoption name UCI_Elo value 1500\n",
            "setoption name UCI_LimitStrength value true\n",
            "ucinewgame\n",
            "isready\n",
        )
    );
}

#[test]
fn configured_personality_is_selected_and_sent_before_each_new_game() {
    let log = TempLog::new("personality-configured");
    let options = [EngineOption {
        name: "Personality".to_owned(),
        value: "Balanced".to_owned(),
    }];
    let mut engine = spawn_mock_with_options(&log.arg(), &options);
    let selection =
        PersonalitySelection::new(engine.find_option("Personality"), Some("Balanced"));

    assert_eq!(selection.committed(), Some("Balanced"));
    engine
        .start_new_game_for_variant_with_personality(1500, false, selection.committed())
        .expect("valid configured Personality starts");
    engine
        .start_new_game_for_variant_with_personality(1500, false, selection.committed())
        .expect("the committed selection applies on subsequent games");

    let received = log.read();
    let sent: Vec<&str> = received.lines().collect();
    assert_eq!(
        sent,
        [
            "uci",
            "isready",
            "setoption name UCI_Chess960 value false",
            "setoption name Personality value Balanced",
            "setoption name UCI_Elo value 1500",
            "setoption name UCI_LimitStrength value true",
            "ucinewgame",
            "isready",
            "setoption name UCI_Chess960 value false",
            "setoption name Personality value Balanced",
            "setoption name UCI_Elo value 1500",
            "setoption name UCI_LimitStrength value true",
            "ucinewgame",
            "isready",
        ]
    );
}

#[test]
fn invalid_configured_personality_falls_back_to_declared_default() {
    let log = TempLog::new("personality-default");
    let mut engine = spawn_mock(&log.arg());
    let selection =
        PersonalitySelection::new(engine.find_option("Personality"), Some("NotDeclared"));

    assert_eq!(selection.committed(), Some("Dynamic"));
    engine
        .start_new_game_for_variant_with_personality(1500, false, selection.committed())
        .expect("declared default starts");

    let received = log.read();
    let sent: Vec<&str> = received.lines().collect();
    let personality = sent
        .iter()
        .position(|line| *line == "setoption name Personality value Dynamic")
        .expect("declared default is sent");
    let new_game = sent
        .iter()
        .position(|line| *line == "ucinewgame")
        .expect("new game is sent");
    assert!(personality < new_game, "Personality precedes ucinewgame");
}

#[test]
fn unsupported_personality_is_not_sent_even_when_configured_or_selected() {
    let log = TempLog::new("personality-unsupported");
    let options = [EngineOption {
        name: "Personality".to_owned(),
        value: "Balanced".to_owned(),
    }];
    let mut engine = UciEngine::spawn_with_options(
        &format!("{MOCK_ENGINE} --no-personality {}", log.arg()),
        &options,
    )
    .expect("mock without Personality starts");
    let selection =
        PersonalitySelection::new(engine.find_option("Personality"), Some("Balanced"));

    assert_eq!(selection.committed(), None);
    engine
        .start_new_game_for_variant_with_personality(1500, false, Some("Balanced"))
        .expect("unsupported Personality does not block game start");

    let sent = log.read();
    assert!(
        !sent.contains("setoption name Personality"),
        "no undeclared Personality command is sent: {sent}"
    );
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
        .request_move(
            &["e2e4"],
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 295_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
        )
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
        .request_move(
            &["e2e4", "e7e5"],
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 290_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
        )
        .expect("move request is sent");
    match next_event(&engine) {
        EngineEvent::BestMove { uci, .. } => assert_eq!(uci, "d8h4"),
        other => panic!("expected BestMove, got {other:?}"),
    }
    // …and the third finds the script exhausted (null move).
    engine
        .request_move(
            &["e2e4", "e7e5", "g2g4"],
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 285_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
        )
        .expect("move request is sent");
    match next_event(&engine) {
        EngineEvent::BestMove { uci, .. } => assert_eq!(uci, "0000"),
        other => panic!("expected BestMove, got {other:?}"),
    }
}

#[test]
fn own_book_setting_precedes_each_position_and_go_with_exact_boolean_values() {
    let log = TempLog::new("own-book-settings");
    let mut engine = spawn_mock(&format!("--moves e2e4,e7e5 {}", log.arg()));
    engine.start_new_game(1500).expect("strength limiting is supported");
    let times = EngineClockTimes {
        white_ms: 300_000,
        black_ms: 295_000,
        white_increment_ms: 2_000,
        black_increment_ms: 3_000,
    };

    for (allow_book, moves, expected_reply) in [
        (true, &[][..], "e2e4"),
        (false, &["e2e4"][..], "e7e5"),
    ] {
        engine
            .request_move_from_fen_with_cap_and_own_book(
                None,
                moves,
                times,
                None,
                allow_book,
            )
            .expect("own-book-aware request is sent");
        match next_event(&engine) {
            EngineEvent::BestMove { uci, .. } => assert_eq!(uci, expected_reply),
            other => panic!("expected BestMove, got {other:?}"),
        }
    }

    assert_eq!(
        log.read(),
        concat!(
            "uci\n",
            "isready\n",
            "setoption name UCI_Chess960 value false\n",
            "setoption name UCI_Elo value 1500\n",
            "setoption name UCI_LimitStrength value true\n",
            "ucinewgame\n",
            "isready\n",
            "setoption name OwnBook value true\n",
            "position startpos\n",
            "go wtime 300000 btime 295000 winc 2000 binc 3000\n",
            "setoption name OwnBook value false\n",
            "position startpos moves e2e4\n",
            "go wtime 300000 btime 295000 winc 2000 binc 3000\n",
        ),
        "the exact capability-aware setting precedes each position and go"
    );
}

#[test]
fn own_book_is_not_sent_when_undeclared_or_declared_with_the_wrong_type() {
    for (tag, flags) in [
        ("undeclared", "--no-own-book"),
        ("wrong-type", "--own-book-spin"),
    ] {
        let log = TempLog::new(tag);
        let mut engine = spawn_mock(&format!("{flags} {}", log.arg()));
        engine.start_new_game(1500).expect("strength limiting is supported");
        assert!(
            engine.own_book_option().is_none(),
            "only a boolean OwnBook declaration is usable"
        );

        for allow_book in [true, false] {
            engine
                .request_move_from_fen_with_cap_and_own_book(
                    None,
                    &[],
                    EngineClockTimes {
                        white_ms: 300_000,
                        black_ms: 295_000,
                        white_increment_ms: 2_000,
                        black_increment_ms: 3_000,
                    },
                    None,
                    allow_book,
                )
                .expect("unsupported OwnBook declarations do not block search");
            assert!(matches!(next_event(&engine), EngineEvent::BestMove { .. }));
        }
        assert!(
            !log.read()
                .lines()
                .any(|line| line.starts_with("setoption name OwnBook ")),
            "{tag}: no undeclared or wrongly typed option command is sent"
        );
    }
}

#[test]
fn request_move_appends_the_elo_scaled_movetime_after_clock_parameters() {
    let log = TempLog::new("go-with-cap");
    let mut engine = spawn_mock(&log.arg());
    engine.start_new_game(1500).expect("strength limiting is supported");
    let cap = adaptive_time_cap(
        TimeControl::Blitz3Plus2,
        Duration::from_secs(180),
        1500,
        1000,
        2000,
    );

    engine
        .request_move_with_cap(
            &["e2e4"],
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 295_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
            Some(cap),
        )
        .expect("capped move request is sent");
    assert!(matches!(next_event(&engine), EngineEvent::BestMove { .. }));

    assert_eq!(
        log.read(),
        concat!(
            "uci\n",
            "isready\n",
            "setoption name UCI_Chess960 value false\n",
            "setoption name UCI_Elo value 1500\n",
            "setoption name UCI_LimitStrength value true\n",
            "ucinewgame\n",
            "isready\n",
            "position startpos moves e2e4\n",
            "go wtime 300000 btime 295000 winc 2000 binc 3000 movetime 3650\n",
        ),
        "movetime reflects the midpoint Elo multiplier and follows clock fields"
    );
}

#[test]
fn disabled_adaptive_cap_preserves_the_exact_clock_managed_go_command() {
    let log = TempLog::new("go-cap-disabled");
    let mut engine = spawn_mock(&log.arg());
    engine.start_new_game(1500).expect("strength limiting is supported");
    let adaptive_engine_time_cap = false;
    let cap = adaptive_engine_time_cap.then(|| {
        adaptive_time_cap(
            TimeControl::Blitz3Plus2,
            Duration::from_secs(180),
            1500,
            1000,
            2000,
        )
    });

    engine
        .request_move_with_cap(
            &[],
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 295_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
            cap,
        )
        .expect("uncapped move request is sent");
    assert!(matches!(next_event(&engine), EngineEvent::BestMove { .. }));

    assert_eq!(
        log.read(),
        concat!(
            "uci\n",
            "isready\n",
            "setoption name UCI_Chess960 value false\n",
            "setoption name UCI_Elo value 1500\n",
            "setoption name UCI_LimitStrength value true\n",
            "ucinewgame\n",
            "isready\n",
            "position startpos\n",
            "go wtime 300000 btime 295000 winc 2000 binc 3000\n",
        ),
        "disabling the policy leaves the legacy go line byte-for-byte unchanged"
    );
}

#[test]
fn request_move_serializes_an_initial_fen_and_mode_aware_history() {
    let log = TempLog::new("fen-position");
    let mut engine = spawn_mock(&log.arg());
    engine.start_new_game(1500).expect("standard mock supports strength limiting");
    let fen = "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1";

    engine
        .request_move_from_fen(
            Some(fen),
            &["b1g1", "e8e7"],
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 295_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
        )
        .expect("FEN position request is sent");
    match next_event(&engine) {
        EngineEvent::BestMove { uci, .. } => assert_eq!(uci, "e2e4"),
        other => panic!("expected the mock's BestMove after the position command, got {other:?}"),
    }

    let received = log.read();
    assert!(
        received.contains(&format!("position fen {fen} moves b1g1 e8e7\n")),
        "Chess960 initial FEN and history are serialized exactly: {received}"
    );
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
        .request_move(
            &[],
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 295_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
        )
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
        .request_move(
            &[],
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 295_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
        )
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
        .request_move(
            &[],
            EngineClockTimes {
                white_ms: 300_000,
                black_ms: 295_000,
                white_increment_ms: 2_000,
                black_increment_ms: 3_000,
            },
        )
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
