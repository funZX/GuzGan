# Vector assets — derivation notes

All 35 `.svg` files in this directory are **derived from the user-authored sheet SVGs in
`data/`** by pure viewBox cropping:

```bash
python3 tools/split_sheets.py            # writes this directory (assets/vector)
```

## Method: viewBox cropping (no geometry rewriting)

`tools/split_sheets.py` keeps each sheet's **entire document** — defs, gradients, shared
silhouette groups, `<use>` placements — and only rewrites the root `<svg>` tag so the
`viewBox` covers exactly one 256x256 cell. SVG clips to the viewBox, so every other cell
simply does not render; the visible cell renders **exactly as authored** (soft gradients,
plinth bases, piece-card frames, the check glow's radial gradient, the board's pattern and
feTurbulence stone texture all survive because the whole source document travels with each
slice). The rewritten root also carries the correct SVG namespace, so sheets with a
typo'd/missing namespace declaration still embed cleanly.

The cells were verified against the sheets' own `<use>` placements and comments; the full
cell maps live in the script's docstring.

## Asset map (the embedded 35-file registry)

| Files | Source sheet | Cell map |
|---|---|---|
| `piece_{w,b}{k,q,r,b,n,p}.svg` (12) | `data/pieces.svg` (1536x512) | 6 cols x 2 rows, cell 256: cols K,Q,R,B,N,P; row 0 = white, row 1 = black |
| `highlight_{dot,capture,check,lastmove}.svg` (4) | `data/highlights.svg` (1024x256) | 4 cols: legal-move dot, capture wedges, check glow, thin upward-pointing last-move arrow |
| `icon_{flip,takeback,resign,draw}.svg` (4) | `data/icons.svg` (1024x512) | row 0: Flip Board, Takeback, Resign, Offer Draw |
| `icon_{new,prev,next}.svg` (3) | `data/icons.svg` (1024x512) | row 1 cols 0-2: New Game, Previous Move, Next Move |
| `result_{mate,stalemate,timeout}.svg` (3) | `data/result.svg` (1024x512) | row 1 only (y=256): checkmate crown, stalemate/draw scales, timeout clock |
| `promo_{w,b}{q,n,r,b}.svg` (8) | `data/promotion.svg` (1024x512) | 4 cols x 2 rows: cols Q,N,R,B (**user-confirmed order**); row 0 = white, row 1 = black — each cell is a `<g translate>` holding the rounded `piece-card` frame plus the piece |
| `board.svg` (1) | `data/board.svg` (2048x2048) | copied **verbatim** (whole-board image: 512x512 `chess-squares` pattern fill of light `#b5b0a1` / dark `#837b6a` squares + `stone-texture` feTurbulence filter; a8 light at top-left, so **a1 is dark bottom-left** in the natural orientation) |

The last-move arrow glyph (`highlight_lastmove.svg`) points **upward** as authored. The board
rotates and stretches it from the move's origin square to its destination, painting the arrow
under the destination piece. Rasterization tests in `src/pieces.rs` pin the upward base pose
and re-verify visibility, together with the pattern/texture visibility of the board image.

## Embedding

All 35 SVGs are embedded into the GuzGan binary at compile time (`include_bytes!` from
`src/pieces.rs`) and rendered through egui_extras' SVG loader (resvg), which re-rasterizes
at display size — crisp at any window size. No runtime reads of `assets/` or `data/`.

## History

This set replaced an earlier potrace bitmap-trace pipeline (`tools/trace_assets.py`, since
deleted) that the user rejected as unfaithful to the original artwork. The user-authored
sheets in `data/` are the visual source of truth; regenerate this directory with the
command above after any `data/` change. `cargo test` guards this: the
`embedded_assets_are_fresh_crops_of_the_user_sheets` test in `src/pieces.rs` re-derives
every crop byte-for-byte from the current sheets, so a stale embed fails the build's
test run loudly instead of shipping outdated artwork.
