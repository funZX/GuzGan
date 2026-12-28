//! Embedded vector asset registry — the app's entire visual set.
//!
//! All 57 user-authored SVGs of `assets/vector/` are embedded at compile
//! time with [`include_bytes!`]; nothing is ever read from disk at
//! runtime, keeping the executable fully self-contained. The files are
//! pure viewBox crops of the hand-authored sheets in `design/`
//! (`tools/split_sheets.py`, see `assets/vector/README.md`), so every
//! glyph renders exactly as drawn. Rendering goes through egui's
//! deferred image loading: each accessor returns an [`Image`] whose
//! source is the raw bytes under a `bytes://<file>.svg` URI — the `svg`
//! extension routes the request to the egui_extras SVG loader (resvg),
//! installed once at boot, which re-rasterizes the SVG at display size
//! so every asset stays crisp at any window size.
//!
//! The registry is pure: byte constants and match arms in, [`Image`]s
//! out — no context, no filesystem, no GPU work here. The unit tests pin
//! every mapping to its file-name constant, re-derive every crop
//! byte-for-byte from the user sheets in `design/` (a stale embed fails
//! loudly), and rasterize all 57 SVGs headlessly (visible-pixel floors
//! as fractions of the rasterization cell, the last-move arrow's
//! intrinsic downward pose, and the board image's pattern/texture
//! visibility), so a broken asset fails `cargo test` instead of
//! shipping an invisible board.
//!
//! Asset map (see `assets/vector/README.md` for the cropping
//! derivation):
//! * `piece_{w,b}{k,q,r,b,n,p}.svg` — the 12 pieces, addressed by
//!   [`design::piece`] as `(color, role)`.
//! * `highlight_{dot,capture,check,lastmove}.svg` — legal-move dot,
//!   capture brackets, king-in-check glow, last-move arrow.
//! * `icon_{flip,takeback,resign,draw}.svg` — the in-game toolbar
//!   buttons (row 0 of the icons sheet).
//! * `icon_{new,prev,next}.svg` — the Start/Review toolbar buttons
//!   (row 1 of the icons sheet): New Game and the position-browser
//!   arrows.
//! * `icon_chess960.svg` — the Chess960 toolbar button (row 1, column 3
//!   of the icons sheet).
//! * `personality_{name}.svg` — the 16 personality tiles, in the authored
//!   4x4 grid of `design/personalities.svg`.
//! * `result_{timeout_win,timeout,stalemate,agreement,mate,mate_loss,resignation,other_draw}.svg`
//!   — result popup symbols for timeout wins/losses, stalemate scales,
//!   agreement handshake, other-draw plaque, checkmate wins/losses, and
//!   resignation losses.
//! * `promo_{w,b}{q,n,r,b}.svg` — promotion badges, USER-CONFIRMED
//!   mapping: row 0 = white, row 1 = black; columns Q, N, R, B.
//! * `board.svg` — the whole-board background image (64 squares as a
//!   pattern fill with a stone-grain filter; a1 dark bottom-left in the
//!   natural orientation), consumed by `board.rs` via [`design::board`].

use eframe::egui::Image;
use shakmaty::{Color, Role};

// ---------------------------------------------------------------------------
// Embedded SVGs (the 57-file set of assets/vector)
// ---------------------------------------------------------------------------

/// White pieces: `piece_w{k,q,r,b,n,p}.svg`.
const PIECE_WK: &[u8] = include_bytes!("../assets/vector/piece_wk.svg");
const PIECE_WQ: &[u8] = include_bytes!("../assets/vector/piece_wq.svg");
const PIECE_WR: &[u8] = include_bytes!("../assets/vector/piece_wr.svg");
const PIECE_WB: &[u8] = include_bytes!("../assets/vector/piece_wb.svg");
const PIECE_WN: &[u8] = include_bytes!("../assets/vector/piece_wn.svg");
const PIECE_WP: &[u8] = include_bytes!("../assets/vector/piece_wp.svg");
/// Black pieces: `piece_b{k,q,r,b,n,p}.svg`.
const PIECE_BK: &[u8] = include_bytes!("../assets/vector/piece_bk.svg");
const PIECE_BQ: &[u8] = include_bytes!("../assets/vector/piece_bq.svg");
const PIECE_BR: &[u8] = include_bytes!("../assets/vector/piece_br.svg");
const PIECE_BB: &[u8] = include_bytes!("../assets/vector/piece_bb.svg");
const PIECE_BN: &[u8] = include_bytes!("../assets/vector/piece_bn.svg");
const PIECE_BP: &[u8] = include_bytes!("../assets/vector/piece_bp.svg");

/// Board overlays: `highlight_{dot,capture,check,lastmove}.svg`.
const HIGHLIGHT_DOT: &[u8] = include_bytes!("../assets/vector/highlight_dot.svg");
const HIGHLIGHT_CAPTURE: &[u8] = include_bytes!("../assets/vector/highlight_capture.svg");
const HIGHLIGHT_CHECK: &[u8] = include_bytes!("../assets/vector/highlight_check.svg");
const HIGHLIGHT_LASTMOVE: &[u8] = include_bytes!("../assets/vector/highlight_lastmove.svg");

/// Toolbar button icons: `icon_{flip,takeback,resign,draw}.svg` (icons
/// sheet row 0 — the in-game controls).
const ICON_FLIP: &[u8] = include_bytes!("../assets/vector/icon_flip.svg");
const ICON_TAKEBACK: &[u8] = include_bytes!("../assets/vector/icon_takeback.svg");
const ICON_RESIGN: &[u8] = include_bytes!("../assets/vector/icon_resign.svg");
const ICON_DRAW: &[u8] = include_bytes!("../assets/vector/icon_draw.svg");
/// Toolbar button icons: `icon_{new,prev,next}.svg` (icons sheet row 1 —
/// the Start/Review controls: New Game and the position arrows).
const ICON_NEW: &[u8] = include_bytes!("../assets/vector/icon_new.svg");
const ICON_PREV: &[u8] = include_bytes!("../assets/vector/icon_prev.svg");
const ICON_NEXT: &[u8] = include_bytes!("../assets/vector/icon_next.svg");
const ICON_CHESS960: &[u8] = include_bytes!("../assets/vector/icon_chess960.svg");

