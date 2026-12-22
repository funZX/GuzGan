---
source: Official docs (docs.rs/eframe 0.38.1: crate root, trait.App, fn.run_native, struct.NativeOptions, struct.Frame; egui 0.38.1 viewport.rs; emilk/egui CHANGELOG)
library: egui / eframe
package: eframe
topic: minimal native app template — App trait, run_native, NativeOptions, ViewportBuilder
fetched: 2026-12-22
official_docs: https://docs.rs/eframe/0.38.1/eframe/ | https://docs.rs/eframe/0.38.1/eframe/trait.App.html
tech_stack: Rust, eframe native
---

# eframe 0.38.1 — minimal application template

## ⚠ The `App` trait changed: `update` is GONE
Since egui 0.34.0 ("Replace `App::update` with `fn logic` and `fn ui`", PR #7775) and removed in 0.35.0, the **required method is `ui`**, not the old `update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame)`.

Exact trait (docs.rs, eframe 0.38.1, `epi.rs#164-309`):

```rust
pub trait App {
    // Required method
    fn ui(&mut self, ui: &mut Ui, frame: &mut Frame);

    // Provided methods
    fn logic(&mut self, ctx: &Context, frame: &mut Frame) { ... }
    fn save(&mut self, _storage: &mut dyn Storage) { ... }
    fn on_exit(&mut self, _gl: Option<&Context>) { ... }
    fn auto_save_interval(&self) -> Duration { ... }
    fn clear_color(&self, _visuals: &Visuals) -> [f32; 4] { ... }
    fn persist_egui_memory(&self) -> bool { ... }
    fn raw_input_hook(&mut self, _ctx: &Context, _raw_input: &mut RawInput) { ... }
    fn output_hook(&mut self, _ctx: &Context, _output: &mut FullOutput) { ... }
}
```

Key doc quotes:
- `App::ui`: "Called each time the UI needs repainting, which may be many times per second." The given `egui::Ui` has no margin/background; wrap in `egui::CentralPanel` (or `egui::Frame::central_panel`).
- `App::logic`: "Called once before each call to `Self::ui` … additionally also called when the UI is hidden, but `egui::Context::request_repaint` was called. **You may NOT show any ui or do any painting during the call to `Self::logic`.**"
- `App::save`: "Called on shutdown, and perhaps at regular intervals" (only with the `persistence` feature; interval via `auto_save_interval`).

## `run_native` — exact signature (lib.rs#293-299)

```rust
pub fn run_native(
    app_name: &str,
    native_options: NativeOptions,
    app_creator: AppCreator<'_>,   // Box<dyn FnOnce(&CreationContext) -> Result<Box<dyn App>>>
) -> Result<()>
```

The `app_name` is the persistence/save identifier (also used as the Wayland app id; used as window title if no title is set).

## Complete minimal template (official docs example, updated)

```rust
use eframe::egui;

fn main() -> eframe::Result {
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 650.0])
            .with_min_inner_size([500.0, 400.0])
            .with_title("My Chess App"),
        ..Default::default()
    };
    eframe::run_native(
        "my_chess_app",
        native_options,
        Box::new(|cc| Ok(Box::new(MyEguiApp::new(cc)))),
    )
}

#[derive(Default)]
struct MyEguiApp {}

impl MyEguiApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Customize egui with cc.egui_ctx.set_fonts / set_global_style.
        // Restore state via cc.storage (requires "persistence" feature).
        Self::default()
    }
}

impl eframe::App for MyEguiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Hello World!");
        });
    }
}
```

Note: `Ui` derefs to `Context` since 0.34, so `ui.ctx()…` and `ui.input(…)` both work inside `ui`.

## Even simpler: `run_ui_native` (native-only, no custom App type)

```rust
pub fn run_ui_native(
    app_name: &str,
    native_options: NativeOptions,
    ui_fun: impl FnMut(&mut egui::Ui, &mut Frame) + 'static,
) -> Result<()>
```

Wraps your closure in an internal `App` whose `ui` calls it — "The simplest way to get started when writing a native app."

## `NativeOptions` — key fields (epi.rs#325-476)

```rust
pub struct NativeOptions {
    pub viewport: ViewportBuilder,   // window title, size, icon — "Set the window title and size using Self::viewport"
    pub multisampling: u16,          // 0 = off (default); egui already anti-aliases via feathering
    pub depth_buffer: u8,            // 0 = default; egui doesn't need it
    pub stencil_buffer: u8,          // 0 = default
    pub renderer: Renderer,          // Renderer::Wgpu (default) | Renderer::Glow
    pub run_and_return: bool,        // true = continue executing after window closes
    pub event_loop_builder: Option<EventLoopBuilderHook>,
    pub window_builder: Option<WindowBuilderHook>,
    pub centered: bool,             // center window at startup
    pub glow_options: GlowConfiguration,
    pub wgpu_options: WgpuConfiguration,
    pub persist_window: bool,        // persist window pos/size ("persistence" feature)
    pub system_font_fallback: bool,  // default true
    pub persistence_path: Option<PathBuf>,
    pub dithering: bool,             // default true
    pub clipboard_shortcuts: bool,   // default true
    pub dispatch_timers_before_paint: bool,
}
```

## `ViewportBuilder` basics (egui 0.38.1, `crates/egui/src/viewport.rs`)

- `pub fn with_inner_size(mut self, size: impl Into<Vec2>) -> Self`
- `pub fn with_min_inner_size(mut self, size: impl Into<Vec2>) -> Self`
- `pub fn with_title(mut self, title: impl Into<String>) -> Self`
- `pub fn with_resizable(mut self, resizable: bool) -> Self` (default true)
- `pub fn with_decorations(mut self, decorations: bool) -> Self` (default true)
- also `with_app_id` (determines persistence folder), `with_icon(IconData)` (unset ⇒ default egui icon).

Additional OS windows = additional *viewports* (`egui::Context::show_viewport_deferred`; a "viewport" is a native OS window). `eframe::Frame` ("Represents the surroundings of your app") is passed to `App::ui`.
