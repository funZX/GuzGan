<!-- Context: guzgan/errors | Priority: medium | Version: 1.0 | Updated: 2026-12-22 -->

# SVG Asset Gotchas

**Purpose**: Rendering pitfalls hit during the GuzGan asset pipeline — and the guards that pin them.

**Last Updated**: 2026-12-22

## Blank renders after trace→slice (potrace)

**Symptom**: Sliced SVGs rasterize blank / pieces go invisible.
**Cause**: potrace places geometry under root-level transforms; slicing that drops the root transform leaves geometry OUTSIDE the cropped viewBox, so resvg paints nothing. (The potrace-traced set was rejected by the user as unfaithful and deleted, along with `tools/trace_assets.py`.)
**Solution**: Author sheets by hand; `tools/split_sheets.py` keeps the ENTIRE source document and only rewrites the root `<svg>` viewBox — nothing is lost.
**Prevention**: Never trace→slice. The rasterization guard (`every_embedded_svg_rasterizes_to_visible_pixels`) fails `cargo test` on blank renders — visible-pixel floors are fractions of the 256×256 rasterization cell.

## resvg DOES render `<pattern>` + feTurbulence

**Symptom**: (anticipated, then verified) — "will the pattern/filter board render at all?"
**Cause/Fact**: Verified empirically: `board.svg`'s 512×512 chess-squares pattern + feTurbulence stone texture rasterize correctly through the egui_extras resvg backend; the guard pins the board's visible pixels and orientation parity.
**Prevention**: Keep the guard green whenever `board.svg` changes.

## Source root namespace typo is harmless

**Symptom**: `design/pieces.svg` carries a typo'd root `xmlns="http://w3.org"`.
**Cause**: Authoring typo in the sheet's root tag.
**Solution**: Nothing to fix — the slicer rewrites every cell's root `<svg>`, so embedded slices carry the correct namespace. Do not hand-copy a source root into a slice.

## 📂 Codebase References

**Guards**:
- `src/pieces.rs` - Headless rasterization tests (all 40 SVGs)

**Tools**:
- `tools/split_sheets.py` - Root rewrite + viewBox validation

**Assets**:
- `design/pieces.svg` - Sheet with the namespace typo
- `design/board.svg` - Pattern + feTurbulence board

## Related

- `../guides/vector-asset-pipeline.md` - The correct update workflow
- `../concepts/vector-asset-architecture.md` - Pipeline overview
