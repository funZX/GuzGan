//! End-to-end integration test: the complete non-GUI pipeline against the
//! real mock engine binary. One seeded `config.toml` (engine_command =
//! mock) flows through the exact production seams — the boot load, the
//! engine spawn + handshake, a strength-limited game start via
//! `start_session`, the scripted fool's mate through the session's own
//! turn loop, `finish_game`'s category Glicko-2 update persisted
//! to disk, and the auto-saved PGN file — plus the strength-refusal
//! case with its no-side-effects contract. No network, no window, no
//! an external UCI engine anywhere.
//!
//! Binary-only crate, no lib target (the `tests/engine_mock.rs`
//! pattern): every module under test is compiled straight into this test
//! binary by path. `app::start_session` — the single constructor of the
//! headless game-session seam, deliberately the one pub entry into the
//! start flow — was made `pub` for exactly this headless reuse; the
//! suite below drives the same session functions (`on_player_move` /
//! `on_engine_event` / `on_tick` / `finish_game`) that the GUI shell and
//! `app.rs`'s own in-file tests drive. Nothing about the flow is
//! re-implemented here.
//!
//! Accepted side effect (already documented for `tests/engine_mock.rs`):
//! the in-file unit tests of every included module run a second time in
//! this binary. All of them are hermetic — temp directories, injected
//! paths, the mock binary — so the duplicates cannot fail differently.
//!
//! The `#[allow(dead_code)]` on `app`, `board` and `design` is scoped to
//! THIS binary: the egui shell (`GuiApp`, the per-screen rendering, the
//! pieces accessors it paints with) is fully wired in the real binary
//! target — where `cargo clippy` enforces the wiring — but a headless
//! test binary never opens a window, so the lint would otherwise flag
//! the shell here. The pure modules need no such allow: their in-file
//! tests use every entry point.

#[path = "../src/board.rs"]
#[allow(dead_code)]
mod board;

#[path = "../src/clock.rs"]
mod clock;

#[path = "../src/config.rs"]
mod config;

#[path = "../src/layout.rs"]
mod layout;
#[path = "../src/ui_flow.rs"]
mod ui_flow;
#[path = "../src/ui_widgets.rs"]
mod ui_widgets;
#[path = "../src/engine.rs"]
mod engine;

#[path = "../src/game.rs"]
mod game;

#[path = "../src/design.rs"]
#[allow(dead_code)]
mod design;

#[path = "../src/rodent.rs"]
mod rodent;

#[path = "../src/polyglot.rs"]
#[allow(dead_code)]
mod polyglot;

#[path = "../src/pgn.rs"]
mod pgn;

#[path = "../src/rating.rs"]
mod rating;

#[path = "../src/session_core.rs"]
mod session_core;

#[path = "../src/session_results.rs"]
mod session_results;

#[path = "../src/root_pointer.rs"]
mod root_pointer;

#[path = "../src/sound.rs"]
#[allow(dead_code)]
mod sound;

#[path = "../src/style.rs"]
#[allow(dead_code)]
mod style;

#[path = "../src/app_flow.rs"]
mod app_flow;

#[path = "../src/app.rs"]
#[allow(dead_code)]
mod app;

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shakmaty::{CastlingMode, Color, Square};

use app::{
    boot_load, finish_game, start_session, start_session_with_game_and_cap, BootData, BootPaths,
    Flow, GameSession, Overlay,
    ReviewState, Screen, ToolbarAction,
};
use board::Orientation;
use clock::TimeControl;
use config::{Config, EngineOption};
use engine::{EngineError, UciEngine};
use game::{chess960_from_scharnagl, GameOutcome, GameState, WinReason};
use rating::{Glicko2, RatingCategory, RatingSet};

/// The mock engine binary cargo builds for this package. Cargo sets
/// `CARGO_BIN_EXE_*` for integration-test targets, so the plain `env!`
/// is exact here (the unit tests inside the binary crate need the
/// `option_env!` + sibling fallback instead).
const MOCK_ENGINE: &str = env!("CARGO_BIN_EXE_mock_engine");
/// Generous wait for one engine event (the mock replies instantly, so an
/// expired wait means something is broken, not slow).
const EVENT_WAIT: Duration = Duration::from_secs(10);
/// One frame's worth of clock time fed to the session between moves —
/// the headless stand-in for the GUI's tick loop.
const FRAME: Duration = Duration::from_millis(100);

