//! Browser game session logic, independent of the Worker transport.
//!
//! The session mirrors the native `GameSession` decisions (clock, premove,
//! takeback, draw offer, resignation) while letting the app own the async
//! `WebUciClient`. Engine search requests are exposed as values the app sends
//! after each frame's state changes, so this module stays synchronous and
//! headless-testable.

use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use std::time::SystemTime;
#[cfg(target_arch = "wasm32")]
use web_time::SystemTime;

use shakmaty::{CastlingMode, Color, Move};

use crate::clock::{self, Clock, TimeControl};
use crate::engine::{EngineClockTimes, EngineEvent};
use crate::game::{DrawReason, GameOutcome, GameState, PremoveIntent, TakebackError};
use crate::ui_flow::{PlayableSession, StandingScore, flag_outcome, glicko_slider_bounds};
use crate::web_lifecycle::GameReadyTransition;
use crate::web_results::{WebGameResult, WebSessionResults};

/// Inputs used to construct one browser game session.
pub struct WebSessionSetup {
    pub game: GameState,
    pub tc: TimeControl,
    pub player_color: Color,
    pub max_elo: i64,
    /// Slider-selected Glicko-2 strength for the post-game rating update
    /// and opening-book depth.
    pub selected_glicko: i64,
    pub elo_bounds: (i64, i64),
    pub adaptive_engine_time_cap: bool,
    pub player_name: String,
    pub engine_name: String,
}

/// A nonblocking UCI search requested by the session for the engine's turn.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineSearchRequest {
    pub initial_fen: Option<String>,
    pub moves: Vec<String>,
    pub times: EngineClockTimes,
    pub movetime: Option<Duration>,
    pub allow_own_book: bool,
}

/// One running browser game with native parity for game-flow decisions.
pub struct WebGameSession {
    pub game: GameState,
    pub clock: Clock,
    pub player_color: Color,
    pub orientation: crate::board::Orientation,
    pub max_elo: i64,
    /// Slider-selected Glicko-2 strength used as the engine opponent
    /// rating in post-game Glicko-2 updates and to derive the book cap.
    pub selected_glicko: i64,
    pub elo_bounds: (i64, i64),
    pub adaptive_engine_time_cap: bool,
    pub player_name: String,
    pub engine_name: String,
    pub started_utc: SystemTime,
    pub standing_score: Option<StandingScore>,
    pub pending_premove: Option<PremoveIntent>,
    pub status: Option<String>,
    pub outcome: Option<GameOutcome>,
    clock_started: bool,
    ticked_since_request: Duration,
    needs_engine_move: bool,
    result_recorded: bool,
}

impl WebGameSession {
    pub fn new(setup: WebSessionSetup) -> Self {
        Self {
            game: setup.game,
            clock: Clock::new(setup.tc),
            player_color: setup.player_color,
            orientation: crate::board::Orientation::for_player(setup.player_color),
            max_elo: setup.max_elo,
            selected_glicko: setup.selected_glicko,
            elo_bounds: setup.elo_bounds,
            adaptive_engine_time_cap: setup.adaptive_engine_time_cap,
            player_name: setup.player_name,
            engine_name: setup.engine_name,
            started_utc: SystemTime::now(),
            standing_score: None,
            pending_premove: None,
            status: None,
            outcome: None,
            clock_started: false,
            ticked_since_request: Duration::ZERO,
            needs_engine_move: false,
            result_recorded: false,
        }
    }

    /// Apply the per-game readiness barrier transition: request the opening
    /// engine move when the player chose Black. Both clocks stay paused until
    /// the first legal move is applied, matching the native session.
    pub fn on_game_ready(&mut self, transition: GameReadyTransition) {
        if transition.request_engine_move {
            self.needs_engine_move = true;
        }
    }

    fn live(&self) -> bool {
        self.outcome.is_none()
    }

    fn engine_color(&self) -> Color {
        self.player_color.other()
    }

    fn end_game(&mut self, outcome: GameOutcome) {
        if self.outcome.is_none() {
            self.outcome = Some(outcome);
        }
        self.needs_engine_move = false;
    }

    /// Apply one board move made by the player.
    pub fn apply_player_move(&mut self, movement: Move) -> Result<(), String> {
        if !self.live() {
            return Ok(());
        }
        self.game
            .apply_move(movement)
            .map_err(|error| error.to_string())?;
        self.complete_player_move();
        Ok(())
    }

    /// Queue or replace one premove while the engine owns the turn.
    pub fn queue_premove(&mut self, intent: PremoveIntent) {
        if self.live() && self.game.turn() != self.player_color {
            self.pending_premove = Some(intent);
        }
    }

