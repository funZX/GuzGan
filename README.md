# GuzGan

GuzGan is a minimal chess training application: play **rated games against a UCI
engine**, nothing else. Pick a time control, your color and the engine's maximum
rating — then play. Your rating is tracked **per time control** (lichess-style
Glicko-2), and every game is auto-saved as a PGN file.

- **GUI**: Rust + [egui]/eframe, immediate mode. Linux/X11 (including WSLg) and Windows.
- **Engine**: any UCI engine whose strength can be limited (`UCI_LimitStrength` +
  `UCI_Elo`).
- **Self-contained**: every visual is embedded in the executable at compile time.

[egui]: https://github.com/emilk/egui

## Overview

GuzGan's whole surface is one chessboard and a toolbar. Start a game from the
New Game popup (3+2 / 5+3 / 10+5, engine Elo, and color via white/black king
icons); during play the toolbar offers Flip, Take Back, Resign and Offer Draw,
with a minimal clock readout. At game end, a result popup confirms the outcome.
After dismissing it, the board keeps the final position and the arrows browse
the finished game.

Games start from the standard position. The engine's UCI parameters are **not
editable from the UI** — they live in the config file (below) and are applied
via `setoption` before every game.

## Building and running

Requires Rust (edition 2024; tested with 1.98.1). On Linux, GuzGan uses X11
(eframe is compiled without the `wayland` feature) so it runs under
VcXsrv/X410/WSLg's X server without libwayland — see the `eframe` entry in
`Cargo.toml` for the exact feature list and rationale. Native Windows builds are
also supported. GuzGan does not bundle a UCI engine — configure an installed
engine or use the mock engine below for testing.

```bash
cargo build --release
# pick/adjust the config first (see below), then:
cargo run --release
```

### Releases

Tagged releases are built for Windows and Linux and published on GitHub Releases
as portable archives: a Windows `.zip` and a Linux `.tar.gz`. Each archive
contains the platform executable (`guzgan.exe` or `guzgan`), `README.md`,
`LICENSE` (MIT), and `LICENSE-DejaVu.txt`; no installer or UCI engine is
included. The executable embeds the DejaVu Sans Bold clock font, and the
accompanying notice is required for its distribution.

Release tags use strict `vMAJOR.MINOR.PATCH` form and must match the package
version in `Cargo.toml` exactly. The current version is `1.0.0`, so the matching
release tag is `v1.0.0`. Bump the Cargo package version before tagging a later
release.

Release CI is headless: it builds, tests, and lints on Windows and Linux, but
does not launch the GUI. GUI smoke testing was intentionally omitted for this
task; this describes the release pipeline, not a permanent limit on interactive
testing.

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

On the first run GuzGan creates `config.toml` at the platform-specific location
documented below with defaults, then spawns and handshakes the configured engine
*before* the window opens. If anything in that boot sequence fails (bad config,
engine not found, engine that never answers `uci`), the window opens on a simple
error screen explaining what to fix — GuzGan never panics its way out of a
startup problem.

## Configuration

On Linux, the config lives at `~/.config/guzgan/config.toml` (or under
`$XDG_CONFIG_HOME` when set) and is auto-created with defaults on the first run.
On Windows, it is `%LOCALAPPDATA%\GuzGan\config.toml`, also created on first
run. Replace the example `engine_command` with the executable you installed:

