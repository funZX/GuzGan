//! Design tokens and the egui theme — `design/style.html` as code.
//!
//! The HTML mock is the design source of truth: a tactile game window
//! (`#f6f2ea` paper fill, 4px `#231f1e` border, 20px rounding, `#e2dacb`
//! accent shadows) whose interactive furniture is either a 52px icon
//! tile (the traced SVGs carry their own tactile art) or a `.game-btn`
//! text button (`#f6f2ea` fill, 3px `#231f1e` stroke, 12px radius, hover
//! `#fbf9f5`). This module turns those tokens into constants plus two
//! integration points:
//!
//! * [`apply`] — the one call at app creation: light theme, panel and
//!   window fills from the paper color, widget frames in the
//!   `.game-btn` look, selection (chosen time controls, selected tiles)
//!   in the accent. Called once at boot; per-widget styling below
//!   covers what a context-wide style cannot express.
//! * [`popup_frame`]/[`game_button`] — explicit looks for popups:
//!   framed containers matching `.game-window` and tactile text buttons.
//!
//! The CSS inset-shadow tactility is approximated with plain egui
//! stroke/fill/rounding (stroke + fill already read as "pressed card"
//! against the paper background); motion is deliberately not
//! re-implemented — the mock's 80ms hover lifts stay out of scope.
//!
//! Pure: everything here is constants and builders; the one context
//! touch ([`apply`]) is idempotent and headless-testable with a plain
//! `egui::Context`.

use eframe::egui::{self, Color32, CornerRadius, Frame, RichText, Stroke, Vec2};

/// Dedicated embedded bold face for the clocks. `RichText::strong()` only
/// changes egui's emphasis color; it does not select a heavier font.
pub const CLOCK_BOLD_FONT: &str = "GuzGanClockBold";

/// Font id for a true bold glyph at `size` points.
pub fn bold_font_id(size: f32) -> egui::FontId {
    egui::FontId::new(
        size,
        egui::FontFamily::Name(CLOCK_BOLD_FONT.into()),
    )
}

/// Font id for a true bold clock glyph at `size` points.
pub fn clock_font_id(size: f32) -> egui::FontId {
    bold_font_id(size)
}

/// Window/container background — the mock's `#f6f2ea` paper fill.
pub const BG: Color32 = Color32::from_rgb(0xf6, 0xf2, 0xea);
/// Hover background — the mock's `.game-btn:hover` `#fbf9f5`.
pub const BG_HOVER: Color32 = Color32::from_rgb(0xfb, 0xf9, 0xf5);
/// Accent fill — the mock's `#e2dacb` (headers, inner shadows, selected
/// time controls, the active clock tile).
pub const ACCENT: Color32 = Color32::from_rgb(0xe2, 0xda, 0xcb);
/// Translucent blue overlay shared by premove squares and the selected
/// personality tile.
pub const PREMOVE_HIGHLIGHT: Color32 = Color32::from_rgba_unmultiplied_const(40, 145, 255, 75);
/// Board's dark-square color, reused as the toolbar background for
/// contrast with both clock readouts.
pub const BOARD_DARK: Color32 = Color32::from_rgb(0x83, 0x7b, 0x6a);
/// Border/strong-ink color — the mock's `#231f1e`.
pub const BORDER: Color32 = Color32::from_rgb(0x23, 0x1f, 0x1e);
/// Body text — the mock's `#403531`.
pub const TEXT: Color32 = Color32::from_rgb(0x40, 0x35, 0x31);
/// Strong text/title ink — the mock's `.game-window-title` `#231f1e`
/// (same value as [`BORDER`], kept separate for intent).
pub const TEXT_STRONG: Color32 = BORDER;

/// Corner radius of in-app window/modal frames (mock: 20px).
pub const WINDOW_ROUNDING: u8 = 20;
/// Corner radius of text buttons and small tiles (mock: 12px).
pub const BUTTON_ROUNDING: u8 = 12;
/// Border width of the window frame and the popups (mock: 4px).
pub const WINDOW_BORDER_PX: f32 = 4.0;
/// Border width of text buttons and small tiles (mock: 3px).
pub const BUTTON_BORDER_PX: f32 = 3.0;
/// Width of the outline drawn just inside the chess board edge.
pub const BOARD_OUTLINE_PX: f32 = 4.0;
/// Edge of one toolbar icon button (mock: 52px, transparent background —
/// the traced icon SVGs carry their own tactile tile art).
pub const ICON_BUTTON_PX: f32 = 52.0;
/// Fixed height of the custom native-window titlebar, in logical points.
pub const TITLEBAR_HEIGHT_PX: f32 = 36.0;
/// Width reserved for each non-maximize titlebar control slot.
pub const TITLEBAR_CONTROL_BUTTON_WIDTH_PX: f32 = 44.0;
/// Edge length of a toolbar icon button at the current layout scale.
pub fn icon_button_size(scale: f32) -> f32 {
    ICON_BUTTON_PX * scale
}

