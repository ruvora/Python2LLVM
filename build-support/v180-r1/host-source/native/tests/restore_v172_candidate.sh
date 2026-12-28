#!/bin/sh
set -eu

source=$1
baseline=$2
output=$3
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
test "$(uname -m)" = x86_64
test "$(ls /sys/class/net)" = lo
test "$(wc -l </proc/net/route)" = 1
test "$(llvm-config-19 --version)" = 19.1.7
test "$(rustc -V | cut -d' ' -f2)" = 1.100.1

mkdir "$work/source" "$work/restored" "$work/cargo-home" "$output/offline"
mkdir -p "$work/source/native" "$work/source/compiler/src"
cp -a "$source/native/src" "$source/native/bridge" "$source/native/Cargo.toml" \
    "$source/native/Cargo.lock" "$source/native/build.rs" "$work/source/native/"
cp "$source/compiler/src/parsing.rs" "$source/compiler/src/parsing_depth.rs" "$work/source/compiler/src/"
cp -a "$baseline/source/web-compat-core" "$baseline/source/web-compat-runtime" "$work/source/"
(cd "$work/source" && find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS)
tar --sort=name -czf "$output/offline/source.tar.gz" -C "$work/source" .
sha256sum "$output/offline/source.tar.gz" > "$output/offline/source.tar.gz.sha256"
tar -xzf "$output/offline/source.tar.gz" -C "$work/restored"
(cd "$work/restored" && sha256sum --quiet -c SHA256SUMS)
cp "$work/restored/SHA256SUMS" "$output/offline/source-files.sha256"

export CARGO_HOME="$work/cargo-home"
export CARGO_TARGET_DIR="$work/target"
export CARGO_NET_OFFLINE=true
export PYTHONDONTWRITEBYTECODE=1
cp -a "$baseline/cargo-registry" "$CARGO_HOME/registry"
(
    echo "Linux x86-64; loopback only; no external routes"
    rustc -Vv
    llvm-config-19 --version
    cargo build --offline --locked --release --manifest-path "$work/restored/native/Cargo.toml"
    cargo test --offline --locked --release --lib --manifest-path "$work/restored/native/Cargo.toml"
    cargo build --offline --locked --release --manifest-path "$work/restored/native/bridge/Cargo.toml"
    cargo test --offline --locked --release --manifest-path "$work/restored/native/bridge/Cargo.toml"
) > "$output/offline/rebuild.log" 2>&1
compiler="$CARGO_TARGET_DIR/release/pyrustc-native"
bridge="$CARGO_TARGET_DIR/release/libpyrustc_native_bridge.a"
test "$("$compiler" --version)" = "$("$output/pyrustc-native" --version)"
python3 "$source/native/tests/restore_v172_candidate.py" "$compiler" "$bridge" \
    "$output/bench-build" "$work/executables" > "$output/offline/executables.json"
(
    cd "$baseline"
    python3 -c 'from pathlib import Path; import runpy, sys
api = runpy.run_path("verify/replay_v169.py")
restored, bridge, output = map(Path, sys.argv[1:])
api["verify_bridge"](Path("bin/pyrustc-native").resolve(), restored, bridge, output)
print("ABI 1 and 16/16 signed i64 round trips passed")' "$compiler" "$bridge" "$work/bridge"
) > "$output/offline/abi.log"
echo "V172 candidate offline source restore verified"
