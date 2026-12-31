//! Target-agnostic GUI flow state, toolbar model, result presentation, and
//! the interface shared by native and browser game sessions.

use std::time::Duration;

use eframe::egui::Image;
use shakmaty::{CastlingMode, Chess, Color, Move};

use crate::board::{self, BoardAction, Orientation};
use crate::clock::{Clock, SpeedGroup, TimeControl};
use crate::game::{
    DrawReason, GameOutcome, GameState, PremoveIntent, WinReason, chess960_from_scharnagl,
};
use crate::design;
use crate::rating::{RatingCategory, Score};
use crate::rodent::PersonalitySelection;

/// Rating range offered when the engine declares no usable `UCI_Elo`
/// (the documented default UCI Elo range).
pub const FALLBACK_ELO_BOUNDS: (i64, i64) = (1320, 3190);
/// Default slider value on a fresh install: Lichess Glicko-2 human Elo
/// strength, clamped into the engine-derived slider bounds.
pub const DEFAULT_SELECTED_ELO: i64 = 2000;
/// Calibration anchors pairing FIDE Elo with Lichess Glicko-2 human Elo.
/// Endpoints map FIDE 800..=2800 to Glicko-2 1120..=3190; interior gaps
/// widen smoothly to ~400 around FIDE 2000 and narrow back at the ends.
const FIDE_ELO_ANCHORS: [i64; 11] = [
    800, 1000, 1200, 1400, 1600, 1800, 2000, 2200, 2400, 2600, 2800,
];
const GLICKO2_ANCHORS: [i64; 11] = [
    1120, 1340, 1556, 1770, 1982, 2190, 2396, 2598, 2798, 2996, 3190,
];
/// Shown when an engine completed the handshake without `id name`.
pub const UNKNOWN_ENGINE: &str = "unknown engine";
/// Draw offers are accepted iff the engine's standing evaluation is
/// within this many centipawns of equal and no mate is forced.
pub const DRAW_CP_LIMIT: i32 = 30;
/// The board size the window hugs: the 96-px square cap, all 8 ranks.
pub const BOARD_TARGET_PX: f32 = 8.0 * board::MAX_SQUARE_PX;

/// The GUI-facing surface of one running game session.
pub trait PlayableSession {
    fn game_state(&self) -> &GameState;
    fn game_clock(&self) -> &Clock;
    fn player_color(&self) -> Color;
    fn orientation(&self) -> Orientation;
    fn clock_started(&self) -> bool;
    fn outcome(&self) -> Option<GameOutcome>;
    fn pending_premove(&self) -> Option<PremoveIntent>;
    fn takeback_available(&self) -> bool;
    fn draw_offer_available(&self) -> bool;
    fn flip(&mut self);
    fn take_back(&mut self);
    fn resign(&mut self);
    fn offer_draw(&mut self);
    fn queue_premove(&mut self, intent: PremoveIntent);
    fn clear_premove(&mut self);
    fn on_player_move(&mut self, movement: Move) -> Result<(), String>;
    fn set_status(&mut self, status: Option<String>);

    fn live(&self) -> bool {
        self.outcome().is_none()
    }
}

impl<S: PlayableSession> PlayableSession for Box<S> {
    fn game_state(&self) -> &GameState {
        (**self).game_state()
    }
    fn game_clock(&self) -> &Clock {
        (**self).game_clock()
    }
    fn player_color(&self) -> Color {
        (**self).player_color()
    }
    fn orientation(&self) -> Orientation {
        (**self).orientation()
    }
    fn clock_started(&self) -> bool {
        (**self).clock_started()
    }
    fn outcome(&self) -> Option<GameOutcome> {
        (**self).outcome()
    }
    fn pending_premove(&self) -> Option<PremoveIntent> {
        (**self).pending_premove()
    }
    fn takeback_available(&self) -> bool {
        (**self).takeback_available()
    }
    fn draw_offer_available(&self) -> bool {
        (**self).draw_offer_available()
    }
    fn flip(&mut self) {
        (**self).flip()
    }
    fn take_back(&mut self) {
        (**self).take_back()
    }
    fn resign(&mut self) {
        (**self).resign()
    }
    fn offer_draw(&mut self) {
        (**self).offer_draw()
    }
    fn queue_premove(&mut self, intent: PremoveIntent) {
        (**self).queue_premove(intent)
    }
    fn clear_premove(&mut self) {
        (**self).clear_premove()
    }
    fn on_player_move(&mut self, movement: Move) -> Result<(), String> {
        (**self).on_player_move(movement)
    }
    fn set_status(&mut self, status: Option<String>) {
        (**self).set_status(status)
    }
}

