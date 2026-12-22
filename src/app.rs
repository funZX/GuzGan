//! Application state machine and top-level UI.
//!
//! Structure — GUI-free logic strictly separated from the egui shell so
//! the pure parts are headless-testable without a window:
//! * **Boot** — [`resolve_boot_paths`] (XDG locations) and [`boot_load`]
//!   (load-or-create config plus ratings); every failure becomes
//!   [`BootError`] data for the startup error UI, never a panic.
//! * **Pure decisions** — [`effective_elo_bounds`] (the engine's declared
//!   `UCI_Elo` bounds, or the documented fallback), [`clamp_elo`],
//!   [`rating_display`], [`StandingScore`] (the draw-offer judgment),
//!   [`outcome_score`] (the Glicko score an end yields),
//!   [`result_symbol_kind`]/[`outcome_headline`] (the GameOver screen)
//!   and the [`SetupState::apply_start_result`] transition.
//! * **Game flow** — [`GameSession`] is one running game as pure state:
//!   the shakmaty game, the FIDE clock, the player's color, the engine
//!   handle, the view orientation, the standing evaluation and a status
//!   line — no egui types anywhere, so the headless tests drive the
//!   exact object the window renders. Its methods are the whole turn
//!   loop ([`GameSession::on_player_move`],
//!   [`GameSession::on_engine_event`], [`GameSession::on_tick`]) plus
//!   the icon-row actions (flip/takeback/resign/draw).
//! * **End of game** — [`finish_game`] applies the per-time-control
//!   Glicko-2 update for completed results, persists the ratings,
//!   writes the PGN and builds the [`Report`] the GameOver screen
//!   shows; a still-live session reaching it (only via the exit path)
//!   is abandoned: `Result *`, no rating change.
//! * **GUI shell** — [`GuiApp`], the [`Screen`] state machine
//!   (`Setup | Playing(GameSession) | GameOver(Report)`) and one small
//!   rendering function per screen.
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
//! [`FORWARD_POLL`] slices, so `ui`/`logic` never block on engine I/O
//! beyond engine.rs's own bounded waits.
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
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

use eframe::egui::{self, Color32, Image, RichText, Sense, Ui, Vec2};
use shakmaty::{Chess, Color, Move};

use crate::board::{self, BoardAction, Orientation};
use crate::clock::{Clock, TimeControl};
use crate::config::{self, Config, ConfigError, EngineOption};
use crate::engine::{EngineError, EngineEvent, UciEngine};
use crate::game::{DrawReason, GameError, GameOutcome, GameState, TakebackError, WinReason};
use crate::pgn::{self, PgnGame};
use crate::pieces;
use crate::rating::{Glicko2, RatingError, RatingSet, Score};

/// Rating persistence file inside the config dir (session decision).
const RATING_FILE: &str = "rating.json";
/// Rating range offered when the engine declares no usable `UCI_Elo`
/// (the documented Stockfish-shaped default).
const FALLBACK_ELO_BOUNDS: (i64, i64) = (1320, 3190);
/// Max rating selected on a fresh install, clamped into the bounds.
const DEFAULT_SELECTED_ELO: i64 = 1500;
/// How long the forwarder thread polls the engine channel per slice.
/// Bounds the worst-case lock hold, so GUI-side engine commands never
/// wait longer than this for the mutex.
const FORWARD_POLL: Duration = Duration::from_millis(50);
/// Live-game repaint cadence per the immediate-mode repaint guidance.
const LIVE_REPAINT: Duration = Duration::from_millis(100);
/// Shown when an engine completed the handshake without `id name`.
const UNKNOWN_ENGINE: &str = "unknown engine";
/// Draw offers are accepted iff the engine's standing evaluation is
/// within this many centipawns of equal and no mate is forced (user
/// decision 8).
const DRAW_CP_LIMIT: i32 = 30;
/// Side length of one icon-row button image, in px.
const ICON_BUTTON_PX: f32 = 48.0;
/// Side length of the GameOver result symbol, in px.
const RESULT_SYMBOL_PX: f32 = 160.0;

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
    /// `config_dir()/games/` — one PGN per finished game.
    pub games_dir: PathBuf,
    /// `config_dir()/rating.json` — per-time-control ratings.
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

