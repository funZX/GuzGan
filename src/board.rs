//! Chess board widget: board.svg background, SVG pieces and overlays,
//! click-click move entry, promotion popup, view-only positions.
//!
//! Two public surfaces:
//! * [`show`] — the interactive board: it renders one frame from the
//!   current [`GameState`](crate::game::GameState) plus the current
//!   [`Orientation`] (the app layer owns the toggle) and reports what
//!   the player completed as a [`BoardAction`]. The app stays free of
//!   board geometry, hit-testing and promotion bookkeeping.
//! * [`show_position`] — the view-only board: the same background,
//!   pieces, check glow and last-move arrow for an arbitrary position,
//!   with no selection state, no click handling and no picker. The
//!   Start screen's static board and the Review screen's position
//!   browser render through it; clicks outside a live game land
//!   nowhere.
//!
//! * Rendering follows the official painter + allocate pattern with the
//!   egui 0.38 `Image::paint_at` extension for the SVG set: the square
//!   layout area is allocated; the user-authored `board.svg` image is
//!   painted full-bleed as the background (the White/natural view as-is,
//!   a1 dark bottom-left; the Black view renders the SAME image
//!   180-degrees rotated — square-color parity keeps both orientations
//!   correct, and the rotation only turns the painted mesh: the
//!   square<->rect geometry and the click mapping read the allocated
//!   rect and never see it); highlights are painted under the pieces,
//!   every piece is overlaid on its square rect, and the last-move arrow
//!   lands on top. Each `paint_at` rasterizes its SVG at the exact pixel
//!   size of the rect, so the whole board stays crisp at any window size
//!   and re-rasterizes when the window resizes.
//! * Interaction is click-click, driven by the pure [`click_outcome`]
//!   transition: the first click selects a piece of the player's color
//!   (only on their turn); a second click plays the legal move, reselects
//!   another own piece, or clears. Selection and legal targets are
//!   highlighted with the overlay SVGs. The state persists in egui's
//!   widget data — the immediate-mode home for stateful widgets — so
//!   `show` needs no state parameter; a ply stamp discards state left over
//!   from earlier positions (a move by either side, or a brand-new game).
//! * Overlays: the legal-move dot on empty targets, capture brackets on
//!   occupied ones, the check glow on the checked king, and the tapered
//!   last-move arrow rotated to aim from the move's origin at its
//!   destination in the current view.
//! * Promotion: a click onto a promotion target opens a centered modal
//!   with the registry's `promo` SVGs instead of moving; the picked role
//!   completes the move through the same legality check. Plain moves skip
//!   the popup.
//!
//! All decisions run through pure helpers over plain geometry and game
//! data — they carry the unit tests; `show`, `show_position` and the
//! paint siblings are a thin egui shell over them (test-coverage.md:
//! framework glue stays untested).

use eframe::egui::{
    Color32, CursorIcon, Id, Key, Modal, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use shakmaty::{Chess, Color, File, Move, Position, Rank, Role, Square};

use crate::game::{GameState, PremoveIntent};
use crate::{pieces, style};

/// Upper bound for one board square in px. The target range is ~72-96 px;
/// the board shrinks below that only when the window is smaller than the
/// app minimum — it always fits the available space instead of clipping.
/// Public so the app layer can size the window to fit the capped board
/// exactly (see [`board_side`]).
pub const MAX_SQUARE_PX: f32 = 96.0;
/// Board pieces paint larger than their square by this factor: the
/// traced SVGs carry generous transparent margins, and a real chess set
/// has tall pieces slightly overhanging the square above. The glyphs
/// stay centered and the square mapping is untouched.
const PIECE_SCALE: f32 = 1.2;
/// Fraction of the arrow SVG's viewBox occupied by its visible shaft,
/// from the stroked tail at y=242.375 to the stroked tip at y=13.625.
const ARROW_VISIBLE_SPAN: f32 = (242.0 + 0.375 - (14.0 - 0.375)) / 256.0;
/// Selection tint, drawn under the pieces on the selected square.
const SELECTED_TINT: Color32 = Color32::from_rgba_unmultiplied_const(155, 199, 0, 110);
/// Edge of one promotion badge in the picker row, in px.
const PROMO_BADGE_PX: f32 = 64.0;

/// What the player completed on the board during one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardAction {
    /// The player finished a move — click-click, or a promotion through
    /// the badge picker. The app applies it to the game and the clocks.
    MovePlayed(Move),
    /// The player queued a move intent while the engine is thinking.
    PremoveQueued(PremoveIntent),
    /// The player released a drag off-board while the engine was thinking.
    PremoveCancelled,
    /// The frame ended without a completed move.
    None,
}

/// Board orientation: which color sits at the bottom of the screen. The
/// app layer owns the toggle state (the Flip Board button); the board only
/// ever receives the current value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    /// White at the bottom: a1 dark, bottom-left; files left to right.
    White,
    /// Black at the bottom: the same square grid in reversed coordinates
    /// (both axes flipped; every square keeps its own color).
    Black,
}

impl Orientation {
    /// The orientation that puts `color` at the bottom — the default view
    /// for a player of that color.
    pub fn for_player(color: Color) -> Orientation {
        match color {
            Color::White => Orientation::White,
            Color::Black => Orientation::Black,
        }
    }

    /// The other way around — the Flip Board toggle's next value.
    pub fn flipped(self) -> Orientation {
        match self {
            Orientation::White => Orientation::Black,
            Orientation::Black => Orientation::White,
        }
    }

    /// Screen cell of `square`: `(row, col)`, both in 0..8, row 0 at the
    /// top, column 0 at the left.
    fn row_col(self, square: Square) -> (u32, u32) {
        let file = square.file().to_u32();
        let rank = square.rank().to_u32();
        match self {
            // Files left to right, rank 8 at the top down to rank 1.
            Orientation::White => (7 - rank, file),
            // Both axes flipped: the reversed-coordinate view.
            Orientation::Black => (rank, 7 - file),
        }
    }

    /// Inverse of [`Self::row_col`]; `row` and `col` must be in 0..8.
    fn square_from_row_col(self, row: u32, col: u32) -> Square {
        match self {
            Orientation::White => Square::from_coords(File::new(col), Rank::new(7 - row)),
            Orientation::Black => Square::from_coords(File::new(7 - col), Rank::new(row)),
        }
    }
}

/// Renders the board for one frame and reports the player's completed
/// move, if any.
///
/// Immediate-mode glue: reads the persisted interaction state, paints the
/// board image, the overlays and the SVG pieces with the drag-and-drop
/// interaction (press lifts the player's piece, release drops it), and
/// resolves the drop of this frame through the pure [`click_outcome`]
/// transition, renders the promotion picker when one is pending, and
/// persists the resulting state.
pub fn show(
    ui: &mut Ui,
    game: &GameState,
    player_color: Color,
    orientation: Orientation,
    can_queue_premove: bool,
    pending_premove: Option<PremoveIntent>,
) -> BoardAction {
    show_with_max_square(
        ui,
        game,
        player_color,
        orientation,
        can_queue_premove,
        pending_premove,
        MAX_SQUARE_PX,
    )
}