    /// Discard any queued premove.
    pub fn clear_premove(&mut self) {
        self.pending_premove = None;
    }

    fn resolve_pending_premove(&mut self) -> Option<Move> {
        if !self.live() || self.game.turn() != self.player_color {
            return None;
        }
        let intent = self.pending_premove.take()?;
        self.game.resolve_premove(intent)
    }

    fn complete_player_move(&mut self) {
        self.clock_started = true;
        self.clock.on_move_completed(self.player_color);
        self.clear_premove();
        self.status = None;
        if let Some(outcome) = self.game.outcome() {
            self.end_game(outcome);
            return;
        }
        self.needs_engine_move = true;
    }

    /// Feed one Worker-forwarded engine event. Returns whether an engine move
    /// was applied (the caller plays the move click).
    pub fn on_engine_event(&mut self, event: EngineEvent) -> bool {
        if !self.live() {
            return false;
        }
        match event {
            EngineEvent::BestMove { uci, elapsed } => self.on_best_move(uci, elapsed),
            EngineEvent::Score { cp, mate } => {
                self.standing_score = Some(StandingScore { cp, mate });
                false
            }
            EngineEvent::IdName(_)
            | EngineEvent::Option(_)
            | EngineEvent::UciOk
            | EngineEvent::ReadyOk
            | EngineEvent::WorkerDataReady
            | EngineEvent::WorkerStage(_)
            | EngineEvent::WorkerFinished
            | EngineEvent::TransportError(_) => false,
        }
    }

    fn on_best_move(&mut self, uci: String, elapsed: Duration) -> bool {
        let engine_color = self.engine_color();
        if self.game.turn() != engine_color {
            return false;
        }
        self.settle_engine_clock(elapsed, engine_color);
        if self.clock.flag(engine_color) {
            self.clear_premove();
            self.end_game(flag_outcome(self.game.position(), engine_color));
            return false;
        }
        if let Err(error) = self.game.apply_uci(&uci) {
            self.status = Some(format!(
                "the engine replied `{uci}`, not legal here ({error}); ignored"
            ));
            return false;
        }
        self.clock.on_move_completed(engine_color);
        self.clock_started = true;
        if let Some(outcome) = self.game.outcome() {
            self.clear_premove();
            self.end_game(outcome);
            return true;
        }
        if self.game.turn() == self.player_color
            && let Some(premove) = self.resolve_pending_premove()
            && self.game.apply_move(premove).is_ok()
        {
            self.complete_player_move();
        }
        true
    }

    fn settle_engine_clock(&mut self, elapsed: Duration, engine_color: Color) {
        if !self.clock_started || self.clock.active() != engine_color {
            return;
        }
        let unmeasured = elapsed.saturating_sub(self.ticked_since_request);
        self.clock.tick(unmeasured);
    }

    /// Advance the running clock; a fallen flag ends the game.
    pub fn on_tick(&mut self, elapsed: Duration) {
        if !self.live() || !self.clock_started {
            return;
        }
        self.clock.tick(elapsed);
        self.ticked_since_request = self.ticked_since_request.saturating_add(elapsed);
        let active = self.clock.active();
        if self.clock.flag(active) {
            self.clear_premove();
            self.end_game(flag_outcome(self.game.position(), active));
        }
    }

    /// Take the next pending engine search, if the session needs one.
    pub fn take_engine_search_request(&mut self) -> Option<EngineSearchRequest> {
        if !self.live() || !self.needs_engine_move {
            return None;
        }
        if self.game.turn() != self.engine_color() {
            self.needs_engine_move = false;
            return None;
        }
        self.needs_engine_move = false;
        self.ticked_since_request = Duration::ZERO;
        self.build_engine_search_request()
    }

    fn build_engine_search_request(&self) -> Option<EngineSearchRequest> {
        let initial_fen =
            (self.game.castling_mode() == CastlingMode::Chess960).then(|| self.game.initial_fen());
        let increment_ms = self.clock.time_control().increment().as_millis() as u64;
        let times = EngineClockTimes {
            white_ms: self.clock.remaining(Color::White).as_millis() as u64,
            black_ms: self.clock.remaining(Color::Black).as_millis() as u64,
            white_increment_ms: increment_ms,
            black_increment_ms: increment_ms,
        };
        let movetime = self.adaptive_engine_time_cap.then(|| {
            clock::adaptive_time_cap(
                self.clock.time_control(),
                self.clock.remaining(self.engine_color()),
                bounded_i32(self.max_elo),
                bounded_i32(self.elo_bounds.0),
                bounded_i32(self.elo_bounds.1),
            )
        });
        let (min_glicko, max_glicko) = glicko_slider_bounds(self.elo_bounds);
        let allow_own_book = clock::opening_book_depth(
            self.selected_glicko,
            min_glicko,
            max_glicko,
        )
        .allows_move_at_ply(self.game.uci_history().len());
        Some(EngineSearchRequest {
            initial_fen,
            moves: self.game.uci_history().to_vec(),
            times,
            movetime,
            allow_own_book,
        })
    }