/// The engine's standing evaluation — its latest `info ... score` event
/// (last-known-wins: each score line during a search supersedes the
/// previous). `cp` is from the engine's perspective, and a mate score
/// is decisive whatever the placeholder `cp` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StandingScore {
    /// Centipawns from the engine's perspective.
    pub cp: i32,
    /// Forced mate: positive = the engine mates in `n`, negative = the
    /// engine gets mated in `n`.
    pub mate: Option<i32>,
}

impl StandingScore {
    /// The draw-offer judgment: the engine accepts iff no mate is forced
    /// and its evaluation is within 30cp.
    pub fn accepts_draw_offer(&self) -> bool {
        self.mate.is_none() && self.cp.abs() <= DRAW_CP_LIMIT
    }
}

/// The Glicko score an outcome yields for the player, or `None` when
/// the game was never rated (abandonment).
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

/// A fallen flag decides the game: the flagged side loses on time, or
/// the game is drawn when the opponent cannot mate.
pub fn flag_outcome(position: &Chess, flagged: Color) -> GameOutcome {
    GameOutcome::timeout(position, flagged)
}

/// The rating range the max-rating selector offers: whatever the engine
/// declared as its `UCI_Elo` spin bounds, or the documented fallback
/// when the handshake yielded nothing usable.
pub fn effective_elo_bounds(declared: Option<(i64, i64)>) -> (i64, i64) {
    declared.unwrap_or(FALLBACK_ELO_BOUNDS)
}

/// Clamp a selected rating into `(min, max)`. Hand-rolled instead of
/// `Ord::clamp`, which panics when `min > max`.
pub fn clamp_elo(rating: i64, (min, max): (i64, i64)) -> i64 {
    if rating < min {
        min
    } else if rating > max {
        max
    } else {
        rating
    }
}

/// Interpolate `value` through paired anchor arrays, linearly
/// extrapolating beyond the outer segments so every engine range maps.
fn interpolate_anchors(value: i64, from: &[i64], to: &[i64]) -> i64 {
    let last = from.len() - 1;
    let segment = if value <= from[0] {
        0
    } else if value >= from[last] {
        last - 1
    } else {
        (0..last)
            .find(|&index| value <= from[index + 1])
            .unwrap_or(last - 1)
    };
    let span = (from[segment + 1] - from[segment]) as f64;
    let offset = (value - from[segment]) as f64;
    let rise = (to[segment + 1] - to[segment]) as f64;
    (to[segment] as f64 + (offset / span) * rise).round() as i64
}

/// Convert a FIDE Elo from the engine's `UCI_Elo` scale into the slider's
/// Lichess Glicko-2 human-strength scale.
#[must_use]
pub fn fide_to_glicko(fide_elo: i64) -> i64 {
    interpolate_anchors(fide_elo, &FIDE_ELO_ANCHORS, &GLICKO2_ANCHORS)
}

/// Convert the slider's Lichess Glicko-2 value into FIDE Elo for the
/// engine's `UCI_Elo` option. Callers clamp the result into the engine's
/// declared bounds.
#[must_use]
pub fn glicko_to_fide(glicko_elo: i64) -> i64 {
    interpolate_anchors(glicko_elo, &GLICKO2_ANCHORS, &FIDE_ELO_ANCHORS)
}

/// The slider's Glicko-2 bounds derived from the engine's FIDE `UCI_Elo`
/// bounds, so the slider always spans the engine's full declared range.
#[must_use]
pub fn glicko_slider_bounds((min, max): (i64, i64)) -> (i64, i64) {
    (fide_to_glicko(min), fide_to_glicko(max))
}

