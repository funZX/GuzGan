//! Small, target-independent transitions shared by the browser app and tests.

use shakmaty::Color;

/// Actions to apply when the per-game Worker readiness barrier completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GameReadyTransition {
    /// Ask the engine for an opening move when the player chose Black.
    /// Both clocks stay paused until the first legal move is applied.
    pub(crate) request_engine_move: bool,
}

/// Derive startup actions from the side to move and the player's color.
pub(crate) fn game_ready_transition(game_turn: Color, player_color: Color) -> GameReadyTransition {
    GameReadyTransition {
        request_engine_move: game_turn != player_color,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_transition_requests_an_opening_move_only_for_black() {
        let white_game = game_ready_transition(Color::White, Color::White);
        assert!(!white_game.request_engine_move);

        let black_game = game_ready_transition(Color::White, Color::Black);
        assert!(black_game.request_engine_move);
    }
}
