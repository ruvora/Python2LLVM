# Python2LLVM v1.0.0 source review

**Approved input baseline V180-r1 · Linux x86-64 · pre-publication review.**

Read `README.md` for the project description. The approved installers supply the `pyrustc` command. Pair this source ZIP with `python2llvm-v1.0.0-linux-x86_64.tar.gz`. Both contain the same `RELEASE-ORIGIN.json`.

- `native/` is the exact approved `pyrustc-native` 0.176.0 source from the V180-r1 archive. The parser files in `compiler/src/` match the frozen Native parser inputs.
- `compiler/`, runtime crates, and `scripts/v180/` are the corresponding archived sources. `build-support/v180-r1/` preserves the archived transport host inputs and overlays. `SOURCE-PROVENANCE.json` maps source paths to the official archive and identifies the documentation supplied for publication.
- `examples/order-service/` and `examples/inventory-service/` are the archived apps and settings. `examples/hello/` is the separately checked guide example.
- The original V180-r1 archive contains the frozen registry cache, offline inputs and original restore layout. See [source layout and reproducibility](docs/v180-release-source.md). The previous archive-only rebuild receipt is under `release-evidence/`.

The two installer directories retain their approved internal identifiers `v180-r1` and `v180-r1-hybrid`. `v1.0.0` is the intended public tag for this pair. The original project materials are distributed under the [MIT License](LICENSE). See `third-party/` for the collected notices and the [public licensing record](docs/release-1.0.0/licensing.md).
