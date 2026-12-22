---
source: Official docs (crates.io API, docs.rs, GitHub releases/changelog)
library: egui / eframe
package: egui, eframe
topic: latest versions + Cargo.toml dependency lines
fetched: 2026-12-22
official_docs: https://docs.rs/eframe | https://docs.rs/egui | https://github.com/emilk/egui
tech_stack: Rust (MSRV 1.95), native desktop app (Linux x11/wayland, Win, macOS)
---

# egui / eframe — versions & Cargo.toml setup (verified 2026-12-22)

## Latest stable versions (from crates.io API)
- **`egui` 0.38.1** — published 2026-12-15 (`max_stable_version`), edition 2024, MSRV **Rust 1.95**
- **`eframe` 0.38.1** — published 2026-12-15, edition 2024, MSRV **Rust 1.95**
- egui + eframe are released in lock-step; keep them on the same version.

## Cargo.toml dependency lines

`eframe` re-exports egui (`use eframe::egui;`), so a native desktop app needs only:

```toml
[dependencies]
eframe = "0.38.1"
```

If referencing egui directly as a dependency too, pin the identical version:

```toml
[dependencies]
eframe = "0.38.1"
egui   = "0.38.1"
```

Optional variants:

```toml
# glow renderer instead of wgpu -> significantly smaller binary (see egui #5889)
eframe = { version = "0.38.1", default-features = false, features = ["glow", "default_fonts", "accesskit", "x11", "wayland"] }

# disk persistence of app state (RON)
eframe = { version = "0.38.1", features = ["persistence"] }
```

## Default features of eframe 0.38.1
`accesskit, clipboard, default_fonts, links, system_fonts, wayland, web_screen_reader, wgpu, winit/default, x11`

Notes:
- Since egui 0.37.0, `default_fonts` is **no longer a default feature of the `egui` crate itself** (breaking change #8583), but `eframe` enables it for you.
- Default renderer in 0.38 is **wgpu**; `Renderer::Glow` is opt-in via the `glow` feature and `NativeOptions::renderer`.

## Version history relevant to this project
- 0.34.0 (2026-03-26): `App::update` replaced by `App::ui`/`App::logic`; unified `Panel` replaces `SidePanel`/`TopBottomPanel`; `Ui` derefs to `Context`.
- 0.35.0 (2026-06-25): all `#[deprecated]` items **removed** (incl. `SelectableLabel`, old panel types, `App::update`).
- 0.37.0 (2026-10-15): colored emoji/system fonts, `Id::new` deprecated in favor of `IdSalt`, `Panel` ctors take `impl AsIdSalt`.
- 0.38.0 (2026-12-01): `EmbeddedView`, `Grid` gets `TableStyle` + striped-by-default, MSRV 1.95.
- 0.38.1 (2026-12-15): current stable.

## Official starting template
https://github.com/emilk/eframe_template — canonical minimal app for native + web.
Official examples: https://github.com/emilk/egui/tree/main/examples
