//! Headless Polyglot-book/session integration tests. The session and app
//! modules are compiled from the production sources; book entries are built
//! as synthetic in-memory records, while UCI fallback uses the real mock
//! engine binary.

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
#[path = "../src/pgn.rs"]
mod pgn;
#[path = "../src/polyglot.rs"]
mod polyglot;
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

#[cfg(test)]
mod opening_book_integration_tests {
        use std::fs;
        use std::path::PathBuf;
        use std::process;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::{Arc, Mutex};
        use std::thread;
        use std::time::{Duration, Instant};

        use shakmaty::{CastlingMode, Color, Square};

        use crate::app::{
            GameSession, GameStartOptions, start_session_with_game_and_cap,
            start_session_with_game_and_cap_and_book_for_test,
        };
        use crate::clock::TimeControl;
        use crate::engine::{EngineEvent, UciEngine};
        use crate::game::GameState;
        use crate::polyglot::{position_hash, PolyglotBook};

        const MOCK_ENGINE: &str = env!("CARGO_BIN_EXE_mock_engine");
        const EVENT_WAIT: Duration = Duration::from_secs(10);

        static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

        /// Isolated temporary paths, following the sibling mock-game test.
        struct TempDir(PathBuf);

        impl TempDir {
            fn new(tag: &str) -> Self {
                let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "guzgan-book-e2e-{tag}-{}-{id}",
                    process::id()
                ));
                fs::create_dir_all(&path).expect("temporary test directory is created");
                Self(path)
            }
        }

        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[derive(Clone, Copy)]
        struct Entry {
            history: &'static [&'static str],
            from: Square,
            to: Square,
            weight: u16,
        }

        /// Build sorted Polyglot bytes from legal positions, without writing
        /// or loading any opening-book file.
        fn synthetic_book(entries: &[Entry]) -> Arc<PolyglotBook> {
            let mut records = Vec::new();
            for entry in entries {
                let mut game = GameState::new();
                for uci in entry.history {
                    game.apply_uci(uci)
                        .unwrap_or_else(|error| panic!("valid book prefix {uci}: {error}"));
                }
                let move_code = ((entry.from as u16) << 6) | entry.to as u16;
                records.push((position_hash(game.position()), move_code, entry.weight));
            }
            records.sort_by_key(|record| record.0);

            let mut bytes = Vec::with_capacity(records.len() * 16);
            for (key, move_code, weight) in records {
                bytes.extend_from_slice(&key.to_be_bytes());
                bytes.extend_from_slice(&move_code.to_be_bytes());
                bytes.extend_from_slice(&weight.to_be_bytes());
                bytes.extend_from_slice(&0_u32.to_be_bytes());
            }
            Arc::new(PolyglotBook::from_bytes(&bytes).expect("synthetic records are valid"))
        }

        fn spawn_mock(args: &str) -> Arc<Mutex<UciEngine>> {
            let command = if args.is_empty() {
                MOCK_ENGINE.to_owned()
            } else {
                format!("{MOCK_ENGINE} {args}")
            };
            Arc::new(Mutex::new(
                UciEngine::spawn(&command).expect("mock engine starts and initializes"),
            ))
        }

        fn wait_for_book_move(session: &mut GameSession) {
            let deadline = Instant::now() + EVENT_WAIT;
            loop {
                if session.on_tick(Duration::ZERO) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "synthetic book move was not applied within {EVENT_WAIT:?}"
                );
                thread::yield_now();
            }
        }

        fn play_player_move(session: &mut GameSession, from: Square, to: Square) {
            let mv = session
                .game
                .move_from_to(from, to)
                .unwrap_or_else(|| panic!("expected legal move {from:?} -> {to:?}"));
            session
                .on_player_move(mv)
                .expect("player move applies through the session");
        }

        fn wait_for_request_write(session: &GameSession) {
            session
                .request_results
                .recv_timeout(EVENT_WAIT)
                .expect("engine request worker completes")
                .expect("engine request is written successfully");
        }

        fn apply_next_uci_reply(
            session: &mut GameSession,
            engine: &Arc<Mutex<UciEngine>>,
        ) -> String {
            let deadline = Instant::now() + EVENT_WAIT;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                assert!(!remaining.is_zero(), "mock did not reply within {EVENT_WAIT:?}");
                let event = engine
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .events()
                    .recv_timeout(remaining)
                    .expect("mock sends an engine event");
                match event {
                    EngineEvent::BestMove { uci, elapsed } => {
                        assert!(
                            session.on_engine_event(EngineEvent::BestMove {
                                uci: uci.clone(),
                                elapsed,
                            }),
                            "valid UCI move applies through the normal session transition"
                        );
                        return uci;
                    }
                    EngineEvent::Score { .. } => {
                        assert!(!session.on_engine_event(event));
                    }
                    other => panic!("unexpected mock event: {other:?}"),
                }
            }
        }

        fn quit(engine: &Arc<Mutex<UciEngine>>) {
            engine
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .quit()
                .expect("mock exits cleanly");
        }

        fn start_session_with_book(
            engine: &Arc<Mutex<UciEngine>>,
            player_color: Color,
            game: GameState,
            book: Option<Arc<PolyglotBook>>,
        ) -> GameSession {
            start_session_with_game_and_cap_and_book_for_test(
                engine,
                GameStartOptions {
                    tc: TimeControl::Blitz3Plus2,
                    player_color,
                    max_elo: 1320,
                    selected_glicko: 1320,
                    player_name: "Book Test".to_owned(),
                    adaptive_engine_time_cap: false,
                },
                game,
                book,
            )
            .expect("mock supports strength-limited session startup")
        }

        #[test]
        fn engine_opening_book_move_uses_session_clock_and_move_sound_indication() {
            // Arrange — a synthetic e2e4 entry at the standard starting
            // position; Black is the player, so White's opening turn is
            // engine-side.
            let book = synthetic_book(&[Entry {
                history: &[],
                from: Square::E2,
                to: Square::E4,
                weight: 1,
            }]);
            let engine = spawn_mock("");
            let mut session =
                start_session_with_book(&engine, Color::Black, GameState::new(), Some(book));
            let base = TimeControl::Blitz3Plus2.initial_time();
            let increment = TimeControl::Blitz3Plus2.increment();

            // Act — the app's non-painting tick drains the asynchronous
            // book channel, returning the same applied-move signal that
            // GuiApp::logic uses to trigger its move sound.
            wait_for_book_move(&mut session);

            // Assert — the book reply is an ordinary game ply, starts the
            // clock only after that first legal move, and earns increment.
            assert_eq!(session.game.uci_history(), ["e2e4"]);
            assert_eq!(session.game.turn(), Color::Black);
            assert_eq!(session.clock.active(), Color::Black);
            assert_eq!(session.clock.remaining(Color::White), base + increment);
            assert_eq!(session.clock.remaining(Color::Black), base);
            quit(&engine);
        }

        #[test]
        fn exhausted_book_hands_the_updated_position_to_uci() {
            // Arrange — only the position after White's e4 has a book
            // reply. The mock is scripted to continue the next engine turn.
            let book = synthetic_book(&[Entry {
                history: &["e2e4"],
                from: Square::E7,
                to: Square::E5,
                weight: 5,
            }]);
            let dir = TempDir::new("exhaustion");
            let log = dir.0.join("mock.log");
            let engine = spawn_mock(&format!("--moves b8c6 --log {}", log.display()));
            let mut session =
                start_session_with_book(&engine, Color::White, GameState::new(), Some(book));

            // Act — White plays, Black uses the book, then White plays
            // again and the exhausted book yields the turn to UCI.
            play_player_move(&mut session, Square::E2, Square::E4);
            wait_for_book_move(&mut session);
            assert_eq!(session.game.uci_history(), ["e2e4", "e7e5"]);
            assert_eq!(
                session.clock.remaining(Color::Black),
                TimeControl::Blitz3Plus2.initial_time()
                    + TimeControl::Blitz3Plus2.increment(),
                "the book move settles like an engine move and earns Fischer increment"
            );
            play_player_move(&mut session, Square::G1, Square::F3);
            wait_for_request_write(&session);
            let reply = apply_next_uci_reply(&mut session, &engine);

            // Assert — the UCI reply is applied normally and its search
            // receives the full updated history, clocks, and increments.
            assert_eq!(reply, "b8c6");
            assert_eq!(session.game.uci_history(), ["e2e4", "e7e5", "g1f3", "b8c6"]);
            let wire = fs::read_to_string(&log).expect("mock command log is readable");
            assert!(wire.contains("position startpos moves e2e4 e7e5 g1f3\n"));
            let own_book = wire
                .find("setoption name OwnBook value true\n")
                .expect("internal engine book remains enabled below the cap");
            let position = wire
                .find("position startpos moves e2e4 e7e5 g1f3")
                .expect("fallback position is recorded");
            assert!(own_book < position, "OwnBook is set before position/go");
            assert!(wire.lines().any(|line| {
                line.starts_with("go wtime ")
                    && line.contains(" winc 2000 binc 2000")
            }));
            quit(&engine);
        }

        #[test]
        fn ply_depth_cap_hands_off_to_uci_even_with_a_matching_entry() {
            // Arrange — the minimum Elo maps to a four-ply cap. A legal
            // synthetic book entry remains at ply 4, so the test
            // distinguishes cap handoff from book exhaustion.
            let book = synthetic_book(&[
                Entry {
                    history: &[],
                    from: Square::E2,
                    to: Square::E4,
                    weight: 1,
                },
                Entry {
                    history: &["e2e4", "e7e5"],
                    from: Square::G1,
                    to: Square::F3,
                    weight: 1,
                },
                Entry {
                    history: &["e2e4", "e7e5", "g1f3", "b8c6"],
                    from: Square::F1,
                    to: Square::C4,
                    weight: 1,
                },
                Entry {
                    history: &["e2e4", "e7e5", "g1f3", "b8c6", "d2d3", "d7d6"],
                    from: Square::B1,
                    to: Square::C3,
                    weight: 1,
                },
            ]);
            let dir = TempDir::new("depth-cap");
            let log = dir.0.join("mock.log");
            let engine = spawn_mock(&format!("--moves d2d3,c1g5 --log {}", log.display()));
            let mut session =
                start_session_with_book(&engine, Color::Black, GameState::new(), Some(book));

            // Act — after two book engine moves and Black's reply, White is
            // to move at the four-ply boundary. A second matching candidate
            // sits beyond the cap at ply 6.
            wait_for_book_move(&mut session);
            play_player_move(&mut session, Square::E7, Square::E5);
            wait_for_book_move(&mut session);
            play_player_move(&mut session, Square::B8, Square::C6);
            wait_for_request_write(&session);
            let reply = apply_next_uci_reply(&mut session, &engine);

            // Assert — the UCI move wins over the boundary book candidate,
            // and its request carries all four preceding plies.
            assert_eq!(reply, "d2d3");
            assert_eq!(
                session.game.uci_history(),
                ["e2e4", "e7e5", "g1f3", "b8c6", "d2d3"]
            );
            play_player_move(&mut session, Square::D7, Square::D6);
            wait_for_request_write(&session);
            let beyond_cap_reply = apply_next_uci_reply(&mut session, &engine);
            assert_eq!(beyond_cap_reply, "c1g5");
            assert_eq!(
                session.game.uci_history(),
                ["e2e4", "e7e5", "g1f3", "b8c6", "d2d3", "d7d6", "c1g5"]
            );
            let wire = fs::read_to_string(&log).expect("mock command log is readable");
            assert!(wire.contains("position startpos moves e2e4 e7e5 g1f3 b8c6\n"));
            assert!(wire.contains(
                "position startpos moves e2e4 e7e5 g1f3 b8c6 d2d3 d7d6\n"
            ));
            assert_eq!(
                wire.lines()
                    .filter(|line| *line == "setoption name OwnBook value false")
                    .count(),
                2,
                "engine-internal book is disabled at the cap and remains disabled afterward"
            );
            for position in [
                "position startpos moves e2e4 e7e5 g1f3 b8c6",
                "position startpos moves e2e4 e7e5 g1f3 b8c6 d2d3 d7d6",
            ] {
                let position_index = wire.find(position).expect("position is recorded");
                let own_book_index = wire[..position_index]
                    .rfind("setoption name OwnBook value false")
                    .expect("book disable setting precedes the capped search");
                assert!(own_book_index < position_index);
            }
            quit(&engine);
        }

        #[test]
        fn missing_and_unreadable_default_or_override_paths_fall_back_to_uci() {
            // Arrange — represent both configured path sources. Missing
            // paths cover default/override misses; directories provide a
            // deterministic read failure without relying on host permissions.
            let dir = TempDir::new("unavailable-paths");
            let cases = [
                (
                    "default-missing",
                    dir.0.join("exe").join("books").join("rodent.bin"),
                    false,
                ),
                ("override-missing", dir.0.join("custom.bin"), false),
                ("default-unreadable", dir.0.join("blocked-default.bin"), true),
                ("override-unreadable", dir.0.join("blocked-override.bin"), true),
            ];

            for (tag, path, unreadable) in cases {
                if unreadable {
                    fs::create_dir_all(&path).expect("directory stands in for unreadable book");
                } else {
                    assert!(!path.exists(), "missing-path fixture is absent");
                }
                let loaded = PolyglotBook::load(&path).ok().map(Arc::new);
                assert!(
                    loaded.is_none(),
                    "{tag} book load must degrade to no book: {}",
                    path.display()
                );

                // Act — the app's no-book session path remains available;
                // the engine opening turn is sent to the mock immediately.
                let log = dir.0.join(format!("{tag}.log"));
                let engine = spawn_mock(&format!("--moves e2e4 --log {}", log.display()));
                let mut session = start_session_with_book(
                    &engine,
                    Color::Black,
                    GameState::new(),
                    loaded,
                );
                wait_for_request_write(&session);
                let reply = apply_next_uci_reply(&mut session, &engine);

                // Assert — every failed load still starts a game and uses
                // the ordinary UCI opening request/reply transition.
                assert_eq!(reply, "e2e4", "{tag}");
                assert_eq!(session.game.uci_history(), ["e2e4"], "{tag}");
                assert!(fs::read_to_string(&log)
                    .expect("mock command log is readable")
                    .contains("position startpos\n"));
                quit(&engine);
            }
        }

        #[test]
        fn chess960_skips_matching_synthetic_book_entry_and_uses_uci() {
            // Arrange — give a Chess960 position a deliberately matching
            // synthetic record. The variant restriction must still bypass
            // the book and let the mock choose the engine move.
            let game = GameState::from_fen(
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w HAha - 0 1",
                CastlingMode::Chess960,
            )
            .expect("orthodox Chess960 FEN parses with Chess960 rights");
            let book = synthetic_book(&[Entry {
                history: &[],
                from: Square::E2,
                to: Square::E4,
                weight: 1,
            }]);
            let dir = TempDir::new("chess960");
            let log = dir.0.join("mock.log");
            let engine = spawn_mock(&format!("--moves e2e4 --log {}", log.display()));
            let mut session = start_session_with_book(&engine, Color::Black, game, Some(book));

            // Act — a zero-duration headless tick cannot consume a book
            // move in Chess960; then consume the engine's UCI reply.
            wait_for_request_write(&session);
            assert!(!session.on_tick(Duration::ZERO));
            let reply = apply_next_uci_reply(&mut session, &engine);

            // Assert — the engine move is applied and the variant-aware
            // UCI position is preserved in the wire command.
            assert_eq!(reply, "e2e4");
            assert_eq!(session.game.uci_history(), ["e2e4"]);
            assert_eq!(session.game.castling_mode(), CastlingMode::Chess960);
            let wire = fs::read_to_string(&log).expect("mock command log is readable");
            assert!(wire.contains("setoption name UCI_Chess960 value true"));
            assert!(wire.contains("position fen "));
            quit(&engine);
        }

        #[test]
        fn zero_weight_book_candidate_is_rejected_and_engine_only_regression_holds() {
            // Arrange — a book with a matching but unusable zero-weight
            // candidate, followed by a separate session with the feature off.
            let zero_weight_book = synthetic_book(&[Entry {
                history: &[],
                from: Square::E2,
                to: Square::E4,
                weight: 0,
            }]);
            let dir = TempDir::new("zero-weight-engine-only");

            // Act — Black's engine opening must fall back when the only
            // candidate has zero weight.
            let fallback_log = dir.0.join("zero-weight.log");
            let fallback_engine =
                spawn_mock(&format!("--moves e2e4 --log {}", fallback_log.display()));
            let mut fallback_session = start_session_with_book(
                &fallback_engine,
                Color::Black,
                GameState::new(),
                Some(zero_weight_book),
            );
            wait_for_request_write(&fallback_session);
            assert_eq!(
                apply_next_uci_reply(&mut fallback_session, &fallback_engine),
                "e2e4"
            );
            assert_eq!(fallback_session.game.uci_history(), ["e2e4"]);
            quit(&fallback_engine);

            // Act — with no book supplied (disabled feature), the ordinary
            // player-move -> UCI -> engine-move path remains intact.
            let disabled_log = dir.0.join("disabled.log");
            let disabled_engine =
                spawn_mock(&format!("--moves e7e5 --log {}", disabled_log.display()));
            let mut disabled_session = start_session_with_game_and_cap(
                &disabled_engine,
                TimeControl::Blitz3Plus2,
                Color::White,
                1320,
                "Book Test",
                GameState::new(),
                false,
            )
            .expect("disabled-book session starts normally");
            play_player_move(&mut disabled_session, Square::E2, Square::E4);
            wait_for_request_write(&disabled_session);
            assert_eq!(
                apply_next_uci_reply(&mut disabled_session, &disabled_engine),
                "e7e5"
            );

            // Assert — no matching book candidate steals the UCI path, and
            // the engine-only session records the expected normal history.
            assert_eq!(
                disabled_session.game.uci_history(),
                ["e2e4", "e7e5"]
            );
            assert!(fs::read_to_string(&fallback_log)
                .expect("fallback log is readable")
                .contains("go wtime "));
            assert!(fs::read_to_string(&disabled_log)
                .expect("disabled log is readable")
                .contains("position startpos moves e2e4"));
            quit(&disabled_engine);
        }
}