/// Fully successful boot, flattened for [`GuiApp::new`].
pub struct ReadyBoot {
    /// Parsed (and possibly just created) configuration.
    pub config: Config,
    /// Per-time-control ratings (defaults until the first game is rated).
    pub ratings: RatingSet,
    /// Handshaked engine; shared with the forwarder thread via `Arc<Mutex>`.
    pub engine: UciEngine,
    /// Engine `id name` (or the unknown fallback) for the header and PGN.
    pub engine_name: String,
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
    let config_dir = config::config_dir()?;
    Ok(BootPaths {
        config_file: config::config_path()?,
        games_dir: config::games_dir()?,
        rating_file: config_dir.join(RATING_FILE),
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

/// One rating as shown in the UI: rounded Elo, plus the `?` provisional
/// marker while the deviation is above 110 (lichess convention).
fn rating_display(rating: &Glicko2) -> String {
    let rounded = rating.rating.round() as i64;
    if rating.is_provisional() {
        format!("{rounded} ?")
    } else {
        rounded.to_string()
    }
}

/// The signed whole-number rating change between two triples, with an
/// explicit `+` for gains (the GameOver report line).
fn rating_delta(before: &Glicko2, after: &Glicko2) -> String {
    let delta = (after.rating - before.rating).round() as i64;
    if delta >= 0 {
        format!("+{delta}")
    } else {
        format!("{delta}")
    }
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

/// A fallen flag decides the game: the flagged side loses on time, or
/// the game is drawn when the opponent cannot mate (game.rs's
/// lichess-style material approximation).
fn flag_outcome(position: &Chess, flagged: Color) -> GameOutcome {
    GameOutcome::timeout(position, flagged)
}

/// Which registry result SVG an outcome shows on the GameOver screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKind {
    /// The checkmate crown.
    Mate,
    /// The stalemate symbol.
    Stalemate,
    /// The timeout clock.
    Timeout,
}

/// The result symbol matching an outcome, or `None` for the outcomes
/// with no traced SVG (resignation, material, repetition, 50-move,
/// agreed, abandoned) — those fall back to the text headline.
pub fn result_symbol_kind(outcome: GameOutcome) -> Option<ResultKind> {
    match outcome {
        GameOutcome::Win {
            reason: WinReason::Mate,
            ..
        } => Some(ResultKind::Mate),
        GameOutcome::Draw {
            reason: DrawReason::Stalemate,
        } => Some(ResultKind::Stalemate),
        GameOutcome::Win {
            reason: WinReason::Timeout,
            ..
        }
        | GameOutcome::Draw {
            reason: DrawReason::TimeoutInsufficientMaterial,
        } => Some(ResultKind::Timeout),
        _ => None,
    }
}

/// The GameOver screen's text line for an outcome, from the player's
/// perspective (also the fallback for outcomes without an SVG).
pub fn outcome_headline(outcome: GameOutcome, player_color: Color) -> String {
    match outcome {
        GameOutcome::Abandoned => "game abandoned".to_owned(),
        GameOutcome::Win { winner, reason } => {
            let verb = if winner == player_color { "won" } else { "lost" };
            let how = match reason {
                WinReason::Mate => "by checkmate",
                WinReason::Timeout => "on time",
                WinReason::Resignation => "by resignation",
            };
            format!("you {verb} {how}")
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
            format!("drawn {how}")
        }
    }
}

/// The registry SVG of one result symbol.
fn result_symbol(kind: ResultKind) -> Image<'static> {
    match kind {
        ResultKind::Mate => pieces::result_mate(),
        ResultKind::Stalemate => pieces::result_stalemate(),
        ResultKind::Timeout => pieces::result_timeout(),
    }
}

// ---------------------------------------------------------------------------
// Screen state machine
// ---------------------------------------------------------------------------

/// Which screen the window shows. The variants without data keep their
/// state in [`GuiApp`] fields; the data-carrying ones own everything a
/// game in that phase needs.
pub enum Screen {
    /// Pre-game form: time control, color, max rating (in `GuiApp.setup`).
    Setup,
    /// A running game. Boxed — the session dwarfs the other variants and
    /// keeps the screen enum cheap to move.
    Playing(Box<GameSession>),
    /// A finished game plus its rating report.
    GameOver(Report),
}

/// The Setup form state. No egui types — the transition logic is pure
/// and headless-testable.
pub struct SetupState {
    /// Selected time control (exactly the three offered).
    pub tc: TimeControl,
    /// The side the human plays this game.
    pub player_color: Color,
    /// Selected max engine rating; always inside `elo_bounds`.
    pub max_elo: i64,
    /// Effective `UCI_Elo` bounds backing the max-rating selector.
    pub elo_bounds: (i64, i64),
    /// Last game-start refusal, shown until the next successful start.
    pub error: Option<String>,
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
        }
    }

