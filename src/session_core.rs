//! Shared native/browser game-flow state and rules.
//!
//! Both the native [`crate::app::GameSession`] and the browser
//! [`crate::web_session::WebGameSession`] wrap a [`GameFlowCore`]. The core
//! owns every synchronous game decision (clock, premove, takeback, draw
//! offer, resignation, engine-event handling, search-request construction)
//! so native and browser play follow one implementation. Platform adapters
//! add only their engine transport and persistence differences.

use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use std::time::SystemTime;
#[cfg(target_arch = "wasm32")]
use web_time::SystemTime;

use shakmaty::{CastlingMode, Color, Move};

use crate::board::Orientation;
use crate::clock::{self, BookDepth, Clock, TimeControl};
use crate::engine::{EngineClockTimes, EngineEvent};
use crate::game::{DrawReason, GameError, GameOutcome, GameState, PremoveIntent, TakebackError};
use crate::ui_flow::{PlayableSession, StandingScore, color_name, flag_outcome};

/// Inputs used to construct one game session core.
pub struct SessionSetup {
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

/// One running game's platform-independent flow state and decisions.
pub struct GameFlowCore {
    pub game: GameState,
    pub clock: Clock,
    pub player_color: Color,
    pub orientation: Orientation,
    /// Effective max engine rating actually sent via `UCI_Elo` (clamped
    /// into the declared bounds at start).
    pub max_elo: i64,
    /// Slider-selected Lichess Glicko-2 human Elo strength used as the
    /// engine opponent's rating in post-game Glicko-2 updates and to derive
    /// the opening-book cap.
    pub selected_glicko: i64,
    /// Bounds declared by the engine's `UCI_Elo` option.
    pub elo_bounds: (i64, i64),
    /// Whether this game's engine requests use the adaptive movetime cap.
    pub adaptive_engine_time_cap: bool,
    /// Engine `id name` for the PGN headers.
    pub engine_name: String,
    /// Player name from the config, for the PGN headers.
    pub player_name: String,
    /// UTC moment the game began — stamps the PGN.
    pub started_utc: SystemTime,
    /// The engine's standing evaluation — its latest `Score` event
    /// (last-known-wins); the draw-offer judgment input.
    pub standing_score: Option<StandingScore>,
    /// One queued player move intent while the engine is thinking.
    pub pending_premove: Option<PremoveIntent>,
    /// One-line message for the status surface (takeback refusals, a
    /// declined draw offer, an ignored engine move…).
    pub status: Option<String>,
    /// Set the moment the game ends; `None` while live.
    pub outcome: Option<GameOutcome>,
    /// Glicko-2-derived book cap measured from the game's initial position.
    pub opening_book_depth: BookDepth,
    /// The first legal move has been applied; the initial position is untimed.
    pub clock_started: bool,
    /// Wall time the frame ticking has charged to the engine's clock
    /// since its `go` went out.
    ticked_since_request: Duration,
    /// The engine owns the turn and a search request should be issued.
    needs_engine_move: bool,
}

impl GameFlowCore {
    pub fn new(setup: SessionSetup) -> Self {
        Self {
            game: setup.game,
            clock: Clock::new(setup.tc),
            player_color: setup.player_color,
            orientation: Orientation::for_player(setup.player_color),
            max_elo: setup.max_elo,
            selected_glicko: setup.selected_glicko,
            elo_bounds: setup.elo_bounds,
            adaptive_engine_time_cap: setup.adaptive_engine_time_cap,
            engine_name: setup.engine_name,
            player_name: setup.player_name,
            started_utc: SystemTime::now(),
            standing_score: None,
            pending_premove: None,
            status: None,
            outcome: None,
            opening_book_depth: clock::opening_book_depth(setup.selected_glicko),
            clock_started: false,
            ticked_since_request: Duration::ZERO,
            needs_engine_move: false,
        }
    }

    /// The engine's color.
    pub fn engine_color(&self) -> Color {
        self.player_color.other()
    }

    /// Whether the game is still live.
    pub fn live(&self) -> bool {
        self.outcome.is_none()
    }

    /// Record a game end (idempotent: the first end wins).
    fn end_game(&mut self, outcome: GameOutcome) {
        if self.outcome.is_none() {
            self.outcome = Some(outcome);
        }
        self.needs_engine_move = false;
        self.pending_premove = None;
    }

