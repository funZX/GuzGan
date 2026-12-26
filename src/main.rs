#![cfg_attr(
    all(target_os = "windows", not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]

//! GuzGan — minimal rated chess training application (UCI engine + egui).
//!
//! Binary bootstrap: resolve the XDG config/games paths, load or create
//! the default config, then spawn and handshake the engine — every
//! failure along the way becomes data for a simple error UI
//! ([`ErrorApp`]) shown inside a normal window, never a panic. The GUI's
//! SVG image loaders are installed inside eframe's app-creator closure
//! (they need the egui context), exactly once at boot; every visual asset
//! is compile-time-embedded, so the executable stays self-contained. On
//! a fully successful boot the closure hands over to the real
//! application state machine, [`GuiApp`](app::GuiApp).

mod app;
// Keep the baseline board helpers as supported module APIs; the app uses
// their responsive variants for its current layout.
#[allow(dead_code)]
mod board;
mod clock;
mod config;
mod engine;
mod game;
mod pieces;
mod pgn;
mod polyglot;
mod rating;
mod root_pointer;
mod sound;
mod style;

use eframe::egui;
use std::sync::Arc;

use app::{boot_load, resolve_boot_paths, Boot, BootPaths, GuiApp, ReadyBoot};
use config::WindowState;
use engine::UciEngine;
use polyglot::PolyglotBook;

/// Fixed custom titlebar and southeast grip, in logical points.
const WINDOW_CHROME_HEIGHT_PX: f32 =
    style::TITLEBAR_HEIGHT_PX + app::RESIZE_GRIP_SIZE_PX;
const BOARD_TARGET_PX: f32 = 8.0 * board::MAX_SQUARE_PX;
const WINDOW_CONTENT_SIZE: [f32; 2] = [
    BOARD_TARGET_PX,
    BOARD_TARGET_PX + style::ICON_BUTTON_PX,
];
/// Initial size snugly fits the board, toolbar, and fixed-height chrome.
const WINDOW_INNER_SIZE: [f32; 2] = [
    WINDOW_CONTENT_SIZE[0],
    WINDOW_CONTENT_SIZE[1] + WINDOW_CHROME_HEIGHT_PX,
];

fn main() -> eframe::Result {
    // Framework diagnostics on demand: `RUST_LOG=eframe=debug,winit=debug`
    // traces the window lifecycle (incl. the close flow) to stderr.
    // Without RUST_LOG this is a no-op — GuzGan itself logs nothing.
    init_diag_logging();

    // Boot before the window: paths, config, ratings and the engine
    // handshake need no GUI, and doing them here keeps the app-creator
    // closure infallible. Nothing in this sequence may panic — every
    // Result becomes the error UI's message instead.
    let boot = prepare_boot();
    let window_state = match &boot {
        Boot::Ready(ready) => ready.config.window,
        Boot::Failed(_) => None,
    };
    let native_options = native_options(window_state);
    eframe::run_native("guzgan", native_options, Box::new(move |cc| {
        Ok(build_app(boot, cc))
    }))
}

/// Native startup geometry derived from persisted logical-point settings.
/// A separate value keeps the scale/position policy testable without a GUI.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StartupViewportOptions {
    inner_size: [f32; 2],
    outer_position: Option<[f32; 2]>,
    centered: bool,
}

fn startup_viewport_options(window: Option<WindowState>) -> StartupViewportOptions {
    match window {
        Some(state) => StartupViewportOptions {
            inner_size: startup_inner_size(state.scale),
            outer_position: Some([
                state.outer_position[0] as f32,
                state.outer_position[1] as f32,
            ]),
            centered: false,
        },
        None => StartupViewportOptions {
            inner_size: WINDOW_INNER_SIZE,
            outer_position: None,
            centered: true,
        },
    }
}

/// Scale only the board and toolbar content. The titlebar and resize grip
/// remain fixed logical-point chrome at every saved scale.
fn startup_inner_size(scale: f32) -> [f32; 2] {
    [
        WINDOW_CONTENT_SIZE[0] * scale,
        WINDOW_CONTENT_SIZE[1] * scale + WINDOW_CHROME_HEIGHT_PX,
    ]
}

fn native_options(window: Option<WindowState>) -> eframe::NativeOptions {
    let startup = startup_viewport_options(window);
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(startup.inner_size)
        .with_resizable(true)
        .with_decorations(false)
        .with_transparent(false)
        .with_title("GuzGan");
    if let Some(position) = startup.outer_position {
        viewport = viewport.with_position(position);
    }

    eframe::NativeOptions {
        centered: startup.centered,
        viewport,
        ..Default::default()
    }
}

/// Minimal stderr logger for the [`log`] facade, installed only when
/// `RUST_LOG` is present in the environment. It enables framework and
/// engine-timing diagnostics without adding output to normal launches.
static DIAG_LOGGER: DiagLogger = DiagLogger;

struct DiagLogger;

