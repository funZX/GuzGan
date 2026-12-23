<!-- Context: guzgan/concepts | Priority: high | Version: 1.0 | Updated: 2026-12-23 -->

# Result Popup Icon Mapping

**Purpose**: Record which embedded result icon represents each game outcome.

**Last Updated**: 2026-12-23

## Core Idea

Show one outcome headline alongside one icon selected by game result and player perspective. Draws use distinct icons for stalemate, agreement, and other reasons.

## Key Points

- Timeout, checkmate, and resignation icons reflect whether the player won or lost.
- Stalemate uses scales; agreement uses a handshake; other draws use the half-and-half plaque.
- Engine resignation uses the win crown; abandoned games have no result popup icon.

## Icon Map

| Player-facing result | Asset | Icon |
|---|---|---|
| Win on time | `result_timeout_win.svg` | Gold clock |
| Loss on time | `result_timeout.svg` | Red clock |
| Stalemate | `result_stalemate.svg` | Scales |
| Draw by agreement | `result_agreement.svg` | Handshake |
| Other draw | `result_other_draw.svg` | Half-and-half plaque |
| Win by checkmate | `result_mate.svg` | Crown |
| Loss by checkmate | `result_mate_loss.svg` | Tilted crown |
| Loss by resignation | `result_resignation.svg` | White flag |

## Codebase References

- `design/result.svg` — Authored outcome icon sheet and cell comments.
- `src/app.rs` — Outcome-to-icon mapping and popup presentation.
- `src/pieces.rs` — Embedded result-icon registry.
- `assets/vector/README.md` — Verified result asset crop map.
- `tools/split_sheets.py` — Sheet-to-asset crop mapping.

## Related

- `vector-asset-architecture.md` — Embedded vector asset pipeline.
- `game-end-rules.md` — Game-ending outcome rules.
