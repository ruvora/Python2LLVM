# Python2LLVM third-party notices

Third-party components retain their upstream terms. Use the dependency and license inventory for the particular profile and artifact being distributed.

| Area | Notice or inventory in this tree |
| --- | --- |
| Native parser and Unicode dependencies | [Native notice supplements](compat/web/native-notices/README.md) and the [Native Cargo lock](native/Cargo.lock) |
| Pydantic-based compatibility adaptations | [Upstream MIT notice](compat/web/pydantic-port/UPSTREAM-LICENSE) and [adaptation record](compat/web/pydantic-port/README.md) |
| Locked Python web packages | [Requirements and provenance](compat/web/locks/windows-cpython314/) and [upstream notices](compat/web/locks/windows-cpython314/licenses/) |
| Rust dependencies | `third-party/LICENSE-INVENTORY.json` records the 206 locked registry entries and the available notices. See the [workspace Cargo lock](Cargo.lock). |
| Bundled Debian LLVM 19.1.7 and Hybrid nightly Rust | `third-party/llvm19/` and `third-party/rust-nightly/` in both release archives. |
| CPython standard-library adaptations, Pydantic Core, and filetype | `third-party/bundled-portions/` in both release archives. |
| Malachite | The five locked crate sources, LGPL/GPL texts, and compiler rebuild and installation materials accompany the reviewed installer. [Malachite notice](third-party/NOTICE-MALACHITE.md) · [Release licensing record](docs/release-1.0.0/licensing.md) |

Examples copied from the V180-r1 release retain their source and configuration. Preserve the upstream license files supplied with any redistributed dependencies.
