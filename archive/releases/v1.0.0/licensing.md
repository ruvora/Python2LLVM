# Python2LLVM v1.0.0 licensing review

**Project MIT grant confirmed.**

## Project license

The project owner approved distribution of Python2LLVM's original code, documentation, and examples under the MIT License with the notice `Copyright (c) 2026 shinYEB`. Both the source ZIP and installer archive carry the same root [LICENSE](../../../LICENSE). Bundled third-party material retains its own terms. [OSI MIT license text](https://opensource.org/license/mit)

## Distribution inventory

Both archives carry `third-party/`, including the lockfile-derived Cargo inventory and the license texts reviewed for this release. The inventory covers 206 locked registry entries across the Native engine, compatibility workspace, and transport-host workspace. It records the evidence source for each entry. Eleven entries were checked against registry archives with the locked checksums and were absent from the frozen crate cache. A lock entry can represent a build-time or platform-specific dependency.

The bundled `libLLVM.so.19.1` in each install profile matches the Debian bookworm `libllvm19` package byte for byte. Its Debian copyright file and LLVM 19.1.7 upstream license are included. The Hybrid Rust sysroot inventory matches 330 files to the pinned Rust nightly component archives. The package also carries the archived notices for the CPython standard-library adaptations, the Pydantic Core adaptation, and the `filetype` example. [Third-party notice index](../../../third-party/NOTICES.md)

## Malachite binary redistribution

The Native and Hybrid compilers use the `LGPL-3.0-only` Malachite libraries. The Hybrid installer also carries compiled Malachite Rust libraries. The review package ships the five exact library source archives and the upstream GPL and LGPL texts. The source-based kit contains the approved compiler source, build configuration, pinned dependencies, and the procedure for rebuilding and installing a local modified compiler. These materials accompany the binaries in the same installer archive for the section 4(d)(0) distribution route. [Malachite package notice](../../../third-party/NOTICE-MALACHITE.md) · [LGPL v3 section 4](https://spdx.org/licenses/LGPL-3.0-only.html)

The review records the project-specific private security reporting contact as pending. [Security reporting](../../../.github/SECURITY.md)
