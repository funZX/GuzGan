//! Browser game session logic, independent of the Worker transport.
//!
//! `WebGameSession` wraps the shared [`GameFlowCore`] (clock, premove,
//! takeback, draw offer, resignation, engine events) and adds the browser's
//! in-memory result recording. Engine search requests are exposed as values
//! the app sends after each frame's state changes, so this module stays
//! synchronous and headless-testable.

use std::ops::{Deref, DerefMut};

use shakmaty::{Color, Move};

use crate::game::GameOutcome;
use crate::session_core::{GameFlowCore, SessionSetup};
use crate::ui_flow::PlayableSession;
use crate::session_results::{GameResultInput, SessionResults};

/// Inputs used to construct one browser game session.
pub type WebSessionSetup = SessionSetup;

/// One running browser game with native parity for game-flow decisions.
pub struct WebGameSession {
    pub core: GameFlowCore,
    result_recorded: bool,
}

impl WebGameSession {
    pub fn new(setup: WebSessionSetup) -> Self {
        Self {
            core: GameFlowCore::new(setup),
            result_recorded: false,
        }
    }

    /// Apply one board move made by the player.
    pub fn apply_player_move(&mut self, movement: Move) -> Result<(), String> {
        self.core
            .on_player_move(movement)
            .map_err(|error| error.to_string())
    }

    /// Record a finished game in page-session results at most once.
    pub fn record_finished(&mut self, results: &mut SessionResults) {
        if self.result_recorded {
            return;
        }
        let Some(outcome) = self.core.outcome else {
            return;
        };
        self.result_recorded = true;
        results.record_game(GameResultInput {
            game: &self.core.game,
            started_utc: self.core.started_utc,
            player_name: &self.core.player_name,
            engine_name: &self.core.engine_name,
            player_color: self.core.player_color,
            time_control: self.core.clock.time_control(),
            selected_elo: self.core.max_elo,
            selected_glicko: self.core.selected_glicko,
            elo_bounds: self.core.elo_bounds,
            adaptive_cap_enabled: self.core.adaptive_engine_time_cap,
            outcome: Some(outcome),
        });
    }
}

impl Deref for WebGameSession {
    type Target = GameFlowCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl DerefMut for WebGameSession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

impl PlayableSession for WebGameSession {
    fn game_state(&self) -> &crate::game::GameState {
        self.core.game_state()
    }

    fn game_clock(&self) -> &crate::clock::Clock {
        self.core.game_clock()
    }

    fn player_color(&self) -> Color {
        self.core.player_color
    }

    fn orientation(&self) -> crate::board::Orientation {
        self.core.orientation
    }

    fn clock_started(&self) -> bool {
        self.core.clock_started
    }

    fn outcome(&self) -> Option<GameOutcome> {
        self.core.outcome
    }

    fn pending_premove(&self) -> Option<crate::game::PremoveIntent> {
        self.core.pending_premove
    }

    fn takeback_available(&self) -> bool {
        self.core.takeback_available()
    }

    fn draw_offer_available(&self) -> bool {
        self.core.draw_offer_available()
    }

    fn flip(&mut self) {
        self.core.flip();
    }

    fn take_back(&mut self) {
        self.core.take_back();
    }

    fn resign(&mut self) {
        self.core.resign();
    }

    fn offer_draw(&mut self) {
        self.core.offer_draw();
    }

    fn queue_premove(&mut self, intent: crate::game::PremoveIntent) {
        self.core.queue_premove(intent);
    }

    fn clear_premove(&mut self) {
        self.core.clear_premove();
    }

    fn on_player_move(&mut self, movement: Move) -> Result<(), String> {
        self.apply_player_move(movement)
    }

    fn on_engine_event(&mut self, event: crate::engine::EngineEvent) -> bool {
        self.core.on_engine_event(event)
    }

    fn set_status(&mut self, status: Option<String>) {
        self.core.status = status;
    }
}