/// Personality tiles cropped from `design/personalities.svg`, row-major.
const PERSONALITY_AMANDA: &[u8] = include_bytes!("../assets/vector/personality_amanda.svg");
const PERSONALITY_AMPERE: &[u8] = include_bytes!("../assets/vector/personality_ampere.svg");
const PERSONALITY_CLOE: &[u8] = include_bytes!("../assets/vector/personality_cloe.svg");
const PERSONALITY_DEBORAH: &[u8] = include_bytes!("../assets/vector/personality_deborah.svg");
const PERSONALITY_DEFENDER: &[u8] = include_bytes!("../assets/vector/personality_defender.svg");
const PERSONALITY_DYNAMIC: &[u8] = include_bytes!("../assets/vector/personality_dynamic.svg");
const PERSONALITY_GRUMPY: &[u8] = include_bytes!("../assets/vector/personality_grumpy.svg");
const PERSONALITY_PARTISAN: &[u8] = include_bytes!("../assets/vector/personality_partisan.svg");
const PERSONALITY_PAWNSACKER: &[u8] = include_bytes!("../assets/vector/personality_pawnsacker.svg");
const PERSONALITY_BALANCED: &[u8] = include_bytes!("../assets/vector/personality_balanced.svg");
const PERSONALITY_PEDRITA: &[u8] = include_bytes!("../assets/vector/personality_pedrita.svg");
const PERSONALITY_PRESTON: &[u8] = include_bytes!("../assets/vector/personality_preston.svg");
const PERSONALITY_SIMPLE: &[u8] = include_bytes!("../assets/vector/personality_simple.svg");
const PERSONALITY_SPITFIRE: &[u8] = include_bytes!("../assets/vector/personality_spitfire.svg");
const PERSONALITY_STRANGLER: &[u8] = include_bytes!("../assets/vector/personality_strangler.svg");
const PERSONALITY_SWAPPER: &[u8] = include_bytes!("../assets/vector/personality_swapper.svg");
/// Result popup symbols cropped from all eight cells of `design/result.svg`.
const RESULT_TIMEOUT_WIN: &[u8] = include_bytes!("../assets/vector/result_timeout_win.svg");
const RESULT_MATE: &[u8] = include_bytes!("../assets/vector/result_mate.svg");
const RESULT_MATE_LOSS: &[u8] = include_bytes!("../assets/vector/result_mate_loss.svg");
const RESULT_RESIGNATION: &[u8] = include_bytes!("../assets/vector/result_resignation.svg");
const RESULT_STALEMATE: &[u8] = include_bytes!("../assets/vector/result_stalemate.svg");
const RESULT_TIMEOUT: &[u8] = include_bytes!("../assets/vector/result_timeout.svg");
const RESULT_AGREEMENT: &[u8] = include_bytes!("../assets/vector/result_agreement.svg");
const RESULT_OTHER_DRAW: &[u8] = include_bytes!("../assets/vector/result_other_draw.svg");

/// Promotion badges `promo_{w,b}{q,n,r,b}.svg` — row 0 = white, row 1 =
/// black; columns Q, N, R, B (user-confirmed order).
const PROMO_WQ: &[u8] = include_bytes!("../assets/vector/promo_wq.svg");
const PROMO_WN: &[u8] = include_bytes!("../assets/vector/promo_wn.svg");
const PROMO_WR: &[u8] = include_bytes!("../assets/vector/promo_wr.svg");
const PROMO_WB: &[u8] = include_bytes!("../assets/vector/promo_wb.svg");
const PROMO_BQ: &[u8] = include_bytes!("../assets/vector/promo_bq.svg");
const PROMO_BN: &[u8] = include_bytes!("../assets/vector/promo_bn.svg");
const PROMO_BR: &[u8] = include_bytes!("../assets/vector/promo_br.svg");
const PROMO_BB: &[u8] = include_bytes!("../assets/vector/promo_bb.svg");

/// The whole-board background image `board.svg`.
const BOARD: &[u8] = include_bytes!("../assets/vector/board.svg");

// ---------------------------------------------------------------------------
// Loader-ready images
// ---------------------------------------------------------------------------

/// Column order of the promotion sheet, USER-CONFIRMED: cells 0-3 hold
/// Queen, Knight, Rook, Bishop. The promotion picker iterates exactly this
/// order, and [`promo`] resolves these (and only these) roles.
pub const PROMO_ROLES: [Role; 4] =
    [Role::Queen, Role::Knight, Role::Rook, Role::Bishop];

/// Loader-ready image for one embedded SVG, served under `bytes://<file>.svg`.
///
/// The `bytes://` scheme is egui's documented convention for in-memory
/// images (it names the asset in load-error tooltips), and the `.svg`
/// extension routes the URI to the SVG loader installed at boot.
fn from_asset((uri, bytes): (&'static str, &'static [u8])) -> Image<'static> {
    Image::from_bytes(uri, bytes)
}

/// The `(loader URI, embedded bytes)` pair of a piece — the single source
/// of truth for the 12-file piece mapping.
fn piece_asset(color: Color, role: Role) -> (&'static str, &'static [u8]) {
    match (color, role) {
        (Color::White, Role::King) => ("bytes://piece_wk.svg", PIECE_WK),
        (Color::White, Role::Queen) => ("bytes://piece_wq.svg", PIECE_WQ),
        (Color::White, Role::Rook) => ("bytes://piece_wr.svg", PIECE_WR),
        (Color::White, Role::Bishop) => ("bytes://piece_wb.svg", PIECE_WB),
        (Color::White, Role::Knight) => ("bytes://piece_wn.svg", PIECE_WN),
        (Color::White, Role::Pawn) => ("bytes://piece_wp.svg", PIECE_WP),
        (Color::Black, Role::King) => ("bytes://piece_bk.svg", PIECE_BK),
        (Color::Black, Role::Queen) => ("bytes://piece_bq.svg", PIECE_BQ),
        (Color::Black, Role::Rook) => ("bytes://piece_br.svg", PIECE_BR),
        (Color::Black, Role::Bishop) => ("bytes://piece_bb.svg", PIECE_BB),
        (Color::Black, Role::Knight) => ("bytes://piece_bn.svg", PIECE_BN),
        (Color::Black, Role::Pawn) => ("bytes://piece_bp.svg", PIECE_BP),
    }
}

/// The piece SVG for `(color, role)` — the exact key
/// `shakmaty::Board::piece_at(square)` yields, so rendering a square is a
/// single lookup.
pub fn piece(color: Color, role: Role) -> Image<'static> {
    from_asset(piece_asset(color, role))
}

/// Vertical center of one role's ink in its 256-cell. Values are pixel
/// bounds measured from resvg's 256x256 rasterization of the authored
/// sheets, including strokes: king 115.5/256, queen 133/256, rook
/// 135/256, bishop 128/256, knight 130/256, pawn 130.5/256. The renderer
/// centers this visible ink on the square, not the transparent cell.
/// Both colors share geometry; a test pins all 12 rendered bounds.
pub fn ink_center_y(role: Role) -> f32 {
    const INK_CENTERS: [(Role, f32); 6] = [
        (Role::King, 115.5 / 256.0),
        (Role::Queen, 133.0 / 256.0),
        (Role::Rook, 135.0 / 256.0),
        (Role::Bishop, 128.0 / 256.0),
        (Role::Knight, 130.0 / 256.0),
        (Role::Pawn, 130.5 / 256.0),
    ];
    INK_CENTERS
        .into_iter()
        .find(|(r, _)| *r == role)
        .map(|(_, y)| y)
        .unwrap_or(0.5)
}

