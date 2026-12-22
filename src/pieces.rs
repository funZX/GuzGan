//! Embedded vector asset registry — the app's entire visual set.
//!
//! All 32 user-authored SVGs of `assets/vector/` are embedded at compile
//! time with [`include_bytes!`]; nothing is ever read from disk at
//! runtime, keeping the executable fully self-contained. The files are
//! pure viewBox crops of the hand-authored sheets in `data/`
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
//! every mapping to its file-name constant and rasterize all 32 SVGs
//! headlessly (visible-pixel floors per file, the last-move arrow's
//! intrinsic downward pose, and the board image's pattern/texture
//! visibility), so a broken asset fails `cargo test` instead of
//! shipping an invisible board.
//!
//! Asset map (see `assets/vector/README.md` for the cropping
//! derivation):
//! * `piece_{w,b}{k,q,r,b,n,p}.svg` — the 12 pieces, addressed by
//!   [`pieces::piece`] as `(color, role)`.
//! * `highlight_{dot,capture,check,lastmove}.svg` — legal-move dot,
//!   capture brackets, king-in-check glow, last-move arrow.
//! * `icon_{flip,takeback,resign,draw}.svg` — the side-panel buttons
//!   (consumed by the game-flow subtask's icon row).
//! * `result_{mate,stalemate,timeout}.svg` — GameOver symbols (consumed
//!   by the game-flow subtask's result screen; other outcomes stay
//!   text).
//! * `promo_{w,b}{q,n,r,b}.svg` — promotion badges, USER-CONFIRMED
//!   mapping: row 0 = white, row 1 = black; columns Q, N, R, B.
//! * `board.svg` — the whole-board background image (64 squares as a
//!   pattern fill with a stone-grain filter; a1 dark bottom-left in the
//!   natural orientation), consumed by `board.rs` via [`pieces::board`].

use eframe::egui::Image;
use shakmaty::{Color, Role};

// ---------------------------------------------------------------------------
// Embedded SVGs (the 32-file set of assets/vector)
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

/// Side-panel button icons: `icon_{flip,takeback,resign,draw}.svg`.
const ICON_FLIP: &[u8] = include_bytes!("../assets/vector/icon_flip.svg");
const ICON_TAKEBACK: &[u8] = include_bytes!("../assets/vector/icon_takeback.svg");
const ICON_RESIGN: &[u8] = include_bytes!("../assets/vector/icon_resign.svg");
const ICON_DRAW: &[u8] = include_bytes!("../assets/vector/icon_draw.svg");

/// GameOver symbols: `result_{mate,stalemate,timeout}.svg`.
const RESULT_MATE: &[u8] = include_bytes!("../assets/vector/result_mate.svg");
const RESULT_STALEMATE: &[u8] = include_bytes!("../assets/vector/result_stalemate.svg");
const RESULT_TIMEOUT: &[u8] = include_bytes!("../assets/vector/result_timeout.svg");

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

/// The four board overlays cropped from `data/highlights.svg`.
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

/// The side-panel button icons cropped from `data/icons.svg`.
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
}

/// The `(loader URI, embedded bytes)` pair of a button icon.
fn icon_asset(icon: Icon) -> (&'static str, &'static [u8]) {
    match icon {
        Icon::Flip => ("bytes://icon_flip.svg", ICON_FLIP),
        Icon::Takeback => ("bytes://icon_takeback.svg", ICON_TAKEBACK),
        Icon::Resign => ("bytes://icon_resign.svg", ICON_RESIGN),
        Icon::Draw => ("bytes://icon_draw.svg", ICON_DRAW),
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

/// The GameOver symbols cropped from `data/result.svg` (row 1); every
/// other outcome falls back to text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResultSymbol {
    /// Checkmate crown.
    Mate,
    /// Stalemate.
    Stalemate,
    /// Timeout clock.
    Timeout,
}

/// The `(loader URI, embedded bytes)` pair of a result symbol.
fn result_asset(symbol: ResultSymbol) -> (&'static str, &'static [u8]) {
    match symbol {
        ResultSymbol::Mate => ("bytes://result_mate.svg", RESULT_MATE),
        ResultSymbol::Stalemate => ("bytes://result_stalemate.svg", RESULT_STALEMATE),
        ResultSymbol::Timeout => ("bytes://result_timeout.svg", RESULT_TIMEOUT),
    }
}

/// The checkmate crown for the GameOver screen.
pub fn result_mate() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::Mate))
}

/// The stalemate symbol for the GameOver screen.
pub fn result_stalemate() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::Stalemate))
}

