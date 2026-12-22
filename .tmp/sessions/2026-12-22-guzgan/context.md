# Task Context: GuzGan — Minimal Rated Chess Training App (UCI + egui)

Session ID: 2026-12-22-guzgan
Created: 2026-12-22
Status: in_progress

## Current Request

Build **GuzGan**: the simplest possible chess training application that supports UCI engines.

- Language: **Rust**. GUI: **egui** via eframe — **immediate mode GUI** (explicit user requirement).
- UI is minimal: it allows **only playing rated games against the engine**.
- Time controls supported: **exactly 3+2, 5+3, 10+5** (minutes + Fischer increment seconds).
- When selecting the time control, the user also selects a **maximum rating for the engine**.
- Engine UCI parameters are **NOT editable from the UI**. Instead a **configuration file** passes
  engine parameters to the engine via UCI `setoption` commands before each game start.
- After each rated game, calculate the new player rating **similar to lichess.org's algorithm**
  (Glicko-2 with lichess constants — reference file below).
- After each game, **auto-save the game as PGN**, one file per game.
- Application name: **GuzGan** (crate/package name lowercase: `guzgan`).

### User-approved design decisions (2026-12-22)
1. **Rating scope**: per time control — three independent Glicko-2 ratings (one each for 3+2, 5+3, 10+5).
2. **Engine strength limiting**: `UCI_LimitStrength` + `UCI_Elo` **only**. If the engine does not
   declare these options in its `uci` handshake, refuse to start the game with a clear error
   (no time-scaling fallback).