/// Unique temp directory per test, removed on drop even when an assertion
/// panics — tests stay independent and leave nothing behind (the pattern
/// of the sibling modules).
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("guzgan-e2e-{tag}-{}", std::process::id()));
        fs::create_dir_all(&path).expect("unique test directory is created");
        Self(path)
    }

    /// The injected boot paths pointing inside this directory.
    fn paths(&self) -> BootPaths {
        BootPaths {
            config_file: self.0.join("config.toml"),
            games_dir: self.0.join("games"),
            rating_file: self.0.join("rating_categories.json"),
        }
    }

    /// Seed a `config.toml` whose engine_command runs the mock with the
    /// given CLI flags — the one file a user edits. The Rust debug format
    /// of the command is a valid TOML basic string (a plain absolute
    /// path).
    fn seed_config(&self, extra_args: &str) {
        self.seed_config_with_cap(extra_args, None);
    }

    /// Seed an explicit adaptive cap setting when testing the real GUI
    /// start-path configuration handoff.
    fn seed_config_with_cap(&self, extra_args: &str, adaptive_cap: Option<bool>) {
        let command = if extra_args.is_empty() {
            MOCK_ENGINE.to_owned()
        } else {
            format!("{MOCK_ENGINE} {extra_args}")
        };
        let cap_setting = adaptive_cap
            .map(|enabled| format!("adaptive_engine_time_cap = {enabled}\n"))
            .unwrap_or_default();
        let text = format!(
            "# GuzGan configuration\n\
             engine_command = {command:?}\n\
             player_name = \"Adrian\"\n\
             {cap_setting}\
             \n\
             [[engine_option]]\n\
             name = \"Hash\"\n\
             value = \"128\"\n",
        );
        fs::write(self.0.join("config.toml"), text).expect("the seeded config is written");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The pre-window boot seam against the injected paths — exactly what
/// `main.rs` runs before the window opens.
fn boot(paths: &BootPaths) -> BootData {
    boot_load(paths).expect("the seeded config loads")
}

/// Spawn the engine from the loaded command and options (the exact
/// `prepare_boot` step, handshake and initialization barrier included),
/// then wrap it the way the app holds it.
fn spawn_engine(config: &Config) -> Arc<Mutex<UciEngine>> {
    let engine = UciEngine::spawn_with_options(&config.engine_command, &config.engine_options)
        .expect("the configured mock engine starts and initializes");
    Arc::new(Mutex::new(engine))
}

/// Feed engine events into the session until the engine's reply is in —
/// the turn is back to the player, or the game ended. Bounded, so a
/// broken mock fails the test instead of hanging it.
fn await_engine_reply(session: &mut GameSession) {
    let deadline = Instant::now() + EVENT_WAIT;
    while session.game.turn() != session.player_color && session.outcome.is_none() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "no engine reply within {EVENT_WAIT:?}");
        let event = {
            let engine = session
                .engine
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            engine.events().recv_timeout(remaining)
        };
        match event {
            Ok(event) => {
                session.on_engine_event(event);
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                panic!("the mock engine exited before replying")
            }
        }
    }
}

/// The player completes a board-style move: the same legality query the
/// board widget uses, then the session's move entry point.
fn player_plays(session: &mut GameSession, from: Square, to: Square) {
    let m = session
        .game
        .move_from_to(from, to)
        .unwrap_or_else(|| panic!("no legal move {from:?} -> {to:?}"));
    session.on_player_move(m).expect("the board's move applies");
    match session.request_results.recv_timeout(EVENT_WAIT) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("engine request write failed: {error}"),
        Err(error) => panic!("engine request worker did not finish: {error}"),
    }
}

/// The single PGN the finalizer wrote into the temp games dir, as
/// `(file name, file content)`.
fn sole_pgn(paths: &BootPaths) -> (String, String) {
    let mut found: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(&paths.games_dir).expect("the games dir exists") {
        found.push(entry.expect("readable entry").path());
    }
    assert_eq!(found.len(), 1, "exactly one PGN per finished game");
    let name = found[0]
        .file_name()
        .expect("the PGN has a file name")
        .to_str()
        .expect("the file name is UTF-8")
        .to_owned();
    let text = fs::read_to_string(&found[0]).expect("the PGN is readable");
    (name, text)
}

/// Whether a PGN file name matches the documented
/// `YYYY-MM-DD_HH-MM-SS.pgn` UTC start stamp.
fn is_stamp_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    name.len() == 23
        && name.ends_with(".pgn")
        && bytes[..19].iter().enumerate().all(|(i, &b)| match i {
            4 | 7 | 13 | 16 => b == b'-',
            10 => b == b'_',
            _ => b.is_ascii_digit(),
        })
}

/// Graceful engine shutdown at test end (the engine's own kill+reap on
/// drop is the safety net, same as the app's exit path).
fn quit(engine: &Arc<Mutex<UciEngine>>) {
    engine
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .quit()
        .expect("mock exits cleanly");
}