    /// Apply the per-game readiness barrier transition: request the opening
    /// engine move when the player chose Black. Both clocks stay paused until
    /// the first legal move is applied.
    pub fn on_game_ready(&mut self) {
        self.needs_engine_move = self.live() && self.game.turn() != self.player_color;
    }

    /// Apply a move the player completed on the board (already
    /// legality-checked by the board widget; re-validated at this boundary),
    /// add the Fischer increment, and hand the turn to the engine. A move
    /// that ends the game never requests a reply.
    pub fn on_player_move(&mut self, m: Move) -> Result<(), GameError> {
        if !self.live() {
            return Ok(());
        }
        self.game.apply_move(m)?;
        self.complete_player_move();
        Ok(())
    }

    /// Store or replace the one pending player move intent while the
    /// engine owns the turn. No move legality is checked until its reply.
    pub fn queue_premove(&mut self, intent: PremoveIntent) {
        if self.live() && self.game.turn() != self.player_color {
            self.pending_premove = Some(intent);
        }
    }

    /// Discard any queued premove (used by an off-board release).
    pub fn clear_premove(&mut self) {
        self.pending_premove = None;
    }

    /// Take and resolve the queued intent against the current position.
    /// The intent is consumed even when it is no longer legal.
    fn resolve_pending_premove(&mut self) -> Option<Move> {
        if !self.live() || self.game.turn() != self.player_color {
            return None;
        }
        let intent = self.pending_premove.take()?;
        self.game.resolve_premove(intent)
    }

    /// Finish a move by the player after its game state was applied.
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

