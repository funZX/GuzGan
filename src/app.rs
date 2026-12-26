//! Application state machine and top-level UI.
//!
//! Structure — GUI-free logic strictly separated from the egui shell so
//! the pure parts are headless-testable without a window:
//! * **Boot** — [`resolve_boot_paths`] (XDG locations) and [`boot_load`]
//!   (load-or-create config plus ratings); every failure becomes
//!   [`BootError`] data for the startup error UI, never a panic.
//! * **Pure decisions** — [`effective_elo_bounds`] (the engine's declared
//!   `UCI_Elo` bounds, or the documented fallback), [`clamp_elo`],
//!   [`StandingScore`] (the draw-offer judgment),
//!   [`outcome_score`] (the Glicko score an end yields),
//!   [`result_symbol_kind`]/[`outcome_headline`] (the result popup) and
//!   the [`Flow`] transitions.
//! * **Game flow** — [`GameSession`] is one running game as pure state:
//!   the shakmaty game, the FIDE clock, the player's color, the engine
//!   handle, the view orientation, the standing evaluation and a status
//!   line — no egui types anywhere, so the headless tests drive the
//!   exact object the window renders. Its methods are the whole turn
//!   loop ([`GameSession::on_player_move`],
//!   [`GameSession::on_engine_event`], [`GameSession::on_tick`]) plus
//!   the icon-row actions (flip/takeback/resign/draw).
//! * **End of game** — [`finish_game`] routes each completed result to its
//!   variant-and-speed Glicko-2 category, persists the ratings,
//!   writes the PGN and builds the [`Report`]; a still-live session
//!   reaching it (only via the exit path) is abandoned: `Result *`, no
//!   rating change. The window runs this seam AT GAME END, before the
//!   result popup shows — so the PGN exists by the time the user presses
//!   OK, and closing the app with the popup open never loses the game.
//! * **State machine** — [`Flow`] (GUI-free, pinned by headless tests):
//!   the [`Screen`] is `Start | Playing | Review` and the [`Overlay`]
//!   is the one modal popup — the window is THE SIMPLEST POSSIBLE: the
//!   board plus an icon toolbar strip; New Game opens the Setup popup
//!   (time control, color as the two king images, max rating), the
//!   game's end opens the Result popup over the final position, and OK
//!   dismisses it into Review, where Prev/Next browse the just-played
//!   game through the pure
//!   [`position_at_ply`](crate::game::GameState::position_at_ply)
//!   helper. The setup popup shows the selected mode's Blitz and Rapid
//!   ratings; persisted category data also feeds PGN headers.
//! * **GUI shell** — [`GuiApp`], the eframe [`App`](eframe::App) impl
//!   wiring `logic()`/`ui()` to the flow, plus one small rendering
//!   function per screen strip and popup.
//!
//! ## Engine events, clock accounting and repaints
//!
//! `engine.rs` is deliberately GUI-free: its reader thread forwards
//! protocol lines over an `mpsc` channel but cannot wake the UI. This
//! module closes that gap per the background-threads guidance. A
//! forwarder thread shares the engine behind an `Arc<Mutex>` — an
//! `mpsc::Receiver` is `!Sync`, so a mutex is the only way a second
//! thread may poll the channel — forwards every event into an
//! app-owned queue and calls `ctx.request_repaint()` per message: the
//! UI thread wakes the moment the engine speaks, even fully idle.
//! `logic()` drains the forwarded queue with `try_recv` every frame
//! and does no painting; while a game is live it schedules the ~10 Hz
//! repaint cadence. The forwarder holds the lock only in bounded
//! nonblocking polls and sleeps between them without the lock, so the
//! engine request worker is not held behind a channel wait.
//!
//! Clocks: `logic()` measures each frame as the delta of egui's input
//! time and hands it to [`GameSession::on_tick`], which ticks the
//! ACTIVE side — whoever is to move, engine included, so a stalled
//! engine eventually loses on time exactly like a slow player. When the
//! engine's reply arrives, the measured `go` → `bestmove` wall time
//! settles its clock authoritatively: whatever the frame ticking has
//! already deducted is not charged twice (see
//! [`GameSession::settle_engine_clock`]).

use std::fmt;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Color32, Frame, Image, RichText, Sense, StrokeKind, Stroke, Ui, Vec2};
use shakmaty::{CastlingMode, Chess, Color, Move, Role, Square};

use crate::board::{self, BoardAction, Orientation};
use crate::clock::{self, BookDepth, Clock, SpeedGroup, TimeControl};
use crate::config::{self, Config, ConfigError};
use crate::engine::{EngineClockTimes, EngineError, EngineEvent, UciEngine};
use crate::game::{
    DrawReason, GameError, GameOutcome, GameState, PremoveIntent, TakebackError, WinReason,
    chess960_from_scharnagl,
};
use crate::pgn::{self, PgnGame, PgnVariant};
use crate::polyglot::PolyglotBook;
use crate::pieces;
use crate::rating::{Glicko2, RatingCategory, RatingError, RatingSet, Score};
use crate::sound::SoundPlayer;
use crate::style;

#[path = "layout.rs"]
mod layout;
use self::layout::LayoutMetrics;

/// Rating range offered when the engine declares no usable `UCI_Elo`
/// (the documented default UCI Elo range).
const FALLBACK_ELO_BOUNDS: (i64, i64) = (1320, 3190);
/// Max rating selected on a fresh install, clamped into the bounds.
const DEFAULT_SELECTED_ELO: i64 = 2000;
/// Maximum delay between nonblocking engine-event polls. The forwarder
/// never holds the engine mutex while waiting for this interval.
const FORWARD_POLL: Duration = Duration::from_millis(50);
/// Live-game repaint cadence per the immediate-mode repaint guidance.
const LIVE_REPAINT: Duration = Duration::from_millis(100);
/// Shown when an engine completed the handshake without `id name`.
const UNKNOWN_ENGINE: &str = "unknown engine";
/// Draw offers are accepted iff the engine's standing evaluation is
/// within this many centipawns of equal and no mate is forced (user
/// decision 8).
const DRAW_CP_LIMIT: i32 = 30;
/// Side length of the result popup's symbol, in px.
const RESULT_SYMBOL_PX: f32 = 160.0;
/// Content width of the setup popup, in px.
const SETUP_POPUP_PX: f32 = 340.0;
/// Font size of the time-control choices in the setup popup.
const SETUP_TIME_CONTROL_TEXT_PX: f32 = 18.0;
/// Fixed width of each time-control button so all four fit in the popup.
const SETUP_TIME_CONTROL_WIDTH_PX: f32 = 72.0;
/// Height of the time-control buttons.
const SETUP_TIME_CONTROL_HEIGHT_PX: f32 = 40.0;
/// Font size of the compact variant rating labels above the time controls.
const SETUP_RATING_LABEL_TEXT_PX: f32 = 13.0;
/// Height reserved for one rating label row.
const SETUP_RATING_LABEL_HEIGHT_PX: f32 = 18.0;
/// Gap between the rating labels and their time controls, in px.
const SETUP_RATING_LABEL_GAP_PX: f32 = 4.0;
/// Horizontal margin around the rating slider, in px.
const SETUP_SLIDER_MARGIN_PX: f32 = 10.0;
/// Content width of the result popup, in px.
const RESULT_POPUP_PX: f32 = 320.0;
/// Vertical rhythm between the popup's sections, in px.
const POPUP_GAP: f32 = 12.0;
/// Edge of one color-choice king tile in the setup popup, in px.
const KING_TILE_PX: f32 = 96.0;
/// Inset keeping the king art off its tile's border, in px.
const KING_TILE_INSET: f32 = 8.0;
/// Gap between the two clock tiles and before them after the icons, px.
const CLOCK_GAP_PX: f32 = 8.0;
/// Right inset for the clock group, so both clocks sit slightly left of the edge.
const CLOCK_RIGHT_INSET_PX: f32 = 2.0;
/// The board size the window hugs: the 96-px square cap, all 8 ranks.
const BOARD_TARGET_PX: f32 = 8.0 * board::MAX_SQUARE_PX;
/// Ignore sub-point differences from viewport rounding and panel layout.
const WINDOW_SIZE_TOLERANCE_PX: f32 = 1.0;
/// Persist only geometry that the config schema can safely restore.
const MIN_SAVED_WINDOW_SCALE: f32 = 0.5;
const MAX_SAVED_WINDOW_SCALE: f32 = 1.5;
const MAX_SAVED_WINDOW_POSITION: f32 = 1_000_000.0;
const RESIZE_SETTLE_REPAINT_LIMIT: u8 = 4;
const RESIZE_SETTLE_REPAINT_DELAY: Duration = Duration::from_millis(32);
/// Dedicated hit target at the one supported app-provided resize corner.
pub(crate) const RESIZE_GRIP_SIZE_PX: f32 = 20.0;

/// Baseline content plus only the fixed titlebar and southeast grip. The
/// central panel has zero margin, so fitting adds no blank space.
fn app_layout_metrics() -> LayoutMetrics {
    LayoutMetrics {
        board_extent: BOARD_TARGET_PX,
        toolbar_height: style::ICON_BUTTON_PX,
        horizontal_inset: 0.0,
        vertical_inset: style::TITLEBAR_HEIGHT_PX + RESIZE_GRIP_SIZE_PX,
    }
}

/// Horizontal titlebar regions at the current viewport width. Keeping the
/// control slots fixed and allowing the drag surface to take the remainder
/// makes their placement stable for the later viewport-command handlers.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TitlebarRegions {
    drag_width: f32,
    controls_width: f32,
    control_button_width: f32,
    title_center_x: f32,
}

fn titlebar_regions(available_width: f32) -> TitlebarRegions {
    let width = if available_width.is_finite() {
        available_width.max(0.0)
    } else {
        0.0
    };
    let controls_width =
        width.min(2.0 * style::TITLEBAR_CONTROL_BUTTON_WIDTH_PX);
    TitlebarRegions {
        drag_width: width - controls_width,
        controls_width,
        control_button_width: controls_width / 2.0,
        title_center_x: width / 2.0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewportObservation {
    Unchanged,
    FitAcknowledged,
    IndependentResize,
}

/// Retain a fit request while the viewport is stationary, acknowledge it
/// when the observed size reaches its target, and discard it after any
/// unrelated viewport change.
fn observe_viewport_size(
    pending_fit_size: &mut Option<Vec2>,
    previous_viewport_size: &mut Option<Vec2>,
    viewport_size: Vec2,
) -> ViewportObservation {
    let changed = previous_viewport_size.is_some_and(|previous| {
        (viewport_size - previous).abs().max_elem() > WINDOW_SIZE_TOLERANCE_PX
    });
    let acknowledged = pending_fit_size.is_some_and(|requested| {
        (viewport_size - requested).abs().max_elem() <= WINDOW_SIZE_TOLERANCE_PX
    });

    if acknowledged || changed {
        *pending_fit_size = None;
    }
    *previous_viewport_size = Some(viewport_size);

    if acknowledged {
        ViewportObservation::FitAcknowledged
    } else if changed {
        ViewportObservation::IndependentResize
    } else {
        ViewportObservation::Unchanged
    }
}

/// EGL/X11 can present a resized frame into the previous drawable until the
/// next swap reallocates it. One follow-up frame after any viewport size
/// change lets that swap fill the newly exposed strip.
fn viewport_size_changed_since_last_frame(previous: &mut Option<Vec2>, current: Vec2) -> bool {
    let changed = previous
        .is_some_and(|previous| (current - previous).abs().max_elem() > WINDOW_SIZE_TOLERANCE_PX);
    *previous = Some(current);
    changed
}

/// Keep content-fit corrections out of a user-controlled Linux resize.
/// Once the gesture begins, the chosen window geometry is authoritative;
/// responsive layout still scales content to whichever axis is tighter.
fn request_content_fit(
    ctx: &egui::Context,
    pending_fit_size: &mut Option<Vec2>,
    previous_viewport_size: &mut Option<Vec2>,
    viewport_size: Vec2,
    desired_size: Vec2,
    suppress_correction: bool,
) {
    observe_viewport_size(pending_fit_size, previous_viewport_size, viewport_size);
    if suppress_correction {
        *pending_fit_size = None;
        return;
    }

    let needs_correction =
        (viewport_size - desired_size).abs().max_elem() > WINDOW_SIZE_TOLERANCE_PX;
    let request_is_new = pending_fit_size.is_none_or(|requested| {
        (desired_size - requested).abs().max_elem() > WINDOW_SIZE_TOLERANCE_PX
    });
    if needs_correction && request_is_new {
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(desired_size));
        *pending_fit_size = Some(desired_size);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ResizeFit {
    size: Vec2,
    scale: f32,
}

fn resize_fit_for_size(size: Vec2) -> ResizeFit {
    let fit = layout::responsive_layout(size.x, size.y, app_layout_metrics());
    ResizeFit {
        size: Vec2::new(fit.target_width, fit.target_height),
        scale: fit.scale,
    }
}

fn take_resize_settle_repaint(remaining: &mut u8) -> bool {
    if *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    true
}

fn request_resize_settle_repaint(ctx: &egui::Context, remaining: &mut u8) {
    if take_resize_settle_repaint(remaining) {
        ctx.request_repaint_after(RESIZE_SETTLE_REPAINT_DELAY);
    }
}

/// Submit exactly one tight-fit request on release, then leave that target
/// authoritative until the viewport acknowledges it.
fn request_resize_aware_fit(
    ctx: &egui::Context,
    drag_state: &mut ResizeDragState,
    pending_fit_size: &mut Option<Vec2>,
    previous_viewport_size: &mut Option<Vec2>,
    viewport_size: Vec2,
    desired_size: Vec2,
) -> Option<f32> {
    if let Some(release_fit) = drag_state.release_fit.take() {
        drag_state.settling_fit = Some(release_fit.size);
        drag_state.settling_repaints_remaining = RESIZE_SETTLE_REPAINT_LIMIT;
        *pending_fit_size = Some(release_fit.size);
        *previous_viewport_size = Some(viewport_size);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(release_fit.size));
        request_resize_settle_repaint(
            ctx,
            &mut drag_state.settling_repaints_remaining,
        );
        return Some(release_fit.scale);
    }

    if let Some(target) = drag_state.settling_fit {
        let acknowledged = (viewport_size - target).abs().max_elem()
            <= WINDOW_SIZE_TOLERANCE_PX;
        if !acknowledged {
            *previous_viewport_size = Some(viewport_size);
            request_resize_settle_repaint(
                ctx,
                &mut drag_state.settling_repaints_remaining,
            );
            return None;
        }
        drag_state.settling_fit = None;
        drag_state.settling_repaints_remaining = 0;
        *pending_fit_size = None;
    }

    request_content_fit(
        ctx,
        pending_fit_size,
        previous_viewport_size,
        viewport_size,
        desired_size,
        drag_state.held_on_grip,
    );
    None
}

/// Read a restorable window state from egui's monitor-space logical points.
/// Both rectangles are required: without the content size there is no
/// confirmed live geometry, and without the outer rect the saved position
/// would not match the coordinate used during startup restoration.
fn capture_window_state(
    viewport: &egui::ViewportInfo,
    scale: f32,
) -> Option<config::WindowState> {
    let inner_rect = viewport.inner_rect?;
    let outer_rect = viewport.outer_rect?;
    let size = inner_rect.size();
    if !size.x.is_finite()
        || !size.y.is_finite()
        || size.x <= 0.0
        || size.y <= 0.0
        || !scale.is_finite()
        || !(MIN_SAVED_WINDOW_SCALE..=MAX_SAVED_WINDOW_SCALE).contains(&scale)
    {
        return None;
    }

    let position = [outer_rect.min.x, outer_rect.min.y];
    if position.iter().any(|coordinate| {
        !coordinate.is_finite() || coordinate.abs() > MAX_SAVED_WINDOW_POSITION
    }) {
        return None;
    }

    Some(config::WindowState {
        scale,
        outer_position: [position[0].round() as i32, position[1].round() as i32],
    })
}

/// Keep the latest valid geometry; transiently missing viewport information
/// must not erase a state captured in an earlier frame.
fn update_window_state(
    latest: &mut Option<config::WindowState>,
    viewport: &egui::ViewportInfo,
    scale: f32,
) {
    if let Some(state) = capture_window_state(viewport, scale) {
        *latest = Some(state);
    }
}

/// Avoid touching config.toml at all if no valid live geometry was observed.
fn persist_captured_window_state(
    path: &std::path::Path,
    state: Option<config::WindowState>,
) -> Result<(), ConfigError> {
    if let Some(state) = state {
        config::save_window_state(path, state)?;
    }
    Ok(())
}
/// Font size of one clock readout at the baseline layout scale.
const CLOCK_TEXT_PX: f32 = 20.0;
/// Fixed minimum width of one clock tile, so digits never jitter it.
const CLOCK_TILE_WIDTH_PX: f32 = 88.0;
/// Clock tile height, 4px shorter than the toolbar icons.
const CLOCK_TILE_HEIGHT_PX: f32 = style::ICON_BUTTON_PX - 4.0;

fn clock_tile_size(scale: f32) -> Vec2 {
    Vec2::new(CLOCK_TILE_WIDTH_PX * scale, CLOCK_TILE_HEIGHT_PX * scale)
}

fn clock_gap(scale: f32) -> f32 {
    CLOCK_GAP_PX * scale
}

fn clock_group_leading_space(available_width: f32, group_width: f32, scale: f32) -> f32 {
    (available_width - group_width - CLOCK_RIGHT_INSET_PX * scale).max(0.0)
}

fn clock_font_size(scale: f32) -> f32 {
    CLOCK_TEXT_PX * scale
}

// ---------------------------------------------------------------------------
// Boot: paths, config + ratings load, handoff to the window
// ---------------------------------------------------------------------------

/// The three XDG locations GuzGan reads and writes. Passed around as a
/// value so tests can inject temp directories instead of the real
/// config dir (paths are never ambient below `resolve_boot_paths`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootPaths {
    /// `config_dir()/config.toml` — load-or-create target.
    pub config_file: PathBuf,
    /// `cache_dir()/games/` — one PGN per finished game.
    pub games_dir: PathBuf,
    /// `cache_dir()/rating_categories.json` — four independent rating categories.
    pub rating_file: PathBuf,
}

/// Everything a successful pre-window boot gathered: config and ratings
/// from disk plus the handshaked engine.
#[derive(Debug, Clone, PartialEq)]
pub struct BootData {
    /// Parsed (and possibly just created) configuration.
    pub config: Config,
    /// Per-time-control ratings — defaults until a game is rated.
    pub ratings: RatingSet,
}

/// Fully successful boot, flattened for [`GuiApp::new`]. The engine's
/// `id name` is not carried here: the PGN headers take it from each
/// session, where [`start_session`] records it fresh at game start.
pub struct ReadyBoot {
    /// Parsed (and possibly just created) configuration.
    pub config: Config,
    /// Per-time-control ratings (defaults until the first game is rated).
    pub ratings: RatingSet,
    /// Handshaked engine; shared with the forwarder thread via `Arc<Mutex>`.
    pub engine: UciEngine,
    /// Validated optional opening book loaded before the UI starts.
    pub opening_book: Option<Arc<PolyglotBook>>,
    /// XDG locations the game flow saves into.
    pub paths: BootPaths,
}

/// The boot handoff consumed by eframe's app-creator closure: everything
/// the GUI needs, or the human-readable reason it cannot start.
pub enum Boot {
    /// Config, ratings, engine and paths are all up; the window runs the
    /// real state machine. Boxed — `ReadyBoot` dwarfs the failure arm,
    /// and the boot value is moved once, not copied around.
    Ready(Box<ReadyBoot>),
    /// A pre-window step failed; the window opens on the error UI.
    Failed(String),
}

/// Failures of the config/rating load step of the boot sequence.
/// Hand-rolled (no thiserror) to keep the dependency tree minimal;
/// messages are human-readable because they end up in the error UI.
#[derive(Debug)]
pub enum BootError {
    /// The config file could not be read, parsed or validated.
    Config(ConfigError),
    /// The rating file exists but is not parseable. Deliberately an
    /// error rather than a silent reset: throwing a player's ratings
    /// away would be data loss (delete the file to start fresh).
    Rating(RatingError),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "{error}"),
            Self::Rating(error) => write!(f, "could not load the rating file: {error}"),
        }
    }
}

impl std::error::Error for BootError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Config(error) => Some(error),
            Self::Rating(error) => Some(error),
        }
    }
}

impl From<ConfigError> for BootError {
    fn from(error: ConfigError) -> Self {
        Self::Config(error)
    }
}

impl From<RatingError> for BootError {
    fn from(error: RatingError) -> Self {
        Self::Rating(error)
    }
}

/// The XDG locations for this machine: config file, games dir and rating
/// file. The only place the environment is read for paths; everything
/// downstream takes [`BootPaths`] as a value.
pub fn resolve_boot_paths() -> Result<BootPaths, ConfigError> {
    Ok(BootPaths {
        config_file: config::config_path()?,
        games_dir: config::games_dir()?,
        rating_file: config::category_rating_file()?,
    })
}

/// Load-or-create the config, then load the ratings. A missing rating
/// file is normal (no rated game yet) and yields defaults; a present
/// but broken one is an error so no rating is ever silently discarded.
pub fn boot_load(paths: &BootPaths) -> Result<BootData, BootError> {
    let config = config::load_or_create_config(&paths.config_file)?;
    let ratings = match RatingSet::load_from(&paths.rating_file) {
        Ok(ratings) => ratings,
        Err(RatingError::Io(error)) if error.kind() == ErrorKind::NotFound => {
            RatingSet::default()
        }
        Err(error) => return Err(BootError::Rating(error)),
    };
    Ok(BootData { config, ratings })
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// The rating range the max-rating selector offers: whatever the engine
/// declared as its `UCI_Elo` spin bounds, or the documented fallback
/// when the handshake yielded nothing usable.
pub fn effective_elo_bounds(declared: Option<(i64, i64)>) -> (i64, i64) {
    declared.unwrap_or(FALLBACK_ELO_BOUNDS)
}

/// Clamp a selected rating into `(min, max)`. Hand-rolled instead of
/// `Ord::clamp`, which panics when `min > max` — a broken engine
/// declaration must never take the app down, and the documented behavior
/// (matching `engine.rs`) is to prefer the minimum.
pub fn clamp_elo(rating: i64, (min, max): (i64, i64)) -> i64 {
    if rating < min {
        min
    } else if rating > max {
        max
    } else {
        rating
    }
}

/// Engine `id name` with a fallback for engines that never sent one.
pub fn engine_display_name(name: Option<&str>) -> String {
    name.unwrap_or(UNKNOWN_ENGINE).to_owned()
}

/// One clock as `m:ss`, switching to `m:ss.t` under ten seconds so the
/// final moments stay readable while a flag is approaching.
fn clock_display(remaining: &Duration) -> String {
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
fn color_name(color: Color) -> &'static str {
    match color {
        Color::White => "White",
        Color::Black => "Black",
    }
}

/// The two sides' clock display order for a view: the bottom player's
/// clock first — the player reads their own clock nearest the board
/// bottom, and the Flip Board toggle re-orders accordingly.
fn clock_order(orientation: Orientation) -> (Color, Color) {
    match orientation {
        Orientation::White => (Color::White, Color::Black),
        Orientation::Black => (Color::Black, Color::White),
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
    /// The draw-offer judgment (user decision 8): the engine accepts
    /// iff no mate is forced and its evaluation is within 30cp.
    pub fn accepts_draw_offer(&self) -> bool {
        self.mate.is_none() && self.cp.abs() <= DRAW_CP_LIMIT
    }
}

/// The Glicko score an outcome yields for the player, or `None` when
/// the game was never rated (abandonment).
fn outcome_score(outcome: GameOutcome, player_color: Color) -> Option<Score> {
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
/// The selected `TimeControl` itself remains untouched for clock and PGN use.
fn rating_category_for(game: &GameState, tc: TimeControl) -> RatingCategory {
    match (game.castling_mode(), tc.speed_group()) {
        (CastlingMode::Standard, SpeedGroup::Blitz) => RatingCategory::StandardBlitz,
        (CastlingMode::Standard, SpeedGroup::Rapid) => RatingCategory::StandardRapid,
        (CastlingMode::Chess960, SpeedGroup::Blitz) => RatingCategory::Chess960Blitz,
        (CastlingMode::Chess960, SpeedGroup::Rapid) => RatingCategory::Chess960Rapid,
    }
}

/// A fallen flag decides the game: the flagged side loses on time, or
/// the game is drawn when the opponent cannot mate (game.rs's
/// lichess-style material approximation).
fn flag_outcome(position: &Chess, flagged: Color) -> GameOutcome {
    GameOutcome::timeout(position, flagged)
}

/// Which registry result SVG an outcome shows from the player's perspective.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKind {
    /// The gold clock, for a win on time.
    TimeoutWin,
    /// The red clock, for a loss on time.
    TimeoutLoss,
    /// The scales, for stalemate.
    Stalemate,
    /// The handshake, for a draw by agreement.
    Agreement,
    /// The half-and-half plaque, for every other draw reason.
    OtherDraw,
    /// The gold crown, for a checkmate win or engine resignation.
    MateWin,
    /// The tilted red crown, for a checkmate loss.
    MateLoss,
    /// The white flag, for a player resignation.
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
            // An engine resignation has no distinct asset; use the crown.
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
            let verb = if winner == player_color { "won" } else { "lost" };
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
                DrawReason::TimeoutInsufficientMaterial => {
                    "on time against insufficient material"
                }
                DrawReason::Agreed => "by agreement",
            };
            format!("Drawn {how}")
        }
    }
}

/// The registry SVG of one result symbol.
fn result_symbol(kind: ResultKind) -> Image<'static> {
    match kind {
        ResultKind::TimeoutWin => pieces::result_timeout_win(),
        ResultKind::TimeoutLoss => pieces::result_timeout(),
        ResultKind::Stalemate => pieces::result_stalemate(),
        ResultKind::Agreement => pieces::result_agreement(),
        ResultKind::OtherDraw => pieces::result_other_draw(),
        ResultKind::MateWin => pieces::result_mate(),
        ResultKind::MateLoss => pieces::result_mate_loss(),
        ResultKind::ResignationLoss => pieces::result_resignation(),
    }
}

// ---------------------------------------------------------------------------
// Toolbar model (pure)
// ---------------------------------------------------------------------------

/// One toolbar icon the window can offer. The toolbar renders exactly
/// the actions of the active screen; [`action_available`] decides
/// whether each is actionable (icons grey out at their bounds instead
/// of vanishing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarAction {
    /// New Game — opens the Setup popup (Start and Review only).
    NewGame,
    /// Chess960 New Game — chooses a fresh starting position.
    NewGameChess960,
    /// Flip Board (Playing only).
    Flip,
    /// Take back (Playing, the player's turn only).
    TakeBack,
    /// Resign (Playing only).
    Resign,
    /// Offer Draw (Playing, the player's turn only, once the engine's
    /// first evaluation arrived).
    OfferDraw,
    /// Previous position (Review only).
    Prev,
    /// Next position (Review only).
    Next,
}

impl ToolbarAction {
    /// The icon button's tooltip and alt text.
    pub fn tooltip(self) -> &'static str {
        match self {
            ToolbarAction::NewGame => "New Game",
            ToolbarAction::NewGameChess960 => "New Chess960 Game",
            ToolbarAction::Flip => "Flip Board",
            ToolbarAction::TakeBack => "Take back",
            ToolbarAction::Resign => "Resign",
            ToolbarAction::OfferDraw => "Offer Draw",
            ToolbarAction::Prev => "Previous position",
            ToolbarAction::Next => "Next position",
        }
    }
}

