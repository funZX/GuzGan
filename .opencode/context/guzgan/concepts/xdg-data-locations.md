<!-- Context: guzgan/concepts | Priority: medium | Version: 1.1 | Updated: 2026-12-23 -->

# Platform Data Locations

**Purpose**: Where GuzGan stores configuration, ratings, and saved games on Linux and Windows.

**Last Updated**: 2026-12-23

## Core Idea

Linux uses separate XDG config and cache roots; Windows puts all GuzGan files under `%LOCALAPPDATA%\GuzGan`.
Empty XDG variables are treated as unset; if the required fallback environment variable is also missing or empty, startup reports a configuration error instead of panicking.

## Key Points

- Linux config: `$XDG_CONFIG_HOME/guzgan/`, falling back to `$HOME/.config/guzgan/`.
- Linux ratings and games: `$XDG_CACHE_HOME/guzgan/`, falling back to `$HOME/.cache/guzgan/`.
- Windows config, ratings, and games all use `%LOCALAPPDATA%\GuzGan\`.
- Missing or empty Linux fallback variables return `MissingHomeDir`; missing or empty `LOCALAPPDATA` returns `MissingLocalAppData`.

## Quick Paths

| Platform | File or directory | Resolved location |
|---|---|---|
| Linux | `config.toml` | XDG config root + `guzgan/config.toml` |
| Linux | `rating.json`, `games/` | XDG cache root + `guzgan/` |
| Windows | All three | `%LOCALAPPDATA%\GuzGan\` |

## Codebase References

- `src/config.rs` — platform roots, empty-variable handling, and path helpers.
- `src/app.rs` — resolves paths at boot and surfaces startup errors.
- `src/rating.rs` — rating persistence.
- `src/pgn.rs` — saved-game output.

**Related**: `per-tc-glicko2-rating.md` describes the contents of `rating.json`.
