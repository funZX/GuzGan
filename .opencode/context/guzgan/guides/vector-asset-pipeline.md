<!-- Context: guzgan/guides | Priority: critical | Version: 1.0 | Updated: 2026-12-22 -->

# Vector Asset Pipeline

**Purpose**: Change GuzGan's visuals without breaking the embedded-asset pipeline.

**Last Updated**: 2026-12-22

## Prerequisites

- The sheets in `design/` are the visual source of truth (user-authored); everything in `assets/vector/` is DERIVED.
- `tools/split_sheets.py` crops by PURE viewBox: each output keeps the ENTIRE source document (defs, groups, uses) but rewrites the root `<svg>` tag to one cell's rect — SVG clips to the viewBox; the rewrite also fixes the source root's typo'd namespace.

## Sheet Grids (must stay unchanged)

| Sheet | Size | Layout |
|-------|------|--------|
| `pieces.svg` | 1536×512 | row 0 = white, row 1 = black; cols K, Q, R, B, N, P |
| `highlights.svg` | 1024×256 | dot, capture brackets, check glow, tapered last-move arrow |
| `icons.svg` | 1024×512 | row 0: flip, takeback, resign, draw; row 1 cols 0-2: new game, previous, next |
| `result.svg` | 1024×512 | 4 cols × 2 rows: row 0 = timeout win, timeout loss, stalemate, agreement; row 1 = mate win, mate loss, resignation, other draw |
| `promotion.svg` | 1024×512 | row 0 = white, row 1 = black; cols Q, N, R, B |
| `board.svg` | 2048×2048 | full-bleed 8×8: 512×512 chess-squares pattern + feTurbulence; light #b5b0a1 / dark #837b6a |

## Steps

1. Edit the sheet in `design/` — keep the grid geometry EXACTLY (dimensions + cell placement).
2. Re-run `python tools/split_sheets.py` — regenerates the 39 cell crops + `board.svg` in `assets/vector/` (40 files total), validating each output parses and carries the expected viewBox.
3. `cargo test` — the freshness guard in `src/pieces.rs` re-derives every crop byte-for-byte from the sheets and compares against the embedded files: edit a sheet without re-running the script and the test FAILS loudly. Never hand-edit slices.
4. The rasterization guard headlessly rasterizes all 40 embedded SVGs through the exact pinned `resvg = "=0.50.0"` dev-dependency: visible-pixel floors catch blank renders; the last-move arrow's intrinsic upward pose and the board's orientation parity are pinned.
5. Rebuild — `include_bytes!` embeds the new bytes; there are no runtime paths, nothing else to touch.

## Verification

- [ ] `cargo test` green including both guards (freshness + rasterization)
- [ ] Visual spot-check at a non-default window size (crispness = resvg re-rasterization working); check piece ink-centering offsets after any pieces.svg edit.

## 📂 Codebase References

**Tools**:
- `tools/split_sheets.py` - The slicer (viewBox cropping + root rewrite)

**Guards**:
- `src/pieces.rs` - sheet_slices()/crop_cell() re-derivation test; every_embedded_svg_rasterizes_to_visible_pixels; per-role rasterized ink bounds

**Assets**:
- `assets/vector/README.md` - Full registry mapping
- `design/*.svg` - Authoring sheets

## Related

- `../concepts/vector-asset-architecture.md` - Why this pipeline exists
- `../errors/svg-asset-gotchas.md` - Rendering pitfalls the guards catch