/// Responsive variant of [`show`], capped at `max_square_px` per square.
///
/// The board still shrinks to fit the available area, and always allocates
/// equal width and height. Existing callers can keep using [`show`] to
/// retain the original 96px square cap.
pub fn show_with_max_square(
    ui: &mut Ui,
    game: &GameState,
    player_color: Color,
    orientation: Orientation,
    can_queue_premove: bool,
    pending_premove: Option<PremoveIntent>,
    max_square_px: f32,
) -> BoardAction {
    let mut state = load_interaction(ui, game);
    let mut action = BoardAction::None;
    let premove = PremoveState {
        can_queue: can_queue_premove,
        pending: pending_premove,
    };

    match paint_board(
        ui,
        game,
        player_color,
        orientation,
        premove,
        max_square_px,
        &mut state,
    ) {
        None => {}
        Some(BoardRelease::Cancelled) => {
            // A release that never hit the board — outside the window or
            // beyond the board rect — returns the piece home and clears
            // everything (session decision: drags never linger).
            log::debug!("drop outcome: {state:?} released off-board -> cleared");
            state = InteractionState::Idle;
            if can_queue_premove {
                action = BoardAction::PremoveCancelled;
            }
        }
        Some(BoardRelease::PremoveCancelled) => {
            log::debug!("right-click or Escape cancelled the queued premove");
            state = InteractionState::Idle;
            action = BoardAction::PremoveCancelled;
        }
        Some(BoardRelease::Drop(dropped)) => {
            if can_queue_premove {
                if let InteractionState::PieceSelected { from } = state {
                    if premove_promotion_candidate(game, from, dropped, player_color) {
                        state = InteractionState::AwaitingPromotion {
                            from,
                            to: dropped,
                            premove: true,
                        };
                    } else {
                        action = BoardAction::PremoveQueued(PremoveIntent {
                            from,
                            to: dropped,
                            promotion: None,
                        });
                        state = InteractionState::Idle;
                    }
                } else {
                    state = InteractionState::Idle;
                }
            } else {
                match click_outcome(state, dropped, game, player_color) {
                ClickOutcome::Selection(next) => {
                    // Drag-only interaction: a drop never leaves a
                    // selection behind — the next press re-derives it.
                    log::debug!(
                        "drop outcome: {state:?} + {dropped:?} -> {next:?}, cleared after release"
                    );
                    state = InteractionState::Idle;
                }
                ClickOutcome::PromotionPending { from, to } => {
                    log::debug!(
                        "drop outcome: {state:?} + {dropped:?} -> promotion {from:?}->{to:?}"
                    );
                    state = InteractionState::AwaitingPromotion {
                        from,
                        to,
                        premove: false,
                    };
                }
                ClickOutcome::Move(m) => {
                    log::debug!("drop outcome: {state:?} + {dropped:?} -> move {m:?}");
                    state = InteractionState::Idle;
                    action = BoardAction::MovePlayed(m);
                }
                }
            }
        }
    }

    if let InteractionState::AwaitingPromotion { from, to, premove } = state
        && let Some(choice) = promotion_picker(ui, player_color)
    {
        match choice {
            PromotionPickerAction::Choose(role) if premove => {
                action = BoardAction::PremoveQueued(PremoveIntent {
                    from,
                    to,
                    promotion: Some(role),
                });
            }
            PromotionPickerAction::Choose(role) => {
                if let Some(m) = promotion_move(game, from, to, role) {
                    action = BoardAction::MovePlayed(m);
                }
            }
            PromotionPickerAction::Cancel => {}
        }
        state = InteractionState::Idle;
    }

    store_interaction(ui, game, state);
    action
}

/// Renders one frame of the board in **view-only** mode: the background,
/// pieces, check glow and last-move arrow of an arbitrary position, with
/// no interaction state, no click handling and no promotion picker —
/// the Start screen's static initial position and the Review screen's
/// position browser render through this. `last_move` is the viewed
/// ply's from/to squares (the arrow overlay); pass `None` when nothing
/// led to the position.
pub fn show_position(
    ui: &mut Ui,
    position: &Chess,
    last_move: Option<(Square, Square)>,
    orientation: Orientation,
) {
    show_position_with_max_square(
        ui,
        position,
        last_move,
        orientation,
        MAX_SQUARE_PX,
    );
}

/// Responsive variant of [`show_position`], capped at `max_square_px` per
/// square while keeping the view-only board square.
pub fn show_position_with_max_square(
    ui: &mut Ui,
    position: &Chess,
    last_move: Option<(Square, Square)>,
    orientation: Orientation,
    max_square_px: f32,
) {
    let available = ui.available_size();
    let shortest = available.x.min(available.y);
    let side = square_edge(shortest, max_square_px);
    let (board, _response) = ui.allocate_exact_size(Vec2::splat(side * 8.0), Sense::hover());

    paint_board_background(ui, board, orientation);
    if let Some(king) = checked_king(position) {
        pieces::highlight_check().paint_at(ui, square_rect(king, board, orientation));
    }
    paint_last_move_arrow(ui, board, last_move, orientation);
    paint_pieces_at(ui, board, position, orientation, None);
    paint_board_outline(ui, board);
}

/// Screen rect of `square` when the board covers `board`.
fn square_rect(square: Square, board: Rect, orientation: Orientation) -> Rect {
    let (row, col) = orientation.row_col(square);
    let side = board.width() / 8.0;
    let min = board.min + Vec2::new(col as f32 * side, row as f32 * side);
    Rect::from_min_size(min, Vec2::splat(side))
}

/// The square under a click position; `None` outside the board rect.
fn square_at(pos: Pos2, board: Rect, orientation: Orientation) -> Option<Square> {
    if !board.contains(pos) {
        return None;
    }
    let rel = pos - board.min;
    let side = board.width() / 8.0;
    // Clicks on the right/bottom edge resolve to the last column/row.
    let col = ((rel.x / side) as u32).min(7);
    let row = ((rel.y / side) as u32).min(7);
    Some(orientation.square_from_row_col(row, col))
}

/// Square edge in px for the shorter side of the available board area.
fn square_edge(shortest_side: f32, max_square_px: f32) -> f32 {
    (shortest_side / 8.0).min(max_square_px.max(0.0))
}

/// The board side length in points for the given available area — what
/// both render paths allocate. Public so the app layer can measure the
/// frame's chrome and auto-fit the window to the board.
pub fn board_side(available: Vec2) -> f32 {
    board_side_with_max_square(available, MAX_SQUARE_PX)
}

/// Responsive variant of [`board_side`] using a per-square maximum in px.
/// The returned length is the edge of a square board, capped by both the
/// available area and `max_square_px`.
pub fn board_side_with_max_square(available: Vec2, max_square_px: f32) -> f32 {
    square_edge(available.min_elem(), max_square_px) * 8.0
}

/// Click-click interaction state of the board widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InteractionState {
    /// Nothing selected.
    Idle,
    /// The player's piece on `from` is selected; its legal targets are
    /// highlighted.
    PieceSelected {
        from: Square,
    },
    /// A promotion `from` -> `to` is awaiting the role choice.
    AwaitingPromotion {
        from: Square,
        to: Square,
        premove: bool,
    },
}

/// The square whose piece (or pending promotion) the player selected.
fn selected_square(state: InteractionState) -> Option<Square> {
    match state {
        InteractionState::Idle => None,
        InteractionState::PieceSelected { from }
        | InteractionState::AwaitingPromotion { from, .. } => Some(from),
    }
}

/// [`InteractionState`] stamped with the game ply it was recorded at, so
/// state left over from another position (a move by either side, or a
/// brand-new game) is never mistaken for current.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Interaction {
    ply: usize,
    state: InteractionState,
}

/// The interaction state valid at the current ply; stored state from any
/// other ply is discarded.
fn refresh_interaction(stored: Option<Interaction>, ply: usize) -> InteractionState {
    match stored {
        Some(interaction) if interaction.ply == ply => interaction.state,
        _ => InteractionState::Idle,
    }
}

/// Storage key of the interaction state in egui's widget data. `Id::unique`
/// hashes its source deterministically, so the key is stable across frames.
fn interaction_id() -> Id {
    Id::unique("guzgan-board-interaction")
}

/// The interaction state carried over from the previous frame.
fn load_interaction(ui: &Ui, game: &GameState) -> InteractionState {
    let stored = ui.ctx().data(|data| data.get_temp::<Interaction>(interaction_id()));
    refresh_interaction(stored, game.uci_history().len())
}

/// Persists the interaction state for the next frame.
fn store_interaction(ui: &Ui, game: &GameState, state: InteractionState) {
    let interaction = Interaction {
        ply: game.uci_history().len(),
        state,
    };
    ui.ctx()
        .data_mut(|data| data.insert_temp(interaction_id(), interaction));
}

/// Effect of one board click on the interaction state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClickOutcome {
    /// The click only changed the selection (possibly to nothing).
    Selection(InteractionState),
    /// The click reached a promotion; the badge picker must open before
    /// the move is committed.
    PromotionPending {
        from: Square,
        to: Square,
    },
    /// The click completed a legal move.
    Move(Move),
}

