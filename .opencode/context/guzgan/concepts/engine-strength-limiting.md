<!-- Context: guzgan/concepts | Priority: critical | Version: 1.0 | Updated: 2026-12-22 -->

# Engine Strength Limiting (UCI_Elo Only)

**Purpose**: Why GuzGan caps engine strength exclusively via the UCI standard options — and refuses to play otherwise.

**Last Updated**: 2026-12-22

## Core Idea

GuzGan limits engine strength ONLY via `UCI_LimitStrength=true` + `UCI_Elo=<N>`. If the engine's `uci` handshake does not declare BOTH options, GuzGan refuses to start the game with a clear on-screen error — there is deliberately no time-scaling or heuristic fallback.

## Key Points

- Applied at game start, after the config-file `[[engine_option]]` entries; the exact wire sequence is pinned by integration tests.
- The user-selected max rating is CLAMPED to the engine's declared `UCI_Elo` min/max before sending — a 5000 selection against declared bounds 1320–3190 sends `value 3190`; a 1000 selection sends `value 1320`.
- The max-rating picker's bounds come from the engine's own declaration (fallback 1320–3190 when nothing sensible parses).
- Rationale: honest ratings — a time-weakened engine plays objectively wrong moves and would corrupt Glicko-2 results. Engine params are never UI-editable (config.toml only).

## Example

Game-start wire (asserted verbatim in `tests/engine_mock.rs`):

```text
uci                                        (handshake, at spawn)
ucinewgame → isready
setoption name Hash value 128
setoption name Threads value 2
setoption name UCI_LimitStrength value true
setoption name UCI_Elo value 3190          (clamped from 5000)
isready
```

## 📂 Codebase References

**Implementation**:
- `src/engine.rs` - Handshake, option-declaration parsing, strength application
- `src/app.rs` - Refusal error surface; max-rating picker bounds

**Tests**:
- `tests/engine_mock.rs` - Exact wire sequence + both clamp directions
- `tests/e2e_mock_game.rs` - Game refused when the engine omits the options

## Related

- `per-tc-glicko2-rating.md` - What the engine's rating means on the rating side
- `xdg-data-locations.md` - Where the engine params come from (config.toml)
