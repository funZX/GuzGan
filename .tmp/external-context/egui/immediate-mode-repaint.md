---
source: Official docs (docs.rs/eframe trait.App; egui 0.38.1 crates/egui/src/context.rs source; crates/egui/src/lib.rs crate docs; CHANGELOG)
library: egui
package: egui
topic: immediate mode per-frame model, repaint scheduling, request_repaint_after for a ticking chess clock
fetched: 2026-12-22
official_docs: https://docs.rs/egui/0.38.1/egui/struct.Context.html
tech_stack: Rust, eframe native, chess clock @ ~100ms
---

# Immediate mode & repaint scheduling (egui 0.38.1)

## How the per-frame model works
- egui is immediate mode: **every frame you re-show your whole UI from current state**. `App::ui` is "Called each time the UI needs repainting, which may be many times per second."
- egui **only repaints when something happens** (input, widget interaction, animation, or an explicit repaint request). There is no implicit continuous game loop.
- eframe drives two passes per frame (egui 0.34+):
  1. `App::logic(&mut self, ctx: &Context, frame: &mut Frame)` — game/simulation logic; **no UI code or painting allowed here**. Called before every `ui()` call, and even while the window is hidden (if `request_repaint` was called).
  2. `App::ui(&mut self, ui: &mut Ui, frame: &mut Frame)` — show all widgets; the egui pass (`Context::run_ui(input, |ui| …)` internally).

## Forcing repaints — exact APIs (egui 0.38.1, `context.rs`)

```rust
impl Context {
    /// Schedule a repaint after a delay (of the current viewport).
    #[track_caller]
    pub fn request_repaint_after(&self, duration: Duration);

    /// Same, in seconds (new in 0.38).
    pub fn request_repaint_after_secs(&self, seconds: f32);

    /// Repaint ASAP: "If this is called at least once in a frame,
    /// then there will be another frame right after this.
    /// Call as many times as you wish, only one repaint will be issued."
    /// Works from OTHER THREADS under eframe (see background-threads note).
    pub fn request_repaint(&self);

    /// Per-viewport variant.
    pub fn request_repaint_of(&self, id: ViewportId);
}
```

`request_repaint_after` doc (verbatim essence): "Request repaint after at most the specified duration elapses. The backend can chose to repaint sooner … The function can be called multiple times, but only the **smallest** duration will be considered. So, if the function is called two times with `1 second` and `2 seconds`, egui will repaint after `1 second`." Intended for things like a stopwatch: "calculate the difference of duration between current time and next second change, and call this function, to make sure that you are displaying the latest updated time" while saving battery.

(0.37.0 also fixed "burst of extra repaints before request_repaint_after deadlines" — #8595.)

## Chess clock ticking every ~100 ms even when idle

Put the clock advance + channel polling in `logic`, then schedule the next tick:

```rust
use std::time::Duration;

impl eframe::App for ChessApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);          // egui time in seconds (f64)
        self.clock.tick(now);

        // poll engine messages here (see background-threads-mpsc.md)

        // Keep ticking at ≥10 Hz even with no user input:
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // show clock, board, panels — read from self.clock
        egui::CentralPanel::default().show(ui, |ui| {
            ui.label(egui::RichText::new(format!("{}", self.clock)).size(28.0).strong());
        });
    }
}
```

Notes:
- `request_repaint_after` is the battery-friendly scheduler: idle app ⇒ ~10 fps here; user input still repaints instantly on top.
- While the window is hidden, eframe skips the ui pass but still calls `logic` (with stale input except viewport info). Send `egui::ViewportCommand::RequestPaintWhileHidden` if you need `ui` while hidden.
- `Context::time()` exists as a direct accessor (added 0.34); `ctx.input(|i| i.time)` is the classic form.
- Don't paint/animate in `logic`; don't block in either method — heavy work belongs on a background thread.