/// The timeout clock for the GameOver screen.
pub fn result_timeout() -> Image<'static> {
    from_asset(result_asset(ResultSymbol::Timeout))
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

    /// The complete embedded set as `(file name, bytes)` — 32 SVGs.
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
            ("result_mate.svg", RESULT_MATE),
            ("result_stalemate.svg", RESULT_STALEMATE),
            ("result_timeout.svg", RESULT_TIMEOUT),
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
    fn the_registry_embeds_exactly_32_assets() {
        // Act
        let all = all_svgs();
        // Assert — the documented set size; new assets extend this list.
        assert_eq!(all.len(), 32);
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

    #[test]
    fn every_embedded_svg_rasterizes_to_visible_pixels() {
        // Arrange — the same resvg the installed svg loader uses.
        // Act + Assert — the regression guard for the whole pipeline: an
        // SVG whose geometry falls outside its viewBox rasterizes blank,
        // and this catches it headlessly before any window opens. The
        // floors are per-file, tuned to the user-authored artwork (about
        // half of each glyph's measured coverage, so minor rasterizer
        // changes cannot flip the guard while a blank or clipped render
        // still fails loudly).
        for (file, bytes) in all_svgs() {
            let image = rasterize(bytes);
            let visible = visible_pixels(&image);
            eprintln!("MEASURE {file} {visible}"); // TEMP: floor tuning
            let floor = visible_pixel_floor(file);
            assert!(
                visible >= floor,
                "{file} renders only {visible} visible pixels (floor {floor})"
            );
        }
    }

    /// Measured visible-pixel floor of one embedded asset (see the test
    /// above for how the values are tuned).
    fn visible_pixel_floor(file: &str) -> usize {
        match file {
            "piece_wk.svg" | "piece_bk.svg" => 2_900,
            "piece_wq.svg" | "piece_bq.svg" => 2_900,
            "piece_wr.svg" | "piece_br.svg" => 3_200,
            "piece_wb.svg" | "piece_bb.svg" => 2_800,
            "piece_wn.svg" | "piece_bn.svg" => 2_600,
            "piece_wp.svg" | "piece_bp.svg" => 2_200,
            "highlight_dot.svg" => 4_500,
            "highlight_capture.svg" => 1_700,
            "highlight_check.svg" => 33_000,
            "highlight_lastmove.svg" => 4_000,
            "icon_flip.svg" => 28_000,
            "icon_takeback.svg" => 28_000,
            "icon_resign.svg" => 28_000,
            "icon_draw.svg" => 28_000,
            "result_mate.svg" | "result_stalemate.svg" | "result_timeout.svg" => 28_000,
            "promo_wq.svg" | "promo_wn.svg" | "promo_wr.svg" | "promo_wb.svg" => 34_000,
            "promo_bq.svg" | "promo_bn.svg" | "promo_br.svg" | "promo_bb.svg" => 34_000,
            "board.svg" => 65_000,
            other => panic!("no floor registered for {other}"),
        }
    }

    #[test]
    fn the_last_move_arrow_is_authored_pointing_down() {
        // Arrange — the new arrow glyph, rasterized headlessly. The glyph
        // is a wide tail fanning out below its top point and tapering to
        // a spike, so a DOWN-pointing pose carries clearly more visible
        // mass above the midline than below it (an up-pointing glyph
        // would reverse the ratio).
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
        // relies on (arrow_angle aims a down glyph); a re-authored
        // flipped glyph fails here and the math must be revisited.
        assert!(
            top > bottom * 2,
            "the arrow must be tail-heavy above the midline (pointing down), \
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
        ];
        for (kind, uri, bytes) in icons {
            let (found_uri, found_bytes) = icon_asset(kind);
            assert_eq!(found_uri, uri, "{kind:?} URI");
            assert_eq!(found_bytes, bytes, "{kind:?} must resolve to the {uri} constant");
        }

        let symbols = [
            (ResultSymbol::Mate, "bytes://result_mate.svg", RESULT_MATE),
            (ResultSymbol::Stalemate, "bytes://result_stalemate.svg", RESULT_STALEMATE),
            (ResultSymbol::Timeout, "bytes://result_timeout.svg", RESULT_TIMEOUT),
        ];
        for (kind, uri, bytes) in symbols {
            let (found_uri, found_bytes) = result_asset(kind);
            assert_eq!(found_uri, uri, "{kind:?} URI");
            assert_eq!(found_bytes, bytes, "{kind:?} must resolve to the {uri} constant");
        }
    }

    #[test]
    fn board_resolves_the_whole_board_image() {
        // Act + Assert — the 32nd asset: the board background image.
        let (uri, bytes) = board_asset();
        assert_eq!(uri, "bytes://board.svg");
        assert_eq!(bytes, BOARD);
    }
}
