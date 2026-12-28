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
baseline=$root/target/native-v179/r1/frozen-inputs
parent=$root/target/native-v178/r178-release/pyrustc-v178
if [[ -n ${PYRUSTC_V180_HOST_STAGE:-} ]]; then
    stage=$(realpath -m -- "$PYRUSTC_V180_HOST_STAGE")
    mkdir -- "$stage"
else
    stage=$(mktemp -d)
    trap 'rm -rf -- "$stage"' EXIT
fi

mkdir -p "$stage/source" "$stage/cargo" "$output"
cp -a "$parent/app/host-source/." "$stage/source/"
cp -a "$parent/build-deps/cargo/web/registry" "$stage/cargo/registry"
cp "$baseline/native_http_stream.rs" "$stage/source/web-runtime/src/"
cp "$root/web-runtime/src/lib.rs" "$root/web-runtime/src/transport.rs" "$stage/source/web-runtime/src/"
cp "$root/scripts/build-v178-http-host.sh" "$stage/source/scripts/"

export CARGO_HOME="$stage/cargo"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$stage/target}
export RUSTC_BOOTSTRAP=1
cd "$stage/source"
bash scripts/build-v178-http-host.sh "$output/composed.a" --a7a "${host_flags[@]}"
bash scripts/build-v178-http-host.sh "$output/inventory.a" --stock "${host_flags[@]}"
