<!-- Context: guzgan/concepts | Priority: critical | Version: 1.0 | Updated: 2026-12-22 -->

# Immediate-Mode GUI Architecture

**Purpose**: How GuzGan keeps the egui UI responsive while a UCI engine process runs behind it.

**Last Updated**: 2026-12-22

## Core Idea

egui was an explicit requirement (immediate mode). The app NEVER blocks on engine I/O: a reader thread forwards UCI events over `std::sync::mpsc`, and a non-painting `logic()` pass runs before every `ui()` to drain the queue and tick clocks.

## Key Points

- `App::logic(&mut self, ctx, frame)` runs before `App::ui(...)` every frame — the engine-channel drain (`try_recv` loop) and clock ticking live here, never in the paint pass.
- The engine reader thread owns the process stdout and sends `EngineEvent`s over mpsc but cannot wake the UI — a repaint forwarder thread holds a cloned `egui::Context` and calls `ctx.request_repaint()` per forwarded message.
- `mpsc::Receiver` is `!Sync`, so the UI-owned channel end sits behind a mutex while the forwarder feeds the app-owned queue.
- While a game is live, `logic()` ends with `ctx.request_repaint_after(LIVE_REPAINT)` (~100 ms) — smooth clocks without busy-looping; clock ticks derive from egui's input time, not wall-clock reads.

## 📂 Codebase References

**Implementation**:
- `src/app.rs` - logic()/ui() split, drain loop, repaint forwarder
- `src/engine.rs` - Reader thread + event channel

**Tests**:
- `tests/engine_mock.rs` / `tests/e2e_mock_game.rs` - Drive the bridge headlessly

## Related

- `../lookup/egui-038-api.md` - Exact 0.38.1 signatures
- `../examples/mock-engine-testing.md` - Testing this architecture without a real engine
