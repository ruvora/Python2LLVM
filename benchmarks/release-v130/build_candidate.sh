set -euo pipefail
root=/build/v130-r1
approved=/build/v130-a4/python2llvm-v1.2.0-linux-x86_64
mkdir -p "$root"
CARGO_TARGET_DIR="$root/legacy-target" PYRUSTC_V180_HOST_STAGE="$root/legacy-stage"     bash tools/build/build-service-hosts.sh "$root/legacy"
CARGO_PROFILE_RELEASE_LTO=thin cargo +nightly-2026-12-03 rustc --offline --locked --release     --target-dir "$root/host-target" --no-default-features --features service-runtime     --manifest-path crates/native/Cargo.toml --lib --crate-type staticlib
cargo +nightly-2026-12-03 build --offline --locked --release     --manifest-path crates/native/Cargo.toml --bin pyrustc-native
common=(--engine "$CARGO_TARGET_DIR/release/pyrustc-native"     --llvm /usr/lib/llvm-19/lib/libLLVM.so.19.1 --service-workspace .     --service-hosts "$root/legacy"     --generalized-service-host "$root/host-target/release/libpyrustc_native.a")
mkdir -p "$root/candidate"
python3 -B tools/packaging/make-bundle.py "${common[@]}" --out "$root/candidate/native" --version v1.3.0
python3 -B tools/packaging/make-bundle.py "${common[@]}" --out "$root/candidate/hybrid" --version v1.3.0-hybrid     --hybrid-from-bundle "$approved/install/hybrid"
for flavor in native hybrid; do
    "$root/candidate/$flavor/install.sh" --prefix "$root/installed-$flavor"
    for app in a7a a7b stock-2048 stock-4096 a8a a8b parcel; do
        "$root/installed-$flavor/bin/pyrustc" build             --project "/build/v110-r1/apps/$app/pyrustc.toml" -o "$root/candidate/$app-$flavor"
        if [[ "$flavor" == hybrid ]]; then
            cmp "$root/candidate/$app-native" "$root/candidate/$app-hybrid"
        fi
    done
done
(cd "$root/candidate"; sha256sum {a7a,a7b,stock-2048,stock-4096,a8a,a8b,parcel}-{native,hybrid}     {native,hybrid}/payload/{bin/pyrustc-native,release.json,service/{generalized,composed}.a})     | tee /out/candidate.sha256
