//! Browser bootstrap and session-only chess app.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use eframe::egui::{self, Color32, RichText};
use shakmaty::{CastlingMode, Color, Move};
use wasm_bindgen::prelude::*;
use web_time::SystemTime;

use crate::board::{self, BoardAction, Orientation};
use crate::clock::{self, Clock, TimeControl};
use crate::config::{self, Config};
use crate::engine::web_client::{WebClientEvent, WebUciClient};
use crate::engine::{EngineClockTimes, EngineEvent, worker::WorkerTransport};
use crate::game::{GameOutcome, GameState};
use crate::rating::RatingCategory;
use crate::sound::SoundPlayer;
use crate::web_lifecycle::game_ready_transition;
use crate::web_results::{WebGameResult, WebSessionResults};

const WEB_POLL_INTERVAL: Duration = Duration::from_millis(50);
const LIVE_REPAINT: Duration = Duration::from_millis(100);
const FALLBACK_ELO_BOUNDS: (i64, i64) = (1320, 3190);

/// Owns the non-Send WebRunner for the lifetime of the browser UI.
#[wasm_bindgen]
pub struct WebHandle {
    runner: eframe::WebRunner,
}

#[wasm_bindgen]
impl WebHandle {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            runner: eframe::WebRunner::new(),
        }
    }

    /// Start eframe on the canvas supplied by the page.
    pub async fn start(&self, canvas: web_sys::HtmlCanvasElement) -> Result<(), JsValue> {
        self.runner
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(|creation_context| Ok(Box::new(WebApp::new(&creation_context.egui_ctx)))),
            )
            .await
    }

    /// Shut down the browser UI.
    pub fn destroy(&self) {
        self.runner.destroy();
    }
}

impl Default for WebHandle {
    fn default() -> Self {
        Self::new()
    }
}

thread_local! {
    static PAGE_HANDLE: RefCell<Option<Rc<WebHandle>>> = const { RefCell::new(None) };
}

/// WebRunner start is asynchronous; schedule it on the browser event loop
/// and retain its !Send owner beyond the initialization future.
#[wasm_bindgen(start)]
pub fn start_page() -> Result<(), JsValue> {
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| JsValue::from_str("browser document is unavailable"))?;
    let canvas = document
        .get_element_by_id("guzgan-canvas")
        .ok_or_else(|| JsValue::from_str("canvas #guzgan-canvas was not found"))?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;
    let status = document.get_element_by_id("startup-status");
    let handle = Rc::new(WebHandle::new());

    PAGE_HANDLE.with(|slot| {
        *slot.borrow_mut() = Some(Rc::clone(&handle));
    });

    wasm_bindgen_futures::spawn_local(async move {
        if let Err(error) = handle.start(canvas).await
            && let Some(status) = status
        {
            status.set_text_content(Some(&format!("GuzGan could not start: {error:?}")));
        }
    });

    Ok(())
}

struct WebGame {
    game: GameState,
    clock: Clock,
    player_color: Color,
    orientation: Orientation,
    max_elo: i64,
    elo_bounds: (i64, i64),
    adaptive_cap_enabled: bool,
    player_name: String,
    engine_name: String,
    started_utc: SystemTime,
    score: Option<(i32, Option<i32>)>,
    outcome: Option<GameOutcome>,
    result_recorded: bool,
    clock_started: bool,
    status: Option<String>,
}

struct WebApp {
    config: Option<Config>,
    engine: Option<WebUciClient<WorkerTransport>>,
    preview: GameState,
    game: Option<WebGame>,
    pending_game: Option<WebGame>,
    error: Option<String>,
    status: String,
    sound: SoundPlayer,
    time_control: TimeControl,
    player_color: Color,
    max_elo: i64,
    session_results: WebSessionResults,
    chess960: bool,
    previous_frame_time: Option<f64>,
}

