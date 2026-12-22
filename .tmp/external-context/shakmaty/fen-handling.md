---
source: Official docs
library: shakmaty
package: shakmaty
topic: FEN handling (Fen, Epd, EnPassantMode, e.p. gotchas)
tech_stack: Rust desktop app with UCI engine integration
fetched: 2026-12-22T00:00:00Z
official_docs: https://docs.rs/shakmaty/0.30.3/shakmaty/fen/index.html
---

# FEN handling (shakmaty 0.30.3, module `shakmaty::fen`)

Module contents: `Fen`, `Epd`, `BoardFen`, `ParseFenError`, `LossyFenError` + `LossyFenErrorKinds`.

## Position → FEN

```rust
pub fn from_position<P: Position>(pos: &P, mode: EnPassantMode) -> Fen;
```

`Fen` implements `Display` (full FEN) and `Default` (standard starting FEN).

```rust
use shakmaty::{fen::Fen, EnPassantMode, Chess, Position};

let pos = Chess::default();
let fen = Fen::from_position(&pos, EnPassantMode::Legal);
assert_eq!(
    fen.to_string(),
    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
);
```

`Epd::from_position(&pos, EnPassantMode::Legal)` does the same without the two counter
fields (official example prints `"rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq -"`).

## FEN → Position

```rust
pub fn from_ascii(fen: &[u8]) -> Result<Fen, ParseFenError>;   // relaxed parser
// or FromStr: let fen: Fen = "...".parse()?;

pub fn into_position<P: FromSetup>(self, mode: CastlingMode) -> Result<P, PositionError<P>>;
```

Official example (verified):

```rust
use shakmaty::{fen::Fen, CastlingMode, Chess, Position};

let fen: Fen = "r1bqkbnr/ppp2Qpp/2np4/4p3/2B1P3/8/PPPP1PPP/RNB1K1NR b KQkq - 0 4".parse()?;
let pos: Chess = fen.into_position(CastlingMode::Standard)?;
assert!(pos.is_checkmate());
```

Note: `into_position` needs the target type — annotate (`let pos: Chess = ...`) or use
turbofish (`fen.into_position::<Chess>(CastlingMode::Standard)`).
`PositionError` supports selective ignoring, e.g.
`.or_else(PositionError::ignore_too_much_material)`.

## `Setup` interop

- `fen.as_setup() -> &Setup`, `fen.into_setup() -> Setup`, and `impl From<Fen> for Setup`.
- `Fen::try_from_setup(setup) -> Result<Fen, LossyFenError<Fen>>` — verifies the setup can
  be losslessly represented as FEN (>2 castling rights per side, off-backrank rights,
  pocket/promoted overflow are errors; `LossyFenError::ignore` proceeds anyway).
  The old `Fen::from_setup()` was REMOVED in 0.28.0.
- `pos.to_setup(mode: EnPassantMode) -> Setup` — position → Setup (old `into_setup()` removed).
- `Fen::empty()` — the empty position FEN `8/8/8/8/8/8/8/8 w - - 0 1`.

## En-passant field gotchas — `EnPassantMode`

```rust
pub enum EnPassantMode {
    Legal,       // only if a fully legal en passant capture exists
    PseudoLegal, // X-FEN: pawn double-pushed AND enemy pawn adjacent
    Always,      // FEN spec: whenever a pawn double-pushed
}
```

- Recommended for lossless position roundtrips and matching shakmaty's own position
  equality: **`EnPassantMode::Legal`** (shakmaty equality considers only legal e.p.).
- `Always` matches the literal FEN standard expected by many engines/GUIs (e.p. square
  after every double push, capturable or not) — e.g. after 1. e4 with no black pawn on
  rank 4: `Always` writes `e3`, `Legal` writes `-`.
- Whatever mode was used at creation is what `Fen` renders via `Display`.
- Parsing: an e.p. square is accepted as given; an inconsistent one may surface as
  `PositionError` (e.g. `PositionErrorKinds::INVALID_EP_SQUARE`) when calling
  `into_position`, and can be selectively ignored.

## Relaxed FEN parser behavior (official docs, verified)

- Supports X-FEN and Shredder-FEN castling notation; ignores repeated rights; any order;
  rights without matching rooks (treating `Q` and `K` as `A` and `H`).
- Supports `[q]` and `/q` pocket styles (Crazyhouse) and `3+3` / `+0+0` remaining checks
  (Three-Check).
- Accepts missing fields (except the board part) and fills defaults of
  `8/8/8/8/8/8/8/8 w - - 0 1`.
- Accepts multiple spaces and underscores `_` between fields; accepts fullmove `0` as `1`.
- The writer emits X-FEN style.

## Board-only FEN pieces

- `board.board_fen() -> BoardFen<'_>` — implements `Display`, e.g. `rnbqkbnr/pppppppp/...`.
- `Board::from_ascii_board_fen(b"...") -> Result<Board, ParseFenError>`; `Board` implements
  `FromStr` for just the board part.
