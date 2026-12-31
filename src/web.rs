//! Browser bootstrap and WebAssembly chess app.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use eframe::egui;
use shakmaty::CastlingMode;
use wasm_bindgen::prelude::*;

use crate::board::{self, BoardAction};
use crate::config::{self, Config};
use crate::engine::web_client::{WebClientEvent, WebUciClient};
use crate::engine::worker::WorkerTransport;
use crate::engine::EngineEvent;
use crate::rodent::PersonalitySelection;
use crate::sound::SoundPlayer;
use crate::style;
use crate::ui_flow::{
    Flow as GenericFlow, Overlay, ResultPopup, ReviewState, Screen as GenericScreen,
    ToolbarAction, clamp_elo, effective_elo_bounds, engine_display_name, glicko_slider_bounds,
    glicko_to_fide, review_key_action,
};
use crate::ui_widgets::{
    PopupClick, flow_board_ui, result_popup_ui, setup_popup_ui, setup_rating_rows,
    personality_popup_ui, toolbar_panel_ui,
};
use crate::web_layout;
use crate::web_lifecycle::game_ready_transition;
use crate::web_results::WebSessionResults;
use crate::web_session::{WebGameSession, WebSessionSetup};

const WEB_POLL_INTERVAL: Duration = Duration::from_millis(50);
const LIVE_REPAINT: Duration = Duration::from_millis(100);
const FALLBACK_ELO_BOUNDS: (i64, i64) = (1320, 3190);

type Screen = GenericScreen<WebGameSession>;
type Flow = GenericFlow<WebGameSession>;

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
        match handle.start(canvas).await {
            Ok(()) => {
                if let Some(status) = status {
                    status.set_text_content(None);
                }
            }
            Err(error) => {
                if let Some(status) = status {
                    status.set_text_content(Some(&format!("GuzGan could not start: {error:?}")));
                }
            }
        }
    });

    Ok(())
}

struct WebApp {
    config: Option<Config>,
    engine: Option<WebUciClient<WorkerTransport>>,
    pending_game: Option<WebGameSession>,
    flow: Flow,
    /// Session-only profile selection supplied by the engine handshake.
    personality_selection: Option<PersonalitySelection>,
    sound: SoundPlayer,
    session_results: WebSessionResults,
    chess960_enabled: bool,
    previous_frame_time: Option<f64>,
}