impl WebApp {
    fn new(ctx: &egui::Context) -> Self {
        egui_extras::install_image_loaders(ctx);
        crate::style::apply(ctx);
        match Self::try_new() {
            Ok(app) => app,
            Err(error) => Self::failed(error),
        }
    }

    fn try_new() -> Result<Self, String> {
        let config = config::load_web_config().map_err(|error| error.to_string())?;
        let sound = SoundPlayer::new(config.sound);
        let transport = WorkerTransport::start().map_err(|error| error.to_string())?;
        let engine = WebUciClient::new(transport, &config.engine_options);
        Ok(Self {
            chess960: false,
            config: Some(config),
            engine: Some(engine),
            preview: GameState::new(),
            game: None,
            pending_game: None,
            error: None,
            status: "Loading the browser chess engine…".to_owned(),
            sound,
            time_control: TimeControl::Blitz3Plus2,
            player_color: Color::White,
            max_elo: 2000,
            session_results: WebSessionResults::default(),
            previous_frame_time: None,
        })
    }

    fn failed(error: String) -> Self {
        Self {
            config: None,
            engine: None,
            preview: GameState::new(),
            game: None,
            pending_game: None,
            error: Some(error.clone()),
            status: "The browser engine could not start.".to_owned(),
            sound: SoundPlayer::new(false),
            time_control: TimeControl::Blitz3Plus2,
            player_color: Color::White,
            max_elo: 2000,
            session_results: WebSessionResults::default(),
            chess960: false,
            previous_frame_time: None,
        }
    }

    fn handle_engine_events(&mut self, events: Vec<WebClientEvent>) {
        for event in events {
            match event {
                WebClientEvent::Ready => {
                    self.status = "Engine ready — choose a game.".to_owned();
                }
                WebClientEvent::GameReady => {
                    self.status = "Game started.".to_owned();
                    self.game = self.pending_game.take();
                    let request_opening = if let Some(game) = self.game.as_mut() {
                        let transition =
                            game_ready_transition(game.game.turn(), game.player_color);
                        game.clock_started = transition.start_clock;
                        transition.request_engine_move
                    } else {
                        false
                    };
                    if request_opening {
                        self.request_engine_move();
                    }
                }
                WebClientEvent::Engine(event) => self.handle_game_event(event),
                WebClientEvent::Error(message) => {
                    self.error = Some(message.clone());
                    self.status = "The engine connection failed.".to_owned();
                    self.pending_game = None;
                }
            }
        }
    }

    fn handle_game_event(&mut self, event: EngineEvent) {
        let engine_moved = {
            let Some(game) = self.game.as_mut() else {
                return;
            };
            match event {
                EngineEvent::Score { cp, mate } => {
                    game.score = Some((cp, mate));
                    false
                }
                EngineEvent::BestMove { uci, .. } => {
                    let engine_color = game.player_color.other();
                    if game.outcome.is_some() || game.game.turn() != engine_color {
                        false
                    } else {
                        match game.game.apply_uci(&uci) {
                            Ok(()) => {
                                game.clock.on_move_completed(engine_color);
                                game.clock_started = true;
                                game.score = None;
                                game.status = None;
                                game.outcome = game.game.outcome();
                                true
                            }
                            Err(error) => {
                                game.status =
                                    Some(format!("Engine returned an illegal move: {error}"));
                                false
                            }
                        }
                    }
                }
                _ => false,
            }
        };
        if engine_moved {
            self.sound.piece_moved();
        }
    }

