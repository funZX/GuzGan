# Third-party notices

## Rodent IV

The GuzGan WebAssembly site includes the Rodent IV engine and data, along with
its Worker and related browser assets. These components are maintained by the
public `funZX/rodent-iv` fork and are licensed under GNU GPL version 3 or (at
your option) any later version (GPL-3.0-or-later).

- Consumer source pin: [funZX/rodent-iv at commit `315384ec05652ec467c3cdcaecbd7110ee117577`](https://github.com/funZX/rodent-iv/tree/315384ec05652ec467c3cdcaecbd7110ee117577).
- License at that pin: [fork `LICENSE`](https://github.com/funZX/rodent-iv/blob/315384ec05652ec467c3cdcaecbd7110ee117577/LICENSE); a copy of the GPL text is provided as [`LICENSE-Rodent-IV.txt`](LICENSE-Rodent-IV.txt). The [GNU GPL version 3 text](https://www.gnu.org/licenses/gpl-3.0.html) is also available from the Free Software Foundation.
- Provenance: the pinned commit includes the fork's tag-triggered WebAssembly release artifact job, delayed Worker UCI input handling, WASM stack sizing for deep searches, and the release-workflow env fix. Earlier merge commits `70f6fe80025c4c469ecf12ea7131909391146146` and `9b8a27b7c5ef28ffeeeff539999b34ec63478bd4` were previous integration pins.
- The earlier commit `d8f43ae76c9103f41e3d2d76186e781ab9d911c4` is the unadapted source baseline only. It is not the consumer pin.

### Corresponding source

The pinned fork source, including the fork-owned Emscripten adaptation,
Worker, and build materials, is available from the source link above. GuzGan's
app-side integration and its web packaging declarations are available in the
[GuzGan source repository](https://github.com/funZX/GuzGan), including
`src/engine/worker.rs`, `Trunk.toml`, `index.html`, and `docs/web-engine.md`.
The published site provides this notice and the fork license next to the
application. No separate Rodent fork release is published or implied by this
notice.

## Other components

GuzGan-authored code is licensed under MIT as described by the root
[`LICENSE`](LICENSE). The project also uses `shakmaty`, which is licensed
GPL-3.0-or-later. The application embeds DejaVu Sans Bold; its license notice
is provided as [`LICENSE-DejaVu.txt`](LICENSE-DejaVu.txt). See the project
README for a general licensing note.
