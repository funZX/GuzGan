---
source: Official docs (docs.rs/eframe 0.38.1 trait.App; egui 0.38.1 context.rs doc comments; emilk/egui CHANGELOG 0.34/0.37)
library: egui / eframe
package: eframe
topic: background threads (UCI engine process), mpsc channels polled per frame, repaint-on-message, periodic file saving
fetched: 2026-12-22
official_docs: https://docs.rs/egui/0.38.1/egui/struct.Context.html
tech_stack: Rust, std::sync::mpsc, spawned engine subprocess
---

# Background threads & the UI (egui 0.38.1)

## Official facts
- `egui::Context` is **`Clone + Send + Sync`** (an `Arc` inside; cheap to clone). CHANGELOG 0.34: "`Context` can still be useful … since they implement `Clone` and can be sent to other threads so you can call `.request_repaint` on them." (0.37 kept it Send+Sync even with wasm threads.)
- `App::ui` docs: "The `egui::Ui::ctx` can be cloned and saved if you like. To force a repaint, call `egui::Context::request_repaint` at any time (**e.g. from another thread**)."
- `Context::request_repaint` docs: "If called from **outside the UI thread, the UI thread will wake up and run**, provided the egui integration has set that up via `Self::set_request_repaint_callback` (**this will work on `eframe`**)."
- `Context::request_repaint`: "If this is called at least once in a frame, then there will be another frame right after this. Call as many times as you wish, only one repaint will be issued."

## Recommended pattern: mpsc channel + poll each frame + repaint-on-send
egui has no built-in app-message event pump; the documented approach is: send on a channel from the worker, wake the UI thread with `ctx.request_repaint()`, and drain the channel with `try_recv()` every frame (in `App::logic`, which is the non-UI pass).

```rust
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

enum EngineMsg { BestMove(String), Info { depth: u8, score: i32 }, Died }

struct ChessApp {
    engine_rx: Receiver<EngineMsg>,
    engine_tx_to_worker: Sender<String>,   // e.g. "position …", "go depth 20"
    // …
}

impl ChessApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (ui_rx, worker_tx) = mpsc::channel::<EngineMsg>();   // worker -> UI
        let (ui_tx, worker_rx) = mpsc::channel::<String>();      // UI -> worker
        let ctx = cc.egui_ctx.clone();          // Context: Clone + Send + Sync

        std::thread::spawn(move || {
            // spawn the UCI engine process, e.g. stockfish
            // write commands from worker_rx to stdin, read stdout line-by-line:
            for line in engine_stdout_lines() {
                if let Some(msg) = parse_uci_line(&line) {
                    if worker_tx.send(msg).is_ok() {
                        ctx.request_repaint();   // wake the UI thread NOW
                    } else { break; }
                }
                // also forward UI -> engine commands from worker_rx
            }
        });

        Self { engine_rx: ui_rx, engine_tx_to_worker: ui_tx, /* … */ }
    }
}

impl eframe::App for ChessApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1) drain engine messages (non-blocking)
        while let Ok(msg) = self.engine_rx.try_recv() {
            match msg {
                EngineMsg::BestMove(mv) => self.apply_engine_move(&mv),
                EngineMsg::Info { depth, score } => self.engine_info = Some((depth, score)),
                EngineMsg::Died => self.engine_alive = false,
            }
        }
        // 2) tick clock, then keep the loop alive at ~10 Hz
        self.clock.tick(ctx.input(|i| i.time));
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // send commands to the worker from UI events:
        // self.engine_tx_to_worker.send("go depth 20".into()).ok();
        // … render state
    }
}
```

Why this works: a repaint request from the worker thread wakes eframe's event loop (via the repaint callback eframe registers), so `logic`+`ui` run again and the channel gets drained promptly — even if the app was fully idle.

For UI -> engine, a plain `mpsc::Sender` polled by the worker (or the worker owning the child process's stdin) is fine; no repaint needed in that direction.

## Periodic actions outside the UI (e.g. autosaving a PGN file)
- eframe's built-in periodic persistence: `App::save(&mut self, storage)` + `App::auto_save_interval(&self) -> Duration` — "Time between automatic calls to `Self::save`" (needs the `"persistence"` feature; stored as RON under `eframe::storage_dir`, path override via `NativeOptions::persistence_path`). `App::save` is also called on shutdown.
- For your own file writes (PGN autosave, logs): do them in `App::logic` when a deadline elapses (compare against `ctx.input(|i| i.time)`), or on a background thread — **never block `ui`**, since it runs every frame.
- `ctx.request_repaint()` = "another frame right after this"; `ctx.request_repaint_after(Duration)` = scheduled repaint, smallest requested duration wins, backend may repaint sooner (e.g. on input).

```rust
// autosave every 30 s in logic:
let now = ctx.input(|i| i.time);
if now - self.last_autosave > 30.0 {
    self.last_autosave = now;
    std::fs::write(&self.autosave_path, self.game.pgn()).ok();
    ctx.request_repaint_after(Duration::from_secs(30));
}
```

- Note: `App::on_exit(&mut self, _gl)` runs once on shutdown (after `save`) — good for killing the engine child process / flushing files.
