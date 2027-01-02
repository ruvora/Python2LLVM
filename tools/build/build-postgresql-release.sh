#!/usr/bin/env bash
# Rebuild the qualified PostgreSQL host and prepare its matching ELF linker.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
out=$(realpath -m -- "${1:?expected the host output directory}")
target=$(realpath -m -- "${2:?expected the Cargo target directory}")
shift 2

toolchain=nightly-2026-12-03
# Cargo incorporates RUSTFLAGS into archive member names. Keep the path from
# the qualification build so the final ELF can be reproduced byte for byte.
profile=/build/v140-pg-tcp-profile/host.profdata
profile_sha=44e835982e4e5cac7ae5db08187a264bd90f812c8991008e9b9c53bbf529821f
verify() {
    printf '%s  %s\n' "$1" "$2" | sha256sum --check --quiet
}
if [[ ! -e "$profile" ]]; then
    mkdir -p "$(dirname -- "$profile")"
    stage=$(mktemp "$profile.XXXXXX")
    trap 'rm -f -- "$stage"' EXIT
    gzip -dc "$root/tools/build-support/v140-r1/postgresql.profdata.gz" > "$stage"
    verify "$profile_sha" "$stage"
    if ! ln -- "$stage" "$profile" && [[ ! -f "$profile" ]]; then
        exit 1
    fi
fi
verify "$profile_sha" "$profile"

sysroot=$(rustc +"$toolchain" --print sysroot)
lld="$sysroot/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld"
llvm="$sysroot/lib/libLLVM.so.23.1-rust-1.102.0-nightly"
verify 24bf815c685fff79cc3feb17f90e1630981ec54b7127bb1d9a90c501e0480bd1 "$lld"
verify 8d04ae92ca05f84d96e53f19420f8548298bf311ada8c5005029091121fcbc3c "$llvm"

export CARGO_PROFILE_RELEASE_LTO=fat
export RUSTFLAGS="-Cprofile-use=$profile -Cllvm-args=-enable-split-machine-functions -Cllvm-args=-pgso-lwss-only=false -Cllvm-args=-inline-threshold=25"
cargo +"$toolchain" rustc --locked --offline --release --target-dir "$target" \
    --manifest-path "$root/crates/native/Cargo.toml" --no-default-features --features service-runtime \
    --lib --crate-type staticlib "$@"

mkdir -p "$out/relr-linker"
install -m 644 "$target/release/libpyrustc_native.a" "$out/generalized.a"
install -m 755 "$lld" "$out/relr-linker/ld.lld"
install -m 644 "$llvm" "$out/relr-linker/${llvm##*/}"
