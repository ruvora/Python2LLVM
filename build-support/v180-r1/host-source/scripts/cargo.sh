#!/bin/sh
set -eu

# The repository's historical rust-toolchain.toml names the Windows host.
# An explicit dated channel selects the same snapshot for this native host.
pyrustc_toolchain=nightly-2026-12-03
pyrustc_sysroot=$(rustc +"$pyrustc_toolchain" --print sysroot)
export LD_LIBRARY_PATH="$pyrustc_sysroot/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec cargo +"$pyrustc_toolchain" "$@"