/// Pure click-click transition: what a click on `clicked` does given the
/// current interaction state, the game and the player's color.
///
/// The rules, in order: a click while the promotion picker is open cancels
/// it and behaves like a fresh click; only the player interacts, and only
/// on their own turn; the first click selects one of their pieces; a
/// second click plays the legal move to that square (castling by the
/// king's landing square, promotions via the picker), reselects another
/// own piece — including the selected one — or clears the selection when
/// the square is no legal target.
fn click_outcome(
    state: InteractionState,
    clicked: Square,
    game: &GameState,
    player_color: Color,
) -> ClickOutcome {
    // A pending promotion is cancelled by any board click; the click is
    // then evaluated with nothing selected.
    let selected = match state {
        InteractionState::PieceSelected { from } => Some(from),
        InteractionState::Idle | InteractionState::AwaitingPromotion { .. } => None,
    };

    // Only the player moves, and only on their own turn.
    if game.turn() != player_color {
        return ClickOutcome::Selection(InteractionState::Idle);
    }

    let owns_clicked = game.position().board().color_at(clicked) == Some(player_color);

    match selected {
        // First click: select the player's piece, ignore everything else.
        None if owns_clicked => {
            ClickOutcome::Selection(InteractionState::PieceSelected { from: clicked })
        }
        None => ClickOutcome::Selection(InteractionState::Idle),

        // Check the legal move before reselection: a Chess960 castle can
        // land on its own rook's square or leave the king on its current
        // square.
        Some(from) => match game.move_from_to(from, clicked) {
            Some(m) => ClickOutcome::Move(m),
            None if clicked == from => {
                ClickOutcome::Selection(InteractionState::PieceSelected { from })
            }
            None if owns_clicked => {
                ClickOutcome::Selection(InteractionState::PieceSelected { from: clicked })
            }
            None if game.is_promotion(from, clicked) => {
                ClickOutcome::PromotionPending { from, to: clicked }
            }
            None => ClickOutcome::Selection(InteractionState::Idle),
        },
    }
}

/// One legal destination of the selected piece, in UI terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    square: Square,
    /// The move captures — covers en passant, where the destination square
    /// itself is empty.
    capture: bool,
}

/// The legal destinations of the piece on `from`: what the highlight
/// overlay paints for a selection.
fn legal_targets(game: &GameState, from: Square) -> Vec<Target> {
    game.moves_from(from)
        .into_iter()
        .map(|m| Target {
            square: game.move_input_target_square(m),
            capture: m.is_capture(),
        })
        .collect()
}

/// The legal promotion move `from` -> `to` with the chosen role — the
/// picker's completion step.
///
/// `None` when the pair is not a promotion in the current position;
/// pending state is always validated against the same frame's game, so
/// this is purely defensive.
fn promotion_move(game: &GameState, from: Square, to: Square, role: Role) -> Option<Move> {
    game.moves_from(from)
        .into_iter()
        .find(|m| m.is_promotion() && m.to() == to && m.promotion() == Some(role))
}

/// Human name of a promotion choice, for the badge alt texts.
fn role_name(role: Role) -> &'static str {
    match role {
        Role::King => "King",
        Role::Queen => "Queen",
        Role::Rook => "Rook",
        Role::Bishop => "Bishop",
        Role::Knight => "Knight",
        Role::Pawn => "Pawn",
    }
}

/// From/to squares parsed from the first four characters of a UCI move
/// string (a promotion suffix never affects them). `None` for anything
/// shorter or with invalid coordinates.
fn uci_squares(uci: &str) -> Option<(Square, Square)> {
    let bytes = uci.as_bytes();
    let from = Square::from_ascii(bytes.get(..2)?).ok()?;
    let to = Square::from_ascii(bytes.get(2..4)?).ok()?;
    Some((from, to))
}

/// The from/to squares of the most recent move, from the UCI history
/// tail — the input of the last-move arrow overlay.
fn last_move_squares(game: &GameState) -> Option<(Square, Square)> {
    uci_squares(game.uci_history().last()?)
}

/// The square of the checked king — the side to move when the position is
/// in check; `None` when nobody is.
fn checked_king(position: &Chess) -> Option<Square> {
    if position.is_check() {
        position.board().king_of(position.turn())
    } else {
        None
    }
}

/// Where the up-oriented last-move arrow sprite paints so its visible
/// tail and tip land exactly at `from_center` and `to_center`: the
/// viewBox rect is centered on the move midpoint and expanded to
/// compensate for transparent end margins, then rotated so the authored
/// up pose aims at the move direction. egui rotates with
/// [cos, -sin; sin, cos], so R(angle) * (0, -1) = (sin, -cos) — the
/// rotation is atan2(dx, -dy).
fn arrow_placement(from_center: Pos2, to_center: Pos2, side: f32) -> (Rect, f32) {
    let direction = to_center - from_center;
    let angle = direction.x.atan2(-direction.y);
    let midpoint = Pos2 {
        x: (from_center.x + to_center.x) / 2.0,
        y: (from_center.y + to_center.y) / 2.0,
    };
    let length = direction.length() / ARROW_VISIBLE_SPAN;
    (
        Rect::from_center_size(midpoint, Vec2::new(side, length)),
        angle,
    )
}

// ---------------------------------------------------------------------------
// Painting (thin egui shell over the helpers above)
// ---------------------------------------------------------------------------

/// Paints the board into a freshly allocated square rect and resolves
/// the click of this frame, if any, to a square.
/// What the pointer did to the board this frame.
enum BoardRelease {
    /// Press-drag-release that ended on `square`.
    Drop(Square),
    /// Right-click on the board or Escape while a premove is queued.
    PremoveCancelled,
    /// The button came up without the pointer over the board — outside
    /// the window or beyond the board rect: the piece returns home and
    /// nothing is selected.
    Cancelled,
}

#[derive(Clone, Copy)]
struct PremoveState {
    can_queue: bool,
    pending: Option<PremoveIntent>,
}

/// Right-click or Escape cancels only a queued premove that is currently
/// available to the board interaction.
fn should_cancel_premove(
    secondary_clicked: bool,
    escape_pressed: bool,
    premove: PremoveState,
) -> bool {
    (secondary_clicked || escape_pressed) && premove.can_queue && premove.pending.is_some()
}

fn paint_board(
    ui: &mut Ui,
    game: &GameState,
    player_color: Color,
    orientation: Orientation,
    premove: PremoveState,
    max_square_px: f32,
    state: &mut InteractionState,
) -> Option<BoardRelease> {
    let PremoveState {
        can_queue: can_queue_premove,
        pending: pending_premove,
    } = premove;
    let available = ui.available_size();
    let shortest = available.x.min(available.y);
    let side = square_edge(shortest, max_square_px);
    let (board, response) =
        ui.allocate_exact_size(Vec2::splat(side * 8.0), Sense::click_and_drag());

    // While the button is held AND the pointer stays over the board, the
    // press origin governs: the player's piece there is lifted — the
    // ghost follows the pointer until release. When the pointer leaves
    // the window mid-drag, egui's button-down flag stays latched, so the
    // gate is `contains_pointer`: the piece visibly returns home the
    // moment the mouse exits (session decision), and lifts again on
    // re-entry. The release frame is NOT a held frame: the stored
    // selection survives it and resolves the drop — pulling the
    // derivation in here would see `press_origin == None` and clobber
    // the state before the move lands. Pressing anything else cancels
    // stale selections, including a pending promotion picker.
    let pointer_on_board =
        response.contains_pointer() && ui.input(|i| i.pointer.primary_down());
    let lifted = if pointer_on_board {
        let origin = ui
            .input(|i| i.pointer.press_origin())
            .and_then(|pos| square_at(pos, board, orientation));
        match origin.filter(|sq| liftable_piece_at(game, *sq, player_color, can_queue_premove)) {
            Some(from) => {
                *state = InteractionState::PieceSelected { from };
                Some(from)
            }
            None => {
                *state = InteractionState::Idle;
                None
            }
        }
    } else {
        None
    };

    let painter = ui.painter_at(board);
    paint_board_background(ui, board, orientation);
    // The release frame still carries the stored selection so the drop
    // resolves below, but suppress its legal-target dots immediately.
    // Otherwise one stale frame paints them after the piece is released.
    let visual_state = release_highlight_state(
        *state,
        ui.input(|i| i.pointer.primary_released()),
    );
    paint_highlights(
        ui,
        &painter,
        board,
        game,
        orientation,
        visual_state,
        can_queue_premove,
    );
    paint_last_move_arrow(ui, board, last_move_squares(game), orientation);
    paint_premove_highlights(ui, board, pending_premove, orientation);
    // The lifted piece is not painted on its origin square — it rides
    // the pointer below.
    paint_pieces_at(ui, board, game.position(), orientation, lifted);
    paint_board_outline(ui, board);
    if let Some(from) = lifted
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        let piece = game
            .position()
            .board()
            .piece_at(from)
            .expect("a lifted square always holds the player's piece");
        let drag_square = Rect::from_center_size(pos, Vec2::splat(side));
        let piece_image = piece_rect(drag_square, piece.role);
        let pixels_per_point = ui.ctx().pixels_per_point();
        pieces::piece(piece.color, piece.role)
            .paint_at(ui, snap_piece_rect_to_pixels(piece_image, pixels_per_point));
    }

    // Cursor feedback: once a player's piece is lifted, keep the picking
    // hand until the primary button is released—even outside the board or
    // window, where `lifted` is intentionally None and the piece has
    // visually returned home.
    let primary_down = ui.input(|i| i.pointer.primary_down());
    if drag_cursor(*state, primary_down).is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    } else if response.hovered() {
        let liftable = response
            .hover_pos()
            .and_then(|pos| square_at(pos, board, orientation))
            .is_some_and(|sq| liftable_piece_at(game, sq, player_color, can_queue_premove));
        if liftable {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }

    let escape_pressed = ui.input(|input| input.key_pressed(Key::Escape));
    if should_cancel_premove(response.secondary_clicked(), escape_pressed, premove) {
        return Some(BoardRelease::PremoveCancelled);
    }

    // Release — with or without movement — drops the held piece: the
    // drop square runs through the same pure transition that a second
    // click used to; a release outside the board is an explicit cancel.
    if !(response.clicked() || response.drag_stopped()) {
        return None;
    }
    let release = response
        .interact_pointer_pos()
        .and_then(|pos| square_at(pos, board, orientation));
    log::debug!(
        "board release: pos={:?} board={:?} state={state:?} -> {release:?}",
        response.interact_pointer_pos(),
        board
    );
    Some(match release {
        Some(square) => BoardRelease::Drop(square),
        None => BoardRelease::Cancelled,
    })
}