/// The `(loader URI, embedded bytes)` pair of a promotion badge — row 0 =
/// white, row 1 = black; columns Q, N, R, B (user-confirmed order).
fn promo_asset(color: Color, role: Role) -> (&'static str, &'static [u8]) {
    match (color, role) {
        (Color::White, Role::Queen) => ("bytes://promo_wq.svg", PROMO_WQ),
        (Color::White, Role::Knight) => ("bytes://promo_wn.svg", PROMO_WN),
        (Color::White, Role::Rook) => ("bytes://promo_wr.svg", PROMO_WR),
        (Color::White, Role::Bishop) => ("bytes://promo_wb.svg", PROMO_WB),
        (Color::Black, Role::Queen) => ("bytes://promo_bq.svg", PROMO_BQ),
        (Color::Black, Role::Knight) => ("bytes://promo_bn.svg", PROMO_BN),
        (Color::Black, Role::Rook) => ("bytes://promo_br.svg", PROMO_BR),
        (Color::Black, Role::Bishop) => ("bytes://promo_bb.svg", PROMO_BB),
        (Color::White | Color::Black, Role::King | Role::Pawn) => {
            panic!("promotion offers only Q/N/R/B (see PROMO_ROLES), got {role:?}")
        }
    }
}

/// The promotion badge for the promoting side's chosen role. Only the
/// [`PROMO_ROLES`] are valid — anything else is a programming error and
/// panics with the above message.
pub fn promo(color: Color, role: Role) -> Image<'static> {
    from_asset(promo_asset(color, role))
}

/// The four board overlays cropped from `design/highlights.svg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Highlight {
    /// Legal-move dot for empty target squares.
    Dot,
    /// Capture brackets for occupied target squares.
    Capture,
    /// Glow on the checked king's square.
    Check,
    /// Tapered arrow over the last move's destination.
    LastMove,
}

/// The `(loader URI, embedded bytes)` pair of a board overlay.
fn highlight_asset(highlight: Highlight) -> (&'static str, &'static [u8]) {
    match highlight {
        Highlight::Dot => ("bytes://highlight_dot.svg", HIGHLIGHT_DOT),
        Highlight::Capture => ("bytes://highlight_capture.svg", HIGHLIGHT_CAPTURE),
        Highlight::Check => ("bytes://highlight_check.svg", HIGHLIGHT_CHECK),
        Highlight::LastMove => ("bytes://highlight_lastmove.svg", HIGHLIGHT_LASTMOVE),
    }
}

/// The legal-move dot overlay for empty target squares.
pub fn highlight_dot() -> Image<'static> {
    from_asset(highlight_asset(Highlight::Dot))
}

/// The capture-brackets overlay for occupied target squares.
pub fn highlight_capture() -> Image<'static> {
    from_asset(highlight_asset(Highlight::Capture))
}

/// The check glow overlay for the checked king's square.
pub fn highlight_check() -> Image<'static> {
    from_asset(highlight_asset(Highlight::Check))
}

/// The tapered last-move arrow overlay (authored pointing downward; the
/// board rotates it toward the move's direction — the rasterization test
/// below re-verifies the pose empirically).
pub fn highlight_lastmove() -> Image<'static> {
    from_asset(highlight_asset(Highlight::LastMove))
}

/// The toolbar button icons cropped from `design/icons.svg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Icon {
    /// Flip Board (orientation toggle).
    Flip,
    /// Takeback.
    Takeback,
    /// Resign.
    Resign,
    /// Offer Draw.
    Draw,
    /// New Game (opens the setup popup).
    New,
    /// Previous position (the Review browser).
    Prev,
    /// Next position (the Review browser).
    Next,
    /// Start a Chess960 game.
    Chess960,
}

/// The `(loader URI, embedded bytes)` pair of a button icon.
fn icon_asset(icon: Icon) -> (&'static str, &'static [u8]) {
    match icon {
        Icon::Flip => ("bytes://icon_flip.svg", ICON_FLIP),
        Icon::Takeback => ("bytes://icon_takeback.svg", ICON_TAKEBACK),
        Icon::Resign => ("bytes://icon_resign.svg", ICON_RESIGN),
        Icon::Draw => ("bytes://icon_draw.svg", ICON_DRAW),
        Icon::New => ("bytes://icon_new.svg", ICON_NEW),
        Icon::Prev => ("bytes://icon_prev.svg", ICON_PREV),
        Icon::Next => ("bytes://icon_next.svg", ICON_NEXT),
        Icon::Chess960 => ("bytes://icon_chess960.svg", ICON_CHESS960),
    }
}

/// The Flip Board button icon.
pub fn icon_flip() -> Image<'static> {
    from_asset(icon_asset(Icon::Flip))
}

/// The Takeback button icon.
pub fn icon_takeback() -> Image<'static> {
    from_asset(icon_asset(Icon::Takeback))
}

/// The Resign button icon.
pub fn icon_resign() -> Image<'static> {
    from_asset(icon_asset(Icon::Resign))
}

/// The Offer Draw button icon.
pub fn icon_draw() -> Image<'static> {
    from_asset(icon_asset(Icon::Draw))
}

/// The New Game button icon.
pub fn icon_new() -> Image<'static> {
    from_asset(icon_asset(Icon::New))
}

/// The Previous-position button icon (the Review browser).
pub fn icon_prev() -> Image<'static> {
    from_asset(icon_asset(Icon::Prev))
}

/// The Next-position button icon (the Review browser).
pub fn icon_next() -> Image<'static> {
    from_asset(icon_asset(Icon::Next))
}

/// The Chess960 button icon.
pub fn icon_chess960() -> Image<'static> {
    from_asset(icon_asset(Icon::Chess960))
}

/// Stable profile names in the row-major order used by the authored sheet.
#[cfg(test)]
pub const PERSONALITY_NAMES: [&str; 16] = [
    "Amanda",
    "Ampere",
    "Cloe",
    "Deborah",
    "Defender",
    "Dynamic",
    "Grumpy",
    "Partisan",
    "Pawnsacker",
    "Balanced",
    "Pedrita",
    "Preston",
    "Simple",
    "Spitfire",
    "Strangler",
    "Swapper",
];

/// The `(loader URI, embedded bytes)` pair for a personality tile.
fn personality_asset(name: &str) -> Option<(&'static str, &'static [u8])> {
    match name {
        "Amanda" => Some(("bytes://personality_amanda.svg", PERSONALITY_AMANDA)),
        "Ampere" => Some(("bytes://personality_ampere.svg", PERSONALITY_AMPERE)),
        "Cloe" => Some(("bytes://personality_cloe.svg", PERSONALITY_CLOE)),
        "Deborah" => Some(("bytes://personality_deborah.svg", PERSONALITY_DEBORAH)),
        "Defender" => Some(("bytes://personality_defender.svg", PERSONALITY_DEFENDER)),
        "Dynamic" => Some(("bytes://personality_dynamic.svg", PERSONALITY_DYNAMIC)),
        "Grumpy" => Some(("bytes://personality_grumpy.svg", PERSONALITY_GRUMPY)),
        "Partisan" => Some(("bytes://personality_partisan.svg", PERSONALITY_PARTISAN)),
        "Pawnsacker" => Some(("bytes://personality_pawnsacker.svg", PERSONALITY_PAWNSACKER)),
        "Balanced" => Some(("bytes://personality_balanced.svg", PERSONALITY_BALANCED)),
        "Pedrita" => Some(("bytes://personality_pedrita.svg", PERSONALITY_PEDRITA)),
        "Preston" => Some(("bytes://personality_preston.svg", PERSONALITY_PRESTON)),
        "Simple" => Some(("bytes://personality_simple.svg", PERSONALITY_SIMPLE)),
        "Spitfire" => Some(("bytes://personality_spitfire.svg", PERSONALITY_SPITFIRE)),
        "Strangler" => Some(("bytes://personality_strangler.svg", PERSONALITY_STRANGLER)),
        "Swapper" => Some(("bytes://personality_swapper.svg", PERSONALITY_SWAPPER)),
        _ => None,
    }
}

