#!/bin/bash
set -euo pipefail

stage=${1:?existing qualified input directory}
out=${2:?new candidate directory}
source_id=${3:?candidate source revision}
build=${4:?separate Cargo target directory}
cd /source
mkdir "$out"
export CARGO_NET_OFFLINE=true
export LLVM_SYS_191_PREFIX=/usr/lib/llvm-19
toolchain=nightly-2026-12-03
rustc +"$toolchain" -Vv | tee "$out/toolchain.txt"
cargo +"$toolchain" build --offline --locked --release --jobs 2     --manifest-path crates/native/Cargo.toml --target-dir "$build/engine" --bin pyrustc-native
cargo +"$toolchain" rustc --offline --locked --release --jobs 2     --manifest-path crates/native/Cargo.toml --target-dir "$build/host"     --no-default-features --features service-runtime --lib --crate-type staticlib
python -B tools/packaging/make-bundle.py --out "$out/bundle" --version v1.1.0-r1-stabilized     --engine "$build/engine/release/pyrustc-native" --llvm /usr/lib/x86_64-linux-gnu/libLLVM.so.19.1     --service-workspace . --service-hosts "$stage/v180/pyrustc-v180/install/native/payload/service"     --generalized-service-host "$build/host/release/libpyrustc_native.a"
bash "$out/bundle/install.sh" --prefix "$out/installed"
for app in a7a a7b stock-2048 stock-4096 a8a a8b parcel; do
    "$out/installed/bin/pyrustc" build --project "$stage/apps/$app/pyrustc.toml" -o "$out/$app"
done
PYTHONPATH=benchmarks/release-v110 python -B - "$stage" "$out" "$source_id" <<'PYTHON'
from pathlib import Path
import sys

from harness import digest, dump

stage, out = map(Path, sys.argv[1:3])
apps = ("a7a", "a7b", "stock-2048", "stock-4096", "a8a", "a8b", "parcel")
installed = (out / "installed/bin/pyrustc").resolve().parent
binaries = {name: {"path": name, "sha256": digest(out / name),
                   "previous": digest(stage / name),
                   "project": {str(file.relative_to(stage / "apps" / name)): digest(file)
                               for file in sorted((stage / "apps" / name).rglob("*")) if file.is_file()}}
            for name in apps}
dump(out / "freeze.json",
     {"source_revision": sys.argv[3], "compiler": digest(installed / "bin/pyrustc-native"),
      "common_host": digest(installed / "service/generalized.a"),
      "bundle_manifest": digest(installed / "release.json"), "binaries": binaries})
PYTHON
