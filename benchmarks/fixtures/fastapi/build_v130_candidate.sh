#!/usr/bin/env bash
# Build the a4 preview bundles from locked, locally available inputs.
set -euo pipefail
out=$(realpath -m -- "${1:?expected the candidate output directory}")
approved=$(realpath -- "${2:?expected the v1.2.0 install directory}")
legacy=$(realpath -- "${3:?expected the newly built Legacy archives}")
target=$(realpath -m -- "${CARGO_TARGET_DIR:-$out/target}")
export CARGO_NET_OFFLINE=true LLVM_SYS_191_PREFIX=/usr/lib/llvm-19
cargo +nightly-2026-12-03 build --offline --locked --release --target-dir "$target" \
    --manifest-path crates/native/Cargo.toml --bin pyrustc-native
CARGO_PROFILE_RELEASE_LTO=thin cargo +nightly-2026-12-03 rustc \
    --offline --locked --release --target-dir "${A4_HOST_TARGET_DIR:-$target/host}" \
    --no-default-features --features service-runtime --manifest-path crates/native/Cargo.toml --lib --crate-type staticlib

common=(--engine "$target/release/pyrustc-native" --llvm /usr/lib/llvm-19/lib/libLLVM.so.19.1
    --service-workspace . --service-hosts "$legacy"
    --generalized-service-host "${A4_HOST_TARGET_DIR:-$target/host}/release/libpyrustc_native.a")
mkdir -p "$out"
python -B tools/packaging/make-bundle.py "${common[@]}" --out "$out/native" --version v1.3.0-a4-preview
python -B tools/packaging/make-bundle.py "${common[@]}" --out "$out/hybrid" --version v1.3.0-a4-preview-hybrid \
    --hybrid-from-bundle "$approved/hybrid"
