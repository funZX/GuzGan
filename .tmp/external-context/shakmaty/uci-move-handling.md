---
source: Official docs
library: shakmaty
package: shakmaty
topic: UCI move handling (UciMove parsing and conversion)
tech_stack: Rust desktop app talking to a UCI chess engine
fetched: 2026-12-22T00:00:00Z
official_docs: https://docs.rs/shakmaty/0.30.3/shakmaty/uci/index.html
---

# UCI move handling (shakmaty 0.30.3, module `shakmaty::uci`)

## IMPORTANT: the type is `UciMove`, not `Uci`

`Uci` was renamed to `UciMove` in v0.27.1 and the deprecated alias was removed in
v0.28.0. In 0.30.3 the module contains only: `UciMove` (enum), `ParseUciMoveError`,
`IllegalUciMoveError`.

```rust
pub enum UciMove {
    Normal { from: Square, to: Square, promotion: Option<Role> }, // e.g. e2e4, h2h1q
    Put { role: Role, to: Square },                               // piece drop Q@f7 (Crazyhouse)
    Null,                                                         // 0000
}
```

## Parsing UCI strings

```rust
pub const fn from_ascii(uci: &[u8]) -> Result<UciMove, ParseUciMoveError>;
// or via FromStr (Err = ParseUciMoveError):
let uci: UciMove = "g1f3".parse()?;
```

Module doc example (verified):

```rust
use shakmaty::{Square, uci::UciMove};

let uci: UciMove = "g1f3".parse()?;

assert_eq!(uci, UciMove::Normal {
    from: Square::G1,
    to: Square::F3,
    promotion: None,
});
```

## `UciMove` → legal `Move` (with position context)

```rust
pub fn to_move<P: Position>(self, pos: &P) -> Result<Move, IllegalUciMoveError>;
```

Returns `IllegalUciMoveError` if the move is not legal in `pos` (castling, en passant
and promotions are all reconstructed correctly; a UCI like `e5d6` becomes
`Move::EnPassant` when appropriate).

## Exact code to apply a UCI string to a position

```rust
use shakmaty::{Chess, Position};
use shakmaty::uci::UciMove;

let mut pos = Chess::default();

let uci = UciMove::from_ascii(b"e2e4")?; // 1) syntax check (ParseUciMoveError)
let m = uci.to_move(&pos)?;              // 2) legality check (IllegalUciMoveError)
pos = pos.play(m)?;                      // 3) functional style, returns new position

// OR, in-place once legality is guaranteed:
// pos.play_unchecked(m);
```

Official module example (verified — uses `play_unchecked` on a `mut` pos):

```rust
use shakmaty::{Color::White, Chess, Setup, Position};

let mut pos = Chess::default();
let m = uci.to_move(&pos)?;

pos.play_unchecked(m);
assert_eq!(pos.board().piece_at(Square::F3), Some(White.knight()));
```

## `Move` → `UciMove` (engine commands, e.g. sending your own move)

Three constructors plus a convenience method on `Move`:

```rust
pub fn from_standard(m: Move) -> UciMove;                // castling as king-to-new-square: e8g8
pub const fn from_chess960(m: Move) -> UciMove;           // castling as king-to-rook-square: e8h8
pub fn from_move(m: Move, mode: CastlingMode) -> UciMove; // dispatch on mode

// convenience (impl on Move):
pub fn to_uci(self, mode: CastlingMode) -> UciMove;
// usage: m.to_uci(pos.castles().mode())
```

Docs warning: representing castling with standard notation in Chess960 may create
illegal or ambiguous king moves — pass `pos.castles().mode()` to select correctly.

Module doc example (verified):

```rust
let uci = m.to_uci(pos.castles().mode());
assert_eq!(uci.to_string(), "b1c3");

let uci = UciMove::from_standard(m);
assert_eq!(uci.to_string(), "b1c3");

let uci = UciMove::from_chess960(m);
assert_eq!(uci.to_string(), "b1c3");
```

`UciMove` implements `Display` ("e2e4", "h2h1q", "Q@f7", "0000") and `FromStr`.
Accessors: `from() -> Option<Square>`, `to() -> Option<Square>`, `promotion()`,
`is_normal()`, `is_put()`, `is_null()`, `is_promotion()`, `to_mirrored()`.