impl log::Log for DiagLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("[{:5}] {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

/// Rough `RUST_LOG` parsing: any `debug`/`trace` token enables that
/// level globally, anything else enables `info`. Per-module filters are
/// not honored — framework logs are the only producers anyway.
fn init_diag_logging() {
    let Ok(spec) = std::env::var("RUST_LOG") else {
        return;
    };
    let level = if spec.contains("trace") {
        log::LevelFilter::Trace
    } else if spec.contains("debug") {
        log::LevelFilter::Debug
    } else {
        log::LevelFilter::Info
    };
    if log::set_logger(&DIAG_LOGGER).is_ok() {
        log::set_max_level(level);
    }
}

/// Run the pre-window boot sequence; failures become [`Boot::Failed`] so
/// the window still opens and shows what went wrong.
fn prepare_boot() -> Boot {
    let launch_dir = std::env::current_dir().ok();
    let paths: BootPaths = match resolve_boot_paths() {
        Ok(paths) => paths,
        Err(error) => return Boot::Failed(error.to_string()),
    };
    let data = match boot_load(&paths) {
        Ok(data) => data,
        Err(error) => {
            return Boot::Failed(format!(
                "{error}\nConfiguration file: {}",
                paths.config_file.display()
            ));
        }
    };
    let engine = match UciEngine::spawn_with_options(
        &data.config.engine_command,
        &data.config.engine_options,
    ) {
        Ok(engine) => engine,
        Err(error) => {
            return Boot::Failed(format!(
                "{error}\nConfiguration file: {}",
                paths.config_file.display()
            ));
        }
    };
    let opening_book = if data.config.polyglot_book_enabled {
        let book_path = launch_dir
            .as_deref()
            .map(|directory| {
                config::resolve_launch_relative_path(&data.config.polyglot_book_path, directory)
            })
            .unwrap_or_else(|| data.config.polyglot_book_path.clone());
        match PolyglotBook::load(&book_path) {
            Ok(book) => Some(Arc::new(book)),
            Err(error) => {
                log::warn!(
                    "could not load opening book `{}`: {error}; continuing without it",
                    book_path.display()
                );
                None
            }
        }
    } else {
        None
    };
    // The engine's `id name` is not carried into the app: the PGN
    // headers take it from each session, where `start_session` records
    // it fresh at game start.
    Boot::Ready(Box::new(ReadyBoot {
        config: data.config,
        ratings: data.ratings,
        engine,
        opening_book,
        paths,
    }))
}

/// Pick the app the window runs: the real state machine on a fully
/// successful boot, otherwise the error UI carrying the message. The
/// GuzGan theme (`style.rs` — the `design/style.html` tokens) is applied
/// once here, before either app paints.
fn build_app(boot: Boot, cc: &eframe::CreationContext<'_>) -> Box<dyn eframe::App> {
    style::apply(&cc.egui_ctx);
    match boot {
        Boot::Ready(ready) => Box::new(GuiApp::new(*ready, cc)),
        Boot::Failed(message) => Box::new(ErrorApp::new(message)),
    }
}

/// The simple fatal-error UI: one window, one message, one hint. Shown
/// when the boot sequence failed — GuzGan never panics its way out of a
/// startup problem.
struct ErrorApp {
    message: String,
    titlebar_drag: app::TitlebarDragState,
    root_pointer: root_pointer::RootPointerQuery,
}

impl ErrorApp {
    fn new(message: String) -> Self {
        Self {
            message,
            titlebar_drag: app::TitlebarDragState::default(),
            root_pointer: root_pointer::RootPointerQuery::default(),
        }
    }
}

impl eframe::App for ErrorApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        style::opaque_clear_color()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let root_pointer = self
            .root_pointer
            .pointer(ui.ctx().input(|input| input.pixels_per_point()));
        app::titlebar_panel(ui, &mut self.titlebar_drag, root_pointer);
        app::resize_grip_panel(ui);
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("GuzGan could not start");
            ui.separator();
            ui.label(egui::RichText::new(self.message.as_str()).color(egui::Color32::RED));
            ui.separator();
            ui.label(
                "Fix the problem and start GuzGan again. Install a UCI engine and set \
                 engine_command to its executable in the platform-specific config file. \
                 The maximum Elo is selected in the New Game popup. Rated play requires \
                 the engine to declare UCI_LimitStrength and UCI_Elo.",
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_viewport_disables_transparency_at_creation() {
        assert_eq!(native_options(None).viewport.transparent, Some(false));
    }

    #[test]
    fn error_app_clear_color_is_opaque_paper() {
        let app = ErrorApp::new("test failure".to_owned());
        assert_eq!(
            <ErrorApp as eframe::App>::clear_color(&app, &egui::Visuals::light()),
            style::opaque_clear_color()
        );
    }

    #[test]
    fn startup_viewport_options_keep_centered_baseline_without_saved_state() {
        let startup = startup_viewport_options(None);

        assert_eq!(startup.inner_size, [768.0, 876.0]);
        assert_eq!(
            startup,
            StartupViewportOptions {
                inner_size: WINDOW_INNER_SIZE,
                outer_position: None,
                centered: true,
            }
        );
    }

    #[test]
    fn startup_viewport_options_scale_size_and_restore_outer_position() {
        assert_eq!(
            startup_viewport_options(Some(WindowState {
                scale: 0.75,
                outer_position: [-1920, 80],
            })),
            StartupViewportOptions {
                // Board and toolbar scale while the 36pt titlebar and
                // 20pt grip remain fixed, with no extra margins.
                inner_size: [576.0, 671.0],
                outer_position: Some([-1920.0, 80.0]),
                centered: false,
            }
        );
    }
}
