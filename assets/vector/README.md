# Vector assets — derivation notes

All 57 `.svg` files in this directory are **derived from the user-authored sheet SVGs in
`design/`** by pure viewBox cropping:

```bash
python3 tools/split_sheets.py            # writes this directory (assets/vector)
```

## Method: viewBox cropping (no geometry rewriting)

`tools/split_sheets.py` keeps each sheet-derived crop's **entire document** — defs, gradients,
shared silhouette groups, `<use>` placements — and rewrites the root `<svg>` tag so the
`viewBox` covers exactly one 256x256 cell. Icon crops instead contain only the shared defs
and selected cell group, so sibling icons are not copied into each file. No geometry is
moved; each visible cell renders **exactly as authored**. The rewritten root carries the
correct SVG namespace, so sheets with a typo'd/missing namespace declaration still embed
cleanly. The slicer also leaves an existing icon crop byte-for-byte unchanged when that
cell's group and shared defs have not changed.

The 16 `personality_{name}.svg` crops use the 4x4 grid in
`design/personalities.svg`. The supplied `design/guzgan.svg` artwork remains in the design
source tree but is not generated, embedded, or used by the application. To regenerate only
the 16 personality assets without touching any existing crop, run:

```bash
python3 tools/split_sheets.py --personalities-only
```

The cells were verified against the sheets' own `<use>` placements and comments; the full
cell maps live in the script's docstring.

## Asset map (the embedded 57-file registry)

| Files | Source sheet | Cell map |
|---|---|---|
| `piece_{w,b}{k,q,r,b,n,p}.svg` (12) | `design/pieces.svg` (1536x512) | 6 cols x 2 rows, cell 256: cols K,Q,R,B,N,P; row 0 = white, row 1 = black |
| `highlight_{dot,capture,check,lastmove}.svg` (4) | `design/highlights.svg` (1024x256) | 4 cols: legal-move dot, capture wedges, check glow, thin upward-pointing last-move arrow |
| `icon_{flip,takeback,resign,draw}.svg` (4) | `design/icons.svg` (1024x512) | row 0: Flip Board, Takeback, Resign, Offer Draw |
| `icon_{new,prev,next,chess960}.svg` (4) | `design/icons.svg` (1024x512) | row 1 cols 0-3: New Game, Previous Move, Next Move, Chess960 |
| `personality_{amanda,ampere,cloe,deborah,defender,dynamic,grumpy,partisan,pawnsacker,balanced,pedrita,preston,simple,spitfire,strangler,swapper}.svg` (16) | `design/personalities.svg` (1024x1024) | 4 cols x 4 rows, cell 256, row-major in the listed order |
| `result_timeout_win.svg` | `design/result.svg` (1024x512) | win on time, col 0 row 0 (x=0, y=0) |
| `result_timeout.svg` | `design/result.svg` (1024x512) | timeout loss, col 1 row 0 (x=256, y=0) |
| `result_stalemate.svg` | `design/result.svg` (1024x512) | stalemate scales, col 2 row 0 (x=512, y=0) |
| `result_agreement.svg` | `design/result.svg` (1024x512) | agreement draw handshake, col 3 row 0 (x=768, y=0) |
| `result_mate.svg` | `design/result.svg` (1024x512) | win / checkmate crown, col 0 row 1 (x=0, y=256) |
| `result_mate_loss.svg` | `design/result.svg` (1024x512) | loss by checkmate, col 1 row 1 (x=256, y=256) |
| `result_resignation.svg` | `design/result.svg` (1024x512) | resignation loss, col 2 row 1 (x=512, y=256) |
| `result_other_draw.svg` | `design/result.svg` (1024x512) | other-rules draw half-and-half plaque, col 3 row 1 (x=768, y=256) |
| `promo_{w,b}{q,n,r,b}.svg` (8) | `design/promotion.svg` (1024x512) | 4 cols x 2 rows: cols Q,N,R,B (**user-confirmed order**); row 0 = white, row 1 = black — each cell is a `<g translate>` holding the rounded `piece-card` frame plus the piece |
| `board.svg` (1) | `design/board.svg` (2048x2048) | copied **verbatim** (whole-board image: 512x512 `chess-squares` pattern fill of light `#b5b0a1` / dark `#837b6a` squares + `stone-texture` feTurbulence filter; a8 light at top-left, so **a1 is dark bottom-left** in the natural orientation) |

The last-move arrow glyph (`highlight_lastmove.svg`) points **upward** as authored. The board
rotates and stretches it from the move's origin square to its destination, painting the arrow
under the destination piece. Rasterization tests in `src/design.rs` pin the upward base pose
and re-verify visibility, together with the pattern/texture visibility of the board image.

## Embedding

All 57 SVGs are embedded into the GuzGan binary at compile time (`include_bytes!` from
`src/design.rs`) and rendered through egui_extras' SVG loader (resvg), which re-rasterizes
at display size — crisp at any window size. No runtime reads of `assets/` or `design/`.

## History

This set replaced an earlier potrace bitmap-trace pipeline (`tools/trace_assets.py`, since
deleted) that the user rejected as unfaithful to the original artwork. The user-authored
sheets in `design/` are the visual source of truth; regenerate this directory with the
command above after any `design/` change. `cargo test` guards this: the
`embedded_assets_are_fresh_crops_of_the_user_sheets` test in `src/design.rs` re-derives
every crop byte-for-byte from the current sheets, so a stale embed fails the build's
test run loudly instead of shipping outdated artwork.