```toml
# GuzGan configuration
engine_command = "your-uci-engine" # installed engine path or name found on PATH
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
| `engine_command` | **Required.** Engine executable — a path or a bare name resolved via `$PATH`. Arguments may be included (e.g. `"myengine --flag"`). A leading `~`/`~/` (in the program and in arguments) is expanded to `$HOME` at startup — the kernel never expands `~`, so the app does it for hand-edited configs. An empty value is rejected at startup. |
| `player_name` | Optional (default `"Player"`). Used in the PGN headers. |
| `[[engine_option]]` | Optional list of `name`/`value` pairs, sent as `setoption name <name> value <value>` before every game. Values are deliberately strings — their meaning is engine-specific. A leading `~/` in a value is likewise expanded to `$HOME` (useful for engines taking file paths, e.g. personality books). |

### File locations

| Linux path | Contents |
|---|---|
| `~/.config/guzgan/config.toml` | the configuration |
| `~/.cache/guzgan/rating.json` | your three per-time-control ratings |
| `~/.cache/guzgan/games/` | one PGN file per game (rated or abandoned) |

On Windows, all three locations are under `%LOCALAPPDATA%\GuzGan\`:
`config.toml`, `rating.json`, and `games\`. Linux paths remain unchanged.

On Linux, regenerated data (ratings, saved games) lives under the XDG cache root —
`$XDG_CACHE_HOME` when set, otherwise `~/.cache` — while configuration
stays under the config root (`$XDG_CONFIG_HOME`, otherwise `~/.config`).

GuzGan follows the XDG base-directory spec: set `$XDG_CONFIG_HOME` to relocate
the whole directory (an empty value counts as unset; `$HOME/.config` is the
fallback).

### Engine requirements

GuzGan does not bundle an engine. Install a UCI engine separately on each
platform, then set `engine_command` in `config.toml` to its executable. For
example, install a compatible UCI engine using your Linux distribution's
package manager and set `engine_command` to its executable name on `PATH`. On
Windows, download a Windows UCI engine build and use its full path, for example
`engine_command = "C:/Engines/YourEngine/engine.exe"` (forward slashes work in
TOML). Keep the engine available at that path when launching GuzGan.

Strength limiting is **mandatory**: GuzGan only plays limited-strength games via
`UCI_LimitStrength` + `UCI_Elo`. If the engine's `uci` handshake does not
declare both options, starting a game is **refused** with a clear error — there
is no fallback (no time scaling, no hidden defaults). The max-rating selector
follows the engine's declared `UCI_Elo` bounds; if the handshake yields nothing
usable it falls back to the default range (1320–3190). Your selection is always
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

Each control keeps an **independent** Glicko-2 rating, lichess-style; ratings
are not shown in the GUI but are loaded from `rating.json` and written into
each PGN's Elo headers:

- Start: rating **1500**, rating deviation (RD) **500**, volatility **0.09**.
- Lichess constants: scale 173.7178, tau 0.75, RD clamped to **[45, 500]**,
  rating clamped to **[400, 4000]**.
- **Provisional while RD > 110**: early results move a provisional rating a
  lot; once enough games have settled the
  uncertainty, results move it a little.
- Each rated game is one rating period against the engine's **selected max
  rating** (deviation 45, volatility 0.09). A documented simplification: only
  played games move the rating — there is no inactivity RD inflation.
- The rating file is rewritten after **every** rated game, keyed by the control
  (`"180+2"`, `"300+3"`, `"600+5"`). Abandoned games never touch it.

## Playing

- **Moves** use left-button drag-and-drop: press and hold one of your pieces
  (legal targets light up — a dot on empty squares, corner wedges on captures),
  drag it to the target, then release. Illegal targets and releases outside the
  board return the piece to its original square. The cursor changes to a hand
  over a piece you can move. Castling is dropped on the king's landing square.
- **Promotion**: a pawn move to the last rank opens a small badge picker
  (Q / N / R / B) instead of moving; the picked badge completes the move.
- **Toolbar**:
  - **New Game** — opens the setup popup; after a finished game it starts a
    fresh game from the standard position.
  - **Flip Board** — toggles the view. The default puts your color at the
    bottom; flipping is pure view state.
  - **Take back** — unlimited, offered only on your turn; one press undoes your
    last move **and** the engine's reply, and the engine is told the shortened
    position. The clocks keep running.
  - **Resign** — you lose by resignation (PGN `Termination "resignation"`).
  - **Offer Draw** — UCI has no draw protocol, so the engine judges by its own
    evaluation: it **accepts iff its eval is within ±30 centipawns and no mate
    is forced** (draw, PGN `Termination "agreed"`); otherwise it declines and
    play continues.
  - **Review arrows** — after the result popup is dismissed, the left/right
    arrows browse the game from its final position.
- **Automatic draws**: stalemate, insufficient material, threefold repetition
  (auto, like lichess) and the fifty-move rule are detected and end the game.
- **Abort-on-close**: closing the app mid-game aborts the game — it is saved as
  PGN with `Result *` and `Termination "abandoned"`, and **no rating changes**.

### The board and result popup

The board background is the user-authored `board.svg` image (light `#b5b0a1` /
dark `#837b6a` squares with a stone texture), rendered full-bleed; the Black
view shows the same image rotated 180°. Pieces, highlights (selection dots,
capture wedges, a glow on the checked king, a stretched last-move arrow from
origin to destination), toolbar icons and result symbols are all SVGs too — 35
files embedded into the executable
at compile time and re-rasterized at display size, so everything stays crisp at
any window size. The result popup shows the matching symbol for checkmate
(crown), stalemate (scales) and timeout (clock); other outcomes (resignation,
material, repetition, 50-move, agreed, abandoned) fall back to a text headline.

### Saved games

Every game — rated or abandoned — is auto-saved as **one PGN file** in
the platform's games directory (Linux: `~/.cache/guzgan/games/` or
`$XDG_CACHE_HOME/guzgan/games/`; Windows:
`%LOCALAPPDATA%\GuzGan\games\`), named by its UTC start stamp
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
an external UCI engine or any network**. Point the config at it to try GuzGan
end to end:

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

The mock declares `UCI_Elo` bounds 1320–3190, matching the default fallback
range used when an engine declares no usable bounds.

## Testing

```bash
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
```

All three are kept clean. The suite is fully hermetic: no network, no GUI, and
no external UCI engine — engine tests drive the mock binary.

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

### DejaVu Sans Bold — clock digits

The clock readouts use the embedded `assets/fonts/DejaVuSans-Bold.ttf` face
because egui's `RichText::strong()` changes emphasis color, not font weight.
The font is distributed under the DejaVu/Bitstream Vera permissive font
license; the full required notices are in `assets/fonts/LICENSE-DejaVu.txt`.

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

Original GuzGan-authored code is licensed under the MIT License in `LICENSE`.
This license does not replace or relicense third-party dependencies.

Chess rules, move generation, SAN/PGN serialization and FEN handling come from
[shakmaty] 0.30.3, licensed **GPL-3.0-or-later**. GuzGan links shakmaty
statically, which makes the combined program a derivative work: **distributing
GuzGan requires distributing it (and its source) under GPL-3.0-compatible
terms** — proprietary/closed-source redistribution of GuzGan is not permitted.
The other dependencies (eframe/egui/egui_extras, serde, serde_json, toml, resvg
as a dev-dependency) do not add copyleft obligations.

[shakmaty]: https://github.com/niklasf/shakmaty