/// The actions the toolbar offers on a screen, in display order. The
/// Chess960 action is omitted entirely when disabled in config and while
/// playing, matching the Standard New Game action.
pub fn toolbar_offers(screen: &Screen, chess960_enabled: bool) -> &'static [ToolbarAction] {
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
/// to the next. Pressing both (or neither) is not a navigation request.
fn review_key_action(left_pressed: bool, right_pressed: bool) -> Option<ToolbarAction> {
    match (left_pressed, right_pressed) {
        (true, false) => Some(ToolbarAction::Prev),
        (false, true) => Some(ToolbarAction::Next),
        _ => None,
    }
}

/// Whether one offered action is currently actionable — the pure
/// availability model the toolbar renders from.
pub fn action_available(action: ToolbarAction, screen: &Screen) -> bool {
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

/// Which screen the window shows. The variants without data keep their
/// state in [`Flow`]; the data-carrying ones own everything a phase
/// needs.
pub enum Screen {
/// The selected initial position, view-only; the toolbar offers New Game.
    Start,
    /// A running game. Boxed — the session dwarfs the other variants and
    /// keeps the screen enum cheap to move.
    Playing(Box<GameSession>),
    /// A finished game kept on the board for browsing: the final
    /// position, navigable ply by ply (view-only).
    Review(Box<ReviewState>),
}

/// The modal overlay, if any — the one popup the window shows over the
/// screen below it (the board keeps rendering underneath, dimmed and
/// non-interactive behind the backdrop).
#[derive(Clone, Debug)]
pub enum Overlay {
    /// No popup.
    None,
    /// The New Game setup form (over Start or Review).
    Setup,
    /// The just-finished game's result (over Review).
    Result(ResultPopup),
}

/// The result popup's data — the symbol/headline inputs plus any
/// persistence failure worth showing under the OK button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultPopup {
    /// Result and termination of the finished game.
    pub outcome: GameOutcome,
    /// The side the human played (the headline speaks from their view).
    pub player_color: Color,
    /// Human-readable persistence failures (rating save, PGN write) —
    /// the game is over and saved either way; the popup surfaces them.
    pub persistence_note: Option<String>,
}

impl ResultPopup {
    /// The popup data of a finished game's [`Report`].
    fn from_report(report: &Report) -> Self {
        Self {
            outcome: report.outcome,
            player_color: report.player_color,
            persistence_note: report.persistence_note.clone(),
        }
    }
}

/// The one icon and headline rendered for a result popup.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ResultPresentation {
    symbol: ResultKind,
    headline: String,
}

/// Build presentation data for completed games. Abandoned games never
/// open this popup, so every valid popup must have a result symbol.
fn result_presentation(popup: &ResultPopup) -> ResultPresentation {
    let symbol = result_symbol_kind(popup.outcome, popup.player_color)
        .expect("abandoned games do not open the result popup");
    ResultPresentation {
        symbol,
        headline: outcome_headline(popup.outcome, popup.player_color),
    }
}

/// The Setup form state. No egui types — the transition logic is pure
/// and headless-testable.
pub struct SetupState {
    /// Selected time control (one of the four offered).
    pub tc: TimeControl,
    /// The side the human plays this game, chosen by clicking one of
    /// the two king images.
    pub player_color: Color,
    /// Selected max engine rating; always inside `elo_bounds`.
    pub max_elo: i64,
    /// Effective `UCI_Elo` bounds backing the max-rating selector.
    pub elo_bounds: (i64, i64),
    /// Last game-start refusal, shown inside the popup until the next
    /// successful start.
    pub error: Option<String>,
    /// A game start is in flight on the worker thread: the popup stays
    /// open with its buttons disabled until the result arrives through
    /// [`GuiApp`]'s start channel.
    pub starting: bool,
}

impl SetupState {
    /// Fresh selections for an engine with the given effective bounds.
    fn new(bounds: (i64, i64)) -> Self {
        Self {
            tc: TimeControl::Blitz3Plus2,
            player_color: Color::White,
            max_elo: clamp_elo(DEFAULT_SELECTED_ELO, bounds),
            elo_bounds: bounds,
            error: None,
            starting: false,
        }
    }
}

/// A finished game kept for review: the whole game replayed from its
/// UCI history (so every ply is browsable), which ply the view shows,
/// and the orientation the game used — kept, as the whole window is.
pub struct ReviewState {
    /// The finished game — positions navigable via
    /// [`GameState::position_at_ply`](crate::game::GameState::position_at_ply).
    pub game: GameState,
    /// Which ply the view shows, `0..=plies`; the review starts at the
    /// final ply.
    pub view_ply: usize,
    /// The board orientation the game used.
    pub orientation: Orientation,
}

impl ReviewState {
    /// The review snapshot of a finished session: the game replayed
    /// from its UCI history ([`finish_game`] consumes the session, so
    /// the review holds its own record), the view at the final ply.
    fn from_session(session: &GameSession) -> Self {
        let plies = session.game.uci_history().len();
        Self {
            game: replayed_game_from(&session.game),
            view_ply: plies,
            orientation: session.orientation,
        }
    }

    /// How many plies the reviewed game holds.
    pub fn plies(&self) -> usize {
        self.game.uci_history().len()
    }

    /// Whether Prev has an earlier position to show.
    pub fn can_prev(&self) -> bool {
        self.view_ply > 0
    }

    /// Whether Next has a later position to show.
    pub fn can_next(&self) -> bool {
        self.view_ply < self.plies()
    }

    /// Step back one ply (refuses at the start).
    pub fn prev(&mut self) {
        if self.can_prev() {
            self.view_ply -= 1;
        }
    }

    /// Step forward one ply (refuses at the end).
    pub fn next(&mut self) {
        if self.can_next() {
            self.view_ply += 1;
        }
    }

    /// The position and last-move overlay the view shows. The view ply
    /// is bounded by construction (prev/next refuse out-of-range moves),
    /// so this always resolves; the default arm is purely defensive.
    pub fn viewed_position(&self) -> (Chess, Option<(Square, Square)>) {
        self.game.position_at_ply(self.view_ply).unwrap_or_default()
    }
}

/// The window's pure state machine: the screen, the modal overlay and
/// the setup-form state. [`GuiApp`] owns one and delegates every
/// transition here — GUI-free, so the headless tests pin the exact
/// transitions the window performs.
pub struct Flow {
    /// The active screen.
    pub screen: Screen,
    /// The modal overlay, if any.
    pub overlay: Overlay,
    /// Setup-form state (persists across games; the selections stay for
    /// the next round).
    pub setup: SetupState,
    /// Selected initial position used by both the Start preview and Play.
    pub selected_start: GameState,
}

impl Flow {
    /// A fresh flow for an engine with the given effective rating
    /// bounds: the Start screen, no popup.
    pub fn new(bounds: (i64, i64)) -> Self {
        Self {
            screen: Screen::Start,
            overlay: Overlay::None,
            setup: SetupState::new(bounds),
            selected_start: GameState::new(),
        }
    }

    /// The New Game icon: open the setup popup over the current screen
    /// (Start or Review — the toolbar never offers it mid-game).
    #[cfg(test)]
    pub fn open_setup(&mut self) {
        self.overlay = Overlay::Setup;
    }

    /// Select orthodox chess explicitly, returning from Review to its
    /// starting-position preview before opening the setup form.
    pub fn select_standard_start(&mut self) {
        self.selected_start = GameState::new();
        self.screen = Screen::Start;
        self.overlay = Overlay::Setup;
    }

    /// Generate and select a fresh uniform Chess960 start position.
    pub fn select_chess960_start(&mut self) {
        self.select_chess960_start_with(|| rand::random_range(0..960));
    }

    /// Injectable generation seam keeps the state transition deterministic
    /// in tests while production generates a new index on each activation.
    fn select_chess960_start_with(&mut self, generate_index: impl FnOnce() -> usize) {
        let index = generate_index();
        let position = chess960_from_scharnagl(index)
            .expect("the random Chess960 index is within 0..960");
        self.selected_start =
            GameState::from_position(position, CastlingMode::Chess960);
        self.screen = Screen::Start;
        self.overlay = Overlay::Setup;
    }

    /// The setup popup's Cancel: close it and stay on the screen below.
    pub fn cancel_setup(&mut self) {
        if matches!(self.overlay, Overlay::Setup) {
            self.overlay = Overlay::None;
        }
    }

    /// The setup popup's Play: a successful start closes the popup and
    /// switches to the new game (clearing any earlier error); a refusal
    /// keeps it open and surfaces the engine's message. Returns whether
    /// a live session began.
    pub fn apply_start_result(&mut self, result: Result<GameSession, EngineError>) -> bool {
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

    /// A finished game enters review with its result popup open.
    pub fn game_ended(&mut self, review: ReviewState, popup: ResultPopup) {
        self.screen = Screen::Review(Box::new(review));
        self.overlay = Overlay::Result(popup);
    }

    /// The result popup's OK: dismiss it and stay in review.
    pub fn dismiss_result(&mut self) {
        if matches!(self.overlay, Overlay::Result(_)) {
            self.overlay = Overlay::None;
        }
    }
}

// ---------------------------------------------------------------------------
// GameSession (the unchanged headless core the tests drive)
// ---------------------------------------------------------------------------

/// One running rated game: everything the Playing flow owns, with no
/// egui types anywhere, so the headless tests drive the exact object
/// the window renders. Built by [`start_session`].
pub struct GameSession {
    /// Game from the standard starting position.
    pub game: GameState,
    /// FIDE/Fischer clock under the chosen control.
    pub clock: Clock,
    /// The side the human plays.
    pub player_color: Color,
    /// Effective max engine rating actually sent via `UCI_Elo` (clamped
    /// into the declared bounds at start).
    pub max_elo: i64,
    /// Bounds declared by the engine's `UCI_Elo` option.
    pub elo_bounds: (i64, i64),
    /// Whether this game's engine requests use the adaptive movetime cap.
    pub adaptive_engine_time_cap: bool,
    /// Loaded book shared by engine-turn scheduling workers.
    opening_book: Option<Arc<PolyglotBook>>,
    /// Elo-derived book cap measured from the game's initial position.
    opening_book_depth: BookDepth,
    /// Engine `id name` for the PGN headers.
    pub engine_name: String,
    /// Player name from the config, for the PGN headers.
    pub player_name: String,
    /// Engine bridge shared with the forwarder thread.
    pub engine: Arc<Mutex<UciEngine>>,
    /// Current board view; defaults to the player's color at the bottom.
    pub orientation: Orientation,
    /// The engine's standing evaluation — its latest `Score` event
    /// (last-known-wins); the draw-offer judgment input.
    pub standing_score: Option<StandingScore>,
    /// One queued player move intent while the engine is thinking.
    pub pending_premove: Option<PremoveIntent>,
    /// One-line message for the status surface (takeback refusals, a
    /// declined draw offer, an ignored engine move…).
    pub status: Option<String>,
    /// UTC moment the game began — stamps the PGN.
    pub started_utc: SystemTime,
    /// Set the moment the game ends; `None` while live.
    pub outcome: Option<GameOutcome>,
    /// Wall time the frame ticking has charged to the engine's clock
    /// since its `go` went out (see [`GameSession::settle_engine_clock`]).
    ticked_since_request: Duration,
    /// The first legal move has been applied; the initial position is untimed.
    clock_started: bool,
    /// Completion results for per-move UCI command writes. Keeping the
    /// receiver in the session lets `on_tick` surface failures without
    /// waiting on the engine mutex in the UI thread.
    pub(crate) request_results: Receiver<Result<(), EngineError>>,
    request_result_sender: Sender<Result<(), EngineError>>,
    book_moves: Receiver<String>,
    book_move_sender: Sender<String>,
}

impl GameSession {
    /// The engine's color.
    fn engine_color(&self) -> Color {
        self.player_color.other()
    }

    /// Whether the game is still live.
    fn live(&self) -> bool {
        self.outcome.is_none()
    }

    /// Record a game end (idempotent: the first end wins).
    fn end_game(&mut self, outcome: GameOutcome) {
        if self.outcome.is_none() {
            self.outcome = Some(outcome);
        }
    }

    /// Send the game's mode-aware position command + `go ...` for the
    /// engine's reply on a worker thread and return immediately; the reply arrives
    /// later as a [`EngineEvent::BestMove`]. This keeps transport writes and
    /// mutex contention off the UI thread. The engine's own remaining
    /// time goes in its color's field, exactly as UCI requires.
    fn request_engine_move(&mut self) {
        if !self.live() || self.game.turn() != self.engine_color() {
            return; // defensive: requests belong to the engine's turn
        }
        self.ticked_since_request = Duration::ZERO;
        let moves = self.game.uci_history().to_vec();
        let position = self.game.position().clone();
        let castling_mode = self.game.castling_mode();
        let ply = moves.len();
        let opening_book = self.opening_book.clone();
        let book_depth = self.opening_book_depth;
        let book_moves = self.book_move_sender.clone();
        let initial_fen = (self.game.castling_mode() == CastlingMode::Chess960)
            .then(|| self.game.initial_fen());
        let increment_ms = self.clock.time_control().increment().as_millis() as u64;
        let wtime_ms = self.clock.remaining(Color::White).as_millis() as u64;
        let btime_ms = self.clock.remaining(Color::Black).as_millis() as u64;
        let movetime = self.adaptive_engine_time_cap.then(|| {
            clock::adaptive_time_cap(
                self.clock.time_control(),
                self.clock.remaining(self.engine_color()),
                elo_as_i32(self.max_elo),
                elo_as_i32(self.elo_bounds.0),
                elo_as_i32(self.elo_bounds.1),
            )
        });
        let request_queued_at = Instant::now();
        log::debug!(
            "engine request queued at {:?}: side={:?}, control={}, remaining={:?}, cap={movetime:?}",
            SystemTime::now(),
            self.engine_color(),
            self.clock.time_control().label(),
            self.clock.remaining(self.engine_color())
        );
        let engine = Arc::clone(&self.engine);
        let results = self.request_result_sender.clone();
        thread::spawn(move || {
            let worker_delay = request_queued_at.elapsed();
            if book_depth.allows_move_at_ply(ply)
                && let Some(book) = opening_book
                && let Ok(Some(book_move)) = book.choose_move_with_rng(
                    &position,
                    castling_mode,
                    rand::random_range,
                )
            {
                let uci = book_move.to_uci(castling_mode).to_string();
                let _ = book_moves.send(uci);
                return;
            }
            let lock_started_at = Instant::now();
            let move_refs: Vec<&str> = moves.iter().map(String::as_str).collect();
            let result = {
                let mut engine = engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let mutex_wait = lock_started_at.elapsed();
                let write_started_at = Instant::now();
                let result = engine.request_move_from_fen_with_cap(
                    initial_fen.as_deref(),
                    &move_refs,
                    EngineClockTimes {
                        white_ms: wtime_ms,
                        black_ms: btime_ms,
                        white_increment_ms: increment_ms,
                        black_increment_ms: increment_ms,
                    },
                    movetime,
                );
                log::debug!(
                    "engine request write finished at {:?}: queued-to-worker={worker_delay:?}, mutex-wait={mutex_wait:?}, write-duration={:?}",
                    SystemTime::now(),
                    write_started_at.elapsed()
                );
                result
            };
            let _ = results.send(result);
        });
    }

    /// Apply a move the player completed on the board (already
    /// legality-checked by the board widget; re-validated at this
    /// boundary), add the Fischer increment, and hand the turn to the
    /// engine. A move that ends the game never requests a reply.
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
    pub fn resolve_pending_premove(&mut self) -> Option<Move> {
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
        self.request_engine_move();
    }

    /// Feed one forwarded engine event into the game. Events after the
    /// game ended (a late reply, trailing scores) are ignored. Returns
    /// `true` exactly when the event was the engine's move and it was
    /// applied to the game (the caller plays the move click).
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
            EngineEvent::IdName(_) | EngineEvent::Option(_) | EngineEvent::UciOk
            | EngineEvent::ReadyOk
            | EngineEvent::WorkerDataReady
            | EngineEvent::WorkerStage(_)
            | EngineEvent::WorkerFinished
            | EngineEvent::TransportError(_) => false,
        }
    }

    /// One engine reply: settle its clock, validate the move against
    /// the game, apply it, and check whether it ended the game. Returns
    /// whether a move was applied.
    fn on_best_move(&mut self, uci: String, elapsed: Duration) -> bool {
        let engine_color = self.engine_color();
        if self.game.turn() != engine_color {
            // A reply outside the engine's turn (a duplicate, or one for
            // a game already ended) is unexpected and ignored.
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
            // The reply arrived after the engine's flag: loss on time,
            // or a draw if the player cannot mate.
            self.clear_premove();
            self.end_game(flag_outcome(self.game.position(), engine_color));
            return false;
        }
        if let Err(error) = self.game.apply_uci(&uci) {
            // Illegal or malformed bestmove: ignored defensively. The
            // turn stays the engine's and its clock keeps running, so a
            // persistently broken engine eventually loses on time.
            self.status =
                Some(format!("the engine replied `{uci}`, not legal here ({error}); ignored"));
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

    /// Charge the engine's measured thinking time to its clock. The
    /// frame ticking has been deducting the same interval live, so only
    /// the unmeasured remainder is charged here — the engine's clock
    /// after its move is exactly `remaining-at-go - elapsed +
    /// increment`, never charged twice.
    fn settle_engine_clock(&mut self, elapsed: Duration, engine_color: Color) {
        if !self.clock_started || self.clock.active() != engine_color {
            return; // defensive: never charge the player's clock
        }
        let unmeasured = elapsed.saturating_sub(self.ticked_since_request);
        self.clock.tick(unmeasured);
    }

    /// Advance the running clock by one frame's worth of wall time
    /// (egui's input-time deltas in the GUI, test-chosen deltas in the
    /// headless tests). The active side pays; a fallen flag ends the
    /// game — a loss on time, or a draw when the opponent cannot mate.
    pub fn on_tick(&mut self, elapsed: Duration) -> bool {
        if !self.live() {
            return false;
        }
        while let Ok(result) = self.request_results.try_recv() {
            if let Err(error) = result {
                self.status = Some(format!("could not ask the engine to move: {error}"));
            }
        }
        let mut book_move_applied = false;
        while let Ok(uci) = self.book_moves.try_recv() {
            book_move_applied |= self.on_best_move(uci, Duration::ZERO);
        }
        if !self.clock_started {
            return book_move_applied;
        }
        self.clock.tick(elapsed);
        self.ticked_since_request = self.ticked_since_request.saturating_add(elapsed);
        let active = self.clock.active();
        if self.clock.flag(active) {
            self.end_game(flag_outcome(self.game.position(), active));
        }
        book_move_applied
    }

    /// Flip Board: pure view state — the board renders from the other
    /// side; nothing about the game, the clocks or the ratings changes.
    pub fn flip(&mut self) {
        self.orientation = self.orientation.flipped();
    }

    /// Takeback (user decision 7: unlimited, player's turn only).
    /// Undoes the player's move plus the engine's reply; the clocks
    /// keep running untouched, and the shortened history reaches the
    /// engine with the next `position` line. Refusals become status
    /// messages and never mutate the game.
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
                self.status =
                    Some(format!("cannot take back while it is {}'s turn", color_name(turn)));
            }
            Err(TakebackError::NothingToUndo) => {
                self.status = Some("nothing to take back yet".to_owned());
            }
        }
    }

    /// Whether the takeback button is offered: only on the player's
    /// turn, while the game is live.
    pub fn takeback_available(&self) -> bool {
        self.live() && self.game.turn() == self.player_color
    }

    /// Resign: the player loses; the rating and PGN follow.
    pub fn resign(&mut self) {
        self.end_game(GameOutcome::resignation(self.player_color));
    }

    /// Offer Draw (user decision 8): the engine judges by its standing
    /// evaluation — it accepts iff no mate is forced and its evaluation
    /// is within 30cp; otherwise it declines with a status message and
    /// the game continues. Player's turn only: a mid-search score is
    /// provisional while the engine still owns the turn.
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

    /// Whether the Offer Draw button is offered: on the player's turn,
    /// after the engine's evaluation for that position arrived.
    pub fn draw_offer_available(&self) -> bool {
        self.live()
            && self.game.turn() == self.player_color
            && self.standing_score.is_some()
    }
}

/// Why the game ended and what it did to the rating — the result
/// popup's data source, built by [`finish_game`].
pub struct Report {
    /// The exact clock control the game was played under.
    #[allow(dead_code)] // read by the app/e2e test targets only
    pub tc: TimeControl,
    /// The one rating category selected from this game's variant and speed.
    #[allow(dead_code)] // read by app/e2e test targets
    pub rating_category: RatingCategory,
    /// Result and termination of the finished game.
    pub outcome: GameOutcome,
    /// The side the human played (the headline speaks from their view).
    pub player_color: Color,
    /// The player's rating triple for this game's category before play.
    #[allow(dead_code)] // read by the app/e2e test targets only
    pub rating_before: Glicko2,
    /// The player's rating triple after the game was rated.
    #[allow(dead_code)] // read by the app/e2e test targets only
    pub rating_after: Glicko2,
    /// Human-readable persistence failures (rating save, PGN write) —
    /// the game is over either way; the result popup shows these.
    pub persistence_note: Option<String>,
}

// ---------------------------------------------------------------------------
// Start flow + end of game (GUI-free so headless tests drive the mock)
// ---------------------------------------------------------------------------

/// User-selected values that determine the new game's setup and policy.
pub struct GameStartOptions {
    pub tc: TimeControl,
    pub player_color: Color,
    pub max_elo: i64,
    pub player_name: String,
    pub adaptive_engine_time_cap: bool,
}

/// The Start Game flow: apply strength limiting to the engine, then build
/// the fresh [`GameSession`]. Config-file options were applied once during
/// engine initialization. An engine that cannot limit strength is refused
/// (user decision: no fallback) — the refusal is an `Err` the Setup popup
/// surfaces.
///
/// `max_elo` is clamped into the engine's effective bounds so the
/// stored session value matches the `UCI_Elo` actually sent (engine.rs
/// clamps again on its side — same rule, defense in depth). One lock
/// guard spans the whole start sequence, including the engine's `isready`
/// barrier. When the player chose Black, the engine is asked for its
/// opening move right away.
#[cfg(test)]
pub fn start_session(
    engine: &Arc<Mutex<UciEngine>>,
    tc: TimeControl,
    player_color: Color,
    max_elo: i64,
    player_name: &str,
) -> Result<GameSession, EngineError> {
    start_session_with_game(
        engine,
        tc,
        player_color,
        max_elo,
        player_name,
        GameState::new(),
    )
}

/// Start a session from the chosen initial game state. This is the
/// headless/API seam for mode-specific starts; the GUI may provide the
/// selected Chess960 preview without coupling variant selection to UI code.
#[allow(dead_code)] // Compatibility helper: legacy callers keep uncapped behavior.
pub fn start_session_with_game(
    engine: &Arc<Mutex<UciEngine>>,
    tc: TimeControl,
    player_color: Color,
    max_elo: i64,
    player_name: &str,
    game: GameState,
) -> Result<GameSession, EngineError> {
    start_session_with_game_and_cap(engine, tc, player_color, max_elo, player_name, game, false)
}

/// Start a session with an explicitly selected adaptive-cap setting. The
/// legacy headless/API constructor above remains uncapped for compatibility.
pub fn start_session_with_game_and_cap(
    engine: &Arc<Mutex<UciEngine>>,
    tc: TimeControl,
    player_color: Color,
    max_elo: i64,
    player_name: &str,
    game: GameState,
    adaptive_engine_time_cap: bool,
) -> Result<GameSession, EngineError> {
    start_session_with_game_and_cap_and_book(
        engine,
        GameStartOptions {
            tc,
            player_color,
            max_elo,
            player_name: player_name.to_owned(),
            adaptive_engine_time_cap,
        },
        game,
        None,
    )
}

fn start_session_with_game_and_cap_and_book(
    engine: &Arc<Mutex<UciEngine>>,
    options: GameStartOptions,
    game: GameState,
    opening_book: Option<Arc<PolyglotBook>>,
) -> Result<GameSession, EngineError> {
    let start_started_at = Instant::now();
    let lock_started_at = Instant::now();
    let (effective_elo, elo_bounds, engine_name) = {
        let mut guard = engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        log::debug!(
            "game start acquired engine mutex at {:?}: lock-wait={:?}",
            SystemTime::now(),
            lock_started_at.elapsed()
        );
        let bounds = guard
            .elo_bounds()
            .unwrap_or_else(|| effective_elo_bounds(None));
        let effective = clamp_elo(options.max_elo, bounds);
        let result = guard.start_new_game_for_variant(
            effective,
            game.castling_mode() == CastlingMode::Chess960,
        );
        log::debug!(
            "game start engine setup finished at {:?}: elapsed={:?}, result={result:?}",
            SystemTime::now(),
            start_started_at.elapsed()
        );
        result?;
        (effective, bounds, engine_display_name(guard.engine_name()))
    };
    let (request_result_sender, request_results) = mpsc::channel();
    let (book_move_sender, book_moves) = mpsc::channel();
    let mut session = GameSession {
        game,
        clock: Clock::new(options.tc),
        player_color: options.player_color,
        max_elo: effective_elo,
        elo_bounds,
        adaptive_engine_time_cap: options.adaptive_engine_time_cap,
        opening_book,
        opening_book_depth: clock::opening_book_depth(
            effective_elo,
            elo_bounds.0,
            elo_bounds.1,
        ),
        engine_name,
        player_name: options.player_name,
        engine: Arc::clone(engine),
        orientation: Orientation::for_player(options.player_color),
        standing_score: None,
        pending_premove: None,
        status: None,
        started_utc: SystemTime::now(),
        outcome: None,
        ticked_since_request: Duration::ZERO,
        clock_started: false,
        request_results,
        request_result_sender,
        book_moves,
        book_move_sender,
    };
    if session.game.turn() == session.engine_color() {
        session.request_engine_move();
    }
    Ok(session)
}

/// Test-only constructor exposed to path-based integration targets that
/// need to verify the book-aware session transition.
#[cfg(test)]
#[allow(dead_code)]
pub fn start_session_with_game_and_cap_and_book_for_test(
    engine: &Arc<Mutex<UciEngine>>,
    options: GameStartOptions,
    game: GameState,
    opening_book: Option<Arc<PolyglotBook>>,
) -> Result<GameSession, EngineError> {
    start_session_with_game_and_cap_and_book(
        engine,
        options,
        game,
        opening_book,
    )
}

/// Fire-and-forget [`start_session`]: the blocking engine sequence runs
/// on a worker thread so the UI never freezes on the engine's per-game
/// `isready` barrier (a slow engine resetting its tables after
/// `ucinewgame` would stall the click). The result lands in the returned channel,
/// and the cloned [`egui::Context`] gets a repaint request alongside so
/// an idle event loop picks it up immediately.
#[cfg(test)]
pub fn begin_start(
    engine: Arc<Mutex<UciEngine>>,
    tc: TimeControl,
    player_color: Color,
    max_elo: i64,
    player_name: String,
    ctx: egui::Context,
) -> Receiver<Result<GameSession, EngineError>> {
    begin_start_with_game(
        engine,
        tc,
        player_color,
        max_elo,
        player_name,
        GameState::new(),
        ctx,
    )
}

