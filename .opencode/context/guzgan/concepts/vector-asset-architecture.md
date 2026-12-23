<!-- Context: guzgan/concepts | Priority: critical | Version: 1.0 | Updated: 2026-12-22 -->

# Vector Asset Architecture

**Purpose**: Why every GuzGan visual is user-authored vector art, embedded at compile time.

**Last Updated**: 2026-12-22

## Core Idea

The hand-authored sheet SVGs in `design/` are the visual source of truth. `tools/split_sheets.py` crops them by pure viewBox into 39 per-cell SVGs plus `board.svg` (40 total) in `assets/vector/`, which are embedded with `include_bytes!` — a fully self-contained binary that never reads visuals from disk. egui_extras' resvg loader re-rasterizes at display size, so every asset stays crisp at any window size.

## Key Points

- The earlier potrace-traced set (and `tools/trace_assets.py`) was REJECTED by the user as unfaithful and deleted; the `image` crate dependency went with it — no raster decoding remains.
- 40 files: 12 pieces + 4 highlights + 7 icons + 8 results + 8 promos + `board.svg`; the eight result icons are cropped from the 4×2 `design/result.svg` sheet. Typed accessors return `Image::from_bytes("bytes://<name>.svg", …)` — the `.svg` URI routes to the loader installed once at boot.
- The board background is `board.svg` (2048×2048 full-bleed 8×8: a 512×512 chess-squares pattern + feTurbulence stone texture, light #b5b0a1 / dark #837b6a) — NOT painter-drawn squares; the Black view renders the SAME image 180° rotated (square-color parity preserved, a1 dark bottom-left in natural orientation).
- The registry is pure (byte constants → Images); unit tests pin every mapping, re-derive every crop from the sheets, and headlessly rasterize all 40 SVGs.

## 📂 Codebase References

**Implementation**:
- `src/pieces.rs` - Embedded registry + accessors + guards
- `src/board.rs` - Board image, orientation, overlays
- `src/main.rs` - SVG loader install at boot

**Assets**:
- `assets/vector/README.md` - Full cropping derivation
- `design/*.svg` - Authoring sheets

**Configuration**:
- `Cargo.toml` - egui_extras "=0.38.1" features ["svg"]

## Related

- `../guides/vector-asset-pipeline.md` - How to update assets safely
- `../errors/svg-asset-gotchas.md` - Rendering pitfalls pinned by tests
