# Developer tools

| Path | Role |
| --- | --- |
| [`build/`](build/) | Hybrid compiler and HTTP host builds |
| [`packaging/`](packaging/) | Public CLI, installer, and bundle assembly |
| [`validation/`](validation/) | Build and execute the examples with an installed CLI |
| [`build-support/`](build-support/) | Frozen V180 transport inputs and pinned Python dependencies |

## Build the two compiler workspaces

Use Debian 12 Linux x86-64 with LLVM 19.1.7 development files, C/GNU linker tools, and Python 3.11. The Native compiler has its own workspace and lock file. The root workspace drives the Hybrid compiler, shared runtimes, and SDK example. The pinned Linux toolchains are shown in the [relinking Dockerfile](../third-party/relink/Dockerfile).

Run the following from the repository root. The `cargo fetch` steps prepare a registry cache for subsequent offline builds. An existing cache with the same locked inputs can be used directly.

```sh
cargo +1.100.1 fetch --locked --manifest-path crates/native/Cargo.toml
cargo +nightly-2026-12-03 fetch --locked
cargo +nightly-2026-12-03 fetch --locked \
  --manifest-path tools/build-support/v180-r1/host-source/Cargo.toml

LLVM_SYS_191_PREFIX=/usr/lib/llvm-19 CARGO_TARGET_DIR="$PWD/target/native" \
  cargo +1.100.1 build --offline --locked --release \
    --manifest-path crates/native/Cargo.toml --bin pyrustc-native
CARGO_TARGET_DIR="$PWD/target/hybrid" bash tools/build/build-hybrid-compiler.sh
bash tools/build/build-service-hosts.sh target/service-hosts
```

## Bundle and check the result

From the same repository root, assemble an installer using the built compiler and host files. The runtime LLVM library path below is for the documented Debian packages. The two `--hybrid-*` options include the Hybrid compiler and its build inputs in the installer.

```sh
python3 -B tools/packaging/make-bundle.py \
  --out target/layout-bundle --version v180-layout-dev \
  --engine target/native/release/pyrustc-native \
  --llvm /usr/lib/x86_64-linux-gnu/libLLVM.so.19.1 \
  --service-workspace . --service-hosts target/service-hosts \
  --hybrid-compiler target/hybrid/debug/pyrustc \
  --hybrid-sysroot "$(rustc +nightly-2026-12-03 --print sysroot)"
target/layout-bundle/install.sh --prefix "$PWD/target/layout-install"
python3 -B tools/validation/smoke-examples.py \
  target/layout-install/bin/pyrustc --hybrid --services
```

The [v1.0.0 archive](../archive/releases/v1.0.0/README.md) documents the original release inputs, paths, and restoration evidence.
