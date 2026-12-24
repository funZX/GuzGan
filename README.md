# GuzGan

GuzGan is a focused chess-training app for rated games against a UCI engine. Choose a time control, your color, and the engine’s maximum Elo, then play. Each time control has its own rating, and games are saved as PGN files.

## Visual preview

<img src="design/GuzGan.gif" alt="GuzGan gameplay preview" width="450" />

## Artwork

The chess-piece designs were created for GuzGan, with visual inspiration from the piece set on lichess.org; they are different artwork.

## Start a game

Open **New Game** and choose:

- **Time control**: 3+2, 5+3, or 10+5.
- **Color**: White or Black.
- **Maximum Elo**: the target rating for the engine; it is selected here, not in the config file.

The board starts from the standard chess position. When playing Black, the engine makes the opening move.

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

The window is resizable. The square board, toolbar, and clocks scale together; soft content-fit correction may snap the window to the app layout’s aspect ratio while resizing.

## Clocks, ratings, and results

White’s clock starts when the game begins. After each completed move, that player receives the time-control increment. A flag loses unless the opponent lacks mating material, in which case the result is a draw. Stalemate, insufficient material, threefold repetition, and the fifty-move rule are also detected automatically.

GuzGan maintains a separate Glicko-2 rating for each time control, starting at 1500. Only completed rated games change ratings. Games ended by resignation or timeout are rated; games abandoned by closing the app are saved without changing the rating.

## UCI engine

GuzGan does not include an engine. On first run, the generated `config.toml` sets `engine_command` to `rodent` in the same directory as the GuzGan executable; you can change it to another executable path or a command available on your `PATH`. The engine must declare `UCI_LimitStrength` and `UCI_Elo`; otherwise rated play is refused. Optional `[[engine_option]]` entries in the config set engine-specific options.

### Rodent IV

Install Rodent IV from [here](https://github.com/funZX/rodent-iv.git). Each release provides Windows and Linux executables in separate archives, plus a `data.zip` containing the `books/` and `personalities/` folders. Extract the executable and data folders together so those folders remain beside the executable. Place the Rodent executable next to GuzGan so the default `engine_command` uses it, or set `engine_command` in your platform's `config.toml` to its path. Choose the desired maximum Elo in the New Game popup.

To choose a Rodent personality, add a `Personality` option to `config.toml`, for example:

```toml
[[engine_option]]
name = "Personality"
value = "Kasparov"
```

The available personality names are listed in the `basic.ini` file included with the Rodent engine release.

Alternatively, set the `PersonalitySet` option to pick a random personality from a defined set:

```toml
[[engine_option]]
name = "PersonalitySet"
value = "distinct"
```

The available sets are defined in `basic.ini`.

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

The config file is created on first run at:

- **Linux**: `~/.config/guzgan/config.toml` (or `$XDG_CONFIG_HOME/guzgan/config.toml`).
- **Windows**: `%LOCALAPPDATA%\GuzGan\config.toml`.

Linux ratings and saved games use the XDG cache directory (`~/.cache/guzgan/`, or `$XDG_CACHE_HOME/guzgan/`). On Windows, `rating.json` and the `games\` folder are also under `%LOCALAPPDATA%\GuzGan\`.

## Saved games

Every game is saved as a PGN in the platform’s `games` directory, named with its UTC start time. PGNs record the players, result, time control, ratings, moves, and termination reason.