#[test]
fn a_rated_game_flows_from_config_to_pgn_end_to_end() {
    // Arrange — a first-run-shaped temp directory with a seeded config
    // whose engine is the real mock binary, scripted into Black's mating
    // line and logging its wire traffic.
    let dir = TempDir::new("fools-mate-pipeline");
    let paths = dir.paths();
    let log = dir.0.join("mock.log");
    dir.seed_config(&format!("--moves e7e5,d8h4 --log {}", log.display()));

    // Act — the pre-window boot: config + ratings from disk.
    let BootData { config, ratings } = boot(&paths);
    assert!(
        config.engine_command.starts_with(MOCK_ENGINE),
        "the seeded mock command was loaded verbatim"
    );
    assert_eq!(config.player_name, "Adrian");
    assert_eq!(
        config.engine_options,
        vec![EngineOption { name: "Hash".to_owned(), value: "128".to_owned() }],
        "the config-file option is on its way to the engine"
    );

    // Act — the engine spawn + handshake from the config command.
    let engine = spawn_engine(&config);

    // Act — Start Game: a strength-limited session with a selected max
    // rating far above the mock's declared 3190.
    let mut session = start_session_with_game_and_cap(
        &engine,
        TimeControl::Blitz3Plus2,
        Color::White,
        9999,
        &config.player_name,
        GameState::new(),
        config.adaptive_engine_time_cap,
    )
    .expect("the mock supports strength limiting");

    // Assert — the selection was clamped into the declared bounds before
    // anything was sent, the handshake identity reached the session, and
    // the config option was initialized before the readiness barrier and
    // the game-start variant/strength/ucinewgame sequence.
    assert_eq!(session.max_elo, 3190);
    assert_eq!(session.elo_bounds, (1320, 3190));
    assert!(session.adaptive_engine_time_cap);
    assert_eq!(session.engine_name, "MockGuzganEngine");
    let wire = fs::read_to_string(&log).unwrap_or_default();
    let lines: Vec<&str> = wire.lines().collect();
    assert_eq!(
        lines,
        [
            "uci",
            "setoption name Hash value 128",
            "isready",
            "setoption name UCI_Chess960 value false",
            "setoption name UCI_Elo value 3190",
            "setoption name UCI_LimitStrength value true",
            "ucinewgame",
            "isready",
        ]
    );
    assert!(
        !wire.contains("9999"),
        "the unclamped selection must never reach the engine"
    );

    // Act — the scripted fool's mate under the session's own turn loop,
    // frames and all: player f2f3, mock e7e5, player g2g4, mock d8h4#.
    player_plays(&mut session, Square::F2, Square::F3);
    session.on_tick(FRAME);
    await_engine_reply(&mut session);
    player_plays(&mut session, Square::G2, Square::G4);
    session.on_tick(FRAME);
    await_engine_reply(&mut session);

    // Assert — Black wins by checkmate; the histories carry the four
    // plies in both notations; the clocks flowed through the same loop.
    // Both sides completed two moves, so each holds base + two Fischer
    // increments minus charged time: the player was never on the active
    // side at the tick points (exactly base + two increments), the
    // engine additionally paid its measured thinking time.
    assert_eq!(
        session.outcome,
        Some(GameOutcome::Win { winner: Color::Black, reason: WinReason::Mate }),
    );
    let san: Vec<&str> = session.game.san_history().iter().map(String::as_str).collect();
    assert_eq!(san, ["f3", "e5", "g4", "Qh4#"]);
    let (base, inc) = (
        TimeControl::Blitz3Plus2.initial_time(),
        TimeControl::Blitz3Plus2.increment(),
    );
    assert_eq!(session.clock.remaining(Color::White), base + inc + inc);
    assert!(
        session.clock.remaining(Color::Black) < base + inc + inc,
        "the engine's measured thinking time must be charged to its clock"
    );
    // The engine was asked to move from the current position line with
    // the 3+2 increment on both sides of the go command.
    let wire = fs::read_to_string(&log).unwrap_or_default();
    assert!(wire.contains("position startpos moves f2f3"));
    assert!(wire.contains("position startpos moves f2f3 e7e5 g2g4"));
    assert!(wire.contains("go wtime "));
    assert!(wire.contains(" winc 2000 binc 2000"));
    assert!(
        wire.lines()
            .filter(|line| line.starts_with("go "))
            .all(|line| line.ends_with("movetime 4900")),
        "Black's engine replies use the 3+2 Elo-scaled cap"
    );

    // Act — finalize exactly like the app does at game end.
    let mut ratings = ratings;
    let report = finish_game(session, &mut ratings, &paths);

    // Assert — the loss was rated for the played control only and
    // persisted, with no persistence complaints.
    assert_eq!(report.tc, TimeControl::Blitz3Plus2);
    assert_eq!(report.player_color, Color::White);
    assert_eq!(
        report.outcome,
        GameOutcome::Win { winner: Color::Black, reason: WinReason::Mate },
    );
    assert!(report.rating_after.rating < report.rating_before.rating);
    assert!(report.persistence_note.is_none());
    let persisted =
        RatingSet::load_from(&paths.rating_file).expect("the rating file is written");
    assert_eq!(persisted, ratings);
    let played = persisted.get_category_or_default(RatingCategory::StandardBlitz);
    assert!(played.rating < 1500.0, "a lost game lowers the rating");
    // A fully expected loss — provisional 1500 against an engine limited
    // to the clamped 3190 — carries almost no Glicko-2 information, so
    // the raw deviation inches past the ceiling and the lichess-style
    // clamp pins it back at exactly 500.
    assert_eq!(played.deviation, 500.0);
    for category in [
        RatingCategory::StandardRapid,
        RatingCategory::Chess960Blitz,
        RatingCategory::Chess960Rapid,
    ] {
        assert_eq!(
            persisted.get_category_or_default(category),
            Glicko2::default(),
            "{category:?} stays untouched"
        );
    }
    let rating_text = fs::read_to_string(&paths.rating_file).unwrap_or_default();
    for key in [
        "standard_blitz",
        "standard_rapid",
        "chess960_blitz",
        "chess960_rapid",
    ] {
        assert!(rating_text.contains(&format!("\"{key}\"")), "{key} is persisted");
    }
    assert!(!rating_text.contains("\"180+2\""));
    assert!(!rating_text.contains("\"300+3\""));
    assert!(!rating_text.contains("\"600+5\""));

    // Assert — the auto-saved PGN: stamped file name, the documented
    // header set and the wrapped SAN movetext ending in the result.
    let (name, pgn) = sole_pgn(&paths);
    assert!(is_stamp_name(&name), "stamped file name, got {name:?}");
    assert!(pgn.contains("[White \"Adrian\"]\n"));
    assert!(pgn.contains("[Black \"MockGuzganEngine\"]\n"));
    assert!(pgn.contains("[Result \"0-1\"]\n"));
    assert!(pgn.contains("[TimeControl \"180+2\"]\n"));
    assert!(pgn.contains("[WhiteElo \"1500\"]\n"));
    assert!(pgn.contains("[BlackElo \"3190\"]\n"));
    assert!(pgn.contains("[Termination \"normal\"]\n"));
    assert!(pgn.contains("[GuzGanTC \"3+2\"]\n"));
    assert!(pgn.contains("[GuzGanAdaptiveCapEnabled \"true\"]\n"));
    assert!(pgn.contains("[GuzGanAdaptiveCapPolicy \"elo-scaled-v1\"]\n"));
    assert!(pgn.contains(
        "[GuzGanAdaptiveCapScale \"0.5 + 0.5 * clamp((selected_uci_elo - min_elo) / (max_elo - min_elo), 0, 1); equal bounds = 1.0\"]\n"
    ));
    assert!(pgn.contains("[GuzGanAdaptiveCapElo \"selected=3190;min=1320;max=3190\"]\n"));
    assert!(pgn.contains(
        "[GuzGanAdaptiveCapCeilings \"3+2=5s;5+3=8s;10+5=12s;15+10=15s\"]\n"
    ));
    assert!(pgn.contains("[GuzGanAdaptiveCapBudget \"min(control ceiling, (remaining time + 20 increments) / 30, remaining time - reserve); reserve up to 500ms, scaled down at low clocks\"]\n"));
    assert!(pgn.contains("[GuzGanAdaptiveCapHeadroom \"min(100ms, max(1ms, 10% of pre-margin cap)); zero cap stays zero\"]\n"));
    assert!(pgn.contains("[GuzGanRatingNote \"completed games remain rated by user choice; adaptive-cap games may have practical engine strength below displayed UCI_Elo\"]\n"));
    assert_eq!(pgn.lines().count(), 23, "21 headers, blank line, movetext");
    let movetext = pgn.split("\n\n").nth(1).expect("the movetext section exists");
    for line in movetext.trim_end().split('\n') {
        assert!(line.len() <= 80, "movetext stays within 80 columns: {line:?}");
    }
    assert_eq!(movetext, "1. f3 e5 2. g4 Qh4# 0-1\n");

    quit(&engine);
}

