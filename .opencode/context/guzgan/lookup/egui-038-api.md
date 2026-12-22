<!-- Context: guzgan/lookup | Priority: high | Version: 1.0 | Updated: 2026-12-22 -->

# egui 0.38.1 — Verified API Corrections

**Purpose**: egui/eframe 0.38.1 facts verified against vendored sources during the GuzGan build — stale tutorials mislead.

**Last Updated**: 2026-12-22

| Concern | Verified fact (egui/eframe 0.38.1) |
|---------|-----------------------------------|
| App trait | REQUIRED `fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame)` — `update(ctx, frame)` is GONE; optional `fn logic(&mut self, ctx: &egui::Context, frame)` runs before every `ui` |
| Panels | Unified `egui::Panel::top/left/right/bottom(id)` with `.default_size(...)`; `SidePanel`/`TopBottomPanel` REMOVED; add `CentralPanel` LAST |
| Widget IDs | `Id::unique("label")` for manual widget-data storage keys |
| Choice widgets | `ui.radio_value(&mut v, opt, label)`; `ui.selectable_value`; the `SelectableLabel` TYPE is removed (use `ui.selectable_label`); `ComboBox` lives at `egui::containers::ComboBox` (doc-verified, unused here) |
| Layout | `egui::Grid::new(id).num_columns(n)` at crate root |
| Images/SVG | `egui_extras = { version = "=0.38.1", features = ["svg"] }`; loaders installed once at boot; `Image::from_bytes("bytes://name.svg", bytes)` — the `.svg` URI routes to the resvg loader, re-rasterizing at display size |
| Repaint/clocks | `ctx.request_repaint_after(Duration)` while a game is live; `ctx.request_repaint()` from worker threads to wake the UI |
| Bootstrap | `run_native(app_name, NativeOptions, AppCreator)` |

## 📂 Codebase References

**Implementation**:
- `src/app.rs` - logic()/ui() impl, panels, radios, Grid
- `src/main.rs` - run_native + loader install
- `src/board.rs` - Id::unique storage key
- `src/pieces.rs` - Image::from_bytes usage
- `Cargo.toml` - version pins

## Related

- `../concepts/immediate-mode-architecture.md` - Why the logic()/ui() split exists
- Full fetched references lived at `.tmp/external-context/egui/*.md` (session cache, not permanent)