/// Fire-and-forget [`start_session_with_game`] for a selected initial
/// position. Kept separate from toolbar handling so mode selection is
/// supplied as state rather than GUI-specific engine logic.
#[allow(dead_code)] // Compatibility helper used by legacy/test start flows.
pub fn begin_start_with_game(
    engine: Arc<Mutex<UciEngine>>,
    tc: TimeControl,
    player_color: Color,
    max_elo: i64,
    player_name: String,
    game: GameState,
    ctx: egui::Context,
) -> Receiver<Result<GameSession, EngineError>> {
    begin_start_with_game_and_cap(
        engine,
        GameStartOptions {
            tc,
            player_color,
            max_elo,
            player_name,
            adaptive_engine_time_cap: false,
        },
        game,
        ctx,
    )
}

/// Asynchronous selected-position start with the game's cap policy carried
/// into the resulting session.
pub fn begin_start_with_game_and_cap(
    engine: Arc<Mutex<UciEngine>>,
    options: GameStartOptions,
    game: GameState,
    ctx: egui::Context,
) -> Receiver<Result<GameSession, EngineError>> {
    begin_start_with_game_and_cap_and_book(engine, options, game, None, ctx)
}

fn begin_start_with_game_and_cap_and_book(
    engine: Arc<Mutex<UciEngine>>,
    options: GameStartOptions,
    game: GameState,
    opening_book: Option<Arc<PolyglotBook>>,
    ctx: egui::Context,
) -> Receiver<Result<GameSession, EngineError>> {
    let (sender, receiver) = mpsc::channel();
    let start_queued_at = Instant::now();
    log::debug!("async game start queued at {:?}", SystemTime::now());
    thread::spawn(move || {
        log::debug!(
            "async game start worker began at {:?}: queued-to-worker={:?}",
            SystemTime::now(),
            start_queued_at.elapsed()
        );
        let result =
            start_session_with_game_and_cap_and_book(&engine, options, game, opening_book);
        log::debug!(
            "async game start result ready at {:?}: queued-to-result={:?}",
            SystemTime::now(),
            start_queued_at.elapsed()
        );
        let _ = sender.send(result);
        ctx.request_repaint();
    });
    receiver
}

/// Keep the clock policy's compact integer interface safe for engines
/// declaring unusually wide `UCI_Elo` bounds.
fn elo_as_i32(elo: i64) -> i32 {
    elo.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// A [`GameState`] holding exactly the given UCI history, replayed from
/// the standard starting position. Infallible by construction for a
/// history the game itself recorded (every stored move was legality-
/// checked when played) — the same contract as
/// [`GameState::take_back`](crate::game::GameState::take_back)'s rebuild.
#[cfg(test)]
fn replayed_game(uci_history: &[String]) -> GameState {
    let mut game = GameState::new();
    for uci in uci_history {
        game.apply_uci(uci)
            .unwrap_or_else(|e| panic!("stored move `{uci}` failed replay: {e}"));
    }
    game
}

/// Replay a recorded game from its retained initial position and castling
/// mode, preserving Chess960 semantics for review and replay.
fn replayed_game_from(source: &GameState) -> GameState {
    let mut game = GameState::from_position(
        source.initial_position().clone(),
        source.castling_mode(),
    );
    for uci in source.uci_history() {
        game.apply_uci(uci)
            .unwrap_or_else(|e| panic!("stored move `{uci}` failed replay: {e}"));
    }
    game
}

/// Finalize a finished game (or a mid-game abort): route completed results
/// to the game's variant-and-speed Glicko-2 category, persist ratings, write
/// the PGN, and build the result popup's [`Report`]. A session that
/// never reached a result is abandoned: PGN `Result *`, `Termination
/// "abandoned"`, no rating change. Persistence failures never lose the
/// game — they become the report's human-readable note.
///
/// The window runs this AT GAME END, before the result popup shows —
/// the PGN file exists by the time the user presses OK.
pub fn finish_game(session: GameSession, ratings: &mut RatingSet, paths: &BootPaths) -> Report {
    // A still-live session only reaches here through the exit path.
    let outcome = session.outcome.unwrap_or(GameOutcome::Abandoned);
    let tc = session.clock.time_control();
    let category = rating_category_for(&session.game, tc);
    let rating_before = ratings.get_category_or_default(category);

    let mut notes = Vec::new();
    let rating_after = match outcome_score(outcome, session.player_color) {
        // Completed games are rated against the engine's selected max
        // rating (established deviation 45, lichess convention) and the
        // rating file is persisted right away.
        Some(score) => {
            // `as f64`: the Elo was clamped into [1320, 3190] at start,
            // so the cast is exact for every legal value.
            let after = ratings.apply_category_result(
                category,
                &Glicko2::engine_opponent(session.max_elo as f64),
                score,
            );
            if let Err(error) = ratings.save_to(&paths.rating_file) {
                notes.push(format!("the rating could not be saved: {error}"));
            }
            after
        }
        // Abandoned games never touch the rating file.
        None => rating_before,
    };

    let pgn = build_pgn(&session, outcome, tc, rating_before);
    if let Err(error) = pgn::write_game(&paths.games_dir, &pgn) {
        notes.push(format!("the game could not be saved as PGN: {error}"));
    }

    Report {
        tc,
        rating_category: category,
        outcome,
        player_color: session.player_color,
        rating_before,
        rating_after,
        persistence_note: (!notes.is_empty()).then(|| notes.join("; ")),
    }
}

/// The PGN record of one finished game: names and Elo values follow the
/// sides (the player carries their pre-game rating for the control, the
/// engine the selected max rating), the outcome drives Result and
/// Termination, and the SAN history is exactly what the game recorded.
fn build_pgn(
    session: &GameSession,
    outcome: GameOutcome,
    tc: TimeControl,
    player_rating: Glicko2,
) -> PgnGame {
    let (white, black, white_elo, black_elo) = if session.player_color == Color::White {
        (
            session.player_name.clone(),
            session.engine_name.clone(),
            player_rating.rating,
            // `as f64` is exact: the Elo is clamped into [1320, 3190].
            session.max_elo as f64,
        )
    } else {
        (
            session.engine_name.clone(),
            session.player_name.clone(),
            session.max_elo as f64,
            player_rating.rating,
        )
    };
    PgnGame {
        started_utc: session.started_utc,
        white,
        black,
        white_elo,
        black_elo,
        time_control: tc,
        adaptive_cap_enabled: session.adaptive_engine_time_cap,
        selected_elo: session.max_elo,
        elo_bounds: session.elo_bounds,
        variant: match session.game.castling_mode() {
            CastlingMode::Standard => PgnVariant::Standard,
            CastlingMode::Chess960 => PgnVariant::Chess960 {
                initial_fen: session.game.initial_fen(),
            },
        },
        outcome,
        san_moves: session.game.san_history().to_vec(),
    }
}

// ---------------------------------------------------------------------------
// GuiApp
// ---------------------------------------------------------------------------

/// The application: engine bridge, ratings and the flow state machine,
/// plus the forwarded engine-event queue.
pub struct GuiApp {
    /// Engine bridge shared with the forwarder thread (see module docs).
    engine: Arc<Mutex<UciEngine>>,
    /// Forwarded engine events; drained in `logic` each frame.
    events: Receiver<EngineEvent>,
    /// Loaded configuration (engine options initialize the engine once;
    /// the player name is used in each game's PGN).
    config: Config,
    /// Validated book loaded during pre-window boot, if enabled and usable.
    opening_book: Option<Arc<PolyglotBook>>,
    /// Procedural engine-move click; silent when `config.sound` is false or
    /// audio output is unavailable.
    sound: SoundPlayer,
    /// XDG locations for the game flow's saves.
    paths: BootPaths,
    /// Per-variant speed-group ratings, shown in the setup popup and
    /// updated at game end by [`finish_game`].
    ratings: RatingSet,
    /// The screen/overlay/setup state machine.
    flow: Flow,
    /// App-managed titlebar movement state for platforms without native
    /// interactive dragging support.
    titlebar_drag: TitlebarDragState,
    /// Pointer anchor and geometry for app-managed Linux southeast resize.
    resize_drag: ResizeDragState,
    /// Exact X11 root pointer for app-managed Linux titlebar movement.
    root_pointer: crate::root_pointer::RootPointerQuery,
    /// Last frame's egui input time (seconds since app start) — the
    /// source of the clock-ticking deltas in `logic`.
    last_tick: Option<f64>,
    /// Per-axis content insets measured from the preceding UI frame.
    content_insets: Option<Vec2>,
    /// Last viewport size requested while a soft fit is settling. This
    /// suppresses duplicate commands until the native size catches up.
    pending_fit_size: Option<Vec2>,
    /// Most recently observed viewport size; distinguishes a delayed fit
    /// response from a user resize that supersedes the pending target.
    last_viewport_size: Option<Vec2>,
    /// Viewport size painted on the previous frame; a change schedules one
    /// follow-up frame so the resized EGL drawable is filled on Linux.
    last_painted_viewport_size: Option<Vec2>,
    /// Latest valid live viewport geometry, cached because `on_exit` has no
    /// egui context from which to query the window.
    latest_window_state: Option<config::WindowState>,
    /// The in-flight worker-thread game start, if the Play button was
    /// just clicked; drained in `logic`, one result per channel.
    start: Option<Receiver<Result<GameSession, EngineError>>>,
}

impl GuiApp {
    /// Build the app from a fully successful boot plus the creation
    /// context. The one impure step installs the egui_extras image loaders
    /// (SVG) exactly once at boot; every embedded asset of the vector
    /// registry then loads lazily through them at display size, so nothing
    /// here remains fallible.
    pub fn new(ready: ReadyBoot, cc: &eframe::CreationContext<'_>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let ReadyBoot { config, ratings, engine, opening_book, paths } = ready;
        let bounds = effective_elo_bounds(engine.elo_bounds());
        let engine = Arc::new(Mutex::new(engine));
        let (forward_tx, events) = mpsc::channel();
        spawn_forwarder(Arc::clone(&engine), cc.egui_ctx.clone(), forward_tx);
        let sound = SoundPlayer::new(config.sound);
        Self {
            engine,
            events,
            config,
            opening_book,
            sound,
            paths,
            ratings,
            flow: Flow::new(bounds),
            titlebar_drag: TitlebarDragState::default(),
            resize_drag: ResizeDragState::default(),
            root_pointer: crate::root_pointer::RootPointerQuery::default(),
            last_tick: None,
            content_insets: None,
            pending_fit_size: None,
            last_viewport_size: None,
            last_painted_viewport_size: None,
            latest_window_state: None,
            start: None,
        }
    }

    /// The setup popup's Play: hand the blocking start flow to a worker
    /// thread ([`begin_start`]) so the engine's `isready` barriers never
    /// freeze the UI; the result arrives through the start channel and
    /// is applied in `logic`. Until then the popup's buttons stay disabled.
    fn start_game(&mut self, ctx: egui::Context) {
        self.flow.setup.starting = true;
        self.start = Some(begin_start_with_game_and_cap_and_book(
            Arc::clone(&self.engine),
            GameStartOptions {
                tc: self.flow.setup.tc,
                player_color: self.flow.setup.player_color,
                max_elo: self.flow.setup.max_elo,
                player_name: self.config.player_name.clone(),
                adaptive_engine_time_cap: self.config.adaptive_engine_time_cap,
            },
            self.flow.selected_start.clone(),
            self.opening_book.clone(),
            ctx,
        ));
    }

    /// The live session, if the screen shows one.
    fn playing_session_mut(&mut self) -> Option<&mut GameSession> {
        match &mut self.flow.screen {
            Screen::Playing(session) => Some(session),
            _ => None,
        }
    }

    /// Apply one toolbar click to the state below (icons render only in
    /// their own screen, so the arms are guarded rather than matched).
    fn apply_toolbar(&mut self, action: ToolbarAction) {
        match action {
            ToolbarAction::NewGame => self.flow.select_standard_start(),
            ToolbarAction::NewGameChess960 => self.flow.select_chess960_start(),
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
                if let Screen::Review(review) = &mut self.flow.screen {
                    review.prev();
                }
            }
            ToolbarAction::Next => {
                if let Screen::Review(review) = &mut self.flow.screen {
                    review.next();
                }
            }
        }
    }

    /// Drain the forwarded engine queue. Never blocks: the forwarder
    /// guarantees a repaint per message, so a drain here never misses.
    fn drain_engine_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.handle_engine_event(event);
        }
    }

    /// Engine events arrive here after the forwarder repainted us; a
    /// live game consumes replies and evaluations, everything else is
    /// dropped. Nothing here may block or paint. A successfully applied
    /// engine move triggers the click (the sound player itself stays
    /// silent when disabled or when audio output is unavailable).
    fn handle_engine_event(&mut self, event: EngineEvent) {
        let Some(session) = self.playing_session_mut() else {
            return;
        };
        let is_game_event = matches!(
            &event,
            EngineEvent::BestMove { .. } | EngineEvent::Score { .. }
        );
        let engine_moved = is_game_event && session.on_engine_event(event);
        if engine_moved {
            self.sound.piece_moved();
        }
    }

    /// Take a finished game out of the screen, persist it (rating +
    /// PGN — at game end, before the result popup shows) and enter
    /// review with the popup open. The single transition point for
    /// every end: board moves, engine replies and flags all funnel
    /// through here.
    fn close_ended_game(&mut self) {
        let Some(session) = self.playing_session_mut() else {
            return;
        };
        if session.outcome.is_none() {
            return;
        }
        // The screen is `Playing` with a finished game; the temporary
        // `Start` never becomes visible (nothing paints between the
        // replace and the Review assignment below).
        let screen = std::mem::replace(&mut self.flow.screen, Screen::Start);
        let session = match screen {
            Screen::Playing(session) if session.outcome.is_some() => *session,
            other => {
                self.flow.screen = other;
                return;
            }
        };
        // Snapshot the review data before the finalizer consumes the
        // session — the finished game stays on the board, browsable.
        let review = ReviewState::from_session(&session);
        let report = finish_game(session, &mut self.ratings, &self.paths);
        self.flow.game_ended(review, ResultPopup::from_report(&report));
    }
}

impl eframe::App for GuiApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        style::opaque_clear_color()
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_engine_events();
        // A game start in flight on the worker thread: apply the result
        // the moment it lands (the worker also requested a repaint, so
        // this runs promptly even from a fully idle event loop).
        if let Some(receiver) = &self.start {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                // The worker thread exited without sending — treat it
                // like a start failure instead of hanging the popup.
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(EngineError::ReadyTimeout))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                log::debug!(
                    "app received async game start result at {:?}: success={}",
                    SystemTime::now(),
                    result.is_ok()
                );
                self.start = None;
                self.flow.setup.starting = false;
                self.flow.apply_start_result(result);
            }
        }
        // Frame-to-frame input-time delta: the one wall-clock read,
        // exactly as the immediate-mode repaint guidance prescribes.
        let now = ctx.input(|i| i.time);
        let delta = self.last_tick.map_or(Duration::ZERO, |last| {
            Duration::from_secs_f64((now - last).max(0.0))
        });
        self.last_tick = Some(now);
        if let Screen::Playing(session) = &mut self.flow.screen {
            if delta > Duration::from_secs(1) {
                log::debug!(
                    "large GUI logic frame at {:?}: delta={delta:?}, active-clock={:?}, white={:?}, black={:?}",
                    SystemTime::now(),
                    session.clock.active(),
                    session.clock.remaining(Color::White),
                    session.clock.remaining(Color::Black)
                );
            }
            let book_move_applied = session.on_tick(delta);
            if book_move_applied {
                self.sound.piece_moved();
            }
            // Keep frames coming for the clock while a game is live;
            // Start, Review and the popups stay purely event-driven —
            // the forwarder still wakes us if the engine ever speaks.
            ctx.request_repaint_after(LIVE_REPAINT);
        }
        // Flags and engine replies can end the game outside `ui`.
        self.close_ended_game();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let viewport = ui.ctx().input(|input| input.viewport().clone());
        let viewport_size = viewport
            .inner_rect
            .map(|rect| rect.size())
            .unwrap_or_else(|| ui.available_size());
        if current_gesture_platform() == GesturePlatform::Linux
            && viewport_size_changed_since_last_frame(
                &mut self.last_painted_viewport_size,
                viewport_size,
            )
        {
            ui.ctx().request_repaint();
        }
        let layout_scale = self.content_insets.map_or(1.0, |insets| {
            layout::responsive_layout(
                viewport_size.x,
                viewport_size.y,
                LayoutMetrics {
                    board_extent: BOARD_TARGET_PX,
                    toolbar_height: style::ICON_BUTTON_PX,
                    horizontal_inset: insets.x,
                    vertical_inset: insets.y,
                },
            )
            .scale
        });
        // Review keyboard shortcuts: Left/Right step through the finished
        // game, unless a modal popup is covering the review screen.
        if matches!(self.flow.overlay, Overlay::None)
            && matches!(self.flow.screen, Screen::Review(_))
            && let Some(action) = ui.input(|input| {
                review_key_action(
                    input.key_pressed(egui::Key::ArrowLeft),
                    input.key_pressed(egui::Key::ArrowRight),
                )
            })
        {
            self.apply_toolbar(action);
            ui.ctx().request_repaint();
        }
        let root_pointer = self
            .root_pointer
            .pointer(ui.ctx().input(|input| input.pixels_per_point()));
        titlebar_panel(ui, &mut self.titlebar_drag, root_pointer);
        // The toolbar strip at the top of the window, constant height in
        // every state so the board never resizes between screens; the
        // board fills everything below it. Icons per screen; while
        // playing, the minimal clock readout rides the same row, right
        // of the icons.
        let mut toolbar: Option<ToolbarAction> = None;
        egui::Panel::top("toolbar")
            .exact_size(style::icon_button_size(layout_scale))
            .frame(
                Frame::new()
                    .fill(style::BOARD_DARK)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    toolbar = toolbar_row_ui(
                        ui,
                        &self.flow.screen,
                        layout_scale,
                        self.config.chess960,
                    );
                    if let Screen::Playing(session) = &self.flow.screen {
                        let clock_group_width = 2.0 * clock_tile_size(layout_scale).x
                            + clock_gap(layout_scale)
                            + ui.spacing().item_spacing.x;
                        ui.add_space(clock_group_leading_space(
                            ui.available_width(),
                            clock_group_width,
                            layout_scale,
                        ));
                        clock_readout_ui(ui, session, layout_scale);
                    }
                });
            });

        // Apply toolbar transitions before painting the board. In
        // particular, choosing a new game from Review paints the selected
        // Start preview under the setup popup in this same frame.
        if let Some(action) = toolbar {
            self.apply_toolbar(action);
        }

        // Reserve a small bottom-right hit target outside the board, so
        // the grip never competes with the board's bottom-right square.
        resize_grip_panel_with_state(
            ui,
            &mut self.resize_drag,
            viewport_size,
            current_gesture_platform(),
        );

        // The board — CentralPanel goes last. Keep its available size for
        // responsive scaling and viewport content fitting.
        let mut board_action = BoardAction::None;
        egui::CentralPanel::default()
            .frame(Frame::new().inner_margin(egui::Margin::ZERO))
            .show(ui, |ui| {
                let max_square = board::MAX_SQUARE_PX * layout_scale;
                match &mut self.flow.screen {
                    Screen::Start => {
                        board::show_position_with_max_square(
                            ui,
                            self.flow.selected_start.position(),
                            None,
                            Orientation::White,
                            max_square,
                        );
                    }
                    Screen::Playing(session) => {
                        board_action = board::show_with_max_square(
                            ui,
                            &session.game,
                            session.player_color,
                            session.orientation,
                            session.live() && session.game.turn() != session.player_color,
                            session.pending_premove,
                            max_square,
                        );
                    }
                    Screen::Review(review) => {
                        let (position, last_move) = review.viewed_position();
                        board::show_position_with_max_square(
                            ui,
                            &position,
                            last_move,
                            review.orientation,
                            max_square,
                        );
                    }
                }
            });

        // Apply a completed board move (the closures above have ended;
        // these are fresh borrows).
        if !matches!(board_action, BoardAction::None)
            && let Some(session) = self.playing_session_mut()
        {
            match board_action {
                BoardAction::MovePlayed(m) => match session.on_player_move(m) {
                    Ok(()) => {
                        // The board for the release frame was painted from
                        // the pre-move position. Wake eframe immediately so
                        // the destination appears without waiting for the
                        // regular live-clock repaint.
                        ui.ctx().request_repaint();
                    }
                    Err(error) => {
                        session.status = Some(format!("move rejected: {error}"));
                    }
                },
                BoardAction::PremoveQueued(intent) => {
                    session.queue_premove(intent);
                    ui.ctx().request_repaint();
                }
                BoardAction::PremoveCancelled => {
                    session.clear_premove();
                    ui.ctx().request_repaint();
                }
                BoardAction::None => {}
            }
        }
        // A game that just ended (board move, resign, draw, a flag)
        // persists NOW — before the popups render, so the result popup
        // appears the same frame with the game already saved.
        self.close_ended_game();

        // The layout has no panel margin: only the fixed titlebar and grip
        // remain outside the square board and scaled toolbar.
        let metrics = app_layout_metrics();
        self.content_insets = Some(Vec2::new(
            metrics.horizontal_inset,
            metrics.vertical_inset,
        ));
        let fit = layout::responsive_layout(viewport_size.x, viewport_size.y, metrics);
        let desired = Vec2::new(fit.target_width, fit.target_height);
        let release_scale = if current_gesture_platform() == GesturePlatform::Linux {
            request_resize_aware_fit(
                ui.ctx(),
                &mut self.resize_drag,
                &mut self.pending_fit_size,
                &mut self.last_viewport_size,
                viewport_size,
                desired,
            )
        } else {
            request_content_fit(
                ui.ctx(),
                &mut self.pending_fit_size,
                &mut self.last_viewport_size,
                viewport_size,
                desired,
                false,
            );
            None
        };
        update_window_state(
            &mut self.latest_window_state,
            &viewport,
            release_scale.unwrap_or(fit.scale),
        );

        // Popups last, above everything. The modal's backdrop dims the
        // board and swallows clicks, so nothing below stays interactive
        // while one is open.
        let mut popup = PopupClick::None;
        match &self.flow.overlay {
            Overlay::Setup => {
                let ratings =
                    setup_rating_rows(&self.ratings, self.flow.selected_start.castling_mode());
                popup = setup_popup_ui(ui, &mut self.flow.setup, ratings);
            }
            Overlay::Result(data) => {
                if result_popup_ui(ui, data) {
                    popup = PopupClick::Ok;
                }
            }
            Overlay::None => {}
        }
        match popup {
            PopupClick::None => {}
            PopupClick::Cancel => self.flow.cancel_setup(),
            PopupClick::Play => self.start_game(ui.ctx().clone()),
            PopupClick::Ok => self.flow.dismiss_result(),
        }
    }

    fn on_exit(&mut self) {
        // A game that already ended this very frame still gets its
        // rating + PGN; anything still live is abandoned: the PGN
        // records `Result *` with `Termination "abandoned"` and no
        // rating changes (session decision). A review under the result
        // popup is already persisted — closing with it open loses
        // nothing.
        self.close_ended_game();
        if let Err(error) =
            persist_captured_window_state(&self.paths.config_file, self.latest_window_state)
        {
            eprintln!("guzgan: the window state could not be saved: {error}");
        }
        let screen = std::mem::replace(&mut self.flow.screen, Screen::Start);
        if let Screen::Playing(session) = screen
            && session.outcome.is_none()
        {
            let report = finish_game(*session, &mut self.ratings, &self.paths);
            if let Some(note) = report.persistence_note {
                // The window is closing; the note can no longer reach a
                // popup, so it lands on stderr.
                eprintln!("guzgan: {note}");
            }
        }
        // Graceful engine shutdown: `quit` plus a bounded wait; the
        // engine's Drop kill+reaps as the safety net if it ignores us.
        let mut engine = self.engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = engine.quit();
    }
}

// ---------------------------------------------------------------------------
// Repaint forwarder (background-threads-mpsc.md pattern)
// ---------------------------------------------------------------------------

/// Spawn a forwarder that briefly locks the engine to `try_recv`, then
/// sleeps outside the mutex when there are no events. Each received
/// event is forwarded and requests a repaint. Exits when the engine's
/// channel disconnects or the app side has hung up.
fn spawn_forwarder(engine: Arc<Mutex<UciEngine>>, ctx: egui::Context, events: Sender<EngineEvent>) {
    thread::spawn(move || loop {
        let received = {
            let engine = engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            engine.events().try_recv()
        };
        match received {
            Ok(event) => {
                if events.send(event).is_err() {
                    break; // the app side is gone
                }
                // Wake the UI thread NOW, even if it was fully idle.
                ctx.request_repaint();
            }
            Err(mpsc::TryRecvError::Empty) => thread::sleep(FORWARD_POLL),
            Err(mpsc::TryRecvError::Disconnected) => break,
        }
    });
}

// ---------------------------------------------------------------------------
// Rendering (small free functions, no god methods)
// ---------------------------------------------------------------------------

