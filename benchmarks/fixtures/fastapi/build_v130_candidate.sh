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
hosts="$out/hosts"
bash tools/build/build-generalized-hosts.sh "$hosts" "${A4_HOST_TARGET_DIR:-$target/host}"

common=(--engine "$target/release/pyrustc-native" --llvm /usr/lib/llvm-19/lib/libLLVM.so.19.1
    --service-workspace . --service-hosts "$legacy"
    --generalized-service-host "$hosts/generalized.a"
    --generalized-http-host "$hosts/generalized-http.a"
    --generalized-io-host "$hosts/generalized-io.a"
    --generalized-http-client-host "$hosts/generalized-http-client.a"
    --generalized-postgresql-tls-host "$hosts/generalized-postgresql-tls.a")
if [[ ${PYRUSTC_PG_RELEASE:-0} == 1 ]]; then
    common+=(--postgresql-linker "$hosts/relr-linker")
fi
mkdir -p "$out"
python -B tools/packaging/make-bundle.py "${common[@]}" --out "$out/native" --version v1.3.0-a4-preview
python -B tools/packaging/make-bundle.py "${common[@]}" --out "$out/hybrid" --version v1.3.0-a4-preview-hybrid \
    --hybrid-from-bundle "$approved/hybrid"
