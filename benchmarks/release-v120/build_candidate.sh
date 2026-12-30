#!/bin/bash
# Build the seven established service artifacts with offline inputs.
set -euo pipefail

prior=${1:?v1.1.0 qualification input directory}
approved=${2:?verified v1.1.0 Native installer directory}
out=${3:?new candidate directory}
targets=${4:?private Cargo target directory}
revision=${5:?candidate source revision}
mkdir "$out"
export CARGO_NET_OFFLINE=true PYTHONDONTWRITEBYTECODE=1
export LLVM_SYS_191_PREFIX=/usr/lib/llvm-19

toolchain=nightly-2026-12-03
rustc +"$toolchain" -Vv > "$out/toolchain.txt"
cargo +"$toolchain" build --offline --locked --release --jobs 2 \
    --manifest-path crates/native/Cargo.toml --target-dir "$targets/engine" --bin pyrustc-native
# Optimize across crate boundaries in the generalized host only.
CARGO_PROFILE_RELEASE_LTO=thin cargo +"$toolchain" rustc --offline --locked --release --jobs 2 \
    --manifest-path crates/native/Cargo.toml --target-dir "$targets/host" \
    --no-default-features --features service-runtime --lib --crate-type staticlib
python3 -B tools/packaging/make-bundle.py --out "$out/bundle" --version v1.2.0 \
    --engine "$targets/engine/release/pyrustc-native" --llvm /usr/lib/llvm-19/lib/libLLVM.so.19.1 \
    --service-workspace . --service-hosts "$approved/payload/service" \
    --generalized-service-host "$targets/host/release/libpyrustc_native.a"
bash "$out/bundle/install.sh" --prefix "$out/installed"
for app in a7a a7b stock-2048 stock-4096 a8a a8b parcel; do
    "$out/installed/bin/pyrustc" build --project "$prior/apps/$app/pyrustc.toml" -o "$out/$app"
done
sha256sum "$out"/{a7a,a7b,stock-2048,stock-4096,a8a,a8b,parcel} \
    "$out/bundle/payload"/{bin/pyrustc-native,service/generalized.a,service/composed.a,release.json} > "$out/outputs.sha256"

PYTHONPATH=benchmarks/release-v110 python3 -B - "$prior" "$out" "$revision" <<'PY'
from pathlib import Path
import sys

from harness import digest, dump, load

prior, out = map(Path, sys.argv[1:3])
previous = load(prior / "s13-final/freeze.json")
payload = out / "bundle/payload"
binaries = {}
for app, original in previous["binaries"].items():
    source = prior / "apps" / app
    inputs = {name: digest(source / name) for name in original["project"]}
    assert inputs == original["project"], app
    assert digest(prior / "s13-final" / app) == original["sha256"], app
    binaries[app] = {
        "path": app, "sha256": digest(out / app),
        "against_v110_sha256": original["sha256"], "project": inputs,
    }
dump(out / "freeze.json", {
    "source_revision": sys.argv[3], "compiler": digest(payload / "bin/pyrustc-native"),
    "common_host": digest(payload / "service/generalized.a"),
    "legacy_host": digest(payload / "service/composed.a"),
    "llvm": digest(payload / "lib/libLLVM.so.19.1"),
    "bundle_manifest": digest(payload / "release.json"), "binaries": binaries,
})
PY
