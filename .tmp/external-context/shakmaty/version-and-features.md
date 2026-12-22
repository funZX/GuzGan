---
source: Official docs
library: shakmaty
package: shakmaty
topic: Latest version, Cargo.toml, feature flags, no_std notes, changelog highlights
tech_stack: Rust desktop app with UCI engine integration
fetched: 2026-12-22T00:00:00Z
official_docs: https://docs.rs/shakmaty
---

# shakmaty 0.30.3 — version, Cargo.toml, features

## Latest stable version (as of December 2026)

- **0.30.3** — published 2026-11-19 (crates.io API: `max_stable_version: "0.30.3"`, `newest_version: "0.30.3"`, not yanked).
- MSRV (rust_version): **1.97**. Edition: 2024. License: GPL-3.0-or-later.
- Repository: https://github.com/niklasf/shakmaty
- docs.rs: https://docs.rs/shakmaty/0.30.3
- Recent release history: 0.30.0 (2026-01-02), 0.30.1 (2026-06-19), 0.30.2 (2026-10-07), 0.30.3 (2026-11-19).

## Cargo.toml dependency line

```toml
[dependencies]
shakmaty = "0.30.3"
```

(Or `shakmaty = "0.30"` to track compatible 0.30.x patch releases.)

## Feature flags (docs.rs crate root + crates.io feature map)

Inherent features:

- `alloc`: Enables APIs which require the `alloc` crate (e.g. FEN string rendering).
- `std`: Implies `alloc`. **Enabled by default.** For `no_std` environments this must be disabled with `default-features = false`.
- `magics`: Large attack tables (~694 KiB precomputed at compile time). Gains ~20% perft speed on x86, ~5% on ARM, much less outside tight benchmarks. **Enabled by default** (since 0.30.1).
- `variant`: All Lichess variants (not enabled by default).

Optional dependency features: `arbitrary`, `bincode`, `serde`, `nohash-hasher`.

crates.io feature map for 0.30.3: `default = ["std", "magics"]`, `std = ["alloc", "btoi/std", "nohash-hasher?/std"]`.

## Desktop app consideration

Defaults (`std` + `magics`) are correct for a desktop app — just use `shakmaty = "0.30.3"`.
`no_std` / `default-features = false` is only relevant for embedded/wasm targets without std.
Enable `serde` only if you need to serialize positions/moves (e.g. FEN/SAN/Uci types implement Serialize/Deserialize since 0.27.3).

## Changelog highlights relevant to a UCI/PGN app (v0.27 → v0.30.3)

- **0.27.1**: `Uci` renamed to `UciMove` (deprecated alias kept); "Fix `no_std` compatibility".
- **0.28.0**: deprecated `Uci`/`ParseUciError`/`IllegalUciError` aliases **removed** (now `UciMove`/`ParseUciMoveError`/`IllegalUciMoveError`). `Move` is now `Copy`; methods take moves by value. `Position::into_setup()` removed → `Position::to_setup()`. `Fen::from_setup()` removed → `Fen::try_from_setup()`.
- **0.29.0**: Former `Outcome` is now `KnownOutcome`; new `Outcome` enum with `Unknown` variant (so `Position::outcome()` is no longer `Option`). `{San,SanPlus}::from_ascii_prefix()` added.
- **0.30.0**: ZobristHash trait replaced by `Position::zobrist_hash()` (irrelevant for this project).
- **0.30.1**: `Piece::unicode_char()`, `Move::is_put()`, `Board::chess960()`, inherent `magics` feature.
- **0.30.2**: `Outcome::{is_decisive,is_draw}()`; SAN parse ~1.5x / SAN write ~3x faster; MSRV 1.97.
- **0.30.3**: `Position::update_zobrist_hash()` improvements; `Position::play_unchecked()` ~1.1x faster.

Full changelog: https://github.com/niklasf/shakmaty/blob/main/shakmaty/CHANGELOG.md
