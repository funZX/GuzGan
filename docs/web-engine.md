# Web engine interface and packaging inputs

GuzGan consumes the Rodent IV Emscripten Worker maintained by
[funZX/rodent-iv](https://github.com/funZX/rodent-iv). The consumer pin is the
fork commit `315384ec05652ec467c3cdcaecbd7110ee117577` (GPL-3.0-or-later),
which includes the WebAssembly release-artifact job, delayed Worker UCI input
handling, WASM stack sizing for deep searches, and the release-workflow env fix.
The pinned fork source is available at
[`funZX/rodent-iv` at the pinned commit](https://github.com/funZX/rodent-iv/tree/315384ec05652ec467c3cdcaecbd7110ee117577),
and its license is at
[`LICENSE` at the pinned commit](https://github.com/funZX/rodent-iv/blob/315384ec05652ec467c3cdcaecbd7110ee117577/LICENSE).
Earlier merge commits `70f6fe80025c4c469ecf12ea7131909391146146` and
`9b8a27b7c5ef28ffeeeff539999b34ec63478bd4` were previous integration pins.
`d8f43ae76c9103f41e3d2d76186e781ab9d911c4` is only the unadapted source
baseline, not the integration pin.

The [third-party notice](../THIRD-PARTY-NOTICES.md) records the source
provenance and corresponding-source locations. The notice and fork license are
copied into the Trunk output root and linked from the published site's
`index.html`; the fork's source and Worker/build remain maintained by the fork.
GuzGan's app-facing integration source remains available in this repository.

## Worker contract

`src/engine/worker.rs` consumes only the fork-owned Worker endpoint:

- Startup: `{ "type": "run", "commands": ["setoption name Ponder value false"] }`
- UCI input: `{ "type": "command", "line": "<one UCI command>" }`
- UCI output: `{ "type": "uci", "line": "<one UCI output line>" }`
- Worker errors: `{ "type": "error", "message": "<diagnostic>" }`
- Lifecycle/diagnostics: `data-ready`, `finished`, and `stage` events

The bridge parses output with GuzGan's existing UCI parser and queues events in
message order. `data-ready` is the asynchronous boundary for the web lifecycle:
the caller must wait for it before sending `uci`; it must not invoke the current
blocking `UciEngine::from_transport()` handshake on the browser event thread.
Worker script URLs resolve against `document.baseURI`, so the deployment's
project subpath is retained.

## Static packaging inputs

Place the fork-built Worker scripts in `engine/` and its Rodent loader/runtime
assets in the Pages output root:

- `worker-bootstrap.js` and `engine-worker.js`
- Root-level `rodent.js`, `rodent.wasm`, and `rodent.data`
- Root-level `LICENSE`, `THIRD-PARTY-NOTICES.md`, `LICENSE-Rodent-IV.txt`, and
  `LICENSE-DejaVu.txt`

The fork-owned `basic.ini`, complete `personalities/` directory, and complete
`books/` directory are inputs to the fork's existing Emscripten build. That
build preloads them into `rodent.data`; they are not separately published
static files.

The layout follows the pinned fork's relative URLs: `worker-bootstrap.js`
imports `./engine-worker.js`, while `engine-worker.js` locates `../rodent.js`
and resolves the Wasm/data files relative to that loader. `index.html` declares
these source paths as Trunk copy-file assets; the deployment workflow stages
the generated engine files before running Trunk. No fork release is published
by this repository.

The selected profile is `Dynamic`, mapped by `basic.ini` to
`personalities/dynamic.txt`; its book settings use `guide/active.bin` and
`rodent.bin`. Retain the full personalities directory and use only files
available in the pinned fork; do not assume `alekhine.txt` exists. Do not add
GuzGan's separate Polyglot book to this Worker package.

The fork remains the owner of the Emscripten build recipe, Worker/harness, and
workflow. This document records consumer inputs and provenance only; it is not
a second engine build recipe. No source transfer, fork mutation, or release is
part of this integration.