#[test]
fn disabled_config_keeps_uncapped_go_and_measured_clock_settlement() {
    let dir = TempDir::new("cap-disabled-clock-settlement");
    let paths = dir.paths();
    let log = dir.0.join("mock.log");
    dir.seed_config_with_cap(
        &format!("--moves e7e5 --log {}", log.display()),
        Some(false),
    );
    let BootData { config, .. } = boot(&paths);
    assert!(!config.adaptive_engine_time_cap);

    let engine = spawn_engine(&config);
    let mut session = start_session_with_game_and_cap(
        &engine,
        TimeControl::Blitz3Plus2,
        Color::White,
        1500,
        &config.player_name,
        GameState::new(),
        config.adaptive_engine_time_cap,
    )
    .expect("mock supports strength limiting");
    assert!(!session.adaptive_engine_time_cap);

    player_plays(&mut session, Square::E2, Square::E4);
    session.on_tick(Duration::from_millis(100));
    let applied = session.on_engine_event(engine::EngineEvent::BestMove {
        uci: "e7e5".to_owned(),
        elapsed: Duration::from_millis(250),
    });
    assert!(applied);
    assert_eq!(
        session.clock.remaining(Color::Black),
        TimeControl::Blitz3Plus2.initial_time() - Duration::from_millis(250)
            + TimeControl::Blitz3Plus2.increment(),
        "measured go-to-bestmove time settles only the un-ticked remainder before increment"
    );
    assert_eq!(
        session.clock.remaining(Color::White),
        TimeControl::Blitz3Plus2.initial_time() + TimeControl::Blitz3Plus2.increment(),
        "the player's Fischer increment remains unchanged"
    );

    let deadline = Instant::now() + EVENT_WAIT;
    let wire = loop {
        let wire = fs::read_to_string(&log).expect("mock logged its commands");
        if wire.lines().any(|line| line.starts_with("go ")) {
            break wire;
        }
        assert!(
            Instant::now() < deadline,
            "mock did not log the UCI go command within {EVENT_WAIT:?}: {wire}"
        );
        std::thread::sleep(Duration::from_millis(1));
    };
    let go_commands: Vec<&str> = wire.lines().filter(|line| line.starts_with("go ")).collect();
    assert_eq!(go_commands.len(), 1);
    assert!(
        !go_commands[0].contains("movetime"),
        "disabled configuration preserves the original uncapped command"
    );
    session.resign();
    let report = finish_game(session, &mut RatingSet::default(), &paths);
    assert_eq!(report.rating_category, RatingCategory::StandardBlitz);
    let (_, pgn) = sole_pgn(&paths);
    assert!(pgn.contains("[Result \"0-1\"]\n"));
    assert!(pgn.contains("[Termination \"resignation\"]\n"));
    assert!(pgn.contains("[GuzGanTC \"3+2\"]\n"));
    assert!(pgn.contains("[GuzGanAdaptiveCapEnabled \"false\"]\n"));
    assert!(pgn.contains("[GuzGanAdaptiveCapPolicy \"elo-scaled-v1\"]\n"));
    assert!(pgn.contains(
        "[GuzGanAdaptiveCapScale \"0.5 + 0.5 * clamp((selected_uci_elo - min_elo) / (max_elo - min_elo), 0, 1); equal bounds = 1.0\"]\n"
    ));
    assert!(pgn.contains("[GuzGanAdaptiveCapElo \"selected=1500;min=1320;max=3190\"]\n"));
    assert!(pgn.contains("[GuzGanAdaptiveCapCeilings \"3+2=5s;5+3=8s;10+5=12s;15+10=15s\"]\n"));
    assert!(pgn.contains("[GuzGanAdaptiveCapBudget \"min(control ceiling, (remaining time + 20 increments) / 30, remaining time - reserve); reserve up to 500ms, scaled down at low clocks\"]\n"));
    assert!(pgn.contains("[GuzGanAdaptiveCapHeadroom \"min(100ms, max(1ms, 10% of pre-margin cap)); zero cap stays zero\"]\n"));
    assert!(pgn.contains("[GuzGanRatingNote \"completed games remain rated by user choice; adaptive-cap games may have practical engine strength below displayed UCI_Elo\"]\n"));
    quit(&engine);
}