/// Engine `id name` with a fallback for engines that never sent one.
pub fn engine_display_name(name: Option<&str>) -> String {
    name.unwrap_or(UNKNOWN_ENGINE).to_owned()
}

/// One clock as `m:ss`, switching to `m:ss.t` under ten seconds.
pub fn clock_display(remaining: &Duration) -> String {
    let secs = remaining.as_secs_f64();
    if secs < 10.0 {
        format!(
            "{}:{:02}.{}",
            (secs / 60.0) as u64,
            (secs % 60.0) as u64,
            ((secs % 1.0) * 10.0) as u64,
        )
    } else {
        let secs = remaining.as_secs();
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// Human name of a shakmaty color.
pub fn color_name(color: Color) -> &'static str {
    match color {
        Color::White => "White",
        Color::Black => "Black",
    }
}

/// The two sides' clock display order for a view: the bottom player's
/// clock first.
pub fn clock_order(orientation: Orientation) -> (Color, Color) {
    match orientation {
        Orientation::White => (Color::White, Color::Black),
        Orientation::Black => (Color::Black, Color::White),
    }
}

/// Which registry result SVG an outcome shows from the player's perspective.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKind {
    TimeoutWin,
    TimeoutLoss,
    Stalemate,
    Agreement,
    OtherDraw,
    MateWin,
    MateLoss,
    ResignationLoss,
}

/// The result symbol matching an outcome from the player's perspective.
/// Abandoned games have no result popup and therefore no symbol.
pub fn result_symbol_kind(outcome: GameOutcome, player_color: Color) -> Option<ResultKind> {
    match outcome {
        GameOutcome::Win {
            winner,
            reason: WinReason::Mate,
        } => Some(if winner == player_color {
            ResultKind::MateWin
        } else {
            ResultKind::MateLoss
        }),
        GameOutcome::Win {
            winner,
            reason: WinReason::Timeout,
        } => Some(if winner == player_color {
            ResultKind::TimeoutWin
        } else {
            ResultKind::TimeoutLoss
        }),
        GameOutcome::Win {
            winner,
            reason: WinReason::Resignation,
        } => Some(if winner == player_color {
            ResultKind::MateWin
        } else {
            ResultKind::ResignationLoss
        }),
        GameOutcome::Draw {
            reason: DrawReason::Stalemate,
        } => Some(ResultKind::Stalemate),
        GameOutcome::Draw {
            reason: DrawReason::Agreed,
        } => Some(ResultKind::Agreement),
        GameOutcome::Draw { .. } => Some(ResultKind::OtherDraw),
        GameOutcome::Abandoned => None,
    }
}

/// The result popup's text line for an outcome, from the player's
/// perspective.
pub fn outcome_headline(outcome: GameOutcome, player_color: Color) -> String {
    match outcome {
        GameOutcome::Abandoned => "Game abandoned".to_owned(),
        GameOutcome::Win { winner, reason } => {
            let verb = if winner == player_color {
                "won"
            } else {
                "lost"
            };
            let how = match reason {
                WinReason::Mate => "by checkmate",
                WinReason::Timeout => "on time",
                WinReason::Resignation => "by resignation",
            };
            format!("You {verb} {how}")
        }
        GameOutcome::Draw { reason } => {
            let how = match reason {
                DrawReason::Stalemate => "by stalemate",
                DrawReason::InsufficientMaterial => "by insufficient material",
                DrawReason::ThreefoldRepetition => "by threefold repetition",
                DrawReason::FiftyMoveRule => "by the fifty-move rule",
                DrawReason::TimeoutInsufficientMaterial => "on time against insufficient material",
                DrawReason::Agreed => "by agreement",
            };
            format!("Drawn {how}")
        }
    }
}

/// The registry SVG of one result symbol.
pub fn result_symbol(kind: ResultKind) -> Image<'static> {
    match kind {
        ResultKind::TimeoutWin => design::result_timeout_win(),
        ResultKind::TimeoutLoss => design::result_timeout(),
        ResultKind::Stalemate => design::result_stalemate(),
        ResultKind::Agreement => design::result_agreement(),
        ResultKind::OtherDraw => design::result_other_draw(),
        ResultKind::MateWin => design::result_mate(),
        ResultKind::MateLoss => design::result_mate_loss(),
        ResultKind::ResignationLoss => design::result_resignation(),
    }
}

