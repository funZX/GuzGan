<!-- Context: guzgan/concepts | Priority: high | Version: 1.0 | Updated: 2026-12-22 -->

# Clock & Game-End Rules

**Purpose**: How clocks run and how every game ending is adjudicated and tagged.

**Last Updated**: 2026-12-22

## Core Idea

Clocks are FIDE-style with Fischer increments, and every ending — board-decided, flag, resign, agreed, abort — is detected automatically and mapped to a PGN Result + Termination tag.

## Key Points

- White's clock runs from game start; after each completed move the mover gains the increment. The engine's clock = wall time between sending `go` and receiving `bestmove`, plus increment after its move.
- Flag: the flagged player loses on time — DRAW if the opponent lacks mating material (K vs K, K+B vs K, K+N vs K approximation, via per-side `has_insufficient_mating_material()`).
- Auto-draws, lichess-style (no claim needed): stalemate, insufficient material, threefold repetition (via `Epd` position keys), 50-move rule (halfmove clock reaching 100).
- Termination tags written to PGN: "normal" / "time forfeit" / "resignation" / "agreed" / "abandoned".

## 📂 Codebase References

**Implementation**:
- `src/clock.rs` - Pure chess clock (tick, increment, flag)
- `src/game.rs` - Outcome detection + Termination strings
- `src/pgn.rs` - Header emission
- `src/engine.rs` - Engine clock measurement

**Tests**:
- `src/game.rs` / `src/clock.rs` - Outcome FENs, flag behavior (unit)

## Related

- `game-flow-decisions.md` - Player-triggered endings
- `../lookup/shakmaty-030-api.md` - The detection calls used