    fn request_engine_move(&mut self) {
        let Some(game) = self.game.as_ref() else {
            return;
        };
        if game.outcome.is_some() || game.game.turn() == game.player_color {
            return;
        }
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        let move_list = game.game.uci_history().to_vec();
        let move_refs: Vec<&str> = move_list.iter().map(String::as_str).collect();
        let mode = game.game.castling_mode();
        let initial_fen =
            (mode == CastlingMode::Chess960).then(|| game.game.initial_fen());
        let increment_ms = game.clock.time_control().increment().as_millis() as u64;
        let times = EngineClockTimes {
            white_ms: game.clock.remaining(Color::White).as_millis() as u64,
            black_ms: game.clock.remaining(Color::Black).as_millis() as u64,
            white_increment_ms: increment_ms,
            black_increment_ms: increment_ms,
        };
        let movetime = self.config.as_ref().and_then(|config| {
            config.adaptive_engine_time_cap.then(|| {
                let (min_elo, max_elo) = engine.elo_bounds().unwrap_or(FALLBACK_ELO_BOUNDS);
                clock::adaptive_time_cap(
                    game.clock.time_control(),
                    game.clock.remaining(game.player_color.other()),
                    bounded_i32(game.max_elo),
                    bounded_i32(min_elo),
                    bounded_i32(max_elo),
                )
            })
        });
        if let Err(error) = engine.search(initial_fen.as_deref(), &move_refs, times, movetime) {
            if let Some(game) = self.game.as_mut() {
                game.status = Some(error);
            }
        }
    }

    fn start_game(&mut self) {
        self.sound.activate();
        if self.error.is_some() || self.pending_game.is_some() {
            return;
        }
        let game = if self.chess960 {
            let index = rand::random_range(0..960);
            match crate::game::chess960_from_scharnagl(index) {
                Ok(position) => GameState::from_position(position, CastlingMode::Chess960),
                Err(error) => {
                    self.error = Some(error.to_string());
                    return;
                }
            }
        } else {
            GameState::new()
        };
        let requested_elo = self.max_elo;
        let player_color = self.player_color;
        let player_name = self
            .config
            .as_ref()
            .map_or_else(|| "Player".to_owned(), |config| config.player_name.clone());
        let adaptive_cap_enabled = self
            .config
            .as_ref()
            .is_some_and(|config| config.adaptive_engine_time_cap);
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        let elo_bounds = engine.elo_bounds().unwrap_or(FALLBACK_ELO_BOUNDS);
        let engine_name = engine.engine_name().unwrap_or("Rodent IV").to_owned();
        let start_result = engine.start_game(requested_elo, self.chess960);
        let max_elo = match start_result {
            Ok(max_elo) => max_elo,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        self.pending_game = Some(WebGame {
            game,
            clock: Clock::new(self.time_control),
            player_color,
            orientation: Orientation::for_player(player_color),
            max_elo,
            elo_bounds,
            adaptive_cap_enabled,
            player_name,
            engine_name,
            started_utc: SystemTime::now(),
            score: None,
            outcome: None,
            result_recorded: false,
            clock_started: false,
            status: None,
        });
        self.status = "Preparing the new game…".to_owned();
    }

    fn apply_player_move(&mut self, movement: Move) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        if game.outcome.is_some() || game.game.turn() != game.player_color {
            return;
        }
        if let Err(error) = game.game.apply_move(movement) {
            game.status = Some(error.to_string());
            return;
        }
        game.clock_started = true;
        game.clock.on_move_completed(game.player_color);
        game.score = None;
        game.outcome = game.game.outcome();
        if game.outcome.is_none() {
            self.request_engine_move();
        }
    }

