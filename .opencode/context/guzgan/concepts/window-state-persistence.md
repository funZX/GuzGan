<!-- Context: guzgan/concepts | Priority: high | Version: 1.0 | Updated: 2026-12-23 -->

# Window State Persistence

**Purpose**: Describe how GuzGan saves and restores window scale and position.

**Last Updated**: 2026-12-23

## Core Idea

GuzGan stores optional window scale and outer position in its existing `config.toml`. Startup uses the saved values when present; saving updates the window section without replacing unrelated configuration or comments.

## Key Points

- Older configs without `[window]` keep the default startup behavior.
- Startup derives inner size from saved scale and restores the outer-window position.
- Live geometry is captured while frame context is available, then saved on exit.
- A manual resize invalidates a stale pending fit target; see the responsive-layout concept for fit behavior.

## Minimal TOML

```toml
[window]
scale = 1.0
outer_position = [100, 80]
```

## Codebase References

- `src/config.rs` — Window-state schema, validation, and TOML-preserving save.
- `src/main.rs` — Startup viewport restoration.
- `src/app.rs` — Live geometry capture and persistence.
- `src/layout.rs` — Responsive scale bounds and fit calculations.

## Related

- `responsive-window-layout.md` — Resizing and content-fit behavior.
- `../concepts/xdg-data-locations.md` — Config file location.
- `../lookup/eframe-window-geometry.md` — Viewport geometry APIs.
