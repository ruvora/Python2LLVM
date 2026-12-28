# Malachite notice for Python2LLVM v1.0.0

The V180-r1 Native and Hybrid compilers use the Malachite libraries. Malachite and its use in these combined works are covered by LGPL-3.0-only. The Hybrid package also carries compiled Malachite Rust library files.

| Material | Package location |
| --- | --- |
| GNU LGPL v3 and GNU GPL v3 | [`COPYING.LESSER`](upstream/malachite/3c71c6c8a4eb3efb57caa9e609c8d35ec007cb24/COPYING.LESSER) and [`COPYING`](upstream/malachite/3c71c6c8a4eb3efb57caa9e609c8d35ec007cb24/COPYING) |
| Linked Malachite library sources | `corresponding-library-sources/` contains `malachite`, `malachite-base`, `malachite-nz`, and `malachite-q` 0.4.22 and `malachite-bigint` 0.2.3 |
| Corresponding application materials | `relink/source-inputs.tar.gz` contains the approved Native and Hybrid compiler sources, build manifests, and frozen dependency inputs |
| Rebuild and local installation | [Relinking and installation instructions](relink/README.md) |

The source-based procedure is provided for LGPL v3 section 4(d)(0). Recipients may modify the Malachite portions and reverse engineer the combined work to debug their modifications as provided by the applicable license. The instructions show how to install and execute a build containing the recipient's modified library.
