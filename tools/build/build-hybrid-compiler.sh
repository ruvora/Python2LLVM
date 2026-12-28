#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
# Use the caller's Cargo registry cache for the locked offline build.
export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-nightly-2026-12-03}
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_INCREMENTAL=0
cd "$root"
cargo build --offline --locked -p pyrustc --bin pyrustc
