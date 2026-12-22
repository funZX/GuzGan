# GuzGan

GuzGan is a minimal chess training application: play **rated games against a UCI
engine**, nothing else. Pick a time control, your color and the engine's maximum
rating — then play. Your rating is tracked **per time control** (lichess-style
Glicko-2), and every game is auto-saved as a PGN file.

- **GUI**: Rust + [egui]/eframe, immediate mode. Linux (X11/Wayland).
- **Engine**: any UCI engine whose strength can be limited (`UCI_LimitStrength` +
  `UCI_Elo`) — e.g. Stockfish.
- **Self-contained**: every visual is embedded in the executable at compile time.

[egui]: https://github.com/emilk/egui

## Overview

GuzGan's whole surface is:

1. **Setup screen** — choose the time control (exactly 3+2, 5+3 or 10+5), your
   color (White/Black) and the engine's maximum rating. Your three current
   ratings are shown next to the form.
2. **Playing screen** — the board, both clocks, and the icon row
   (Flip Board / Take back / Resign / Offer Draw).
3. **Game over screen** — the result symbol, the outcome and your rating change.

Games start from the standard position. The engine's UCI parameters are **not
editable from the UI** — they live in the config file (below) and are applied
via `setoption` before every game.

## Building and running

Requires Rust (edition 2024; tested with 1.98.1) and Linux with X11. The build is
**X11-only** (eframe compiled without the `wayland` feature) so it runs under
VcXsrv/X410/WSLg's X server without libwayland — see the `eframe` entry in
`Cargo.toml` for the exact feature list and rationale. There is no engine
bundled — point the config at one (Stockfish or the mock engine below).

```bash
cargo build --release
# pick/adjust the config first (see below), then:
cargo run --release
```

**WSL2 + VcXsrv note**: winit's X11 backend dlopen's a few client libraries at
runtime. If your distro lacks them you'll see
`XNotSupported(LibraryOpenError ... libXcursor.so.1 ...)`. On a Gentoo WSL2
image, install them once:

```bash
sudo emerge -av x11-libs/libxcursor x11-libs/libXi x11-libs/libXinerama x11-libs/libxkbcommon
```

and make sure `DISPLAY` points at your VcXsrv instance (e.g.
`export DISPLAY=$(grep nameserver /etc/resolv.conf | cut -d' ' -f2):0`,
with "Disable access control" enabled in VcXsrv).

On the first run GuzGan creates `~/.config/guzgan/config.toml` with documented
defaults, then spawns and handshakes the configured engine *before* the window
opens. If anything in that boot sequence fails (bad config, engine not found,
engine that never answers `uci`), the window opens on a simple error screen
explaining what to fix — GuzGan never panics its way out of a startup problem.

## Configuration

The config lives at `~/.config/guzgan/config.toml` and is auto-created with
defaults on the first run:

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

| Option | Meaning |
|---|---|
| `engine_command` | **Required.** Engine executable — a path or a bare name resolved via `$PATH`. Arguments may be included (e.g. `"myengine --flag"`). An empty value is rejected at startup. |
| `player_name` | Optional (default `"Player"`). Used in the PGN headers. |
| `[[engine_option]]` | Optional list of `name`/`value` pairs, sent as `setoption name <name> value <value>` before every game. Values are deliberately strings — their meaning is engine-specific. |

### File locations

| Path | Contents |
|---|---|
| `~/.config/guzgan/config.toml` | the configuration |
| `~/.config/guzgan/rating.json` | your three per-time-control ratings |
| `~/.config/guzgan/games/` | one PGN file per game (rated or abandoned) |

GuzGan follows the XDG base-directory spec: set `$XDG_CONFIG_HOME` to relocate
the whole directory (an empty value counts as unset; `$HOME/.config` is the
fallback).

### Engine requirements

Strength limiting is **mandatory**: GuzGan only plays limited-strength games via
`UCI_LimitStrength` + `UCI_Elo`. If the engine's `uci` handshake does not
declare both options, starting a game is **refused** with a clear error — there
is no fallback (no time scaling, no hidden defaults). The max-rating selector
follows the engine's declared `UCI_Elo` bounds; if the handshake yields nothing
usable it falls back to Stockfish's shape (1320–3190). Your selection is always
clamped into those bounds.

## Time controls and ratings

Exactly three time controls — FIDE timing with a Fischer increment:

| Label | Base | Increment | PGN `TimeControl` |
|---|---|---|---|
| 3+2 | 3 min | 2 s | `180+2` |
| 5+3 | 5 min | 3 s | `300+3` |
| 10+5 | 10 min | 5 s | `600+5` |

White's clock runs from game start; after each completed move the mover's clock
gains the increment. A flag ends the game: the flagged player loses on time —
or the game is drawn if the opponent has insufficient mating material.

### The rating (one per time control)

Each control keeps an **independent** Glicko-2 rating, lichess-style:

- Start: rating **1500**, rating deviation (RD) **500**, volatility **0.09**.
- Lichess constants: scale 173.7178, tau 0.75, RD clamped to **[45, 500]**,
  rating clamped to **[400, 4000]**.
- **Provisional while RD > 110** (shown with a `?` in the UI): early results
  move a provisional rating a lot; once enough games have settled the
  uncertainty, results move it a little.
- Each rated game is one rating period against the engine's **selected max
  rating** (deviation 45, volatility 0.09). A documented simplification: only
  played games move the rating — there is no inactivity RD inflation.
- The rating file is rewritten after **every** rated game, keyed by the control
  (`"180+2"`, `"300+3"`, `"600+5"`). Abandoned games never touch it.

## Playing

- **Moves** are click-click: click one of your pieces (its legal targets light
  up — a dot on empty squares, brackets on captures), then click a target.
  Clicking another own piece reselects; an illegal square clears the selection.
  Castling is played by clicking the king, then its landing square.
- **Promotion**: a pawn move to the last rank opens a small badge picker
  (Q / N / R / B) instead of moving; the picked badge completes the move.
- **Icon row**:
  - **Flip Board** — toggles the view. The default puts your color at the
    bottom; flipping is pure view state.
  - **Take back** — unlimited, offered only on your turn; one press undoes your
    last move **and** the engine's reply, and the engine is told the shortened
    position. The clocks keep running.
  - **Resign** — you lose by resignation (PGN `Termination "resignation"`).
  - **Offer Draw** — UCI has no draw protocol, so the engine judges by its own
    evaluation: it **accepts iff its eval is within ±30 centipawns and no mate
    is forced** (draw, PGN `Termination "agreed"`); otherwise it declines with
    a status message and play continues.
- **Automatic draws**: stalemate, insufficient material, threefold repetition
  (auto, like lichess) and the fifty-move rule are detected and end the game.
- **Abort-on-close**: closing the app mid-game aborts the game — it is saved as
  PGN with `Result *` and `Termination "abandoned"`, and **no rating changes**.

### The board and the result screen

The board background is the user-authored `board.svg` image (light `#b5b0a1` /
dark `#837b6a` squares with a stone texture), rendered full-bleed; the Black
view shows the same image rotated 180°. Pieces, highlights (selection dots,
capture brackets, a glow on the checked king, a last-move arrow), the four icons
and the result symbols are all SVGs too — 32 files embedded into the executable
at compile time and re-rasterized at display size, so everything stays crisp at
any window size. The game-over screen shows the matching symbol for checkmate
(crown), stalemate (scales) and timeout (clock); other outcomes (resignation,
material, repetition, 50-move, agreed, abandoned) fall back to a text headline,
with your rating before/after and the change.

### Saved games

Every game — rated or abandoned — is auto-saved as **one PGN file** in
`~/.config/guzgan/games/`, named by its UTC start stamp
(`YYYY-MM-DD_HH-MM-SS.pgn`; same-second saves grow a `-2`, `-3`, … suffix).
Headers include `Event "GuzGan rated game"`, UTC `Date`/`Time`, your name and
the engine's id, `Result`, `TimeControl`, `WhiteElo`/`BlackElo` (your pre-game
rating for the control / the engine's selected max rating), `Termination`
(`normal` / `time forfeit` / `resignation` / `agreed` / `abandoned`) and the
custom `GuzGanTC` tag (`3+2` / `5+3` / `10+5`). The movetext is SAN with move
numbers, wrapped at 80 columns.

## The mock engine (engineless testing)

`src/bin/mock_engine.rs` builds a tiny UCI engine that speaks exactly the
subset GuzGan uses, so the app and its whole test suite run **without
stockfish or any network**. Point the config at it to try GuzGan end to end:

```toml
engine_command = "target/debug/mock_engine"
# or with flags, for example a scripted opening:
# engine_command = "target/debug/mock_engine --moves e2e4,e7e5,g1f3,b8c6 --score-cp 12"
```

| Flag | Effect |
|---|---|
| `--moves a,b,c` | scripted bestmoves in order (default: a small opening sequence); `ucinewgame` restarts the script |
| `--no-limit-strength` | omits the `UCI_LimitStrength`/`UCI_Elo` declarations — GuzGan refuses to start games, which exercises the error path |
| `--score-cp N` | emits `info … score cp N` before every reply (the eval GuzGan's draw-offer rule judges) |
| `--score-mate M` | same, as a mate score (never accepted as a draw) |
| `--log FILE` | records every received line, for the wire-level tests |

The mock declares `UCI_Elo` bounds 1320–3190, so the rating slider behaves like
against Stockfish.

## Testing

```bash
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
```

All three are kept clean. The suite is fully hermetic: no network, no GUI, no
stockfish — engine tests drive the mock binary.

- **Unit tests** — in-file per module: Glicko-2 math (reference sanity
  properties), PGN format, clock behavior, UCI line + option parsing, config
  load/validation, outcome detection, board geometry/click transitions, the
  SVG registry (byte-exact freshness against `data/`, headless rasterization of
  all 32 assets) and the headless session flow.
- **`tests/engine_mock.rs`** — the real `UciEngine` bridge against the real
  mock process: handshake, the exact game-start wire sequence with the Elo
  clamped, scripted bestmoves, score events, the strength refusal.
- **`tests/e2e_mock_game.rs`** — the complete non-GUI pipeline against a
  seeded temp config: boot load → engine spawn + handshake → strength-limited
  game start (wire-verified `UCI_Elo` clamp) → scripted fool's mate through the
  session's own turn loop → per-time-control rating updated and persisted →
  the auto-saved PGN; plus the refusal case with its no-side-effects contract.

(The package is a binary-only crate, so the integration tests compile the
modules under test straight into the test binary by path — the in-file unit
tests therefore also run inside those binaries; everything is deterministic
and hermetic, so they simply run twice.)

## Assets and attributions

### `data/` — user-provided artwork (the visual source of truth)

All visuals were **authored by the project's user** as sheet SVGs in `data/`:
`pieces.svg`, `highlights.svg`, `icons.svg`, `result.svg`, `promotion.svg`
and `board.svg`. They are the user's own drawings, provided for this project —
not third-party art.

`tools/split_sheets.py` slices those sheets into the 32 per-cell files of
`assets/vector/` by **pure viewBox cropping** (the root `<svg>` tag is rewritten
to the cell's rect; the whole document travels with every slice, so gradients,
filters and shared geometry survive verbatim):

- `piece_{w,b}{k,q,r,b,n,p}.svg` — 12 pieces
- `highlight_{dot,capture,check,lastmove}.svg` — board overlays
- `icon_{flip,takeback,resign,draw}.svg` — the icon row
- `result_{mate,stalemate,timeout}.svg` — the result symbols
- `promo_{w,b}{q,n,r,b}.svg` — the promotion badges
- `board.svg` — the whole-board background (copied verbatim)

The 32 files are embedded via `include_bytes!` — the executable never reads
`assets/` or `data/` at runtime.

**Freshness guard**: the `embedded_assets_are_fresh_crops_of_the_user_sheets`
test re-derives every crop byte-for-byte from the current `data/` sheets. The
workflow after editing a sheet is therefore:

```bash
python3 tools/split_sheets.py   # re-slice, or the test names the stale file
cargo test
```

A rasterization guard additionally renders all 32 embedded SVGs headlessly
(through the same resvg the GUI loader uses) with visible-pixel floors matching
the artwork, so a broken, clipped or blank asset fails the build instead of
shipping an invisible board.

### shakmaty — GPL-3.0

Chess rules, move generation, SAN/PGN serialization and FEN handling come from
[shakmaty] 0.30.3, licensed **GPL-3.0-or-later**. GuzGan links shakmaty
statically, which makes the combined program a derivative work: **distributing
GuzGan requires distributing it (and its source) under GPL-3.0-compatible
terms** — proprietary/closed-source redistribution of GuzGan is not permitted.
The other dependencies (eframe/egui/egui_extras, serde, serde_json, toml, resvg
as a dev-dependency) do not add copyleft obligations.

[shakmaty]: https://github.com/niklasf/shakmaty
