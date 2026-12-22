---
source: Official docs
library: shakmaty
package: shakmaty
topic: SAN handling for PGN output (San, SanPlus, Suffix)
tech_stack: Rust desktop app writing PGN files
fetched: 2026-12-22T00:00:00Z
official_docs: https://docs.rs/shakmaty/0.30.3/shakmaty/san/index.html
---

# SAN handling for PGN output (shakmaty 0.30.3, module `shakmaty::san`)

Module contents: `San` (enum), `SanPlus` (struct), `Suffix` (enum), `SanError` (enum),
`ParseSanError` (struct). **There is NO `SanAndMaybe` type in 0.30.3.**

## `San` — a move in Standard Algebraic Notation

```rust
pub enum San {
    Normal {
        role: Role,
        file: Option<File>,   // disambiguation file
        rank: Option<Rank>,   // disambiguation rank
        capture: bool,
        to: Square,
        promotion: Option<Role>,
    },
    Castle(CastlingSide),          // O-O / O-O-O
    Put { role: Role, to: Square }, // Crazyhouse drop
    Null,                           // Z0 accepted since 0.30.0
}
```

### Move → SAN (for PGN writing)

```rust
pub fn from_move<P: Position>(pos: &P, m: Move) -> San;   // pos BY REFERENCE
```

Minimal disambiguation is applied automatically. Stringify with `Display`
(`san.to_string()`).

### SAN → legal Move (parsing)

```rust
pub fn from_ascii(ascii: &[u8]) -> Result<San, ParseSanError>;            // ignores +/# suffix
pub fn from_ascii_prefix(ascii: &[u8]) -> Result<(San, usize), ParseSanError>; // eager, no backtracking
pub fn to_move<P: Position>(self, pos: &P) -> Result<Move, SanError>;     // SanError = IllegalSan | AmbiguousSan
```

`San` also implements `FromStr` (`Err = ParseSanError`) and `Display`.
Legality/matching helpers: `san.matches(m: Move) -> bool` (can match in any position),
`san.find_move(&MoveList) -> Result<&Move, SanError>`, `San::disambiguate(m: Move, moves: &MoveList) -> San`.

Module doc example (verified):

```rust
use shakmaty::{Chess, Position, san::San};

let san: San = "Nf3".parse()?;
assert_eq!(san.to_string(), "Nf3");

let m = san.to_move(&pos)?;
// m == Move::Normal { role: Role::Knight, from: Square::G1, capture: None,
//                      to: Square::F3, promotion: None }

assert_eq!(San::from_move(&pos, m).to_string(), "Nf3");
```

## `SanPlus` — SAN plus check/checkmate suffix (use this for PGN movetext)

```rust
pub struct SanPlus {
    pub san: San,
    pub suffix: Option<Suffix>,
}
```

```rust
pub fn from_ascii(ascii: &[u8]) -> Result<SanPlus, ParseSanError>;
pub fn from_ascii_prefix(ascii: &[u8]) -> Result<(SanPlus, usize), ParseSanError>;
pub fn from_move<P: Position>(pos: P, m: Move) -> SanPlus;              // NOTE: pos taken BY VALUE
pub fn from_move_and_play_unchecked<P: Position>(pos: &mut P, m: Move) -> SanPlus; // also plays the move
```

`SanPlus` implements `Display` → e.g. "Nf3+", "Qh5#" — and `FromStr`.
`SanPlus::from_move()` no longer requires the move to be legal (since 0.14.0), but the
caller must still guarantee legality for `from_move_and_play_unchecked` (panics/corruption otherwise).

## `Suffix`

```rust
pub enum Suffix { Check, Checkmate }

pub fn from_position<P: Position>(pos: &P) -> Option<Suffix>;  // call on the position AFTER the move
pub fn char(self) -> char;        // '+' / '#'
pub fn from_char(ch: char) -> Option<Suffix>;
```

## SAN format details relevant to PGN

- Castling: `O-O` / `O-O-O` (letter O).
- En passant: encoded as a normal pawn capture (`exd6`); the `capture` flag is set and
  `Move::EnPassant` results when parsed in a position where e.p. applies — no special SAN spelling.
- Promotion: `promotion: Option<Role>` renders as `e8=Q` (uppercase piece letter after `=`).
- Pawn moves carry no role letter; `x` for captures; `file`/`rank` fields produce
  disambiguation like `Nbd7` or `R1e2` only when required.
- Performance (0.30.2): `SanPlus::from_move()` ~3x faster; SAN parsing ~1.5x faster.

## Complete PGN movetext loop (UCI moves in, SAN movetext out)

```rust
use shakmaty::{Chess, Color, Position};
use shakmaty::uci::UciMove;
use shakmaty::san::SanPlus;

let mut pos = Chess::default();
let mut movetext = String::new();

for uci_str in engine_move_list {
    let m = UciMove::from_ascii(uci_str.as_bytes())  // ParseUciMoveError on bad syntax
        .expect("bad uci")
        .to_move(&pos)                               // IllegalUciMoveError on illegal move
        .expect("illegal uci");

    let is_white = pos.turn() == Color::White;
    let move_number = pos.fullmoves().get();         // number BEFORE the move is played

    // Produces SAN with '+'/'#' and advances pos in one call:
    let san_plus = SanPlus::from_move_and_play_unchecked(&mut pos, m);

    if is_white {
        movetext.push_str(&format!("{move_number}. {san_plus} "));
    } else {
        movetext.push_str(&format!("{san_plus} "));
    }
}

// Result header value (see also position-core-api.md):
let result_tag = pos.outcome().as_str(); // "1-0" | "0-1" | "1/2-1/2" | "*"
```

## PGN headers (Result etc.)

- `pos.outcome() -> Outcome` with `Outcome::as_str()` / `Display` gives exactly the PGN
  Result values: "1-0", "0-1", "1/2-1/2", "*".
- Parsing a Result header back: `Outcome::from_ascii(b"1-0")?` or `"1-0".parse::<Outcome>()?`
  (also `KnownOutcome::from_ascii` / `KnownOutcome::from_str` reject "*").
- `pos.fullmoves()` (move number) and `pos.halfmoves()` (fifty-move clock) are available
  for headers; shakmaty has no ply counter — track plies yourself if you need `PlyCount`.
- shakmaty does NOT read/write whole PGN files. Parsing PGN is the separate `pgn-reader`
  crate (same author, listed under "Related crates"); writing is left to your code
  (headers + SAN movetext are all you need).
- Zobrist hashing (`shakmaty::zobrist`, `Position::zobrist_hash`) is NOT needed for
  rules/UCI/SAN/FEN and can be ignored.
