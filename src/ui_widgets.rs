//! Shared egui widgets used by both the native and browser applications.

use eframe::egui::{self, Color32, Frame, Image, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use shakmaty::{CastlingMode, Color, Role};

use crate::board::{self, BoardAction, Orientation};
use crate::clock::TimeControl;
use crate::game::GameState;
use crate::design;
use crate::rating::{RatingCategory, RatingSet};
use crate::rodent::{PersonalityProfile, PersonalitySelection};
use crate::style;
use crate::ui_flow::{
    PlayableSession, ResultPopup, Screen, SetupState, StandingScore, ToolbarAction,
    action_available, clock_display, clock_order, color_name, glicko_slider_bounds,
    personality_picker_visible, result_presentation, result_symbol, toolbar_offers,
};

/// Side length of the result popup's symbol, in px.
pub const RESULT_SYMBOL_PX: f32 = 160.0;
/// Content width of the setup popup, in px.
pub const SETUP_POPUP_PX: f32 = 340.0;
/// Font size of the time-control choices in the setup popup.
pub const SETUP_TIME_CONTROL_TEXT_PX: f32 = 18.0;
/// Fixed width of each time-control button so all four fit in the popup.
pub const SETUP_TIME_CONTROL_WIDTH_PX: f32 = 72.0;
/// Height of the time-control buttons.
pub const SETUP_TIME_CONTROL_HEIGHT_PX: f32 = 40.0;
/// Font size of the compact variant rating labels above the time controls.
pub const SETUP_RATING_LABEL_TEXT_PX: f32 = 13.0;
/// Height reserved for one rating label row.
pub const SETUP_RATING_LABEL_HEIGHT_PX: f32 = 18.0;
/// Gap between the rating labels and their time controls, in px.
pub const SETUP_RATING_LABEL_GAP_PX: f32 = 4.0;
/// Horizontal margin around the rating slider, in px.
pub const SETUP_SLIDER_MARGIN_PX: f32 = 10.0;
/// Content width of the result popup, in px.
pub const RESULT_POPUP_PX: f32 = 320.0;
const PERSONALITY_TILE_REFERENCE_PX: f32 = 144.0;
/// Maximum side length of one personality tile in the picker.
pub const PERSONALITY_TILE_PX: f32 = PERSONALITY_TILE_REFERENCE_PX * 0.75;
/// Gap between personality tiles.
const PERSONALITY_GRID_GAP_PX: f32 = 8.0;
const PERSONALITY_ACTION_BUTTON_WIDTH_PX: f32 = 96.0;
const PERSONALITY_ACTION_BUTTON_HEIGHT_PX: f32 = 40.0;
const PERSONALITY_POPUP_VIEWPORT_INSET_PX: f32 = 16.0;
/// Vertical rhythm between the popup's sections, in px.
pub const POPUP_GAP: f32 = 12.0;
const PERSONALITY_GRID_ACTION_GAP_PX: f32 = 2.0 * POPUP_GAP;
/// Edge of one color-choice king tile in the setup popup, in px.
pub const KING_TILE_PX: f32 = 96.0;
/// Inset keeping the king art off its tile's border, in px.
pub const KING_TILE_INSET: f32 = 8.0;
/// Gap between the two clock tiles and before them after the icons, px.
pub const CLOCK_GAP_PX: f32 = 8.0;
/// Right inset for the clock group, so both clocks sit slightly left of the edge.
pub const CLOCK_RIGHT_INSET_PX: f32 = 2.0;
/// Font size of one clock readout at the baseline layout scale.
pub const CLOCK_TEXT_PX: f32 = 20.0;
/// Fixed minimum width of one clock tile, so digits never jitter it.
pub const CLOCK_TILE_WIDTH_PX: f32 = 88.0;
/// Clock tile height, 4px shorter than the toolbar icons.
pub const CLOCK_TILE_HEIGHT_PX: f32 = style::ICON_BUTTON_PX - 4.0;

/// Outcome of one rendered modal popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupClick {
    None,
    Cancel,
    Play,
    Ok,
    PersonalityCancel,
    PersonalityOk,
}

pub fn clock_tile_size(scale: f32) -> Vec2 {
    Vec2::new(CLOCK_TILE_WIDTH_PX * scale, CLOCK_TILE_HEIGHT_PX * scale)
}

pub fn clock_gap(scale: f32) -> f32 {
    CLOCK_GAP_PX * scale
}

pub fn clock_group_leading_space(available_width: f32, group_width: f32, scale: f32) -> f32 {
    (available_width - group_width - CLOCK_RIGHT_INSET_PX * scale).max(0.0)
}

pub fn clock_font_size(scale: f32) -> f32 {
    CLOCK_TEXT_PX * scale
}

/// Render the top toolbar panel: icons for the active screen plus the
/// clock readout while playing.
pub fn toolbar_panel_ui<S: PlayableSession>(
    ui: &mut Ui,
    screen: &Screen<S>,
    scale: f32,
    chess960_enabled: bool,
    personality: Option<&PersonalitySelection>,
) -> Option<ToolbarAction> {
    let mut toolbar = None;
    egui::Panel::top("toolbar")
        .exact_size(style::icon_button_size(scale))
        .frame(
            Frame::new()
                .fill(style::BOARD_DARK)
                .inner_margin(egui::Margin::ZERO),
        )
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                toolbar = toolbar_row_ui(
                    ui,
                    screen,
                    scale,
                    chess960_enabled,
                );
                if personality_picker_visible(screen, personality) {
                    let tile_size = style::icon_button_size(scale);
                    ui.add_space((ui.available_width() - tile_size).max(0.0));
                    if let Some(selection) = personality
                        && personality_toolbar_button_ui(ui, selection, scale).clicked()
                    {
                        toolbar = Some(ToolbarAction::Personality);
                    }
                }
                if let Screen::Playing(session) = screen {
                    let clock_group_width = 2.0 * clock_tile_size(scale).x
                        + clock_gap(scale)
                        + ui.spacing().item_spacing.x;
                    ui.add_space(clock_group_leading_space(
                        ui.available_width(),
                        clock_group_width,
                        scale,
                    ));
                    clock_readout_ui(ui, session, scale);
                }
            });
        });
    toolbar
}

