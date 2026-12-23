<!-- Context: guzgan/concepts | Priority: high | Version: 1.1 | Updated: 2026-12-23 -->

# In-Game Interaction Decisions

**Purpose**: User-approved rules for the in-game buttons — they go beyond what the UCI protocol offers.

**Last Updated**: 2026-12-23

## Core Idea

GuzGan's icon row (Flip, Takeback, Resign, Offer Draw) implements behavior UCI does not define: takeback semantics, an eval-based draw offer, and abort-on-close are product decisions approved by the user on 2026-12-22. Right-clicking the board cancels an available queued premove.

## Key Points

- Color is chosen per game in setup (White/Black radios); the board defaults to the player at the bottom; Flip toggles orientation any time; right-clicking the board cancels an available queued premove.
- Takeback: unlimited, player's turn only; undoes the player's move AND the engine's reply (the engine is re-told the new position); clocks keep running; refusals are typed errors (not your turn / past game start); the rated result is whatever the game finally reaches.
- Offer draw: UCI has no draw protocol, so the engine judges by its own standing evaluation — accepts iff |cp| ≤ 30 (mate scores are decisive and NEVER accepted), otherwise declines with a status message.
- Resign is player-only: the engine never resigns (UCI has no resign).
- Closing the app mid-game aborts: PGN saved with `Result *` + Termination "abandoned", NO rating change.

## Quick Example

```rust
if should_cancel_premove(response.secondary_clicked(), premove) {
    return Some(BoardRelease::PremoveCancelled);
}
```

## 📂 Codebase References

**Implementation**:
- `src/game.rs` - Takeback validation (typed refusals) + GameOutcome
- `src/app.rs` - Icon row, draw-offer status, abort handling
- `src/board.rs` - Board right-click handling for queued premoves
- `src/engine.rs` - Parses `info score cp/mate` for the draw judgment

**Tests**:
- `src/game.rs` - Takeback ply math and refusals (unit)
- `tests/e2e_mock_game.rs` - Scripted-eval draw accept/decline

## Related

- `game-end-rules.md` - How finished games are adjudicated
- `per-tc-glicko2-rating.md` - Why aborts must not touch ratings
- egui `Response::secondary_clicked()` - https://docs.rs/egui/0.38.1/egui/response/struct.Response.html#method.secondary_clicked