    /// Consume a Start Game attempt: success switches to `Playing` with
    /// the fresh session (and clears any earlier error); refusal keeps
    /// the caller on `Setup` and surfaces the engine's message. A pure
    /// transition — the headless tests pin both arms.
    fn apply_start_result(&mut self, result: Result<GameSession, EngineError>) -> Option<Screen> {
        match result {
            Ok(session) => {
                self.error = None;
                Some(Screen::Playing(Box::new(session)))
            }
            Err(error) => {
                self.error = Some(error.to_string());
                None
            }
        }
    }
}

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
    /// Engine `id name` for the side panel and the PGN headers.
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
    /// One-line message for the side panel (takeback refusals, a
    /// declined draw offer, an ignored engine move…).
    pub status: Option<String>,
    /// UTC moment the game began — stamps the PGN.
    pub started_utc: SystemTime,
    /// Set the moment the game ends; `None` while live.
    pub outcome: Option<GameOutcome>,
    /// Wall time the frame ticking has charged to the engine's clock
    /// since its `go` went out (see [`GameSession::settle_engine_clock`]).
    ticked_since_request: Duration,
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

    /// Send `position startpos moves ...` + `go ...` for the engine's
    /// reply and return immediately; the reply arrives later as a
    /// [`EngineEvent::BestMove`]. The engine's own remaining time goes
    /// in its color's field, exactly as the UCI protocol notes require.
    fn request_engine_move(&mut self) {
        if !self.live() || self.game.turn() != self.engine_color() {
            return; // defensive: requests belong to the engine's turn
        }
        self.ticked_since_request = Duration::ZERO;
        let moves: Vec<&str> = self
            .game
            .uci_history()
            .iter()
            .map(String::as_str)
            .collect();
        let increment_ms = self.clock.time_control().increment().as_millis() as u64;
        let result = {
            let mut engine = self.engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            engine.request_move(
                &moves,
                self.clock.remaining(Color::White).as_millis() as u64,
                self.clock.remaining(Color::Black).as_millis() as u64,
                increment_ms,
                increment_ms,
            )
        };
        if let Err(error) = result {
            self.status = Some(format!("could not ask the engine to move: {error}"));
        }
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
        self.clock.on_move_completed(self.player_color);
        self.status = None;
        if let Some(outcome) = self.game.outcome() {
            self.end_game(outcome);
            return Ok(());
        }
        self.request_engine_move();
        Ok(())
    }

    /// Feed one forwarded engine event into the game. Events after the
    /// game ended (a late reply, trailing scores) are ignored.
    pub fn on_engine_event(&mut self, event: EngineEvent) {
        if !self.live() {
            return;
        }
        match event {
            EngineEvent::BestMove { uci, elapsed } => self.on_best_move(uci, elapsed),
            EngineEvent::Score { cp, mate } => {
                // Last-known-wins: each score supersedes the previous.
                self.standing_score = Some(StandingScore { cp, mate });
            }
            // Handshake chatter never matters to a live game.
            EngineEvent::IdName(_) | EngineEvent::Option(_) | EngineEvent::UciOk
            | EngineEvent::ReadyOk => {}
        }
    }

    /// One engine reply: settle its clock, validate the move against
    /// the game, apply it, and check whether it ended the game.
    fn on_best_move(&mut self, uci: String, elapsed: Duration) {
        let engine_color = self.engine_color();
        if self.game.turn() != engine_color {
            // A reply outside the engine's turn (a duplicate, or one for
            // a game already ended) is unexpected and ignored.
            return;
        }
        self.settle_engine_clock(elapsed, engine_color);
        if self.clock.flag(engine_color) {
            // The reply arrived after the engine's flag: loss on time,
            // or a draw if the player cannot mate.
            self.end_game(flag_outcome(self.game.position(), engine_color));
            return;
        }
        if let Err(error) = self.game.apply_uci(&uci) {
            // Illegal or malformed bestmove: ignored defensively. The
            // turn stays the engine's and its clock keeps running, so a
            // persistently broken engine eventually loses on time.
            self.status =
                Some(format!("the engine replied `{uci}`, not legal here ({error}); ignored"));
            return;
        }
        self.clock.on_move_completed(engine_color);
        if let Some(outcome) = self.game.outcome() {
            self.end_game(outcome);
        }
    }

    /// Charge the engine's measured thinking time to its clock. The
    /// frame ticking has been deducting the same interval live, so only
    /// the unmeasured remainder is charged here — the engine's clock
    /// after its move is exactly `remaining-at-go - elapsed +
    /// increment`, never charged twice.
    fn settle_engine_clock(&mut self, elapsed: Duration, engine_color: Color) {
        if self.clock.active() != engine_color {
            return; // defensive: never charge the player's clock
        }
        let unmeasured = elapsed.saturating_sub(self.ticked_since_request);
        self.clock.tick(unmeasured);
    }

    /// Advance the running clock by one frame's worth of wall time
    /// (egui's input-time deltas in the GUI, test-chosen deltas in the
    /// headless tests). The active side pays; a fallen flag ends the
    /// game — a loss on time, or a draw when the opponent cannot mate.
    pub fn on_tick(&mut self, elapsed: Duration) {
        if !self.live() {
            return;
        }
        self.clock.tick(elapsed);
        self.ticked_since_request = self.ticked_since_request.saturating_add(elapsed);
        let active = self.clock.active();
        if self.clock.flag(active) {
            self.end_game(flag_outcome(self.game.position(), active));
        }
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
    /// the game continues.
    pub fn offer_draw(&mut self) {
        if !self.live() {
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

    /// Whether the Offer Draw button is offered: it stays disabled
    /// until the engine's first evaluation arrived.
    pub fn draw_offer_available(&self) -> bool {
        self.live() && self.standing_score.is_some()
    }
}

/// Why the game ended and what it did to the rating — the GameOver
/// screen's data, built by [`finish_game`].
pub struct Report {
    /// The control the game was played under.
    pub tc: TimeControl,
    /// Result and termination of the finished game.
    pub outcome: GameOutcome,
    /// The side the human played (the screen speaks from their view).
    pub player_color: Color,
    /// The player's rating triple for this control before the game.
    pub rating_before: Glicko2,
    /// The player's rating triple after the game was rated.
    pub rating_after: Glicko2,
    /// Human-readable persistence failures (rating save, PGN write) —
    /// the game is over either way; the GameOver screen shows these.
    pub persistence_note: Option<String>,
}

// ---------------------------------------------------------------------------
// Start flow + end of game (GUI-free so headless tests drive the mock)
// ---------------------------------------------------------------------------

/// The Start Game flow: apply the config-file options plus strength
/// limiting to the engine, then build the fresh [`GameSession`]. The
/// engine refuses engines that cannot limit strength (user decision:
/// no fallback) — the refusal is an `Err` the Setup screen surfaces.
///
/// `max_elo` is clamped into the engine's effective bounds so the
/// stored session value matches the `UCI_Elo` actually sent (engine.rs
/// clamps again on its side — same rule, defense in depth). One lock
/// guard spans the whole start sequence (the engine's `isready`
/// barriers wait inside), so the forwarder's poll slices cannot steal
/// the barrier replies. When the player chose Black, the engine is
/// asked for its opening move right away.
pub fn start_session(
    engine: &Arc<Mutex<UciEngine>>,
    config_options: &[EngineOption],
    tc: TimeControl,
    player_color: Color,
    max_elo: i64,
    player_name: &str,
) -> Result<GameSession, EngineError> {
    let (effective_elo, engine_name) = {
        let mut guard = engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let effective = clamp_elo(max_elo, effective_elo_bounds(guard.elo_bounds()));
        guard.start_new_game(config_options, effective)?;
        (effective, engine_display_name(guard.engine_name()))
    };
    let mut session = GameSession {
        game: GameState::new(),
        clock: Clock::new(tc),
        player_color,
        max_elo: effective_elo,
        engine_name,
        player_name: player_name.to_owned(),
        engine: Arc::clone(engine),
        orientation: Orientation::for_player(player_color),
        standing_score: None,
        status: None,
        started_utc: SystemTime::now(),
        outcome: None,
        ticked_since_request: Duration::ZERO,
    };
    if session.game.turn() == session.engine_color() {
        session.request_engine_move();
    }
    Ok(session)
}

/// Finalize a finished game (or a mid-game abort): apply the per-TC
/// Glicko-2 rating for completed results, persist the ratings, write
/// the PGN, and build the GameOver screen's [`Report`]. A session that
/// never reached a result is abandoned: PGN `Result *`, `Termination
/// "abandoned"`, no rating change. Persistence failures never lose the
/// game — they become the report's human-readable note.
pub fn finish_game(session: GameSession, ratings: &mut RatingSet, paths: &BootPaths) -> Report {
    // A still-live session only reaches here through the exit path.
    let outcome = session.outcome.unwrap_or(GameOutcome::Abandoned);
    let tc = session.clock.time_control();
    let rating_before = ratings.get_or_default(tc);

    let mut notes = Vec::new();
    let rating_after = match outcome_score(outcome, session.player_color) {
        // Completed games are rated against the engine's selected max
        // rating (established deviation 45, lichess convention) and the
        // rating file is persisted right away.
        Some(score) => {
            // `as f64`: the Elo was clamped into [1320, 3190] at start,
            // so the cast is exact for every legal value.
            let after = ratings.apply_result(
                tc,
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
        outcome,
        san_moves: session.game.san_history().to_vec(),
    }
}

// ---------------------------------------------------------------------------
// GuiApp
// ---------------------------------------------------------------------------

/// The application: engine bridge, ratings and the screen state machine,
/// plus the forwarded engine-event queue.
pub struct GuiApp {
    /// Engine bridge shared with the forwarder thread (see module docs).
    engine: Arc<Mutex<UciEngine>>,
    /// Forwarded engine events; drained in `logic` each frame.
    events: Receiver<EngineEvent>,
    /// Loaded configuration (engine options feed every game start).
    config: Config,
    /// XDG locations for the game flow's saves.
    paths: BootPaths,
    /// Per-time-control ratings, displayed on Setup and applied at game
    /// end by [`finish_game`].
    ratings: RatingSet,
    /// Engine `id name` for the header.
    engine_name: String,
    /// Setup form state (persists across games; the screen switches,
    /// the selections stay for the next round).
    setup: SetupState,
    /// The active screen.
    screen: Screen,
    /// Last frame's egui input time (seconds since app start) — the
    /// source of the clock-ticking deltas in `logic`.
    last_tick: Option<f64>,
}

impl GuiApp {
    /// Build the app from a fully successful boot plus the creation
    /// context. The one impure step installs the egui_extras image loaders
    /// (SVG) exactly once at boot; every embedded asset of the vector
    /// registry then loads lazily through them at display size, so nothing
    /// here remains fallible.
    pub fn new(ready: ReadyBoot, cc: &eframe::CreationContext<'_>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let ReadyBoot { config, ratings, engine, engine_name, paths } = ready;
        let bounds = effective_elo_bounds(engine.elo_bounds());
        let engine = Arc::new(Mutex::new(engine));
        let (forward_tx, events) = mpsc::channel();
        spawn_forwarder(Arc::clone(&engine), cc.egui_ctx.clone(), forward_tx);
        Self {
            engine,
            events,
            config,
            paths,
            ratings,
            engine_name,
            setup: SetupState::new(bounds),
            screen: Screen::Setup,
            last_tick: None,
        }
    }

    /// The Start Game button's work: run the start flow against the
    /// engine (bounded waits inside engine.rs), then apply the outcome.
    fn start_game(&mut self) {
        let result = start_session(
            &self.engine,
            &self.config.engine_options,
            self.setup.tc,
            self.setup.player_color,
            self.setup.max_elo,
            &self.config.player_name,
        );
        if let Some(screen) = self.setup.apply_start_result(result) {
            self.screen = screen;
        }
    }

    /// The live session, if the screen shows one.
    fn playing_session_mut(&mut self) -> Option<&mut GameSession> {
        match &mut self.screen {
            Screen::Playing(session) => Some(session),
            _ => None,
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
    /// dropped. Nothing here may block or paint.
    fn handle_engine_event(&mut self, event: EngineEvent) {
        let Some(session) = self.playing_session_mut() else {
            return;
        };
        match event {
            EngineEvent::BestMove { .. } | EngineEvent::Score { .. } => {
                session.on_engine_event(event);
            }
            EngineEvent::IdName(_) | EngineEvent::Option(_) | EngineEvent::UciOk
            | EngineEvent::ReadyOk => {}
        }
    }

    /// Take a finished game out of the screen and produce its GameOver
    /// report (rating applied + persisted, PGN written). The single
    /// transition point for every end: board moves, engine replies and
    /// flags all funnel through here.
    fn close_ended_game(&mut self) {
        let Some(session) = self.playing_session_mut() else {
            return;
        };
        if session.outcome.is_none() {
            return;
        }
        // The screen is `Playing` with a finished game; the temporary
        // `Setup` never becomes visible (nothing paints between the
        // replace and the GameOver assignment below).
        let screen = std::mem::replace(&mut self.screen, Screen::Setup);
        let report = match screen {
            Screen::Playing(session) if session.outcome.is_some() => {
                finish_game(*session, &mut self.ratings, &self.paths)
            }
            other => {
                self.screen = other;
                return;
            }
        };
        self.screen = Screen::GameOver(report);
    }
}

impl eframe::App for GuiApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_engine_events();
        // Frame-to-frame input-time delta: the one wall-clock read,
        // exactly as the immediate-mode repaint guidance prescribes.
        let now = ctx.input(|i| i.time);
        let delta = self.last_tick.map_or(Duration::ZERO, |last| {
            Duration::from_secs_f64((now - last).max(0.0))
        });
        self.last_tick = Some(now);
        if let Screen::Playing(session) = &mut self.screen {
            session.on_tick(delta);
            // Keep frames coming for the clock while a game is live;
            // Setup and GameOver stay purely event-driven — the
            // forwarder still wakes us if the engine ever speaks.
            ctx.request_repaint_after(LIVE_REPAINT);
        }
        // Flags and engine replies can end the game outside `ui`.
        self.close_ended_game();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        header_ui(ui, &self.engine_name, &self.config.player_name, &self.screen);
        // Disjoint-field borrows: the match holds `self.screen` while
        // each arm passes only the other fields it needs.
        let action = match &mut self.screen {
            Screen::Setup => setup_ui(ui, &mut self.setup, &self.ratings),
            Screen::Playing(session) => {
                let playing = playing_ui(ui, session);
                match playing {
                    PlayingAction::None => {}
                    PlayingAction::MovePlayed(m) => {
                        if let Err(error) = session.on_player_move(m) {
                            // The board only emits legal moves; a
                            // rejection is a bug we surface, not panic on.
                            session.status = Some(format!("move rejected: {error}"));
                        }
                    }
                    PlayingAction::Flip => session.flip(),
                    PlayingAction::Takeback => session.take_back(),
                    PlayingAction::Resign => session.resign(),
                    PlayingAction::OfferDraw => session.offer_draw(),
                }
                ScreenAction::None
            }
            Screen::GameOver(report) => game_over_ui(ui, report),
        };
        match action {
            ScreenAction::None => {}
            ScreenAction::StartGame => self.start_game(),
            ScreenAction::NewGame => self.screen = Screen::Setup,
        }
        // Mate, resignation and agreed draws end the game right here.
        self.close_ended_game();
    }

    fn on_exit(&mut self) {
        // A game that already ended this very frame still gets its
        // rating + PGN; anything still live is abandoned: the PGN
        // records `Result *` with `Termination "abandoned"` and no
        // rating changes (session decision).
        self.close_ended_game();
        let screen = std::mem::replace(&mut self.screen, Screen::Setup);
        match screen {
            Screen::Playing(session) if session.outcome.is_none() => {
                let report = finish_game(*session, &mut self.ratings, &self.paths);
                if let Some(note) = report.persistence_note {
                    // The window is closing; the note can no longer
                    // reach a GameOver screen, so it lands on stderr.
                    eprintln!("guzgan: {note}");
                }
            }
            other => self.screen = other,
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

/// Spawn the forwarder thread: poll the engine's event channel in
/// bounded [`FORWARD_POLL`] slices, forward each event into the
/// app-owned queue and request a repaint per message. Exits when the
/// engine's channel disconnects (engine exited) or the app side hung up.
fn spawn_forwarder(engine: Arc<Mutex<UciEngine>>, ctx: egui::Context, events: Sender<EngineEvent>) {
    thread::spawn(move || loop {
        // The lock is held only for the poll slice, never across a
        // send, so GUI-side engine commands wait at most FORWARD_POLL.
        let received = {
            let engine = engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            engine.events().recv_timeout(FORWARD_POLL)
        };
        match received {
            Ok(event) => {
                if events.send(event).is_err() {
                    break; // the app side is gone
                }
                // Wake the UI thread NOW, even if it was fully idle.
                ctx.request_repaint();
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    });
}

// ---------------------------------------------------------------------------
// Per-screen rendering (small free functions, no god methods)
// ---------------------------------------------------------------------------

/// What a screen wants the state machine to do after rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScreenAction {
    /// Nothing this frame.
    None,
    /// The Start Game button was clicked.
    StartGame,
    /// The GameOver screen's New Game button was clicked.
    NewGame,
}

/// What the player did on the Playing screen this frame.
#[derive(Clone, Debug, PartialEq)]
enum PlayingAction {
    /// Nothing this frame.
    None,
    /// The player completed a move on the board.
    MovePlayed(Move),
    /// The Flip Board icon was clicked.
    Flip,
    /// The Takeback icon was clicked.
    Takeback,
    /// The Resign icon was clicked.
    Resign,
    /// The Offer Draw icon was clicked.
    OfferDraw,
}

/// Header strip (outermost top panel): app name, phase, engine, player.
fn header_ui(ui: &mut Ui, engine_name: &str, player_name: &str, screen: &Screen) {
    egui::Panel::top("header").default_size(36.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.heading("GuzGan");
            ui.separator();
            let phase = match screen {
                Screen::Setup => "setup".to_owned(),
                Screen::Playing(session) => format!(
                    "playing {} as {}",
                    session.clock.time_control().label(),
                    color_name(session.player_color)
                ),
                Screen::GameOver(report) => {
                    format!("game over ({})", report.outcome.result_str())
                }
            };
            ui.label(phase);
            ui.separator();
            // Engine id name — the setup screen's engine display.
            ui.label(format!("engine: {engine_name}"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(format!("player: {player_name}"));
            });
        });
    });
}

/// The Setup screen: form panel + hints. CentralPanel is added LAST.
fn setup_ui(ui: &mut Ui, setup: &mut SetupState, ratings: &RatingSet) -> ScreenAction {
    let mut action = ScreenAction::None;
    egui::Panel::left("setup").default_size(300.0).show(ui, |ui| {
        ui.heading("New rated game");
        ui.separator();

        ui.label("Time control");
        for tc in TimeControl::ALL {
            ui.radio_value(&mut setup.tc, tc, tc.label());
        }
        ui.add_space(6.0);

        ui.label("Play as");
        ui.radio_value(&mut setup.player_color, Color::White, "White");
        ui.radio_value(&mut setup.player_color, Color::Black, "Black");
        ui.add_space(6.0);

        let (min, max) = setup.elo_bounds;
        ui.add(egui::Slider::new(&mut setup.max_elo, min..=max).text("Max engine rating"));
        ui.label(RichText::new(format!(
            "limits follow the engine's declared UCI_Elo bounds ({min} to {max})"
        )).weak());
        ui.add_space(6.0);

        ratings_ui(ui, ratings, setup.tc);
        ui.add_space(6.0);

        if let Some(error) = setup.error.as_deref() {
            ui.label(RichText::new(error).color(Color32::RED));
            ui.add_space(6.0);
        }
        if ui.button("Start Game").clicked() {
            action = ScreenAction::StartGame;
        }
    });
    egui::CentralPanel::default().show(ui, |ui| {
        ui.heading("GuzGan");
        ui.label(
            "Minimal rated chess: pick a time control, your color and the \
             engine's maximum rating, then play. Engine parameters live in \
             ~/.config/guzgan/config.toml; finished games are rated per \
             time control and saved as PGN.",
        );
    });
    action
}

/// The three per-time-control ratings; the selected control is bolded
/// and provisional ratings carry the `?` marker.
fn ratings_ui(ui: &mut Ui, ratings: &RatingSet, selected: TimeControl) {
    ui.label("Your ratings");
    egui::Grid::new("ratings").num_columns(2).show(ui, |ui| {
        for tc in TimeControl::ALL {
            let label = if tc == selected {
                RichText::new(tc.label()).strong()
            } else {
                RichText::new(tc.label())
            };
            ui.label(label);
            ui.label(rating_display(&ratings.get_or_default(tc)));
            ui.end_row();
        }
    });
}

/// The Playing screen: the side panel (clocks, engine facts, the icon
/// row, the status line) plus the interactive board. Panels go
/// outermost first; the CentralPanel board is added last.
fn playing_ui(ui: &mut Ui, session: &mut GameSession) -> PlayingAction {
    let mut action = PlayingAction::None;
    egui::Panel::left("playing_side").default_size(300.0).show(ui, |ui| {
        ui.heading("Playing");
        ui.label(format!(
            "{} vs {}",
            color_name(session.player_color),
            session.engine_name
        ));
        ui.separator();
        clocks_ui(ui, session);
        ui.separator();
        ui.label(format!(
            "time control: {}",
            session.clock.time_control().label()
        ));
        ui.label(format!("engine rating: {}", session.max_elo));
        ui.separator();
        icon_row_ui(ui, session, &mut action);
        if let Some(status) = session.status.as_deref() {
            ui.label(RichText::new(status).color(Color32::RED));
        }
    });
    egui::CentralPanel::default().show(ui, |ui| {
        match board::show(ui, &session.game, session.player_color, session.orientation) {
            BoardAction::MovePlayed(m) => action = PlayingAction::MovePlayed(m),
            BoardAction::None => {}
        }
    });
    action
}

/// Both clocks; the running side's is bolded while the game is live.
fn clocks_ui(ui: &mut Ui, session: &GameSession) {
    for color in [Color::White, Color::Black] {
        let running = session.clock.active() == color && session.outcome.is_none();
        let clock = RichText::new(clock_display(&session.clock.remaining(color))).size(24.0);
        let clock = if running { clock.strong() } else { clock.weak() };
        ui.horizontal(|ui| {
            ui.label(color_name(color));
            ui.label(clock);
        });
    }
}

/// The icon row: Flip Board (always), Takeback (the player's turn
/// only), Resign (always while live), Offer Draw (once the engine's
/// first evaluation arrived) — the registry SVGs as the button faces.
fn icon_row_ui(ui: &mut Ui, session: &GameSession, action: &mut PlayingAction) {
    ui.horizontal(|ui| {
        if icon_button(ui, pieces::icon_flip(), "Flip Board", true) {
            *action = PlayingAction::Flip;
        }
        if icon_button(ui, pieces::icon_takeback(), "Take back", session.takeback_available()) {
            *action = PlayingAction::Takeback;
        }
        if icon_button(ui, pieces::icon_resign(), "Resign", true) {
            *action = PlayingAction::Resign;
        }
        if icon_button(ui, pieces::icon_draw(), "Offer Draw", session.draw_offer_available()) {
            *action = PlayingAction::OfferDraw;
        }
    });
}

/// One icon button: the SVG scaled to [`ICON_BUTTON_PX`] with click
/// sensing, a tooltip, and a disabled look while `enabled` is false.
fn icon_button(ui: &mut Ui, image: Image<'static>, tooltip: &str, enabled: bool) -> bool {
    let widget = image
        .fit_to_exact_size(Vec2::splat(ICON_BUTTON_PX))
        .sense(Sense::click())
        .alt_text(tooltip);
    ui.add_enabled(enabled, widget).on_hover_text(tooltip).clicked()
}

/// The GameOver screen: the matching result SVG (or the text headline
/// for outcomes without one), the result and rating report, any
/// persistence note, and the way back to Setup.
fn game_over_ui(ui: &mut Ui, report: &Report) -> ScreenAction {
    let mut action = ScreenAction::None;
    egui::Panel::left("game_over_side").default_size(300.0).show(ui, |ui| {
        ui.heading("Game over");
        ui.label(format!("result: {}", report.outcome.result_str()));
        ui.label(format!("termination: {}", report.outcome.termination_str()));
        ui.label(format!("time control: {}", report.tc.label()));
        ui.separator();
        ui.label(format!("rating before: {}", rating_display(&report.rating_before)));
        ui.label(format!("rating after:  {}", rating_display(&report.rating_after)));
        ui.label(format!(
            "change: {}",
            rating_delta(&report.rating_before, &report.rating_after)
        ));
        ui.separator();
        if let Some(note) = report.persistence_note.as_deref() {
            ui.label(RichText::new(note).color(Color32::RED));
            ui.separator();
        }
        if ui.button("New Game").clicked() {
            action = ScreenAction::NewGame;
        }
    });
    egui::CentralPanel::default().show(ui, |ui| {
        let headline = outcome_headline(report.outcome, report.player_color);
        match result_symbol_kind(report.outcome) {
            Some(kind) => {
                ui.add(
                    result_symbol(kind)
                        .fit_to_exact_size(Vec2::splat(RESULT_SYMBOL_PX))
                        .alt_text(&headline),
                );
            }
            // Outcomes without a traced SVG fall back to text.
            None => {
                ui.label(RichText::new(headline.clone()).size(28.0).strong());
            }
        }
        ui.add_space(8.0);
        ui.label(headline);
    });
    action
}

// ---------------------------------------------------------------------------
// Tests — pure parts + the real mock engine, all headless (no window)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::time::Instant;

    use shakmaty::Square;

    use crate::game::chess_from_fen;

    /// Generous wait for one engine event (the mock replies instantly,
    /// so an expired wait means something is broken, not slow).
    const EVENT_WAIT: Duration = Duration::from_secs(10);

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
                rating_file: self.0.join("rating.json"),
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
    /// binary cargo built next to this test executable.
    fn mock_engine_command(extra_args: &str) -> String {
        let path = option_env!("CARGO_BIN_EXE_mock_engine")
            .map(str::to_owned)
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
        let mock = profile_dir.join("mock_engine");
        assert!(
            mock.is_file(),
            "mock engine binary not found at {} — cargo test builds it",
            mock.display()
        );
        mock.display().to_string()
    }

    /// The mock engine wrapped the way the app holds it.
    fn mock_engine(extra_args: &str) -> Arc<Mutex<UciEngine>> {
        let engine = UciEngine::spawn(&mock_engine_command(extra_args)).expect("mock spawns");
        Arc::new(Mutex::new(engine))
    }

    /// A session against a freshly spawned mock, under the given
    /// control, playing the given color at a 1500 max rating.
    fn mock_session(engine: &Arc<Mutex<UciEngine>>, player_color: Color, tc: TimeControl) -> GameSession {
        start_session(engine, &[], tc, player_color, 1500, "Adrian")
            .expect("the mock supports strength limiting")
    }

    /// Feed engine events into the session until the engine's reply is
    /// in — the turn is back to the player, or the game ended. Bounded,
    /// so a broken mock fails the test instead of hanging it.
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
                Ok(event) => session.on_engine_event(event),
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
        let engine = session
            .engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        engine
            .events()
            .recv_timeout(EVENT_WAIT)
            .expect("the mock engine replies")
    }

    /// The player completes a board-style move: the same legality query
    /// the board widget uses, then the session's move entry point.
    fn player_plays(session: &mut GameSession, from: Square, to: Square) {
        let m = session
            .game
            .move_from_to(from, to)
            .unwrap_or_else(|| panic!("no legal move {from:?} -> {to:?}"));
        session.on_player_move(m).expect("the board's move applies");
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

    // ---- effective_elo_bounds: declared bounds, fallback ----

    #[test]
    fn effective_elo_bounds_honor_a_declared_range() {
        // Act + Assert — whatever the engine declared is used verbatim.
        assert_eq!(effective_elo_bounds(Some((1400, 2600))), (1400, 2600));
    }

    #[test]
    fn effective_elo_bounds_fall_back_when_undeclared() {
        // Act + Assert — the documented Stockfish-shaped fallback.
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
    fn rating_display_marks_provisional_ratings_with_a_question_mark() {
        // Arrange — a fresh player (deviation 500 > 110) and an
        // established one (deviation 45 <= 110).
        let provisional = Glicko2::default();
        let established = Glicko2 { rating: 1512.6, deviation: 45.0, volatility: 0.09 };
        // Act + Assert — `?` marker for provisional, rounded plain
        // rating otherwise.
        assert_eq!(rating_display(&provisional), "1500 ?");
        assert_eq!(rating_display(&established), "1513");
    }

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
    fn the_rating_delta_line_is_signed_whole_numbers() {
        // Arrange — a provisional triple and two post-game results.
        let before = Glicko2 { rating: 1500.0, deviation: 500.0, volatility: 0.09 };
        let up = Glicko2 { rating: 1512.6, deviation: 300.0, volatility: 0.09 };
        let down = Glicko2 { rating: 1489.9, deviation: 300.0, volatility: 0.09 };
        // Act + Assert — rounded, explicit `+` for gains.
        assert_eq!(rating_delta(&before, &up), "+13");
        assert_eq!(rating_delta(&before, &down), "-10");
        assert_eq!(rating_delta(&before, &before), "+0");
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
    fn result_symbols_match_the_traced_set_and_fall_back_to_text() {
        // Act + Assert — the three traced outcomes show their SVG...
        assert_eq!(
            result_symbol_kind(GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Mate,
            }),
            Some(ResultKind::Mate)
        );
        assert_eq!(
            result_symbol_kind(GameOutcome::Win {
                winner: Color::Black,
                reason: WinReason::Mate,
            }),
            Some(ResultKind::Mate)
        );
        assert_eq!(
            result_symbol_kind(GameOutcome::Draw {
                reason: DrawReason::Stalemate,
            }),
            Some(ResultKind::Stalemate)
        );
        assert_eq!(
            result_symbol_kind(GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Timeout,
            }),
            Some(ResultKind::Timeout)
        );
        assert_eq!(
            result_symbol_kind(GameOutcome::Draw {
                reason: DrawReason::TimeoutInsufficientMaterial,
            }),
            Some(ResultKind::Timeout)
        );
        // ...every other outcome stays text.
        for outcome in [
            GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Resignation,
            },
            GameOutcome::Draw {
                reason: DrawReason::InsufficientMaterial,
            },
            GameOutcome::Draw {
                reason: DrawReason::ThreefoldRepetition,
            },
            GameOutcome::Draw {
                reason: DrawReason::FiftyMoveRule,
            },
            GameOutcome::Draw {
                reason: DrawReason::Agreed,
            },
            GameOutcome::Abandoned,
        ] {
            assert_eq!(result_symbol_kind(outcome), None, "{outcome:?}");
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
            "you won by checkmate"
        );
        assert_eq!(
            outcome_headline(
                GameOutcome::Win {
                    winner: Color::Black,
                    reason: WinReason::Mate,
                },
                white
            ),
            "you lost by checkmate"
        );
        assert_eq!(
            outcome_headline(
                GameOutcome::Win {
                    winner: Color::Black,
                    reason: WinReason::Timeout,
                },
                white
            ),
            "you lost on time"
        );
        assert_eq!(
            outcome_headline(
                GameOutcome::Win {
                    winner: Color::White,
                    reason: WinReason::Resignation,
                },
                Color::Black
            ),
            "you lost by resignation"
        );
        assert_eq!(
            outcome_headline(GameOutcome::Draw { reason: DrawReason::Stalemate }, white),
            "drawn by stalemate"
        );
        assert_eq!(
            outcome_headline(GameOutcome::Draw { reason: DrawReason::Agreed }, white),
            "drawn by agreement"
        );
        assert_eq!(outcome_headline(GameOutcome::Abandoned, white), "game abandoned");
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

    // ---- start flow against the real mock engine (no window opened) ----

    #[test]
    fn start_session_succeeds_and_clamps_the_rating_into_declared_bounds() {
        // Arrange — the default mock declares UCI_Elo 1320..=3190.
        let engine = mock_engine("");
        let options = [EngineOption {
            name: "Hash".to_owned(),
            value: "16".to_owned(),
        }];
        // Act — selections far outside the declared bounds clamp in.
        let high = start_session(
            &engine,
            &options,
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
            &options,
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
    fn start_session_refuses_an_engine_without_strength_limiting() {
        // Arrange — the mock with --no-limit-strength declares neither
        // strength option.
        let engine = mock_engine("--no-limit-strength");
        let options = [EngineOption {
            name: "Hash".to_owned(),
            value: "16".to_owned(),
        }];
        // Act
        let error = start_session(
            &engine,
            &options,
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

    #[test]
    fn a_refusal_keeps_setup_with_the_error_and_a_success_switches_screens() {
        // Arrange — the pure transition, fed the real refusal shape.
        let mut setup = SetupState::new((1320, 3190));
        setup.error = Some("an earlier error".to_owned());
        let refusal = Err(EngineError::StrengthLimitingUnsupported(
            "the engine does not support strength limiting".to_owned(),
        ));
        // Act
        let screen = setup.apply_start_result(refusal);
        // Assert — stays on Setup, the message surfaces.
        assert!(screen.is_none());
        assert_eq!(
            setup.error.as_deref(),
            Some("the engine does not support strength limiting")
        );
        // Act — a later success.
        let session = GameSession {
            game: GameState::new(),
            clock: Clock::new(TimeControl::Blitz3Plus2),
            player_color: Color::White,
            max_elo: 1500,
            engine_name: "MockGuzganEngine".to_owned(),
            player_name: "Adrian".to_owned(),
            engine: mock_engine(""),
            orientation: Orientation::White,
            standing_score: None,
            status: None,
            started_utc: SystemTime::now(),
            outcome: None,
            ticked_since_request: Duration::ZERO,
        };
        let screen = setup.apply_start_result(Ok(session));
        // Assert — switches to Playing and clears the error.
        assert!(matches!(screen, Some(Screen::Playing(_))));
        assert!(setup.error.is_none());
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

        // Act — the engine's opening arrives through the event channel.
        await_engine_reply(&mut session);

        // Assert — one ply on the board, Black (the player) to move,
        // and White (the engine) charged its measured thinking time
        // minus its increment.
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4"]);
        assert_eq!(session.game.turn(), Color::Black);
        let engine_left = session.clock.remaining(Color::White);
        let (base, increment) = (
            TimeControl::Blitz5Plus3.initial_time(),
            TimeControl::Blitz5Plus3.increment(),
        );
        assert!(engine_left <= base + increment, "at most base + increment");
        assert!(engine_left > base - Duration::from_secs(5), "the reply was near-instant");
        assert_eq!(session.clock.active(), Color::Black);

        // Act — the player answers; the engine's next request carries
        // both plies.
        player_plays(&mut session, Square::E7, Square::E5);
        await_engine_reply(&mut session);
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "e7e5", "g1f3"]);
    }

    #[test]
    fn a_falling_flag_ends_the_game_on_time() {
        // Arrange — a live 5+3 game, the player (White) to move.
        let dir = TempDir::new("flag");
        let engine = mock_engine("");
        let mut session = mock_session(&engine, Color::White, TimeControl::Blitz5Plus3);

        // Act — the whole base time elapses on White's clock in one tick.
        session.on_tick(TimeControl::Blitz5Plus3.initial_time());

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
        session.on_engine_event(next_event(&session));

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
        session.on_engine_event(EngineEvent::BestMove {
            uci: "e7e5".to_owned(),
            elapsed: Duration::ZERO,
        });

        // Assert — ignored: histories and turn unchanged.
        let uci: Vec<&str> = session.game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "e7e5"]);
        assert_eq!(session.game.turn(), Color::White);
        assert!(session.outcome.is_none());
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
        // No rated games yet: every control sits at the provisional
        // default.
        for tc in TimeControl::ALL {
            let rating = data.ratings.get_or_default(tc);
            assert_eq!(rating, Glicko2::default());
            assert!(rating.is_provisional());
        }
        // A second run loads the very same state from disk.
        let again = boot_load(&paths).expect("second run loads");
        assert_eq!(again.config, data.config);
        assert_eq!(again.ratings, data.ratings);
    }

    #[test]
    fn boot_load_reads_an_existing_rating_file() {
        // Arrange — first run creates the files; then a played rating
        // lands in rating.json exactly as the game flow will save it.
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
