<!-- Context: guzgan/lookup | Priority: high | Version: 1.1 | Updated: 2026-12-23 -->

# eframe/egui 0.38.1 Window Geometry

**Purpose**: Quick reference for native viewport sizing, position, geometry, and gesture timing.

**Last Updated**: 2026-12-23

## Core Idea

`ViewportBuilder` requests startup geometry; `ViewportInfo` reports optional live geometry in logical points. Native move/resize commands are timing-sensitive and best-effort.

## Key Points

- `with_inner_size` sets requested client size; `with_position` sets requested outer-window top-left.
- `inner_rect` describes client content; `outer_rect` includes decorations. Pair `outer_rect.min` with `inner_rect.size()` when both are available.
- Geometry or position may be unavailable on Android and Wayland; handle `Option` values.
- `ViewportCommand::InnerSize` and `OuterPosition` request runtime changes in logical points.

## API Reference

| API | Use |
|---|---|
| `ViewportBuilder::with_inner_size([w, h])` | Request startup content size |
| `ViewportBuilder::with_position([x, y])` | Request startup outer position |
| `InputState::viewport().inner_rect` | Read optional content geometry |
| `InputState::viewport().outer_rect` | Read optional decorated-window geometry |
| `ViewportCommand::InnerSize` / `OuterPosition` | Request runtime geometry changes |

## Native Gesture Timing

- `PointerState::button_pressed(Primary)` detects the press edge; `button_down(Primary)` reports the held state.
- Send `StartDrag` or `BeginResize` in the UI pass that detects the press. The command docs require the left-button press to occur immediately before the request and do not guarantee success otherwise.
- For a response sensing both clicks and drags, `drag_started_by(Primary)` can be delayed until movement, duration, or pointer-exit criteria classify the gesture; that may be too late for native window commands.

## 📂 Codebase References

- `src/main.rs` — Startup `ViewportBuilder` configuration.
- `src/app.rs` — Viewport geometry and gesture handling.

## Official References

- `ViewportBuilder`: https://docs.rs/egui/0.38.1/egui/viewport/struct.ViewportBuilder.html
- `ViewportInfo`: https://docs.rs/egui/0.38.1/egui/struct.ViewportInfo.html
- `ViewportCommand`: https://docs.rs/egui/0.38.1/egui/viewport/enum.ViewportCommand.html
- `PointerState`: https://docs.rs/egui/0.38.1/egui/struct.PointerState.html
- `Response`: https://docs.rs/egui/0.38.1/egui/response/struct.Response.html
- `ResizeDirection`: https://docs.rs/egui/0.38.1/egui/viewport/enum.ResizeDirection.html
- `NativeOptions`: https://docs.rs/eframe/0.38.1/eframe/struct.NativeOptions.html

## Related

- `../concepts/window-state-persistence.md` — GuzGan’s persistence policy.
- `../concepts/responsive-window-layout.md` — GuzGan’s resize and fit behavior.
