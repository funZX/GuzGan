//! Shared result, rating, and PGN pipeline for native and browser sessions.
//!
//! [`record_result`] performs the pure Glicko-2 update and PGN assembly once
//! for both targets. Native persistence (`finish_game`) and the browser's
//! in-memory [`SessionResults`] wrap it; this module itself stays free of
//! filesystem and browser-storage dependencies.

#[cfg(not(target_arch = "wasm32"))]
use std::time::SystemTime;
#[cfg(target_arch = "wasm32")]
use web_time::SystemTime;

use shakmaty::{CastlingMode, Color};

use crate::clock::{SpeedGroup, TimeControl};
use crate::game::{GameOutcome, GameState};
use crate::pgn::{PgnGame, PgnVariant};
use crate::rating::{Glicko2, RatingCategory, RatingSet, Score};

/// One game's inputs needed to build its rating and PGN record.
pub struct GameResultInput<'a> {
    pub game: &'a GameState,
    pub started_utc: SystemTime,
    pub player_name: &'a str,
    pub engine_name: &'a str,
    pub player_color: Color,
    pub time_control: TimeControl,
    pub selected_elo: i64,
    /// Slider-selected Glicko-2 strength used as the engine opponent
    /// rating in the post-game rating update.
    pub selected_glicko: i64,
    pub elo_bounds: (i64, i64),
    pub adaptive_cap_enabled: bool,
    /// `None` means the game was abandoned before reaching a result.
    pub outcome: Option<GameOutcome>,
}

/// The rating and PGN output of one completed or abandoned game.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct RecordedResult {
    pub category: RatingCategory,
    pub rating_before: Glicko2,
    pub rating_after: Glicko2,
    pub pgn: PgnGame,
}

/// Apply one game's result to the matching rating pool and build its PGN.
/// Only a win, loss, or draw updates the rating; abandonment leaves the pool
/// untouched while still producing an abandoned PGN record.
pub fn record_result(ratings: &mut RatingSet, input: GameResultInput<'_>) -> RecordedResult {
    let outcome = input.outcome.unwrap_or(GameOutcome::Abandoned);
    let category = rating_category_for(input.game, input.time_control);
    let rating_before = ratings.get_category_or_default(category);
    let rating_after = match outcome_score(outcome, input.player_color) {
        Some(score) => ratings.apply_category_result(
            category,
            &Glicko2::engine_opponent(input.selected_glicko as f64),
            score,
        ),
        None => rating_before,
    };

    RecordedResult {
        category,
        rating_before,
        rating_after,
        pgn: build_pgn(input, outcome, rating_before),
    }
}

/// The Glicko score an outcome yields for the player, or `None` when the game
/// was never rated (abandonment).
pub fn outcome_score(outcome: GameOutcome, player_color: Color) -> Option<Score> {
    if let Some(winner) = outcome.winner() {
        return Some(if winner == player_color {
            Score::Win
        } else {
            Score::Loss
        });
    }
    matches!(outcome, GameOutcome::Draw { .. }).then_some(Score::Draw)
}

/// The rating pool for the exact game variant and selected clock speed.
pub fn rating_category_for(game: &GameState, tc: TimeControl) -> RatingCategory {
    match (game.castling_mode(), tc.speed_group()) {
        (CastlingMode::Standard, SpeedGroup::Blitz) => RatingCategory::StandardBlitz,
        (CastlingMode::Standard, SpeedGroup::Rapid) => RatingCategory::StandardRapid,
        (CastlingMode::Chess960, SpeedGroup::Blitz) => RatingCategory::Chess960Blitz,
        (CastlingMode::Chess960, SpeedGroup::Rapid) => RatingCategory::Chess960Rapid,
    }
}

fn build_pgn(game: GameResultInput<'_>, outcome: GameOutcome, player_rating: Glicko2) -> PgnGame {
    let (white, black, white_elo, black_elo) = if game.player_color == Color::White {
        (
            game.player_name.to_owned(),
            game.engine_name.to_owned(),
            player_rating.rating,
            game.selected_elo as f64,
        )
    } else {
        (
            game.engine_name.to_owned(),
            game.player_name.to_owned(),
            game.selected_elo as f64,
            player_rating.rating,
        )
    };

    PgnGame {
        started_utc: game.started_utc,
        white,
        black,
        white_elo,
        black_elo,
        time_control: game.time_control,
        adaptive_cap_enabled: game.adaptive_cap_enabled,
        selected_elo: game.selected_elo,
        elo_bounds: game.elo_bounds,
        variant: match game.game.castling_mode() {
            CastlingMode::Standard => PgnVariant::Standard,
            CastlingMode::Chess960 => PgnVariant::Chess960 {
                initial_fen: game.game.initial_fen(),
            },
        },
        outcome,
        san_moves: game.game.san_history().to_vec(),
    }
}

/// Session-local results. This type deliberately has no persistence or
/// browser-storage interface; dropping it discards all ratings and records.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug, Clone, Default)]
pub struct SessionResults {
    ratings: RatingSet,
    records: Vec<PgnGame>,
}

#[cfg(any(target_arch = "wasm32", test))]
impl SessionResults {
    /// Record a finished game, or an abandoned game when `outcome` is absent.
    /// Only a win, loss, or draw updates one variant-and-speed pool.
    pub fn record_game(&mut self, game: GameResultInput<'_>) -> Glicko2 {
        let recorded = record_result(&mut self.ratings, game);
        self.records.push(recorded.pgn);
        recorded.rating_after
    }

