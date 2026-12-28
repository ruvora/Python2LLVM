#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
# Build inputs and the toolchain are provided by the offline build image.
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_INCREMENTAL=0
cd "$root"
cargo build --offline --locked -p pyrustc --bin pyrustc
