//! Shared egui widgets used by both the native and browser applications.

use eframe::egui::{self, Color32, Frame, Image, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use shakmaty::{CastlingMode, Color, Role};

use crate::board::{self, BoardAction, Orientation};
use crate::clock::TimeControl;
use crate::game::GameState;
use crate::pieces;
use crate::rating::{RatingCategory, RatingSet};
use crate::style;
use crate::ui_flow::{
    PlayableSession, ResultPopup, Screen, SetupState, StandingScore, ToolbarAction,
    action_available, clock_display, clock_order, color_name, result_presentation, result_symbol,
    toolbar_offers,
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
/// Vertical rhythm between the popup's sections, in px.
pub const POPUP_GAP: f32 = 12.0;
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
                toolbar = toolbar_row_ui(ui, screen, scale, chess960_enabled);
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
        ToolbarAction::NewGame => pieces::icon_new(),
        ToolbarAction::NewGameChess960 => pieces::icon_chess960(),
        ToolbarAction::Flip => pieces::icon_flip(),
        ToolbarAction::TakeBack => pieces::icon_takeback(),
        ToolbarAction::Resign => pieces::icon_resign(),
        ToolbarAction::OfferDraw => pieces::icon_draw(),
        ToolbarAction::Prev => pieces::icon_prev(),
        ToolbarAction::Next => pieces::icon_next(),
    }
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

/// The selected max-Elo value with a slider spanning the popup's inner width.
pub fn setup_elo_slider_ui(ui: &mut Ui, setup: &mut SetupState) {
    let (min, max) = setup.elo_bounds;
    ui.vertical(|column| {
        column.set_width(SETUP_POPUP_PX);
        let slider_width = SETUP_POPUP_PX - 2.0 * SETUP_SLIDER_MARGIN_PX;
        column.add_sized(
            Vec2::new(SETUP_POPUP_PX, 26.0),
            egui::Label::new(
                RichText::new(setup.max_elo.to_string())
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
                        egui::Slider::new(&mut setup.max_elo, min..=max).show_value(false),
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
    pieces::piece(color, Role::King).paint_at(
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
