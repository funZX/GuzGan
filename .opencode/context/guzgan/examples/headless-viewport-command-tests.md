<!-- Context: guzgan/examples | Priority: high | Version: 1.0 | Updated: 2026-12-23 -->

# Headless Viewport-Command Tests

**Purpose**: Exercise egui 0.38.1 UI input and inspect emitted viewport commands without launching a window.

**Last Updated**: 2026-12-23

## Core Idea

`Context::run_ui` runs a UI pass against synthetic `RawInput`. Inspect `FullOutput::viewport_output` for commands, then clear unused texture deltas when the test does not render.

## Key Points

- Send pointer input with `RawInput.events`, such as a primary-button press.
- Assert against commands in `viewport_output`; this verifies egui output, not native window-manager behavior.
- Clear `textures_delta` after assertions to discard unused renderer updates while retaining viewport output.

## Minimal Example

```rust
let ctx = egui::Context::default();
let mut output = ctx.run_ui(
    egui::RawInput { events: vec![egui::Event::PointerButton { pos: egui::pos2(20.0, 20.0), button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }], ..Default::default() },
    |ui| if ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary)) {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    },
);
assert!(output.viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::StartDrag))));
output.textures_delta.clear();
```

## 📂 Codebase References

- `src/app.rs` — Headless egui input tests and output handling.
- `Cargo.toml` — Pins eframe and egui 0.38.1.

## Official References

- `Context`: https://docs.rs/egui/0.38.1/egui/struct.Context.html
- `RawInput`: https://docs.rs/egui/0.38.1/egui/struct.RawInput.html
- `FullOutput`: https://docs.rs/egui/0.38.1/egui/struct.FullOutput.html

## Related

- `../lookup/eframe-window-geometry.md` — Viewport geometry and native gesture timing.
