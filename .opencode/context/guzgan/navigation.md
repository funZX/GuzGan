<!-- Context: guzgan/navigation | Priority: critical | Version: 1.3 | Updated: 2026-12-23 -->

# GuzGan — Project Context Navigation

**Purpose**: Index of GuzGan knowledge — a minimal rated chess trainer (Rust, egui 0.38.1, shakmaty 0.30.3, UCI engine bridge).

**Last Updated**: 2026-12-23

## Structure

```
guzgan/
├── navigation.md                  # This file
├── concepts/                      # Design decisions
├── examples/                      # Working patterns
├── guides/                        # Step-by-step workflows
├── lookup/                        # Verified API reference
└── errors/                        # Pitfalls + fixes
```

## Quick Routes

| Task | Path |
|------|------|
| Understand the app's design decisions | `concepts/` (start: `vector-asset-architecture.md`, `immediate-mode-architecture.md`) |
| Change or update visuals | `guides/vector-asset-pipeline.md` + `errors/svg-asset-gotchas.md` |
| egui / shakmaty API questions | `lookup/egui-038-api.md`, `lookup/shakmaty-030-api.md` |
| Test engine integration | `examples/mock-engine-testing.md` + `errors/cargo-bin-exe-in-tests.md` |
| Windows/Linux data paths | `concepts/xdg-data-locations.md` |
| Prepare and publish a tagged release | `guides/tagged-releases.md` |
| Rating / strength behavior | `concepts/per-tc-glicko2-rating.md`, `concepts/engine-strength-limiting.md` |
| Understand result popup symbols | `concepts/result-popup-icons.md` |
| Resize and restore the app window | `concepts/responsive-window-layout.md`, `concepts/window-state-persistence.md`, `lookup/eframe-window-geometry.md` |
| Test headless egui viewport commands | `examples/headless-viewport-command-tests.md` |
| Check Rodent IV support and Windows files | `lookup/rodent-iv-compatibility.md` |

## By Type

**Concepts** → design decisions

| File | Description | Priority |
|------|-------------|----------|
| engine-strength-limiting.md | UCI_Elo-only strength; refuse if undeclared | critical |
| per-tc-glicko2-rating.md | Per-TC Glicko-2, lichess constants | critical |
| vector-asset-architecture.md | Sheets → viewBox crops → include_bytes! | critical |
| immediate-mode-architecture.md | logic()/ui() split, mpsc engine thread | critical |
| game-flow-decisions.md | Takeback, draw offers, premoves, resign, abort | high |
| game-end-rules.md | FIDE clocks, flags, auto-draws | high |
| result-popup-icons.md | Player-perspective outcome icon mapping | high |
| responsive-window-layout.md | Square-board layout and viewport fitting | high |
| window-state-persistence.md | Saved window scale and position | high |
| xdg-data-locations.md | Linux XDG + Windows `%LOCALAPPDATA%\GuzGan` locations | medium |

**Lookup** → verified API facts

| File | Description | Priority |
|------|-------------|----------|
| egui-038-api.md | App::ui, Panel, Id::unique, SVG loading | high |
| eframe-window-geometry.md | Viewport geometry and native gesture timing | high |
| rodent-iv-compatibility.md | Rodent IV strength options and Windows caveats | high |
| shakmaty-030-api.md | play/UciMove/SanPlus/Epd, GPL note | high |

**Guides** → workflows

| File | Description | Priority |
|------|-------------|----------|
| vector-asset-pipeline.md | Update assets + freshness/raster guards | critical |
| tagged-releases.md | Exact-version releases, archive contents, and license requirements | high |

**Examples** → working patterns

| File | Description | Priority |
|------|-------------|----------|
| headless-viewport-command-tests.md | Headless egui input and viewport-command assertions | high |
| mock-engine-testing.md | #[path] modules, wire-assertion tests | high |

**Errors** → pitfalls + fixes

| File | Description | Priority |
|------|-------------|----------|
| cargo-bin-exe-in-tests.md | CARGO_BIN_EXE limits; runtime override and sibling fallback | high |
| svg-asset-gotchas.md | Blank renders, resvg capabilities | medium |

## Loading Strategy

- New to the project: read the four `critical` concepts, then the task-specific route above.
- Universal coding standards live in `core/` (`../../core/navigation.md`) — this category holds only project knowledge.

## Related

- **Root router**: `../navigation.md`
- **Core standards**: `../../core/navigation.md`
