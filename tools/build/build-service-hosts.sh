#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
output=$(realpath -m -- "${1:?usage: build-service-hosts.sh OUTPUT [--sanitize]}")
shift
host_flags=()
if [[ $# -eq 1 && $1 == --sanitize ]]; then
    host_flags+=(--sanitize)
    export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu
    export RUSTFLAGS="-Zsanitizer=address -Zexternal-clangrt"
elif [[ $# -ne 0 ]]; then
    echo 'usage: build-service-hosts.sh OUTPUT [--sanitize]' >&2
    exit 2
fi
inputs=$root/tools/build-support/v180-r1
if [[ -n ${PYRUSTC_V180_HOST_STAGE:-} ]]; then
    stage=$(realpath -m -- "$PYRUSTC_V180_HOST_STAGE")
    mkdir -- "$stage"
else
    stage=$(mktemp -d)
    trap 'rm -rf -- "$stage"' EXIT
fi

mkdir -p "$stage/source" "$output"
cp -a "$inputs/host-source/." "$stage/source/"
cp "$inputs/native_http_stream.rs" "$stage/source/web-runtime/src/"
cp "$root/crates/web-runtime/src/"{lib,transport,fastapi_item,listen,service_io,native_http_a1,native_http_integrated}.rs \
    "$stage/source/web-runtime/src/"
cp "$root/crates/web-runtime/native-http/"{http_a3_entry,http_a5_a7a}.c \
    "$stage/source/web-runtime/native-http/"
cp "$inputs/build-v178-http-host.sh" "$stage/source/scripts/"

export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$stage/target}
export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-nightly-2026-12-03}
export RUSTC_BOOTSTRAP=1
cd "$stage/source"
bash scripts/build-v178-http-host.sh "$output/composed.a" --a7a "${host_flags[@]}"
bash scripts/build-v178-http-host.sh "$output/inventory.a" --stock "${host_flags[@]}"