    /// Flip the board view without touching game state or clocks.
    pub fn flip(&mut self) {
        self.orientation = self.orientation.flipped();
    }

    /// Native takeback rules: player's turn only, unlimited, clocks keep
    /// running, refusals become status messages.
    pub fn take_back(&mut self) {
        if !self.live() {
            return;
        }
        match self.game.take_back(self.player_color) {
            Ok(()) => {
                self.standing_score = None;
                self.status = Some("took back your move and the engine's reply".to_owned());
            }
            Err(TakebackError::NotPlayerTurn { turn }) => {
                self.status = Some(format!(
                    "cannot take back while it is {}'s turn",
                    color_name(turn)
                ));
            }
            Err(TakebackError::NothingToUndo) => {
                self.status = Some("nothing to take back yet".to_owned());
            }
        }
    }

    pub fn takeback_available(&self) -> bool {
        self.live() && self.game.turn() == self.player_color
    }

    pub fn resign(&mut self) {
        self.end_game(GameOutcome::resignation(self.player_color));
    }

    pub fn offer_draw(&mut self) {
        if !self.live() || self.game.turn() != self.player_color {
            return;
        }
        let Some(score) = self.standing_score else {
            self.status = Some("the engine has not evaluated the position yet".to_owned());
            return;
        };
        if score.accepts_draw_offer() {
            self.end_game(GameOutcome::Draw {
                reason: DrawReason::Agreed,
            });
        } else {
            self.status = Some("the engine declines the draw offer — play on".to_owned());
        }
    }

    pub fn draw_offer_available(&self) -> bool {
        self.live() && self.game.turn() == self.player_color && self.standing_score.is_some()
    }

    /// Record a finished game in page-session results at most once.
    pub fn record_finished(&mut self, results: &mut WebSessionResults) {
        if self.result_recorded {
            return;
        }
        let Some(outcome) = self.outcome else {
            return;
        };
        self.result_recorded = true;
        results.record_game(WebGameResult {
            game: &self.game,
            started_utc: self.started_utc,
            player_name: &self.player_name,
            engine_name: &self.engine_name,
            player_color: self.player_color,
            time_control: self.clock.time_control(),
            selected_elo: self.max_elo,
            selected_glicko: self.selected_glicko,
            elo_bounds: self.elo_bounds,
            adaptive_cap_enabled: self.adaptive_engine_time_cap,
            outcome: Some(outcome),
        });
    }
}

impl PlayableSession for WebGameSession {
    fn game_state(&self) -> &GameState {
        &self.game
    }

    fn game_clock(&self) -> &Clock {
        &self.clock
    }

    fn player_color(&self) -> Color {
        self.player_color
    }

    fn orientation(&self) -> crate::board::Orientation {
        self.orientation
    }

    fn clock_started(&self) -> bool {
        self.clock_started
    }

    fn outcome(&self) -> Option<GameOutcome> {
        self.outcome
    }

    fn pending_premove(&self) -> Option<PremoveIntent> {
        self.pending_premove
    }

    fn takeback_available(&self) -> bool {
        WebGameSession::takeback_available(self)
    }

    fn draw_offer_available(&self) -> bool {
        WebGameSession::draw_offer_available(self)
    }

    fn flip(&mut self) {
        WebGameSession::flip(self);
    }

    fn take_back(&mut self) {
        WebGameSession::take_back(self);
    }

    fn resign(&mut self) {
        WebGameSession::resign(self);
    }

    fn offer_draw(&mut self) {
        WebGameSession::offer_draw(self);
    }

    fn queue_premove(&mut self, intent: PremoveIntent) {
        WebGameSession::queue_premove(self, intent);
    }

    fn clear_premove(&mut self) {
        WebGameSession::clear_premove(self);
    }

    fn on_player_move(&mut self, movement: Move) -> Result<(), String> {
        self.apply_player_move(movement)
    }

    fn set_status(&mut self, status: Option<String>) {
        self.status = status;
    }
}

fn bounded_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn color_name(color: Color) -> &'static str {
    match color {
        Color::White => "White",
        Color::Black => "Black",
    }
}