/// Cursor override for an active piece drag. `None` means egui's normal
/// per-frame cursor reset should restore the arrow; a held selected piece
/// keeps the picking hand even when the pointer is outside the board.
fn drag_cursor(state: InteractionState, primary_down: bool) -> Option<CursorIcon> {
    (primary_down && matches!(state, InteractionState::PieceSelected { .. }))
        .then_some(CursorIcon::PointingHand)
}

/// Keep the stored selection available to resolve the drop this frame,
/// but hide its legal-target highlights on the release frame itself.
fn release_highlight_state(
    state: InteractionState,
    primary_released: bool,
) -> InteractionState {
    if primary_released {
        InteractionState::Idle
    } else {
        state
    }
}

/// Whether the square contains a player's piece, allowing it to be picked
/// during the engine's turn when premoves are enabled.
fn liftable_piece_at(
    game: &GameState,
    square: Square,
    player_color: Color,
    can_queue_premove: bool,
) -> bool {
    (game.turn() == player_color || can_queue_premove)
        && player_piece_color_at(game, square, player_color)
}

fn player_piece_color_at(game: &GameState, square: Square, player_color: Color) -> bool {
    game.position()
        .board()
        .piece_at(square)
        .is_some_and(|piece| piece.color == player_color)
}

/// The board background: the user's `board.svg` image, stretched
/// full-bleed over the square grid. The White (natural) view renders it
/// as-is (a1 dark bottom-left); the Black view renders the SAME image
/// 180-degrees rotated about its center — the checkerboard parity keeps
/// every square's own color correct in both views. egui's
/// `Image::rotate(angle, origin)` only turns the painted texture mesh
/// (verified against the vendored egui 0.38.1 sources: the rotation
/// transforms the mesh vertices; the click mapping resolves through the
/// allocated board rect and never sees it).
fn paint_board_background(ui: &Ui, board: Rect, orientation: Orientation) {
    let background = match orientation {
        Orientation::White => pieces::board(),
        // 180 degrees about the image center (origin in normalized UV
        // space): a square rotated onto itself, both axes flipped.
        Orientation::Black => {
            pieces::board().rotate(std::f32::consts::PI, Vec2::splat(0.5))
        }
    };
    background.paint_at(ui, board);
}

/// Draw the thin ink outline just inside the board edge, framing the board
/// without extending into window chrome or clipping when the board fills
/// the viewport width.
fn paint_board_outline(ui: &Ui, board: Rect) {
    ui.painter().rect_stroke(
        board,
        0.0,
        Stroke::new(style::BOARD_OUTLINE_PX, style::BORDER),
        StrokeKind::Inside,
    );
}

/// Selection tint, check glow and legal-target overlays — everything that
/// belongs UNDER the pieces. The dot/capture/decision comes from the pure
/// [`legal_targets`] data.
fn paint_highlights(
    ui: &Ui,
    painter: &Painter,
    board: Rect,
    game: &GameState,
    orientation: Orientation,
    state: InteractionState,
    can_queue_premove: bool,
) {
    if let Some(king) = checked_king(game.position()) {
        pieces::highlight_check().paint_at(ui, square_rect(king, board, orientation));
    }

    let Some(from) = selected_square(state) else {
        return;
    };
    painter.rect_filled(square_rect(from, board, orientation), 0.0, SELECTED_TINT);

    if can_queue_premove {
        return;
    }

    for target in legal_targets(game, from) {
        let rect = square_rect(target.square, board, orientation);
        if target.capture {
            pieces::highlight_capture().paint_at(ui, rect);
        } else {
            pieces::highlight_dot().paint_at(ui, rect);
        }
    }
}

/// Overlays every piece of a position with its registry SVG, scaled to
/// its square (resvg rasterizes at the rect's pixel size — crisp at any
/// window size).
fn paint_pieces_at(
    ui: &Ui,
    board: Rect,
    position: &Chess,
    orientation: Orientation,
    skip: Option<Square>,
) {
    let pixels_per_point = ui.ctx().pixels_per_point();
    for square in Square::ALL {
        if Some(square) == skip {
            // The lifted piece is painted at the pointer instead.
            continue;
        }
        if let Some(piece) = position.board().piece_at(square) {
            let rect = square_rect(square, board, orientation);
            let image_rect = piece_rect(rect, piece.role);
            pieces::piece(piece.color, piece.role)
                .paint_at(ui, snap_piece_rect_to_pixels(image_rect, pixels_per_point));
        }
    }
}

/// Scale a role's SVG slightly beyond the square, then offset its image
/// rect so the artwork's measured ink center aligns with the square
/// center. A small role-specific optical correction accounts for how
/// pointed crowns look against the plinth: king 5% up; queen and rook 2%
/// down.
fn piece_rect(square: Rect, role: Role) -> Rect {
    let size = square.size() * PIECE_SCALE;
    let optical_y = match role {
        Role::King => -0.05,
        Role::Queen | Role::Rook => 0.02,
        _ => 0.0,
    };
    let center = square.center()
        + Vec2::new(
            0.0,
            (0.5 - pieces::ink_center_y(role)) * size.y + optical_y * square.height(),
        );
    Rect::from_center_size(center, size)
}

/// Align an SVG piece's logical-point rectangle to the current physical-pixel
/// grid so small subpixel layout changes do not alternate its raster size.
fn snap_piece_rect_to_pixels(rect: Rect, pixels_per_point: f32) -> Rect {
    if !pixels_per_point.is_finite() || pixels_per_point <= 0.0 {
        return rect;
    }

    let snap_position =
        |coordinate: f32| (coordinate * pixels_per_point).round() / pixels_per_point;
    let snap_size = |size: f32| (size * pixels_per_point).round() / pixels_per_point;
    Rect::from_min_size(
        Pos2::new(snap_position(rect.min.x), snap_position(rect.min.y)),
        Vec2::new(snap_size(rect.width()), snap_size(rect.height())),
    )
}

/// The tapered last-move arrow spans the move itself: visible tail at the
/// origin square center, visible tip at the destination square center
/// (the sprite is authored pointing up; [`arrow_placement`] compensates
/// for its transparent end margins). `from_to` is the viewed ply's
/// squares in king-from → king-landing terms; `None` draws nothing.
fn paint_last_move_arrow(
    ui: &Ui,
    board: Rect,
    from_to: Option<(Square, Square)>,
    orientation: Orientation,
) {
    let Some((from, to)) = from_to else {
        return;
    };
    let from_center = square_rect(from, board, orientation).center();
    let to_center = square_rect(to, board, orientation).center();
    let side = board.width() / 8.0;
    let (rect, angle) = arrow_placement(from_center, to_center, side);
    pieces::highlight_lastmove()
        .rotate(angle, Vec2::splat(0.5))
        .paint_at(ui, rect);
}

/// The two squares highlighted for a queued intent; no directional arrow.
fn premove_highlight_rects(
    intent: PremoveIntent,
    board: Rect,
    orientation: Orientation,
) -> [Rect; 2] {
    [
        square_rect(intent.from, board, orientation),
        square_rect(intent.to, board, orientation),
    ]
}

