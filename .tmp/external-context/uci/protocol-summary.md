---
source: "Description of the Universal Chess Interface (UCI), April 2006 (Shredderchess)"
fetched: 2026-12-22 via full-spec mirror (gist DOBRO/UCI-Protocol-Specification.txt, verified against official-stockfish wiki)
library: UCI
topic: GUI-side implementation notes for GuzGan
official_docs: https://official-stockfish.github.io/docs/stockfish-wiki/UCI-Protocol-and-Stockfish-Commands.html
---

# UCI protocol — what GuzGan needs

## Communication rules
- Text lines over the engine process's stdin/stdout, each ending `\n`.
- Arbitrary whitespace between tokens; unknown commands must be ignored by both sides.
- The engine is always in **forced mode**: it never starts calculating without receiving `go`.
- Every `go` must be answered with exactly one `bestmove`.

## GUI -> engine (commands GuzGan sends)

| Command | When / notes |
|---|---|
| `uci` | Once after engine boot. Engine replies `id name ...`, `id author ...`, `option ...` lines, then `uciok`. Kill the engine if no `uciok` within a timeout. |
| `isready` | Sync after slow commands (setoption, ucinewgame). Engine must reply `readyok`. Can be sent anytime, even while calculating. |
| `setoption name <id> [value <x>]` | Case-insensitive name; `button` type options take no value; only send while engine is waiting. |
| `ucinewgame` | Before the first `position` of each new game. Follow with `isready`. |
| `position startpos moves e2e4 e7e5 ...` | Long algebraic move format: `e2e4`, castling `e1g1`, promotion `e7e8q`, null move `0000`. |
| `go wtime <ms> btime <ms> winc <ms> binc <ms>` | Engine manages its own time from the `wtime/btime` (its own clock first in the pair depending on engine color). Sudden death (no `movestogo`). GuzGan also measures the engine's clock itself (wall time between `go` and `bestmove`). |
| `stop` | Stop ASAP; engine still answers with `bestmove`. |
| `quit` | Exit ASAP. GuzGan also kills the process as fallback. |

## Engine -> GUI (what GuzGan parses)
- `id name <x>` — engine name (used in PGN headers).
- `option name <id> type <check|spin|combo|button|string> default <d> [min <x>] [max <y>] [var <v>...]` — declared options. GuzGan detects:
  - `UCI_LimitStrength` (type check) — required
  - `UCI_Elo` (type spin, with min/max; Stockfish declares `min 1320 max 3190`) — required
  If either is missing, GuzGan refuses to start the game with a clear error (user decision: UCI_Elo only).
- `uciok` — handshake done.
- `readyok` — sync done.
- `bestmove <move> [ponder <move2>]` — the engine's chosen move (long algebraic). Exactly once per `go`.
- `info ...` — optional. GuzGan may parse `depth`, `score cp <x>` / `score mate <n>`, `nps`, `pv` for a small status line; safe to ignore.
- `registration` / `copyprotection` — ignore.

## GuzGan game-start sequence
1. (app boot) spawn engine process -> send `uci` -> collect id + option lines until `uciok`.
2. (per game) `ucinewgame` -> `isready` -> apply every option from the config file via `setoption` ->
   `setoption name UCI_LimitStrength value true` -> `setoption name UCI_Elo value <max_rating>` (clamped to the engine's declared min/max) -> `isready`.
3. (when it's the engine's turn) `position startpos moves <all uci moves so far>` ->
   `go wtime <ms> btime <ms> winc <ms> binc <ms>` (times ordered by color: engine's own clock must be passed in the field matching its color).
4. Read `bestmove` on the reader thread, apply to game state, add increment to the engine's clock.