impl WebApp {
    fn new(ctx: &egui::Context) -> Self {
        egui_extras::install_image_loaders(ctx);
        style::apply(ctx);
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
            chess960_enabled: config.chess960,
            config: Some(config),
            engine: Some(engine),
            pending_game: None,
            flow: Flow::new(FALLBACK_ELO_BOUNDS),
            personality_selection: None,
            sound,
            session_results: WebSessionResults::default(),
            previous_frame_time: None,
        })
    }

    fn failed(error: String) -> Self {
        let mut flow = Flow::new(FALLBACK_ELO_BOUNDS);
        flow.overlay = Overlay::Setup;
        flow.setup.error = Some(error);
        Self {
            config: None,
            engine: None,
            pending_game: None,
            flow,
            personality_selection: None,
            sound: SoundPlayer::new(false),
            session_results: WebSessionResults::default(),
            chess960_enabled: false,
            previous_frame_time: None,
        }
    }

    fn engine_became_ready(&mut self) {
        let bounds = self
            .engine
            .as_ref()
            .map(|engine| effective_elo_bounds(engine.elo_bounds()))
            .unwrap_or(FALLBACK_ELO_BOUNDS);
        self.flow.setup.elo_bounds = bounds;
        self.flow.setup.selected_glicko = clamp_elo(
            self.flow.setup.selected_glicko,
            glicko_slider_bounds(bounds),
        );
        let configured_personality = self
            .config
            .as_ref()
            .and_then(|config| {
                config
                    .engine_options
                    .iter()
                    .find(|option| option.name.eq_ignore_ascii_case("Personality"))
            })
            .map(|option| option.value.as_str());
        let declaration = self
            .engine
            .as_ref()
            .and_then(|engine| engine.option_declaration("Personality"));
        self.personality_selection = Some(PersonalitySelection::new(
            declaration,
            configured_personality,
        ));
    }

    fn handle_engine_events(&mut self, events: Vec<WebClientEvent>) {
        for event in events {
            match event {
                WebClientEvent::Ready => self.engine_became_ready(),
                WebClientEvent::GameReady => self.finish_web_start(),
                WebClientEvent::Engine(event) => self.handle_game_event(event),
                WebClientEvent::Error(message) => self.handle_engine_error(message),
            }
        }
    }

    fn finish_web_start(&mut self) {
        let Some(mut session) = self.pending_game.take() else {
            return;
        };
        let transition = game_ready_transition(session.game.turn(), session.player_color);
        session.on_game_ready(transition);
        self.flow.setup.starting = false;
        self.flow.apply_start_result(Ok(session));
    }

    fn handle_game_event(&mut self, event: EngineEvent) {
        let engine_moved = match self.flow.playing_session_mut() {
            Some(session) => {
                let is_game_event = matches!(
                    &event,
                    EngineEvent::BestMove { .. } | EngineEvent::Score { .. }
                );
                is_game_event && session.on_engine_event(event)
            }
            None => false,
        };
        if engine_moved {
            self.sound.piece_moved();
        }
    }

    fn handle_engine_error(&mut self, message: String) {
        self.pending_game = None;
        self.flow.setup.starting = false;
        self.flow.setup.error = Some(message.clone());
        if let Some(session) = self.flow.playing_session_mut() {
            session.status = Some(message);
        }
    }

    fn start_web_game(&mut self) {
        self.sound.activate();
        if self.flow.setup.starting {
            return;
        }
        let tc = self.flow.setup.tc;
        let player_color = self.flow.setup.player_color;
        let game = self.flow.selected_start.clone();
        let player_name = self
            .config
            .as_ref()
            .map_or_else(|| "Player".to_owned(), |config| config.player_name.clone());
        let adaptive_engine_time_cap = self
            .config
            .as_ref()
            .is_some_and(|config| config.adaptive_engine_time_cap);
        let chess960 = game.castling_mode() == CastlingMode::Chess960;
        let personality = self
            .personality_selection
            .as_ref()
            .and_then(PersonalitySelection::committed);

        let Some(engine) = self.engine.as_mut() else {
            self.flow.setup.error = Some("the browser engine is unavailable".to_owned());
            return;
        };
        let bounds = effective_elo_bounds(engine.elo_bounds());
        let selected_glicko = self.flow.setup.selected_glicko;
        let requested_elo = clamp_elo(glicko_to_fide(selected_glicko), bounds);
        let engine_name = engine_display_name(engine.engine_name());
        match engine.start_game(requested_elo, chess960, personality) {
            Ok(max_elo) => {
                self.pending_game = Some(WebGameSession::new(WebSessionSetup {
                    game,
                    tc,
                    player_color,
                    max_elo,
                    selected_glicko,
                    elo_bounds: bounds,
                    adaptive_engine_time_cap,
                    player_name,
                    engine_name,
                }));
                self.flow.setup.elo_bounds = bounds;
                self.flow.setup.selected_glicko = selected_glicko;
                self.flow.setup.error = None;
                self.flow.setup.starting = true;
            }
            Err(error) => {
                self.flow.setup.starting = false;
                self.flow.setup.error = Some(error);
            }
        }
    }

    fn sync_engine_search(&mut self) {
        let Some(session) = self.flow.playing_session_mut() else {
            return;
        };
        let Some(request) = session.take_engine_search_request() else {
            return;
        };
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        let move_refs: Vec<&str> = request.moves.iter().map(String::as_str).collect();
        if let Err(error) = engine.search(
            request.initial_fen.as_deref(),
            &move_refs,
            request.times,
            request.movetime,
            request.allow_own_book,
        ) && let Some(session) = self.flow.playing_session_mut()
        {
            session.status = Some(format!("could not ask the engine to move: {error}"));
        }
    }

    fn close_ended_game(&mut self) {
        let ended = matches!(
            &self.flow.screen,
            Screen::Playing(session) if session.outcome.is_some()
        );
        if !ended {
            return;
        }
        let screen = std::mem::replace(&mut self.flow.screen, Screen::Start);
        let session = match screen {
            Screen::Playing(session) if session.outcome.is_some() => *session,
            other => {
                self.flow.screen = other;
                return;
            }
        };
        let mut session = session;
        session.record_finished(&mut self.session_results);
        let review = ReviewState::from_session(&session);
        let outcome = session
            .outcome
            .expect("finished sessions carry an outcome");
        let popup = ResultPopup {
            outcome,
            player_color: session.player_color,
            persistence_note: None,
        };
        self.flow.game_ended(review, popup);
        if let Some(engine) = self.engine.as_mut() {
            let _ = engine.stop_search();
        }
    }

    fn tick_active_game(&mut self, elapsed: Duration) {
        if let Some(session) = self.flow.playing_session_mut() {
            session.on_tick(elapsed);
        }
    }
}