    fn tick_game(&mut self, elapsed: Duration) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        if game.outcome.is_some() || !game.clock_started {
            return;
        }
        game.clock.tick(elapsed);
        let active = game.clock.active();
        if game.clock.flag(active) {
            game.outcome = Some(GameOutcome::timeout(game.game.position(), active));
            if active != game.player_color {
                if let Some(engine) = self.engine.as_mut() {
                    let _ = engine.stop_search();
                }
            }
        }
    }

    fn show_setup(&mut self, ui: &mut egui::Ui) {
        ui.heading("New game");
        ui.horizontal(|ui| {
            ui.label("Time");
            for tc in TimeControl::ALL {
                ui.selectable_value(&mut self.time_control, tc, tc.label());
            }
        });
        ui.horizontal(|ui| {
            ui.label("Play as");
            ui.selectable_value(&mut self.player_color, Color::White, "White");
            ui.selectable_value(&mut self.player_color, Color::Black, "Black");
        });
        let config = self.config.as_ref();
        let bounds = self
            .engine
            .as_ref()
            .and_then(|engine| engine.elo_bounds())
            .unwrap_or(FALLBACK_ELO_BOUNDS);
        self.max_elo = clamp_elo(self.max_elo, bounds);
        ui.add(
            egui::Slider::new(&mut self.max_elo, bounds.0..=bounds.1)
                .text("Maximum engine Elo"),
        );
        if config.is_some_and(|config| config.chess960) {
            ui.checkbox(&mut self.chess960, "Chess960");
        }
        let can_start = self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.can_start_game());
        if ui
            .add_enabled(can_start && self.pending_game.is_none(), egui::Button::new("Play"))
            .clicked()
        {
            self.start_game();
        }
    }

    fn show_game(&mut self, ui: &mut egui::Ui) {
        let mut player_move = None;
        let mut start_new_game = false;
        {
            let Some(game) = self.game.as_mut() else {
                return;
            };
            ui.horizontal(|ui| {
                ui.label(clock_label(
                    game.clock.remaining(game.player_color.other()),
                    game.clock.active() == game.player_color.other(),
                ));
                if ui.button("Flip").clicked() {
                    game.orientation = game.orientation.flipped();
                }
                if ui.button("Take back").clicked() {
                    if let Err(error) = game.game.take_back(game.player_color) {
                        game.status = Some(error.to_string());
                    } else {
                        game.score = None;
                        game.status = Some("Move taken back.".to_owned());
                    }
                }
                if ui.button("Resign").clicked() && game.outcome.is_none() {
                    game.outcome = Some(GameOutcome::resignation(game.player_color));
                    if let Some(engine) = self.engine.as_mut() {
                        let _ = engine.stop_search();
                    }
                }
            });
            let action = board::show(
                ui,
                &game.game,
                game.player_color,
                game.orientation,
                false,
                None,
            );
            if let BoardAction::MovePlayed(movement) = action {
                player_move = Some(movement);
            }
            ui.horizontal(|ui| {
                ui.label(clock_label(
                    game.clock.remaining(game.player_color),
                    game.clock.active() == game.player_color,
                ));
                if let Some((cp, mate)) = game.score {
                    ui.label(match mate {
                        Some(mate) => format!("Engine evaluation: mate {mate}"),
                        None => format!("Engine evaluation: {cp:+} cp"),
                    });
                }
            });
            if let Some(outcome) = game.outcome {
                ui.colored_label(Color32::DARK_GREEN, format!("Game over: {}", outcome.result_str()));
                start_new_game = ui.button("New game").clicked();
            }
            if let Some(status) = &game.status {
                ui.colored_label(Color32::DARK_RED, status);
            }
        }
        if let Some(movement) = player_move {
            self.apply_player_move(movement);
        }
        self.record_finished_game();
        if start_new_game {
            self.record_finished_game();
            self.game = None;
        }
    }

    fn record_finished_game(&mut self) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        let Some(outcome) = game.outcome else {
            return;
        };
        if game.result_recorded {
            return;
        }

        game.result_recorded = true;
        self.session_results.record_game(WebGameResult {
            game: &game.game,
            started_utc: game.started_utc,
            player_name: &game.player_name,
            engine_name: &game.engine_name,
            player_color: game.player_color,
            time_control: game.clock.time_control(),
            selected_elo: game.max_elo,
            elo_bounds: game.elo_bounds,
            adaptive_cap_enabled: game.adaptive_cap_enabled,
            outcome: Some(outcome),
        });
    }

    fn show_session_results(&self, ui: &mut egui::Ui) {
        ui.separator();
        ui.label(format!(
            "This page session: {} PGN record(s)",
            self.session_results.records().len()
        ));
        let ratings = self.session_results.ratings();
        ui.horizontal_wrapped(|ui| {
            for (category, label) in [
                (RatingCategory::StandardBlitz, "Standard Blitz"),
                (RatingCategory::StandardRapid, "Standard Rapid"),
                (RatingCategory::Chess960Blitz, "Chess960 Blitz"),
                (RatingCategory::Chess960Rapid, "Chess960 Rapid"),
            ] {
                ui.label(format!(
                    "{label}: {:.0}",
                    ratings.get_category_or_default(category).rating
                ));
            }
        });
        if !self.session_results.records().is_empty() {
            egui::CollapsingHeader::new("Session PGNs")
                .show(ui, |ui| {
                    for (index, record) in self.session_results.records().iter().enumerate() {
                        ui.label(format!("Game {}", index + 1));
                        ui.monospace(record.to_pgn());
                        ui.separator();
                    }
                });
        }
    }
}

