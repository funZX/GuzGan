# Rodent IV WebAssembly feasibility spike

This spike is deliberately isolated from the GuzGan UI and release workflows. The
only supported toolchain provisioning path is the manually dispatched
`.github/workflows/rodent-wasm-spike.yml` workflow. The scripts below consume an
already available `em++`; they do not install Emscripten, Rust, Node packages, or
browser tooling on a developer machine.

The spike has no Rust source, so it does not install `wasm32-unknown-unknown`;
the target is not needed to build or test the standalone C++ Worker.

## Reproducible inputs

- Rodent IV upstream: `nescitus/Rodent-IV` commit
  `5760f4752a84172ffc20fa28f542bdf86f77dcec`.
- Emscripten SDK: `4.0.10`, from emsdk commit
  `62a853cd3b3134398ce85cde8bb5cbb2ef0194cb`.
- Browser action: `browser-actions/setup-chrome` commit
  `c785b87e244131f27c9f19c1a33e2ead956ab7ce`, Chrome for Testing
  `131.0.6778.204`.
- Workflow actions are pinned to immutable commit SHAs.

The only upstream source adaptation is
`patches/emscripten-worker-bridge.patch`: it maps Rodent's input-availability
poll to the Worker's UCI queue and yields Asyncify control at Rodent's existing
single-threaded search polling interval. The engine remains single-threaded:
`-DNO_THREADS` and `-sPTHREADS=0` are both explicit.

## CI-only commands

The workflow provisions the pinned SDK in `$RUNNER_TEMP/emsdk`, then runs:

```sh
source "$EMSDK/emsdk_env.sh"
bash tools/rodent-wasm-spike/build.sh
CHROME_BIN=/path/from/setup-chrome bash tools/rodent-wasm-spike/test.sh
```

For a CI runner, the same inputs can be provisioned by the workflow itself.
Neither script runs a toolchain installer. Outputs and SHA-256 values are written
to `.tmp/rodent-wasm-spike-build/evidence/`.

## Checks

The browser Worker harness exercises the actual upstream UCI loop:

1. `uci` / `uciok` and `isready` / `readyok`.
2. Rodent IV's bundled `basic.ini`, `alekhine.txt`, `guide.bin`, and
   `rodent.bin` are required to exist in the preloaded MEMFS; the engine then
   loads the personality and probes its opening book.
3. A book-disabled depth-3 search must produce search info and a valid UCI
   `bestmove`.
4. The page posts `stop` to the live Worker after observing `info depth 2`.
   The emscripten bridge yields periodically, so Rodent receives `stop` while
   searching and returns `bestmove`.

The pinned upstream source is GPL-3.0-or-later. The upstream checkout, its
`LICENSE`, and the exact source commit are retained in the CI workspace; this
spike does not publish an engine artifact.

## Evidence and gate

On success, the workflow uploads `rodent-wasm-spike-evidence`, including the
upstream/toolchain manifest, compiled artifact checksums, browser DOM output,
browser stderr, and the concise Worker test summary. A successful manual run is
required before the dependent web-UI tasks can proceed. Local/static validation
is not a substitute for that run.