#[test]
fn adaptive_cap_uses_black_clock_for_a_black_engine_opening() {
    let dir = TempDir::new("black-engine-opening-cap");
    let log = dir.0.join("mock.log");
    let engine = Arc::new(Mutex::new(
        UciEngine::spawn(&format!(
            "{MOCK_ENGINE} --moves e7e5 --log {}",
            log.display()
        ))
        .expect("mock engine starts"),
    ));
    let black_to_move = GameState::from_fen(
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR b KQkq - 0 1",
        CastlingMode::Standard,
    )
    .expect("black-to-move test position parses");

    let session = start_session_with_game_and_cap(
        &engine,
        TimeControl::Blitz3Plus2,
        Color::White,
        3190,
        "Adrian",
        black_to_move,
        true,
    )
    .expect("mock supports strength limiting");
    assert_eq!(session.elo_bounds, (1320, 3190));
    assert_eq!(session.max_elo, 3190);
    session
        .request_results
        .recv_timeout(EVENT_WAIT)
        .expect("opening request write completes")
        .expect("opening request reaches the mock");
    let response = engine
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .events()
        .recv_timeout(EVENT_WAIT)
        .expect("mock receives and answers the opening request");
    assert!(matches!(response, engine::EngineEvent::BestMove { .. }));

    let wire = fs::read_to_string(&log).expect("mock logged its commands");
    assert!(
        wire.lines().any(|line| {
            line == "go wtime 180000 btime 180000 winc 2000 binc 2000 movetime 4900"
        }),
        "a Black engine opening receives its adaptive movetime alongside both clocks"
    );
    quit(&engine);
}

