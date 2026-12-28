#!/bin/bash
# Rebuild the Native engine and host in a fresh volume from a source snapshot.
set -euo pipefail

source_archive="${1:?expected the archived source tree}"
approved="${2:?expected the frozen candidate directory}"
out=/build/v110-r1
mkdir -p /source "$out"
tar -xf "$source_archive" -C /source
cd /source
export CARGO_NET_OFFLINE=true
export LLVM_SYS_191_PREFIX=/usr/lib/llvm-19
toolchain=nightly-2026-12-03
rustc +"$toolchain" -Vv
cargo +"$toolchain" build --jobs 2 --release --offline --locked \
    --manifest-path crates/native/Cargo.toml --target-dir "$out/compiler-target" --bin pyrustc-native
cargo +"$toolchain" rustc --jobs 2 --release --offline --locked \
    --manifest-path crates/native/Cargo.toml --target-dir "$out/host-target" \
    --no-default-features --features service-runtime --lib --crate-type staticlib
{
    for artifact in compiler-target/release/pyrustc-native host-target/release/libpyrustc_native.a; do
        sha256sum "$approved/$artifact" "$out/$artifact"
        cmp "$approved/$artifact" "$out/$artifact"
    done
} | tee "$out/restoration.log"