// ---------------------------------------------------------------------------
// Toolbar model (pure)
// ---------------------------------------------------------------------------

/// One toolbar icon the window can offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarAction {
    NewGame,
    NewGameChess960,
    Personality,
    Flip,
    TakeBack,
    Resign,
    OfferDraw,
    Prev,
    Next,
}

impl ToolbarAction {
    /// The icon button's tooltip and alt text.
    pub fn tooltip(self) -> &'static str {
        match self {
            ToolbarAction::NewGame => "New Game",
            ToolbarAction::NewGameChess960 => "New Chess960 Game",
            ToolbarAction::Personality => "Rodent Personality",
            ToolbarAction::Flip => "Flip Board",
            ToolbarAction::TakeBack => "Take back",
            ToolbarAction::Resign => "Resign",
            ToolbarAction::OfferDraw => "Offer Draw",
            ToolbarAction::Prev => "Previous position",
            ToolbarAction::Next => "Next position",
        }
    }
}

/// Whether the session's committed profile tile can be offered as a picker.
/// A selection with supported choices but no committed value has no truthful
/// icon to display, so the picker stays hidden until one is available.
pub fn personality_picker_visible<S>(
    screen: &Screen<S>,
    selection: Option<&PersonalitySelection>,
) -> bool {
    matches!(screen, Screen::Start | Screen::Review(_))
        && selection.is_some_and(|selection| {
            !selection.supported().is_empty() && selection.committed().is_some()
        })
}

/// The actions the toolbar offers on a screen, in display order.
pub fn toolbar_offers<S>(screen: &Screen<S>, chess960_enabled: bool) -> &'static [ToolbarAction] {
    match screen {
        Screen::Start if chess960_enabled => {
            &[ToolbarAction::NewGame, ToolbarAction::NewGameChess960]
        }
        Screen::Start => &[ToolbarAction::NewGame],
        Screen::Playing(_) => &[
            ToolbarAction::Flip,
            ToolbarAction::TakeBack,
            ToolbarAction::Resign,
            ToolbarAction::OfferDraw,
        ],
        Screen::Review(_) if chess960_enabled => &[
            ToolbarAction::NewGame,
            ToolbarAction::NewGameChess960,
            ToolbarAction::Prev,
            ToolbarAction::Next,
        ],
        Screen::Review(_) => &[
            ToolbarAction::NewGame,
            ToolbarAction::Prev,
            ToolbarAction::Next,
        ],
    }
}

/// Review keyboard shortcuts: Left steps to the previous position, Right
/// to the next.
pub fn review_key_action(left_pressed: bool, right_pressed: bool) -> Option<ToolbarAction> {
    match (left_pressed, right_pressed) {
        (true, false) => Some(ToolbarAction::Prev),
        (false, true) => Some(ToolbarAction::Next),
        _ => None,
    }
}

/// Whether one offered action is currently actionable.
pub fn action_available<S: PlayableSession>(action: ToolbarAction, screen: &Screen<S>) -> bool {
    match (action, screen) {
        (ToolbarAction::NewGame, Screen::Start | Screen::Review(_)) => true,
        (ToolbarAction::NewGameChess960, Screen::Start | Screen::Review(_)) => true,
        (ToolbarAction::Flip, Screen::Playing(session)) => session.live(),
        (ToolbarAction::TakeBack, Screen::Playing(session)) => session.takeback_available(),
        (ToolbarAction::Resign, Screen::Playing(session)) => session.live(),
        (ToolbarAction::OfferDraw, Screen::Playing(session)) => session.draw_offer_available(),
        (ToolbarAction::Prev, Screen::Review(review)) => review.can_prev(),
        (ToolbarAction::Next, Screen::Review(review)) => review.can_next(),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Screen + overlay state machine
// ---------------------------------------------------------------------------

/// Which screen the window shows.
pub enum Screen<S> {
    Start,
    Playing(Box<S>),
    Review(Box<ReviewState>),
}

/// The modal overlay, if any.
#[derive(Clone, Debug)]
pub enum Overlay {
    None,
    Setup,
    Personality,
    Result(ResultPopup),
}

/// The result popup's data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultPopup {
    pub outcome: GameOutcome,
    pub player_color: Color,
    pub persistence_note: Option<String>,
}

/// The one icon and headline rendered for a result popup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultPresentation {
    pub symbol: ResultKind,
    pub headline: String,
}