#[test]
fn an_engine_without_strength_limiting_is_refused_without_side_effects() {
    // Arrange — the seeded config runs the mock with the strength
    // declarations omitted, and logs its wire traffic.
    let dir = TempDir::new("refusal");
    let paths = dir.paths();
    let log = dir.0.join("mock.log");
    dir.seed_config(&format!("--no-limit-strength --log {}", log.display()));

    let BootData { config, ratings } = boot(&paths);
    let engine = spawn_engine(&config);

    // Act — Start Game against the strength-less engine.
    let refusal = start_session(
        &engine,
        TimeControl::Blitz5Plus3,
        Color::White,
        1500,
        &config.player_name,
    );

    // Assert — a typed refusal naming both required options, and the
    // fail-fast contract: the initialized engine receives no game-start
    // commands when it cannot honor strength limiting.
    let error = refusal.err().expect("refusal, not a game");
    assert!(matches!(error, EngineError::StrengthLimitingUnsupported(_)));
    let message = error.to_string();
    assert!(message.contains("does not support strength limiting"));
    assert!(message.contains("UCI_LimitStrength"));
    assert!(message.contains("UCI_Elo"));
    let wire = fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(
        wire,
        "uci\nsetoption name Hash value 128\nisready\n",
        "no game-start command may reach a refusing engine"
    );

    // No rating or PGN side effects anywhere.
    assert_eq!(ratings, RatingSet::default(), "no rating may change");
    assert!(!paths.rating_file.exists(), "no rating file may appear");
    assert!(!paths.games_dir.exists(), "no games dir may appear");

    quit(&engine);
}

#[test]
fn selected_clock_controls_drive_the_clock_search_and_standard_pgn() {
    let presets = [
        (TimeControl::Blitz3Plus2, 180, 2),
        (TimeControl::Blitz5Plus3, 300, 3),
        (TimeControl::Rapid10Plus5, 600, 5),
        (TimeControl::Rapid15Plus10, 900, 10),
    ];

    for (time_control, base_secs, increment_secs) in presets {
        let dir = TempDir::new(&format!("clock-{}", time_control.label()));
        let paths = dir.paths();
        let log = dir.0.join("mock.log");
        let command = format!("{MOCK_ENGINE} --moves e7e5 --log {}", log.display());
        let engine = Arc::new(Mutex::new(
            UciEngine::spawn(&command).expect("mock engine starts"),
        ));
        let mut session = start_session(
            &engine,
            time_control,
            Color::White,
            1500,
            "Adrian",
        )
        .expect("mock supports strength limiting");

        assert_eq!(
            session.clock.remaining(Color::White),
            Duration::from_secs(base_secs),
            "{} starts with the selected base time",
            time_control.label()
        );
        assert_eq!(
            session.clock.remaining(Color::Black),
            Duration::from_secs(base_secs),
            "{} starts with the selected base time",
            time_control.label()
        );

        player_plays(&mut session, Square::E2, Square::E4);
        assert_eq!(
            session.clock.remaining(Color::White),
            Duration::from_secs(base_secs + increment_secs),
            "{} adds its selected Fischer increment",
            time_control.label()
        );
        assert_eq!(
            session.clock.remaining(Color::Black),
            Duration::from_secs(base_secs),
            "{} leaves the opponent at base time",
            time_control.label()
        );

        // The request worker only confirms that `go` was written; wait
        // for the mock's reply so its asynchronously written log is stable.
        await_engine_reply(&mut session);

        let wire = fs::read_to_string(&log).expect("mock logged its commands");
        let increment_ms = increment_secs * 1_000;
        let expected_go = format!(
            "go wtime {} btime {} winc {increment_ms} binc {increment_ms}",
            (base_secs + increment_secs) * 1_000,
            base_secs * 1_000,
        );
        let go_commands: Vec<&str> = wire
            .lines()
            .filter(|line| line.starts_with("go "))
            .collect();
        assert_eq!(
            go_commands,
            [expected_go.as_str()],
            "{} sends the exact selected white/black times and increments to engine search",
            time_control.label()
        );

        let report = finish_game(session, &mut RatingSet::default(), &paths);
        assert_eq!(report.tc, time_control);
        let (_, pgn) = sole_pgn(&paths);
        assert!(
            pgn.contains(&format!(
                "[TimeControl \"{}\"]\n",
                time_control.pgn_time_control()
            )),
            "{} is retained in standard-game PGN metadata",
            time_control.label()
        );
        assert!(
            pgn.contains(&format!("[GuzGanTC \"{}\"]\n", time_control.label())),
            "{} label is retained in standard-game PGN metadata",
            time_control.label()
        );
        assert!(!pgn.contains("[Variant \"Chess960\"]\n"));
        quit(&engine);
    }
}

