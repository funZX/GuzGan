//! Headless parity tests for the browser game session.
//!
//! These drive `web_session::WebGameSession` directly (no Worker, no DOM)
//! and pin the native game-flow rules: clocks wait for the first move,
//! premove queue/cancel/resolve, takeback, draw offer, resignation and
//! clock flags.

#![allow(dead_code)]

#[path = "../src/board.rs"]
mod board;

#[path = "../src/clock.rs"]
mod clock;

#[path = "../src/config.rs"]
mod config;

#[path = "../src/engine.rs"]
mod engine;

#[path = "../src/game.rs"]
mod game;

#[path = "../src/design.rs"]
mod design;

#[path = "../src/rodent.rs"]
mod rodent;

#[path = "../src/pgn.rs"]
mod pgn;

#[path = "../src/rating.rs"]
mod rating;

#[path = "../src/style.rs"]
mod style;

#[path = "../src/ui_flow.rs"]
mod ui_flow;

#[path = "../src/ui_widgets.rs"]
mod ui_widgets;

#[path = "../src/web_lifecycle.rs"]
mod web_lifecycle;

#[path = "../src/web_results.rs"]
mod web_results;

#[path = "../src/web_session.rs"]
mod web_session;

use std::time::Duration;

use shakmaty::{CastlingMode, Color, Square};

use board::Orientation;
use clock::TimeControl;
use engine::EngineEvent;
use game::{GameOutcome, GameState, PremoveIntent, WinReason, chess960_from_scharnagl};
use ui_flow::{PlayableSession, StandingScore};
use web_lifecycle::game_ready_transition;
use web_results::WebSessionResults;
use web_session::{WebGameSession, WebSessionSetup};

fn session_with(player_color: Color, tc: TimeControl) -> WebGameSession {
    let mut session = WebGameSession::new(WebSessionSetup {
        game: GameState::new(),
        tc,
        player_color,
        max_elo: 1500,
        selected_glicko: 1500,
        elo_bounds: (1320, 3190),
        adaptive_engine_time_cap: false,
        player_name: "Player".to_owned(),
        engine_name: "Rodent IV".to_owned(),
    });
    let transition = game_ready_transition(session.game.turn(), player_color);
    session.on_game_ready(transition);
    session
}

fn white_session() -> WebGameSession {
    session_with(Color::White, TimeControl::Blitz3Plus2)
}

fn play(session: &mut WebGameSession, from: Square, to: Square) {
    let movement = session
        .game
        .move_from_to(from, to)
        .unwrap_or_else(|| panic!("no legal move {from:?} -> {to:?}"));
    session
        .apply_player_move(movement)
        .expect("the board's move applies");
}

fn engine_reply(session: &mut WebGameSession, uci: &str, elapsed: Duration) -> bool {
    session.on_engine_event(EngineEvent::BestMove {
        uci: uci.to_owned(),
        elapsed,
    })
}

fn premove(from: Square, to: Square) -> PremoveIntent {
    PremoveIntent {
        from,
        to,
        promotion: None,
    }
}

#[test]
fn clocks_stay_paused_until_the_first_move() {
    let mut session = white_session();
    let base = TimeControl::Blitz3Plus2.initial_time();

    assert!(!session.clock_started());
    session.on_tick(Duration::from_secs(30));
    assert_eq!(session.clock.remaining(Color::White), base);
    assert!(session.outcome.is_none());

    play(&mut session, Square::E2, Square::E4);
    assert!(session.clock_started());
    assert_eq!(session.clock.active(), Color::Black);
    assert_eq!(
        session.clock.remaining(Color::White),
        base + TimeControl::Blitz3Plus2.increment()
    );

    session.on_tick(Duration::from_secs(3));
    let before_reply = session.clock.remaining(Color::Black);
    assert_eq!(
        before_reply,
        base - Duration::from_secs(3),
        "the frame tick charged the engine's clock"
    );
    assert!(engine_reply(
        &mut session,
        "e7e5",
        Duration::from_millis(100)
    ));
    assert_eq!(session.game.turn(), Color::White);
    assert_eq!(
        session.clock.remaining(Color::Black),
        before_reply + TimeControl::Blitz3Plus2.increment()
    );
}

#[test]
fn black_game_opens_untimed_and_engine_reply_starts_the_clock() {
    let mut session = session_with(Color::Black, TimeControl::Blitz5Plus3);
    let base = TimeControl::Blitz5Plus3.initial_time();
    assert_eq!(session.orientation, Orientation::Black);

    let request = session
        .take_engine_search_request()
        .expect("Black asks the engine to open");
    assert!(request.moves.is_empty());
    assert_eq!(request.times.white_ms, base.as_millis() as u64);

    session.on_tick(Duration::from_secs(30));
    assert!(!session.clock_started());
    assert_eq!(session.clock.remaining(Color::White), base);

    assert!(engine_reply(
        &mut session,
        "e2e4",
        Duration::from_millis(50)
    ));
    assert_eq!(session.game.turn(), Color::Black);
    assert!(session.clock_started());
    assert_eq!(
        session.clock.remaining(Color::White),
        base + TimeControl::Blitz5Plus3.increment()
    );
    assert_eq!(session.clock.active(), Color::Black);
}

