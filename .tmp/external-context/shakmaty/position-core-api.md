---
source: Official docs
library: shakmaty
package: shakmaty
topic: Core API - Chess, Position trait, legal_moves, play, game-over detection
tech_stack: Rust desktop app with UCI engine integration
fetched: 2026-12-22T00:00:00Z
official_docs: https://docs.rs/shakmaty/0.30.3/shakmaty/trait.Position.html
---

# Core position API (shakmaty 0.30.3)

## The `Position` trait — you must import it

```rust
use shakmaty::{Chess, Position};
```

`Chess` is a struct ("A standard Chess position"). Nearly all methods used for move
validation live on the `Position` trait (required + provided methods) — the trait must
be in scope to call them.

## Creating positions

- `Chess::default()` — standard starting position (verified in crate-root example).
- From FEN: `Fen::into_position` (see fen-handling.md).
- From a raw `Setup` (trait `FromSetup`):

```rust
fn from_setup(setup: Setup, mode: CastlingMode) -> Result<Self, PositionError<Self>>;
// e.g. Chess::from_setup(setup, CastlingMode::Standard)
//   .or_else(PositionError::ignore_too_much_material)
//   .or_else(PositionError::ignore_impossible_check)?;
```

## Playing moves — `Position::play()` (there is NO `play_move`)

```rust
fn play(self, m: Move) -> Result<Self, PlayError<Self>> where Self: Sized;
```

- Method name is **`play`**, taking `Move` **by value** (`Move` is `Copy` since 0.28).
- **Consumes `self`** and returns the new position: `let pos = pos.play(m)?;`
- Errors with `PlayError<Chess>` if the move is not legal (`PlayError` has a public `position` field to recover the old position).
- In-place alternative (required method): `fn play_unchecked(&mut self, m: Move)` — caller must guarantee legality (e.g. right after `uci.to_move(&pos)`), otherwise state may be corrupted / panic.

Crate-root examples (verified verbatim on docs.rs 0.30.3):

```rust
use shakmaty::{Chess, Position};

let pos = Chess::default();
let legals = pos.legal_moves();
assert_eq!(legals.len(), 20);
```

```rust
use shakmaty::{Square, Move, Role};

// 1. e4
let pos = pos.play(Move::Normal {
    role: Role::Pawn,
    from: Square::E2,
    to: Square::E4,
    capture: None,
    promotion: None,
})?;
```

## Enumerating legal moves — `legal_moves()`, NOT `moves()`

```rust
fn legal_moves(&self) -> MoveList;  // required method on Position
```

- `MoveList` (type alias) is "a container for moves that can be stored inline on the stack" (arrayvec-based, per changelog v0.19.0; no heap allocation).
- Since `Move` is `Copy`, `for m in pos.legal_moves() { ... }` iterates by value; `pos.legal_moves().len()` also works.
- There is no `moves()` iterator method in 0.30.3.

Focused generators (provided methods): `san_candidates(role, to)`, `castling_moves(side)`,
`en_passant_moves()`, `capture_moves()`, `promotion_moves()` — each returns `MoveList`.
Single-move test: `pos.is_legal(m: Move) -> bool`.

## Game-over detection — exact method names (provided methods on Position)

- `pos.is_checkmate() -> bool`
- `pos.is_stalemate() -> bool`
- `pos.is_insufficient_material() -> bool` (both sides lack winning material; per-side required method is `has_insufficient_material(color: Color) -> bool`)
- `pos.is_game_over() -> bool` — true if checkmate, stalemate, insufficient material, or variant end
- `pos.is_check() -> bool`, `pos.checkers() -> Bitboard`
- `pos.outcome() -> Outcome` — **NOT** `Option<Outcome>` (changed in 0.29.0)

Crate-root example (verified):

```rust
assert!(!pos.is_checkmate());
assert!(!pos.is_stalemate());
assert!(!pos.is_insufficient_material());
assert_eq!(pos.outcome(), Outcome::Unknown); // no winner yet
```

## `Outcome` / `KnownOutcome` (0.29+ semantics)

```rust
pub enum Outcome {
    Known(KnownOutcome), // "1-0", "0-1", or "1/2-1/2"
    Unknown,             // "*" - game in progress, abandoned, or otherwise unknown
}

pub enum KnownOutcome {
    Decisive { winner: Color },
    Draw,
}
```

On `Outcome`: `known() -> Option<KnownOutcome>`, `from_known(Option<KnownOutcome>)`,
`is_known()`, `is_unknown()`, `is_decisive()`, `is_draw()`, `winner() -> Option<Color>`,
`from_ascii(&[u8]) -> Result<Outcome, ParseOutcomeError>`, `as_str() -> &'static str`.
`Outcome` implements `Display` (values "1-0", "0-1", "1/2-1/2", "*") and `FromStr`.
On `KnownOutcome`: `from_winner(Option<Color>)`, `winner()`, `is_decisive()`, `is_draw()`,
`from_ascii()`, `as_str()`, `Display`, `FromStr`. `Outcome: From<KnownOutcome>`.

## Turn, clocks, setup

- `pos.turn() -> Color` — side to move.
- `pos.halfmoves() -> u32` — halfmove clock since last capture or pawn move.
- `pos.fullmoves() -> NonZeroU32` — move number; starts at 1, increased after every black move.
- `pos.to_setup(mode: EnPassantMode) -> Setup` — position → `Setup` (old `into_setup()` removed in 0.28).
- `pos.board() -> &Board`, `pos.castles() -> &Castles` (with `.mode() -> CastlingMode`), `pos.maybe_ep_square()`, `pos.legal_ep_square()`, `pos.pseudo_legal_ep_square()`, `pos.ep_square(mode)`.
- `pos.swap_turn()` — "null move", returns `Result<Self, PositionError<Self>>`.

Position `PartialEq`/`Hash` follow FIDE repetition rules (piece placement, turn, castling rights, **legal** e.p. only) and ignore halfmove/fullmove counters.

## The `Move` enum (Copy)

```rust
pub enum Move {
    Normal { role: Role, from: Square, capture: Option<Role>, to: Square, promotion: Option<Role> },
    EnPassant { from: Square, to: Square },
    Castle { king: Square, rook: Square },
    Put { role: Role, to: Square }, // Crazyhouse drop only
}
```

Helpers: `role()`, `from() -> Option<Square>`, `to() -> Square`, `capture() -> Option<Role>`,
`promotion()`, `is_capture()`, `is_en_passant()`, `is_castle()`, `is_promotion()`,
`is_put()`, `is_zeroing()`, `is_conversion()`, `castling_side() -> Option<CastlingSide>`,
`to_uci(mode)`, `to_mirrored()`. `Move` implements `Display` in long algebraic notation
(e.g. `Bd3xh7`) — for human output use SAN, for engine protocol use UCI.
