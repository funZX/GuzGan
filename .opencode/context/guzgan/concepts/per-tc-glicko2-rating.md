<!-- Context: guzgan/concepts | Priority: critical | Version: 1.0 | Updated: 2026-12-22 -->

# Per-Time-Control Glicko-2 Rating

**Purpose**: How GuzGan rates the player — one independent Glicko-2 rating per time control, with lichess constants.

**Last Updated**: 2026-12-22

## Core Idea

The player carries THREE independent Glicko-2 ratings, one per supported time control (3+2, 5+3, 10+5). Every rated game is a single rating period; the engine side plays at the selected max Elo with deviation 45 and volatility 0.09.

## Key Points

- lichess constants (verified against lila): scale 173.7178, tau 0.75, start (1500, 500, 0.09), deviation clamped to [45, 500], rating clamped to [400, 4000], provisional iff RD > 110, volatility capped at 0.1.
- Per-game rating periods — a documented simplification: no inactivity RD inflation between games.
- Volatility updates use the Illinois algorithm; values loaded from disk are clamped back into legal ranges.
- Persisted to `~/.config/guzgan/rating.json` after every rated game; aborted games (app closed mid-game) change nothing.

## 📂 Codebase References

**Implementation**:
- `src/rating.rs` - Constants, Glicko-2 update, per-TC RatingSet, JSON persistence

**Tests**:
- `src/rating.rs` - Clamp ranges, provisional threshold, update-math sanity (unit)
- `tests/e2e_mock_game.rs` - End-to-end rating persistence

## Related

- `engine-strength-limiting.md` - The engine side's declared strength
- `game-flow-decisions.md` - Abort leaves ratings untouched
- `xdg-data-locations.md` - Where rating.json lives
