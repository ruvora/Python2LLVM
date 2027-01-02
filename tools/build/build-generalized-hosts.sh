#!/usr/bin/env bash
# A single Native service runtime built for separate statically linked capability sets.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
out=$(realpath -m -- "${1:?expected the archive output directory}")
target=$(realpath -m -- "${2:?expected the Cargo target directory}")
shift 2
options=("$@")
mkdir -p "$out"
build() {
    local feature=$1 archive=$2 lto=$3
    CARGO_PROFILE_RELEASE_LTO="$lto" CARGO_PROFILE_RELEASE_OPT_LEVEL=3 \
        cargo +nightly-2026-12-03 rustc --locked --release --target-dir "$target" \
        --no-default-features --features "$feature" --manifest-path "$root/crates/native/Cargo.toml" \
        --lib --crate-type staticlib "${options[@]}"
    install -m 644 "$target/release/libpyrustc_native.a" "$out/$archive"
}
build service-runtime-http generalized-http.a fat
build service-runtime-io generalized-io.a thin
build service-runtime-http-client generalized-http-client.a thin
if [[ ${PYRUSTC_PG_RELEASE:-0} == 1 ]]; then
    bash "$root/tools/build/build-postgresql-release.sh" "$out" "$target/postgresql-release" "${options[@]}"
else
    build service-runtime generalized.a thin
fi
build service-runtime-tls generalized-postgresql-tls.a thin
