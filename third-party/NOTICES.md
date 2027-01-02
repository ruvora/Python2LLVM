# Python2LLVM third-party notices

[v1.1.0 Native engine and HTTP host supplement](v1.1.0/README.md) lists the additional bundled Rust dependencies and the relinking inputs.

Third-party components retain their upstream terms. Use the dependency and license inventory for the particular profile and artifact being distributed.

| Area | Notice or inventory in this tree |
| --- | --- |
| Native parser and Unicode dependencies | [Native notice supplements](native-notices/README.md) and the [Native Cargo lock](../crates/native/Cargo.lock) |
| Pydantic-based compatibility adaptations | [Upstream MIT notice](pydantic-port/UPSTREAM-LICENSE) and [adaptation record](pydantic-port/README.md) |
| Locked Python web packages | [Requirements and provenance](../tools/build-support/python/locks/windows-cpython314/) and [upstream notices](../tools/build-support/python/locks/windows-cpython314/licenses/) |
| Unicode tables and generated data | [Unicode License v3](unicode/Unicode-3.0.txt) and [data provenance](unicode/) |
| `gcd` 0.1.0 integration fixture | [Upstream notice](../crates/compiler/tests/fixtures/integration/gcd/LICENSE) and [adaptation provenance](../crates/compiler/tests/fixtures/integration/gcd/PROVENANCE.json) |
| Rust dependencies | `third-party/LICENSE-INVENTORY.json` records the 206 locked registry entries and the available notices. See the [workspace Cargo lock](../Cargo.lock). |
| Bundled Debian LLVM 19.1.7 and Hybrid nightly Rust | `third-party/llvm19/` and `third-party/rust-nightly/` in both release archives. |
| v1.4.0 PostgreSQL link tools | The pinned Rust nightly supplies LLD and its matching LLVM library. Their notices are in `third-party/rust-nightly/`. |
| CPython standard-library adaptations, Pydantic Core, and filetype | `third-party/bundled-portions/` in both release archives. |
| Malachite | The five locked crate sources, LGPL/GPL texts, and compiler rebuild and installation materials accompany the reviewed installer. [Malachite notice](NOTICE-MALACHITE.md) · [Release licensing record](../archive/releases/v1.0.0/licensing.md) |

The [v1.1.0 notice supplement](v1.1.0/README.md) covers locked additions for the generalized service host. [v1.3.0 offline relinking kit](relink/v1.3.0.md)

Examples copied from the V180-r1 release retain their source and configuration. Preserve the upstream license files supplied with any redistributed dependencies.
