---
source: Official docs (docs.rs/egui 0.38.1: Grid, containers::ComboBox, widgets index; egui 0.38.1 sources: ui.rs, widgets/{button,slider,radio_button}.rs, widget_text.rs, containers/combo_box.rs; CHANGELOG)
library: egui
package: egui
topic: widgets needed for a chess GUI — Button, ComboBox, Slider, radio, selectable, typography, Grid, clickable board / painter
fetched: 2026-12-22
official_docs: https://docs.rs/egui/0.38.1/egui/
tech_stack: Rust, egui 0.38.1 (note: several widgets MOVED since 0.27-0.33)
---

# Widgets (egui 0.38.1) — with exact signatures & migration notes

⚠ Location changes in 0.38.1 vs older tutorials:
- `ComboBox` is now **`egui::containers::ComboBox`** (was `egui::widgets::ComboBox`).
- `Grid` is at the crate root: **`egui::Grid`** (source `crates/egui/src/grid.rs`).
- `SelectableLabel` (type) was **removed** in 0.35.0 (PR #7277) — use `ui.selectable_label(bool, text)` / `ui.selectable_value(...)` / `Button::selected(bool)` instead.
- `SidePanel`/`TopBottomPanel` are gone — see panels.md.

## Button (`egui::widgets::Button`)
```rust
// shortcuts (exact, ui.rs):
pub fn button<'a>(&mut self, atoms: impl IntoAtoms<'a>) -> Response
pub fn small_button<'a>(&mut self, atoms: impl IntoAtoms<'a>) -> Response

if ui.button("New Game").clicked() { … }
if ui.add(egui::Button::new("Click me")).clicked() { do_stuff(); }
if ui.add_enabled(false, egui::Button::new("Can't click this")).clicked() { unreachable!(); }
```
Builder methods (exact, button.rs): `.fill(impl Into<Color32>)`, `.stroke(impl Into<Stroke>)`, `.small()`, `.selected(bool)` (adds `CLASS_SELECTED` — highlighted look, ideal for "selected square"/toggle buttons), `.min_size(Vec2)`, `.corner_radius(impl Into<CornerRadius>)`.

## ComboBox (`egui::containers::ComboBox`)
```rust
egui::ComboBox::from_label("Select one!")
    .selected_text(format!("{:?}", selected))
    .show_ui(ui, |ui| {
        ui.selectable_value(&mut selected, Enum::First,  "First");
        ui.selectable_value(&mut selected, Enum::Second, "Second");
        ui.selectable_value(&mut selected, Enum::Third,  "Third");
    });
```
- Constructors: `new(id_salt: impl AsIdSalt, label: impl IntoAtoms)`, `from_label(label)` (label doubles as id salt), `from_id_salt(id_salt)`.
- `.show_ui(ui, |ui| …) -> InnerResponse<Option<R>>` (None when closed); `.show_index(ui, &mut selected: usize, len, |i| Text) -> Response`.
- Options: `.width(f32)`, `.height(f32)`, `.wrap_mode(...)`, `.close_behavior(PopupCloseBehavior)`, `.icon(fn)`, `.popup_style(StyleModifier)`.
- Dropdown-style menus also exist as `egui::containers::menu` (popup/context menus, menu bars) and `Popup` container.

## Slider (`egui::widgets::Slider`)
```rust
// exact constructor (slider.rs):
pub fn new<Num: emath::Numeric>(value: &'a mut Num, range: impl Into<RangeInclusive<Num>>) -> Self
// integral Num automatically gets .integer()

ui.add(egui::Slider::new(&mut my_f32, 0.0..=100.0));
ui.add(egui::Slider::new(&mut think_time_secs, 1..=60).text("Engine think time"));
```
Enums on the side: `SliderOrientation` (Horizontal/Vertical), `SliderClamping` (Never/Edits/Always-default). Related: `DragValue`, `RangeSlider` (0.37+).

## Radio buttons (`egui::widgets::RadioButton`)
```rust
// preferred helpers (from official quick-start):
ui.radio_value(&mut my_enum, Enum::First,  "First");
ui.radio_value(&mut my_enum, Enum::Second, "Second");
// equivalent low-level:
if ui.add(egui::RadioButton::new(my_enum == Enum::First, "First")).clicked() {
    my_enum = Enum::First;
}
// exact ctor: pub fn new(checked: bool, atoms: impl IntoAtoms<'a>) -> Self
```

## Selectable labels (SelectableLabel removed in 0.35)
```rust
ui.selectable_label(selected, "Human");            // label that looks selected when bool is true
ui.selectable_value(&mut side, Side::White, "White"); // writes value when clicked, stays highlighted
```
(Both appear in official 0.38.1 ComboBox/Grid examples.) For a *button-look* toggle, `Button::new("…").selected(bool)`.

## Labels & typography
```rust
// ui.rs shortcuts:
pub fn heading(&mut self, text: impl Into<RichText>) -> Response   // = label(RichText::new(text).heading())
pub fn monospace(&mut self, text: impl Into<RichText>) -> Response
ui.label("plain");

// RichText (egui::widget_text::RichText) — exact methods:
//   .heading()  .monospace()      (TextStyle::Heading / Monospace)
//   .strong()    .weak()           (bolder/fainter color)
//   .size(f32)   .color(impl Into<Color32>)   .text_style(TextStyle)
ui.label(egui::RichText::new("1:23.4").size(28.0).strong());
ui.label(egui::RichText::new("Black to move").color(egui::Color32::GRAY));
```

## `egui::Grid` — table-like layout (crate root, `grid.rs`)
```rust
egui::Grid::new("move_list_grid").num_columns(3).striped(true).show(ui, |ui| {
    ui.label("#");
    ui.label("White");
    ui.label("Black");
    ui.end_row();

    ui.label("1");
    ui.label("e4");
    ui.label("e5");
    ui.end_row();
});
```
- `Grid::new(id_salt: impl AsIdSalt)`; options: `.striped(bool)` (odd-row shading; default comes from `Visuals::grid` / `TableStyle` — striped by default in 0.38), `.num_columns(n)` (last column stretches), `.min_col_width(f32)`, `.min_row_height(f32)`, `.max_col_width(f32)`, `.spacing(impl Into<Vec2>)`, `.cell_margin(impl Into<Margin>)`, `.with_row_color(fn(usize, &Style) -> Option<Color32>)`, `.start_row(n)`.
- Cells lay out left→right, top-down; group multiple widgets per cell with `ui.horizontal(...)`; finish rows with `ui.end_row()`.
- For long scrollable move lists: `egui::ScrollArea` (+ `ScrollArea::show_rows`) around the grid; heavier tables: `egui_extras::Table`.

## Clickable chess board — two official patterns

### A) Buttons in a sized grid cell (simple, uses widgets)
```rust
// exact: pub fn add_sized(&mut self, max_size: impl Into<Vec2>, widget: impl Widget) -> Response
let square = egui::vec2(sq, sq);
for row in 0..8 {
    ui.horizontal(|ui| {
        for col in 0..8 {
            let dark = (row + col) % 2 == 1;
            let selected_here = Some((row, col)) == self.selected_square;
            let btn = egui::Button::new(piece_char_or_empty())
                .fill(if dark { DARK } else { LIGHT })
                .selected(selected_here)          // highlight selection
                .min_size(square)
                .corner_radius(0.0);
            if ui.add_sized(square, btn).clicked() {
                self.on_square_clicked(row, col);   // push move / select piece
            }
        }
    });
}
```
Unicode chess glyphs (♔♕♖♗♘♙ / ♚♛♜♝♞♟) render with eframe's bundled default fonts.

### B) Custom painting + manual hit-testing (efficient, exact source snippets)
```rust
// ui.rs, exact:
pub fn painter(&self) -> &Painter          // "Use this to paint stuff within this Ui"
pub fn allocate_rect(&mut self, rect: Rect, sense: Sense) -> Response  // "just put my widget here!"
pub fn allocate_response(&mut self, desired_size: Vec2, sense: Sense) -> Response
pub fn interact(&self, rect: Rect, id: Id, sense: Sense) -> Response   // without advancing cursor

let painter = ui.painter();
for row in 0..8 {
    for col in 0..8 {
        let rect = egui::Rect::from_min_size(
            origin + egui::vec2(col as f32 * sq, row as f32 * sq),
            egui::vec2(sq, sq),
        );
        let dark = (row + col) % 2 == 1;
        let response = ui.allocate_rect(rect, egui::Sense::click());
        painter.rect_filled(rect, 0.0, if dark { DARK } else { LIGHT });   // Painter::rect_filled(rect, corner_radius, fill)
        if let Some(pos) = response.interact_pointer_pos() { /* hover */ }
        if response.clicked() {
            self.on_square_clicked(row, col);
        }
    }
}
// draw pieces on top with painter.text(pos, egui::Align2::CENTER_CENTER, "♞",
//                                     egui::FontId::proportional(sq * 0.7), piece_color);
```
Painter primitives (epaint-backed): `rect_filled`, `rect_stroke`, `line`, `circle_filled`, `text`, `image`, `add(Shape)`.

Response bits you'll use: `.clicked()`, `.hovered()`, `.interact_pointer_pos() -> Option<Pos2>`, `.dragged()`.