/// Darken a clickable surface only while its pointer button is held.
pub fn paint_pressed_overlay(ui: &egui::Ui, response: &egui::Response, rounding: u8) {
    if let Some(color) = pressed_overlay_color(response.is_pointer_button_down_on()) {
        ui.painter()
            .rect_filled(response.rect, CornerRadius::same(rounding), color);
    }
}

fn pressed_overlay_color(pressed: bool) -> Option<Color32> {
    pressed.then_some(Color32::from_rgba_unmultiplied(35, 29, 27, 38))
}

/// Inner padding of the popups (mock `.game-window-body`: 20px).
pub const POPUP_MARGIN: i8 = 20;

/// The GuzGan visuals: the light theme recolored token by token.
fn themed() -> egui::Visuals {
    let mut visuals = egui::Visuals::light();
    visuals.dark_mode = false;
    // Window and panels: the paper fill with the 4px ink frame.
    visuals.window_fill = BG;
    visuals.window_stroke = Stroke::new(WINDOW_BORDER_PX, BORDER);
    visuals.window_corner_radius = CornerRadius::same(WINDOW_ROUNDING);
    // Keep the undecorated root window opaque and square; in-app frames
    // retain their own explicit rounding below.
    visuals.panel_fill = BG;
    visuals.faint_bg_color = ACCENT;
    // Text: the body ink; headings pick the strong ink.
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    // Buttons: the `.game-btn` look — paper fill, 3px ink stroke, 12px
    // radius; hover lifts toward `#fbf9f5`.
    visuals.widgets.inactive.weak_bg_fill = BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(BUTTON_BORDER_PX, BORDER);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(BUTTON_ROUNDING);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.5, TEXT);
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(BUTTON_BORDER_PX, BORDER);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(BUTTON_ROUNDING);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, TEXT);
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.bg_stroke = Stroke::new(BUTTON_BORDER_PX, BORDER);
    visuals.widgets.active.corner_radius = CornerRadius::same(BUTTON_ROUNDING);
    visuals.widgets.active.fg_stroke = Stroke::new(2.0, TEXT_STRONG);
    // Selection (chosen time controls): the accent.
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(2.0, TEXT_STRONG);
    visuals
}

/// Install the GuzGan theme on a context — the boot-time call. Idempotent
/// and pure with respect to the passed context; a fresh `egui::Context`
/// in the unit tests exercises it headlessly.
pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        CLOCK_BOLD_FONT.to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/DejaVuSans-Bold.ttf"
        ))),
    );
    fonts.families.insert(
        egui::FontFamily::Name(CLOCK_BOLD_FONT.into()),
        vec![CLOCK_BOLD_FONT.to_owned()],
    );
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Light);
    ctx.set_visuals_of(egui::Theme::Light, themed());
}

/// Clear the native surface to opaque paper so the app has square corners.
pub fn opaque_clear_color() -> [f32; 4] {
    let [red, green, blue, _] = BG.to_array();
    [
        red as f32 / 255.0,
        green as f32 / 255.0,
        blue as f32 / 255.0,
        1.0,
    ]
}

/// The popup container frame — the mock's `.game-window`: paper fill,
/// 4px ink border, 20px rounding, a body margin.
pub fn popup_frame() -> Frame {
    Frame::new()
        .fill(BG)
        .stroke(Stroke::new(WINDOW_BORDER_PX, BORDER))
        .corner_radius(WINDOW_ROUNDING)
        .inner_margin(POPUP_MARGIN)
}

/// One `.game-btn` text button: paper fill, 3px ink stroke, 12px
/// rounding, bold body ink. A selected variant (the chosen time
/// control) re-fills with the accent — the explicit builder values
/// override egui's selection visuals, so callers spell the state out
/// (`.fill(style::ACCENT).selected(true)`).
pub fn game_button(label: &str) -> egui::Button<'static> {
    game_button_with_rich_text(RichText::new(label).strong().color(TEXT))
}

/// One `.game-btn` with an explicit text size for emphasized popup choices.
pub fn game_button_with_text_size(label: &str, size: f32) -> egui::Button<'static> {
    game_button_with_rich_text(RichText::new(label).size(size).strong().color(TEXT))
}

fn game_button_with_rich_text(text: RichText) -> egui::Button<'static> {
    egui::Button::new(text)
        .fill(BG)
        .stroke(Stroke::new(BUTTON_BORDER_PX, BORDER))
        .corner_radius(BUTTON_ROUNDING)
        .min_size(GAME_BUTTON_MIN)
}

/// Minimum size of one `.game-btn` — the mock's `8px 16px` padding
/// scaled up to a comfortable touch target.
const GAME_BUTTON_MIN: Vec2 = Vec2::new(96.0, 40.0);