/// Paint only the blue source and destination squares for a queued intent.
fn paint_premove_highlights(
    ui: &Ui,
    board: Rect,
    intent: Option<PremoveIntent>,
    orientation: Orientation,
) {
    let Some(intent) = intent else {
        return;
    };
    let [from, to] = premove_highlight_rects(intent, board, orientation);
    let overlay = Color32::from_rgba_unmultiplied(40, 145, 255, 75);
    ui.painter().rect_filled(from, 0.0, overlay);
    ui.painter().rect_filled(to, 0.0, overlay);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromotionPickerAction {
    Choose(Role),
    Cancel,
}

/// Shows the registry's promotion badges in a New Game-style modal.
/// Returns the selected role or cancellation, and remains open otherwise.
fn promotion_picker(ui: &mut Ui, player_color: Color) -> Option<PromotionPickerAction> {
    let mut action = None;
    Modal::new(Id::unique("guzgan-promotion"))
        .frame(style::popup_frame())
        .show(ui.ctx(), |popup| {
            let item_spacing = popup.spacing().item_spacing.x;
            let choices_width = 4.0 * PROMO_BADGE_PX + 3.0 * item_spacing;
            popup.set_width(choices_width);
            popup.horizontal(|row| {
                row.add_space(((row.available_width() - choices_width).max(0.0)) * 0.5);
                for role in pieces::PROMO_ROLES {
                    let badge = pieces::promo(player_color, role)
                        .fit_to_exact_size(Vec2::splat(PROMO_BADGE_PX))
                        .sense(Sense::click())
                        .alt_text(role_name(role));
                    let response = row.add(badge);
                    style::paint_pressed_overlay(
                        row,
                        &response,
                        (34.0 / 256.0 * PROMO_BADGE_PX).round() as u8,
                    );
                    if response.clicked() {
                        action = Some(PromotionPickerAction::Choose(role));
                    }
                }
            });
            popup.add_space(12.0);
            popup.horizontal(|row| {
                row.add_space(((row.available_width() - 96.0).max(0.0)) * 0.5);
                let response =
                    row.add_sized(Vec2::new(96.0, 40.0), style::game_button("Cancel"));
                style::paint_pressed_overlay(row, &response, style::BUTTON_ROUNDING);
                if response.clicked() {
                    action = Some(PromotionPickerAction::Cancel);
                }
            });
        });
    action
}

/// A pawn reaching the final rank is a promotion candidate even when it
/// is not currently the side to move and no legal moves are generated.
fn premove_promotion_candidate(
    game: &GameState,
    from: Square,
    to: Square,
    player_color: Color,
) -> bool {
    let promotion_rank = match player_color {
        Color::White => Rank::Eighth,
        Color::Black => Rank::First,
    };
    to.rank() == promotion_rank
        && game
            .position()
            .board()
            .piece_at(from)
            .is_some_and(|piece| piece.color == player_color && piece.role == Role::Pawn)
}

// ---------------------------------------------------------------------------
// Tests — pure geometry and transitions, no GUI rendering
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};
    use shakmaty::CastlingMode;

    #[test]
    fn piece_ink_center_has_the_role_specific_optical_alignment() {
        let square = Rect::from_min_size(pos2(20.0, 40.0), Vec2::splat(96.0));

        for role in Role::ALL {
            let image = piece_rect(square, role);
            let ink_center = image.min.y + pieces::ink_center_y(role) * image.height();
            let optical_y = match role {
                Role::King => -0.05,
                Role::Queen | Role::Rook => 0.02,
                _ => 0.0,
            };
            assert!(
                (ink_center - square.center().y - optical_y * square.height()).abs() < 1e-4,
                "{role:?} ink center {ink_center} should have offset {optical_y} from square center {}",
                square.center().y,
            );
            assert!(
                (image.width() - square.width() * PIECE_SCALE).abs() < 1e-4,
                "{role:?} image should retain the configured scale"
            );
        }
    }

    #[test]
    fn piece_rect_snapping_stabilizes_subpixel_size_variations() {
        let first = Rect::from_min_size(pos2(20.1, 30.1), vec2(84.1, 85.1));
        let nearby = Rect::from_min_size(pos2(20.2, 30.2), vec2(84.2, 85.15));

        for pixels_per_point in [1.0, 1.25, 1.5, 2.0] {
            let first_snapped = snap_piece_rect_to_pixels(first, pixels_per_point);
            let nearby_snapped = snap_piece_rect_to_pixels(nearby, pixels_per_point);

            assert_eq!(first_snapped, nearby_snapped, "{pixels_per_point} px/point");
            for coordinate in [
                first_snapped.min.x,
                first_snapped.min.y,
                first_snapped.max.x,
                first_snapped.max.y,
            ] {
                let physical_pixels = coordinate * pixels_per_point;
                assert!(
                    (physical_pixels - physical_pixels.round()).abs() < 1e-5,
                    "{coordinate} points should align to a physical pixel at {pixels_per_point} px/point"
                );
            }
        }
    }

    #[test]
    fn piece_rect_snapping_ignores_invalid_pixels_per_point() {
        let rect = Rect::from_min_size(pos2(20.25, 30.75), vec2(84.5, 85.25));

        for pixels_per_point in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(snap_piece_rect_to_pixels(rect, pixels_per_point), rect);
        }
    }

    #[test]
    fn legal_move_highlights_clear_on_release_without_losing_drop_state() {
        let selected = InteractionState::PieceSelected { from: Square::E2 };

        assert_eq!(
            release_highlight_state(selected, true),
            InteractionState::Idle,
            "release frame hides the legal-target dots"
        );
        assert_eq!(
            release_highlight_state(selected, false),
            selected,
            "while dragging, selection and legal-target dots remain visible"
        );
    }

    #[test]
    fn picking_hand_cursor_persists_while_a_selected_piece_is_held() {
        let selected = InteractionState::PieceSelected { from: Square::E2 };
        assert_eq!(
            drag_cursor(selected, true),
            Some(CursorIcon::PointingHand),
            "held drag keeps the picking hand, including outside the board"
        );
        assert_eq!(drag_cursor(selected, false), None);
        assert_eq!(drag_cursor(InteractionState::Idle, true), None);
    }

    #[test]
    fn right_click_cancels_a_queued_premove() {
        let premove = PremoveState {
            can_queue: true,
            pending: Some(PremoveIntent {
                from: Square::E2,
                to: Square::E4,
                promotion: None,
            }),
        };

        assert!(should_cancel_premove(true, false, premove));
    }

    #[test]
    fn escape_cancels_a_queued_premove() {
        let premove = PremoveState {
            can_queue: true,
            pending: Some(PremoveIntent {
                from: Square::E2,
                to: Square::E4,
                promotion: None,
            }),
        };

        assert!(should_cancel_premove(false, true, premove));
    }

    #[test]
    fn right_click_without_a_queued_premove_does_not_cancel() {
        let premove = PremoveState {
            can_queue: true,
            pending: None,
        };

        assert!(!should_cancel_premove(true, false, premove));
        assert!(!should_cancel_premove(false, true, premove));
    }

    #[test]
    fn right_click_does_not_cancel_when_premoves_cannot_be_queued() {
        let premove = PremoveState {
            can_queue: false,
            pending: Some(PremoveIntent {
                from: Square::E2,
                to: Square::E4,
                promotion: None,
            }),
        };

        assert!(!should_cancel_premove(true, false, premove));
        assert!(!should_cancel_premove(false, true, premove));
    }

    /// Italian-style opening that clears f1/g1 so White may castle kingside
    /// (the same script the game.rs castling test uses).
    const CASTLING_SCRIPT: &[&str] = &["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5"];
    /// Shepherds the white d-pawn to c7, where its only moves are the
    /// promotion captures c7xb8 / c7xc8 / c7xd8 (the game.rs promotion
    /// script).
    const PROMOTION_SCRIPT: &[&str] = &[
        "d2d4", "d7d5", "e2e4", "d5e4", "d4d5", "e7e5", "d5d6", "h7h6", "d6c7", "h6h5",
    ];
    /// After 1. e4 a6 2. e5 d5 the white e5 pawn may take d6 en passant.
    const EN_PASSANT_SCRIPT: &[&str] = &["e2e4", "a7a6", "e4e5", "d7d5"];
    /// Fool's mate: after 1. f3 e5 2. g4 Qh4# White is in check on e1.
    const FOOLS_MATE_SCRIPT: &[&str] = &["f2f3", "e7e5", "g2g4", "d8h4"];

    /// A game driven through the given UCI script; panics on an illegal
    /// step, which the scripts here are not by construction.
    fn game_with(moves: &[&str]) -> GameState {
        let mut game = GameState::new();
        for uci in moves {
            game.apply_uci(uci)
                .unwrap_or_else(|e| panic!("scripted move `{uci}` rejected: {e}"));
        }
        game
    }

    /// A board area with a non-trivial origin and an 80px square edge, so
    /// any mapping error moves probes off their squares.
    fn board_rect() -> Rect {
        Rect::from_min_size(pos2(13.0, 27.0), vec2(640.0, 640.0))
    }

    #[test]
    fn square_rect_round_trips_clicks_on_every_square_in_both_views() {
        // Arrange
        let board = board_rect();
        let side = board.width() / 8.0;

        for orientation in [Orientation::White, Orientation::Black] {
            let mut claimed = [[false; 8]; 8];

            // Act + Assert: every square maps to a rect of one full cell
            // that stays inside the board, and clicks at interior points
            // (the cell edges are shared boundaries) resolve back to the
            // same square.
            for square in Square::ALL {
                let rect = square_rect(square, board, orientation);
                assert!(
                    board.contains_rect(rect),
                    "{square:?} rect escapes the board in {orientation:?}",
                );
                assert_eq!(rect.width(), side, "{square:?} edge length");
                let inset = Vec2::splat(side * 0.25);
                for probe in [rect.min + inset, rect.center(), rect.max - inset] {
                    assert_eq!(
                        square_at(probe, board, orientation),
                        Some(square),
                        "{square:?} probe {probe:?} in {orientation:?}",
                    );
                }
                let cell = rect.center() - board.min;
                let (col, row) = ((cell.x / side) as usize, (cell.y / side) as usize);
                assert!(
                    !claimed[row][col],
                    "two squares claim the cell ({row}, {col}) in {orientation:?}",
                );
                claimed[row][col] = true;
            }

            // All 64 cells claimed exactly once: the view tiles the board.
            assert!(
                claimed.iter().flatten().all(|claimed| *claimed),
                "{orientation:?} does not tile the board",
            );
        }
    }

    #[test]
    fn white_view_keeps_rank_one_at_the_bottom_and_files_left_to_right() {
        // Arrange: an 8px-square board; probes land at cell centers.
        let board = Rect::from_min_size(Pos2::ZERO, vec2(8.0, 8.0));

        // Act + Assert: a1 bottom-left, h1 bottom-right, a8 top-left,
        // h8 top-right — the documented White-at-bottom layout.
        assert_eq!(
            square_at(pos2(0.5, 7.5), board, Orientation::White),
            Some(Square::A1),
        );
        assert_eq!(
            square_at(pos2(7.5, 7.5), board, Orientation::White),
            Some(Square::H1),
        );
        assert_eq!(
            square_at(pos2(0.5, 0.5), board, Orientation::White),
            Some(Square::A8),
        );
        assert_eq!(
            square_at(pos2(7.5, 0.5), board, Orientation::White),
            Some(Square::H8),
        );
    }

    #[test]
    fn black_view_flips_both_axes_of_the_grid() {
        // Arrange
        let board = Rect::from_min_size(Pos2::ZERO, vec2(8.0, 8.0));

        // Act + Assert: h8 bottom-left, a8 bottom-right, h1 top-left, a1
        // top-right — both axes reversed, the same square grid.
        assert_eq!(
            square_at(pos2(0.5, 7.5), board, Orientation::Black),
            Some(Square::H8),
        );
        assert_eq!(
            square_at(pos2(7.5, 7.5), board, Orientation::Black),
            Some(Square::A8),
        );
        assert_eq!(
            square_at(pos2(0.5, 0.5), board, Orientation::Black),
            Some(Square::H1),
        );
        assert_eq!(
            square_at(pos2(7.5, 0.5), board, Orientation::Black),
            Some(Square::A1),
        );
    }

    #[test]
    fn black_view_maps_squares_to_the_reversed_cells() {
        // Arrange
        let board = Rect::from_min_size(Pos2::ZERO, vec2(8.0, 8.0));

        // Act + Assert: a1 occupies the top-right cell in the black view
        // and the bottom-left cell in the white view; h8 the opposite.
        assert_eq!(
            square_rect(Square::A1, board, Orientation::Black).min,
            pos2(7.0, 0.0),
        );
        assert_eq!(
            square_rect(Square::H8, board, Orientation::Black).min,
            pos2(0.0, 7.0),
        );
        assert_eq!(
            square_rect(Square::A1, board, Orientation::White).min,
            pos2(0.0, 7.0),
        );
        assert_eq!(
            square_rect(Square::H8, board, Orientation::White).min,
            pos2(7.0, 0.0),
        );
    }

    #[test]
    fn queued_premove_highlights_only_its_source_and_destination_squares() {
        let board = Rect::from_min_size(Pos2::ZERO, vec2(80.0, 80.0));
        let intent = PremoveIntent {
            from: Square::B1,
            to: Square::C3,
            promotion: None,
        };

        assert_eq!(
            premove_highlight_rects(intent, board, Orientation::White),
            [
                Rect::from_min_size(pos2(10.0, 70.0), vec2(10.0, 10.0)),
                Rect::from_min_size(pos2(20.0, 50.0), vec2(10.0, 10.0)),
            ]
        );
    }

    #[test]
    fn clicks_outside_the_board_resolve_to_no_square() {
        // Arrange
        let board = Rect::from_min_size(pos2(100.0, 100.0), vec2(400.0, 400.0));

        // Act + Assert: probes beyond every edge and corner resolve to
        // nothing; the edges themselves belong to the board.
        for probe in [
            pos2(99.0, 300.0),
            pos2(300.0, 99.0),
            pos2(500.1, 300.0),
            pos2(300.0, 500.5),
            pos2(99.0, 99.0),
        ] {
            assert_eq!(
                square_at(probe, board, Orientation::White),
                None,
                "probe {probe:?} is outside the board",
            );
        }
        assert!(square_at(pos2(100.0, 100.0), board, Orientation::White).is_some());
        assert!(square_at(pos2(500.0, 500.0), board, Orientation::White).is_some());
    }

    #[test]
    fn square_edge_caps_at_the_maximum_and_shrinks_with_the_space() {
        // Act + Assert: a generous area gives the comfortable 96px cap;
        // tighter areas scale the board down instead of overflowing it.
        assert_eq!(square_edge(800.0, MAX_SQUARE_PX), MAX_SQUARE_PX);
        assert_eq!(square_edge(640.0, MAX_SQUARE_PX), 80.0);
        assert_eq!(square_edge(300.0, MAX_SQUARE_PX), 37.5);
        assert_eq!(square_edge(0.0, MAX_SQUARE_PX), 0.0);
    }

    #[test]
    fn responsive_board_limit_preserves_square_geometry_and_scale_one_compatibility() {
        // Arrange — a large square and a tall, narrow available area.
        let large = vec2(1200.0, 1200.0);
        let narrow = vec2(400.0, 1000.0);

        // Act + Assert — legacy APIs retain their 96px cap, while the
        // responsive APIs honor a smaller per-square limit and available
        // space without introducing a non-square board.
        assert_eq!(board_side(large), MAX_SQUARE_PX * 8.0);
        assert_eq!(
            board_side_with_max_square(large, MAX_SQUARE_PX),
            board_side(large),
        );
        assert_eq!(board_side_with_max_square(large, 72.0), 72.0 * 8.0);
        assert_eq!(board_side_with_max_square(narrow, 72.0), 400.0);
        assert_eq!(square_edge(800.0, 72.0), 72.0);
        assert_eq!(square_edge(800.0, -1.0), 0.0);
    }

    #[test]
    fn orientation_defaults_to_the_player_color_and_flips_back_and_forth() {
        // Act + Assert — the app's default view, and the toggle.
        assert_eq!(Orientation::for_player(Color::White), Orientation::White);
        assert_eq!(Orientation::for_player(Color::Black), Orientation::Black);
        assert_eq!(Orientation::White.flipped(), Orientation::Black);
        assert_eq!(Orientation::Black.flipped(), Orientation::White);
        assert_eq!(Orientation::White.flipped().flipped(), Orientation::White);
    }

    #[test]
    fn arrow_placement_aims_the_up_glyph_and_stretches_between_squares() {
        // Arrange — the eight screen directions around a fixed origin,
        // with squares `side` wide and centers 24 px apart.
        let origin = pos2(40.0, 40.0);
        let side = 32.0;
        let directions = [
            vec2(0.0, 24.0),    // down
            vec2(24.0, 0.0),    // right
            vec2(0.0, -24.0),  // up: the authored base pose
            vec2(-24.0, 0.0),  // left
            vec2(24.0, 24.0),   // down-right
            vec2(-24.0, 24.0),  // down-left
            vec2(24.0, -24.0),  // up-right
            vec2(-24.0, -24.0), // up-left
        ];

        // Act + Assert — rotating the glyph's tip by the produced angle
        // must land exactly on the move's direction: egui rotates with
        // [cos, -sin; sin, cos], so R(angle) * (0, -1) = (sin, -cos).
        // The rect must be centered on the move's midpoint and square
        // wide; after accounting for the SVG's transparent end margins,
        // its visible endpoints must be the two square centers.
        for direction in directions {
            let (rect, angle) = arrow_placement(origin, origin + direction, side);
            let aimed = Vec2::new(angle.sin(), -angle.cos());
            let expected = direction / direction.length();
            assert!(
                (aimed - expected).length() < 1e-5,
                "direction {direction:?} must aim the up glyph at {expected:?}, \
                 got {aimed:?} from angle {angle}",
            );
            let midpoint = Pos2 {
                x: origin.x + direction.x / 2.0,
                y: origin.y + direction.y / 2.0,
            };
            assert!(
                (rect.center() - midpoint).length() < 1e-5,
                "rect must center on the move midpoint {midpoint:?}, got {:?}",
                rect.center()
            );
            assert_eq!(rect.width(), side, "the arrow stays one square wide");
            let expected_length = direction.length() / ARROW_VISIBLE_SPAN;
            assert!(
                (rect.height() - expected_length).abs() < 1e-3,
                "the viewBox compensates for transparent end margins: \
                 want {expected_length}, got {}",
                rect.height()
            );
            let visible_half = rect.height() * ARROW_VISIBLE_SPAN / 2.0;
            let visible_tip = rect.center() + vec2(angle.sin(), -angle.cos()) * visible_half;
            let visible_tail = rect.center() - vec2(angle.sin(), -angle.cos()) * visible_half;
            assert!(
                (visible_tip - (origin + direction)).length() < 1e-3,
                "visible arrow tip must land at destination {:?}, got {visible_tip:?}",
                origin + direction
            );
            assert!(
                (visible_tail - origin).length() < 1e-3,
                "visible arrow tail must start at origin {origin:?}, got {visible_tail:?}"
            );
        }
    }

    #[test]
    fn uci_squares_parse_move_coordinates_and_reject_the_rest() {
        // Act + Assert — plain and promotion moves carry from/to in their
        // first four characters; shorter or malformed strings yield None.
        assert_eq!(uci_squares("e2e4"), Some((Square::E2, Square::E4)));
        assert_eq!(uci_squares("c7b8q"), Some((Square::C7, Square::B8)));
        assert_eq!(uci_squares("e2"), None);
        assert_eq!(uci_squares(""), None);
        assert_eq!(uci_squares("x9y8"), None);
    }

    #[test]
    fn last_move_squares_reads_the_uci_history_tail() {
        // Arrange + Act + Assert — no moves yet, then after e2e4 the tail
        // is the played move, promotion suffix included.
        assert_eq!(last_move_squares(&GameState::new()), None);
        let game = game_with(&["e2e4", "e7e5"]);
        assert_eq!(last_move_squares(&game), Some((Square::E7, Square::E5)));
        let mut promoted = game_with(PROMOTION_SCRIPT);
        promoted.apply_uci("c7b8q").expect("the scripted promotion");
        assert_eq!(last_move_squares(&promoted), Some((Square::C7, Square::B8)));
    }

    #[test]
    fn checked_king_is_the_side_to_move_in_check() {
        // Arrange — the startpos (nobody in check) and fool's mate.
        let start = GameState::new();
        let mated = game_with(FOOLS_MATE_SCRIPT);

        // Act + Assert — the glow targets the checked side's king; the
        // query works on any position, view-only boards included.
        assert_eq!(checked_king(start.position()), None);
        assert_eq!(checked_king(mated.position()), Some(Square::E1));
        assert_eq!(checked_king(&Chess::default()), None);
        assert_eq!(mated.turn(), Color::White);
    }

    #[test]
    fn first_click_selects_own_pieces_only_and_only_on_the_player_turn() {
        // Arrange: the startpos, White to move.
        let game = GameState::new();

        // Act + Assert: own pieces select; empty squares and opponent
        // pieces do not.
        assert_eq!(
            click_outcome(InteractionState::Idle, Square::E2, &game, Color::White),
            ClickOutcome::Selection(InteractionState::PieceSelected { from: Square::E2 }),
        );
        assert_eq!(
            click_outcome(InteractionState::Idle, Square::E4, &game, Color::White),
            ClickOutcome::Selection(InteractionState::Idle),
        );
        assert_eq!(
            click_outcome(InteractionState::Idle, Square::E7, &game, Color::White),
            ClickOutcome::Selection(InteractionState::Idle),
        );

        // The Black player sees the mirror image — on their own turn.
        let black_to_move = game_with(&["e2e4"]);
        assert_eq!(
            click_outcome(
                InteractionState::Idle,
                Square::E7,
                &black_to_move,
                Color::Black
            ),
            ClickOutcome::Selection(InteractionState::PieceSelected { from: Square::E7 }),
        );
        assert_eq!(
            click_outcome(
                InteractionState::Idle,
                Square::E2,
                &black_to_move,
                Color::Black
            ),
            ClickOutcome::Selection(InteractionState::Idle),
        );
        // Still White's turn in the startpos: the Black player cannot
        // select anything yet.
        assert_eq!(
            click_outcome(InteractionState::Idle, Square::E7, &game, Color::Black),
            ClickOutcome::Selection(InteractionState::Idle),
        );

        // A White player on Black's turn: nothing selects, and a stale
        // selection can never produce a move.
        assert_eq!(
            click_outcome(InteractionState::Idle, Square::E7, &black_to_move, Color::White),
            ClickOutcome::Selection(InteractionState::Idle),
        );
        assert_eq!(
            click_outcome(
                InteractionState::PieceSelected { from: Square::E7 },
                Square::E5,
                &black_to_move,
                Color::White,
            ),
            ClickOutcome::Selection(InteractionState::Idle),
        );
    }

    #[test]
    fn second_click_on_a_legal_target_plays_the_move() {
        // Arrange
        let game = GameState::new();
        let selected = InteractionState::PieceSelected { from: Square::E2 };

        // Act
        let outcome = click_outcome(selected, Square::E4, &game, Color::White);

        // Assert: the plain move is played directly — no promotion detour.
        match outcome {
            ClickOutcome::Move(m) => {
                assert_eq!(m.from(), Some(Square::E2));
                assert_eq!(m.to(), Square::E4);
                assert!(!m.is_promotion());
            }
            other => panic!("expected a played move, got {other:?}"),
        }
    }

    #[test]
    fn second_click_on_own_pieces_reselects_instead_of_moving() {
        // Arrange: the b1 knight is selected; d2 holds an own pawn and b1
        // the selected knight itself.
        let game = GameState::new();
        let selected = InteractionState::PieceSelected { from: Square::B1 };

        // Act + Assert
        assert_eq!(
            click_outcome(selected, Square::D2, &game, Color::White),
            ClickOutcome::Selection(InteractionState::PieceSelected { from: Square::D2 }),
        );
        assert_eq!(
            click_outcome(selected, Square::B1, &game, Color::White),
            ClickOutcome::Selection(InteractionState::PieceSelected { from: Square::B1 }),
        );
    }

    #[test]
    fn an_illegal_second_click_clears_the_selection_without_playing() {
        // Arrange: the e2 pawn is selected in the startpos.
        let game = GameState::new();
        let selected = InteractionState::PieceSelected { from: Square::E2 };

        // Act + Assert: e5 is unreachable for the pawn, and e7 holds an
        // opponent piece but is no legal target — both clear the
        // selection, neither plays anything.
        for clicked in [Square::E5, Square::E7] {
            assert_eq!(
                click_outcome(selected, clicked, &game, Color::White),
                ClickOutcome::Selection(InteractionState::Idle),
                "click on {clicked:?}",
            );
        }
    }

    #[test]
    fn castling_is_played_by_clicking_the_king_landing_square() {
        // Arrange
        let game = game_with(CASTLING_SCRIPT);
        let selected = InteractionState::PieceSelected { from: Square::E1 };

        // Act
        let outcome = click_outcome(selected, Square::G1, &game, Color::White);

        // Assert: the plain e1 -> g1 query resolves to the kingside
        // castle, even though the rook stands on h1.
        match outcome {
            ClickOutcome::Move(m) => {
                assert!(m.is_castle());
                assert_eq!(m.from(), Some(Square::E1));
            }
            other => panic!("expected the castling move, got {other:?}"),
        }
    }

    #[test]
    fn chess960_castling_drop_on_the_rook_start_square_plays_the_castle() {
        let game = GameState::from_fen(
            "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1",
            CastlingMode::Chess960,
        )
        .expect("Chess960 castling position parses");

        let outcome = click_outcome(
            InteractionState::PieceSelected { from: Square::B1 },
            Square::G1,
            &game,
            Color::White,
        );

        assert!(matches!(outcome, ClickOutcome::Move(m) if m.is_castle()));
    }

    #[test]
    fn chess960_stationary_king_castling_drop_on_the_rook_plays_the_castle() {
        let game = GameState::from_fen(
            "4k3/8/8/8/8/8/8/6KR w H - 0 1",
            CastlingMode::Chess960,
        )
        .expect("stationary-king castling position parses");

        let outcome = click_outcome(
            InteractionState::PieceSelected { from: Square::G1 },
            Square::H1,
            &game,
            Color::White,
        );

        assert!(matches!(outcome, ClickOutcome::Move(m) if m.is_castle()));
    }

    #[test]
    fn chess960_queenside_castling_drop_on_rook_plays_the_castle() {
        let cases = [
            ("4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1", Square::B1),
            ("4k3/8/8/8/8/8/8/R2K4 w A - 0 1", Square::D1),
        ];

        for (fen, king_from) in cases {
            let game = GameState::from_fen(fen, CastlingMode::Chess960)
                .expect("Chess960 queenside castling position parses");
            let outcome = click_outcome(
                InteractionState::PieceSelected { from: king_from },
                Square::A1,
                &game,
                Color::White,
            );

            assert!(
                matches!(outcome, ClickOutcome::Move(m) if m.is_castle()),
                "dragging the king from {king_from:?} onto its rook should castle"
            );
        }
    }

    #[test]
    fn chess960_king_landing_square_remains_a_normal_king_move() {
        let cases = [
            ("4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1", Square::B1),
            ("4k3/8/8/8/8/8/8/R2K4 w A - 0 1", Square::D1),
        ];

        for (fen, king_from) in cases {
            let game = GameState::from_fen(fen, CastlingMode::Chess960)
                .expect("Chess960 queenside castling position parses");
            let outcome = click_outcome(
                InteractionState::PieceSelected { from: king_from },
                Square::C1,
                &game,
                Color::White,
            );

            assert!(
                matches!(outcome, ClickOutcome::Move(m) if !m.is_castle()),
                "dropping on c1 remains a normal king step from {king_from:?}"
            );
        }
    }

    #[test]
    fn a_promotion_click_opens_the_picker_instead_of_moving() {
        // Arrange: the white c7 pawn whose only moves are the promotion
        // captures to b8 / c8 / d8.
        let game = game_with(PROMOTION_SCRIPT);
        let selected = InteractionState::PieceSelected { from: Square::C7 };

        // Act + Assert: promotion targets open the badge picker; nothing
        // is committed before a role is chosen.
        for to in [Square::B8, Square::D8] {
            assert_eq!(
                click_outcome(selected, to, &game, Color::White),
                ClickOutcome::PromotionPending { from: Square::C7, to },
                "promotion click to {to:?}",
            );
        }
    }

    #[test]
    fn every_picked_role_completes_the_pending_promotion() {
        // Arrange
        let game = game_with(PROMOTION_SCRIPT);

        // Act + Assert: each picker role resolves to the legal promotion
        // move with that role, and it applies cleanly to the game.
        for role in [Role::Queen, Role::Rook, Role::Bishop, Role::Knight] {
            let m = promotion_move(&game, Square::C7, Square::B8, role)
                .unwrap_or_else(|| panic!("promotion to {role:?} must resolve"));
            assert_eq!(m.from(), Some(Square::C7));
            assert_eq!(m.to(), Square::B8);
            assert_eq!(m.promotion(), Some(role));
            let mut applied = game_with(PROMOTION_SCRIPT);
            assert!(
                applied.apply_move(m).is_ok(),
                "promotion {role:?} must be legal",
            );
        }

        // A role lookup on a plain (non-promotion) pair finds nothing.
        assert_eq!(
            promotion_move(&GameState::new(), Square::E2, Square::E4, Role::Queen),
            None,
        );
    }

    #[test]
    fn a_board_click_cancels_a_pending_promotion() {
        // Arrange
        let game = game_with(PROMOTION_SCRIPT);
        let pending = InteractionState::AwaitingPromotion {
            from: Square::C7,
            to: Square::B8,
            premove: false,
        };

        // Act + Assert: an empty square clears, an own piece reselects —
        // the pending promotion is gone either way.
        assert_eq!(
            click_outcome(pending, Square::D4, &game, Color::White),
            ClickOutcome::Selection(InteractionState::Idle),
        );
        assert_eq!(
            click_outcome(pending, Square::A1, &game, Color::White),
            ClickOutcome::Selection(InteractionState::PieceSelected { from: Square::A1 }),
        );
    }

    #[test]
    fn legal_targets_count_castling_at_the_king_landing_square() {
        // Arrange
        let game = game_with(CASTLING_SCRIPT);

        // Act
        let targets = legal_targets(&game, Square::E1);

        // Assert: the kingside castle highlights g1, never the rook's h1,
        // and castling captures nothing.
        let squares: Vec<Square> = targets.iter().map(|t| t.square).collect();
        assert!(squares.contains(&Square::G1));
        assert!(!squares.contains(&Square::H1));
        assert!(
            targets
                .iter()
                .any(|t| t.square == Square::G1 && !t.capture),
        );
    }

    #[test]
    fn legal_targets_mark_en_passant_as_a_capture() {
        // Arrange: the white e5 pawn may take d6 en passant — an empty
        // square, since the captured pawn stands on d5.
        let game = game_with(EN_PASSANT_SCRIPT);

        // Act
        let targets = legal_targets(&game, Square::E5);

        // Assert: d6 is flagged as a capture although the square itself
        // is empty, so the overlay paints the capture brackets.
        assert!(game.position().board().color_at(Square::D6).is_none());
        assert!(targets.contains(&Target {
            square: Square::D6,
            capture: true,
        }));
    }

    #[test]
    fn interaction_state_from_another_ply_is_discarded() {
        // Arrange
        let state = InteractionState::PieceSelected { from: Square::E2 };
        let stored = Some(Interaction { ply: 4, state });

        // Act + Assert: the state survives only at the ply it was recorded
        // at — any other ply (a move by either side, a new game) resets.
        assert_eq!(refresh_interaction(stored, 4), state);
        assert_eq!(refresh_interaction(stored, 3), InteractionState::Idle);
        assert_eq!(refresh_interaction(stored, 5), InteractionState::Idle);
        assert_eq!(refresh_interaction(None, 4), InteractionState::Idle);
    }

    #[test]
    fn lifting_requires_the_players_own_piece_on_their_turn() {
        // Arrange — the initial position, White to move.
        let game = GameState::new();
        // Act + Assert — White lifts a white piece; never a black one,
        // an empty square, or anything as the other player.
        assert!(liftable_piece_at(&game, Square::E2, Color::White, false));
        assert!(!liftable_piece_at(&game, Square::E7, Color::White, false));
        assert!(!liftable_piece_at(&game, Square::E4, Color::White, false));
        assert!(!liftable_piece_at(&game, Square::E2, Color::Black, false));
    }

    #[test]
    fn premove_dragging_allows_own_pieces_and_detects_pawn_rank_candidates() {
        // After White's move, Black is to move, but White may pick up
        // another piece only through the premove-enabled path.
        let engine_turn = game_with(&["e2e4"]);
        assert!(liftable_piece_at(
            &engine_turn,
            Square::G1,
            Color::White,
            true,
        ));
        assert!(!liftable_piece_at(
            &engine_turn,
            Square::G1,
            Color::White,
            false,
        ));
        assert!(!liftable_piece_at(
            &engine_turn,
            Square::G8,
            Color::White,
            true,
        ));

        // Promotion detection depends only on the dragged pawn's color
        // and destination rank, not current-turn legal move generation.
        let promotion = game_with(PROMOTION_SCRIPT);
        assert!(premove_promotion_candidate(
            &promotion,
            Square::C7,
            Square::B8,
            Color::White,
        ));
        assert!(!premove_promotion_candidate(
            &promotion,
            Square::C7,
            Square::C6,
            Color::White,
        ));
        assert!(!premove_promotion_candidate(
            &promotion,
            Square::B1,
            Square::B8,
            Color::White,
        ));
    }
}