/// Build presentation data for completed games.
pub fn result_presentation(popup: &ResultPopup) -> ResultPresentation {
    let symbol = result_symbol_kind(popup.outcome, popup.player_color)
        .expect("abandoned games do not open the result popup");
    ResultPresentation {
        symbol,
        headline: outcome_headline(popup.outcome, popup.player_color),
    }
}

/// The Setup form state.
pub struct SetupState {
    pub tc: TimeControl,
    pub player_color: Color,
    /// Slider value: Lichess Glicko-2 human Elo strength, within
    /// [`glicko_slider_bounds`] of `elo_bounds`.
    pub selected_glicko: i64,
    /// Engine-declared FIDE `UCI_Elo` bounds.
    pub elo_bounds: (i64, i64),
    pub error: Option<String>,
    pub starting: bool,
}

impl SetupState {
    fn new(bounds: (i64, i64)) -> Self {
        let glicko_bounds = glicko_slider_bounds(bounds);
        Self {
            tc: TimeControl::Blitz3Plus2,
            player_color: Color::White,
            selected_glicko: clamp_elo(DEFAULT_SELECTED_ELO, glicko_bounds),
            elo_bounds: bounds,
            error: None,
            starting: false,
        }
    }

    /// The selected Glicko-2 strength converted to FIDE Elo and clamped
    /// into the engine's declared `UCI_Elo` bounds.
    #[must_use]
    pub fn selected_fide_elo(&self) -> i64 {
        clamp_elo(glicko_to_fide(self.selected_glicko), self.elo_bounds)
    }
}

/// A finished game kept for review.
pub struct ReviewState {
    pub game: GameState,
    pub view_ply: usize,
    pub orientation: Orientation,
}

impl ReviewState {
    pub fn from_session(session: &impl PlayableSession) -> Self {
        let plies = session.game_state().uci_history().len();
        Self {
            game: replayed_game_from(session.game_state()),
            view_ply: plies,
            orientation: session.orientation(),
        }
    }

    pub fn plies(&self) -> usize {
        self.game.uci_history().len()
    }

    pub fn can_prev(&self) -> bool {
        self.view_ply > 0
    }

    pub fn can_next(&self) -> bool {
        self.view_ply < self.plies()
    }

    pub fn prev(&mut self) {
        if self.can_prev() {
            self.view_ply -= 1;
        }
    }

    pub fn next(&mut self) {
        if self.can_next() {
            self.view_ply += 1;
        }
    }

    pub fn viewed_position(&self) -> (Chess, Option<(shakmaty::Square, shakmaty::Square)>) {
        self.game.position_at_ply(self.view_ply).unwrap_or_default()
    }
}

/// Replay a recorded game from its retained initial position and castling
/// mode, preserving Chess960 semantics for review and replay.
pub(crate) fn replayed_game_from(source: &GameState) -> GameState {
    let mut game =
        GameState::from_position(source.initial_position().clone(), source.castling_mode());
    for uci in source.uci_history() {
        game.apply_uci(uci)
            .unwrap_or_else(|e| panic!("stored move `{uci}` failed replay: {e}"));
    }
    game
}

/// The window's pure state machine: the screen, the modal overlay and
/// the setup-form state.
pub struct Flow<S> {
    pub screen: Screen<S>,
    pub overlay: Overlay,
    pub setup: SetupState,
    pub selected_start: GameState,
}

impl<S: PlayableSession> Flow<S> {
    /// A fresh flow for an engine with the given effective rating bounds.
    pub fn new(bounds: (i64, i64)) -> Self {
        Self {
            screen: Screen::Start,
            overlay: Overlay::None,
            setup: SetupState::new(bounds),
            selected_start: GameState::new(),
        }
    }