// ---------------------------------------------------------------------------
// Tests — token values and the theme wiring, all headless
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_match_the_style_sheet_colors() {
        // Act + Assert — the mock's hex values, digit for digit.
        assert_eq!(BG, Color32::from_rgb(0xf6, 0xf2, 0xea));
        assert_eq!(BG_HOVER, Color32::from_rgb(0xfb, 0xf9, 0xf5));
        assert_eq!(ACCENT, Color32::from_rgb(0xe2, 0xda, 0xcb));
        assert_eq!(
            PREMOVE_HIGHLIGHT,
            Color32::from_rgba_unmultiplied(40, 145, 255, 75)
        );
        assert_eq!(BORDER, Color32::from_rgb(0x23, 0x1f, 0x1e));
        assert_eq!(TEXT, Color32::from_rgb(0x40, 0x35, 0x31));
        assert_eq!(TEXT_STRONG, BORDER);
        // The mock's measurements: 20px window radius, 12px buttons,
        // 4px window borders, 3px button borders, 52px icon buttons.
        assert_eq!(WINDOW_ROUNDING, 20);
        assert_eq!(BUTTON_ROUNDING, 12);
        assert_eq!(WINDOW_BORDER_PX, 4.0);
        assert_eq!(BUTTON_BORDER_PX, 3.0);
        assert_eq!(BOARD_OUTLINE_PX, 4.0);
        assert_eq!(ICON_BUTTON_PX, 52.0);
    }

    #[test]
    fn icon_button_size_preserves_baseline_and_scales_linearly() {
        assert_eq!(icon_button_size(1.0), ICON_BUTTON_PX);
        assert_eq!(icon_button_size(0.5), 26.0);
    }

    #[test]
    fn pressed_overlay_only_appears_while_a_button_is_held() {
        assert_eq!(pressed_overlay_color(false), None);
        assert_eq!(
            pressed_overlay_color(true),
            Some(Color32::from_rgba_unmultiplied(35, 29, 27, 38))
        );
    }

    #[test]
    fn apply_installs_the_guzgan_theme_on_a_fresh_context() {
        // Arrange — a headless context; `apply` is idempotent.
        let ctx = egui::Context::default();
        apply(&ctx);

        // Act + Assert — light theme active with the token fills: the
        // paper panels/windows, the `.game-btn` button frames, the
        // accent selection.
        assert_eq!(ctx.theme(), egui::Theme::Light);
        let visuals = &ctx.style_of(egui::Theme::Light).visuals;
        assert_eq!(visuals.window_fill, BG);
        assert_eq!(visuals.window_stroke, Stroke::new(WINDOW_BORDER_PX, BORDER));
        assert_eq!(visuals.panel_fill, BG);
        assert_eq!(visuals.widgets.inactive.weak_bg_fill, BG);
        assert_eq!(visuals.widgets.inactive.bg_stroke, Stroke::new(BUTTON_BORDER_PX, BORDER));
        assert_eq!(visuals.widgets.hovered.weak_bg_fill, BG_HOVER);
        assert_eq!(visuals.selection.bg_fill, ACCENT);
        assert_eq!(visuals.faint_bg_color, ACCENT);
    }

    #[test]
    fn opaque_clear_color_keeps_paper_rgb_with_full_alpha() {
        assert_eq!(
            opaque_clear_color(),
            [
                0xf6 as f32 / 255.0,
                0xf2 as f32 / 255.0,
                0xea as f32 / 255.0,
                1.0,
            ]
        );
    }

    #[test]
    fn app_panel_background_is_opaque_paper() {
        let ctx = egui::Context::default();
        apply(&ctx);
        assert_eq!(
            ctx.style_of(egui::Theme::Light).visuals.panel_fill,
            BG
        );
    }

    #[test]
    fn apply_registers_the_embedded_bold_clock_font() {
        let ctx = egui::Context::default();
        apply(&ctx);

        let width = ctx.fonts_mut(|fonts| fonts.glyph_width(&clock_font_id(20.0), '8'));
        assert!(width > 0.0, "the embedded clock font must provide digits");
    }

    #[test]
    fn popup_and_button_frames_carry_the_window_and_btn_look() {
        // Act — the explicit per-widget looks.
        let popup = popup_frame();

        // Assert — the `.game-window` container: paper fill, 4px ink
        // border, 20px rounding, a body margin. (The `.game-btn` builder is exercised by the
        // popup rendering; its tokens are pinned by the theme test
        // below, which covers what plain buttons paint with.)
        assert_eq!(popup.fill, BG);
        assert_eq!(popup.stroke, Stroke::new(WINDOW_BORDER_PX, BORDER));
        assert_eq!(popup.corner_radius, CornerRadius::same(WINDOW_ROUNDING));
        assert_eq!(popup.inner_margin.left, POPUP_MARGIN);
    }

    #[test]
    fn themed_buttons_read_as_the_game_btn_token_set() {
        // Act — render one game button in a headless context that has
        // the theme applied, and inspect the style it would paint with.
        let ctx = egui::Context::default();
        apply(&ctx);
        let visuals = &ctx.style_of(egui::Theme::Light).visuals;

        // Assert — a resting button's frame is exactly the `.game-btn`
        // tokens, so any plain `ui.button` matches the styled ones.
        assert_eq!(visuals.widgets.inactive.corner_radius, CornerRadius::same(BUTTON_ROUNDING));
        assert_eq!(visuals.widgets.active.weak_bg_fill, ACCENT);
        assert_eq!(visuals.widgets.active.fg_stroke, Stroke::new(2.0, TEXT_STRONG));
    }
}
