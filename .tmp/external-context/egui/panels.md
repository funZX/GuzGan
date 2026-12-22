---
source: Official docs (docs.rs/egui 0.38.1 containers/panel: struct.Panel, struct.CentralPanel; eframe 0.38.1 crate examples; emilk/egui CHANGELOG 0.34/0.35)
library: egui
package: egui
topic: panel layout — unified Panel, ordering rules, CentralPanel, migration from SidePanel/TopBottomPanel
fetched: 2026-12-22
official_docs: https://docs.rs/egui/0.38.1/egui/containers/panel/struct.Panel.html
tech_stack: Rust, egui 0.38.1
---

# Panels (egui 0.38.1)

## ⚠ Migration: `SidePanel` & `TopBottomPanel` no longer exist
- egui 0.34.0 unified them into a single **`egui::Panel`** ("Add `Panel` to replace `SidePanel` and `TopBottomPanel`", PR #5659) and deprecated panels-on-`Context` in favor of `show…` methods acting on `Ui`s.
- 0.35.0 removed all deprecated items, so in 0.38.1 you use `egui::Panel::left/right/top/bottom(...)` + `CentralPanel`, always on a `&mut Ui` (the root `Ui` given to `App::ui`).

## Unified `Panel` API (exact, panel.rs #207-679)

```rust
egui::Panel::left("my_left_panel").show(ui, |ui| {
    ui.label("Hello World!");
});
```

Constructors (take `id_salt: impl AsIdSalt` — unique among siblings of the same parent `Ui`):
- `Panel::left(id_salt)`, `Panel::right(id_salt)` — resizable by default (`true`)
- `Panel::top(id_salt)`, `Panel::bottom(id_salt)` — **NOT resizable by default**

Sizing/appearance: `.resizable(bool)`, `.default_size(f32)`, `.min_size(f32)`, `.max_size(f32)`, `.size_range(impl Into<Rangef>)`, `.exact_size(f32)` (all sizes include margins), `.frame(Frame)`, `.show_separator_line(bool)`, `.drag_to_open(bool)`.

Showing variants:
- `.show(ui, |ui| …) -> InnerResponse<R>` — always show. (Old `show_inside` was **renamed to `show`** in 0.35.)
- `.show_collapsible(ui, &mut is_expanded, |ui| …) -> Option<InnerResponse<R>>` — show/hide with slide animation; can flip `*is_expanded` on drag-to-collapse / double-click.
- `Panel::show_switched(ui, &mut is_expanded, collapsed_panel, expanded_panel, |ui, expanded| …)` — animate between thin & expanded variants.

## Ordering rules (verbatim from Panel docs)
> "The order in which you add panels matter! **The first panel you add will always be the outermost, and the last you add will always be the innermost.**
> ⚠ Always add any [`CentralPanel`] last."

## `CentralPanel`
```rust
egui::CentralPanel::default().show(ui, |ui| {
    ui.heading("Hello World!");
});
```
Takes the remaining space; `App::ui`'s root `Ui` has no margin/background, so the docs recommend wrapping your UI in `CentralPanel` (or `egui::Frame::central_panel`).

## Typical chess app skeleton

```rust
fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
    // 1) top toolbar (outermost — added first)
    egui::Panel::top("top_bar").default_size(36.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.button("New Game").clicked() { self.new_game(); }
            if ui.button("Save PGN").clicked() { self.save_pgn(); }
            ui.menu_button("Engine", |ui| { /* ComboBox, Slider etc. */ });
        });
    });

    // 2) right side: clocks + move list (inside what's left)
    egui::Panel::right("side_panel").default_size(260.0).show(ui, |ui| {
        ui.label(egui::RichText::new(self.clock.white()).size(22.0).strong());
        ui.label(egui::RichText::new(self.clock.black()).size(22.0).strong());
        egui::ScrollArea::vertical().show(ui, |ui| { self.move_list_ui(ui); });
    });

    // 3) board takes the rest — CentralPanel ALWAYS last
    egui::CentralPanel::default().show(ui, |ui| {
        self.board_ui(ui);
    });
}
```

Popups/menus live in `egui::containers::menu` (menu bars, popup menus, context menus); modal dialogs: `egui::containers::Modal` (0.36+); floating windows: `egui::Window`; scroll region: `egui::ScrollArea`.
