---
source: Official docs
library: shakmaty
package: shakmaty
topic: Board rendering - Square, Piece, Color, turn, board access
tech_stack: Rust desktop app rendering the chess board
fetched: 2026-12-22T00:00:00Z
official_docs: https://docs.rs/shakmaty/0.30.3/shakmaty/board/struct.Board.html
---

# Board, squares, colors for rendering (shakmaty 0.30.3)

## Whose turn it is

```rust
let turn: Color = pos.turn();   // Position required method
```

`Color` enum: `White = 1`, `Black = 0` (with `Color::ALL = [White, Black]`).
Verified methods: `is_white()`, `is_black()`, `other()` (same as `!color`, const),
`from_white(bool)`, `from_black(bool)`, `from_char(char) -> Option<Color>`, `char()`,
`fold_wb(white, black)`, `backrank()`, `relative_rank(rank)`.
`Color` implements `Display` + `FromStr` (Err = `ParseColorError`).
Shortcuts to pieces: `Color::pawn()`, `.knight()`, `.bishop()`, `.rook()`, `.queen()`,
`.king()` — each returns a `Piece` (e.g. `White.knight()`).

## Piece placement — `pos.board()`

```rust
let board: &Board = pos.board();
```

Key lookup methods (all verified on docs.rs):

```rust
board.piece_at(sq: Square) -> Option<Piece>;   // primary render lookup
board.role_at(sq) -> Option<Role>;
board.color_at(sq) -> Option<Color>;
board.king_of(color: Color) -> Option<Square>; // unique king
board.occupied() -> Bitboard;
board.by_color(color) -> Bitboard;
board.by_role(role) -> Bitboard;
board.by_piece(piece) -> Bitboard;
board.pawns() / knights() / bishops() / rooks() / queens() / kings() -> Bitboard;
board.board_fen() -> BoardFen;                 // Display: "rnbqkbnr/pppppppp/..."
board.is_empty() -> bool;
```

Iteration (verified: `impl IntoIterator for &Board`):

```rust
for (square, piece) in pos.board() { /* (Square, Piece) pairs */ }
```

Constructors: `Board::new()` (standard start), `Board::empty()`, `Board::chess960(sharnagl: u32)`,
`Board::from_ascii_board_fen(...)`, `Board::try_from_bitboards(by_role, by_color)`.
Official example (verified):

```rust
use shakmaty::{Square, Board, Color::Black};

let board = Board::new();
assert_eq!(board.piece_at(Square::E8), Some(Black.king()));
```

## `Piece`

```rust
pub struct Piece {
    pub color: Color,   // public fields
    pub role: Role,
}
```

Verified methods:

```rust
piece.char() -> char          // English letter; case encodes color ('K' white king, 'k' black)
piece.unicode_char() -> char  // '♔' U+2654 style (added in 0.30.1)
Piece::from_char(ch) -> Option<Piece>
```

`Role` enum: `Pawn, Knight, Bishop, Rook, Queen, King`; `Role::of(color) -> Piece`
(seen in official Piece docs example: `piece.role.of(piece.color.other()).char()`).
`Piece` is `Copy`, `Eq`, `Hash`; usable as index into `ByColor<ByRole<T>>`.

## `Square`

```rust
#[repr(u8)] pub enum Square { A1 = 0, B1 = 1, ..., H8 = 63 }  // 64 variants
pub const ALL: [Square; 64];               // A1, B1, ..., H8
pub const fn from_ascii(s: &[u8]) -> Result<Square, ParseSquareError>;  // lowercase, e.g. b"a5"
"a5".parse::<Square>()?                     // FromStr
pub const fn new(index: u32) -> Square;     // panics outside 0..=63
pub unsafe fn new_unchecked(index: u32) -> Square;
pub const fn from_coords(file: File, rank: Rank) -> Square;
pub const fn file(self) -> File;
pub const fn rank(self) -> Rank;
pub const fn coords(self) -> (File, Rank);
pub const fn is_light(self) -> bool;  pub const fn is_dark(self) -> bool;
pub const fn distance(self, other: Square) -> u32;
pub fn offset(self, delta: i32) -> Option<Square>;
// plus flip_horizontal/vertical/diagonal/anti_diagonal, rotate_90/180/270, xor, abs_diff
```

Official example (verified):

```rust
use shakmaty::Square;
let sq = Square::from_ascii(b"a5")?;
assert_eq!(sq, Square::A5);
```

**Note:** there is no `Square::parse(...)` inherent method — use `FromStr`/`.parse()`
or `Square::from_ascii(b"a5")` (lowercase ASCII only).

## Typical render loop

```rust
use shakmaty::{File, Position, Square};

let board = pos.board();
let mut s = String::new();
for square in Square::ALL {                    // A1..H8, rank 1 first
    match board.piece_at(square) {
        Some(piece) => s.push(piece.char()),   // 'P'/'p'/'K'/...
        None => s.push('.'),
    }
    if square.file() == File::H {
        s.push('\n');
    }
}
print!("{s}");
// Flip for black's perspective by iterating squares in reverse or rendering rank 8 first.
```
