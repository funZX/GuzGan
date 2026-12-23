<!-- Context: guzgan/guides | Priority: high | Version: 1.0 | Updated: 2026-12-23 -->

# Tagged Releases

**Purpose**: How GuzGan validates a tag, builds and tests both platforms, packages archives, and publishes them.

**Last Updated**: 2026-12-23

## Core Idea

A release tag must use strict `vMAJOR.MINOR.PATCH` syntax and match the `Cargo.toml` package version exactly.
Native Linux and Windows CI builds, tests, and lints before publishing portable archives; it does not launch the GUI or bundle an engine.

## Release Steps

1. Set the `Cargo.toml` package version before tagging a later release.
2. Push the exact version tag; the tag guard rejects malformed versions and Cargo-version mismatches.
3. Native Ubuntu and Windows jobs prebuild the mock engine, run tests and Clippy, then build the release executable. Ubuntu installs the required eframe Linux development packages.
4. Package Linux as `GuzGan-linux-x64.tar.gz` and Windows as `GuzGan-windows-x64.zip`.
5. Publish both archives after both native builds succeed.

## Current Release

**Cargo package version:** `1.0.0`

**Matching tag:** `v1.0.0`

## Archive Contents

Each archive includes the platform executable, `README.md`, `LICENSE` (MIT), and `LICENSE-DejaVu.txt`. The app embeds the DejaVu Sans Bold clock font, whose notice must accompany distribution.

| Platform | Archive | Executable |
|---|---|---|
| Linux | `GuzGan-linux-x64.tar.gz` | `guzgan` |
| Windows | `GuzGan-windows-x64.zip` | `guzgan.exe` |

No installer or UCI engine is included; users install and configure their own engine.

## License Note

The root `LICENSE` covers GuzGan-authored code under MIT; it does not relicense dependencies. Because the app statically links shakmaty (GPL-3.0-or-later), distributing the combined app requires GPL-compatible terms; MIT alone is not the distribution license for the combined app.

## Codebase References

- `.github/workflows/release.yml` — tag guard, native jobs, packaging, and publishing.
- `Cargo.toml` — package version and MIT license declaration.
- `README.md` — release contents, engine requirements, and distribution-license clarification.
- `LICENSE` and `assets/fonts/LICENSE-DejaVu.txt` — notices included in each archive.

## Related

- `../concepts/xdg-data-locations.md` — platform data paths.
