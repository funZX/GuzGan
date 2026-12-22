<!-- Context: guzgan/lookup | Priority: high | Version: 1.0 | Updated: 2026-12-22 -->

# shakmaty 0.30.3 — Verified API Corrections

**Purpose**: shakmaty 0.30.3 facts verified during the GuzGan build (imports, moves, outcomes, UCI/SAN/positions).

**Last Updated**: 2026-12-22

| Concern | Verified fact (shakmaty 0.30.3) |
|---------|-------------------------------|
| Imports | `use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Move, MoveList, Position, Role, Square}` |
| Moves | `pos.legal_moves() -> MoveList`; `pos.play(m)` CONSUMES self → `Result<Chess, PlayError<Chess>>`; `play_unchecked` for `&mut` |
| Outcomes | `pos.outcome()`, `is_checkmate()`, `is_stalemate()`, `is_check()`, `is_insufficient_material()`; per-side `pos.has_insufficient_material(color)` |
| UCI | `UciMove::from_ascii(b"e2e4")`; `uci.to_move(&pos)`; `UciMove::from_standard(m)` |
| SAN | `SanPlus::from_move_and_play_unchecked(&mut pos, m)` — SAN with check/mate suffix, advances the position |
| Repetition keys | `Epd::from_position(pos, EnPassantMode::Legal).to_string()` — Epd, NOT Fen: move counters must not participate in repetition comparison |
| Board | `pos.board().piece_at(sq)`, `Square::from_ascii(b"a5")`, `pos.turn()` |
| License | shakmaty is GPL-3.0 — attribution required in the README |

## 📂 Codebase References

**Implementation**:
- `src/game.rs` - Moves, UCI, SAN, Epd keys
- `src/board.rs` - piece_at rendering
- `src/pgn.rs` - SAN movetext
- `Cargo.toml` - "=0.30.3" pin

## Related

- `../concepts/game-end-rules.md` - Where these calls decide endings
- Full fetched references lived at `.tmp/external-context/shakmaty/*.md` (session cache, not permanent)