    #[cfg(test)]
    pub fn open_setup(&mut self) {
        self.overlay = Overlay::Setup;
    }

    pub fn select_standard_start(&mut self) {
        self.selected_start = GameState::new();
        self.screen = Screen::Start;
        self.overlay = Overlay::Setup;
    }

    pub fn select_chess960_start(&mut self) {
        self.select_chess960_start_with(|| rand::random_range(0..960));
    }

    pub(crate) fn select_chess960_start_with(&mut self, generate_index: impl FnOnce() -> usize) {
        let index = generate_index();
        let position =
            chess960_from_scharnagl(index).expect("the random Chess960 index is within 0..960");
        self.selected_start = GameState::from_position(position, CastlingMode::Chess960);
        self.screen = Screen::Start;
        self.overlay = Overlay::Setup;
    }

    pub fn cancel_setup(&mut self) {
        if matches!(self.overlay, Overlay::Setup) {
            self.overlay = Overlay::None;
        }
    }

    pub fn apply_start_result(&mut self, result: Result<S, crate::engine::EngineError>) -> bool {
        match result {
            Ok(session) => {
                self.setup.error = None;
                self.screen = Screen::Playing(Box::new(session));
                self.overlay = Overlay::None;
                true
            }
            Err(error) => {
                self.setup.error = Some(error.to_string());
                false
            }
        }
    }

    pub fn game_ended(&mut self, review: ReviewState, popup: ResultPopup) {
        self.screen = Screen::Review(Box::new(review));
        self.overlay = Overlay::Result(popup);
    }

    pub fn dismiss_result(&mut self) {
        if matches!(self.overlay, Overlay::Result(_)) {
            self.overlay = Overlay::None;
        }
    }

    pub fn dismiss_personality(&mut self) {
        if matches!(self.overlay, Overlay::Personality) {
            self.overlay = Overlay::None;
        }
    }

    pub fn playing_session_mut(&mut self) -> Option<&mut S> {
        match &mut self.screen {
            Screen::Playing(session) => Some(session),
            _ => None,
        }
    }

    /// Apply one toolbar click to the state below.
    pub fn apply_toolbar(&mut self, action: ToolbarAction) {
        match action {
            ToolbarAction::NewGame => self.select_standard_start(),
            ToolbarAction::NewGameChess960 => self.select_chess960_start(),
            ToolbarAction::Personality => {
                if matches!(self.screen, Screen::Start | Screen::Review(_)) {
                    self.overlay = Overlay::Personality;
                }
            }
            ToolbarAction::Flip => {
                if let Some(session) = self.playing_session_mut() {
                    session.flip();
                }
            }
            ToolbarAction::TakeBack => {
                if let Some(session) = self.playing_session_mut() {
                    session.take_back();
                }
            }
            ToolbarAction::Resign => {
                if let Some(session) = self.playing_session_mut() {
                    session.resign();
                }
            }
            ToolbarAction::OfferDraw => {
                if let Some(session) = self.playing_session_mut() {
                    session.offer_draw();
                }
            }
            ToolbarAction::Prev => {
                if let Screen::Review(review) = &mut self.screen {
                    review.prev();
                }
            }
            ToolbarAction::Next => {
                if let Screen::Review(review) = &mut self.screen {
                    review.next();
                }
            }
        }
    }

    /// Apply one board action to the playing session. Returns whether the
    /// frame should repaint immediately.
    pub fn apply_board_action(&mut self, action: BoardAction) -> bool {
        let Some(session) = self.playing_session_mut() else {
            return false;
        };
        match action {
            BoardAction::MovePlayed(movement) => match session.on_player_move(movement) {
                Ok(()) => true,
                Err(error) => {
                    session.set_status(Some(format!("move rejected: {error}")));
                    false
                }
            },
            BoardAction::PremoveQueued(intent) => {
                session.queue_premove(intent);
                true
            }
            BoardAction::PremoveCancelled => {
                session.clear_premove();
                true
            }
            BoardAction::None => false,
        }
    }
}
