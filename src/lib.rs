//! Browser-facing WebAssembly bootstrap.
//!
//! The desktop executable continues to use `src/main.rs`; the `cdylib`
//! exposes the eframe WebRunner handle for the page's canvas.

#[cfg(target_arch = "wasm32")]
#[path = "config.rs"]
mod config;

#[cfg(target_arch = "wasm32")]
#[path = "board.rs"]
mod board;

#[cfg(target_arch = "wasm32")]
#[path = "layout.rs"]
mod layout;

#[cfg(target_arch = "wasm32")]
#[path = "ui_flow.rs"]
mod ui_flow;

#[cfg(target_arch = "wasm32")]
#[path = "ui_widgets.rs"]
mod ui_widgets;

#[cfg(target_arch = "wasm32")]
#[path = "app_flow.rs"]
mod app_flow;

#[cfg(target_arch = "wasm32")]
#[path = "web_layout.rs"]
mod web_layout;

#[cfg(any(target_arch = "wasm32", test))]
#[path = "clock.rs"]
mod clock;

#[cfg(any(target_arch = "wasm32", test))]
#[path = "game.rs"]
mod game;

#[cfg(target_arch = "wasm32")]
#[path = "design.rs"]
mod design;

#[cfg(target_arch = "wasm32")]
#[path = "rodent.rs"]
mod rodent;

#[cfg(target_arch = "wasm32")]
#[path = "style.rs"]
mod style;

#[cfg(target_arch = "wasm32")]
#[path = "session_core.rs"]
mod session_core;

#[cfg(any(target_arch = "wasm32", test))]
#[path = "pgn.rs"]
mod pgn;

#[cfg(any(target_arch = "wasm32", test))]
#[path = "rating.rs"]
mod rating;

#[cfg(any(target_arch = "wasm32", test))]
#[path = "session_results.rs"]
mod session_results;

#[cfg(target_arch = "wasm32")]
#[path = "web_session.rs"]
mod web_session;

#[cfg(target_arch = "wasm32")]
#[path = "sound.rs"]
mod sound;

#[cfg(target_arch = "wasm32")]
pub use config::{Config, ConfigError, EngineOption, WindowState, load_web_config};

#[cfg(target_arch = "wasm32")]
#[path = "engine.rs"]
pub mod engine;

#[cfg(target_arch = "wasm32")]
pub mod web;