impl eframe::App for WebApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let time = ctx.input(|input| input.time);
        let elapsed = self.previous_frame_time.replace(time).map_or(Duration::ZERO, |last| {
            let seconds = (time - last).max(0.0);
            Duration::from_secs_f64(seconds.min(86_400.0))
        });
        let events = self
            .engine
            .as_mut()
            .map(|engine| engine.poll())
            .unwrap_or_default();
        self.handle_engine_events(events);
        self.tick_game(elapsed);
        self.record_finished_game();

        let engine_pending = self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.requires_polling());
        let game_live = self.game.as_ref().is_some_and(|game| game.outcome.is_none());
        if engine_pending || game_live || self.pending_game.is_some() {
            ctx.request_repaint_after(if game_live {
                LIVE_REPAINT
            } else {
                WEB_POLL_INTERVAL
            });
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.heading("GuzGan");
                ui.label(&self.status);
                if let Some(error) = &self.error {
                    ui.colored_label(Color32::DARK_RED, error);
                }
                ui.separator();
                if self.game.is_some() {
                    self.show_game(ui);
                } else {
                    self.show_setup(ui);
                    board::show_position(
                        ui,
                        self.preview.position(),
                        None,
                        Orientation::White,
                    );
                }
                self.show_session_results(ui);
            });
        });
    }
}

fn bounded_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn clamp_elo(value: i64, bounds: (i64, i64)) -> i64 {
    if value < bounds.0 {
        bounds.0
    } else if value > bounds.1 {
        bounds.1
    } else {
        value
    }
}

fn clock_label(remaining: Duration, active: bool) -> RichText {
    let display = clock_label_text(remaining);
    let text = if active {
        RichText::new(display).strong()
    } else {
        RichText::new(display)
    };
    text.size(20.0)
}

fn clock_label_text(remaining: Duration) -> String {
    let seconds = remaining.as_secs_f64();
    if seconds < 10.0 {
        format!(
            "{}:{:02}.{}",
            (seconds / 60.0) as u64,
            (seconds % 60.0) as u64,
            ((seconds % 1.0) * 10.0) as u64
        )
    } else {
        format!("{}:{:02}", remaining.as_secs() / 60, remaining.as_secs() % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_elo_clamp_handles_normal_and_reversed_bounds_without_panicking() {
        assert_eq!(clamp_elo(5000, (1000, 2500)), 2500);
        assert_eq!(clamp_elo(500, (1000, 2500)), 1000);
        assert_eq!(clamp_elo(1200, (2000, 1000)), 2000);
    }

    #[test]
    fn clock_labels_keep_tenths_near_flag_fall() {
        assert_eq!(clock_label_text(Duration::from_millis(9_450)), "0:09.4");
        assert_eq!(clock_label_text(Duration::from_secs(60)), "1:00");
    }
}