/// The toolbar's icon row: exactly the screen's offers, each actionable
/// per [`action_available`].
pub fn toolbar_row_ui<S: PlayableSession>(
    ui: &mut Ui,
    screen: &Screen<S>,
    scale: f32,
    chess960_enabled: bool,
) -> Option<ToolbarAction> {
    let mut clicked = None;
    for action in toolbar_offers(screen, chess960_enabled) {
        let tooltip = action.tooltip();
        let widget = icon_image(*action)
            .fit_to_exact_size(Vec2::splat(style::icon_button_size(scale)))
            .sense(Sense::click())
            .alt_text(tooltip);
        let enabled = action_available(*action, screen);
        let response = ui.add_enabled(enabled, widget).on_hover_text(tooltip);
        style::paint_pressed_overlay(ui, &response, (7.0 * scale).round() as u8);
        if response.clicked() {
            clicked = Some(*action);
        }
    }
    clicked
}

/// The registry SVG of one toolbar action.
pub fn icon_image(action: ToolbarAction) -> Image<'static> {
    match action {
        ToolbarAction::NewGame => design::icon_new(),
        ToolbarAction::NewGameChess960 => design::icon_chess960(),
        ToolbarAction::Personality => {
            unreachable!("the picker uses its committed profile tile, not a generic toolbar icon")
        }
        ToolbarAction::Flip => design::icon_flip(),
        ToolbarAction::TakeBack => design::icon_takeback(),
        ToolbarAction::Resign => design::icon_resign(),
        ToolbarAction::OfferDraw => design::icon_draw(),
        ToolbarAction::Prev => design::icon_prev(),
        ToolbarAction::Next => design::icon_next(),
    }
}

/// Render the right-aligned picker button using the committed profile's
/// own tile, never a draft tile.
fn personality_toolbar_button_ui(
    ui: &mut Ui,
    selection: &PersonalitySelection,
    scale: f32,
) -> egui::Response {
    let profile = committed_personality_profile(selection)
        .expect("committed personality is supported");
    let tooltip = format!("{} personality", profile.name);
    let response = ui
        .add(
            profile
                .icon()
                .expect("supported personality has a registered icon")
                .fit_to_exact_size(Vec2::splat(style::icon_button_size(scale)))
                .sense(Sense::click())
                .alt_text(profile.name),
        )
        .on_hover_text(tooltip);
    style::paint_pressed_overlay(ui, &response, (7.0 * scale).round() as u8);
    response
}

fn committed_personality_profile(
    selection: &PersonalitySelection,
) -> Option<&'static PersonalityProfile> {
    let committed = selection.committed()?;
    selection
        .supported()
        .iter()
        .find(|profile| profile.name == committed)
        .copied()
}

/// Text shown when a personality tile is hovered.
pub fn personality_tooltip(profile: &PersonalityProfile) -> String {
    format!("{}\n{}", profile.name, profile.description)
}

/// The personality picker: all supported profiles in a 4×4 grid. Tile
/// clicks stage a draft; the caller commits or discards it from the popup
/// result so both app shells share identical state semantics.
pub fn personality_popup_ui(
    ui: &mut Ui,
    selection: &mut PersonalitySelection,
    viewport_size: Vec2,
) -> PopupClick {
    show_personality_popup(ui.ctx(), selection, viewport_size)
}

fn show_personality_popup(
    ctx: &egui::Context,
    selection: &mut PersonalitySelection,
    viewport_size: Vec2,
) -> PopupClick {
    let mut result = PopupClick::None;
    egui::Modal::new(egui::Id::unique("guzgan-personality"))
        .frame(style::popup_frame())
        .show(ctx, |ui| {
            result = personality_popup_content_ui(ui, selection, viewport_size);
        });
    result
}

fn personality_popup_content_ui(
    ui: &mut Ui,
    selection: &mut PersonalitySelection,
    viewport_size: Vec2,
) -> PopupClick {
    let mut click = PopupClick::None;
    let tile_size = personality_tile_size(viewport_size);
    let grid_width = personality_grid_width(tile_size);
    let grid_max_height = personality_grid_max_height(viewport_size.y, grid_width);
    ui.set_width(grid_width);
    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if personality_grid_content_height(tile_size) <= grid_max_height {
            personality_grid_ui(ui, selection, tile_size);
        } else {
            egui::ScrollArea::vertical()
                .id_salt("personality-grid")
                .max_height(grid_max_height)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| personality_grid_ui(ui, selection, tile_size));
        }
        ui.add_space(PERSONALITY_GRID_ACTION_GAP_PX);
        let content_width = grid_width;
        if personality_actions_fit_horizontally(grid_width) {
            let action_side_space =
                ((content_width - personality_action_row_width()) * 0.5).max(0.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(action_side_space);
                personality_cancel_button_ui(ui, &mut click);
                ui.add_space(PERSONALITY_GRID_GAP_PX);
                personality_ok_button_ui(ui, &mut click);
                ui.add_space(action_side_space);
            });
        } else {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = PERSONALITY_GRID_GAP_PX;
                personality_cancel_button_ui(ui, &mut click);
                personality_ok_button_ui(ui, &mut click);
            });
        }
    });
    click
}

fn personality_grid_max_height(viewport_height: f32, grid_width: f32) -> f32 {
    let frame_reserve = 2.0 * (style::POPUP_MARGIN as f32 + style::WINDOW_BORDER_PX);
    let actions_reserve =
        PERSONALITY_GRID_ACTION_GAP_PX + personality_action_row_height(grid_width);
    (viewport_height - frame_reserve - actions_reserve - PERSONALITY_POPUP_VIEWPORT_INSET_PX)
        .max(0.0)
}

fn personality_tile_size(viewport_size: Vec2) -> f32 {
    let popup_width_reserve = 2.0
        * (style::POPUP_MARGIN as f32
            + style::WINDOW_BORDER_PX
            + PERSONALITY_POPUP_VIEWPORT_INSET_PX);
    let tile_width = (viewport_size.x
        - popup_width_reserve
        - 3.0 * PERSONALITY_GRID_GAP_PX)
        / 4.0;
    tile_width.clamp(36.0, PERSONALITY_TILE_PX)
}

fn personality_grid_width(tile_size: f32) -> f32 {
    4.0 * tile_size + 3.0 * PERSONALITY_GRID_GAP_PX
}

