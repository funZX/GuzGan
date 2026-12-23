<!-- Context: guzgan/concepts | Priority: high | Version: 1.0 | Updated: 2026-12-23 -->

# Responsive Window Layout

**Purpose**: Explain how GuzGan fits its board and controls to a resizable window.

**Last Updated**: 2026-12-23

## Core Idea

Each frame derives a bounded scale from the available viewport, limited by whichever dimension fits less content. Board, toolbar, and clocks scale together while the chessboard stays square.

## Key Points

- The layout fits the square board plus toolbar and fixed insets.
- Scale is bounded from 0.5× to 1.5×; mismatched viewport ratios use the limiting dimension.
- The window uses soft content-fit correction; eframe 0.38.1 provides no portable native aspect-ratio lock.
- Layout is recalculated from current UI space rather than assuming the startup size.

## Quick Example

```rust
let fit = responsive_layout(width, height, metrics);
let board_side = fit.board_extent;
let toolbar_height = fit.toolbar_height;
```

## Codebase References

- `src/layout.rs` — Pure responsive scale and fit calculations.
- `src/app.rs` — Viewport fitting and scaled UI.
- `src/board.rs` — Square board sizing and input geometry.
- `src/style.rs` — Scaled visual dimensions.
- `src/main.rs` — Resizable native viewport setup.

## Related

- `window-state-persistence.md` — Saved scale and position restoration.
- eframe resize and layout reference — https://docs.rs/eframe/0.38.1/eframe/struct.NativeOptions.html