/// The icon tile for one supported personality name, if the name is known.
pub fn personality_icon(name: &str) -> Option<Image<'static>> {
    personality_asset(name).map(from_asset)
}

/// The result popup symbols cropped from `design/result.svg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResultSymbol {
    /// Gold stopwatch for a win on time.
    TimeoutWin,
    /// Red clock for a timeout loss.
    Timeout,
    /// Draw scales, used for stalemate.
    Stalemate,
    /// Handshake, used for draws by agreement.
    Agreement,
    /// Half-and-half plaque, used for draws by other rules.
    OtherDraw,
    /// Checkmate crown.
    Mate,
    /// Tilted red crown for a checkmate loss.
    MateLoss,
    /// White flag for a resignation loss.
    Resignation,
}

/// The `(loader URI, embedded bytes)` pair of a result symbol.
fn result_asset(symbol: ResultSymbol) -> (&'static str, &'static [u8]) {
    match symbol {
        ResultSymbol::TimeoutWin => ("bytes://result_timeout_win.svg", RESULT_TIMEOUT_WIN),
        ResultSymbol::Timeout => ("bytes://result_timeout.svg", RESULT_TIMEOUT),
        ResultSymbol::Stalemate => ("bytes://result_stalemate.svg", RESULT_STALEMATE),
        ResultSymbol::Agreement => ("bytes://result_agreement.svg", RESULT_AGREEMENT),
        ResultSymbol::OtherDraw => ("bytes://result_other_draw.svg", RESULT_OTHER_DRAW),
        ResultSymbol::Mate => ("bytes://result_mate.svg", RESULT_MATE),
        ResultSymbol::MateLoss => ("bytes://result_mate_loss.svg", RESULT_MATE_LOSS),
        ResultSymbol::Resignation => ("bytes://result_resignation.svg", RESULT_RESIGNATION),
    }
}

/// The gold stopwatch for a win on time.
pub fn result_timeout_win() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::TimeoutWin))
}

/// The red timeout clock for a timeout loss.
pub fn result_timeout() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::Timeout))
}

/// The draw scales for stalemate.
pub fn result_stalemate() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::Stalemate))
}

/// The handshake for a draw by agreement.
pub fn result_agreement() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::Agreement))
}

/// The half-and-half plaque for draws by other rules.
pub fn result_other_draw() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::OtherDraw))
}

/// The gold checkmate crown, also used when the engine resigns.
pub fn result_mate() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::Mate))
}

/// The tilted red crown for a checkmate loss.
pub fn result_mate_loss() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::MateLoss))
}

/// The white flag for a resignation loss.
pub fn result_resignation() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::Resignation))
}

/// The `(loader URI, embedded bytes)` pair of the board background.
fn board_asset() -> (&'static str, &'static [u8]) {
    ("bytes://board.svg", BOARD)
}

/// The whole-board background image — the user's `board.svg`, stretched
/// full-bleed over the square grid by `board.rs`. Its own parity (a8 light
/// at the image's top-left, hence a1 dark bottom-left in the natural,
/// White view) is pinned by the rasterization test below; the Black view
/// renders the same image 180-degrees rotated, which square-color parity
/// keeps correct.
pub fn board() -> Image<'static> {
    from_asset(board_asset())
}