fn personality_grid_content_height(tile_size: f32) -> f32 {
    4.0 * tile_size + 3.0 * PERSONALITY_GRID_GAP_PX
}

fn personality_action_row_width() -> f32 {
    2.0 * PERSONALITY_ACTION_BUTTON_WIDTH_PX + PERSONALITY_GRID_GAP_PX
}

fn personality_actions_fit_horizontally(grid_width: f32) -> bool {
    grid_width >= personality_action_row_width()
}

fn personality_action_row_height(grid_width: f32) -> f32 {
    if personality_actions_fit_horizontally(grid_width) {
        PERSONALITY_ACTION_BUTTON_HEIGHT_PX
    } else {
        2.0 * PERSONALITY_ACTION_BUTTON_HEIGHT_PX + PERSONALITY_GRID_GAP_PX
    }
}

fn personality_cancel_button_ui(ui: &mut Ui, click: &mut PopupClick) {
    let cancel = ui.add(style::game_button("Cancel"));
    style::paint_pressed_overlay(ui, &cancel, style::BUTTON_ROUNDING);
    if cancel.clicked() {
        *click = PopupClick::PersonalityCancel;
    }
}

fn personality_ok_button_ui(ui: &mut Ui, click: &mut PopupClick) {
    let ok = ui.add(style::game_button("OK"));
    style::paint_pressed_overlay(ui, &ok, style::BUTTON_ROUNDING);
    if ok.clicked() {
        *click = PopupClick::PersonalityOk;
    }
}

fn personality_grid_ui(ui: &mut Ui, selection: &mut PersonalitySelection, tile_size: f32) {
    let profiles = selection.supported().to_vec();
    let grid_width = personality_grid_width(tile_size);
    for (row_index, row) in profiles.chunks(4).enumerate() {
        if row_index > 0 {
            ui.add_space(PERSONALITY_GRID_GAP_PX);
        }
        let row_width = row.len() as f32 * tile_size
            + row.len().saturating_sub(1) as f32 * PERSONALITY_GRID_GAP_PX;
        let side_space = (grid_width - row_width).max(0.0) * 0.5;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(side_space);
            for (index, profile) in row.iter().enumerate() {
                if index > 0 {
                    ui.add_space(PERSONALITY_GRID_GAP_PX);
                }
                let response = personality_tile_ui(ui, profile, selection.draft(), tile_size);
                if response.clicked() {
                    selection.select(profile.name);
                }
            }
            ui.add_space(side_space);
        });
    }
}

fn personality_tile_ui(
    ui: &mut Ui,
    profile: &PersonalityProfile,
    draft: Option<&str>,
    tile_size: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(tile_size), Sense::click());
    let selected = draft == Some(profile.name);
    let painter = ui.painter_at(rect);
    profile
        .icon()
        .expect("supported personality has a registered icon")
        .paint_at(ui, rect.shrink(2.0));
    if selected {
        painter.rect_filled(
            rect.shrink(1.0),
            style::BUTTON_ROUNDING,
            style::PREMOVE_HIGHLIGHT,
        );
    }
    let response = response.on_hover_text(personality_tooltip(profile));
    style::paint_pressed_overlay(ui, &response, style::BUTTON_ROUNDING);
    response
}

/// The minimal clock readout: both sides' remaining time, the bottom
/// player's clock first.
pub fn clock_readout_ui<S: PlayableSession>(ui: &mut Ui, session: &S, scale: f32) {
    let (bottom, top) = clock_order(session.orientation());
    clock_tile(ui, session, bottom, scale);
    ui.add_space(clock_gap(scale));
    clock_tile(ui, session, top, scale);
}

/// One side's remaining time as a small fixed-width tile.
pub fn clock_tile<S: PlayableSession>(ui: &mut Ui, session: &S, color: Color, scale: f32) {
    let running = session.outcome().is_none()
        && session.clock_started()
        && session.game_clock().active() == color;
    let (rect, _) = ui.allocate_exact_size(clock_tile_size(scale), Sense::hover());
    let (fill, stroke, text) = if running {
        (
            style::ACCENT,
            Stroke::new(2.0, style::BORDER),
            style::TEXT_STRONG,
        )
    } else {
        (
            style::BOARD_DARK,
            Stroke::new(1.0, style::ACCENT),
            style::BG,
        )
    };
    let painter = ui.painter();
    painter.rect_filled(rect, style::BUTTON_ROUNDING, fill);
    painter.rect_stroke(rect, style::BUTTON_ROUNDING, stroke, StrokeKind::Inside);
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::centered_and_justified(
                egui::Direction::LeftToRight,
            )),
        |ui| {
            ui.label(
                RichText::new(clock_display(&session.game_clock().remaining(color)))
                    .font(style::clock_font_id(clock_font_size(scale)))
                    .color(text),
            );
        },
    );
}