    /// The four independent pools retained for this page session.
    #[must_use]
    pub fn ratings(&self) -> &RatingSet {
        &self.ratings
    }

    /// The PGN records retained in memory for this page session.
    #[must_use]
    pub fn records(&self) -> &[PgnGame] {
        &self.records
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn game_result(
        game: &GameState,
        time_control: TimeControl,
        outcome: Option<GameOutcome>,
        selected_elo: i64,
    ) -> GameResultInput<'_> {
        GameResultInput {
            game,
            started_utc: SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_964_205),
            player_name: "Player",
            engine_name: "Rodent IV",
            player_color: Color::White,
            time_control,
            selected_elo,
            selected_glicko: selected_elo,
            elo_bounds: (1320, 3190),
            adaptive_cap_enabled: true,
            outcome,
        }
    }

    #[test]
    fn completed_game_updates_only_its_pool_and_appends_pgn_with_selected_elo() {
        let mut results = SessionResults::default();
        let game = GameState::new();
        let before = results.ratings().clone();

        results.record_game(game_result(
            &game,
            TimeControl::Rapid10Plus5,
            Some(GameOutcome::resignation(Color::Black)),
            1800,
        ));

        assert_eq!(results.records().len(), 1);
        for category in RatingCategory::ALL {
            if category == RatingCategory::StandardRapid {
                assert_ne!(
                    results.ratings().get_category_or_default(category),
                    before.get_category_or_default(category)
                );
            } else {
                assert_eq!(
                    results.ratings().get_category_or_default(category),
                    before.get_category_or_default(category)
                );
            }
        }
        let pgn = results.records()[0].to_pgn();
        assert!(pgn.contains("[WhiteElo \"1500\"]"));
        assert!(pgn.contains("[BlackElo \"1800\"]"));
        assert!(pgn.contains("[TimeControl \"600+5\"]"));
        assert!(pgn.contains("[Result \"1-0\"]"));
    }

    #[test]
    fn rating_update_uses_selected_glicko_while_pgn_keeps_uci_elo() {
        // Arrange — same UCI_Elo on the wire, different slider strengths.
        let game = GameState::new();
        let mut high_glicko = game_result(
            &game,
            TimeControl::Rapid10Plus5,
            Some(GameOutcome::resignation(Color::Black)),
            1800,
        );
        high_glicko.selected_glicko = 2200;
        let mut low_glicko = game_result(
            &game,
            TimeControl::Rapid10Plus5,
            Some(GameOutcome::resignation(Color::Black)),
            1800,
        );
        low_glicko.selected_glicko = 1500;

        // Act.
        let mut high_results = SessionResults::default();
        let mut low_results = SessionResults::default();
        let after_high = high_results.record_game(high_glicko);
        let after_low = low_results.record_game(low_glicko);

        // Assert — opponent Glicko-2 rating drives the update; PGN keeps
        // the converted/clamped FIDE UCI_Elo.
        assert_ne!(after_high, after_low);
        assert!(
            high_results.records()[0]
                .to_pgn()
                .contains("[BlackElo \"1800\"]")
        );
    }

    #[test]
    fn abandoned_game_appends_a_pgn_but_does_not_rate_any_pool() {
        let mut results = SessionResults::default();
        let before = results.ratings().clone();
        let game = GameState::new();

        results.record_game(game_result(&game, TimeControl::Blitz3Plus2, None, 2000));

        assert_eq!(results.records().len(), 1);
        assert_eq!(&results.ratings, &before);
        let pgn = results.records()[0].to_pgn();
        assert!(pgn.contains("[Result \"*\"]"));
        assert!(pgn.contains("[Termination \"abandoned\"]"));
    }

    #[test]
    fn record_result_returns_the_category_pre_rating_and_pgn() {
        let mut ratings = RatingSet::default();
        let game = GameState::new();
        let before = ratings.get_category_or_default(RatingCategory::StandardBlitz);

        let recorded = record_result(
            &mut ratings,
            game_result(
                &game,
                TimeControl::Blitz3Plus2,
                Some(GameOutcome::resignation(Color::Black)),
                1800,
            ),
        );

        assert_eq!(recorded.category, RatingCategory::StandardBlitz);
        assert_eq!(recorded.rating_before, before);
        assert_ne!(recorded.rating_after, before);
        assert_eq!(recorded.pgn.time_control, TimeControl::Blitz3Plus2);
    }

    #[test]
    fn session_results_have_no_filesystem_or_download_dependency() {
        let implementation = include_str!("session_results.rs");
        let web_app = include_str!("web.rs");

        let forbidden_calls = [
            ["std::", "fs"].concat(),
            ["save", "_to("].concat(),
            ["load", "_from("].concat(),
            ["write", "_game("].concat(),
        ];
        for forbidden in forbidden_calls {
            assert!(
                !implementation.contains(&forbidden),
                "session result seam must not depend on {forbidden}"
            );
            assert!(
                !web_app.contains(&forbidden),
                "web app must not call or depend on {forbidden}"
            );
        }
        for forbidden in ["localStorage", "indexedDB", "download"] {
            assert!(
                !web_app.contains(forbidden),
                "web app must not use browser persistence or downloads: {forbidden}"
            );
        }
    }
}
