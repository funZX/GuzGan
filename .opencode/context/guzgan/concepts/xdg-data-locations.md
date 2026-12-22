<!-- Context: guzgan/concepts | Priority: medium | Version: 1.0 | Updated: 2026-12-22 -->

# XDG Data Locations

**Purpose**: Where GuzGan keeps every persistent file — one config dir, no helper crate.

**Last Updated**: 2026-12-22

## Core Idea

All persistent user data lives under the XDG config dir: `$XDG_CONFIG_HOME` when set to a non-empty value, otherwise `$HOME/.config` → `~/.config/guzgan/`. Linux is the target platform; neither variable set is a startup error surfaced in the GUI — never a panic.

## Key Points

- `config.toml` — auto-created with defaults on first run; validated at startup (engine_command non-empty); engine `[[engine_option]]` entries ride along.
- `rating.json` — the three per-time-control ratings.
- `games/` — one PGN per game, UTC-named `YYYY-MM-DD_HH-MM-SS.pgn`.
- Pure std implementation: `config::config_dir()` resolves the base; `games_dir()` / `config_file()` derive from it.

## 📂 Codebase References

**Implementation**:
- `src/config.rs` - config_dir(), games_dir(), config_file(), load-or-create + validation
- `src/app.rs` - Paths wired at boot
- `src/rating.rs` / `src/pgn.rs` - Persistence targets

## Related

- `per-tc-glicko2-rating.md` - rating.json contents
- `../../core/standards/security-patterns.md` - The config-file pattern followed
