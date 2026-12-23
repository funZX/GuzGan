<!-- Context: guzgan/lookup | Priority: high | Version: 1.0 | Updated: 2026-12-23 -->

# Rodent IV Compatibility

**Purpose**: Record verified Rodent IV strength-option support and Windows distribution caveats.

**Last Updated**: 2026-12-23

## Core Idea

Rodent IV’s checked-in default source configuration advertises `UCI_LimitStrength` and `UCI_Elo`. Its repository confirms Windows project files and runtime path behavior, but does not establish a ready-to-install Windows distribution.

## Key Points

- With the default `Glob.eloSlider` setting, Rodent IV declares `UCI_LimitStrength` as a check and `UCI_Elo` as a spin with range **800–2800**; its source handles both settings.
- On Windows, `RODENT4HOME` overrides the default home directory, which is derived from the executable directory. Runtime data includes `guide.bin`, `rodent.bin`, `books/`, and `personalities/basic.ini`; missing `basic.ini` produces a startup message.
- Repository inspection on 2026-12-23 found no README Windows installation instructions or GitHub releases/tags. The `exe/` filenames do not prove executable format or installation procedure; the Visual Studio project lists architectures but no verified output path.

## 📂 Codebase References

- `src/engine.rs` — GuzGan’s declared-`UCI_Elo` handling.
- `tests/engine_mock.rs` — Engine-option compatibility tests.

## Official References

- Rodent IV repository/README: https://github.com/nescitus/rodent-iv
- Option declarations and setters: https://github.com/nescitus/rodent-iv/blob/master/sources/src/uci_options.cpp
- Default option configuration: https://github.com/nescitus/rodent-iv/blob/master/sources/src/main.cpp
- Windows home/path logic: https://github.com/nescitus/rodent-iv/blob/master/sources/src/rodenthome.cpp
- Windows project: https://github.com/nescitus/rodent-iv/blob/master/sources/rodentiii.vcxproj
- `exe/` listing: https://github.com/nescitus/rodent-iv/tree/master/exe
- Releases: https://github.com/nescitus/rodent-iv/releases
- UCI protocol reference: https://official-stockfish.github.io/docs/stockfish-wiki/UCI-Protocol-and-Stockfish-Commands.html

## Related

- `../concepts/engine-strength-limiting.md` — GuzGan’s strength-limiting policy.