/// The Setup popup: the `.game-window`-framed New Game form over the board.
pub fn setup_popup_ui(
    ui: &mut Ui,
    setup: &mut SetupState,
    ratings: [(&'static str, i64); 2],
) -> PopupClick {
    let mut click = PopupClick::None;
    egui::Modal::new(egui::Id::unique("guzgan-setup"))
        .frame(style::popup_frame())
        .show(ui.ctx(), |ui| {
            ui.set_width(SETUP_POPUP_PX);
            let item_spacing = ui.spacing().item_spacing.x;
            setup_time_controls_ui(ui, &mut setup.tc, ratings);
            ui.add_space(POPUP_GAP);

            centered_popup_row(ui, 2.0 * KING_TILE_PX + item_spacing, |ui| {
                for color in [Color::White, Color::Black] {
                    if king_tile(ui, color, setup.player_color == color).clicked() {
                        setup.player_color = color;
                    }
                }
            });
            ui.add_space(POPUP_GAP);

            setup_elo_slider_ui(ui, setup);
            ui.add_space(POPUP_GAP);

            if let Some(error) = setup.error.as_deref() {
                ui.label(RichText::new(error).color(Color32::RED));
                ui.add_space(POPUP_GAP);
            }

            let starting = setup.starting;
            centered_popup_row(ui, 2.0 * 96.0 + item_spacing, |ui| {
                let response = ui.add_enabled(!starting, style::game_button("Cancel"));
                style::paint_pressed_overlay(ui, &response, style::BUTTON_ROUNDING);
                if response.clicked() {
                    click = PopupClick::Cancel;
                }
                let response = ui.add_enabled(!starting, style::game_button("Play"));
                style::paint_pressed_overlay(ui, &response, style::BUTTON_ROUNDING);
                if response.clicked() {
                    click = PopupClick::Play;
                }
            });
        });
    click
}

/// The two rating values for the active start variant.
pub fn setup_rating_rows(ratings: &RatingSet, mode: CastlingMode) -> [(&'static str, i64); 2] {
    let (blitz, rapid) = match mode {
        CastlingMode::Standard => (RatingCategory::StandardBlitz, RatingCategory::StandardRapid),
        CastlingMode::Chess960 => (RatingCategory::Chess960Blitz, RatingCategory::Chess960Rapid),
    };
    [
        (
            "Blitz",
            ratings.get_category_or_default(blitz).rating.round() as i64,
        ),
        (
            "Rapid",
            ratings.get_category_or_default(rapid).rating.round() as i64,
        ),
    ]
}

/// The selected Glicko-2 strength with a slider spanning the popup's inner width.
pub fn setup_elo_slider_ui(ui: &mut Ui, setup: &mut SetupState) {
    let (min, max) = glicko_slider_bounds(setup.elo_bounds);
    ui.vertical(|column| {
        column.set_width(SETUP_POPUP_PX);
        let slider_width = SETUP_POPUP_PX - 2.0 * SETUP_SLIDER_MARGIN_PX;
        column.add_sized(
            Vec2::new(SETUP_POPUP_PX, 26.0),
            egui::Label::new(
                RichText::new(setup.selected_glicko.to_string())
                    .font(style::bold_font_id(SETUP_RATING_LABEL_TEXT_PX))
                    .color(style::TEXT_STRONG),
            )
            .halign(egui::Align::Center),
        );
        column.allocate_ui_with_layout(
            Vec2::new(SETUP_POPUP_PX, 24.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |row| {
                row.spacing_mut().item_spacing.x = 0.0;
                row.spacing_mut().slider_width = slider_width;
                row.add_space(SETUP_SLIDER_MARGIN_PX);
                row.scope(|slider_ui| {
                    style_rating_slider_track(slider_ui);
                    slider_ui.add_sized(
                        Vec2::new(slider_width, 24.0),
                        egui::Slider::new(&mut setup.selected_glicko, min..=max)
                            .show_value(false),
                    );
                });
                row.add_space(SETUP_SLIDER_MARGIN_PX);
            },
        );
    });
}

/// Total width of the four equal time-control buttons plus their gaps.
pub fn setup_time_controls_width(item_spacing: f32) -> f32 {
    let count = TimeControl::ALL.len() as f32;
    count * SETUP_TIME_CONTROL_WIDTH_PX + (count - 1.0) * item_spacing
}

/// Render the variant ratings above the centered four-control selector.
pub fn setup_time_controls_ui(
    ui: &mut Ui,
    selected_tc: &mut TimeControl,
    ratings: [(&'static str, i64); 2],
) {
    let item_spacing = ui.spacing().item_spacing.x;
    let controls_width = setup_time_controls_width(item_spacing);
    centered_popup_row(ui, controls_width, |row| {
        row.vertical(|column| {
            column.set_width(controls_width);
            setup_rating_labels_ui(column, ratings, controls_width);
            column.add_space(SETUP_RATING_LABEL_GAP_PX);
            column.horizontal(|controls| {
                for tc in TimeControl::ALL {
                    let selected = *selected_tc == tc;
                    let fill = if selected { style::ACCENT } else { style::BG };
                    let response = controls.add(
                        style::game_button_with_text_size(tc.label(), SETUP_TIME_CONTROL_TEXT_PX)
                            .min_size(Vec2::new(
                                SETUP_TIME_CONTROL_WIDTH_PX,
                                SETUP_TIME_CONTROL_HEIGHT_PX,
                            ))
                            .fill(fill)
                            .selected(selected),
                    );
                    style::paint_pressed_overlay(controls, &response, style::BUTTON_ROUNDING);
                    if response.clicked() {
                        *selected_tc = tc;
                    }
                }
            });
        });
    });
}

/// Render the two rounded ratings: Blitz left-aligned and Rapid right-aligned.
pub fn setup_rating_labels_ui(ui: &mut Ui, ratings: [(&'static str, i64); 2], width: f32) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(width, SETUP_RATING_LABEL_HEIGHT_PX),
        Sense::hover(),
    );
    let painter = ui.painter();
    let font = style::bold_font_id(SETUP_RATING_LABEL_TEXT_PX);
    painter.text(
        egui::pos2(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!("{}: {}", ratings[0].0, ratings[0].1),
        font.clone(),
        style::TEXT_STRONG,
    );
    painter.text(
        egui::pos2(rect.right(), rect.center().y),
        egui::Align2::RIGHT_CENTER,
        format!("{}: {}", ratings[1].0, ratings[1].1),
        font,
        style::TEXT_STRONG,
    );
}

/// Match the rating slider rail to the toolbar without recoloring other
/// selection widgets in the New Game popup.
pub fn style_rating_slider_track(ui: &mut Ui) {
    ui.style_mut().visuals.widgets.inactive.bg_fill = style::BOARD_DARK;
}

/// Place a normal horizontal row at the horizontal center of the popup.
pub fn centered_popup_row(ui: &mut Ui, content_width: f32, add_contents: impl FnOnce(&mut Ui)) {
    ui.horizontal(|row| {
        row.add_space(((row.available_width() - content_width).max(0.0)) * 0.5);
        add_contents(row);
    });
}

/// One selectable king tile for the white/black color choice.
pub fn king_tile(ui: &mut Ui, color: Color, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(KING_TILE_PX), Sense::click());
    let painter = ui.painter_at(rect);
    let fill = if selected { style::ACCENT } else { style::BG };
    painter.rect_filled(rect, style::BUTTON_ROUNDING, fill);
    painter.rect_stroke(
        rect,
        style::BUTTON_ROUNDING,
        Stroke::new(style::BUTTON_BORDER_PX, style::BORDER),
        StrokeKind::Inside,
    );
    design::piece(color, Role::King).paint_at(
        ui,
        rect.shrink2(Vec2::splat(KING_TILE_INSET + style::BUTTON_BORDER_PX)),
    );
    let response = response.on_hover_text(color_name(color));
    style::paint_pressed_overlay(ui, &response, style::BUTTON_ROUNDING);
    response
}

/// The Result popup over the final position.
pub fn result_popup_ui(ui: &mut Ui, popup: &ResultPopup) -> bool {
    let mut ok = false;
    egui::Modal::new(egui::Id::unique("guzgan-result"))
        .frame(style::popup_frame())
        .show(ui.ctx(), |ui| {
            ui.set_min_width(RESULT_POPUP_PX);
            ui.vertical_centered(|ui| {
                let presentation = result_presentation(popup);
                ui.add(
                    result_symbol(presentation.symbol)
                        .fit_to_exact_size(Vec2::splat(RESULT_SYMBOL_PX))
                        .alt_text(&presentation.headline),
                );
                ui.add_space(POPUP_GAP);
                ui.label(&presentation.headline);
                if let Some(note) = popup.persistence_note.as_deref() {
                    ui.add_space(POPUP_GAP);
                    ui.label(RichText::new(note).color(Color32::RED));
                }
                ui.add_space(POPUP_GAP);
                let response = ui.add(style::game_button("OK"));
                style::paint_pressed_overlay(ui, &response, style::BUTTON_ROUNDING);
                if response.clicked() {
                    ok = true;
                }
            });
        });
    ok
}

/// Render the board for the active screen.
pub fn flow_board_ui<S: PlayableSession>(
    ui: &mut Ui,
    screen: &Screen<S>,
    selected_start: &GameState,
    max_square: f32,
) -> BoardAction {
    let mut board_action = BoardAction::None;
    match screen {
        Screen::Start => {
            board::show_position_with_max_square(
                ui,
                selected_start.position(),
                None,
                Orientation::White,
                max_square,
            );
        }
        Screen::Playing(session) => {
            board_action = board::show_with_max_square(
                ui,
                session.game_state(),
                session.player_color(),
                session.orientation(),
                session.live() && session.game_state().turn() != session.player_color(),
                session.pending_premove(),
                max_square,
            );
        }
        Screen::Review(review) => {
            let (position, last_move) = review.viewed_position();
            board::show_position_with_max_square(
                ui,
                &position,
                last_move,
                review.orientation,
                max_square,
            );
        }
    }
    board_action
}

/// Unused import guard for shared standing score type re-exported by callers.
#[allow(dead_code)]
fn _standing_score_type_is_shared(_: StandingScore) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{OptionDecl, OptionType};
    use crate::rodent::PERSONALITY_PROFILES;

    fn selection(default: Option<&str>) -> PersonalitySelection {
        let declaration = OptionDecl {
            name: "Personality".to_owned(),
            option_type: OptionType::Combo,
            default: default.map(str::to_owned),
            min: None,
            max: None,
            vars: PERSONALITY_PROFILES
                .iter()
                .map(|profile| profile.name.to_owned())
                .collect(),
        };
        PersonalitySelection::new(Some(&declaration), None)
    }

    fn popup_frame(
        ctx: &egui::Context,
        selection: &mut PersonalitySelection,
        events: Vec<egui::Event>,
        size: Vec2,
    ) -> egui::FullOutput {
        popup_frame_with_click(ctx, selection, events, size).0
    }

    fn settled_popup_frame(
        ctx: &egui::Context,
        selection: &mut PersonalitySelection,
        size: Vec2,
    ) -> egui::FullOutput {
        let mut initial = popup_frame(ctx, selection, Vec::new(), size);
        initial.textures_delta.clear();
        popup_frame(ctx, selection, Vec::new(), size)
    }

    fn popup_frame_with_click(
        ctx: &egui::Context,
        selection: &mut PersonalitySelection,
        events: Vec<egui::Event>,
        size: Vec2,
    ) -> (egui::FullOutput, PopupClick) {
        let mut click = PopupClick::None;
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let mut viewports = egui::ViewportIdMap::default();
        viewports.insert(
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                inner_rect: Some(screen_rect),
                outer_rect: Some(screen_rect),
                ..Default::default()
            },
        );
        let output = ctx.run_ui(
            egui::RawInput {
                viewport_id: egui::ViewportId::ROOT,
                viewports,
                screen_rect: Some(screen_rect),
                events,
                ..Default::default()
            },
            |ui| {
                click = show_personality_popup(ui.ctx(), selection, size);
            },
        );
        (output, click)
    }

    fn click_popup_position(
        ctx: &egui::Context,
        selection: &mut PersonalitySelection,
        position: egui::Pos2,
        size: Vec2,
    ) -> PopupClick {
        let mut output = popup_frame(
            ctx,
            selection,
            vec![egui::Event::PointerMoved(position)],
            size,
        );
        output.textures_delta.clear();
        let mut output = popup_frame(
            ctx,
            selection,
            vec![egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            size,
        );
        output.textures_delta.clear();
        let (mut output, click) = popup_frame_with_click(
            ctx,
            selection,
            vec![egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            size,
        );
        output.textures_delta.clear();
        click
    }

    fn rendered_personality_tiles(output: &egui::FullOutput, tile_size: f32) -> Vec<egui::Rect> {
        let mut rects = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - (tile_size - 4.0)).abs() < 1.0
                        && (rect.rect.height() - (tile_size - 4.0)).abs() < 1.0 =>
                {
                    Some(egui::Rect::from_center_size(
                        rect.rect.center(),
                        Vec2::splat(tile_size),
                    ))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        rects.sort_by(|left, right| {
            left.top()
                .total_cmp(&right.top())
                .then_with(|| left.left().total_cmp(&right.left()))
        });
        rects.dedup_by(|left, right| left.min == right.min);
        rects
    }

    fn rendered_fills_at(output: &egui::FullOutput, rect: egui::Rect) -> Vec<Color32> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape) if shape.rect == rect => Some(shape.fill),
                _ => None,
            })
            .collect()
    }

    fn popup_frame_rect(output: &egui::FullOutput) -> egui::Rect {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape) if shape.stroke.width == style::WINDOW_BORDER_PX => {
                    Some(shape.rect)
                }
                _ => None,
            })
            .max_by(|left, right| left.area().total_cmp(&right.area()))
            .expect("popup frame is rendered")
    }

    fn text_center(output: &egui::FullOutput, value: &str) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.job.text == value => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()).center())
                }
                _ => None,
            })
            .unwrap_or_else(|| {
                let rendered = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                panic!("popup text `{value}` is rendered; found {rendered:?}")
            })
    }

    #[test]
    fn picker_visibility_requires_a_committed_supported_profile_and_nonplaying_screen() {
        let supported = selection(Some("Amanda"));
        let no_default = selection(None);

        assert!(personality_picker_visible(
            &Screen::<()>::Start,
            Some(&supported)
        ));
        assert!(personality_picker_visible(
            &Screen::<()>::Review(Box::new(crate::ui_flow::ReviewState {
                game: GameState::new(),
                view_ply: 0,
                orientation: Orientation::White,
            })),
            Some(&supported)
        ));
        assert!(!personality_picker_visible(
            &Screen::<()>::Playing(Box::new(())),
            Some(&supported)
        ));
        assert!(!personality_picker_visible(&Screen::<()>::Start, None));
        assert!(personality_picker_visible(
            &Screen::<()>::Start,
            Some(&no_default)
        ));
        assert!(!personality_picker_visible(
            &Screen::<()>::Start,
            Some(&PersonalitySelection::new(None, None))
        ));
    }

    #[test]
    fn picker_is_visible_when_uci_default_has_no_registered_tile() {
        let declaration = OptionDecl {
            name: "Personality".to_owned(),
            option_type: OptionType::Combo,
            default: Some("Unlisted".to_owned()),
            min: None,
            max: None,
            vars: vec!["Unlisted".to_owned(), "Amanda".to_owned()],
        };
        let selection = PersonalitySelection::new(Some(&declaration), None);

        assert_eq!(selection.committed(), Some("Amanda"));
        assert!(personality_picker_visible(
            &Screen::<()>::Start,
            Some(&selection)
        ));
    }

    #[test]
    fn current_personality_tile_uses_the_premove_blue_overlay() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        egui_extras::install_image_loaders(&ctx);
        let mut selection = selection(Some("Amanda"));
        let size = Vec2::new(800.0, 600.0);
        let mut output = settled_popup_frame(&ctx, &mut selection, size);

        let tiles = rendered_personality_tiles(&output, personality_tile_size(size));
        let selected_fills = rendered_fills_at(&output, tiles[0].shrink(1.0));
        let unselected_fills = rendered_fills_at(&output, tiles[1].shrink(1.0));
        let redundant_base_frames = tiles
            .iter()
            .filter(|tile| {
                rendered_fills_at(&output, **tile)
                    .iter()
                    .any(|fill| *fill != Color32::TRANSPARENT)
            })
            .count();
        output.textures_delta.clear();

        assert_eq!(
            redundant_base_frames, 0,
            "SVGs include their own rounded tile; the app must not paint a second rounded base frame"
        );
        assert_eq!(selected_fills.len(), 1);
        assert!(unselected_fills.is_empty());
        let overlay = selected_fills[0];
        assert!(overlay.a() > 0);
        assert!(overlay.b() > overlay.r(), "overlay is blue: {overlay:?}");
    }

    #[test]
    fn popup_frame_contains_grid_gap_and_centered_action_row() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        egui_extras::install_image_loaders(&ctx);
        let mut selection = selection(Some("Amanda"));
        let size = Vec2::new(2560.0, 1600.0);
        let mut output = settled_popup_frame(&ctx, &mut selection, size);

        let tiles = rendered_personality_tiles(&output, personality_tile_size(size));
        let frame = popup_frame_rect(&output);
        let cancel_center = text_center(&output, "Cancel");
        let ok_center = text_center(&output, "OK");
        let button_size = Vec2::new(96.0, 40.0);
        let last_tile_bottom = tiles.last().expect("all 16 tiles render").bottom();
        output.textures_delta.clear();

        assert_eq!(tiles.len(), 16);
        assert!(
            !output.shapes.iter().any(|clipped| matches!(
                &clipped.shape,
                egui::Shape::Text(text) if text.galley.job.text == "Rodent Personality"
            ))
        );
        assert!(
            tiles.iter().all(|tile| frame.contains_rect(*tile)),
            "popup frame {frame:?} should contain all tiles {tiles:?}"
        );
        assert!(frame.contains_rect(egui::Rect::from_center_size(cancel_center, button_size)));
        assert!(frame.contains_rect(egui::Rect::from_center_size(ok_center, button_size)));
        assert!((cancel_center.y - ok_center.y).abs() < 0.1);
        assert!(
            ((cancel_center.x + ok_center.x) * 0.5 - frame.center().x).abs() < 0.1,
            "buttons {cancel_center:?}, {ok_center:?} should center in frame {frame:?}"
        );
        let action_gap = cancel_center.y - button_size.y * 0.5 - last_tile_bottom;
        assert!(
            action_gap >= PERSONALITY_GRID_ACTION_GAP_PX,
            "action gap {action_gap} should be at least {PERSONALITY_GRID_ACTION_GAP_PX}px"
        );
    }

    #[test]
    fn each_partial_personality_grid_row_is_horizontally_centered() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        egui_extras::install_image_loaders(&ctx);
        let vars = PERSONALITY_PROFILES
            .iter()
            .take(15)
            .map(|profile| profile.name.to_owned())
            .collect();
        let declaration = OptionDecl {
            name: "Personality".to_owned(),
            option_type: OptionType::Combo,
            default: Some("Amanda".to_owned()),
            min: None,
            max: None,
            vars,
        };
        let mut selection = PersonalitySelection::new(Some(&declaration), None);
        let size = Vec2::new(800.0, 600.0);
        let mut output = settled_popup_frame(&ctx, &mut selection, size);

        let tiles = rendered_personality_tiles(&output, personality_tile_size(size));
        let frame = popup_frame_rect(&output);
        output.textures_delta.clear();

        assert_eq!(tiles.len(), 15);
        for row in tiles.chunks(4) {
            let row_center = (row[0].left() + row[row.len() - 1].right()) * 0.5;
            assert!(
                (row_center - frame.center().x).abs() < 0.1,
                "row center {row_center}, popup center {} for {row:?} in {frame:?}",
                frame.center().x
            );
        }
    }

    #[test]
    fn picker_toolbar_tile_tracks_committed_value_not_the_open_draft() {
        let mut selection = selection(Some("Amanda"));
        assert_eq!(
            committed_personality_profile(&selection).map(|profile| profile.name),
            Some("Amanda")
        );

        selection.select("Balanced");
        assert_eq!(selection.draft(), Some("Balanced"));
        assert_eq!(
            committed_personality_profile(&selection).map(|profile| profile.name),
            Some("Amanda")
        );

        selection.commit();
        assert_eq!(
            committed_personality_profile(&selection).map(|profile| profile.name),
            Some("Balanced")
        );
    }

    #[test]
    fn personality_hover_text_uses_each_readme_name_and_description() {
        for profile in &PERSONALITY_PROFILES {
            assert_eq!(
                personality_tooltip(profile),
                format!("{}\n{}", profile.name, profile.description)
            );
            assert!(profile.icon().is_some(), "{} has an icon", profile.name);
        }
    }

    #[test]
    fn headless_picker_renders_four_by_four_and_stages_only_the_clicked_draft() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        egui_extras::install_image_loaders(&ctx);
        let mut selection = selection(Some("Amanda"));

        let size = Vec2::new(800.0, 600.0);
        let mut output = settled_popup_frame(&ctx, &mut selection, size);
        let tiles = rendered_personality_tiles(&output, personality_tile_size(size));
        output.textures_delta.clear();
        assert_eq!(tiles.len(), 16);
        assert_eq!(selection.committed(), Some("Amanda"));

        let balanced_center = tiles[9].center();
        assert_eq!(
            click_popup_position(
                &ctx,
                &mut selection,
                balanced_center,
                Vec2::new(800.0, 600.0),
            ),
            PopupClick::None,
            "tiles do not close the popup"
        );

        assert_eq!(selection.draft(), Some("Balanced"));
        assert_eq!(selection.committed(), Some("Amanda"));

        let mut output = settled_popup_frame(&ctx, &mut selection, size);
        let cancel_center = text_center(&output, "Cancel");
        output.textures_delta.clear();
        assert_eq!(
            click_popup_position(&ctx, &mut selection, cancel_center, Vec2::new(800.0, 600.0),),
            PopupClick::PersonalityCancel
        );
        selection.cancel();
        assert_eq!(selection.draft(), Some("Amanda"));

        let mut output = settled_popup_frame(&ctx, &mut selection, size);
        let balanced_center = rendered_personality_tiles(&output, personality_tile_size(size))[9]
            .center();
        output.textures_delta.clear();
        let _ = click_popup_position(
            &ctx,
            &mut selection,
            balanced_center,
            Vec2::new(800.0, 600.0),
        );
        let mut output = settled_popup_frame(&ctx, &mut selection, size);
        let ok_center = text_center(&output, "OK");
        output.textures_delta.clear();
        assert_eq!(
            click_popup_position(&ctx, &mut selection, ok_center, Vec2::new(800.0, 600.0)),
            PopupClick::PersonalityOk
        );
        selection.commit();
        assert_eq!(selection.committed(), Some("Balanced"));
    }

    #[test]
    fn headless_picker_tiles_remain_visible_at_compact_and_baseline_sizes() {
        for size in [Vec2::new(440.0, 500.0), Vec2::new(1280.0, 800.0)] {
            let ctx = egui::Context::default();
            style::apply(&ctx);
            egui_extras::install_image_loaders(&ctx);
            let mut selection = selection(Some("Dynamic"));
            let mut output = settled_popup_frame(&ctx, &mut selection, size);
            let tile_size = personality_tile_size(size);
            let grid_width = personality_grid_width(tile_size);
            let tiles = rendered_personality_tiles(&output, tile_size);

            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let grid_content_height = personality_grid_content_height(tile_size);
            let all_tiles_visible = tiles.iter().all(|rect| screen.contains_rect(*rect));
            output.textures_delta.clear();
            assert_eq!(tiles.len(), 16, "viewport {size:?}");
            assert!(
                grid_content_height <= personality_grid_max_height(size.y, grid_width),
                "grid should not need scrolling at viewport {size:?}"
            );
            assert!(
                tiles.iter().all(|rect| {
                    (rect.width() - rect.height()).abs() < 1.0
                        && rect.width() <= PERSONALITY_TILE_PX
                }),
                "picker tiles are square and adapt to viewport {size:?}: {:?}",
                tiles
            );
            assert!(
                all_tiles_visible,
                "picker tiles fit viewport {size:?}: {:?}",
                tiles
            );
        }
    }

    #[test]
    fn personality_tile_icons_are_capped_at_75_percent_of_144px() {
        // Arrange: use a viewport large enough for the picker to reach its cap.
        let ctx = egui::Context::default();
        style::apply(&ctx);
        egui_extras::install_image_loaders(&ctx);
        let mut selection = selection(Some("Dynamic"));
        let size = Vec2::new(1400.0, 1100.0);
        let mut output = settled_popup_frame(&ctx, &mut selection, size);

        // Act: collect the rendered tile bounds at the configured maximum.
        let tile_size = personality_tile_size(size);
        let tiles = rendered_personality_tiles(&output, tile_size);
        output.textures_delta.clear();

        // Assert: the 108px tile cap is 75% of its former 144px reference.
        // Action-row dimensions remain unchanged.
        assert_eq!(PERSONALITY_TILE_REFERENCE_PX, 144.0);
        assert_eq!(PERSONALITY_TILE_PX, PERSONALITY_TILE_REFERENCE_PX * 0.75);
        assert_eq!(tile_size, 108.0);
        assert_eq!(tiles.len(), 16);
    }

    #[test]
    fn picker_uses_root_canvas_size_for_the_actual_browser_viewport() {
        let viewport_size = Vec2::new(1059.0, 898.0);
        let tile_size = personality_tile_size(viewport_size);
        let grid_width = personality_grid_width(tile_size);

        assert_eq!(viewport_size, Vec2::new(1059.0, 898.0));
        assert_eq!(tile_size, PERSONALITY_TILE_PX);
        assert!(personality_actions_fit_horizontally(grid_width));
        assert!(
            personality_grid_content_height(tile_size)
                <= personality_grid_max_height(viewport_size.y, grid_width),
            "the reported laptop viewport should fit the full grid without scrolling"
        );
    }

    #[test]
    fn personality_action_button_dimensions_remain_unchanged() {
        // Arrange: the popup action buttons retain their established 96x40 size.
        // Act: read the shared dimensions used to lay out both controls.
        let dimensions = Vec2::new(
            PERSONALITY_ACTION_BUTTON_WIDTH_PX,
            PERSONALITY_ACTION_BUTTON_HEIGHT_PX,
        );

        // Assert: resizing personality tiles never resizes OK or Cancel.
        assert_eq!(dimensions, Vec2::new(96.0, 40.0));
    }

    #[test]
    fn narrow_viewport_stacks_actions_without_clipping_the_picker() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        egui_extras::install_image_loaders(&ctx);
        let mut selection = selection(Some("Amanda"));
        let size = Vec2::new(220.0, 600.0);
        let mut output = settled_popup_frame(&ctx, &mut selection, size);

        let tile_size = personality_tile_size(size);
        let grid_width = personality_grid_width(tile_size);
        let tiles = rendered_personality_tiles(&output, tile_size);
        let frame = popup_frame_rect(&output);
        let cancel_center = text_center(&output, "Cancel");
        let ok_center = text_center(&output, "OK");
        output.textures_delta.clear();

        assert_eq!(tiles.len(), 16);
        assert!(tile_size < PERSONALITY_TILE_PX);
        assert!(!personality_actions_fit_horizontally(grid_width));
        assert_eq!(personality_action_row_height(grid_width), 88.0);
        assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(frame));
        assert!(tiles.iter().all(|tile| frame.contains_rect(*tile)));
        assert!(frame.contains_rect(egui::Rect::from_center_size(
            cancel_center,
            Vec2::new(
                PERSONALITY_ACTION_BUTTON_WIDTH_PX,
                PERSONALITY_ACTION_BUTTON_HEIGHT_PX
            ),
        )));
        assert!(frame.contains_rect(egui::Rect::from_center_size(
            ok_center,
            Vec2::new(
                PERSONALITY_ACTION_BUTTON_WIDTH_PX,
                PERSONALITY_ACTION_BUTTON_HEIGHT_PX
            ),
        )));
        assert!((cancel_center.x - ok_center.x).abs() < 0.1);
        assert!(
            ok_center.y - cancel_center.y
                >= PERSONALITY_ACTION_BUTTON_HEIGHT_PX + PERSONALITY_GRID_GAP_PX
        );
        assert_eq!(
            click_popup_position(&ctx, &mut selection, cancel_center, size),
            PopupClick::PersonalityCancel
        );
        assert_eq!(
            click_popup_position(&ctx, &mut selection, ok_center, size),
            PopupClick::PersonalityOk
        );
    }

    #[test]
    fn short_viewport_scrolls_grid_but_keeps_actions_visible_and_clickable() {
        // Arrange: render all profiles in a short viewport and capture the
        // initial scrollable grid and its fixed action row.
        let ctx = egui::Context::default();
        style::apply(&ctx);
        egui_extras::install_image_loaders(&ctx);
        let mut selection = selection(Some("Amanda"));
        let size = Vec2::new(800.0, 240.0);
        let mut output = settled_popup_frame(&ctx, &mut selection, size);

        assert_eq!(
            personality_tile_size(size),
            PERSONALITY_TILE_PX,
            "short viewports preserve desktop tile size and scroll the grid instead"
        );
        let tiles = rendered_personality_tiles(&output, personality_tile_size(size));
        let frame = popup_frame_rect(&output);
        let cancel_center = text_center(&output, "Cancel");
        let first_tile_center = tiles[0].center();
        let first_tile_top = tiles[0].top();
        let grid_bottom = cancel_center.y
            - PERSONALITY_ACTION_BUTTON_HEIGHT_PX * 0.5
            - PERSONALITY_GRID_ACTION_GAP_PX;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        output.textures_delta.clear();

        // Act: scroll inside the personality grid, then click each action.
        let mut output = popup_frame(
            &ctx,
            &mut selection,
            vec![
                egui::Event::PointerMoved(first_tile_center),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -80.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
        output.textures_delta.clear();
        let mut output = settled_popup_frame(&ctx, &mut selection, size);
        let scrolled_tiles = rendered_personality_tiles(&output, personality_tile_size(size));
        let scrolled_first_tile_top = scrolled_tiles[0].top();
        let scrolled_cancel_center = text_center(&output, "Cancel");
        let scrolled_ok_center = text_center(&output, "OK");
        output.textures_delta.clear();

        // Assert: the 4x4 content scrolls while both action controls stay
        // visible, inside the popup, and independently reachable by click.
        assert_eq!(tiles.len(), 16);
        assert_eq!(scrolled_tiles.len(), 16);
        assert!(
            frame.height() < size.y,
            "popup stays within viewport: {frame:?}"
        );
        assert!(
            screen.contains_rect(frame),
            "popup frame is fully visible: {frame:?}"
        );
        assert!(frame.contains_rect(egui::Rect::from_center_size(
            scrolled_cancel_center,
            Vec2::new(
                PERSONALITY_ACTION_BUTTON_WIDTH_PX,
                PERSONALITY_ACTION_BUTTON_HEIGHT_PX
            ),
        )));
        assert!(frame.contains_rect(egui::Rect::from_center_size(
            scrolled_ok_center,
            Vec2::new(
                PERSONALITY_ACTION_BUTTON_WIDTH_PX,
                PERSONALITY_ACTION_BUTTON_HEIGHT_PX
            ),
        )));
        assert!(
            (scrolled_first_tile_top - first_tile_top).abs() > 0.1,
            "wheel input scrolls personality tiles: {first_tile_top} -> {scrolled_first_tile_top}"
        );
        assert!(
            tiles.last().expect("last profile tile renders").bottom() > grid_bottom,
            "grid content exceeds its viewport and must scroll"
        );
        assert!(
            personality_grid_content_height(personality_tile_size(size))
                > personality_grid_max_height(
                    size.y,
                    personality_grid_width(personality_tile_size(size)),
                ),
            "short viewports require scrolling the personality grid"
        );
        assert_eq!(
            click_popup_position(&ctx, &mut selection, scrolled_cancel_center, size),
            PopupClick::PersonalityCancel
        );
        assert_eq!(
            click_popup_position(&ctx, &mut selection, scrolled_ok_center, size),
            PopupClick::PersonalityOk
        );
    }
}
