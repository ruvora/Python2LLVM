# Python2LLVM v1.0.0 third-party distribution materials

See the [third-party notice index](NOTICES.md) for the current source tree.

`LICENSE-INVENTORY.json` records the pinned Cargo dependencies and the LLVM and Rust component matches. It distinguishes the frozen cache, pinned upstream notices and crate archives matched to lockfile checksums outside the cache.

- `cargo/` and `upstream/` contain the reviewed crate notices.
- `llvm19/` contains the Debian bookworm copyright file and LLVM 19.1.7 notice.
- `rust-nightly/` contains the pinned Rust sysroot component notices.
- `bundled-portions/` contains the archived CPython, Pydantic Core, and filetype notices.
- [Malachite notice](NOTICE-MALACHITE.md) identifies the LGPL/GPL texts, the five locked Malachite source archives, and the accompanying [relinking kit](relink/README.md).