#[test]
fn premove_is_queued_replaced_cancelled_and_resolved_after_the_reply() {
    let mut session = white_session();

    // Queueing while it is the player's turn changes nothing.
    session.queue_premove(premove(Square::G1, Square::F3));
    assert_eq!(session.pending_premove, None);

    play(&mut session, Square::E2, Square::E4);
    let request = session
        .take_engine_search_request()
        .expect("the engine is asked to reply");
    assert_eq!(request.moves, ["e2e4"]);

    session.queue_premove(premove(Square::G1, Square::F3));
    assert_eq!(
        session.pending_premove,
        Some(premove(Square::G1, Square::F3))
    );
    session.queue_premove(premove(Square::D2, Square::D4));
    assert_eq!(
        session.pending_premove,
        Some(premove(Square::D2, Square::D4))
    );
    session.clear_premove();
    assert_eq!(session.pending_premove, None);

    session.queue_premove(premove(Square::G1, Square::F3));
    assert!(engine_reply(
        &mut session,
        "e7e5",
        Duration::from_millis(100)
    ));
    assert_eq!(session.game.uci_history(), ["e2e4", "e7e5", "g1f3"]);
    assert_eq!(session.pending_premove, None);
    assert_eq!(session.game.turn(), Color::Black);
    let next = session
        .take_engine_search_request()
        .expect("the engine is asked after the premove");
    assert_eq!(next.moves, ["e2e4", "e7e5", "g1f3"]);
}

#[test]
fn an_illegal_premove_is_consumed_without_playing() {
    let mut session = white_session();
    play(&mut session, Square::E2, Square::E4);
    session
        .take_engine_search_request()
        .expect("the engine is asked to reply");

    // The e2 pawn has already left, so this intent cannot resolve.
    session.queue_premove(premove(Square::E2, Square::E4));
    assert!(engine_reply(
        &mut session,
        "e7e5",
        Duration::from_millis(100)
    ));
    assert_eq!(session.game.uci_history(), ["e2e4", "e7e5"]);
    assert_eq!(session.pending_premove, None);
    assert_eq!(session.game.turn(), Color::White);
    assert!(
        session.take_engine_search_request().is_none(),
        "an unresolved premove leaves the player to move"
    );
}

#[test]
fn takeback_undoes_both_plies_and_reports_refusals() {
    let mut session = white_session();

    session.take_back();
    assert_eq!(session.status.as_deref(), Some("nothing to take back yet"));

    play(&mut session, Square::E2, Square::E4);
    assert!(!session.takeback_available());
    session.take_back();
    assert_eq!(
        session.status.as_deref(),
        Some("cannot take back while it is Black's turn")
    );
    assert_eq!(session.game.uci_history(), ["e2e4"]);

    engine_reply(&mut session, "e7e5", Duration::from_millis(100));
    assert!(session.takeback_available());
    session.standing_score = Some(StandingScore { cp: 15, mate: None });
    session.take_back();
    assert_eq!(
        session.status.as_deref(),
        Some("took back your move and the engine's reply")
    );
    assert!(session.game.uci_history().is_empty());
    assert_eq!(session.game.turn(), Color::White);
    assert_eq!(session.standing_score, None);
}

#[test]
fn draw_offer_follows_the_standing_evaluation() {
    let mut session = white_session();
    assert!(!session.draw_offer_available());
    session.offer_draw();
    assert_eq!(
        session.status.as_deref(),
        Some("the engine has not evaluated the position yet")
    );
    assert!(session.outcome.is_none());

    session.standing_score = Some(StandingScore { cp: 45, mate: None });
    assert!(session.draw_offer_available());
    session.offer_draw();
    assert!(session.outcome.is_none());
    assert!(
        session
            .status
            .as_deref()
            .is_some_and(|status| status.contains("declines"))
    );

    session.standing_score = Some(StandingScore {
        cp: 0,
        mate: Some(1),
    });
    session.offer_draw();
    assert!(session.outcome.is_none(), "a forced mate is never accepted");

    session.standing_score = Some(StandingScore { cp: 25, mate: None });
    session.offer_draw();
    assert!(matches!(
        session.outcome,
        Some(GameOutcome::Draw {
            reason: game::DrawReason::Agreed
        })
    ));
}

#[test]
fn resign_awards_the_game_to_the_engine() {
    let mut session = white_session();
    session.resign();
    assert_eq!(
        session.outcome,
        Some(GameOutcome::Win {
            winner: Color::Black,
            reason: WinReason::Resignation,
        })
    );
    assert!(!session.live());
    assert!(!session.takeback_available());
    assert!(!session.draw_offer_available());
}

