# V180-r1 source layout and reproducibility

The Python2LLVM v1.0.0 source archive places the approved V180-r1 implementation at the repository paths recorded by the [`v1.0.0` tag](https://github.com/ruvora/Python2LLVM/tree/v1.0.0). The README, white paper, public guides, and graphics are publication overlays. V181 measurements cited in the guides are identified by version.

| Public path | Approved source |
| --- | --- |
| `native/` | `sources/repo/target/native-v179/r1/frozen-inputs/native/` |
| `compiler/`, `runtime/`, `web-*/`, `scripts/v180/` | Their paths in `sources/repo/` |
| `build-support/v180-r1/host-source/` | Archived V178 host source used for the V180 transport host build |
| `build-support/v180-r1/native_http_stream.rs` | Frozen stream overlay applied by the V180 host build |
| `examples/order-service/` and `examples/inventory-service/` | Archived `projects/fastapi_reference/` and `projects/stock_reservation/` |

With the documented LLVM 19.1.7 build environment and dependencies, the Native engine's locked Cargo entry point is `cargo build --locked --release --manifest-path native/Cargo.toml --bin pyrustc-native`. See the [install and build guide](../../../docs/guides/getting-started.md) for compiling an application with the packaged CLI.

The approved offline rebuild used the original `pyrustc-v180-linux-x86_64.tar.gz` archive, the frozen registry caches and pinned build images, and its archived `sources/repo/scripts/v180/restore-r1.sh` in the original layout. That rebuild recorded identical Native compiler bytes, 2/2 host archives, 721/721 Hybrid compiler and dependency files, and 5/5 application ELFs. The review ZIP contains selected source and evidence. The full offline cache and run-level evidence remain in the official archive.

`RELEASE-ORIGIN.json` is shared with the installer. `SOURCE-PROVENANCE.json` identifies the archived source for each imported file and records publication overlays. The review compares the files with the approval record and checks the installer payload's contents and modes.