#[test]
fn selected_chess960_castling_start_survives_takeback_replay_and_pgn_save() {
    // Arrange — a Chess960 position with a legal king-side castle, a
    // deterministic black reply script, and the selected Rapid control.
    let dir = TempDir::new("chess960-takeback-review-pgn");
    let paths = dir.paths();
    let log = dir.0.join("mock.log");
    let engine = Arc::new(Mutex::new(
        UciEngine::spawn(&format!(
            "{MOCK_ENGINE} --moves e8e7,e8e7 --log {}",
            log.display()
        ))
        .expect("mock engine starts"),
    ));
    let selected_start = GameState::from_fen(
        "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1",
        CastlingMode::Chess960,
    )
    .expect("selected Chess960 start parses");
    let initial_fen = selected_start.initial_fen();
    let mut session = start_session_with_game_and_cap(
        &engine,
        TimeControl::Rapid15Plus10,
        Color::White,
        1500,
        "Adrian",
        selected_start,
        false,
    )
    .expect("mock supports Chess960 and strength limiting");
    assert_eq!(session.game.castling_mode(), CastlingMode::Chess960);

    // Act — play Chess960 castling and the engine reply, take back both
    // plies, then replay them from the retained selected initial position.
    player_plays(&mut session, Square::B1, Square::G1);
    await_engine_reply(&mut session);
    assert_eq!(session.game.uci_history(), ["b1g1", "e8e7"]);
    assert_eq!(session.game.san_history(), ["O-O", "Ke7"]);

    session.take_back();
    assert!(session.game.uci_history().is_empty());
    assert_eq!(session.game.initial_fen(), initial_fen);
    assert_eq!(session.game.castling_mode(), CastlingMode::Chess960);

    player_plays(&mut session, Square::B1, Square::G1);
    await_engine_reply(&mut session);
    assert_eq!(session.game.uci_history(), ["b1g1", "e8e7"]);
    assert_eq!(session.game.position_at_ply(0).expect("start ply exists").0, *session.game.initial_position());
    assert!(session.game.position_at_ply(3).is_none(), "review cannot advance past history");

    // Assert — the Chess960 UCI option precedes ucinewgame, the castle is
    // replayed in king-to-rook UCI, and save preserves variant/time metadata.
    let wire = fs::read_to_string(&log).expect("mock logged its UCI traffic");
    let enabled = wire
        .find("setoption name UCI_Chess960 value true")
        .expect("Chess960 mode is enabled");
    let new_game = wire.find("ucinewgame").expect("new game was requested");
    assert!(enabled < new_game, "variant option precedes ucinewgame");
    assert!(wire.contains(&format!("position fen {initial_fen} moves b1g1")));

    session.resign();
    let report = finish_game(session, &mut RatingSet::default(), &paths);
    assert_eq!(report.tc, TimeControl::Rapid15Plus10);
    assert_eq!(report.rating_category, RatingCategory::Chess960Rapid);
    let (_, pgn) = sole_pgn(&paths);
    assert!(pgn.contains("[Variant \"Chess960\"]\n"));
    assert!(pgn.contains("[SetUp \"1\"]\n"));
    assert!(pgn.contains(&format!("[FEN \"{initial_fen}\"]\n")));
    assert!(pgn.contains("[TimeControl \"900+10\"]\n"));
    assert!(pgn.contains("[GuzGanTC \"15+10\"]\n"));
    assert!(pgn.contains("1. O-O Ke7 0-1\n"));
    quit(&engine);
}

