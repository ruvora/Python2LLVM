#!/bin/bash
set -euo pipefail
root=${PYRUSTC_R1_ROOT:-/build/v140-r1}
export CARGO_NET_OFFLINE=true
export LLVM_SYS_191_PREFIX=/usr/lib/llvm-19
export CARGO_TARGET_DIR="$root/target"
approved=/build/v130-r1/candidate
mkdir -p "$root"
CARGO_TARGET_DIR="$root/legacy-target" PYRUSTC_V180_HOST_STAGE="$root/legacy-stage" \
    bash tools/build/build-service-hosts.sh "$root/legacy"
hosts="$root/generalized-hosts"
PYRUSTC_PG_RELEASE=1 bash tools/build/build-generalized-hosts.sh "$hosts" "$root/host-target"
cargo +nightly-2026-12-03 build --offline --locked --release \
    --manifest-path crates/native/Cargo.toml --bin pyrustc-native
common=(--engine "$CARGO_TARGET_DIR/release/pyrustc-native"
    --llvm /usr/lib/llvm-19/lib/libLLVM.so.19.1 --service-workspace .
    --service-hosts "$root/legacy" --generalized-service-host "$hosts/generalized.a"
    --generalized-http-host "$hosts/generalized-http.a" --generalized-io-host "$hosts/generalized-io.a"
    --postgresql-linker "$hosts/relr-linker")
mkdir -p "$root/candidate"
python3 -B tools/packaging/make-bundle.py "${common[@]}" --out "$root/candidate/native" --version v1.4.0
python3 -B tools/packaging/make-bundle.py "${common[@]}" --out "$root/candidate/hybrid" --version v1.4.0-hybrid \
    --hybrid-from-bundle "$approved/hybrid"
apps=(a7a a7b stock-2048 stock-4096 a8a a8b parcel)
if [[ -f "$root/postgresql-app/pyrustc.toml" ]]; then
    apps+=(postgresql)
fi
outputs=()
for flavor in native hybrid; do
    "$root/candidate/$flavor/install.sh" --prefix "$root/installed-$flavor"
    for app in "${apps[@]}"; do
        project="/build/v110-r1/apps/$app/pyrustc.toml"
        if [[ "$app" == postgresql ]]; then
            project="$root/postgresql-app/pyrustc.toml"
        fi
        "$root/installed-$flavor/bin/pyrustc" build --project "$project" -o "$root/candidate/$app-$flavor"
        outputs+=("$app-$flavor")
        if [[ "$flavor" == hybrid ]]; then
            cmp "$root/candidate/$app-native" "$root/candidate/$app-hybrid"
        fi
    done
done
(cd "$root/candidate"; sha256sum "${outputs[@]}" \
    {native,hybrid}/payload/{bin/pyrustc-native,release.json,lib/libLLVM.so.19.1,service/{generalized,generalized-http,generalized-io,composed}.a,service/linker/ld.lld,service/lib/libLLVM.so.23.1-rust-1.102.0-nightly}) \
    | tee "$root/candidate.sha256"