/// What the Setup popup's buttons did this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupClick {
    /// Nothing this frame.
    None,
    /// The Cancel button.
    Cancel,
    /// The Play button.
    Play,
    /// The result popup's OK button.
    Ok,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TitlebarAction {
    StartDrag,
    Minimize,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResizeGripAction {
    SouthEast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GesturePlatform {
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    Windows,
    Linux,
    #[cfg_attr(any(target_os = "windows", target_os = "linux"), allow(dead_code))]
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowGesture {
    TitlebarMove,
    SouthEastResize,
}

enum GestureRoute {
    Native(egui::ViewportCommand),
    AppManagedGeometry,
}

#[derive(Default)]
pub(crate) struct TitlebarDragState {
    /// Outer origin captured when the app-managed drag started.
    start_position: Option<egui::Pos2>,
    /// Screen-space pointer captured when the app-managed drag started.
    start_pointer: Option<egui::Pos2>,
    /// Last outer-position command sent for this drag, used to avoid
    /// duplicate requests while the platform reports a stable position.
    last_requested_position: Option<egui::Pos2>,
    /// Whether the drag was anchored to an exact root pointer. Mixing that
    /// anchor with a reconstructed pointer would reintroduce a jump.
    absolute_pointer: bool,
    /// Root pointer captured while the press began, before egui classifies
    /// the gesture as a drag. Keeps the press point as the drag anchor.
    pressed_root_pointer: Option<egui::Pos2>,
}

#[derive(Default)]
struct ResizeDragState {
    start_size: Option<Vec2>,
    start_pointer: Option<egui::Pos2>,
    last_size_request: Option<Vec2>,
    release_fit: Option<ResizeFit>,
    settling_fit: Option<Vec2>,
    settling_repaints_remaining: u8,
    held_on_grip: bool,
}

fn current_gesture_platform() -> GesturePlatform {
    #[cfg(target_os = "windows")]
    {
        GesturePlatform::Windows
    }
    #[cfg(target_os = "linux")]
    {
        GesturePlatform::Linux
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        GesturePlatform::Other
    }
}

fn route_window_gesture(platform: GesturePlatform, gesture: WindowGesture) -> GestureRoute {
    match (platform, gesture) {
        (GesturePlatform::Linux, _) => GestureRoute::AppManagedGeometry,
        (_, WindowGesture::TitlebarMove) => {
            GestureRoute::Native(TitlebarAction::StartDrag.viewport_command())
        }
        (_, WindowGesture::SouthEastResize) => {
            GestureRoute::Native(ResizeGripAction::SouthEast.viewport_command())
        }
    }
}

impl TitlebarAction {
    /// Translate a titlebar intent into the native viewport operation.
    fn viewport_command(self) -> egui::ViewportCommand {
        match self {
            Self::StartDrag => egui::ViewportCommand::StartDrag,
            Self::Minimize => egui::ViewportCommand::Minimized(true),
            Self::Close => egui::ViewportCommand::Close,
        }
    }
}

impl ResizeGripAction {
    /// Translate the one app-provided resize intent into the native command.
    fn viewport_command(self) -> egui::ViewportCommand {
        match self {
            Self::SouthEast => egui::ViewportCommand::BeginResize(
                egui::viewport::ResizeDirection::SouthEast,
            ),
        }
    }
}

fn titlebar_drag_action(drag_started_on_drag_region: bool) -> Option<TitlebarAction> {
    drag_started_on_drag_region.then_some(TitlebarAction::StartDrag)
}

fn resize_grip_action(drag_started_on_grip: bool) -> Option<ResizeGripAction> {
    drag_started_on_grip.then_some(ResizeGripAction::SouthEast)
}

/// Render the single southeast resize affordance in reserved chrome below
/// the board, leaving every other edge and corner without an app hit target.
pub(crate) fn resize_grip_panel(ui: &mut Ui) {
    resize_grip_panel_inner(ui, None, Vec2::ZERO, current_gesture_platform());
}

fn resize_grip_panel_with_state(
    ui: &mut Ui,
    drag_state: &mut ResizeDragState,
    viewport_size: Vec2,
    platform: GesturePlatform,
) {
    resize_grip_panel_inner(ui, Some(drag_state), viewport_size, platform);
}

fn resize_grip_panel_inner(
    ui: &mut Ui,
    mut drag_state: Option<&mut ResizeDragState>,
    viewport_size: Vec2,
    platform: GesturePlatform,
) {
    egui::Panel::bottom("resize-grip")
        .exact_size(RESIZE_GRIP_SIZE_PX)
        .frame(resize_grip_frame())
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (rect, response) = ui
                    .allocate_exact_size(
                        Vec2::splat(RESIZE_GRIP_SIZE_PX),
                        Sense::click_and_drag(),
                    );
                let corner = rect.right_bottom();
                for inset in [5.0, 9.0, 13.0] {
                    ui.painter().line_segment(
                        [
                            egui::pos2(corner.x - inset, corner.y),
                            egui::pos2(corner.x, corner.y - inset),
                        ],
                        Stroke::new(1.5, style::ACCENT),
                    );
                }
                if platform == GesturePlatform::Linux
                    && let Some(state) = drag_state.as_deref_mut()
                {
                    if response.drag_started() {
                        state.held_on_grip = true;
                    } else if response.drag_stopped() {
                        state.held_on_grip = false;
                    }
                }
                if resize_grip_action(response.drag_started()).is_some() {
                    match route_window_gesture(platform, WindowGesture::SouthEastResize) {
                        GestureRoute::Native(command) => ui.ctx().send_viewport_cmd(command),
                        GestureRoute::AppManagedGeometry => {
                            if let Some(state) = drag_state.as_deref_mut() {
                                let pointer = ui.ctx().input(|input| {
                                    input.pointer.press_origin().or_else(|| {
                                        input.pointer.interact_pos().map(|pos| {
                                            pos - response.drag_delta()
                                        })
                                    })
                                });
                                state.start_size = Some(viewport_size);
                                state.start_pointer = pointer;
                                state.last_size_request = None;
                                state.release_fit = None;
                                state.settling_fit = None;
                            }
                        }
                    }
                }
                if platform == GesturePlatform::Linux
                    && let Some(state) = drag_state
                    && (response.dragged() || response.drag_stopped())
                {
                    let pointer = ui.ctx().input(|input| input.pointer.interact_pos());
                    if let (Some(start_size), Some(start_pointer)) =
                        (state.start_size, state.start_pointer)
                    {
                        let requested = pointer
                            .map(|pointer| start_size + (pointer - start_pointer))
                            .or(state.last_size_request);
                        if let Some(requested) = requested
                            && requested.x.is_finite()
                            && requested.y.is_finite()
                            && requested.x > 0.0
                            && requested.y > 0.0
                        {
                            if response.drag_stopped() {
                                state.release_fit = Some(resize_fit_for_size(requested));
                                state.settling_fit = state.release_fit.map(|fit| fit.size);
                            } else if state.last_size_request != Some(requested) {
                                ui.ctx()
                                    .send_viewport_cmd(egui::ViewportCommand::InnerSize(requested));
                                state.last_size_request = Some(requested);
                            }
                        }
                        if response.drag_stopped() {
                            state.start_size = None;
                            state.start_pointer = None;
                            state.last_size_request = None;
                        }
                    }
                }
            });
        });
}

/// Shared fixed-height titlebar and its right-aligned native controls.
pub(crate) fn titlebar_panel(
    ui: &mut Ui,
    drag_state: &mut TitlebarDragState,
    root_pointer: Option<egui::Pos2>,
) {
    titlebar_panel_for_platform(
        ui,
        drag_state,
        current_gesture_platform(),
        root_pointer,
    );
}

fn titlebar_panel_for_platform(
    ui: &mut Ui,
    drag_state: &mut TitlebarDragState,
    platform: GesturePlatform,
    root_pointer: Option<egui::Pos2>,
) {
    egui::Panel::top("titlebar")
        .exact_size(style::TITLEBAR_HEIGHT_PX)
        .frame(titlebar_frame())
        .show_separator_line(false)
        .show(ui, |ui| {
            titlebar_ui(ui, drag_state, platform, root_pointer)
        });
}

fn titlebar_frame() -> Frame {
    Frame::new()
        .fill(Color32::TRANSPARENT)
        .inner_margin(egui::Margin::ZERO)
}

fn resize_grip_frame() -> Frame {
    Frame::new()
        .fill(style::BOARD_DARK)
        .corner_radius(0)
        .inner_margin(egui::Margin::ZERO)
}

/// Reconstruct the screen-space pointer in logical points from the reported
/// viewport geometry and the viewport-local pointer position.
fn reported_global_pointer(
    viewport: &egui::ViewportInfo,
    local_pointer: Option<egui::Pos2>,
) -> Option<egui::Pos2> {
    let local_pointer = local_pointer?;
    let content_origin = viewport
        .inner_rect
        .map(|rect| rect.min)
        .or_else(|| viewport.outer_rect.map(|rect| rect.min))?;
    Some(content_origin + local_pointer.to_vec2())
}

/// Render the draggable title surface and the two native-window controls.
/// `root_pointer` is the exact screen pointer in logical points when the
/// platform can provide it; app-managed drags prefer it over reconstructing
/// a pointer from lagging viewport geometry.
fn titlebar_ui(
    ui: &mut Ui,
    drag_state: &mut TitlebarDragState,
    platform: GesturePlatform,
    root_pointer: Option<egui::Pos2>,
) {
    let titlebar_rect = ui.max_rect();
    let regions = titlebar_regions(titlebar_rect.width());
    ui.with_layout(
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            Frame::new()
                .fill(Color32::TRANSPARENT)
                .inner_margin(egui::Margin::ZERO)
                .show(ui, |ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(regions.controls_width, style::TITLEBAR_HEIGHT_PX),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            let button_size = Vec2::new(
                                regions.control_button_width,
                                style::TITLEBAR_HEIGHT_PX,
                            );
                            let close = ui
                                .add_sized(
                                    button_size,
                                    egui::Button::new(
                                        RichText::new("×").color(style::TEXT_STRONG),
                            )
                                .frame(false),
                            )
                                .on_hover_text("Close");
                            style::paint_pressed_overlay(
                                ui,
                                &close,
                                0,
                            );
                            if close.clicked() {
                                ui.ctx().send_viewport_cmd(
                                    TitlebarAction::Close.viewport_command(),
                                );
                            }
                            let minimize = ui
                                .add_sized(
                                    button_size,
                                    egui::Button::new(
                                        RichText::new("−").color(style::TEXT_STRONG),
                                    )
                                .frame(false),
                            )
                                .on_hover_text("Minimize");
                            style::paint_pressed_overlay(
                                ui,
                                &minimize,
                                0,
                            );
                            if minimize.clicked() {
                                ui.ctx().send_viewport_cmd(
                                    TitlebarAction::Minimize.viewport_command(),
                                );
                            }
                        },
                    );
                });
            let drag_response = ui
                .allocate_ui_with_layout(
                    Vec2::new(regions.drag_width, style::TITLEBAR_HEIGHT_PX),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.interact(
                            ui.max_rect(),
                            ui.scope_id().with("drag-region"),
                            Sense::click_and_drag(),
                        )
                    },
                )
                .inner;
        if platform == GesturePlatform::Linux
            && drag_response.is_pointer_button_down_on()
            && drag_state.start_position.is_none()
            && drag_state.pressed_root_pointer.is_none()
        {
            drag_state.pressed_root_pointer = root_pointer;
        }
        if titlebar_drag_action(drag_response.drag_started()).is_some() {
            match route_window_gesture(platform, WindowGesture::TitlebarMove) {
                GestureRoute::Native(command) => ui.ctx().send_viewport_cmd(command),
                GestureRoute::AppManagedGeometry => {
                    let anchor_root_pointer =
                        drag_state.pressed_root_pointer.or(root_pointer);
                    let start = ui.ctx().input(|input| {
                        let viewport = input.viewport();
                        let outer_position = viewport.outer_rect?.min;
                        let pointer = input
                            .pointer
                            .press_origin()
                            .or_else(|| input.pointer.interact_pos());
                        let global_pointer = anchor_root_pointer
                            .or_else(|| reported_global_pointer(viewport, pointer))?;
                        Some((outer_position, global_pointer))
                    });
                    if let Some((outer_position, global_pointer)) = start {
                        drag_state.start_position = Some(outer_position);
                        drag_state.start_pointer = Some(global_pointer);
                        drag_state.last_requested_position = Some(outer_position);
                        drag_state.absolute_pointer = anchor_root_pointer.is_some();
                    }
                }
            }
        }
        if platform == GesturePlatform::Linux
            && (drag_response.dragged() || drag_response.drag_stopped())
            && let (Some(start_position), Some(start_pointer)) =
                (drag_state.start_position, drag_state.start_pointer)
        {
            // Prefer the exact root pointer; it shares the coordinate space
            // of `OuterPosition` and does not depend on late move feedback.
            // Without it, reconstruct from reported geometry: a requested
            // move may not have been applied yet, so an optimistically
            // advanced origin would feed that lag back in.
            let global_pointer = if drag_state.absolute_pointer {
                root_pointer
            } else {
                ui.ctx().input(|input| {
                    reported_global_pointer(
                        input.viewport(),
                        input.pointer.interact_pos(),
                    )
                })
            };
            if let Some(global_pointer) = global_pointer {
                let next_position = start_position + (global_pointer - start_pointer);
                if drag_state.last_requested_position != Some(next_position)
                    && next_position.x.is_finite()
                    && next_position.y.is_finite()
                {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::OuterPosition(next_position));
                    drag_state.last_requested_position = Some(next_position);
                }
            }
        }
        if drag_response.drag_stopped() {
            drag_state.start_position = None;
            drag_state.start_pointer = None;
            drag_state.last_requested_position = None;
            drag_state.absolute_pointer = false;
            drag_state.pressed_root_pointer = None;
        } else if platform == GesturePlatform::Linux
            && drag_state.start_position.is_none()
            && !drag_response.is_pointer_button_down_on()
        {
            drag_state.pressed_root_pointer = None;
        }
        },
    );
    ui.painter().text(
        egui::pos2(
            titlebar_rect.min.x + regions.title_center_x,
            titlebar_rect.center().y,
        ),
        egui::Align2::CENTER_CENTER,
        "GuzGan",
        egui::FontId::proportional(16.0),
        style::TEXT_STRONG,
    );
}

/// The toolbar's icon row: exactly the screen's offers, each actionable
/// per [`action_available`] — the registry SVGs as the button faces
/// (they carry their own tactile tile art, so the button itself stays
/// transparent), a tooltip per icon.
fn toolbar_row_ui(
    ui: &mut Ui,
    screen: &Screen,
    scale: f32,
    chess960_enabled: bool,
) -> Option<ToolbarAction> {
    let mut clicked = None;
    for action in toolbar_offers(screen, chess960_enabled) {
        let tooltip = action.tooltip();
        let widget = icon_image(*action)
            .fit_to_exact_size(Vec2::splat(style::icon_button_size(scale)))
            .sense(Sense::click())
            .alt_text(tooltip);
        let enabled = action_available(*action, screen);
        let response = ui.add_enabled(enabled, widget).on_hover_text(tooltip);
        style::paint_pressed_overlay(ui, &response, (7.0 * scale).round() as u8);
        if response.clicked() {
            clicked = Some(*action);
        }
    }
    clicked
}

/// The registry SVG of one toolbar action.
fn icon_image(action: ToolbarAction) -> Image<'static> {
    match action {
        ToolbarAction::NewGame => pieces::icon_new(),
        ToolbarAction::NewGameChess960 => pieces::icon_chess960(),
        ToolbarAction::Flip => pieces::icon_flip(),
        ToolbarAction::TakeBack => pieces::icon_takeback(),
        ToolbarAction::Resign => pieces::icon_resign(),
        ToolbarAction::OfferDraw => pieces::icon_draw(),
        ToolbarAction::Prev => pieces::icon_prev(),
        ToolbarAction::Next => pieces::icon_next(),
    }
}

/// The minimal clock readout: both sides' remaining time, the bottom
/// player's clock first, the running side subtly highlighted (an accent
/// tile with strong ink; the resting side stays plain and weak).
/// Nothing else — no names, no ratings.
fn clock_readout_ui(ui: &mut Ui, session: &GameSession, scale: f32) {
    let (bottom, top) = clock_order(session.orientation);
    // Called inside the toolbar's already-centered horizontal layout.
    // Do not add a nested `ui.horizontal`: its default interact-height
    // is shorter than the 52px clock tiles and top-offsets the row.
    clock_tile(ui, session, bottom, scale);
    ui.add_space(clock_gap(scale));
    clock_tile(ui, session, top, scale);
}

/// One side's remaining time as a small fixed-width tile — the active
/// side's is accent-filled with strong ink, the resting side's plain.
fn clock_tile(ui: &mut Ui, session: &GameSession, color: Color, scale: f32) {
    let running = session.outcome.is_none()
        && session.clock_started
        && session.clock.active() == color;
    let (rect, _) = ui.allocate_exact_size(clock_tile_size(scale), Sense::hover());
    let (fill, stroke, text) = if running {
        (
            style::ACCENT,
            Stroke::new(2.0, style::BORDER),
            style::TEXT_STRONG,
        )
    } else {
        (
            style::BOARD_DARK,
            Stroke::new(1.0, style::ACCENT),
            style::BG,
        )
    };
    let painter = ui.painter();
    painter.rect_filled(rect, style::BUTTON_ROUNDING, fill);
    painter.rect_stroke(
        rect,
        style::BUTTON_ROUNDING,
        stroke,
        StrokeKind::Inside,
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::centered_and_justified(
                egui::Direction::LeftToRight,
            )),
        |ui| {
            ui.label(
                RichText::new(clock_display(&session.clock.remaining(color)))
                    .font(style::clock_font_id(clock_font_size(scale)))
                    .color(text),
            );
        },
    );
}