#[test]
fn a_fallen_flag_ends_the_game_on_tick_and_on_reply() {
    let mut session = white_session();
    play(&mut session, Square::E2, Square::E4);
    session.on_tick(TimeControl::Blitz3Plus2.initial_time());
    assert_eq!(
        session.outcome,
        Some(GameOutcome::Win {
            winner: Color::White,
            reason: WinReason::Timeout,
        })
    );

    let mut session = white_session();
    play(&mut session, Square::E2, Square::E4);
    let late = TimeControl::Blitz3Plus2.initial_time();
    assert!(!engine_reply(&mut session, "e7e5", late));
    assert_eq!(session.game.uci_history(), ["e2e4"]);
    assert_eq!(
        session.outcome,
        Some(GameOutcome::Win {
            winner: Color::White,
            reason: WinReason::Timeout,
        })
    );
}

#[test]
fn flip_only_changes_the_view_orientation() {
    let mut session = white_session();
    assert_eq!(session.orientation(), Orientation::White);
    session.flip();
    assert_eq!(session.orientation(), Orientation::Black);
    session.flip();
    assert_eq!(session.orientation(), Orientation::White);
    assert_eq!(session.game.uci_history().len(), 0);
}

#[test]
fn search_requests_carry_history_clock_and_optional_cap() {
    let mut session = white_session();
    session.adaptive_engine_time_cap = true;
    play(&mut session, Square::E2, Square::E4);

    let request = session
        .take_engine_search_request()
        .expect("the player's move requests an engine reply");
    assert_eq!(request.moves, ["e2e4"]);
    assert_eq!(request.initial_fen, None);
    assert_eq!(
        request.times.white_increment_ms,
        TimeControl::Blitz3Plus2.increment().as_millis() as u64
    );
    assert!(request.movetime.is_some());
    assert!(session.take_engine_search_request().is_none());
}

#[test]
fn internal_book_permission_uses_fixed_glicko_threshold_and_absolute_ply_boundary() {
    let history = [
        "e2e4",
        "e7e5",
        "g1f3",
        "b8c6",
        "f1c4",
        "g8f6",
        "d2d3",
        "d7d6",
        "b1c3",
        "c8e6",
    ];
    // Fixed Glicko threshold 1712 starts the 10-ply band regardless of
    // the engine's FIDE bounds (here 1320..=3190).
    let selected_glicko = 1_712;
    let max_elo = ui_flow::glicko_to_fide(selected_glicko);

    for (plies, expected) in [(3, true), (6, true), (9, true), (10, false)] {
        let mut game = GameState::new();
        for uci in history.iter().take(plies) {
            game.apply_uci(uci)
                .unwrap_or_else(|error| panic!("valid test history {uci}: {error}"));
        }
        let player_color = game.turn().other();
        let mut session = WebGameSession::new(WebSessionSetup {
            game,
            tc: TimeControl::Blitz3Plus2,
            player_color,
            max_elo,
            selected_glicko,
            elo_bounds: (1320, 3190),
            adaptive_engine_time_cap: false,
            player_name: "Player".to_owned(),
            engine_name: "Rodent IV".to_owned(),
        });
        session.on_game_ready(game_ready_transition(session.game.turn(), player_color));

        let request = session
            .take_engine_search_request()
            .expect("the engine has the move at each tested position");
        assert_eq!(request.moves.len(), plies);
        assert_eq!(request.allow_own_book, expected, "position at ply {plies}");
    }
}

#[test]
fn chess960_search_requests_include_the_initial_fen() {
    let position = chess960_from_scharnagl(518).expect("valid Chess960 index");
    let game = GameState::from_position(position, CastlingMode::Chess960);
    let mut session = WebGameSession::new(WebSessionSetup {
        game: game.clone(),
        tc: TimeControl::Blitz3Plus2,
        player_color: Color::White,
        max_elo: 1500,
        selected_glicko: 1500,
        elo_bounds: (1320, 3190),
        adaptive_engine_time_cap: false,
        player_name: "Player".to_owned(),
        engine_name: "Rodent IV".to_owned(),
    });
    let transition = game_ready_transition(session.game.turn(), Color::White);
    session.on_game_ready(transition);
    let movement = session
        .game
        .legal_moves()
        .into_iter()
        .next()
        .expect("a legal opening move");
    session
        .apply_player_move(movement)
        .expect("the opening move applies");

    let request = session
        .take_engine_search_request()
        .expect("the engine is asked in the Chess960 game");
    assert_eq!(request.initial_fen, Some(game.initial_fen()));
}

#[test]
fn finished_games_are_recorded_in_session_results_once() {
    let mut session = white_session();
    session.resign();
    let mut results = WebSessionResults::default();
    session.record_finished(&mut results);
    session.record_finished(&mut results);
    assert_eq!(results.records().len(), 1);
    assert!(results.records()[0].to_pgn().contains("[Result \"0-1\"]"));
}