3. **Piece rendering**: **vector-drawn** (user decisions 2026-12-22): ALL visuals come from
   the USER-AUTHORED sheet SVGs in `data/` (pieces/highlights/icons/result/promotion sheets
   + board.svg), sliced into per-cell files in `assets/vector/` via pure viewBox cropping
   (tools/split_sheets.py — the earlier potrace-traced set was REJECTED by the user as
   unfaithful and is deleted). Rendering: egui_extras' SVG loader (resvg re-rasterizes at
   display size -> crisp at any window size). The board background is the user's board.svg
   image (REDESIGNED: 2048x2048 pattern + stone-texture filter, light #b5b0a1 / dark
   #837b6a, full-bleed 8x8), NOT flat painter squares.
4. **Color assignment**: **chosen per game** — setup screen offers White/Black.
5. **Data location**: **XDG config dir** — `~/.config/guzgan/` (respect `$XDG_CONFIG_HOME`,
   fall back to `$HOME/.config`; Linux is the target platform; no extra crate needed for this).
6. **New UI images** (user-authored SVG sheets, 2026-12-22): highlights (move dot, capture
   brackets, king-in-check glow, tapered last-move arrow), icons (Flip Board, Takeback,
   Resign, Offer Draw), result symbols (Checkmate Crown, Stalemate, Timeout Clock — other
   outcomes fall back to text), promotion badges (8 cells; USER-CONFIRMED order: row0=white,
   row1=black, cols Q,N,R,B).
7. **Takeback**: unlimited, on the player's turn only — undoes the player's last move AND the
   engine's reply; the rated result is whatever the game finally reaches.
8. **Offer draw**: UCI has no draw protocol, so the engine judges by its own evaluation —
   accept when |score| <= 30cp (engine bridge must parse `info score cp/mate`), otherwise
   decline with a status message.

## Context Files (Standards to Follow)

Loaded from the global context root `/home/adrian.siminciuc/.config/opencode/context/`
(there is NO local `.opencode/context/` in this workspace — verified):

- `core/standards/code-quality.md` — MANDATORY: modular/functional standards, pure functions,
  small functions (<50 lines), validate at boundaries, no god modules. Examples are JS but the
  philosophy maps directly to Rust (purity/immutability are idiomatic Rust).
- `core/standards/test-coverage.md` — AAA pattern; test business logic 100% (rating math, PGN,
  UCI parsing, clocks); don't test framework internals; independent, deterministic tests.
- `core/standards/security-patterns.md` — configuration pattern (sensible defaults, validate
  required config on startup, document all options), file-system safety, minimal pinned deps.

## Reference Files (Source Material to Look At)

The nine foundation modules are implemented (subtasks 01-09) plus the app bootstrap (10);
see ## Progress. Key project material:

- `assets/vector/` — the embedded visual set: 31 per-cell SVGs + board.svg, sliced from the
  user-authored data/*.svg via tools/split_sheets.py (pure viewBox cropping). README.md
  documents the mapping.
- `data/` — USER-AUTHORED sheet SVGs (the visual source of truth, embedded via slicing):
  `pieces.svg` (1536x512; row0=white, row1=black; cols K,Q,R,B,N,P — verified from the
  <use> placement), `highlights.svg` (1024x256: dot, capture brackets, check glow, tapered
  last-move arrow), `icons.svg` (1024x512, row 0 ONLY: flip, takeback, resign, draw),
  `result.svg` (1024x512, row 1 ONLY: mate crown, stalemate/draw scales, timeout clock),
  `promotion.svg` (1024x512; row0=white, row1=black; cols Q,N,R,B — user-confirmed AND
  verified from the <use> placement), `board.svg` (REPLACED 20:57 with a new design:
  2048x2048, full-bleed 8x8 via a 512x512 `chess-squares` pattern + feTurbulence
  stone-texture filter; light #b5b0a1 / dark #837b6a; a8 light at top-left => a1 dark at
  bottom-left in natural orientation — resvg pattern/filter support to be confirmed
  empirically by subtask 16's rasterization guard).
  The original raster PNG/JPG files are GONE — replaced by these SVGs.
- PIECES REDESIGN (2026-12-22 20:43): `data/pieces.svg` was replaced with a NEW design —
  composition now uses soft vertical gradients (grad-w/grad-b), shared geometry defs
  (geo-king..geo-pawn) and plinth bases (plinth-std/plinth-wide); the GRID IS UNCHANGED
  (1536x512, row0=white, row1=black, cols K,Q,R,B,N,P) so tools/split_sheets.py handles it
  with zero changes. NOTE: the source file's root tag has a typo'd namespace
  (xmlns="http://w3.org") — the slicer rewrites the root anyway, so embedded slices carry
  the correct namespace. `data/promotion.svg` was replaced TWICE (20:50 new design; 20:51
  adds the rounded `piece-card` rect enclosing each piece — user's fix). Final placement
  re-verified: 8 cell groups `<g transform="translate(x,y)">` each containing piece-card +
  piece; cols Q,N,R,B, row0=white, row1=black, matching the user-confirmed mapping. All six
  sheets are now design-consistent. Staging in /tmp/opencode/svg-cells re-sliced and
  re-validated against the final sheets.
- `src/` — implemented modules: main, app, board, clock, config, engine, game, pieces, pgn,
  rating; `src/bin/mock_engine.rs`; `tests/engine_mock.rs`. NOTE: pieces.rs/board.rs/app.rs/
  main.rs still reflect the SUPERSEDED raster pipeline and are being transitioned to vectors
  by the amended subtask 13 (visual transition) + subtask 11 (playing flow), with subtasks
  14 (engine eval parsing) and 15 (game takeback API) added alongside.

## External Context Fetched (read-only cache under `.tmp/external-context/`)

- `egui/versions-cargo-setup.md` — eframe/egui **0.38.1** (current stable, 2026-12-15), Cargo lines.
- `egui/eframe-app-template.md` — **App trait changed**: `fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame)`
  is REQUIRED (no more `update(ctx, frame)`); optional `fn logic(&mut self, ctx, frame)` runs before
  every `ui`, no painting; `run_native(app_name, NativeOptions, AppCreator)`.
- `egui/immediate-mode-repaint.md` — `ctx.request_repaint_after(Duration)` /
  `request_repaint_after_secs(f32)`; time source `ctx.input(|i| i.time)`; repaint loop for clocks.
- `egui/widgets-and-board.md` — Button builder (`.fill`, `.selected`, `.min_size`, `.corner_radius`),
  `egui::containers::ComboBox`, `ui.radio_value`, `ui.selectable_value` (SelectableLabel removed),
  `egui::Grid`, two official clickable-board patterns (sized buttons grid, or painter+allocate_rect).
- `egui/panels.md` — unified `egui::Panel::top/left/right/bottom` (SidePanel/TopBottomPanel gone);
  CentralPanel added last.
- `egui/background-threads-mpsc.md` — clone `egui::Context` into the engine reader thread;
  worker calls `ctx.request_repaint()` per message; UI drains `std::sync::mpsc` `try_recv()` each frame.
- `shakmaty/*.md` (version-and-features, position-core-api, uci-move-handling, san-pgn-output,
  fen-handling, board-rendering) — shakmaty **0.30.3** exact API (see Constraints below).
- `uci/protocol-summary.md` — full UCI command set GuzGan uses + game-start sequence.
- `lichess/glicko2-reference.md` — lichess Glicko-2 constants + per-game update math +
  Illinois algorithm, verified against lila source.
- Image loading decision (REVISED 2026-12-22 after the vector pivot): GuzGan now uses
  **egui_extras 0.38.1 with the `svg` feature** (resvg backend) — SVGs re-rasterize at display
  size, keeping visuals crisp at any window size. All 31 SVGs in `assets/vector/` are embedded
  via `include_bytes!` (self-contained executable per user requirement). The earlier raster
  approach (decode data/*.png via the `image` crate into textures) is SUPERSEDED and the
  `image` crate dependency is dropped. The implementing agent must verify the exact loader
  install + `Image::from_bytes`/`ImageSource` API against the vendored egui_extras 0.38.1
  sources in the local cargo registry.

## Components

Proposed module layout (single binary crate `guzgan`, Rust edition 2024):

```
guzgan/
├── Cargo.toml            # deps: eframe 0.38.1, egui_extras(svg), shakmaty 0.30.3, serde, serde_json, toml
├── README.md             # usage, config documentation, attributions
├── assets/vector/        # done — 31 traced SVGs + derivation README (embedded via include_bytes!)
├── data/                 # user-provided raster TRACE SOURCES (not used at runtime)
└── src/
    ├── main.rs           # bootstrap: load config, install SVG image loaders, run eframe
    ├── app.rs            # GuiApp: state machine (Setup / Playing / GameOver), eframe::App impl,
    │                     #   logic(): drain engine channel, tick clocks, request repaints,
    │                     #   icon row (flip/takeback/resign/draw), result screen
    ├── board.rs          # board rendering: board.svg image background (180-rotated for the
    │                     #   Black view), SVG piece images, SVG highlight overlays
    │                     #   (dot/brackets/glow/last-move arrow), click-click move entry,
    │                     #   promotion picker with promo SVGs
    ├── pieces.rs         # vector asset registry: include_bytes! the 32 SVGs (user-authored,
    │                     #   viewBox-cropped by tools/split_sheets.py), expose typed image
    │                     #   sources (pieces, highlights, icons, results, promos, board)
    ├── clock.rs          # pure chess clock: remaining time per side, increment, tick, flag detection
    ├── game.rs           # game state: shakmaty Chess + move history (SAN + UCI), outcome
    │                     #   detection (mate, stalemate, insufficient material, threefold, 50-move)
    ├── engine.rs         # UCI bridge: spawn process, handshake, parse option declarations,
    │                     #   apply config options + UCI_LimitStrength/UCI_Elo, position+go with
    │                     #   clocks, reader thread -> mpsc events, engine-side clock measurement
    ├── config.rs         # TOML config load/validate/create-default (engine_command, player_name,
    │                     #   [[engine_option]] name/value list)
    ├── rating.rs         # Glicko-2 (lichess constants) + RatingSet keyed by time control + JSON persistence
    └── pgn.rs            # PGN builder (headers + SAN movetext) + file writer into games dir
```

Suggested dependency order for TaskManager (finalize as you see fit):
1. scaffold + config.rs (foundation for everything)
2. parallel batch: rating.rs, pgn.rs, clock.rs, game.rs, engine.rs (pure/IO modules, independent)
3. pieces.rs + board.rs (needs game types + assets)
4. app.rs + main.rs wiring (needs all modules)
5. integration validation (build, tests, clippy, mock-engine end-to-end test)

## Constraints

### Versions / environment
- Rust 1.98.1 on target machine (edition 2024). eframe/egui **0.38.1**; shakmaty **0.30.3**;
  serde + serde_json + toml; **egui_extras 0.38.1 with feature `svg`** (resvg; re-rasterizes
  SVGs at display size). The `image` crate dependency is REMOVED (no raster decoding remains).
  Minimize dependencies; pin exact versions.
- Target platform: Linux (X11/Wayland). No stockfish on the dev machine — engine tests must use a
  **mock UCI engine** (small script/bin speaking the needed UCI subset).

### Assets (vector — user-authored SVG pipeline, FINAL)
- Source of truth: the USER-AUTHORED sheet SVGs in data/ (hand-authored structure:
  pieces/promotion place per-piece <defs> groups via <use>; icons/result use a ui-tile
  badge def; highlights carry a radialGradient for the check glow).
- tools/split_sheets.py slices the sheets into `assets/vector/` via PURE VIEWBOX CROPPING
  (root <svg> tag rewritten to the cell rect; all content preserved verbatim; SVG clips to
  the viewBox). Output: the same 31 registry names as before PLUS board.svg (32 files):
  - piece_{w,b}{k,q,r,b,n,p}.svg — from pieces.svg (row0=white, row1=black, cols K,Q,R,B,N,P)
  - highlight_{dot,capture,check,lastmove}.svg — dot on empty legal targets, brackets on
    captures, glow on the checked king, tapered arrow on the last move from->to
  - icon_{flip,takeback,resign,draw}.svg — side-panel buttons
  - result_{mate,stalemate,timeout}.svg — GameOver symbols (from result.svg ROW 1); other
    outcomes fall back to text
  - promo_{w,b}{q,n,r,b}.svg — promotion picker badges (cols Q,N,R,B; user-confirmed and
    verified against the sheet's own use placement)
  - board.svg — whole-board image (REDESIGNED by the user: 2048x2048, 512x512
    chess-squares pattern + feTurbulence stone texture, light #b5b0a1 / dark #837b6a,
    full-bleed 8x8) drawn as the board background INSTEAD of flat painter squares; a1 dark
    bottom-left in the natural (White) orientation; the Black view renders the same image
    180-degrees rotated (square-color parity is preserved) — verify the exact rotation
    mechanism (egui Image::rotate(pi) or uv flip) against vendored egui sources, and verify
    resvg renders the pattern+filter board via the rasterization guard.
- Embedding: include_bytes! from assets/vector — self-contained executable, no runtime reads.
- The potrace-traced set and tools/trace_assets.py are DELETED (user-rejected as unfaithful).
- The last-move arrow glyph's intrinsic direction must be RE-VERIFIED for the new
  highlight_lastmove.svg (empirical rasterization via the resvg dev-dep in a test) and the
  from->to rotation math adjusted if it differs from the old traced glyph.

### egui 0.38 API corrections (do NOT use stale tutorial APIs)
- App trait: implement `fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame)`;
  optional `fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame)` for non-painting
  work per frame (engine channel drain, clock ticking) — runs before `ui`.
- Panels: `egui::Panel::top/left/right/bottom(id)`; add CentralPanel last.
- ComboBox at `egui::containers::ComboBox`; `ui.selectable_value`/`ui.selectable_label`
  (SelectableLabel type removed); `egui::Grid` at crate root.
- Clocks: in `logic()`, tick via `ctx.input(|i| i.time)` deltas; end with
  `ctx.request_repaint_after(Duration::from_millis(100))` while a game is live.
- Engine thread: reader thread owns process stdout; sends events over `std::sync::mpsc`;
  holds a cloned `egui::Context` and calls `ctx.request_repaint()` after each send.
  Never block `ui`/`logic` on engine I/O.

### shakmaty 0.30.3 API corrections (verified via ExternalScout)
- `use shakmaty::{Chess, Position};` — `pos.legal_moves() -> MoveList`; `pos.play(m)` **consumes**
  and returns `Result<Chess, PlayError<Chess>>` (`pos.play_unchecked(m)` for &mut);
  `pos.outcome() -> Outcome` (`Known(..) | Unknown`, `.as_str()` = "1-0"/"0-1"/"1/2-1/2"/"*");
  `is_checkmate()`, `is_stalemate()`, `is_insufficient_material()`, `is_check()`.
- UCI: `shakmaty::uci::UciMove::from_ascii(b"e2e4")`; `uci.to_move(&pos)`; `UciMove::from_standard(m)`.
- SAN/PGN: `shakmaty::san::SanPlus::from_move_and_play_unchecked(&mut pos, m)` yields SAN with
  check/mate suffix and advances a clone of the position — use for movetext.
- FEN (needed only for repetition tracking, if at all): `Fen::from_position(&pos, EnPassantMode::Legal)`.
- Rendering: `pos.board().piece_at(sq)`; `Square::from_ascii(b"a5")`; `pos.turn()`.
- shakmaty is **GPL-3.0** — note in README.

### Game rules (keep minimal but correct)
- Start from startpos always; track the full UCI move list for `position startpos moves ...`.
- Clock: FIDE-style — White's clock runs from game start; after each completed move the mover's
  clock gains the increment (Fischer). Engine clock = wall time between sending `go` and receiving
  `bestmove`, plus increment after its move.
- Flag (timeout): the flagged player loses on time; **draw** if the opponent has insufficient
  mating material (K vs K, K+B vs K, K+N vs K approximation).
- Automatic draws: stalemate, insufficient material, threefold repetition (auto, like lichess),
  50-move rule (halfmove clock reaching 100).
- Buttons during play (icon row): **Resign** (loss, Termination "resignation"); **Offer Draw**
  (engine judges: accepts iff |its eval| <= 30cp, else declines with a status message; accepted
  -> 1/2-1/2, Termination "agreed"); **Takeback** (unlimited, player's turn only, undoes the
  player's move + the engine's reply — engine must be told the new position, clocks keep
  running); **Flip Board** (toggles view orientation; default = player color at bottom).
  The engine never resigns (UCI has no resign).
- Closing the app mid-game: game is aborted — saved as PGN with `Result *` +
  `Termination "abandoned"` (PLY-normal), **no rating change**.
- Promotion: when the player's pawn move is a promotion, show a small picker (Q/R/B/N).

### Rating (see `.tmp/external-context/lichess/glicko2-reference.md` — follow exactly)
- Glicko-2, lichess constants: scale 173.7178, tau 0.75, start (1500, 500, 0.09),
  RD clamp [45, 500], rating clamp [400, 4000], provisional if RD > 110.
- Each game is one rating period (per-game update; no inactivity RD inflation — documented
  simplification).
- Player rating is **per time control** (three entries keyed by TC).
- Engine rating for the calculation = selected max rating, deviation 45, volatility 0.09.
- Persist to `~/.config/guzgan/rating.json` (serde_json) after every rated game.

### Engine / strength
- App boot: spawn engine from config `engine_command`, send `uci`, parse `id name` +
  `option` declarations until `uciok` (with timeout; kill on failure). Show engine name in UI.
- Per game start: `ucinewgame`, `isready`, apply ALL config-file `[[engine_option]]` entries via
  `setoption`, then `setoption name UCI_LimitStrength value true` and
  `setoption name UCI_Elo value <N>` (N = user-selected max rating **clamped to the engine's
  declared UCI_Elo min/max**, e.g. Stockfish 1320–3190), then `isready`.
- If `UCI_LimitStrength` or `UCI_Elo` is not declared by the engine: refuse to start the game,
  show a clear error message (user decision: no fallback strength limiting).
- The max-rating selector in the UI uses the engine's declared UCI_Elo bounds (default
  1320–3190 if parsing yields nothing sensible).
- Engine move request: `position startpos moves <list>` then
  `go wtime <ms> btime <ms> winc <ms> binc <ms>` — pass the engine's own clock in the field of
  ITS color (wtime if engine is White). Take `bestmove`; ignore illegal/unexpected ones defensively.

### Config file (`~/.config/guzgan/config.toml`, auto-created with defaults on first run)
```toml
# GuzGan configuration
engine_command = "stockfish"   # engine executable path or name found on PATH
player_name = "Player"         # used in PGN headers

# Engine parameters sent via `setoption` before each game start (NOT editable from the UI)
[[engine_option]]
name = "Hash"
value = "256"

[[engine_option]]
name = "Threads"
value = "1"
```
Validate on startup (engine_command non-empty); surface errors in the GUI, never panic.

### PGN (one file per game, `~/.config/guzgan/games/`)
- Headers: Event "GuzGan rated game", Site "GuzGan", UTC Date + UTC Time (PGN format
  `YYYY.MM.DD` / `HH:MM:SS`), Round "-", White/Black (player_name / engine id name),
  Result, TimeControl ("180+2" / "300+3" / "600+5"), WhiteElo/BlackElo (rounded ints,
  player rating for the TC / selected max rating), Termination ("normal" / "time forfeit" /
  "resignation" / "abandoned"), GuzGanTC custom tag (e.g. "3+2").
- Movetext: SAN with move numbers, wrapped ~80 cols, result at end.
- Filename: `YYYY-MM-DD_HH-MM-SS.pgn` (UTC, per-game unique).

### Quality
- Follow code-quality.md: small pure functions, validate at boundaries, no god modules,
  errors as `Result`/thiserror-style enums (a hand-rolled error enum is fine; keep deps minimal).
- Tests (AAA, independent, no network): Glicko-2 math (see sanity properties in the reference
  file), PGN format, clock behavior (tick/increment/flag), UCI line parsing + option-declaration
  parsing, config load/validate, game outcome detection, mock-engine integration test.
- `cargo build`, `cargo test`, `cargo clippy` must be clean (no warnings) at handoff.

## Exit Criteria

- [ ] `cargo build` and `cargo test` pass; `cargo clippy` clean
- [ ] App launches, loads/creates `~/.config/guzgan/config.toml`, spawns + handshakes the engine
- [ ] Setup screen: time control (3+2/5+3/10+5 only), color choice, max engine rating (clamped
      to engine's UCI_Elo bounds); current per-TC ratings visible
- [ ] Playable games: click-click moves with legality + promotion picker; clocks tick with
      increment; engine moves arrive without blocking the UI
- [ ] Icon row works: Flip Board toggle; Takeback (unlimited, player turn only, undoes
      player+engine move pair); Resign; Offer Draw (engine accepts iff |eval| <= 30cp,
      otherwise declines with a status message)
- [ ] GameOver screen shows the matching result SVG (crown / stalemate / clock) with text
      fallback for other outcomes; all visuals crisp at any window size (SVG pipeline)
- [ ] Engine strength limited via UCI_LimitStrength/UCI_Elo; clear error if engine lacks them
- [ ] Game end (mate/stalemate/material/threefold/50-move/flag/resign/abort) detected correctly
- [ ] Per-TC Glicko-2 rating updated + persisted after each rated game
- [ ] Every game auto-saved as valid PGN (one file) in `~/.config/guzgan/games/`
- [ ] README: usage, config documentation, shakmaty (GPL) attribution, data/ images note

## Resume State (PAUSED 2026-12-22 ~21:55 — credit exhaustion pause)

- 15/16 subtasks COMPLETE and router-tracked. All assets final and committed: the user's
  authored sheets in data/ (incl. knight fixes, thinner arrow, redesigned flip icon),
  32 viewBox-cropped registry files in assets/vector/, board.svg background pipeline,
  freshness guard, 191 unit + 49 integration tests green at subtask-16 handoff.
- Subtask 12 (integration gate) was IN FLIGHT at pause: README.md and
  tests/e2e_mock_game.rs were already written to disk; the authorized allow(dead_code)
  removals were mid-way (clock.rs + pgn.rs done; config.rs, engine.rs, game.rs,
  rating.rs still carry the attribute or partially-removed states). A paused-checkpoint
  commit captured this partial state.
- ON RESUME: 1) run `bash ~/.config/opencode/skills/task-management/router.sh status guzgan`
  — if 12 shows completed with a delivered report, skip to 3. 2) if 12 is pending/
  in-progress without a report (the agent died), RE-LAUNCH a CoderAgent for subtask 12
  with a state-aware resume prompt (same pattern as the subtask-16 resume: verify
  existing README.md + tests/e2e_mock_game.rs against .tmp/tasks/guzgan/subtask_12.json,
  complete the allow(dead_code) cleanup with build-verified justification for any that
  must stay, run the final validation trio twice, verify every Exit Criteria checkbox,
  then router-complete guzgan 12). 3) after 12 completes: final commit + push, then the
  Stage-6 handoff summary and the .tmp/ cleanup question to the user.

## Progress

- [x] Session initialized
- [x] External context fetched + persisted (egui, shakmaty, UCI, lichess Glicko-2)
- [x] Assets resolved (FINAL): user-authored data/*.svg sheets are the visual source of
      truth; tools/split_sheets.py slices them (pure viewBox cropping) into the 31 registry
      names + board.svg; 32 slices staged and XML/viewBox-validated in
      /tmp/opencode/svg-cells pending subtask-11 handoff; potrace set + trace_assets.py
      to be deleted in subtask 16
- [ ] Tasks created (TaskManager)
- [ ] Implementation complete
- [ ] Validation complete
