# GuzGan - Calibrated UCI Engine Training

GuzGan is a focused chess-training app for rated games against a UCI engine. Choose a time control, your color, and the engine’s maximum Elo, then play. Ratings are kept independently for each chess variant and speed group, and games are saved as PGN files.

## Visual preview

<img src="design/GuzGan.gif" alt="GuzGan gameplay preview" width="450" />

## Try it yourself

Play the WebAssembly build in your browser: [funZX.github.io/GuzGan](https://funzx.github.io/GuzGan/)

## Artwork

The chess-piece designs were created for GuzGan, with visual inspiration from the piece set on lichess.org; they are different artwork.

## Start a game

Choose **New Game** for a standard chess starting position or **Chess960** for a fresh randomized Chess960 starting position; either action opens the setup popup. Then choose:

- **Time control**: Blitz 3+2 or 5+3, or Rapid 10+5 or 15+10. The first number is the starting minutes per side and the second is the Fischer increment in seconds per move.
- **Color**: White or Black.
- **Maximum Elo**: the target Lichess Glicko-2 human Elo strength for the engine; it is selected here, not in the config file. At game start it is converted to FIDE Elo and sent as the engine's `UCI_Elo` within the engine's declared bounds.

When playing Black, the engine makes the opening move.

## Play

- **Move**: drag a piece to a highlighted legal square. Castling is played by dropping the king on its destination square.
- **Promotion**: choose Queen, Rook, Bishop, or Knight from the promotion popup.
- **Premove**: while the engine is thinking, queue a move by dragging a piece. Promotion premoves ask for the piece first and are checked for legality after the engine replies.
- **Cancel premove**: right-click over the board or press Escape to cancel a queued premove.
- **Flip Board**: change which color is at the bottom.
- **Take Back**: on your turn, undo your last move and the engine’s reply.
- **Offer Draw**: the engine accepts when its evaluation is within 30 centipawns of equal and no mate is forced; otherwise play continues.
- **Resign**: end the game as a loss.
- **Review**: after the result popup, use the arrow buttons or the left/right arrow keys to browse the finished game.

When the engine moves, GuzGan plays a short wooden click. Set `sound = false` in `config.toml` to turn it off.

Chess960 is enabled by default: the generated `config.toml` contains `chess960 = true`, and older configs that omit this setting also default to enabled. Set `chess960 = false` in `config.toml` to disable the Chess960 toolbar selector; standard games remain available.

The window is resizable. The square board, toolbar, and clocks scale together; soft content-fit correction may snap the window to the app layout’s aspect ratio while resizing.

## Clocks, ratings, and results

Clocks remain paused until the first move is played; after each completed move, that player receives the time-control increment and the opponent's clock starts. A flag loses unless the opponent lacks mating material, in which case the result is a draw. Stalemate, insufficient material, threefold repetition, and the fifty-move rule are also detected automatically.

GuzGan maintains exactly four independent Glicko-2 rating categories. Both Blitz controls (3+2 and 5+3) share the Blitz category for their variant; both Rapid controls (10+5 and 15+10) share the Rapid category. Standard and Chess960 ratings are separate:

| Category key | Games counted |
| --- | --- |
| `standard_blitz` | Standard chess, Blitz (3+2 or 5+3) |
| `standard_rapid` | Standard chess, Rapid (10+5 or 15+10) |
| `chess960_blitz` | Chess960, Blitz (3+2 or 5+3) |
| `chess960_rapid` | Chess960, Rapid (10+5 or 15+10) |

Every category starts at the default Glicko-2 values: rating 1500, rating deviation 500, and volatility 0.09. Only completed rated games change a rating. Games ended by resignation or timeout are rated; games abandoned by closing the app are saved without changing a rating.

Category ratings are stored in `rating_categories.json` in GuzGan's data directory. On upgrade, the old `rating.json` is retained unchanged as a backup; its values are not imported, merged, or used to initialize the new categories.

### Adaptive engine time cap

The generated `config.toml` enables `adaptive_engine_time_cap = true`; configs that omit it also default to enabled. Set it to `false` to disable the cap:

```toml
adaptive_engine_time_cap = false
```

When enabled, each engine move has a ceiling based on the time control:

| Time control | Ceiling |
| --- | ---: |
| 3+2 | 5 seconds |
| 5+3 | 8 seconds |
| 10+5 | 12 seconds |
| 15+10 | 15 seconds |

The clock budget adapts to the engine's remaining time using `(remaining time + 20 × increment) / 30`, capped by the table above. A safety reserve of up to 500 ms is kept. The resulting ceiling is then scaled linearly from 0.5× to 1.0× according to the selected, engine-clamped `UCI_Elo` normalized against the engine-declared bounds; equal bounds use 1.0×. GuzGan subtracts up to 100 ms of response headroom from the resulting `movetime`, compensating for approximate UCI/OS delivery. For small positive budgets, the margin scales down to 10% (at least 1 ms when possible); a zero budget remains zero.

Capped games remain rated when you choose rated play, but capped engine play can be weaker than the displayed `UCI_Elo` suggests. The PGN records the cap policy.

## UCI engine

Native GuzGan releases do not include an engine. On first run, the generated `config.toml` sets `engine_command` to `rodent` in the same directory as the GuzGan executable; you can change it to another executable path or a command available on your `PATH`. The engine must declare `UCI_LimitStrength` and `UCI_Elo`; otherwise rated play is refused. For each game, GuzGan sends a declared `UCI_Chess960` option first, then `UCI_Elo` and `UCI_LimitStrength`, before `ucinewgame`. Optional `[[engine_option]]` entries in the config set engine-specific options. The separate GitHub Pages build bundles the pinned Rodent IV WebAssembly engine and its data; see the web-engine and licensing notices below.

Absolute `engine_command` paths are not rebased. Relative paths resolve from the directory where you launched GuzGan; a bare name such as `stockfish` is checked there first, then on `PATH`. After resolving the executable, GuzGan starts the engine with its own executable directory as the working directory, so adjacent engine data files remain available.

### Polyglot opening book

Opening-book use is opt-in. The generated config sets `openings_book_enabled = false`; configs that omit it also default to disabled. GuzGan bundles no book. Enable it and set the exact `.bin` path with:

```toml
openings_book_enabled = true
openings_book_path = "/path/to/openings.bin"
```

The generated `openings_book_path` defaults to the running executable's absolute parent directory joined with `books/rodent.bin`. Set `openings_book_path` to override that location; an absolute override is not rebased, while a relative override resolves from the directory where you launched GuzGan. A missing, unreadable, invalid, or non-matching book does not prevent play: GuzGan falls back to asking the UCI engine to move. With a matching standard-chess position, it randomly selects among legal book moves weighted by their Polyglot weights. Chess960 lookup is unsupported, so those engine turns go to UCI instead.

When using Rodent IV's `Personality` option, it is recommended to set `openings_book_enabled = false` so GuzGan's external book does not override Rodent's personality-specific opening choices.

The selected Glicko-2 strength sets a book-depth cap using fixed Glicko-2 thresholds (derived from the canonical `1120..=3190` range), so the same selected strength gives the same cap regardless of the engine's declared `UCI_Elo` bounds:

| Glicko-2 strength | Maximum book depth |
| --- | ---: |
| Up to 1415 | 4 plies |
| 1416–1711 | 6 plies |
| 1712–2007 | 10 plies |
| 2008–2302 | 14 plies |
| 2303–2598 | 18 plies |
| 2599–2894 | 24 plies |
| 2895 and above | Unlimited |

Depth counts individual plies from the game's starting position, including moves by both sides; a cap of 4 allows book moves only from positions before the fifth ply.

### Rodent IV

Install Rodent IV from [here](https://github.com/funZX/rodent-iv.git). Each release provides Windows and Linux executables in separate archives, plus a `data.zip` containing the `books/` and `personalities/` folders. Extract the executable and data folders together so those folders remain beside the executable. Place the Rodent executable next to GuzGan so the default `engine_command` uses it, or set `engine_command` in your platform's `config.toml` to its path. Choose the desired maximum Elo in the New Game popup.

To choose a Rodent personality, add a `Personality` option to `config.toml`, for example:

```toml
[[engine_option]]
name = "Personality"
value = "Kasparov"
```

The available personality names are listed in the `basic.ini` file included with the Rodent engine release.

To enable Rodent's engine log output, add these options to `config.toml`:

```toml
[[engine_option]]
name = "LogFile"
value = "rodent.log"

[[engine_option]]
name = "Verbose"
value = "true"
```

`LogFile` sets the log file name and `Verbose = true` enables the engine's search output.

### Stockfish

Download a command-line build from the [official Stockfish download page](https://stockfishchess.org/download/) or [official GitHub releases](https://github.com/official-stockfish/Stockfish/releases/latest). Choose the build for your operating system and CPU. Set `engine_command` to `stockfish` if it is on `PATH`, or to the full executable path:

```toml
engine_command = "stockfish"
```

Current Stockfish builds provide the `UCI_LimitStrength` and bounded `UCI_Elo` options GuzGan requires for rated play.

Stockfish does not need its own opening-book support: GuzGan handles Polyglot book moves itself. Enable it in the application config:

```toml
openings_book_enabled = true
openings_book_path = "/absolute/path/to/books/rodent.bin"
```

To save Stockfish's UCI/debug output, append this engine option to `config.toml`:

```toml
[[engine_option]]
name = "Debug Log File"
value = "/tmp/stockfish.log"
```

Use an absolute, writable log path and make sure its parent directory exists. A relative path is resolved from the engine process's working directory (the engine executable's directory), not from `config.toml`; Stockfish replaces the old log contents when it opens the file. On Windows, use an absolute path such as `C:\\Users\\Alice\\AppData\\Local\\GuzGan\\stockfish.log`.

## Licensing and third-party notices

The root [`LICENSE`](LICENSE) applies to GuzGan-authored code and documentation
under MIT; it does not change the terms that apply to third-party components.
The project statically links `shakmaty` under GPL-3.0-or-later, so distributing
the combined desktop application requires GPL-compatible terms; MIT alone is
not the distribution license for that combined application. The WebAssembly
site separately includes Rodent IV engine/data from
[funZX/rodent-iv](https://github.com/funZX/rodent-iv), also GPL-3.0-or-later.
The web engine's license, corresponding-source availability, and third-party
component notices are included in the root [`LICENSE`](LICENSE), which the
published site links as `LICENSE.txt` alongside a copy of the fork's license as
`3rd Party License.txt`.

## GitHub Pages

The Pages site is built and deployed from every push to `master`. Before its
first deployment, set **Settings → Pages → Build and deployment → Source** to
**GitHub Actions**. The Trunk build uses `/GuzGan/` as its public URL so the app
and engine assets resolve under the repository's project-site path.

This is general project information, not legal advice. Consult qualified legal
counsel about obligations for a specific use or distribution.

The config file is created on first run at:

- **Linux**: `~/.config/guzgan/config.toml` (or `$XDG_CONFIG_HOME/guzgan/config.toml`).
- **Windows**: `%LOCALAPPDATA%\GuzGan\config.toml`.

Linux ratings and saved games use the XDG cache directory (`~/.cache/guzgan/`, or `$XDG_CACHE_HOME/guzgan/`): category ratings are in `rating_categories.json`, and any existing legacy `rating.json` remains untouched as a backup. On Windows, both rating files and the `games\` folder are under `%LOCALAPPDATA%\GuzGan\`; `rating_categories.json` stores current ratings, while `rating.json` is retained unchanged if present.

## Saved games

Every game is saved as a PGN in the platform’s `games` directory, named with its UTC start time. PGNs record the players, result, actual selected time control, ratings, moves, and termination reason. The PGN `TimeControl` tag uses base seconds plus increment seconds, so 3+2 is recorded as `180+2`, 5+3 as `300+3`, 10+5 as `600+5`, and 15+10 as `900+10`.