#[test]
fn completed_results_are_isolated_across_all_four_variant_speed_categories() {
    // Arrange — all variant/speed combinations with their expected category.
    let cases = [
        (false, TimeControl::Blitz3Plus2, RatingCategory::StandardBlitz),
        (false, TimeControl::Rapid10Plus5, RatingCategory::StandardRapid),
        (true, TimeControl::Blitz5Plus3, RatingCategory::Chess960Blitz),
        (true, TimeControl::Rapid15Plus10, RatingCategory::Chess960Rapid),
    ];
    let mut ratings = RatingSet::default();

    // Act + Assert — each completed loss updates only its routed category,
    // persists the selected clock metadata, and leaves its three peers intact.
    for (is_chess960, tc, expected_category) in cases {
        let dir = TempDir::new(&format!("rating-route-{}-{}", is_chess960, tc.label()));
        let paths = dir.paths();
        let engine = Arc::new(Mutex::new(
            UciEngine::spawn(MOCK_ENGINE).expect("mock engine starts"),
        ));
        let game = if is_chess960 {
            GameState::from_position(
                chess960_from_scharnagl(518).expect("Scharnagl 518 is valid"),
                CastlingMode::Chess960,
            )
        } else {
            GameState::new()
        };
        let session = start_session_with_game_and_cap(
            &engine,
            tc,
            Color::White,
            1500,
            "Adrian",
            game,
            false,
        )
        .expect("mock supports the selected mode");
        let before = ratings.clone();
        let mut completed = session;
        completed.resign();
        let report = finish_game(completed, &mut ratings, &paths);

        assert_eq!(report.rating_category, expected_category);
        assert_ne!(
            ratings.get_category_or_default(expected_category),
            before.get_category_or_default(expected_category),
            "{expected_category:?} receives the result"
        );
        for category in RatingCategory::ALL {
            if category != expected_category {
                assert_eq!(
                    ratings.get_category_or_default(category),
                    before.get_category_or_default(category),
                    "{category:?} stays unchanged while routing {expected_category:?}"
                );
            }
        }
        let (_, pgn) = sole_pgn(&paths);
        assert!(pgn.contains(&format!(
            "[TimeControl \"{}\"]\n",
            tc.pgn_time_control()
        )));
        assert!(pgn.contains(&format!("[GuzGanTC \"{}\"]\n", tc.label())));
        assert_eq!(
            pgn.contains("[Variant \"Chess960\"]\n"),
            is_chess960,
            "PGN variant matches the selected start"
        );
        quit(&engine);
    }
}

#[test]
fn new_game_actions_from_review_show_the_selected_start_before_setup() {
    // Arrange — start in Review with an existing position and the usual
    // setup selections, mirroring the state below the result popup.
    let mut flow = Flow::new((1320, 3190));
    flow.screen = Screen::Review(Box::new(ReviewState {
        game: GameState::new(),
        view_ply: 0,
        orientation: Orientation::White,
    }));
    flow.overlay = Overlay::None;

    // Act — Standard selection from Review.
    flow.select_standard_start();

    // Assert — Review is replaced by the standard Start preview and setup.
    assert!(matches!(flow.screen, Screen::Start));
    assert!(matches!(flow.overlay, Overlay::Setup));
    assert_eq!(flow.selected_start.castling_mode(), CastlingMode::Standard);

    // Act — select Chess960 from a subsequent Review state.
    flow.screen = Screen::Review(Box::new(ReviewState {
        game: GameState::new(),
        view_ply: 0,
        orientation: Orientation::White,
    }));
    flow.select_chess960_start();

    // Assert — each action leaves Review, opens the same setup, and selects
    // a Chess960 start; both toolbar actions remain offered from Review.
    assert!(matches!(flow.screen, Screen::Start));
    assert!(matches!(flow.overlay, Overlay::Setup));
    assert_eq!(flow.selected_start.castling_mode(), CastlingMode::Chess960);
    assert!(matches!(
        app::toolbar_offers(
            &Screen::Review(Box::new(ReviewState {
                game: GameState::new(),
                view_ply: 0,
                orientation: Orientation::White,
            })),
            true,
        ),
        [ToolbarAction::NewGame, ToolbarAction::NewGameChess960, ..]
    ));
    assert!(app::action_available(
        ToolbarAction::NewGame,
        &Screen::Review(Box::new(ReviewState {
            game: GameState::new(),
            view_ply: 0,
            orientation: Orientation::White,
        }))
    ));
    assert!(app::action_available(
        ToolbarAction::NewGameChess960,
        &Screen::Review(Box::new(ReviewState {
            game: GameState::new(),
            view_ply: 0,
            orientation: Orientation::White,
        }))
    ));
}
