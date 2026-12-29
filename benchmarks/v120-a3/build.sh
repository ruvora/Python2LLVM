#!/bin/bash
set -euo pipefail

stage=${1:?existing v1.1.0 qualification inputs}
out=${2:?new output directory}
targets=${3:?private Cargo build directory}
source_id=${4:?source revision}
mkdir "$out"
export CARGO_NET_OFFLINE=true

toolchain=nightly-2026-12-03
rustc +"$toolchain" -Vv > "$out/toolchain.txt"
printf '%s\n' "$source_id" > "$out/source.txt"
cargo +"$toolchain" build --offline --locked --release --jobs 2 \
    --manifest-path crates/native/Cargo.toml --target-dir "$targets/engine" --bin pyrustc-native
cargo +"$toolchain" rustc --offline --locked --release --jobs 2 \
    --manifest-path crates/native/Cargo.toml --target-dir "$targets/host" \
    --no-default-features --features service-runtime --lib --crate-type staticlib

engine="$targets/engine/release/pyrustc-native"
host="$targets/host/release/libpyrustc_native.a"
python3 -B tools/packaging/make-bundle.py --out "$out/bundle" --version v1.2.0-a3-preview \
    --engine "$engine" --llvm /usr/lib/llvm-19/lib/libLLVM.so.19.1 --generalized-service-host "$host"
bash "$out/bundle/install.sh" --prefix "$out/installed"
for app in a8a a8b; do
    "$out/installed/bin/pyrustc" build --project "$stage/apps/$app/pyrustc.toml" -o "$out/$app"
done
sha256sum "$out/a8a" "$out/a8b" "$engine" "$host" > "$out/outputs.sha256"
find "$stage/apps/a8a" "$stage/apps/a8b" -type f -print0 | sort -z | xargs -0 sha256sum > "$out/inputs.sha256"