// ---------------------------------------------------------------------------
// Tests — pure: constants, mappings and headless rasterization, no GUI
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::SizeHint;

    /// The complete embedded set as `(file name, bytes)` — 57 SVGs.
    fn all_svgs() -> Vec<(&'static str, &'static [u8])> {
        vec![
            ("piece_wk.svg", PIECE_WK),
            ("piece_wq.svg", PIECE_WQ),
            ("piece_wr.svg", PIECE_WR),
            ("piece_wb.svg", PIECE_WB),
            ("piece_wn.svg", PIECE_WN),
            ("piece_wp.svg", PIECE_WP),
            ("piece_bk.svg", PIECE_BK),
            ("piece_bq.svg", PIECE_BQ),
            ("piece_br.svg", PIECE_BR),
            ("piece_bb.svg", PIECE_BB),
            ("piece_bn.svg", PIECE_BN),
            ("piece_bp.svg", PIECE_BP),
            ("highlight_dot.svg", HIGHLIGHT_DOT),
            ("highlight_capture.svg", HIGHLIGHT_CAPTURE),
            ("highlight_check.svg", HIGHLIGHT_CHECK),
            ("highlight_lastmove.svg", HIGHLIGHT_LASTMOVE),
            ("icon_flip.svg", ICON_FLIP),
            ("icon_takeback.svg", ICON_TAKEBACK),
            ("icon_resign.svg", ICON_RESIGN),
            ("icon_draw.svg", ICON_DRAW),
            ("icon_new.svg", ICON_NEW),
            ("icon_prev.svg", ICON_PREV),
            ("icon_next.svg", ICON_NEXT),
            ("icon_chess960.svg", ICON_CHESS960),
            ("personality_amanda.svg", PERSONALITY_AMANDA),
            ("personality_ampere.svg", PERSONALITY_AMPERE),
            ("personality_cloe.svg", PERSONALITY_CLOE),
            ("personality_deborah.svg", PERSONALITY_DEBORAH),
            ("personality_defender.svg", PERSONALITY_DEFENDER),
            ("personality_dynamic.svg", PERSONALITY_DYNAMIC),
            ("personality_grumpy.svg", PERSONALITY_GRUMPY),
            ("personality_partisan.svg", PERSONALITY_PARTISAN),
            ("personality_pawnsacker.svg", PERSONALITY_PAWNSACKER),
            ("personality_balanced.svg", PERSONALITY_BALANCED),
            ("personality_pedrita.svg", PERSONALITY_PEDRITA),
            ("personality_preston.svg", PERSONALITY_PRESTON),
            ("personality_simple.svg", PERSONALITY_SIMPLE),
            ("personality_spitfire.svg", PERSONALITY_SPITFIRE),
            ("personality_strangler.svg", PERSONALITY_STRANGLER),
            ("personality_swapper.svg", PERSONALITY_SWAPPER),
            ("result_timeout_win.svg", RESULT_TIMEOUT_WIN),
            ("result_timeout.svg", RESULT_TIMEOUT),
            ("result_stalemate.svg", RESULT_STALEMATE),
            ("result_mate.svg", RESULT_MATE),
            ("result_mate_loss.svg", RESULT_MATE_LOSS),
            ("result_resignation.svg", RESULT_RESIGNATION),
            ("result_agreement.svg", RESULT_AGREEMENT),
            ("result_other_draw.svg", RESULT_OTHER_DRAW),
            ("promo_wq.svg", PROMO_WQ),
            ("promo_wn.svg", PROMO_WN),
            ("promo_wr.svg", PROMO_WR),
            ("promo_wb.svg", PROMO_WB),
            ("promo_bq.svg", PROMO_BQ),
            ("promo_bn.svg", PROMO_BN),
            ("promo_br.svg", PROMO_BR),
            ("promo_bb.svg", PROMO_BB),
            ("board.svg", BOARD),
        ]
    }

    /// Headless rasterization of one embedded SVG through the exact code
    /// path the installed loader uses (`egui_extras::image`), at the
    /// 256x256 pixel size a board square/piece renders at — the same
    /// `SizeHint` egui's `Image::paint_at` issues for its rect.
    fn rasterize(bytes: &[u8]) -> eframe::egui::ColorImage {
        let options = resvg::usvg::Options::default();
        egui_extras::image::load_svg_bytes_with_size(
            bytes,
            SizeHint::Size {
                width: 256,
                height: 256,
                maintain_aspect_ratio: false,
            },
            &options,
        )
        .unwrap_or_else(|error| panic!("the embedded SVG does not rasterize: {error}"))
    }

    /// Number of pixels carrying any coverage (alpha > 0).
    fn visible_pixels(image: &eframe::egui::ColorImage) -> usize {
        image.pixels().iter().filter(|p| p.a() > 0).count()
    }

    /// Integer Rec.601 luminance of a pixel, 0..255.
    fn luminance(p: eframe::egui::Color32) -> u32 {
        (30 * u32::from(p.r()) + 59 * u32::from(p.g()) + 11 * u32::from(p.b())) / 100
    }

    #[test]
    fn the_registry_embeds_exactly_57_assets() {
        // Act
        let all = all_svgs();
        // Assert — the documented set size; new assets extend this list.
        assert_eq!(all.len(), 57);
    }

    #[test]
    fn every_embedded_svg_is_non_empty() {
        // Act + Assert — a truncated embedding would render nothing.
        for (file, bytes) in all_svgs() {
            assert!(!bytes.is_empty(), "{file} is empty");
        }
    }

    #[test]
    fn every_embedded_svg_is_well_formed() {
        // Act + Assert — each asset is UTF-8, opens with an `<svg` root and
        // closes it; anything else fails to parse at load time.
        for (file, bytes) in all_svgs() {
            let text = std::str::from_utf8(bytes)
                .unwrap_or_else(|_| panic!("{file} is not valid UTF-8"));
            let trimmed = text.trim_end();
            assert!(trimmed.starts_with("<svg "), "{file} lacks the svg prologue");
            assert!(trimmed.ends_with("</svg>"), "{file} lacks the closing svg tag");
        }
    }

    /// Column letters of the pieces sheet, in sheet order: K, Q, R, B, N, P.
    const PIECE_COLS: [&str; 6] = ["k", "q", "r", "b", "n", "p"];
    /// Column letters of the promotion sheet — the USER-CONFIRMED order
    /// Q, N, R, B, matching [`PROMO_ROLES`].
    const PROMO_COLS: [&str; 4] = ["q", "n", "r", "b"];
    /// Edge of one cell in the sheets' authoring grid.
    const CELL: u32 = 256;

    /// The 56 sheet-derived assets as `(sheet, registry file, x0, y0)` — the exact
    /// slice table `tools/split_sheets.py` derives (mirrored here so the
    /// test can re-derive every registry file from the sheets).
    fn sheet_slices() -> Vec<(&'static str, String, u32, u32)> {
        let mut slices = Vec::new();
        for (ci, col) in PIECE_COLS.iter().enumerate() {
            for (ri, row) in ["w", "b"].iter().enumerate() {
                slices.push((
                    "pieces.svg",
                    format!("piece_{row}{col}.svg"),
                    ci as u32 * CELL,
                    ri as u32 * CELL,
                ));
            }
        }
        for (name, ci) in [("dot", 0), ("capture", 1), ("check", 2), ("lastmove", 3)] {
            slices.push(("highlights.svg", format!("highlight_{name}.svg"), ci * CELL, 0));
        }
        // Icons sheet row 0: the in-game controls.
        for (name, ci) in [("flip", 0), ("takeback", 1), ("resign", 2), ("draw", 3)] {
            slices.push(("icons.svg", format!("icon_{name}.svg"), ci * CELL, 0));
        }
        // Icons sheet row 1: New Game, position-browser arrows, Chess960.
        for (name, ci) in [("new", 0), ("prev", 1), ("next", 2), ("chess960", 3)] {
            slices.push(("icons.svg", format!("icon_{name}.svg"), ci * CELL, CELL));
        }
        for (name, ci, ri) in [
            ("timeout_win", 0, 0),
            ("timeout", 1, 0),
            ("stalemate", 2, 0),
            ("agreement", 3, 0),
            ("mate", 0, 1),
            ("mate_loss", 1, 1),
            ("resignation", 2, 1),
            ("other_draw", 3, 1),
        ] {
            slices.push((
                "result.svg",
                format!("result_{name}.svg"),
                ci * CELL,
                ri * CELL,
            ));
        }
        for (ci, col) in PROMO_COLS.iter().enumerate() {
            for (ri, row) in ["w", "b"].iter().enumerate() {
                slices.push((
                    "promotion.svg",
                    format!("promo_{row}{col}.svg"),
                    ci as u32 * CELL,
                    ri as u32 * CELL,
                ));
            }
        }
        for (index, name) in PERSONALITY_NAMES.iter().enumerate() {
            let file_name = format!("personality_{}.svg", name.to_ascii_lowercase());
            slices.push((
                "personalities.svg",
                file_name,
                (index % 4) as u32 * CELL,
                (index / 4) as u32 * CELL,
            ));
        }
        slices
    }

    /// Re-derives one registry file from its sheet exactly the way
    /// `tools/split_sheets.py` does: the whole sheet document with only
    /// the root `<svg>` tag rewritten to the cell's viewBox (an SVG clips
    /// to its viewBox, so the other cells simply do not render).
    fn crop_cell(sheet: &str, x0: u32, y0: u32) -> String {
        let start = sheet.find("<svg").expect("the sheet lacks a root <svg> tag");
        let end = start + sheet[start..].find('>').expect("unterminated root tag") + 1;
        let root = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x0} {y0} {CELL} {CELL}\" \
             width=\"{CELL}\" height=\"{CELL}\">"
        );
        format!("{root}{}", &sheet[end..])
    }

    /// Byte-exact comparison with a stale-embed diagnostic: locates the
    /// first difference instead of dumping two whole SVG documents.
    fn assert_fresh_crop(file: &str, fresh: &[u8], embedded: &[u8]) {
        if fresh == embedded {
            return;
        }
        let at = fresh
            .iter()
            .zip(embedded)
            .position(|(want, have)| want != have)
            .unwrap_or_else(|| fresh.len().min(embedded.len()));
        let context = |bytes: &[u8]| {
            let lo = at.saturating_sub(24);
            let hi = (at + 24).min(bytes.len());
            String::from_utf8_lossy(&bytes[lo..hi]).into_owned()
        };
        panic!(
            "{file} is stale against the user sheets: fresh crop is {} bytes, \
             embedded is {} bytes, first difference at byte {at} \
             (fresh …{fresh_context}…, embedded …{embedded_context}…); \
             re-run tools/split_sheets.py",
            fresh.len(),
            embedded.len(),
            fresh_context = context(fresh),
            embedded_context = context(embedded),
        );
    }

    #[test]
    fn embedded_assets_are_fresh_crops_of_the_user_sheets() {
        // Arrange — all six sheets, read once; the slice table; the
        // embedded registry.
        let mut sheets = std::collections::HashMap::new();
        for name in [
            "pieces.svg",
            "highlights.svg",
            "icons.svg",
            "result.svg",
            "promotion.svg",
            "personalities.svg",
        ] {
            let path = format!("design/{name}");
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("cannot read the user sheet {path}: {error}"));
            sheets.insert(name, text);
        }
        let registry = all_svgs();

        // Act + Assert — every registry file matches its cell in the CURRENT
        // design/ sheets. Icon sheets compare rendered cell pixels because
        // they retain only their selected group and shared defs; changes to a
        // sibling cell must not force unchanged icon files to be rewritten.
        // Other sheets retain their byte-for-byte freshness guard.
        for (sheet_name, file, x0, y0) in sheet_slices() {
            let fresh = crop_cell(&sheets[sheet_name], x0, y0);
            let (_, embedded) = registry
                .iter()
                .find(|(name, _)| *name == file)
                .unwrap_or_else(|| panic!("{file} is not in the embedded registry"));
            if sheet_name == "icons.svg" {
                let fresh_pixels = rasterize(fresh.as_bytes()).pixels().to_vec();
                let embedded_pixels = rasterize(embedded).pixels().to_vec();
                assert_eq!(
                    fresh_pixels, embedded_pixels,
                    "{file} does not match the visible art in its design/icons.svg cell"
                );
            } else {
                assert_fresh_crop(&file, fresh.as_bytes(), embedded);
            }
        }

        // The board image is the verbatim sheet copy.
        let fresh_board = std::fs::read("design/board.svg")
            .expect("cannot read the user sheet design/board.svg");
        assert_fresh_crop("board.svg", &fresh_board, BOARD);
    }

    fn svg_view_box(bytes: &[u8]) -> [u32; 4] {
        let text = std::str::from_utf8(bytes).expect("SVG is UTF-8");
        let root_end = text.find('>').expect("SVG root is terminated");
        let root = &text[..root_end];
        let value = root
            .split_once("viewBox=\"")
            .and_then(|(_, value)| value.split_once('"').map(|(value, _)| value))
            .expect("SVG root has a viewBox");
        let values: Vec<u32> = value
            .split_whitespace()
            .map(|part| part.parse().expect("viewBox coordinate is an integer"))
            .collect();
        values
            .try_into()
            .expect("viewBox has four coordinates")
    }

    #[test]
    fn personality_assets_match_their_source_cells_and_view_boxes() {
        let sheet = std::fs::read_to_string("design/personalities.svg")
            .expect("cannot read design/personalities.svg");
        let registry = all_svgs();

        assert_eq!(PERSONALITY_NAMES.len(), 16);
        for (index, name) in PERSONALITY_NAMES.iter().enumerate() {
            let file = format!("personality_{}.svg", name.to_ascii_lowercase());
            let (x, y) = ((index % 4) as u32 * CELL, (index / 4) as u32 * CELL);
            let fresh = crop_cell(&sheet, x, y);
            let (_, embedded) = registry
                .iter()
                .find(|(registered, _)| *registered == file)
                .unwrap_or_else(|| panic!("{file} is missing from the asset registry"));

            assert_eq!(*embedded, fresh.as_bytes(), "{file} does not match its source cell");
            assert_eq!(svg_view_box(embedded), [x, y, CELL, CELL], "{file} viewBox");
        }
    }

    #[test]
    fn new_picker_assets_rasterize_to_visible_pixels() {
        for (file, bytes) in all_svgs()
            .into_iter()
            .filter(|(file, _)| file.starts_with("personality_"))
        {
            let visible = visible_pixels(&rasterize(bytes));
            let floor = visible_pixel_floor(file);
            assert!(
                visible >= floor,
                "{file} renders only {visible} visible pixels (floor {floor})"
            );
        }
    }

    #[test]
    fn chess960_icon_crop_contains_only_its_own_icon_group() {
        let icon = std::str::from_utf8(ICON_CHESS960).expect("icon SVG is UTF-8");

        assert!(icon.contains("viewBox=\"768 256 256 256\""));
        assert!(icon.contains("translate(768, 256)"));
        assert!(icon.contains("Col 3 (x: 768, y: 256): Chess960"));
        assert!(icon.contains("Top Chess Crown"));
        assert!(icon.contains("Custom Geometric \"960\" Numerals"));
        assert!(!icon.contains("translate(0, 0)"));
        assert!(!icon.contains("translate(256, 256)"));
        assert!(!icon.contains("translate(512, 256)"));
    }

    #[test]
    fn every_embedded_svg_rasterizes_to_visible_pixels() {
        // Arrange — the same resvg the installed svg loader uses.
        // Act + Assert — the regression guard for the whole pipeline: an
        // SVG whose geometry falls outside its viewBox rasterizes blank,
        // and this catches it headlessly before any window opens. The
        // floors are fractions of the rasterization cell, at roughly a
        // quarter of each asset class's measured coverage, so minor
        // artwork tweaks cannot flip the guard while a blank, clipped or
        // structurally broken render (a dropped badge or card frame)
        // still fails loudly.
        for (file, bytes) in all_svgs() {
            let image = rasterize(bytes);
            let visible = visible_pixels(&image);
            let floor = visible_pixel_floor(file);
            assert!(
                visible >= floor,
                "{file} renders only {visible} visible pixels (floor {floor})"
            );
        }
    }

    #[test]
    fn piece_ink_centers_match_rasterized_bounds_for_both_colors() {
        for (name, bytes, role) in [
            ("white king", PIECE_WK, Role::King),
            ("black king", PIECE_BK, Role::King),
            ("white queen", PIECE_WQ, Role::Queen),
            ("black queen", PIECE_BQ, Role::Queen),
            ("white rook", PIECE_WR, Role::Rook),
            ("black rook", PIECE_BR, Role::Rook),
            ("white bishop", PIECE_WB, Role::Bishop),
            ("black bishop", PIECE_BB, Role::Bishop),
            ("white knight", PIECE_WN, Role::Knight),
            ("black knight", PIECE_BN, Role::Knight),
            ("white pawn", PIECE_WP, Role::Pawn),
            ("black pawn", PIECE_BP, Role::Pawn),
        ] {
            let image = rasterize(bytes);
            let mut min_x = image.width();
            let mut max_x = 0;
            let mut min_y = image.height();
            let mut max_y = 0;
            for (index, pixel) in image.pixels().iter().enumerate() {
                if pixel.a() > 0 {
                    let x = index % image.width();
                    let y = index / image.width();
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
            let ink_center_x = (min_x + max_x + 1) as f32 / (2.0 * image.width() as f32);
            let measured_center_y =
                (min_y + max_y + 1) as f32 / (2.0 * image.height() as f32);
            assert!(
                (ink_center_x - 0.5).abs() <= 1.0 / image.width() as f32,
                "{name} visible ink should be horizontally centered, got {ink_center_x}"
            );
            assert!(
                (measured_center_y - ink_center_y(role)).abs() <= 1.0 / image.height() as f32,
                "{name} measured center {measured_center_y} disagrees with role offset {}",
                ink_center_y(role)
            );
        }
    }

    /// Pixel area of the 256x256 rasterization cell every guard measures
    /// against; floors are fractions of it, not magic pixel counts.
    const CELL_PIXELS: usize = 256 * 256;

    /// `percent`% of one rasterization cell.
    fn fraction_of_cell(percent: usize) -> usize {
        CELL_PIXELS / 100 * percent
    }

    /// Visible-pixel floor of one embedded asset as a fraction of the
    /// rasterization cell (see the test above for the tuning rule).
    fn visible_pixel_floor(file: &str) -> usize {
        match file {
            // The silhouette pieces measure 19-24% of the cell.
            "piece_wk.svg" | "piece_wq.svg" | "piece_wr.svg" | "piece_wb.svg"
            | "piece_wn.svg" | "piece_wp.svg" | "piece_bk.svg" | "piece_bq.svg"
            | "piece_br.svg" | "piece_bb.svg" | "piece_bn.svg" | "piece_bp.svg" => {
                fraction_of_cell(4)
            }
            // The dot measures 11%, capture wedges 12%, and the latest
            // hairline arrow is intentionally very thin (~1.3%).
            "highlight_dot.svg" | "highlight_capture.svg" => fraction_of_cell(2),
            "highlight_lastmove.svg" => fraction_of_cell(1),
            // The full-cell check glow rect measures 87%.
            "highlight_check.svg" => fraction_of_cell(25),
            // The ui-tile badges (icons and result symbols) measure 80%.
            "icon_flip.svg" | "icon_takeback.svg" | "icon_resign.svg" | "icon_draw.svg"
            | "icon_new.svg" | "icon_prev.svg" | "icon_next.svg"
            | "icon_chess960.svg"
            | "result_timeout_win.svg" | "result_timeout.svg" | "result_stalemate.svg"
            | "result_agreement.svg" | "result_other_draw.svg" | "result_mate.svg"
            | "result_mate_loss.svg" | "result_resignation.svg"
            | "personality_amanda.svg" | "personality_ampere.svg" | "personality_cloe.svg"
            | "personality_deborah.svg" | "personality_defender.svg" | "personality_dynamic.svg"
            | "personality_grumpy.svg" | "personality_partisan.svg"
            | "personality_pawnsacker.svg" | "personality_balanced.svg"
            | "personality_pedrita.svg" | "personality_preston.svg" | "personality_simple.svg"
            | "personality_spitfire.svg" | "personality_strangler.svg"
            | "personality_swapper.svg" => {
                fraction_of_cell(40)
            }
            // The piece-card badges measure 84%.
            "promo_wq.svg" | "promo_wn.svg" | "promo_wr.svg" | "promo_wb.svg"
            | "promo_bq.svg" | "promo_bn.svg" | "promo_br.svg" | "promo_bb.svg" => {
                fraction_of_cell(40)
            }
            // The full-bleed, fully opaque board image.
            "board.svg" => fraction_of_cell(95),
            other => panic!("no floor registered for {other}"),
        }
    }

    #[test]
    fn the_last_move_arrow_is_authored_pointing_up() {
        // Arrange — the new arrow glyph, rasterized headlessly. The glyph
        // is a hairline shaft with its arrowhead at the top. The head's
        // two wings make the upper half measurably broader than the lower
        // half, pinning the UP-pointing base pose.
        let image = rasterize(HIGHLIGHT_LASTMOVE);

        // Act — visible mass per vertical half.
        let half = image.height() / 2;
        let (mut top, mut bottom) = (0usize, 0usize);
        for (index, pixel) in image.pixels().iter().enumerate() {
            if pixel.a() > 0 {
                if index / image.width() < half {
                    top += 1;
                } else {
                    bottom += 1;
                }
            }
        }

        // Assert — the intrinsic base pose the board's rotation math
        // relies on (arrow_placement aims an up glyph); a flipped glyph
        // fails here and the math must be revisited.
        assert!(
            top > bottom,
            "the arrowhead should make the top half broader (pointing up), \
             got top {top} vs bottom {bottom}"
        );
    }

    #[test]
    fn the_board_image_renders_patterned_textured_squares() {
        // Arrange — the board background rasterized headlessly at the
        // 256x256 size of a board pane; one square is 32px.
        let image = rasterize(BOARD);
        assert_eq!([image.width(), image.height()], [256, 256]);

        // Act + Assert (pattern): the corner squares must show the
        // documented parity — a8 light at the top-left (so a1 is dark at
        // the bottom-left in the natural, White view). The stone-texture
        // filter only darkens squares (multiply with a dark overlay at
        // alpha <= 0.14), leaving light corners above 150 and dark
        // corners below 140 — a wide, texture-proof gap.
        let corner = |x: usize, y: usize| luminance(image.pixels()[y * image.width() + x]);
        assert!(
            corner(16, 16) > 150,
            "a8 (top-left) must be a light square"
        );
        assert!(
            corner(240, 16) < 140,
            "h8 (top-right) must be a dark square"
        );
        assert!(
            corner(16, 240) < 140,
            "a1 (bottom-left) must be a dark square"
        );
        assert!(
            corner(240, 240) > 150,
            "h1 (bottom-right) must be a light square"
        );

        // Act + Assert (texture): the feTurbulence grain must actually
        // render — the luminance inside one square varies clearly more
        // than a flat fill ever could.
        let a8: Vec<u32> = (4..28)
            .flat_map(|y| (4..28).map(move |x| (x, y)))
            .map(|(x, y)| luminance(image.pixels()[y * image.width() + x]))
            .collect();
        let spread = a8.iter().copied().max().unwrap_or(0) - a8.iter().copied().min().unwrap_or(0);
        assert!(
            spread > 4,
            "the stone texture must modulate the a8 square \
             (luminance spread {spread} is flat)"
        );
    }

    #[test]
    fn piece_mapping_resolves_every_documented_file() {
        // Arrange — the documented 12-file layout.
        let layout = [
            (Color::White, Role::King, "bytes://piece_wk.svg", PIECE_WK),
            (Color::White, Role::Queen, "bytes://piece_wq.svg", PIECE_WQ),
            (Color::White, Role::Rook, "bytes://piece_wr.svg", PIECE_WR),
            (Color::White, Role::Bishop, "bytes://piece_wb.svg", PIECE_WB),
            (Color::White, Role::Knight, "bytes://piece_wn.svg", PIECE_WN),
            (Color::White, Role::Pawn, "bytes://piece_wp.svg", PIECE_WP),
            (Color::Black, Role::King, "bytes://piece_bk.svg", PIECE_BK),
            (Color::Black, Role::Queen, "bytes://piece_bq.svg", PIECE_BQ),
            (Color::Black, Role::Rook, "bytes://piece_br.svg", PIECE_BR),
            (Color::Black, Role::Bishop, "bytes://piece_bb.svg", PIECE_BB),
            (Color::Black, Role::Knight, "bytes://piece_bn.svg", PIECE_BN),
            (Color::Black, Role::Pawn, "bytes://piece_bp.svg", PIECE_BP),
        ];

        // Act + Assert — every (color, role) resolves to its file's URI and
        // byte constant (content equality: no two embedded SVGs share
        // bytes, and const slices carry no address guarantee).
        for (color, role, uri, bytes) in layout {
            let (found_uri, found_bytes) = piece_asset(color, role);
            assert_eq!(found_uri, uri, "{color:?} {role:?} URI");
            assert_eq!(
                found_bytes, bytes,
                "{color:?} {role:?} must resolve to the {uri} constant",
            );
        }
    }

    #[test]
    fn promo_mapping_follows_the_user_confirmed_grid() {
        // Arrange — row 0 = white, row 1 = black; cols Q, N, R, B.
        let grid = [
            (Color::White, Role::Queen, "bytes://promo_wq.svg", PROMO_WQ),
            (Color::White, Role::Knight, "bytes://promo_wn.svg", PROMO_WN),
            (Color::White, Role::Rook, "bytes://promo_wr.svg", PROMO_WR),
            (Color::White, Role::Bishop, "bytes://promo_wb.svg", PROMO_WB),
            (Color::Black, Role::Queen, "bytes://promo_bq.svg", PROMO_BQ),
            (Color::Black, Role::Knight, "bytes://promo_bn.svg", PROMO_BN),
            (Color::Black, Role::Rook, "bytes://promo_br.svg", PROMO_BR),
            (Color::Black, Role::Bishop, "bytes://promo_bb.svg", PROMO_BB),
        ];

        // Act + Assert — every badge resolves to its confirmed cell.
        for (color, role, uri, bytes) in grid {
            let (found_uri, found_bytes) = promo_asset(color, role);
            assert_eq!(found_uri, uri, "{color:?} {role:?} URI");
            assert_eq!(
                found_bytes, bytes,
                "{color:?} {role:?} must resolve to the {uri} constant",
            );
        }

        // The picker iterates exactly the confirmed column order.
        assert_eq!(
            PROMO_ROLES,
            [Role::Queen, Role::Knight, Role::Rook, Role::Bishop],
        );
    }

    #[test]
    #[should_panic(expected = "promotion offers only Q/N/R/B")]
    fn promo_rejects_non_promotion_roles() {
        // Act — a pawn "promotion" is a programming error, not a state.
        promo_asset(Color::White, Role::Pawn);
    }

    type ResultAssetFixture = (ResultSymbol, &'static str, &'static [u8], fn() -> Image<'static>);

    #[test]
    fn highlight_icon_and_result_assets_resolve_their_files() {
        // Act + Assert — each named accessor maps to its documented file.
        let highlights = [
            (Highlight::Dot, "bytes://highlight_dot.svg", HIGHLIGHT_DOT),
            (Highlight::Capture, "bytes://highlight_capture.svg", HIGHLIGHT_CAPTURE),
            (Highlight::Check, "bytes://highlight_check.svg", HIGHLIGHT_CHECK),
            (Highlight::LastMove, "bytes://highlight_lastmove.svg", HIGHLIGHT_LASTMOVE),
        ];
        for (kind, uri, bytes) in highlights {
            let (found_uri, found_bytes) = highlight_asset(kind);
            assert_eq!(found_uri, uri, "{kind:?} URI");
            assert_eq!(found_bytes, bytes, "{kind:?} must resolve to the {uri} constant");
        }

        let icons = [
            (Icon::Flip, "bytes://icon_flip.svg", ICON_FLIP),
            (Icon::Takeback, "bytes://icon_takeback.svg", ICON_TAKEBACK),
            (Icon::Resign, "bytes://icon_resign.svg", ICON_RESIGN),
            (Icon::Draw, "bytes://icon_draw.svg", ICON_DRAW),
            (Icon::New, "bytes://icon_new.svg", ICON_NEW),
            (Icon::Prev, "bytes://icon_prev.svg", ICON_PREV),
            (Icon::Next, "bytes://icon_next.svg", ICON_NEXT),
            (Icon::Chess960, "bytes://icon_chess960.svg", ICON_CHESS960),
        ];
        for (kind, uri, bytes) in icons {
            let (found_uri, found_bytes) = icon_asset(kind);
            assert_eq!(found_uri, uri, "{kind:?} URI");
            assert_eq!(found_bytes, bytes, "{kind:?} must resolve to the {uri} constant");
        }

        let symbols: [ResultAssetFixture; 8] = [
            (
                ResultSymbol::TimeoutWin,
                "bytes://result_timeout_win.svg",
                RESULT_TIMEOUT_WIN,
                result_timeout_win,
            ),
            (
                ResultSymbol::Timeout,
                "bytes://result_timeout.svg",
                RESULT_TIMEOUT,
                result_timeout,
            ),
            (
                ResultSymbol::Stalemate,
                "bytes://result_stalemate.svg",
                RESULT_STALEMATE,
                result_stalemate,
            ),
            (
                ResultSymbol::Agreement,
                "bytes://result_agreement.svg",
                RESULT_AGREEMENT,
                result_agreement,
            ),
            (
                ResultSymbol::OtherDraw,
                "bytes://result_other_draw.svg",
                RESULT_OTHER_DRAW,
                result_other_draw,
            ),
            (
                ResultSymbol::Mate,
                "bytes://result_mate.svg",
                RESULT_MATE,
                result_mate,
            ),
            (
                ResultSymbol::MateLoss,
                "bytes://result_mate_loss.svg",
                RESULT_MATE_LOSS,
                result_mate_loss,
            ),
            (
                ResultSymbol::Resignation,
                "bytes://result_resignation.svg",
                RESULT_RESIGNATION,
                result_resignation,
            ),
        ];
        for (kind, uri, bytes, accessor) in symbols {
            let (found_uri, found_bytes) = result_asset(kind);
            assert_eq!(found_uri, uri, "{kind:?} URI");
            assert_eq!(found_bytes, bytes, "{kind:?} must resolve to the {uri} constant");
            let _image = accessor();
        }
    }

    #[test]
    fn personality_accessors_resolve_registry_assets() {
        for name in PERSONALITY_NAMES {
            let file = format!("personality_{}.svg", name.to_ascii_lowercase());
            let (uri, bytes) =
                personality_asset(name).unwrap_or_else(|| panic!("{name} has no icon mapping"));
            assert_eq!(uri, format!("bytes://{file}"), "{name} loader URI");
            assert!(
                all_svgs().iter().any(|(registered, embedded)| {
                    *registered == file && *embedded == bytes
                }),
                "{name} does not resolve to the {file} registry entry"
            );
            assert!(personality_icon(name).is_some(), "{name} should expose an Image");
        }

        assert!(personality_asset("unknown").is_none());
    }

    #[test]
    fn board_resolves_the_whole_board_image() {
        // Act + Assert — the board background image.
        let (uri, bytes) = board_asset();
        assert_eq!(uri, "bytes://board.svg");
        assert_eq!(bytes, BOARD);
    }
}