impl eframe::App for WebApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        web_layout::CANVAS_CLEAR_COLOR
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let time = ctx.input(|input| input.time);
        let elapsed = self
            .previous_frame_time
            .replace(time)
            .map_or(Duration::ZERO, |last| {
                let seconds = (time - last).max(0.0);
                Duration::from_secs_f64(seconds.min(86_400.0))
            });
        let events = self
            .engine
            .as_mut()
            .map(|engine| engine.poll())
            .unwrap_or_default();
        self.handle_engine_events(events);
        self.tick_active_game(elapsed);
        self.close_ended_game();
        self.sync_engine_search();

        let engine_pending = self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.requires_polling());
        let game_live = matches!(
            &self.flow.screen,
            Screen::Playing(session) if session.outcome.is_none()
        );
        if engine_pending
            || game_live
            || self.pending_game.is_some()
            || self.flow.setup.starting
        {
            ctx.request_repaint_after(if game_live && !engine_pending {
                LIVE_REPAINT
            } else {
                WEB_POLL_INTERVAL
            });
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let viewport = ui.ctx().input(|input| input.viewport().clone());
        let viewport_size = viewport
            .inner_rect
            .map(|rect| rect.size())
            .unwrap_or_else(|| ui.available_size());
        let layout = web_layout::web_content_layout(viewport_size.x, viewport_size.y);
        let scale = layout.fit.scale;

        // Review keyboard shortcuts, matching the native shell.
        if matches!(self.flow.overlay, Overlay::None)
            && matches!(self.flow.screen, Screen::Review(_))
            && let Some(action) = ui.input(|input| {
                review_key_action(
                    input.key_pressed(egui::Key::ArrowLeft),
                    input.key_pressed(egui::Key::ArrowRight),
                )
            })
        {
            self.flow.apply_toolbar(action);
            ui.ctx().request_repaint();
        }

        let surface = egui::Rect::from_min_size(
            egui::pos2(layout.min[0], layout.min[1]),
            egui::vec2(layout.fit.target_width, layout.fit.target_height),
        );
        ui.painter().rect_filled(surface, 0.0, style::BG);

        let chess960_enabled = self.chess960_enabled;
        let mut toolbar: Option<ToolbarAction> = None;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(surface)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                toolbar = toolbar_panel_ui(
                    ui,
                    &self.flow.screen,
                    scale,
                    chess960_enabled,
                    self.personality_selection.as_ref(),
                );
            },
        );
        if let Some(action) = toolbar {
            self.flow.apply_toolbar(action);
        }

        let board_rect = egui::Rect::from_min_size(
            egui::pos2(surface.left(), surface.top() + layout.fit.toolbar_height),
            egui::vec2(layout.fit.target_width, layout.fit.board_extent),
        );
        let mut board_action = BoardAction::None;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(board_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                board_action = flow_board_ui(
                    ui,
                    &self.flow.screen,
                    &self.flow.selected_start,
                    board::MAX_SQUARE_PX * scale,
                );
            },
        );
        if self.flow.apply_board_action(board_action) {
            ui.ctx().request_repaint();
        }
        self.close_ended_game();
        self.sync_engine_search();

        let overlay = self.flow.overlay.clone();
        let mut popup = PopupClick::None;
        match overlay {
            Overlay::Setup => {
                let ratings = setup_rating_rows(
                    self.session_results.ratings(),
                    self.flow.selected_start.castling_mode(),
                );
                popup = setup_popup_ui(ui, &mut self.flow.setup, ratings);
            }
            Overlay::Personality => {
                if let Some(selection) = self.personality_selection.as_mut()
                    && !selection.supported().is_empty()
                {
                    popup = personality_popup_ui(ui, selection, viewport_size);
                } else {
                    self.flow.dismiss_personality();
                }
            }
            Overlay::Result(data) => {
                if result_popup_ui(ui, &data) {
                    popup = PopupClick::Ok;
                }
            }
            Overlay::None => {}
        }
        match popup {
            PopupClick::None => {}
            PopupClick::Cancel => self.flow.cancel_setup(),
            PopupClick::Play => self.start_web_game(),
            PopupClick::Ok => self.flow.dismiss_result(),
            PopupClick::PersonalityCancel => {
                if let Some(selection) = self.personality_selection.as_mut() {
                    selection.cancel();
                }
                self.flow.dismiss_personality();
            }
            PopupClick::PersonalityOk => {
                if let Some(selection) = self.personality_selection.as_mut() {
                    selection.commit();
                }
                self.flow.dismiss_personality();
            }
        }
    }
}