    /// Feed one engine event into the game. Events after the game ended (a
    /// late reply, trailing scores) are ignored. Returns `true` exactly when
    /// the event was the engine's move and it was applied to the game.
    pub fn on_engine_event(&mut self, event: EngineEvent) -> bool {
        if !self.live() {
            return false;
        }
        match event {
            EngineEvent::BestMove { uci, elapsed } => self.on_best_move(uci, elapsed),
            EngineEvent::Score { cp, mate } => {
                // Last-known-wins: each score supersedes the previous.
                self.standing_score = Some(StandingScore { cp, mate });
                false
            }
            // Handshake chatter never matters to a live game.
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

    /// One engine reply: settle its clock, validate the move against the
    /// game, apply it, and check whether it ended the game. Returns whether a
    /// move was applied.
    pub(crate) fn on_best_move(&mut self, uci: String, elapsed: Duration) -> bool {
        let engine_color = self.engine_color();
        if self.game.turn() != engine_color {
            // A reply outside the engine's turn (a duplicate, or one for a
            // game already ended) is unexpected and ignored.
            return false;
        }
        log::debug!(
            "app applying bestmove at {:?}: move={uci}, engine-elapsed={elapsed:?}, frame-ticked={:?}, engine-clock-before={:?}",
            SystemTime::now(),
            self.ticked_since_request,
            self.clock.remaining(engine_color)
        );
        self.settle_engine_clock(elapsed, engine_color);
        log::debug!(
            "app engine clock after settlement: {:?}",
            self.clock.remaining(engine_color)
        );
        if self.clock.flag(engine_color) {
            // The reply arrived after the engine's flag: loss on time, or a
            // draw if the player cannot mate.
            self.clear_premove();
            self.end_game(flag_outcome(self.game.position(), engine_color));
            return false;
        }
        if let Err(error) = self.game.apply_uci(&uci) {
            // Illegal or malformed bestmove: ignored defensively. The turn
            // stays the engine's and its clock keeps running, so a
            // persistently broken engine eventually loses on time.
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
            // The player clock just became active when the engine move
            // completed. Applying this intent consumes no thinking time;
            // completing it earns exactly one Fischer increment.
            self.complete_player_move();
        }
        true
    }

    /// Charge the engine's measured thinking time to its clock. The frame
    /// ticking has been deducting the same interval live, so only the
    /// unmeasured remainder is charged here — the engine's clock after its
    /// move is exactly `remaining-at-go - elapsed + increment`, never charged
    /// twice.
    fn settle_engine_clock(&mut self, elapsed: Duration, engine_color: Color) {
        if !self.clock_started || self.clock.active() != engine_color {
            return; // defensive: never charge the player's clock
        }
        let unmeasured = elapsed.saturating_sub(self.ticked_since_request);
        self.clock.tick(unmeasured);
    }

    /// Advance the running clock by one frame's worth of wall time. The
    /// active side pays; a fallen flag ends the game — a loss on time, or a
    /// draw when the opponent cannot mate.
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
        Some(self.build_engine_search_request())
    }

    fn build_engine_search_request(&self) -> EngineSearchRequest {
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
        let allow_own_book = self
            .opening_book_depth
            .allows_move_at_ply(self.game.uci_history().len());
        EngineSearchRequest {
            initial_fen,
            moves: self.game.uci_history().to_vec(),
            times,
            movetime,
            allow_own_book,
        }
    }

    /// Flip Board: pure view state — the board renders from the other side;
    /// nothing about the game, the clocks or the ratings changes.
    pub fn flip(&mut self) {
        self.orientation = self.orientation.flipped();
    }

    /// Takeback (user decision 7: unlimited, player's turn only). Undoes the
    /// player's move plus the engine's reply; the clocks keep running
    /// untouched, and the shortened history reaches the engine with the next
    /// `position` line. Refusals become status messages and never mutate the
    /// game.
    pub fn take_back(&mut self) {
        if !self.live() {
            return;
        }
        match self.game.take_back(self.player_color) {
            Ok(()) => {
                // The standing evaluation describes the pre-takeback
                // position; drop it so a draw offer waits for a fresh
                // engine score of the position now on the board.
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

    /// Whether the takeback button is offered: only on the player's turn,
    /// while the game is live.
    pub fn takeback_available(&self) -> bool {
        self.live() && self.game.turn() == self.player_color
    }

    /// Resign: the player loses; the rating and PGN follow.
    pub fn resign(&mut self) {
        self.end_game(GameOutcome::resignation(self.player_color));
    }

    /// Offer Draw (user decision 8): the engine judges by its standing
    /// evaluation — it accepts iff no mate is forced and its evaluation is
    /// within 30cp; otherwise it declines with a status message and the game
    /// continues. Player's turn only: a mid-search score is provisional while
    /// the engine still owns the turn.
    pub fn offer_draw(&mut self) {
        if !self.live() || self.game.turn() != self.player_color {
            return;
        }
        let Some(score) = self.standing_score else {
            // Unreachable via the UI (the button waits for a score);
            // kept as the defensive boundary message.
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

    /// Whether the Offer Draw button is offered: on the player's turn, after
    /// the engine's evaluation for that position arrived.
    pub fn draw_offer_available(&self) -> bool {
        self.live() && self.game.turn() == self.player_color && self.standing_score.is_some()
    }
}

impl PlayableSession for GameFlowCore {
    fn game_state(&self) -> &GameState {
        &self.game
    }

    fn game_clock(&self) -> &Clock {
        &self.clock
    }

    fn player_color(&self) -> Color {
        self.player_color
    }

    fn orientation(&self) -> Orientation {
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
        GameFlowCore::takeback_available(self)
    }

    fn draw_offer_available(&self) -> bool {
        GameFlowCore::draw_offer_available(self)
    }

    fn flip(&mut self) {
        GameFlowCore::flip(self);
    }

    fn take_back(&mut self) {
        GameFlowCore::take_back(self);
    }

    fn resign(&mut self) {
        GameFlowCore::resign(self);
    }

    fn offer_draw(&mut self) {
        GameFlowCore::offer_draw(self);
    }

    fn queue_premove(&mut self, intent: PremoveIntent) {
        GameFlowCore::queue_premove(self, intent);
    }

    fn clear_premove(&mut self) {
        GameFlowCore::clear_premove(self);
    }

    fn on_player_move(&mut self, movement: Move) -> Result<(), String> {
        GameFlowCore::on_player_move(self, movement).map_err(|error| error.to_string())
    }

    fn on_engine_event(&mut self, event: EngineEvent) -> bool {
        GameFlowCore::on_engine_event(self, event)
    }

    fn set_status(&mut self, status: Option<String>) {
        self.status = status;
    }
}

fn bounded_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}