/// The Setup popup: the `.game-window`-framed New Game form over the
/// board — the time controls as tactile toggle buttons, the color choice
/// as the two king images, the max-rating slider; a refusal keeps the
/// popup open with the engine's message.
fn setup_popup_ui(
    ui: &mut Ui,
    setup: &mut SetupState,
    ratings: [(&'static str, i64); 2],
) -> PopupClick {
    let mut click = PopupClick::None;
    egui::Modal::new(egui::Id::unique("guzgan-setup"))
        .frame(style::popup_frame())
        .show(ui.ctx(), |ui| {
            // Constrain the modal content to the setup-card width.
            // A minimum alone lets horizontal row spacers measure against
            // the whole monitor, expanding the popup to full-window size.
            ui.set_width(SETUP_POPUP_PX);
            let item_spacing = ui.spacing().item_spacing.x;
            setup_time_controls_ui(ui, &mut setup.tc, ratings);
            ui.add_space(POPUP_GAP);

            centered_popup_row(ui, 2.0 * KING_TILE_PX + item_spacing, |ui| {
                for color in [Color::White, Color::Black] {
                    if king_tile(ui, color, setup.player_color == color).clicked() {
                        setup.player_color = color;
                    }
                }
            });
            ui.add_space(POPUP_GAP);

            setup_elo_slider_ui(ui, setup);
            ui.add_space(POPUP_GAP);

            if let Some(error) = setup.error.as_deref() {
                ui.label(RichText::new(error).color(Color32::RED));
                ui.add_space(POPUP_GAP);
            }

            let starting = setup.starting;
            centered_popup_row(ui, 2.0 * 96.0 + item_spacing, |ui| {
                let response = ui.add_enabled(!starting, style::game_button("Cancel"));
                style::paint_pressed_overlay(ui, &response, style::BUTTON_ROUNDING);
                if response.clicked() {
                    click = PopupClick::Cancel;
                }
                let response = ui.add_enabled(!starting, style::game_button("Play"));
                style::paint_pressed_overlay(ui, &response, style::BUTTON_ROUNDING);
                if response.clicked() {
                    click = PopupClick::Play;
                }
            });
        });
    click
}

/// The two rating values for the active start variant, rounded for the
/// compact New Game summary. No rating from the inactive variant escapes.
fn setup_rating_rows(
    ratings: &RatingSet,
    mode: CastlingMode,
) -> [(&'static str, i64); 2] {
    let (blitz, rapid) = match mode {
        CastlingMode::Standard => (
            RatingCategory::StandardBlitz,
            RatingCategory::StandardRapid,
        ),
        CastlingMode::Chess960 => (
            RatingCategory::Chess960Blitz,
            RatingCategory::Chess960Rapid,
        ),
    };
    [
        (
            "Blitz",
            ratings
                .get_category_or_default(blitz)
                .rating
                .round() as i64,
        ),
        (
            "Rapid",
            ratings
                .get_category_or_default(rapid)
                .rating
                .round() as i64,
        ),
    ]
}

/// The selected max-Elo value with a slider spanning the popup's inner
/// width, leaving equal margins on both sides.
fn setup_elo_slider_ui(ui: &mut Ui, setup: &mut SetupState) {
    let (min, max) = setup.elo_bounds;
    ui.vertical(|column| {
        column.set_width(SETUP_POPUP_PX);
        let slider_width = SETUP_POPUP_PX - 2.0 * SETUP_SLIDER_MARGIN_PX;
        column.add_sized(
            Vec2::new(SETUP_POPUP_PX, 26.0),
            egui::Label::new(
                RichText::new(setup.max_elo.to_string())
                    .font(style::bold_font_id(SETUP_RATING_LABEL_TEXT_PX))
                    .color(style::TEXT_STRONG),
            )
            .halign(egui::Align::Center),
        );
        column.allocate_ui_with_layout(
            Vec2::new(SETUP_POPUP_PX, 24.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |row| {
                row.spacing_mut().item_spacing.x = 0.0;
                row.spacing_mut().slider_width = slider_width;
                row.add_space(SETUP_SLIDER_MARGIN_PX);
                row.scope(|slider_ui| {
                    style_rating_slider_track(slider_ui);
                    slider_ui.add_sized(
                        Vec2::new(slider_width, 24.0),
                        egui::Slider::new(&mut setup.max_elo, min..=max).show_value(false),
                    );
                });
                row.add_space(SETUP_SLIDER_MARGIN_PX);
            },
        );
    });
}

/// Total width of the four equal time-control buttons plus their gaps.
fn setup_time_controls_width(item_spacing: f32) -> f32 {
    let count = TimeControl::ALL.len() as f32;
    count * SETUP_TIME_CONTROL_WIDTH_PX + (count - 1.0) * item_spacing
}

/// Render the variant ratings above the centered four-control selector.
fn setup_time_controls_ui(
    ui: &mut Ui,
    selected_tc: &mut TimeControl,
    ratings: [(&'static str, i64); 2],
) {
    let item_spacing = ui.spacing().item_spacing.x;
    let controls_width = setup_time_controls_width(item_spacing);
    centered_popup_row(ui, controls_width, |row| {
        row.vertical(|column| {
            column.set_width(controls_width);
            setup_rating_labels_ui(column, ratings, controls_width);
            column.add_space(SETUP_RATING_LABEL_GAP_PX);
            column.horizontal(|controls| {
                for tc in TimeControl::ALL {
                    // The chosen control paints as the accent tile — the
                    // explicit builder fill would otherwise override the
                    // selection visuals, so the state is spelled out.
                    let selected = *selected_tc == tc;
                    let fill = if selected { style::ACCENT } else { style::BG };
                    let response = controls.add(
                        style::game_button_with_text_size(
                            tc.label(),
                            SETUP_TIME_CONTROL_TEXT_PX,
                        )
                        .min_size(Vec2::new(
                            SETUP_TIME_CONTROL_WIDTH_PX,
                            SETUP_TIME_CONTROL_HEIGHT_PX,
                        ))
                        .fill(fill)
                        .selected(selected),
                    );
                    style::paint_pressed_overlay(controls, &response, style::BUTTON_ROUNDING);
                    if response.clicked() {
                        *selected_tc = tc;
                    }
                }
            });
        });
    });
}

/// Render the two rounded ratings: Blitz left-aligned over its two controls
/// and Rapid right-aligned over the other two.
fn setup_rating_labels_ui(ui: &mut Ui, ratings: [(&'static str, i64); 2], width: f32) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(width, SETUP_RATING_LABEL_HEIGHT_PX),
        Sense::hover(),
    );
    let painter = ui.painter();
    let font = style::bold_font_id(SETUP_RATING_LABEL_TEXT_PX);
    painter.text(
        egui::pos2(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!("{}: {}", ratings[0].0, ratings[0].1),
        font.clone(),
        style::TEXT_STRONG,
    );
    painter.text(
        egui::pos2(rect.right(), rect.center().y),
        egui::Align2::RIGHT_CENTER,
        format!("{}: {}", ratings[1].0, ratings[1].1),
        font,
        style::TEXT_STRONG,
    );
}

/// Match the rating slider rail to the toolbar without recoloring other
/// selection widgets in the New Game popup.
fn style_rating_slider_track(ui: &mut Ui) {
    ui.style_mut().visuals.widgets.inactive.bg_fill = style::BOARD_DARK;
}

/// Place a normal horizontal row at the horizontal center of the popup.
/// `horizontal_centered` is intentionally avoided here: egui 0.38 gives
/// it the full remaining vertical height, causing a popup row to consume
/// the modal and push following controls off-screen.
fn centered_popup_row(ui: &mut Ui, content_width: f32, add_contents: impl FnOnce(&mut Ui)) {
    ui.horizontal(|row| {
        row.add_space(((row.available_width() - content_width).max(0.0)) * 0.5);
        add_contents(row);
    });
}

/// One selectable king tile — the color choice shown as the two king
/// piece images (piece_wk / piece_bk), never as text. The whole tile is
/// one click target; the accent fill marks the selection.
fn king_tile(ui: &mut Ui, color: Color, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::splat(KING_TILE_PX), Sense::click());
    let painter = ui.painter_at(rect);
    let fill = if selected { style::ACCENT } else { style::BG };
    painter.rect_filled(rect, style::BUTTON_ROUNDING, fill);
    painter.rect_stroke(
        rect,
        style::BUTTON_ROUNDING,
        Stroke::new(style::BUTTON_BORDER_PX, style::BORDER),
        StrokeKind::Inside,
    );
    pieces::piece(color, Role::King).paint_at(
        ui,
        rect.shrink2(Vec2::splat(KING_TILE_INSET + style::BUTTON_BORDER_PX)),
    );
    let response = response.on_hover_text(color_name(color));
    style::paint_pressed_overlay(ui, &response, style::BUTTON_ROUNDING);
    response
}

/// The Result popup over the final position: one matching symbol and
/// headline, any persistence note, and the one OK button that dismisses it.
fn result_popup_ui(ui: &mut Ui, popup: &ResultPopup) -> bool {
    let mut ok = false;
    egui::Modal::new(egui::Id::unique("guzgan-result"))
        .frame(style::popup_frame())
        .show(ui.ctx(), |ui| {
            ui.set_min_width(RESULT_POPUP_PX);
            ui.vertical_centered(|ui| {
                let presentation = result_presentation(popup);
                ui.add(
                    result_symbol(presentation.symbol)
                        .fit_to_exact_size(Vec2::splat(RESULT_SYMBOL_PX))
                        .alt_text(&presentation.headline),
                );
                ui.add_space(POPUP_GAP);
                ui.label(&presentation.headline);
                if let Some(note) = popup.persistence_note.as_deref() {
                    ui.add_space(POPUP_GAP);
                    ui.label(RichText::new(note).color(Color32::RED));
                }
                ui.add_space(POPUP_GAP);
                let response = ui.add(style::game_button("OK"));
                style::paint_pressed_overlay(ui, &response, style::BUTTON_ROUNDING);
                if response.clicked() {
                    ok = true;
                }
            });
        });
    ok
}

// ---------------------------------------------------------------------------
// Tests — pure parts + the real mock engine, all headless (no window)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Instant;

    use shakmaty::Position;

    use crate::game::chess_from_fen;

    /// Generous wait for one engine event (the mock replies instantly,
    /// so an expired wait means something is broken, not slow).
    const EVENT_WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn app_layout_fit_contains_only_scaled_content_and_fixed_chrome() {
        let viewport = Vec2::new(1000.0, 700.0);
        let metrics = app_layout_metrics();

        assert_eq!(metrics.horizontal_inset, 0.0);
        assert_eq!(
            metrics.vertical_inset,
            style::TITLEBAR_HEIGHT_PX + RESIZE_GRIP_SIZE_PX
        );
        assert_eq!(metrics.toolbar_height, style::ICON_BUTTON_PX);

        let fit = layout::responsive_layout(viewport.x, viewport.y, metrics);
        assert!((fit.scale - 644.0 / (BOARD_TARGET_PX + style::ICON_BUTTON_PX)).abs() < 0.0001);
        assert!((fit.target_height - viewport.y).abs() <= 0.01);
        assert!(fit.target_width <= viewport.x);
        assert_eq!(fit.board_extent / BOARD_TARGET_PX, fit.scale);
    }

    #[test]
    fn titlebar_regions_reserve_two_controls_and_expand_the_drag_surface() {
        assert_eq!(
            titlebar_regions(300.0),
            TitlebarRegions {
                drag_width: 212.0,
                controls_width: 88.0,
                control_button_width: 44.0,
                title_center_x: 150.0,
            }
        );
        assert_eq!(
            titlebar_regions(60.0),
            TitlebarRegions {
                drag_width: 0.0,
                controls_width: 60.0,
                control_button_width: 30.0,
                title_center_x: 30.0,
            }
        );
        assert_eq!(
            titlebar_regions(f32::NAN),
            TitlebarRegions {
                drag_width: 0.0,
                controls_width: 0.0,
                control_button_width: 0.0,
                title_center_x: 0.0,
            }
        );
        assert_eq!(style::TITLEBAR_HEIGHT_PX, 36.0);
    }

    #[test]
    fn shared_chrome_frames_keep_the_titlebar_unfilled_and_resize_strip_square() {
        assert_eq!(titlebar_frame().fill, Color32::TRANSPARENT);

        let grip = resize_grip_frame();
        assert_eq!(grip.fill, style::BOARD_DARK);
        assert_eq!(grip.corner_radius, egui::CornerRadius::same(0));
    }

    #[test]
    fn titlebar_drag_action_is_emitted_only_when_drag_starts_in_the_drag_region() {
        assert_eq!(titlebar_drag_action(false), None);
        assert_eq!(
            titlebar_drag_action(true),
            Some(TitlebarAction::StartDrag)
        );
    }

    #[test]
    fn titlebar_actions_map_to_native_viewport_commands() {
        assert!(matches!(
            TitlebarAction::StartDrag.viewport_command(),
            egui::ViewportCommand::StartDrag
        ));
        assert!(matches!(
            TitlebarAction::Minimize.viewport_command(),
            egui::ViewportCommand::Minimized(true)
        ));
        assert!(matches!(
            TitlebarAction::Close.viewport_command(),
            egui::ViewportCommand::Close
        ));
    }

    #[test]
    fn resize_grip_only_maps_a_drag_started_on_the_grip_to_southeast_resize() {
        assert_eq!(resize_grip_action(false), None);
        assert_eq!(
            resize_grip_action(true),
            Some(ResizeGripAction::SouthEast)
        );
        assert!(matches!(
            ResizeGripAction::SouthEast.viewport_command(),
            egui::ViewportCommand::BeginResize(egui::viewport::ResizeDirection::SouthEast)
        ));
    }

    #[test]
    fn windows_routes_titlebar_move_and_southeast_resize_to_native_commands() {
        assert!(matches!(
            route_window_gesture(GesturePlatform::Windows, WindowGesture::TitlebarMove),
            GestureRoute::Native(egui::ViewportCommand::StartDrag)
        ));
        assert!(matches!(
            route_window_gesture(GesturePlatform::Windows, WindowGesture::SouthEastResize),
            GestureRoute::Native(egui::ViewportCommand::BeginResize(
                egui::viewport::ResizeDirection::SouthEast
            ))
        ));
    }

    #[test]
    fn linux_routes_titlebar_move_and_southeast_resize_to_app_managed_geometry() {
        assert!(matches!(
            route_window_gesture(GesturePlatform::Linux, WindowGesture::TitlebarMove),
            GestureRoute::AppManagedGeometry
        ));
        assert!(matches!(
            route_window_gesture(GesturePlatform::Linux, WindowGesture::SouthEastResize),
            GestureRoute::AppManagedGeometry
        ));
    }

    #[test]
    fn rating_slider_track_uses_toolbar_color_without_changing_parent_visuals() {
        let ctx = egui::Context::default();
        let mut slider_color = None;
        let mut parent_before = None;
        let mut parent_after = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            parent_before = Some(ui.visuals().widgets.inactive.bg_fill);
            ui.scope(|slider_ui| {
                style_rating_slider_track(slider_ui);
                slider_color = Some(slider_ui.visuals().widgets.inactive.bg_fill);
            });
            parent_after = Some(ui.visuals().widgets.inactive.bg_fill);
        });
        output.textures_delta.clear();

        assert_eq!(slider_color, Some(style::BOARD_DARK));
        assert_eq!(parent_after, parent_before);
    }

    fn run_chrome_frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        outer_position: egui::Pos2,
        drag_state: &mut TitlebarDragState,
        platform: GesturePlatform,
    ) -> egui::FullOutput {
        run_chrome_frame_with_root_pointer(
            ctx,
            events,
            outer_position,
            drag_state,
            platform,
            None,
        )
    }

    fn run_chrome_frame_with_root_pointer(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        outer_position: egui::Pos2,
        drag_state: &mut TitlebarDragState,
        platform: GesturePlatform,
        root_pointer: Option<egui::Pos2>,
    ) -> egui::FullOutput {
        let mut viewports = egui::ViewportIdMap::default();
        viewports.insert(
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                outer_rect: Some(egui::Rect::from_min_size(
                    outer_position,
                    Vec2::new(800.0, 600.0),
                )),
                inner_rect: Some(egui::Rect::from_min_size(
                    outer_position,
                    Vec2::new(800.0, 600.0),
                )),
                ..Default::default()
            },
        );
        ctx.run_ui(
            egui::RawInput {
                viewport_id: egui::ViewportId::ROOT,
                viewports,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(800.0, 600.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                titlebar_panel_for_platform(ui, drag_state, platform, root_pointer);
                resize_grip_panel(ui);
                egui::CentralPanel::default().show(ui, |_| {});
            },
        )
    }

    fn run_resize_frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        viewport_size: Vec2,
        drag_state: &mut ResizeDragState,
        pending_fit_size: &mut Option<Vec2>,
        last_viewport_size: &mut Option<Vec2>,
    ) -> Vec<egui::ViewportCommand> {
        let mut viewports = egui::ViewportIdMap::default();
        viewports.insert(
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                inner_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    viewport_size,
                )),
                ..Default::default()
            },
        );
        let mut output = ctx.run_ui(
            egui::RawInput {
                viewport_id: egui::ViewportId::ROOT,
                viewports,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    viewport_size,
                )),
                events,
                ..Default::default()
            },
            |ui| {
                resize_grip_panel_with_state(
                    ui,
                    drag_state,
                    viewport_size,
                    GesturePlatform::Linux,
                );
                egui::CentralPanel::default()
                    .frame(Frame::new().inner_margin(egui::Margin::ZERO))
                    .show(ui, |_| {});
                let fit = layout::responsive_layout(
                    viewport_size.x,
                    viewport_size.y,
                    app_layout_metrics(),
                );
                request_resize_aware_fit(
                    ui.ctx(),
                    drag_state,
                    pending_fit_size,
                    last_viewport_size,
                    viewport_size,
                    Vec2::new(fit.target_width, fit.target_height),
                );
            },
        );
        let commands = output
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        output.textures_delta.clear();
        commands
    }

    fn inner_sizes(commands: &[egui::ViewportCommand]) -> Vec<Vec2> {
        commands
            .iter()
            .filter_map(|command| match command {
                egui::ViewportCommand::InnerSize(size) => Some(*size),
                _ => None,
            })
            .collect()
    }

    fn drag_chrome_to(
        start: egui::Pos2,
        end: egui::Pos2,
        platform: GesturePlatform,
    ) -> Vec<egui::ViewportCommand> {
        let ctx = egui::Context::default();
        let outer_position = egui::pos2(100.0, 200.0);
        let mut drag_state = TitlebarDragState::default();
        let mut initial_output = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerMoved(start)],
            outer_position,
            &mut drag_state,
            platform,
        );
        initial_output.textures_delta.clear();
        let mut press_output = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            outer_position,
            &mut drag_state,
            platform,
        );
        press_output.textures_delta.clear();
        let mut output = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerMoved(end)],
            outer_position,
            &mut drag_state,
            platform,
        );

        let commands = output
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        output.textures_delta.clear();
        commands
    }

    #[test]
    fn linux_titlebar_drag_emits_outer_position_updates_from_pointer_deltas() {
        let commands = drag_chrome_to(
            egui::pos2(200.0, 20.0),
            egui::pos2(220.0, 40.0),
            GesturePlatform::Linux,
        );

        assert!(commands.iter().any(|command| {
            matches!(
                command,
                egui::ViewportCommand::OuterPosition(position)
                    if *position == egui::pos2(120.0, 220.0)
            )
        }));
        assert!(!commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::StartDrag)));
    }

    #[test]
    fn linux_titlebar_drag_stays_put_when_outer_origin_catches_up() {
        let ctx = egui::Context::default();
        let initial_position = egui::pos2(100.0, 200.0);
        let initial_local_pointer = egui::pos2(200.0, 20.0);
        let moved_local_pointer = egui::pos2(220.0, 40.0);
        let mut drag_state = TitlebarDragState::default();

        let mut hover_output = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerMoved(initial_local_pointer)],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        hover_output.textures_delta.clear();
        let mut press_output = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: initial_local_pointer,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        press_output.textures_delta.clear();

        let mut move_output = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerMoved(moved_local_pointer)],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        let move_commands: Vec<_> = move_output
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        move_output.textures_delta.clear();

        let moved_position = egui::pos2(120.0, 220.0);
        assert!(move_commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::OuterPosition(position) if *position == moved_position
        )));
        assert_eq!(
            drag_state.last_requested_position,
            Some(moved_position)
        );

        // The global pointer is unchanged while the window's new origin
        // makes that same point appear at a different viewport-local position.
        let global_pointer = initial_position.to_vec2() + moved_local_pointer.to_vec2();
        let caught_up_local_pointer = egui::pos2(
            global_pointer.x - moved_position.x,
            global_pointer.y - moved_position.y,
        );
        assert_eq!(caught_up_local_pointer, initial_local_pointer);
        assert_ne!(caught_up_local_pointer, moved_local_pointer);

        let mut catch_up_output = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerMoved(caught_up_local_pointer)],
            moved_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        let catch_up_commands: Vec<_> = catch_up_output
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        catch_up_output.textures_delta.clear();

        assert!(!catch_up_commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::OuterPosition(_))));
        assert_eq!(
            drag_state.last_requested_position,
            Some(moved_position)
        );

        let mut release_output = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: caught_up_local_pointer,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            moved_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        release_output.textures_delta.clear();
        assert_eq!(drag_state.start_position, None);
        assert_eq!(drag_state.start_pointer, None);
        assert_eq!(drag_state.last_requested_position, None);
    }

    #[test]
    fn linux_titlebar_drag_reconstructs_pointer_while_reported_origin_lags() {
        let ctx = egui::Context::default();
        let initial_position = egui::pos2(100.0, 200.0);
        let start_local_pointer = egui::pos2(200.0, 20.0);
        let mut drag_state = TitlebarDragState::default();

        let mut hover = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerMoved(start_local_pointer)],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        hover.textures_delta.clear();
        let mut press = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: start_local_pointer,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        press.textures_delta.clear();

        // The pointer moves while the platform still reports the original
        // window origin; each command derives from reported geometry, not
        // from the previous optimistic request.
        let mut first = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerMoved(egui::pos2(220.0, 40.0))],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        let first_commands: Vec<_> = first
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        first.textures_delta.clear();
        assert!(first_commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::OuterPosition(position)
                if *position == egui::pos2(120.0, 220.0)
        )));

        let mut second = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerMoved(egui::pos2(230.0, 50.0))],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        let second_commands: Vec<_> = second
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        second.textures_delta.clear();
        assert!(second_commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::OuterPosition(position)
                if *position == egui::pos2(130.0, 230.0)
        )));
        assert_eq!(
            drag_state.last_requested_position,
            Some(egui::pos2(130.0, 230.0))
        );

        // The window catches up; the same screen pointer now appears at a
        // different local position, producing no further movement.
        let caught_up_position = egui::pos2(130.0, 230.0);
        let caught_up_local = egui::pos2(200.0, 20.0);
        let mut catch_up = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerMoved(caught_up_local)],
            caught_up_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        let catch_up_commands: Vec<_> = catch_up
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        catch_up.textures_delta.clear();
        assert!(!catch_up_commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::OuterPosition(_)
        )));

        let mut release = run_chrome_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: caught_up_local,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            caught_up_position,
            &mut drag_state,
            GesturePlatform::Linux,
        );
        release.textures_delta.clear();
        assert_eq!(drag_state.start_position, None);
        assert_eq!(drag_state.start_pointer, None);
        assert_eq!(drag_state.last_requested_position, None);
    }

    #[test]
    fn linux_titlebar_drag_follows_root_pointer_while_reported_origin_lags() {
        let ctx = egui::Context::default();
        let initial_position = egui::pos2(100.0, 200.0);
        let start_local_pointer = egui::pos2(200.0, 20.0);
        let start_root_pointer = egui::pos2(300.0, 220.0);
        let mut drag_state = TitlebarDragState::default();

        let mut hover = run_chrome_frame_with_root_pointer(
            &ctx,
            vec![egui::Event::PointerMoved(start_local_pointer)],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
            Some(start_root_pointer),
        );
        hover.textures_delta.clear();
        let mut press = run_chrome_frame_with_root_pointer(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: start_local_pointer,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
            Some(start_root_pointer),
        );
        press.textures_delta.clear();
        assert_eq!(drag_state.pressed_root_pointer, Some(start_root_pointer));

        // The X server reports the moved pointer exactly while the window
        // geometry and local pointer still describe the old origin.
        let mut first = run_chrome_frame_with_root_pointer(
            &ctx,
            vec![egui::Event::PointerMoved(egui::pos2(220.0, 40.0))],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
            Some(egui::pos2(320.0, 240.0)),
        );
        let first_commands: Vec<_> = first
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        first.textures_delta.clear();
        assert!(first_commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::OuterPosition(position)
                if *position == egui::pos2(120.0, 220.0)
        )));
        assert_eq!(
            drag_state.last_requested_position,
            Some(egui::pos2(120.0, 220.0))
        );

        // A second motion frame with the origin still lagging and the local
        // pointer unchanged advances by the root-pointer delta only.
        let mut second = run_chrome_frame_with_root_pointer(
            &ctx,
            vec![egui::Event::PointerMoved(egui::pos2(220.0, 40.0))],
            initial_position,
            &mut drag_state,
            GesturePlatform::Linux,
            Some(egui::pos2(330.0, 250.0)),
        );
        let second_commands: Vec<_> = second
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        second.textures_delta.clear();
        assert!(second_commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::OuterPosition(position)
                if *position == egui::pos2(130.0, 230.0)
        )));

        // The window catches up; the unchanged root pointer emits nothing
        // even though the local pointer shifts with the new origin.
        let caught_up_position = egui::pos2(130.0, 230.0);
        let caught_up_local = egui::pos2(200.0, 20.0);
        let mut catch_up = run_chrome_frame_with_root_pointer(
            &ctx,
            vec![egui::Event::PointerMoved(caught_up_local)],
            caught_up_position,
            &mut drag_state,
            GesturePlatform::Linux,
            Some(egui::pos2(330.0, 250.0)),
        );
        let catch_up_commands: Vec<_> = catch_up
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.iter().cloned())
            .collect();
        catch_up.textures_delta.clear();
        assert!(!catch_up_commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::OuterPosition(_))));

        let mut release = run_chrome_frame_with_root_pointer(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: caught_up_local,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            caught_up_position,
            &mut drag_state,
            GesturePlatform::Linux,
            Some(egui::pos2(330.0, 250.0)),
        );
        release.textures_delta.clear();
        assert_eq!(drag_state.start_position, None);
        assert_eq!(drag_state.start_pointer, None);
        assert_eq!(drag_state.last_requested_position, None);
        assert!(!drag_state.absolute_pointer);
        assert_eq!(drag_state.pressed_root_pointer, None);
    }

    #[test]
    fn linux_southeast_drag_stays_live_then_snaps_to_tight_limiting_axis_fit() {
        let ctx = egui::Context::default();
        let mut drag_state = ResizeDragState::default();
        let mut pending_fit_size = None;
        let mut last_viewport_size = None;
        let initial_size = Vec2::new(800.0, 600.0);
        let grip_start = egui::pos2(780.0, 580.0);

        let initial_commands = run_resize_frame(
            &ctx,
            vec![egui::Event::PointerMoved(grip_start)],
            initial_size,
            &mut drag_state,
            &mut pending_fit_size,
            &mut last_viewport_size,
        );
        assert_eq!(inner_sizes(&initial_commands).len(), 1);

        let press_commands = run_resize_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: grip_start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            initial_size,
            &mut drag_state,
            &mut pending_fit_size,
            &mut last_viewport_size,
        );
        assert!(inner_sizes(&press_commands).is_empty());

        let first_drag_commands = run_resize_frame(
            &ctx,
            vec![egui::Event::PointerMoved(egui::pos2(789.0, 590.0))],
            initial_size,
            &mut drag_state,
            &mut pending_fit_size,
            &mut last_viewport_size,
        );
        assert_eq!(inner_sizes(&first_drag_commands), vec![Vec2::new(809.0, 610.0)]);
        assert_eq!(first_drag_commands.len(), 1);
        assert!(!first_drag_commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::BeginResize(_)
        )));

        let second_drag_commands = run_resize_frame(
            &ctx,
            vec![egui::Event::PointerMoved(egui::pos2(795.0, 600.0))],
            Vec2::new(809.0, 610.0),
            &mut drag_state,
            &mut pending_fit_size,
            &mut last_viewport_size,
        );
        assert_eq!(inner_sizes(&second_drag_commands), vec![Vec2::new(815.0, 620.0)]);
        assert_eq!(second_drag_commands.len(), 1);

        let release_commands = run_resize_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: egui::pos2(800.0, 610.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            Vec2::new(815.0, 620.0),
            &mut drag_state,
            &mut pending_fit_size,
            &mut last_viewport_size,
        );
        let final_size = resize_fit_for_size(Vec2::new(820.0, 630.0)).size;
        assert_eq!(inner_sizes(&release_commands), vec![final_size]);
        assert_eq!(release_commands.len(), 1);
        assert_eq!(pending_fit_size, Some(final_size));

        let settled_commands = run_resize_frame(
            &ctx,
            Vec::new(),
            final_size,
            &mut drag_state,
            &mut pending_fit_size,
            &mut last_viewport_size,
        );
        assert!(inner_sizes(&settled_commands).is_empty());

        let fit = layout::responsive_layout(820.0, 630.0, app_layout_metrics());
        let tighter_axis_scale = ((630.0 - app_layout_metrics().vertical_inset)
            / (BOARD_TARGET_PX + style::ICON_BUTTON_PX))
            .clamp(0.5, 1.5);
        assert_eq!(fit.scale, tighter_axis_scale);
        assert_eq!(fit.target_width, fit.board_extent);
        assert_eq!(
            fit.target_height,
            fit.board_extent
                + fit.toolbar_height
                + style::TITLEBAR_HEIGHT_PX
                + RESIZE_GRIP_SIZE_PX
        );
        assert!(final_size.x < 820.0);
        assert_eq!(final_size.y, 630.0);
        assert_eq!(drag_state.settling_fit, None);
    }

    #[test]
    fn windows_titlebar_drag_emits_native_start_drag() {
        let commands = drag_chrome_to(
            egui::pos2(200.0, 20.0),
            egui::pos2(220.0, 40.0),
            GesturePlatform::Windows,
        );

        assert!(commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::StartDrag)));
        assert!(!commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::OuterPosition(_))));
    }

    #[test]
    fn southeast_grip_drag_uses_the_current_platform_route_when_dragging_starts() {
        let commands = drag_chrome_to(
            egui::pos2(790.0, 590.0),
            egui::pos2(810.0, 610.0),
            current_gesture_platform(),
        );

        assert_eq!(
            commands.iter().any(|command| matches!(
                command,
                egui::ViewportCommand::BeginResize(
                    egui::viewport::ResizeDirection::SouthEast
                )
            )),
            matches!(
                route_window_gesture(
                    current_gesture_platform(),
                    WindowGesture::SouthEastResize
                ),
                GestureRoute::Native(egui::ViewportCommand::BeginResize(
                    egui::viewport::ResizeDirection::SouthEast
                ))
            )
        );
    }

    #[test]
    fn viewport_size_change_requests_a_single_followup_frame() {
        let mut previous = None;

        assert!(!viewport_size_changed_since_last_frame(
            &mut previous,
            Vec2::new(800.0, 600.0),
        ));
        assert!(!viewport_size_changed_since_last_frame(
            &mut previous,
            Vec2::new(800.4, 600.4),
        ));
        assert!(viewport_size_changed_since_last_frame(
            &mut previous,
            Vec2::new(800.0, 646.0),
        ));
        assert!(!viewport_size_changed_since_last_frame(
            &mut previous,
            Vec2::new(800.0, 646.0),
        ));
    }

    #[test]
    fn independent_manual_resize_discards_stale_fit_target() {
        let pending_target = Vec2::new(900.0, 900.0);
        let original_viewport = Vec2::new(784.0, 860.0);
        let manually_resized_viewport = Vec2::new(640.0, 720.0);
        let mut pending = Some(pending_target);
        let mut previous = Some(original_viewport);

        assert_eq!(
            observe_viewport_size(&mut pending, &mut previous, original_viewport),
            ViewportObservation::Unchanged
        );
        assert_eq!(pending, Some(pending_target));

        assert_eq!(
            observe_viewport_size(&mut pending, &mut previous, manually_resized_viewport),
            ViewportObservation::IndependentResize
        );
        assert_eq!(pending, None);
        assert_eq!(previous, Some(manually_resized_viewport));
    }

    #[test]
    fn viewport_reaching_pending_fit_target_acknowledges_the_request() {
        let requested_target = Vec2::new(720.0, 790.0);
        let observed_target = Vec2::new(720.5, 789.5);
        let mut pending = Some(requested_target);
        let mut previous = Some(Vec2::new(784.0, 860.0));

        assert_eq!(
            observe_viewport_size(&mut pending, &mut previous, observed_target),
            ViewportObservation::FitAcknowledged
        );
        assert_eq!(pending, None);
        assert_eq!(previous, Some(observed_target));
    }

    #[test]
    fn viewport_geometry_updates_the_latest_window_state_in_logical_points() {
        let viewport = egui::ViewportInfo {
            inner_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::new(0.0, 0.0),
                Vec2::new(784.0, 860.0),
            )),
            outer_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::new(-120.6, 33.6),
                Vec2::new(800.0, 900.0),
            )),
            ..Default::default()
        };
        let mut latest = None;

        update_window_state(&mut latest, &viewport, 1.25);

        assert_eq!(
            latest,
            Some(config::WindowState {
                scale: 1.25,
                outer_position: [-121, 34],
            })
        );
    }

    #[test]
    fn unavailable_viewport_geometry_keeps_the_last_state_and_config_unchanged() {
        let previous = config::WindowState {
            scale: 0.8,
            outer_position: [-640, 120],
        };
        let mut latest = Some(previous);
        update_window_state(&mut latest, &egui::ViewportInfo::default(), 1.0);
        assert_eq!(latest, Some(previous));

        let dir = TempDir::new("window-no-geometry");
        let path = dir.paths().config_file;
        let original = "# Keep the existing file intact.\nengine_command = \"stockfish\"\n";
        fs::write(&path, original).expect("seed config");

        persist_captured_window_state(&path, None).expect("missing geometry is a no-op");

        assert_eq!(fs::read_to_string(path).expect("read unchanged config"), original);
    }

    #[test]
    fn captured_window_state_is_persisted_through_the_config_helper() {
        let dir = TempDir::new("window-captured-state");
        let path = dir.paths().config_file;
        fs::write(&path, "engine_command = \"stockfish\"\n").expect("seed config");
        let state = config::WindowState {
            scale: 1.25,
            outer_position: [-121, 34],
        };

        persist_captured_window_state(&path, Some(state)).expect("captured geometry is saved");

        let saved = config::load_config(&path).expect("saved config remains valid");
        assert_eq!(saved.window, Some(state));
    }

    #[test]
    fn clock_metrics_preserve_baseline_and_scale_together() {
        assert_eq!(clock_tile_size(1.0), Vec2::new(88.0, 48.0));
        assert_eq!(clock_gap(1.0), 8.0);
        assert_eq!(clock_group_leading_space(500.0, 200.0, 1.0), 298.0);
        assert_eq!(clock_font_size(1.0), 20.0);

        assert_eq!(clock_tile_size(0.5), Vec2::new(44.0, 24.0));
        assert_eq!(clock_gap(0.5), 4.0);
        assert_eq!(clock_group_leading_space(500.0, 200.0, 0.5), 299.0);
        assert_eq!(clock_group_leading_space(200.0, 201.0, 1.0), 0.0);
        assert_eq!(clock_font_size(0.5), 10.0);
    }

    /// Unique temp directory per test, removed on drop even when an
    /// assertion panics — tests stay independent and leave nothing
    /// behind (same pattern as the config module).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("guzgan-app-{tag}-{pid}"));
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
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The mock engine's receive log: one file per test, removed on
    /// drop — the wire-level observability aid from `tests/engine_mock.rs`.
    struct TempLog(PathBuf);

    impl TempLog {
        fn new(tag: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("guzgan-app-{tag}-{}.log", std::process::id()));
            let _ = fs::remove_file(&path);
            Self(path)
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

    /// The mock engine command for headless tests, optionally with CLI
    /// flags. `CARGO_BIN_EXE_*` is set only when compiling integration
    /// tests or benchmarks (per the Cargo Book), so the plain `env!`
    /// the task spec suggested cannot compile in these unit tests; the
    /// approved deviation is `option_env!` plus locating the sibling
    /// binary cargo built next to this test executable. CI can provide an
    /// explicit runtime path when Cargo places that binary elsewhere.
    fn mock_engine_command(extra_args: &str) -> String {
        let path = option_env!("CARGO_BIN_EXE_mock_engine")
            .map(str::to_owned)
            .or_else(|| std::env::var("GUZGAN_MOCK_ENGINE").ok())
            .unwrap_or_else(mock_engine_sibling_path);
        if extra_args.is_empty() {
            path
        } else {
            format!("{path} {extra_args}")
        }
    }

    /// Absolute path of the mock binary cargo placed in the same
    /// target/&lt;profile&gt; directory this test executable runs from
    /// (this test lives in .../deps/, the mock in .../ itself).
    fn mock_engine_sibling_path() -> String {
        let exe = std::env::current_exe().expect("the test executable has a path");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("the test executable sits in target/<profile>/deps");
        let mock = profile_dir.join(format!("mock_engine{}", std::env::consts::EXE_SUFFIX));
        assert!(
            mock.is_file(),
            "mock engine binary not found at {} — cargo test builds it",
            mock.display()
        );
        mock.display().to_string()
    }

    #[test]
    fn mock_engine_command_uses_platform_executable_suffix() {
        let path = PathBuf::from(mock_engine_command(""));
        let expected = format!("mock_engine{}", std::env::consts::EXE_SUFFIX);

        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(expected.as_str())
        );
    }

    /// The mock engine wrapped the way the app holds it.
    fn mock_engine(extra_args: &str) -> Arc<Mutex<UciEngine>> {
        let engine = UciEngine::spawn(&mock_engine_command(extra_args)).expect("mock spawns");
        Arc::new(Mutex::new(engine))
    }

    /// A session against a freshly spawned mock, under the given
    /// control, playing the given color at a 1500 max rating.
    fn mock_session(engine: &Arc<Mutex<UciEngine>>, player_color: Color, tc: TimeControl) -> GameSession {
        let session = start_session(engine, tc, player_color, 1500, "Adrian")
            .expect("the mock supports strength limiting");
        if session.outcome.is_none() && session.game.turn() != session.player_color {
            await_request_write(&session);
        }
        session
    }

    /// Wait for one worker-thread `position`/`go` write to finish before a
    /// headless test polls the engine event receiver. Production UI code
    /// never calls this blocking test seam.
    fn await_request_write(session: &GameSession) {
        match session.request_results.recv_timeout(EVENT_WAIT) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => panic!("engine request write failed: {error}"),
            Err(error) => panic!("engine request worker did not finish: {error}"),
        }
    }

    /// Feed engine events into the session until the engine's reply is
    /// in — the turn is back to the player, or the game ended. Bounded,
    /// so a broken mock fails the test instead of hanging it.
    fn await_engine_reply(session: &mut GameSession) {
        let deadline = Instant::now() + EVENT_WAIT;
        while session.game.turn() != session.player_color && session.outcome.is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "no engine reply within {EVENT_WAIT:?}");
            let slice = remaining.min(FORWARD_POLL);
            let event = {
                let engine = session
                    .engine
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                engine.events().recv_timeout(slice)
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

    /// The next engine event, bounded — for the one-event cases where
    /// the reply must NOT flip the turn (an ignored illegal move).
    fn next_event(session: &GameSession) -> EngineEvent {
        let deadline = Instant::now() + EVENT_WAIT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "no engine event within {EVENT_WAIT:?}");
            let event = {
                let engine = session
                    .engine
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                engine.events().recv_timeout(remaining.min(FORWARD_POLL))
            };
            match event {
                Ok(event) => return event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => panic!("engine event channel closed"),
            }
        }
    }

    /// Forward scores and other chatter until one deterministic engine
    /// reply has been applied to the session.
    fn deliver_next_bestmove(session: &mut GameSession) {
        loop {
            let event = next_event(session);
            let is_bestmove = matches!(event, EngineEvent::BestMove { .. });
            session.on_engine_event(event);
            if is_bestmove {
                return;
            }
        }
    }

    /// The player completes a board-style move: the same legality query
    /// the board widget uses, then the session's move entry point.
    fn player_plays(session: &mut GameSession, from: Square, to: Square) {
        let m = session
            .game
            .move_from_to(from, to)
            .unwrap_or_else(|| panic!("no legal move {from:?} -> {to:?}"));
        session.on_player_move(m).expect("the board's move applies");
        if session.outcome.is_none() && session.game.turn() != session.player_color {
            await_request_write(session);
        }
    }

    /// Finalize a session into a temp-dir-backed report: fresh ratings,
    /// injected paths — the production flow with injected locations.
    fn finalize(session: GameSession, dir: &TempDir) -> (Report, RatingSet) {
        let mut ratings = RatingSet::default();
        let report = finish_game(session, &mut ratings, &dir.paths());
        (report, ratings)
    }

    /// The single PGN the finalizer wrote into a temp games dir.
    fn sole_pgn(dir: &TempDir) -> String {
        let games = dir.paths().games_dir;
        let mut found: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(&games).expect("the games dir exists") {
            found.push(entry.expect("readable entry").path());
        }
        assert_eq!(found.len(), 1, "exactly one PGN per finished game");
        fs::read_to_string(&found[0]).expect("the PGN is readable")
    }

    #[test]
    fn rating_category_mapping_covers_both_variants_and_all_time_controls() {
        let standard = GameState::new();
        let chess960 = GameState::from_position(
            chess960_from_scharnagl(518).expect("index 518 is valid"),
            CastlingMode::Chess960,
        );
        let cases = [
            (&standard, TimeControl::Blitz3Plus2, RatingCategory::StandardBlitz),
            (&standard, TimeControl::Blitz5Plus3, RatingCategory::StandardBlitz),
            (&standard, TimeControl::Rapid10Plus5, RatingCategory::StandardRapid),
            (&standard, TimeControl::Rapid15Plus10, RatingCategory::StandardRapid),
            (&chess960, TimeControl::Blitz3Plus2, RatingCategory::Chess960Blitz),
            (&chess960, TimeControl::Blitz5Plus3, RatingCategory::Chess960Blitz),
            (&chess960, TimeControl::Rapid10Plus5, RatingCategory::Chess960Rapid),
            (&chess960, TimeControl::Rapid15Plus10, RatingCategory::Chess960Rapid),
        ];

        for (game, tc, expected) in cases {
            assert_eq!(rating_category_for(game, tc), expected, "{game:?} {tc:?}");
        }
    }

    #[test]
    fn finished_games_update_only_the_variant_and_speed_rating_category() {
        let cases = [
            (
                GameState::new(),
                TimeControl::Blitz3Plus2,
                RatingCategory::StandardBlitz,
            ),
            (
                GameState::new(),
                TimeControl::Rapid15Plus10,
                RatingCategory::StandardRapid,
            ),
            (
                GameState::from_position(
                    chess960_from_scharnagl(518).expect("index 518 is valid"),
                    CastlingMode::Chess960,
                ),
                TimeControl::Blitz5Plus3,
                RatingCategory::Chess960Blitz,
            ),
            (
                GameState::from_position(
                    chess960_from_scharnagl(518).expect("index 518 is valid"),
                    CastlingMode::Chess960,
                ),
                TimeControl::Rapid10Plus5,
                RatingCategory::Chess960Rapid,
            ),
        ];

        for (index, (game, tc, expected_category)) in cases.into_iter().enumerate() {
            let dir = TempDir::new(&format!("category-route-{index}"));
            let mut ratings = RatingSet::default();
            for (category_index, category) in RatingCategory::ALL.into_iter().enumerate() {
                ratings.set_category(
                    category,
                    Glicko2 {
                        rating: 1400.0 + category_index as f64 * 50.0,
                        ..Glicko2::default()
                    },
                );
            }
            let before = ratings.clone();
            let engine = mock_engine("");
            let mut session =
                start_session_with_game(&engine, tc, Color::White, 1500, "Adrian", game)
                    .expect("mock supports both game variants");
            session.resign();

            let report = finish_game(session, &mut ratings, &dir.paths());

            assert_eq!(report.tc, tc, "PGN keeps the selected actual control");
            assert_eq!(report.rating_category, expected_category);
            assert_eq!(
                report.rating_before,
                before.get_category_or_default(expected_category)
            );
            assert_ne!(
                report.rating_after,
                report.rating_before,
                "the completed loss updates its category"
            );
            for category in RatingCategory::ALL {
                if category == expected_category {
                    assert_eq!(
                        ratings.get_category_or_default(category),
                        report.rating_after,
                        "the selected result is applied once to {category:?}"
                    );
                } else {
                    assert_eq!(
                        ratings.get_category_or_default(category),
                        before.get_category_or_default(category),
                        "a game must not update unrelated category {category:?}"
                    );
                }
            }

            let pgn = sole_pgn(&dir);
            assert!(pgn.contains(&format!(
                "[TimeControl \"{}\"]\n",
                tc.pgn_time_control()
            )));
            if expected_category == RatingCategory::Chess960Blitz
                || expected_category == RatingCategory::Chess960Rapid
            {
                assert!(pgn.contains("[Variant \"Chess960\"]\n"));
            } else {
                assert!(!pgn.contains("[Variant "));
            }
        }
    }

    /// A UCI history as the game stores it, for replay-based review
    /// states in the pure tests.
    fn history(uci: &[&str]) -> Vec<String> {
        uci.iter().map(|s| (*s).to_owned()).collect()
    }

    // ---- effective_elo_bounds: declared bounds, fallback ----

    #[test]
    fn effective_elo_bounds_honor_a_declared_range() {
        // Act + Assert — whatever the engine declared is used verbatim.
        assert_eq!(effective_elo_bounds(Some((1400, 2600))), (1400, 2600));
    }

    #[test]
    fn effective_elo_bounds_fall_back_when_undeclared() {
        // Act + Assert — the documented default UCI Elo range.
        assert_eq!(effective_elo_bounds(None), (1320, 3190));
    }

    // ---- clamp_elo ----

    #[test]
    fn clamp_elo_pushes_outside_selections_into_the_bounds() {
        // Act + Assert — below min -> min, above max -> max, inside
        // stays unchanged.
        assert_eq!(clamp_elo(1000, (1320, 3190)), 1320);
        assert_eq!(clamp_elo(5000, (1320, 3190)), 3190);
        assert_eq!(clamp_elo(2000, (1320, 3190)), 2000);
    }

    #[test]
    fn clamp_elo_never_panics_on_reversed_bounds() {
        // A broken engine declaration must not take the app down; the
        // documented behavior prefers the minimum (same rule as
        // engine.rs).
        assert_eq!(clamp_elo(2000, (3190, 1320)), 3190);
    }

    // ---- display helpers ----

    #[test]
    fn clock_display_formats_minutes_and_seconds() {
        // Act + Assert — ten seconds and above stay `m:ss`.
        assert_eq!(clock_display(&Duration::from_secs(180)), "3:00");
        assert_eq!(clock_display(&Duration::from_secs(59)), "0:59");
        assert_eq!(clock_display(&Duration::from_secs(10)), "0:10");
    }

    #[test]
    fn clock_display_switches_to_tenths_under_ten_seconds() {
        // Act + Assert — the flagging range gains a tenths digit.
        assert_eq!(clock_display(&Duration::from_secs(9)), "0:09.0");
        assert_eq!(clock_display(&Duration::from_millis(9_450)), "0:09.4");
        assert_eq!(clock_display(&Duration::ZERO), "0:00.0");
    }

    #[test]
    fn the_clock_readout_orders_the_bottom_player_first_per_view() {
        // Act + Assert — the White view lists White's clock first; the
        // Black view (the flipped orientation) Black's — the Flip Board
        // toggle re-orders the readout accordingly.
        assert_eq!(clock_order(Orientation::White), (Color::White, Color::Black));
        assert_eq!(clock_order(Orientation::Black), (Color::Black, Color::White));
    }

    // ---- pure outcome mappings ----

    #[test]
    fn outcome_scores_map_every_end_to_the_players_glicko_result() {
        // Act + Assert — wins and losses follow the winner; every draw
        // is a draw; abandonment is never rated.
        let white = Color::White;
        assert_eq!(
            outcome_score(
                GameOutcome::Win {
                    winner: Color::White,
                    reason: WinReason::Mate,
                },
                white
            ),
            Some(Score::Win)
        );
        assert_eq!(
            outcome_score(
                GameOutcome::Win {
                    winner: Color::Black,
                    reason: WinReason::Timeout,
                },
                white
            ),
            Some(Score::Loss)
        );
        assert_eq!(
            outcome_score(GameOutcome::Draw { reason: DrawReason::Agreed }, white),
            Some(Score::Draw)
        );
        assert_eq!(
            outcome_score(GameOutcome::Draw { reason: DrawReason::Stalemate }, Color::Black),
            Some(Score::Draw)
        );
        assert_eq!(outcome_score(GameOutcome::Abandoned, white), None);
    }

    #[test]
    fn timeout_and_checkmate_symbols_follow_the_players_perspective() {
        for player_color in [Color::White, Color::Black] {
            let opponent = player_color.other();
            for (reason, win_symbol, loss_symbol) in [
                (
                    WinReason::Timeout,
                    ResultKind::TimeoutWin,
                    ResultKind::TimeoutLoss,
                ),
                (WinReason::Mate, ResultKind::MateWin, ResultKind::MateLoss),
            ] {
                assert_eq!(
                    result_symbol_kind(
                        GameOutcome::Win {
                            winner: player_color,
                            reason,
                        },
                        player_color,
                    ),
                    Some(win_symbol),
                    "{player_color:?} winning {reason:?}"
                );
                assert_eq!(
                    result_symbol_kind(
                        GameOutcome::Win {
                            winner: opponent,
                            reason,
                        },
                        player_color,
                    ),
                    Some(loss_symbol),
                    "{player_color:?} losing {reason:?}"
                );
            }
        }
    }

    #[test]
    fn draw_reasons_use_their_dedicated_symbols_from_either_perspective() {
        for player_color in [Color::White, Color::Black] {
            for (reason, symbol) in [
                (DrawReason::Stalemate, ResultKind::Stalemate),
                (DrawReason::Agreed, ResultKind::Agreement),
                (
                    DrawReason::InsufficientMaterial,
                    ResultKind::OtherDraw,
                ),
                (
                    DrawReason::ThreefoldRepetition,
                    ResultKind::OtherDraw,
                ),
                (DrawReason::FiftyMoveRule, ResultKind::OtherDraw),
                (
                    DrawReason::TimeoutInsufficientMaterial,
                    ResultKind::OtherDraw,
                ),
            ] {
                assert_eq!(
                    result_symbol_kind(GameOutcome::Draw { reason }, player_color),
                    Some(symbol),
                    "{player_color:?} draw {reason:?}"
                );
            }
        }
    }

    #[test]
    fn resignation_uses_the_win_crown_or_player_loss_flag() {
        for player_color in [Color::White, Color::Black] {
            let engine_resignation = GameOutcome::Win {
                winner: player_color,
                reason: WinReason::Resignation,
            };
            let checkmate_win = GameOutcome::Win {
                winner: player_color,
                reason: WinReason::Mate,
            };
            assert_eq!(
                result_symbol_kind(engine_resignation, player_color),
                result_symbol_kind(checkmate_win, player_color),
                "an engine resignation uses the winning checkmate crown"
            );
            assert_eq!(
                result_symbol_kind(
                    GameOutcome::Win {
                        winner: player_color.other(),
                        reason: WinReason::Resignation,
                    },
                    player_color,
                ),
                Some(ResultKind::ResignationLoss),
                "a player resignation uses the white flag"
            );
        }
    }

    #[test]
    fn abandoned_games_have_no_result_symbol() {
        for player_color in [Color::White, Color::Black] {
            assert_eq!(result_symbol_kind(GameOutcome::Abandoned, player_color), None);
        }
    }

    #[test]
    fn result_presentation_pairs_one_headline_with_each_outcome_symbol() {
        for player in [Color::White, Color::Black] {
            let cases = [
                (
                    GameOutcome::Win {
                        winner: player,
                        reason: WinReason::Timeout,
                    },
                    ResultKind::TimeoutWin,
                    "You won on time",
                ),
                (
                    GameOutcome::Win {
                        winner: player.other(),
                        reason: WinReason::Timeout,
                    },
                    ResultKind::TimeoutLoss,
                    "You lost on time",
                ),
                (
                    GameOutcome::Win {
                        winner: player,
                        reason: WinReason::Mate,
                    },
                    ResultKind::MateWin,
                    "You won by checkmate",
                ),
                (
                    GameOutcome::Win {
                        winner: player.other(),
                        reason: WinReason::Mate,
                    },
                    ResultKind::MateLoss,
                    "You lost by checkmate",
                ),
                (
                    GameOutcome::Win {
                        winner: player,
                        reason: WinReason::Resignation,
                    },
                    ResultKind::MateWin,
                    "You won by resignation",
                ),
                (
                    GameOutcome::Win {
                        winner: player.other(),
                        reason: WinReason::Resignation,
                    },
                    ResultKind::ResignationLoss,
                    "You lost by resignation",
                ),
                (
                    GameOutcome::Draw {
                        reason: DrawReason::Stalemate,
                    },
                    ResultKind::Stalemate,
                    "Drawn by stalemate",
                ),
                (
                    GameOutcome::Draw {
                        reason: DrawReason::Agreed,
                    },
                    ResultKind::Agreement,
                    "Drawn by agreement",
                ),
                (
                    GameOutcome::Draw {
                        reason: DrawReason::InsufficientMaterial,
                    },
                    ResultKind::OtherDraw,
                    "Drawn by insufficient material",
                ),
                (
                    GameOutcome::Draw {
                        reason: DrawReason::ThreefoldRepetition,
                    },
                    ResultKind::OtherDraw,
                    "Drawn by threefold repetition",
                ),
                (
                    GameOutcome::Draw {
                        reason: DrawReason::FiftyMoveRule,
                    },
                    ResultKind::OtherDraw,
                    "Drawn by the fifty-move rule",
                ),
                (
                    GameOutcome::Draw {
                        reason: DrawReason::TimeoutInsufficientMaterial,
                    },
                    ResultKind::OtherDraw,
                    "Drawn on time against insufficient material",
                ),
            ];

            for (outcome, symbol, headline) in cases {
                let popup = ResultPopup {
                    outcome,
                    player_color: player,
                    persistence_note: None,
                };

                // ResultPresentation intentionally carries a single
                // headline alongside the symbol rendered by the popup.
                assert_eq!(
                    result_presentation(&popup),
                    ResultPresentation {
                        symbol,
                        headline: headline.to_owned(),
                    },
                    "{player:?} {outcome:?}"
                );
            }
        }
    }

    #[test]
    fn headlines_speak_from_the_players_perspective() {
        // Act + Assert — wins and losses follow the player's side;
        // draws and the abort have their own lines.
        let white = Color::White;
        assert_eq!(
            outcome_headline(
                GameOutcome::Win {
                    winner: Color::White,
                    reason: WinReason::Mate,
                },
                white
            ),
            "You won by checkmate"
        );
        assert_eq!(
            outcome_headline(
                GameOutcome::Win {
                    winner: Color::Black,
                    reason: WinReason::Mate,
                },
                white
            ),
            "You lost by checkmate"
        );
        assert_eq!(
            outcome_headline(
                GameOutcome::Win {
                    winner: Color::Black,
                    reason: WinReason::Timeout,
                },
                white
            ),
            "You lost on time"
        );
        assert_eq!(
            outcome_headline(
                GameOutcome::Win {
                    winner: Color::White,
                    reason: WinReason::Resignation,
                },
                Color::Black
            ),
            "You lost by resignation"
        );
        assert_eq!(
            outcome_headline(GameOutcome::Draw { reason: DrawReason::Stalemate }, white),
            "Drawn by stalemate"
        );
        assert_eq!(
            outcome_headline(GameOutcome::Draw { reason: DrawReason::Agreed }, white),
            "Drawn by agreement"
        );
        assert_eq!(outcome_headline(GameOutcome::Abandoned, white), "Game abandoned");
    }

    // ---- the draw-offer judgment ----

    #[test]
    fn the_standing_score_judges_draw_offers_within_thirty_centipawns() {
        // Act + Assert — inside the band, from either side of the
        // board, the engine accepts.
        for cp in [30, 0, -30, -12] {
            assert!(
                StandingScore { cp, mate: None }.accepts_draw_offer(),
                "cp {cp} must be accepted"
            );
        }
        // Outside the band it declines.
        for cp in [31, -31, 500, -500] {
            assert!(
                !StandingScore { cp, mate: None }.accepts_draw_offer(),
                "cp {cp} must be declined"
            );
        }
        // A mate score is decisive whatever the placeholder cp reads.
        for (cp, mate) in [(0, Some(1)), (0, Some(-5)), (500, Some(3))] {
            assert!(
                !StandingScore { cp, mate }.accepts_draw_offer(),
                "mate {mate:?} must be declined"
            );
        }
    }

    // ---- the flag rule ----

    #[test]
    fn a_flag_against_a_bare_king_draws_instead_of_deciding_the_game() {
        // Arrange — an injected endgame: White owns the only mating
        // material (a rook), Black a bare king.
        let pos =
            chess_from_fen("k7/8/8/8/8/8/8/K6R w - - 0 1").expect("the material FEN is valid");
        // Act + Assert — the rook side flags: the bare-king opponent
        // cannot mate, so the game is drawn on time.
        assert_eq!(
            flag_outcome(&pos, Color::White),
            GameOutcome::Draw {
                reason: DrawReason::TimeoutInsufficientMaterial,
            }
        );
        assert_eq!(flag_outcome(&pos, Color::White).termination_str(), "time forfeit");
        // The bare-king side flags: the rook side can mate, so it wins.
        assert_eq!(
            flag_outcome(&pos, Color::Black),
            GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Timeout,
            }
        );
    }

    // ---- the flow state machine (the headless window transitions) ----

    #[test]
    fn the_flow_starts_on_the_initial_position_with_no_popup() {
        // Act — a fresh flow.
        let flow = Flow::new((1320, 3190));

        // Assert — Start, no popup, fresh setup selections clamped into
        // the bounds.
        assert!(matches!(flow.screen, Screen::Start));
        assert!(matches!(flow.overlay, Overlay::None));
        assert_eq!(flow.setup.tc, TimeControl::Blitz3Plus2);
        assert_eq!(flow.setup.player_color, Color::White);
        assert_eq!(flow.setup.max_elo, 2000);
        assert!(flow.setup.error.is_none());
        // Both new-game variants are offered by default; the Chess960
        // action is omitted entirely when disabled in config.
        assert_eq!(
            toolbar_offers(&flow.screen, true),
            &[ToolbarAction::NewGame, ToolbarAction::NewGameChess960]
        );
        assert_eq!(
            toolbar_offers(&flow.screen, false),
            &[ToolbarAction::NewGame]
        );
        assert!(action_available(ToolbarAction::NewGame, &flow.screen));
        assert!(action_available(
            ToolbarAction::NewGameChess960,
            &flow.screen
        ));
    }

    #[test]
    fn new_game_opens_the_setup_popup_and_cancel_closes_it_back_to_start() {
        // Arrange — a fresh flow.
        let mut flow = Flow::new((1320, 3190));

        // Act + Assert — New Game opens the popup over the initial
        // board; Cancel closes it and stays on Start.
        flow.open_setup();
        assert!(matches!(flow.overlay, Overlay::Setup));
        flow.cancel_setup();
        assert!(matches!(flow.overlay, Overlay::None));
        assert!(matches!(flow.screen, Screen::Start));

        // A cancel without a setup popup is a no-op — it can never
        // dismiss the result popup (only OK may).
        flow.cancel_setup();
        assert!(matches!(flow.overlay, Overlay::None));
    }

    #[test]
    fn standard_selection_resets_a_chess960_start_and_opens_start_preview() {
        let mut flow = Flow::new((1320, 3190));

        flow.select_chess960_start_with(|| 0);
        assert_eq!(flow.selected_start.castling_mode(), CastlingMode::Chess960);
        assert_ne!(flow.selected_start.position(), &Chess::default());

        flow.select_standard_start();

        assert!(matches!(flow.screen, Screen::Start));
        assert!(matches!(flow.overlay, Overlay::Setup));
        assert_eq!(flow.selected_start.castling_mode(), CastlingMode::Standard);
        assert_eq!(flow.selected_start.position(), &Chess::default());
        assert_eq!(flow.selected_start.initial_position(), &Chess::default());
    }

    #[test]
    fn repeated_chess960_selection_generates_and_stores_a_fresh_start() {
        let mut flow = Flow::new((1320, 3190));
        let mut indexes = [0, 959].into_iter();

        flow.select_chess960_start_with(|| indexes.next().expect("first activation"));
        let first = flow.selected_start.initial_position().clone();
        let start_game_copy = flow.selected_start.clone();

        flow.select_chess960_start_with(|| indexes.next().expect("second activation"));

        assert_ne!(flow.selected_start.initial_position(), &first);
        assert_eq!(start_game_copy.initial_position(), &first);
        assert_eq!(start_game_copy.castling_mode(), CastlingMode::Chess960);
        assert!(indexes.next().is_none(), "each activation consumes a new index");
        assert!(matches!(flow.screen, Screen::Start));
        assert!(matches!(flow.overlay, Overlay::Setup));
    }

    #[test]
    fn both_start_selections_leave_review_for_the_chosen_start_preview() {
        let mut flow = Flow::new((1320, 3190));
        let review = || {
            Screen::Review(Box::new(ReviewState {
                game: replayed_game(&[]),
                view_ply: 0,
                orientation: Orientation::White,
            }))
        };

        flow.screen = review();
        flow.select_chess960_start_with(|| 518);
        assert!(matches!(flow.screen, Screen::Start));
        assert!(matches!(flow.overlay, Overlay::Setup));
        assert_eq!(flow.selected_start.castling_mode(), CastlingMode::Chess960);
        assert_eq!(flow.selected_start.position(), &Chess::default());

        flow.screen = review();
        flow.select_standard_start();
        assert!(matches!(flow.screen, Screen::Start));
        assert!(matches!(flow.overlay, Overlay::Setup));
        assert_eq!(flow.selected_start.castling_mode(), CastlingMode::Standard);
        assert_eq!(flow.selected_start.position(), &Chess::default());
    }

    #[test]
    fn setup_time_control_is_retained_when_switching_start_variants() {
        let mut flow = Flow::new((1320, 3190));

        for tc in TimeControl::ALL {
            flow.setup.tc = tc;
            flow.select_chess960_start_with(|| 518);
            assert_eq!(flow.setup.tc, tc, "Chess960 must retain {tc:?}");

            flow.select_standard_start();
            assert_eq!(flow.setup.tc, tc, "Standard must retain {tc:?}");
        }
    }

    #[test]
    fn setup_ratings_switch_with_the_selected_variant_without_cross_mode_values() {
        let mut ratings = RatingSet::default();
        ratings.set_category(
            RatingCategory::StandardBlitz,
            Glicko2 {
                rating: 1712.6,
                ..Glicko2::default()
            },
        );
        ratings.set_category(
            RatingCategory::StandardRapid,
            Glicko2 {
                rating: 1623.4,
                ..Glicko2::default()
            },
        );
        ratings.set_category(
            RatingCategory::Chess960Blitz,
            Glicko2 {
                rating: 2841.6,
                ..Glicko2::default()
            },
        );
        ratings.set_category(
            RatingCategory::Chess960Rapid,
            Glicko2 {
                rating: 2732.4,
                ..Glicko2::default()
            },
        );
        let mut flow = Flow::new((1320, 3190));

        let standard_rows = setup_rating_rows(&ratings, flow.selected_start.castling_mode());
        assert_eq!(standard_rows, [("Blitz", 1713), ("Rapid", 1623)]);
        let render_labels = |rows| {
            let ctx = egui::Context::default();
            style::apply(&ctx);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_width(SETUP_POPUP_PX);
                setup_rating_labels_ui(ui, rows, SETUP_POPUP_PX - 2.0 * SETUP_SLIDER_MARGIN_PX);
            });
            let labels = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            output.textures_delta.clear();
            labels
        };
        assert_eq!(
            render_labels(standard_rows),
            ["Blitz: 1713", "Rapid: 1623"],
            "the Standard setup popup renders only its rounded Blitz/Rapid ratings"
        );

        flow.select_chess960_start_with(|| 518);
        let chess960_rows = setup_rating_rows(&ratings, flow.selected_start.castling_mode());
        assert_eq!(chess960_rows, [("Blitz", 2842), ("Rapid", 2732)]);
        assert_eq!(
            render_labels(chess960_rows),
            ["Blitz: 2842", "Rapid: 2732"],
            "the Chess960 setup popup renders only its rounded Blitz/Rapid ratings"
        );

        flow.select_standard_start();
        assert_eq!(
            setup_rating_rows(&ratings, flow.selected_start.castling_mode()),
            [("Blitz", 1713), ("Rapid", 1623)],
            "returning to Standard must not expose Chess960 rating values"
        );
    }

    #[test]
    fn setup_time_controls_are_centered_with_ratings_above_their_controls() {
        // Arrange — render the selector inside the popup's content width.
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let mut selected = TimeControl::Blitz3Plus2;
        let ratings = [("Blitz", 1713), ("Rapid", 1623)];
        let mut popup_left = 0.0;
        let screen_rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                ..Default::default()
            },
            |ui| {
                ui.set_width(SETUP_POPUP_PX);
                popup_left = ui.cursor().left();
                setup_time_controls_ui(ui, &mut selected, ratings);
            },
        );

        // Act — collect the four button frames and the rating text shapes.
        let mut button_rects = Vec::new();
        let mut labels = std::collections::HashMap::new();
        for clipped in &output.shapes {
            match &clipped.shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - SETUP_TIME_CONTROL_WIDTH_PX).abs() < 0.5
                        && (rect.rect.height() - SETUP_TIME_CONTROL_HEIGHT_PX).abs() < 0.5 =>
                {
                    button_rects.push(rect.rect);
                }
                egui::Shape::Text(text) => {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    let font = text.galley.job.sections[0].format.font_id.clone();
                    labels.insert(text.galley.job.text.clone(), (rect, font));
                }
                _ => {}
            }
        }
        button_rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
        output.textures_delta.clear();

        // Assert — all four controls fit inside the popup and share equal
        // left/right margins.
        assert_eq!(button_rects.len(), 4);
        assert_eq!(selected, TimeControl::Blitz3Plus2);
        let popup_right = popup_left + SETUP_POPUP_PX;
        let left_margin = button_rects[0].left() - popup_left;
        let right_margin = popup_right - button_rects[3].right();
        assert!(
            (left_margin - right_margin).abs() < 0.5,
            "time controls must be centered: left {left_margin}, right {right_margin}"
        );
        assert!(left_margin >= 0.0 && right_margin >= 0.0);

        // Assert — Blitz is left-aligned over 3+2/5+3, Rapid is
        // right-aligned over 10+5/15+10, and both sit above the buttons
        // in the true bold face at the smaller label size.
        let (blitz_rect, blitz_font) = labels.get("Blitz: 1713").expect("Blitz rating label");
        let (rapid_rect, rapid_font) = labels.get("Rapid: 1623").expect("Rapid rating label");
        assert!(
            (blitz_rect.left() - button_rects[0].left()).abs() < 0.5,
            "Blitz label {} vs controls {}",
            blitz_rect.left(),
            button_rects[0].left()
        );
        assert!(
            (rapid_rect.right() - button_rects[3].right()).abs() < 0.5,
            "Rapid label {} vs controls {}",
            rapid_rect.right(),
            button_rects[3].right()
        );
        assert!(blitz_rect.bottom() <= button_rects[0].top());
        assert!(rapid_rect.bottom() <= button_rects[0].top());
        let bold_family = egui::FontFamily::Name(style::CLOCK_BOLD_FONT.into());
        for font in [blitz_font, rapid_font] {
            assert_eq!(font.family, bold_family);
            assert_eq!(font.size, SETUP_RATING_LABEL_TEXT_PX);
        }
    }

    #[test]
    fn setup_elo_slider_fits_centered_with_equal_side_margins() {
        // Arrange — render the slider section inside the popup width.
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let mut flow = Flow::new((1320, 3190));
        flow.setup.max_elo = 2345;
        let mut popup_left = 0.0;
        let screen_rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                ..Default::default()
            },
            |ui| {
                ui.set_width(SETUP_POPUP_PX);
                popup_left = ui.cursor().left();
                setup_elo_slider_ui(ui, &mut flow.setup);
            },
        );

        // Act — find the full-width slider rail.
        let slider_width = SETUP_POPUP_PX - 2.0 * SETUP_SLIDER_MARGIN_PX;
        let rail = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if (rect.rect.width() - slider_width).abs() < 0.5 => {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("the slider rail should span the padded popup width");
        let value_font = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.job.text == "2345" => {
                    Some(text.galley.job.sections[0].format.font_id.clone())
                }
                _ => None,
            })
            .expect("the selected Elo value should be rendered");
        output.textures_delta.clear();

        // Assert — the selected Elo uses the same true-bold face and size
        // as the player's Blitz/Rapid labels.
        assert_eq!(
            value_font.family,
            egui::FontFamily::Name(style::CLOCK_BOLD_FONT.into())
        );
        assert_eq!(value_font.size, SETUP_RATING_LABEL_TEXT_PX);

        // Assert — equal margins on both sides and the rail centered in the popup.
        let popup_right = popup_left + SETUP_POPUP_PX;
        let left_margin = rail.left() - popup_left;
        let right_margin = popup_right - rail.right();
        assert!((left_margin - SETUP_SLIDER_MARGIN_PX).abs() < 0.5);
        assert!((right_margin - SETUP_SLIDER_MARGIN_PX).abs() < 0.5);
        assert!((rail.center().x - (popup_left + SETUP_POPUP_PX * 0.5)).abs() < 0.5);
    }

    #[test]
    fn selected_controls_reach_standard_and_chess960_game_clocks() {
        let starts = [
            (GameState::new(), TimeControl::Blitz5Plus3, CastlingMode::Standard),
            (
                GameState::from_position(
                    chess960_from_scharnagl(518).expect("index 518 is valid"),
                    CastlingMode::Chess960,
                ),
                TimeControl::Rapid15Plus10,
                CastlingMode::Chess960,
            ),
        ];

        for (game, tc, mode) in starts {
            let engine = mock_engine("");
            let session = start_session_with_game(
                &engine,
                tc,
                Color::White,
                1500,
                "Adrian",
                game,
            )
            .expect("the mock starts both variants");

            assert_eq!(session.game.castling_mode(), mode);
            assert_eq!(session.clock.time_control(), tc);
            engine
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .quit()
                .expect("mock exits cleanly");
        }
    }

    #[test]
    fn a_refused_start_keeps_the_setup_popup_open_with_the_error() {
        // Arrange — the pure transition, fed a refusal in the exact
        // typed shape the engine seam produces.
        let mut flow = Flow::new((1320, 3190));
        flow.open_setup();
        let refusal = Err(EngineError::StrengthLimitingUnsupported(
            "the engine does not support strength limiting".to_owned(),
        ));

        // Act
        let started = flow.apply_start_result(refusal);

        // Assert — the popup stays open over Start, the message surfaces.
        assert!(!started);
        assert!(matches!(flow.overlay, Overlay::Setup));
        assert!(matches!(flow.screen, Screen::Start));
        assert_eq!(
            flow.setup.error.as_deref(),
            Some("the engine does not support strength limiting")
        );
    }

    #[test]
    fn a_successful_start_switches_to_playing_and_clears_the_earlier_error() {
        // Arrange — the flow plus the real mock engine; an earlier
        // refusal left its message in the setup state.
        let engine = mock_engine("");
        let mut flow = Flow::new((1320, 3190));
        flow.open_setup();
        assert!(!flow.apply_start_result(Err(
            EngineError::StrengthLimitingUnsupported(
                "the engine does not support strength limiting".to_owned(),
            )
        )));
        assert!(flow.setup.error.is_some());

        // Act — a later successful start against the same mock.
        let session = mock_session(&engine, Color::Black, TimeControl::Rapid10Plus5);
        let started = flow.apply_start_result(Ok(session));

        // Assert — Playing with the popup closed and the error cleared.
        assert!(started);
        assert!(matches!(flow.overlay, Overlay::None));
        assert!(flow.setup.error.is_none());
        match &flow.screen {
            Screen::Playing(session) => {
                assert_eq!(session.player_color, Color::Black);
                assert_eq!(session.orientation, Orientation::Black);
            }
            _ => panic!("the game began"),
        }
        engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn the_result_popup_persists_before_ok_and_dismisses_into_review() {
        // Arrange — the scripted fool's mate against the real mock; the
        // flow plus a temp dir for the injected persistence paths.
        let dir = TempDir::new("result-popup");
        let engine = mock_engine("--moves e7e5,d8h4");
        let mut flow = Flow::new((1320, 3190));

        // Act — New Game -> Play: the popup closes, the game begins.
        flow.open_setup();
        assert!(matches!(flow.overlay, Overlay::Setup));
        let session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        assert!(flow.apply_start_result(Ok(session)));
        assert!(matches!(flow.overlay, Overlay::None));

        // Act — the scripted four plies through the session's own turn
        // loop; the mate ends the game.
        for (from, to) in [(Square::F2, Square::F3), (Square::G2, Square::G4)] {
            let Screen::Playing(session) = &mut flow.screen else {
                panic!("the game is live");
            };
            player_plays(session, from, to);
            await_engine_reply(session);
        }
        let session = match std::mem::replace(&mut flow.screen, Screen::Start) {
            Screen::Playing(session) => *session,
            _ => panic!("the game was live"),
        };
        assert_eq!(
            session.outcome,
            Some(GameOutcome::Win {
                winner: Color::Black,
                reason: WinReason::Mate,
            })
        );

        // Act — the exact close_ended_game transition: snapshot the
        // review, persist (BEFORE any OK), open the result popup.
        let review = ReviewState::from_session(&session);
        let mut ratings = RatingSet::default();
        let report = finish_game(session, &mut ratings, &dir.paths());
        flow.game_ended(review, ResultPopup::from_report(&report));

        // Assert — the game is saved and rated by the time the popup
        // shows: the PGN exists with the player's pre-game rating and
        // the engine's selected Elo in the headers, the rating file too.
        let pgn = sole_pgn(&dir);
        assert!(pgn.contains("[Result \"0-1\"]\n"));
        assert!(pgn.contains("[Termination \"normal\"]\n"));
        assert!(pgn.contains("[WhiteElo \"1500\"]\n"));
        assert!(pgn.contains("[BlackElo \"1500\"]\n"));
        assert!(dir.paths().rating_file.is_file(), "the rating is persisted");
        let persisted =
            RatingSet::load_from(&dir.paths().rating_file).expect("the rating file is written");
        assert_eq!(persisted, ratings);
        assert!(persisted.get_or_default(TimeControl::Blitz3Plus2).rating < 1500.0);

        // The popup carries the outcome from the player's perspective.
        assert!(matches!(flow.overlay, Overlay::Result(_)));
        let popup = match &flow.overlay {
            Overlay::Result(popup) => popup.clone(),
            _ => panic!("the result popup is open"),
        };
        assert_eq!(
            popup.outcome,
            GameOutcome::Win {
                winner: Color::Black,
                reason: WinReason::Mate,
            }
        );
        assert_eq!(popup.player_color, Color::White);
        assert_eq!(popup.persistence_note, None);

        // Act + Assert — OK dismisses into the review of the final
        // position, orientation kept.
        flow.dismiss_result();
        assert!(matches!(flow.overlay, Overlay::None));
        let Screen::Review(review) = &flow.screen else {
            panic!("the review follows the popup");
        };
        assert_eq!(review.view_ply, 4);
        assert_eq!(review.orientation, Orientation::White);
        let (position, last_move) = review.viewed_position();
        assert!(position.is_checkmate());
        assert_eq!(last_move, Some((Square::D8, Square::H4)));

        // Act + Assert — New Game from review reopens setup; a fresh
        // start resets the board to the initial position.
        flow.open_setup();
        assert!(matches!(flow.overlay, Overlay::Setup));
        let fresh = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        assert!(flow.apply_start_result(Ok(fresh)));
        match &flow.screen {
            Screen::Playing(session) => {
                assert!(session.game.uci_history().is_empty());
                assert!(session.game.san_history().is_empty());
            }
            _ => panic!("a fresh game began"),
        }
        engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn chess960_review_replays_from_the_selected_initial_position() {
        // Arrange — play a Chess960 castle and one mock-engine reply from
        // a non-standard start position.
        let engine = mock_engine("--moves e8e7");
        let initial = GameState::from_fen(
            "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1",
            CastlingMode::Chess960,
        )
        .expect("the selected Chess960 start is valid");
        let initial_fen = initial.initial_fen();
        let mut session = start_session_with_game(
            &engine,
            TimeControl::Blitz3Plus2,
            Color::White,
            1500,
            "Adrian",
            initial,
        )
        .expect("mock supports Chess960");
        player_plays(&mut session, Square::B1, Square::G1);
        await_engine_reply(&mut session);

        // Act — use the same review snapshot constructor as game-end flow.
        let review = ReviewState::from_session(&session);

        // Assert — the review retains the selected Chess960 start and can
        // navigate back to it without changing variant/castling rights.
        assert_eq!(review.game.castling_mode(), CastlingMode::Chess960);
        assert_eq!(review.game.initial_fen(), initial_fen);
        assert_eq!(review.plies(), 2);
        let (start_position, _) = review.game.position_at_ply(0).expect("review start exists");
        assert_eq!(start_position, *session.game.initial_position());
        engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn the_toolbar_offers_and_enables_exactly_the_actions_of_each_state() {
        // Arrange — the flow plus a scoring mock for the playing states.
        let engine = mock_engine("--score-cp 0 --moves e7e5");
        let mut flow = Flow::new((1320, 3190));

        // Start: both new-game choices are present by default; disabling
        // Chess960 in config removes its action from the toolbar.
        assert_eq!(
            toolbar_offers(&flow.screen, true),
            &[ToolbarAction::NewGame, ToolbarAction::NewGameChess960]
        );
        assert_eq!(
            toolbar_offers(&flow.screen, false),
            &[ToolbarAction::NewGame]
        );
        assert!(action_available(ToolbarAction::NewGame, &flow.screen));
        assert!(action_available(
            ToolbarAction::NewGameChess960,
            &flow.screen
        ));
        for action in [
            ToolbarAction::Flip,
            ToolbarAction::TakeBack,
            ToolbarAction::Resign,
            ToolbarAction::OfferDraw,
            ToolbarAction::Prev,
            ToolbarAction::Next,
        ] {
            assert!(!action_available(action, &flow.screen), "{action:?} on Start");
        }

        // Playing: only the in-game icons — New Game and Chess960 are
        // hidden during gameplay. Takeback waits for the player's turn and
        // the draw offer for the engine's evaluation.
        let session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        flow.screen = Screen::Playing(Box::new(session));
        assert_eq!(
            toolbar_offers(&flow.screen, true),
            &[
                ToolbarAction::Flip,
                ToolbarAction::TakeBack,
                ToolbarAction::Resign,
                ToolbarAction::OfferDraw,
            ]
        );
        assert_eq!(
            toolbar_offers(&flow.screen, false),
            &[
                ToolbarAction::Flip,
                ToolbarAction::TakeBack,
                ToolbarAction::Resign,
                ToolbarAction::OfferDraw,
            ]
        );
        assert!(!action_available(
            ToolbarAction::NewGameChess960,
            &flow.screen
        ));
        assert!(action_available(ToolbarAction::Flip, &flow.screen));
        assert!(action_available(ToolbarAction::Resign, &flow.screen));
        assert!(
            action_available(ToolbarAction::TakeBack, &flow.screen),
            "the player's turn at game start"
        );
        assert!(
            !action_available(ToolbarAction::OfferDraw, &flow.screen),
            "no evaluation before the first search"
        );
        assert!(!action_available(ToolbarAction::NewGame, &flow.screen));

        // The player moves — the engine's turn disables takeback, and a
        // mid-search score must not enable Offer Draw before the reply.
        {
            let Screen::Playing(session) = &mut flow.screen else {
                panic!("the game is live");
            };
            player_plays(session, Square::E2, Square::E4);
            session.on_engine_event(EngineEvent::Score { cp: 0, mate: None });
        }
        assert!(!action_available(ToolbarAction::TakeBack, &flow.screen));
        assert!(
            !action_available(ToolbarAction::OfferDraw, &flow.screen),
            "the engine is still thinking"
        );
        // The reply arrives with its score — both re-enable.
        {
            let Screen::Playing(session) = &mut flow.screen else {
                panic!("the game is live");
            };
            await_engine_reply(session);
        }
        assert!(action_available(ToolbarAction::TakeBack, &flow.screen));
        assert!(action_available(ToolbarAction::OfferDraw, &flow.screen));

        // Review: [New Game, Chess960, Prev, Next]; the arrows disable at
        // the bounds, the view starting at the final position — Prev
        // available, Next not. Disabling Chess960 removes only that action.
        flow.screen = Screen::Review(Box::new(ReviewState {
            game: replayed_game(&history(&["e2e4", "e7e5"])),
            view_ply: 2,
            orientation: Orientation::White,
        }));
        assert_eq!(
            toolbar_offers(&flow.screen, true),
            &[
                ToolbarAction::NewGame,
                ToolbarAction::NewGameChess960,
                ToolbarAction::Prev,
                ToolbarAction::Next,
            ]
        );
        assert_eq!(
            toolbar_offers(&flow.screen, false),
            &[
                ToolbarAction::NewGame,
                ToolbarAction::Prev,
                ToolbarAction::Next,
            ]
        );
        assert!(action_available(ToolbarAction::NewGame, &flow.screen));
        assert!(action_available(
            ToolbarAction::NewGameChess960,
            &flow.screen
        ));
        assert!(action_available(ToolbarAction::Prev, &flow.screen), "at the final ply");
        assert!(!action_available(ToolbarAction::Next, &flow.screen), "at the final ply");
        if let Screen::Review(review) = &mut flow.screen {
            review.prev();
        }
        assert!(action_available(ToolbarAction::Prev, &flow.screen), "mid-history");
        assert!(action_available(ToolbarAction::Next, &flow.screen), "mid-history");
        if let Screen::Review(review) = &mut flow.screen {
            review.prev();
        }
        assert!(!action_available(ToolbarAction::Prev, &flow.screen), "at ply 0");
        assert!(action_available(ToolbarAction::Next, &flow.screen));
        engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn review_navigation_keys_step_back_and_forward() {
        assert_eq!(review_key_action(true, false), Some(ToolbarAction::Prev));
        assert_eq!(review_key_action(false, true), Some(ToolbarAction::Next));
        assert_eq!(review_key_action(false, false), None);
        assert_eq!(review_key_action(true, true), None);
    }

    #[test]
    fn review_navigation_walks_the_finished_game_within_its_bounds() {
        // Arrange — a four-ply review of the fool's mate line, the view
        // at the final ply, orientation kept from the game.
        let mut review = ReviewState {
            game: replayed_game(&history(&["f2f3", "e7e5", "g2g4", "d8h4"])),
            view_ply: 4,
            orientation: Orientation::Black,
        };

        // Act + Assert — the initial view is the final position: the
        // mated White king, the mating queen's arrow.
        let (position, last_move) = review.viewed_position();
        assert!(position.is_checkmate());
        assert_eq!(last_move, Some((Square::D8, Square::H4)));

        // Next refuses at the end; Prev walks back one ply at a time,
        // every intermediate view carrying its own arrow.
        assert!(!review.can_next());
        review.next();
        assert_eq!(review.view_ply, 4, "the final ply refuses Next");

        assert!(review.can_prev());
        review.prev();
        assert_eq!(review.view_ply, 3);
        let (position, last_move) = review.viewed_position();
        assert_eq!(last_move, Some((Square::G2, Square::G4)));
        assert!(!position.is_checkmate(), "before the mate ply");

        review.prev();
        assert_eq!(review.view_ply, 2);
        let (_, last_move) = review.viewed_position();
        assert_eq!(last_move, Some((Square::E7, Square::E5)));

        review.prev();
        assert_eq!(review.view_ply, 1);
        let (_, last_move) = review.viewed_position();
        assert_eq!(last_move, Some((Square::F2, Square::F3)));

        // The start: the initial position, no arrow, Prev refusing.
        review.prev();
        assert_eq!(review.view_ply, 0);
        assert!(!review.can_prev());
        let (position, last_move) = review.viewed_position();
        assert_eq!(position, Chess::default());
        assert_eq!(last_move, None);
        review.prev();
        assert_eq!(review.view_ply, 0, "the start refuses Prev");
    }

    // ---- start flow against the real mock engine (no window opened) ----

    #[test]
    fn begin_start_delivers_the_session_through_the_channel() {
        // Arrange — the default mock declares UCI_Elo 1320..=3190.
        let engine = mock_engine("");
        // Act — the call returns immediately with the result channel.
        let receiver = begin_start(
            engine,
            TimeControl::Blitz3Plus2,
            Color::White,
            2000,
            "Adrian".to_owned(),
            egui::Context::default(),
        );
        // Assert — the worker delivers the session, bounded by the same
        // READY_TIMEOUT the blocking path uses.
        let session = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("the worker always sends one result")
            .expect("the mock supports strength limiting");
        assert_eq!(session.player_color, Color::White);
        assert_eq!(session.max_elo, 2000);
    }

    #[test]
    fn begin_start_reports_the_strength_refusal_through_the_channel() {
        // Arrange — a mock without the strength-limiting options.
        let engine = mock_engine("--no-limit-strength");
        // Act.
        let receiver = begin_start(
            engine,
            TimeControl::Blitz3Plus2,
            Color::Black,
            1500,
            "Adrian".to_owned(),
            egui::Context::default(),
        );
        // Assert — the refusal reaches the channel just like the
        // blocking path's synchronous error.
        let result = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("the worker always sends one result");
        let error = match result {
            Ok(_) => panic!("an engine without UCI_LimitStrength/UCI_Elo must be refused"),
            Err(error) => error,
        };
        assert!(matches!(error, EngineError::StrengthLimitingUnsupported { .. }));
    }

    #[test]
    fn start_session_succeeds_and_clamps_the_rating_into_declared_bounds() {
        // Arrange — the default mock declares UCI_Elo 1320..=3190.
        let engine = mock_engine("");
        // Act — selections far outside the declared bounds clamp in.
        let high = start_session(
            &engine,
            TimeControl::Blitz5Plus3,
            Color::Black,
            99999,
            "Adrian",
        )
        .expect("the mock supports strength limiting");
        // Assert — above max -> max; and the view defaults to the
        // player's color at the bottom.
        assert_eq!(high.max_elo, 3190);
        assert_eq!(high.player_color, Color::Black);
        assert_eq!(high.orientation, Orientation::Black);
        let low = start_session(
            &engine,
            TimeControl::Rapid10Plus5,
            Color::White,
            100,
            "Adrian",
        )
        .expect("a second start succeeds");
        // Below min -> min; and the session shape is complete.
        assert_eq!(low.max_elo, 1320);
        assert_eq!(low.clock.time_control(), TimeControl::Rapid10Plus5);
        assert!(low.game.san_history().is_empty());
        assert_eq!(low.engine_name, "MockGuzganEngine");
        engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn player_move_returns_while_the_engine_mutex_is_contended() {
        // Arrange — hold the engine lock so a synchronous UI-thread UCI
        // write would block until the test releases it.
        let engine = mock_engine("--moves e7e5");
        let session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        let player_move = session
            .game
            .move_from_to(Square::E2, Square::E4)
            .expect("e2e4 is legal in the initial position");
        let held_engine = engine.lock().unwrap_or_else(|p| p.into_inner());
        let (done_sender, done_receiver) = mpsc::channel();

        // Act — applying the move must return without acquiring the
        // engine mutex; its position/go write is dispatched to a worker.
        let move_worker = thread::spawn(move || {
            let mut session = session;
            let result = session.on_player_move(player_move);
            done_sender
                .send((session, result))
                .expect("the test still receives the session");
        });
        let (mut session, result) = done_receiver
            .recv_timeout(EVENT_WAIT)
            .expect("the player move returns while the engine lock is held");

        // Assert — the game state advanced immediately; release the
        // engine lock, then verify the asynchronous UCI request succeeds.
        result.expect("the legal player move applies");
        assert_eq!(session.game.turn(), Color::Black);
        drop(held_engine);
        session
            .request_results
            .recv_timeout(EVENT_WAIT)
            .expect("the worker finishes the position/go send")
            .expect("the mock accepts the engine request");
        await_engine_reply(&mut session);
        assert_eq!(session.game.turn(), Color::White);
        move_worker.join().expect("the session worker exits cleanly");
        engine
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn pending_premove_is_replaceable_and_cancellable_without_changing_the_game() {
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::E2, Square::E4);
        let position = session.game.position().clone();
        let history = session.game.uci_history().to_vec();
        let san = session.game.san_history().to_vec();
        let first = PremoveIntent {
            from: Square::G1,
            to: Square::F3,
            promotion: None,
        };
        let replacement = PremoveIntent {
            from: Square::B1,
            to: Square::C3,
            promotion: None,
        };

        session.queue_premove(first);
        assert_eq!(session.pending_premove, Some(first));
        session.queue_premove(replacement);
        assert_eq!(session.pending_premove, Some(replacement));
        assert_eq!(session.game.position(), &position);
        assert_eq!(session.game.uci_history(), history);
        assert_eq!(session.game.san_history(), san);

        // Off-board release maps to clear_premove in the UI action seam.
        session.clear_premove();
        assert_eq!(session.pending_premove, None);
        assert_eq!(session.game.position(), &position);
        await_engine_reply(&mut session);
        engine
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn legal_premove_auto_applies_after_engine_reply_with_one_increment_and_next_request() {
        let log = TempLog::new("premove-legal");
        let engine = mock_engine(&format!("--moves e7e5,b8c6 --log {}", log.0.display()));
        let tc = TimeControl::Blitz3Plus2;
        let mut session = mock_session(&engine, Color::White, tc);
        player_plays(&mut session, Square::E2, Square::E4);
        let player_after_move = session.clock.remaining(Color::White);
        let engine_before_search = session.clock.remaining(Color::Black);
        session.on_tick(Duration::from_secs(3));
        assert_eq!(session.clock.active(), Color::Black);
        assert_eq!(
            session.clock.remaining(Color::White),
            player_after_move,
            "the player's clock stays stopped during engine search"
        );
        assert_eq!(
            session.clock.remaining(Color::Black),
            engine_before_search - Duration::from_secs(3),
            "frame ticks charge only the active engine clock"
        );
        let queued = PremoveIntent {
            from: Square::G1,
            to: Square::F3,
            promotion: None,
        };
        let unchanged_position = session.game.position().clone();
        let unchanged_history = session.game.uci_history().to_vec();
        session.queue_premove(queued);
        assert_eq!(session.pending_premove, Some(queued));
        assert_eq!(session.game.position(), &unchanged_position);
        assert_eq!(session.game.uci_history(), unchanged_history);

        deliver_next_bestmove(&mut session);

        assert_eq!(session.pending_premove, None);
        assert_eq!(session.game.turn(), Color::Black);
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "e7e5", "g1f3"]);
        let san: Vec<&str> = session.game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san, ["e4", "e5", "Nf3"]);
        assert_eq!(
            session.clock.remaining(Color::White),
            player_after_move + tc.increment(),
            "the automatically completed player move earns exactly one increment"
        );
        assert_eq!(session.clock.active(), Color::Black);
        await_request_write(&session);
        let next_reply = next_event(&session);
        assert!(
            matches!(next_reply, EngineEvent::BestMove { .. }),
            "the follow-up engine request receives a reply"
        );
        let wire = log.read();
        assert!(
            wire.contains("position startpos moves e2e4 e7e5 g1f3"),
            "the engine receives the auto-applied premove: {wire}"
        );
        engine
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn illegal_premove_is_discarded_without_increment_or_engine_request() {
        let engine = mock_engine("--moves b8c6,c6e5");
        let tc = TimeControl::Blitz3Plus2;
        let mut session = mock_session(&engine, Color::White, tc);
        player_plays(&mut session, Square::E2, Square::E4);
        deliver_next_bestmove(&mut session);
        player_plays(&mut session, Square::G1, Square::F3);
        let white_before_reply = session.clock.remaining(Color::White);
        let queued = PremoveIntent {
            from: Square::E4,
            to: Square::E5,
            promotion: None,
        };
        session.queue_premove(queued);

        deliver_next_bestmove(&mut session);

        assert_eq!(session.pending_premove, None);
        assert_eq!(session.game.turn(), Color::White);
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "b8c6", "g1f3", "c6e5"]);
        assert_eq!(session.clock.remaining(Color::White), white_before_reply);
        assert_eq!(session.clock.active(), Color::White);
        assert!(
            session.request_results.try_recv().is_err(),
            "an illegal intent must not dispatch another engine request"
        );
        engine
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn engine_mate_discards_a_queued_premove() {
        let engine = mock_engine("--moves e7e5,d8h4");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::F2, Square::F3);
        await_engine_reply(&mut session);
        player_plays(&mut session, Square::G2, Square::G4);
        session.queue_premove(PremoveIntent {
            from: Square::A2,
            to: Square::A3,
            promotion: None,
        });

        deliver_next_bestmove(&mut session);

        assert_eq!(session.outcome, Some(GameOutcome::Win {
            winner: Color::Black,
            reason: WinReason::Mate,
        }));
        assert_eq!(session.pending_premove, None);
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["f2f3", "e7e5", "g2g4", "d8h4"]);
        engine
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn promotion_premove_applies_the_selected_role_only_when_still_legal() {
        let engine = mock_engine("--moves d7d5,d5e4,e7e5,h7h6,h6h5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        for (from, to) in [
            (Square::D2, Square::D4),
            (Square::E2, Square::E4),
            (Square::D4, Square::D5),
            (Square::D5, Square::D6),
        ] {
            player_plays(&mut session, from, to);
            await_engine_reply(&mut session);
        }
        player_plays(&mut session, Square::D6, Square::C7);
        let promotion = PremoveIntent {
            from: Square::C7,
            to: Square::B8,
            promotion: Some(Role::Knight),
        };
        session.queue_premove(promotion);
        deliver_next_bestmove(&mut session);

        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci.last().copied(), Some("c7b8n"));
        assert_eq!(session.game.san_history().last().map(String::as_str), Some("cxb8=N"));
        assert_eq!(session.game.turn(), Color::Black);
        assert_eq!(session.pending_premove, None);
        await_request_write(&session);
        engine
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn promotion_premove_is_discarded_when_engine_reply_removes_the_capture_target() {
        let engine = mock_engine("--moves d7d5,d5e4,e7e5,h7h6,b8c6");
        let tc = TimeControl::Blitz3Plus2;
        let mut session = mock_session(&engine, Color::White, tc);
        for (from, to) in [
            (Square::D2, Square::D4),
            (Square::E2, Square::E4),
            (Square::D4, Square::D5),
            (Square::D5, Square::D6),
        ] {
            player_plays(&mut session, from, to);
            await_engine_reply(&mut session);
        }
        player_plays(&mut session, Square::D6, Square::C7);
        let white_before_reply = session.clock.remaining(Color::White);
        session.queue_premove(PremoveIntent {
            from: Square::C7,
            to: Square::B8,
            promotion: Some(Role::Queen),
        });
        deliver_next_bestmove(&mut session);

        assert_eq!(session.pending_premove, None);
        assert_eq!(session.game.turn(), Color::White);
        assert_eq!(session.game.uci_history().last().map(String::as_str), Some("b8c6"));
        assert_eq!(session.clock.remaining(Color::White), white_before_reply);
        assert!(
            session.request_results.try_recv().is_err(),
            "a stale promotion intent must not dispatch an engine request"
        );
        engine
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn start_session_refuses_an_engine_without_strength_limiting() {
        // Arrange — the mock with --no-limit-strength declares neither
        // strength option.
        let engine = mock_engine("--no-limit-strength");
        // Act
        let error = start_session(
            &engine,
            TimeControl::Blitz3Plus2,
            Color::White,
            1500,
            "Adrian",
        )
        .err()
        .expect("refusal, not a game");
        // Assert — the user decision: no fallback limiting, and the
        // message says what is missing.
        assert!(matches!(error, EngineError::StrengthLimitingUnsupported(_)));
        let message = error.to_string();
        assert!(message.contains("does not support strength limiting"));
        assert!(message.contains("UCI_LimitStrength"));
        assert!(message.contains("refuses"));
        engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    // ---- the running game: turn flow, clocks, flags ----

    #[test]
    fn fools_mate_end_to_end_rates_the_loss_and_saves_the_pgn() {
        // Arrange — the mock plays Black's mating line; the player
        // walks into fool's mate as White under a 3+2 clock.
        let dir = TempDir::new("fools-mate");
        let engine = mock_engine("--moves e7e5,d8h4");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);

        // Act — the scripted four plies.
        player_plays(&mut session, Square::F2, Square::F3);
        await_engine_reply(&mut session);
        player_plays(&mut session, Square::G2, Square::G4);
        await_engine_reply(&mut session);

        // Assert — the session ended in Black's favor by checkmate.
        assert_eq!(
            session.outcome,
            Some(GameOutcome::Win {
                winner: Color::Black,
                reason: WinReason::Mate,
            }),
        );
        let san: Vec<&str> = session.game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san, ["f3", "e5", "g4", "Qh4#"]);

        // The clocks: the player gained both increments and paid no
        // headless time; the engine gained its increment minus its
        // measured thinking time (near-instant for the mock).
        let base = TimeControl::Blitz3Plus2.initial_time();
        let increment = TimeControl::Blitz3Plus2.increment();
        assert_eq!(
            session.clock.remaining(Color::White),
            base + increment + increment,
            "two completed moves, two Fischer increments"
        );
        let engine_left = session.clock.remaining(Color::Black);
        assert!(
            engine_left <= base + increment + increment,
            "two completed replies, at most two Fischer increments: {engine_left:?}"
        );
        assert!(
            engine_left > base + increment,
            "the mock's replies were near-instant: {engine_left:?}"
        );
        assert_eq!(session.clock.active(), Color::White);

        // Finalize: the loss is rated, persisted and recorded as PGN.
        let (report, ratings) = finalize(session, &dir);
        assert_eq!(
            report.outcome,
            GameOutcome::Win {
                winner: Color::Black,
                reason: WinReason::Mate,
            }
        );
        assert!(
            report.rating_after.rating < report.rating_before.rating,
            "a lost game lowers the rating"
        );
        let persisted =
            RatingSet::load_from(&dir.paths().rating_file).expect("the rating file is written");
        assert_eq!(persisted, ratings);
        assert!(persisted.get_or_default(TimeControl::Blitz3Plus2).rating < 1500.0);
        let pgn = sole_pgn(&dir);
        assert!(pgn.contains("[Result \"0-1\"]\n"));
        assert!(pgn.contains("[Termination \"normal\"]\n"));
        assert!(pgn.contains("1. f3 e5 2. g4 Qh4# 0-1\n"));
        assert!(pgn.contains("[TimeControl \"180+2\"]\n"));
        assert!(pgn.contains("[GuzGanTC \"3+2\"]\n"));
        assert!(pgn.contains("[White \"Adrian\"]\n"));
        assert!(pgn.contains("[WhiteElo \"1500\"]\n"));
        assert!(pgn.contains("[BlackElo \"1500\"]\n"));
    }

    #[test]
    fn starting_as_black_asks_the_engine_to_open() {
        // Arrange — the player is Black, so the engine (White) must
        // make the first move.
        let engine = mock_engine("--moves e2e4,g1f3");
        let mut session = mock_session(&engine, Color::Black, TimeControl::Blitz5Plus3);
        assert_eq!(session.orientation, Orientation::Black);
        let (base, increment) = (
            TimeControl::Blitz5Plus3.initial_time(),
            TimeControl::Blitz5Plus3.increment(),
        );

        // The opening search is untimed; even a delayed first engine move
        // cannot run down White's clock before the first move is applied.
        session.on_tick(Duration::from_secs(30));
        assert!(!session.clock_started);
        assert_eq!(session.clock.remaining(Color::White), base);
        assert!(session.outcome.is_none());

        // Act — the engine's opening arrives through the event channel.
        await_engine_reply(&mut session);

        // Assert — one ply on the board, Black (the player) to move,
        // and White (the engine) charged its measured thinking time
        // minus its increment.
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4"]);
        assert_eq!(session.game.turn(), Color::Black);
        let engine_left = session.clock.remaining(Color::White);
        assert_eq!(engine_left, base + increment);
        assert!(session.clock_started);
        assert_eq!(session.clock.active(), Color::Black);

        // Act — the player answers; the engine's next request carries
        // both plies.
        player_plays(&mut session, Square::E7, Square::E5);
        await_engine_reply(&mut session);
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "e7e5", "g1f3"]);
    }

    #[test]
    fn player_white_clock_waits_until_the_first_move() {
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        let base = TimeControl::Blitz3Plus2.initial_time();

        session.on_tick(base);
        assert!(!session.clock_started);
        assert_eq!(session.clock.remaining(Color::White), base);
        assert!(session.outcome.is_none());

        player_plays(&mut session, Square::E2, Square::E4);
        assert!(session.clock_started);
        assert_eq!(session.clock.active(), Color::Black);
        assert_eq!(
            session.clock.remaining(Color::White),
            base + TimeControl::Blitz3Plus2.increment()
        );

        session.on_tick(Duration::from_secs(3));
        assert_eq!(
            session.clock.remaining(Color::Black),
            base - Duration::from_secs(3)
        );
        await_engine_reply(&mut session);
        engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .quit()
            .expect("mock exits cleanly");
    }

    #[test]
    fn a_falling_flag_ends_the_game_on_time() {
        // Arrange — a live 5+3 game, the player (White) to move.
        let dir = TempDir::new("flag");
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz5Plus3);

        // The initial position is untimed; start the clock with White's
        // first move, let the engine reply, then flag White on its next turn.
        session.on_tick(TimeControl::Blitz5Plus3.initial_time());
        assert!(session.outcome.is_none());
        player_plays(&mut session, Square::E2, Square::E4);
        await_engine_reply(&mut session);
        assert_eq!(session.clock.active(), Color::White);
        let white_remaining = session.clock.remaining(Color::White);
        session.on_tick(white_remaining);

        // Assert — a loss on time (the opponent can mate from the
        // startpos), recorded as a time forfeit and rated as a loss.
        assert_eq!(
            session.outcome,
            Some(GameOutcome::Win {
                winner: Color::Black,
                reason: WinReason::Timeout,
            }),
        );
        let (report, _) = finalize(session, &dir);
        let pgn = sole_pgn(&dir);
        assert!(pgn.contains("[Result \"0-1\"]\n"));
        assert!(pgn.contains("[Termination \"time forfeit\"]\n"));
        assert!(report.rating_after.rating < report.rating_before.rating);
        assert!(dir.paths().rating_file.is_file(), "the loss is persisted");
    }

    #[test]
    fn the_engine_loses_on_time_while_thinking_and_late_replies_are_ignored() {
        // Arrange — the player moved; the engine is "thinking".
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Rapid10Plus5);
        player_plays(&mut session, Square::E2, Square::E4);

        // Act — the engine's whole clock burns down before its reply.
        session.on_tick(TimeControl::Rapid10Plus5.initial_time());
        assert_eq!(
            session.outcome,
            Some(GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Timeout,
            }),
        );

        // The (instant) reply is now late: the ended game ignores it.
        let late = next_event(&session);
        session.on_engine_event(late);
        assert_eq!(
            session.game.uci_history().len(),
            1,
            "the late reply must not be applied"
        );
        assert_eq!(
            session.outcome,
            Some(GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Timeout,
            }),
        );
    }

    #[test]
    fn an_illegal_engine_reply_is_ignored_and_the_engine_eventually_flags() {
        // Arrange — the mock's scripted reply is not a legal Black move.
        let engine = mock_engine("--moves e2e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::E2, Square::E4);

        // Act — the bogus reply arrives and is ignored defensively.
        assert!(
            !session.on_engine_event(next_event(&session)),
            "a rejected engine reply is not an applied move"
        );

        // Assert — nothing applied; the turn (and the running clock)
        // stay with the engine, with a status message explaining why.
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4"]);
        assert_eq!(session.game.turn(), Color::Black);
        assert!(session.status.is_some(), "the refusal becomes a status message");
        assert!(session.outcome.is_none());

        // Act — time keeps running on the engine's side; it flags.
        session.on_tick(TimeControl::Blitz3Plus2.initial_time());

        // Assert — the self-healing end: a persistently broken engine
        // simply loses on time.
        assert_eq!(
            session.outcome,
            Some(GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Timeout,
            }),
        );
    }

    #[test]
    fn a_bestmove_outside_the_engine_turn_is_ignored() {
        // Arrange — a completed pair; the player is to move.
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::E2, Square::E4);
        await_engine_reply(&mut session);

        // Act — a stray duplicate reply while it is the player's turn.
        let applied = session.on_engine_event(EngineEvent::BestMove {
            uci: "e7e5".to_owned(),
            elapsed: Duration::ZERO,
        });

        // Assert — ignored: histories and turn unchanged.
        assert!(!applied);
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "e7e5"]);
        assert_eq!(session.game.turn(), Color::White);
        assert!(session.outcome.is_none());
    }

    #[test]
    fn an_accepted_engine_move_is_reported_for_the_click() {
        // Arrange — the player moved; it is the engine's turn.
        let engine = mock_engine("");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::E2, Square::E4);

        // Act — a legal engine reply arrives.
        let applied = session.on_engine_event(EngineEvent::BestMove {
            uci: "e7e5".to_owned(),
            elapsed: Duration::ZERO,
        });

        // Assert — the reply was applied and reported; the turn is the
        // player's again.
        assert!(applied);
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "e7e5"]);
        assert_eq!(session.game.turn(), Color::White);
    }

    #[test]
    fn resigning_rates_the_loss_and_records_the_resignation() {
        // Arrange — a live game with one pair played.
        let dir = TempDir::new("resign");
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::E2, Square::E4);
        await_engine_reply(&mut session);

        // Act
        session.resign();

        // Assert — the player's loss by resignation, rated and recorded.
        assert_eq!(
            session.outcome,
            Some(GameOutcome::Win {
                winner: Color::Black,
                reason: WinReason::Resignation,
            }),
        );
        let (report, _) = finalize(session, &dir);
        assert!(report.rating_after.rating < report.rating_before.rating);
        let pgn = sole_pgn(&dir);
        assert!(pgn.contains("[Result \"0-1\"]\n"));
        assert!(pgn.contains("[Termination \"resignation\"]\n"));
        assert!(pgn.contains("1. e4 e5 0-1\n"));
    }

    #[test]
    fn abandoning_mid_game_writes_the_star_pgn_and_never_touches_ratings() {
        // Arrange — a live game, one pair in.
        let dir = TempDir::new("abandon");
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::E2, Square::E4);
        await_engine_reply(&mut session);
        assert!(session.outcome.is_none());

        // Act — the session ends without a result (the exit path).
        let (report, ratings) = finalize(session, &dir);

        // Assert — the abort PGN, and no rating change anywhere.
        assert_eq!(report.outcome, GameOutcome::Abandoned);
        assert_eq!(report.rating_after, report.rating_before);
        assert_eq!(ratings, RatingSet::default(), "no rating may change");
        assert!(
            !dir.paths().rating_file.exists(),
            "abandonment must not even create the rating file"
        );
        let pgn = sole_pgn(&dir);
        assert!(pgn.contains("[Result \"*\"]\n"));
        assert!(pgn.contains("[Termination \"abandoned\"]\n"));
        assert!(pgn.contains("1. e4 e5 *\n"));
    }

    // ---- icon row: the draw offer ----

    #[test]
    fn a_draw_offer_is_accepted_within_the_thirty_centipawn_band() {
        // Arrange — the mock stands at +0cp when it replies.
        let dir = TempDir::new("draw-accepted");
        let engine = mock_engine("--score-cp 0 --moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        assert!(
            !session.draw_offer_available(),
            "no evaluation before the first search"
        );
        player_plays(&mut session, Square::E2, Square::E4);
        await_engine_reply(&mut session);

        // Assert — the standing evaluation arrived with the reply.
        assert_eq!(session.standing_score, Some(StandingScore { cp: 0, mate: None }));
        assert!(session.draw_offer_available());

        // Act — the offer.
        session.offer_draw();

        // Assert — an agreed draw, rated as a draw, PGN 'agreed'.
        assert_eq!(
            session.outcome,
            Some(GameOutcome::Draw {
                reason: DrawReason::Agreed,
            }),
        );
        let (report, _) = finalize(session, &dir);
        assert_eq!(
            report.rating_after.rating,
            report.rating_before.rating,
            "an even draw keeps the rating"
        );
        assert!(
            report.rating_after.deviation < report.rating_before.deviation,
            "a played game shrinks the deviation"
        );
        let pgn = sole_pgn(&dir);
        assert!(pgn.contains("[Result \"1/2-1/2\"]\n"));
        assert!(pgn.contains("[Termination \"agreed\"]\n"));
        assert!(pgn.contains("1. e4 e5 1/2-1/2\n"));
    }

    #[test]
    fn a_score_while_the_engine_is_thinking_does_not_enable_or_apply_a_draw_offer() {
        // Arrange — the player moves; the engine owns the turn and its
        // search streams a score before the bestmove is on the board.
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::E2, Square::E4);
        assert_ne!(session.game.turn(), session.player_color);
        assert!(!session.on_engine_event(EngineEvent::Score { cp: 0, mate: None }));
        assert_eq!(session.standing_score, Some(StandingScore { cp: 0, mate: None }));

        // Assert — the offer is unavailable and a direct call is a no-op.
        assert!(!session.draw_offer_available());
        session.offer_draw();
        assert!(session.outcome.is_none(), "the game stays live");
        assert!(!session.draw_offer_available());

        // Act — the engine's reply arrives; it is now the player's turn.
        await_engine_reply(&mut session);
        assert_eq!(session.game.turn(), session.player_color);
        assert!(session.draw_offer_available());
        session.offer_draw();
        assert_eq!(
            session.outcome,
            Some(GameOutcome::Draw {
                reason: DrawReason::Agreed,
            })
        );
    }

    #[test]
    fn a_winning_engine_declines_the_draw_offer_and_play_continues() {
        // Arrange — the mock stands at +500cp.
        let engine = mock_engine("--score-cp 500 --moves e7e5,g7g6");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::E2, Square::E4);
        await_engine_reply(&mut session);

        // Act — the offer, then more play afterwards.
        session.offer_draw();

        // Assert — declined with a visible message; the game continues.
        assert!(session.outcome.is_none());
        assert_eq!(
            session.status.as_deref(),
            Some("the engine declines the draw offer — play on")
        );
        player_plays(&mut session, Square::G1, Square::F3);
        await_engine_reply(&mut session);
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "e7e5", "g1f3", "g7g6"]);
        assert!(session.outcome.is_none(), "the game must still be live");
        // A fresh player move clears the declined-offer message.
        assert!(session.status.is_none());
    }

    #[test]
    fn the_draw_button_stays_disabled_until_the_engine_evaluates() {
        // Arrange — a mock that never sends a score line.
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        assert!(!session.draw_offer_available());

        // Act — a full pair without any Score event.
        player_plays(&mut session, Square::E2, Square::E4);
        await_engine_reply(&mut session);

        // Assert — still no evaluation: the offer stays unavailable.
        assert!(session.standing_score.is_none());
        assert!(!session.draw_offer_available());
    }

    // ---- icon row: takeback ----

    #[test]
    fn takeback_on_the_player_turn_undoes_the_pair_and_the_engine_sees_it() {
        // Arrange — the mock logs what it receives.
        let log = TempLog::new("takeback");
        let engine = mock_engine(&format!("--moves e7e5,g7g6 --log {}", log.0.display()));
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::F2, Square::F3);
        await_engine_reply(&mut session);
        let white_clock = session.clock.remaining(Color::White);
        assert!(log.read().contains("position startpos moves f2f3"));

        // Act — take back the pair, then play a different move.
        session.take_back();

        // Assert — the histories are back at the startpos, the turn is
        // the player's, and the clocks kept running with no adjustment.
        assert!(session.game.uci_history().is_empty());
        assert!(session.game.san_history().is_empty());
        assert_eq!(session.game.turn(), Color::White);
        assert_eq!(
            session.clock.remaining(Color::White),
            white_clock,
            "clocks keep running, no adjustment"
        );
        assert!(session.outcome.is_none(), "the game continues");

        // Act — a new move; the engine must receive the shortened line.
        player_plays(&mut session, Square::E2, Square::E4);
        await_engine_reply(&mut session);

        // Assert — the game records only the new pair...
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "g7g6"]);
        // ...and the wire carried the shortened history to the engine.
        let log_all = log.read();
        assert!(log_all.contains("position startpos moves e2e4"));
        assert!(
            !log_all.contains("f2f3 e7e5"),
            "the undone pair must not reach the engine again"
        );
    }

    #[test]
    fn takeback_off_the_player_turn_is_not_offered() {
        // Arrange — a fresh game; White (the player) to move.
        let engine = mock_engine("--moves e7e5");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        assert!(
            session.takeback_available(),
            "on the player's turn the button is offered"
        );
        // Nothing to undo yet: a no-op with a status message.
        session.take_back();
        assert!(session.outcome.is_none());
        assert!(session.game.uci_history().is_empty());
        assert_eq!(session.status.as_deref(), Some("nothing to take back yet"));

        // Act — the player moves; the engine is to move.
        player_plays(&mut session, Square::E2, Square::E4);
        assert!(
            !session.takeback_available(),
            "no takeback while the engine is to move"
        );
        // The defensive boundary behind the greyed-out button.
        session.take_back();
        assert_eq!(session.game.uci_history().len(), 1, "a refusal never mutates the game");
        assert_eq!(
            session.status.as_deref(),
            Some("cannot take back while it is Black's turn")
        );

        // The engine replies; the player's turn offers it again.
        await_engine_reply(&mut session);
        assert!(session.takeback_available());
    }

    #[test]
    fn repeated_takebacks_walk_back_until_nothing_is_left_to_undo() {
        // Arrange — two full pairs, the player as White.
        let engine = mock_engine("--moves e7e5,g7g6");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);
        player_plays(&mut session, Square::E2, Square::E4);
        await_engine_reply(&mut session);
        player_plays(&mut session, Square::G1, Square::F3);
        await_engine_reply(&mut session);

        // Act + Assert — unlimited takebacks down to the startpos...
        session.take_back();
        assert_eq!(session.game.uci_moves_line(), "e2e4 e7e5");
        assert_eq!(session.game.turn(), Color::White);

        session.take_back();
        assert_eq!(session.game.uci_moves_line(), "");
        assert_eq!(session.game.turn(), Color::White);

        // ...and one past the start is the nothing-to-undo no-op.
        session.take_back();
        assert_eq!(session.status.as_deref(), Some("nothing to take back yet"));
        assert_eq!(session.game.uci_moves_line(), "");
        assert!(session.outcome.is_none());
    }

    #[test]
    fn the_flip_button_toggles_the_view_and_nothing_else() {
        // Arrange
        let engine = mock_engine("");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz3Plus2);

        // Act + Assert — the default view is the player's color at the
        // bottom, and the toggle flips it back and forth.
        assert_eq!(session.orientation, Orientation::White);
        session.flip();
        assert_eq!(session.orientation, Orientation::Black);
        session.flip();
        assert_eq!(session.orientation, Orientation::White);

        // Pure view state: the game, the clock and the outcome are
        // all untouched.
        assert!(session.game.uci_history().is_empty());
        assert!(session.outcome.is_none());
        assert_eq!(session.clock.active(), Color::White);
    }

    // ---- boot path with injected paths ----

    #[test]
    fn boot_load_bootstraps_a_first_run_with_defaults() {
        // Arrange — an empty injected directory (first run).
        let dir = TempDir::new("boot-first");
        let paths = dir.paths();
        // Act
        let data = boot_load(&paths).expect("first run bootstraps");
        // Assert — the documented default config was written and parsed.
        assert_eq!(data.config, config::default_config());
        assert!(paths.config_file.is_file());
        // No rated games yet: each independent category sits at the
        // provisional default.
        for tc in TimeControl::ALL {
            let rating = data.ratings.get_or_default(tc);
            assert_eq!(rating, Glicko2::default());
            assert!(rating.is_provisional());
        }
        for category in crate::rating::RatingCategory::ALL {
            assert_eq!(
                data.ratings.get_category_or_default(category),
                Glicko2::default()
            );
        }
        // A second run loads the very same state from disk.
        let again = boot_load(&paths).expect("second run loads");
        assert_eq!(again.config, data.config);
        assert_eq!(again.ratings, data.ratings);
    }

    #[test]
    fn boot_load_reads_an_existing_rating_file() {
        // Arrange — first run creates the files; then a played rating
        // lands in the new category file exactly as the game flow saves it.
        let dir = TempDir::new("boot-ratings");
        let paths = dir.paths();
        let first = boot_load(&paths).expect("first run");
        let mut ratings = first.ratings;
        ratings.set(
            TimeControl::Blitz3Plus2,
            Glicko2 { rating: 1600.0, deviation: 200.0, volatility: 0.09 },
        );
        ratings.save_to(&paths.rating_file).expect("rating file is written");
        // Act
        let data = boot_load(&paths).expect("second run loads");
        // Assert — the played rating survives the boot round trip.
        assert_eq!(data.ratings, ratings);
        assert_eq!(data.ratings.get_or_default(TimeControl::Blitz3Plus2).rating, 1600.0);
    }

    #[test]
    fn boot_initializes_new_categories_without_reading_or_changing_legacy_rating_backup() {
        let dir = TempDir::new("legacy-rating-backup");
        let paths = dir.paths();
        let legacy_path = dir.0.join("rating.json");
        let legacy_bytes = br#"{
            "180+2": { "rating": 2789.0, "deviation": 45.0, "volatility": 0.09 },
            "600+5": { "rating": 3210.0, "deviation": 70.0, "volatility": 0.08 }
        }"#;
        fs::write(&legacy_path, legacy_bytes).expect("seed legacy backup");

        let data = boot_load(&paths).expect("new-category startup ignores legacy state");

        for category in crate::rating::RatingCategory::ALL {
            assert_eq!(
                data.ratings.get_category_or_default(category),
                Glicko2::default(),
                "{category:?} must start at the Glicko-2 default"
            );
        }
        assert_eq!(
            fs::read(&legacy_path).expect("legacy backup remains available"),
            legacy_bytes,
            "legacy rating.json must remain byte-for-byte unchanged"
        );
        assert_eq!(
            paths.rating_file.file_name().and_then(|name| name.to_str()),
            Some("rating_categories.json")
        );
        assert!(
            !paths.rating_file.exists(),
            "missing category state is initialized in memory, not from legacy data"
        );
    }

    #[test]
    fn boot_load_surfaces_a_broken_config_as_a_boot_error() {
        // Arrange — a config file with broken TOML.
        let dir = TempDir::new("boot-broken-config");
        let paths = dir.paths();
        fs::write(&paths.config_file, "not valid toml [").expect("seed file");
        // Act
        let error = boot_load(&paths).unwrap_err();
        // Assert — a human-readable message for the error UI.
        assert!(matches!(error, BootError::Config(ConfigError::Parse(_))));
        assert!(error.to_string().contains("invalid config file"));
    }

    #[test]
    fn boot_load_surfaces_a_corrupt_rating_file_as_a_boot_error() {
        // Arrange — a valid config but unparseable rating JSON: silently
        // resetting a player's ratings would be data loss, so it must
        // surface (the user can delete the file to start fresh).
        let dir = TempDir::new("boot-broken-ratings");
        let paths = dir.paths();
        fs::write(&paths.config_file, "engine_command = \"stockfish\"\n").expect("seed config");
        fs::write(&paths.rating_file, "{ not json").expect("seed ratings");
        // Act
        let error = boot_load(&paths).unwrap_err();
        // Assert
        assert!(matches!(error, BootError::Rating(RatingError::Json(_))));
    }
}
