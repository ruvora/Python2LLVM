#!/bin/sh
set -eu
export RUST_TEST_THREADS=${RUST_TEST_THREADS:-2}
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
sh scripts/cargo.sh test -p pyrustc-web-runtime -p pyrustc-web-compat-server --locked
sh scripts/cargo.sh test -p pyrustc-web-compat-runtime --locked
sh scripts/cargo.sh test -p pyrustc --example write_web_notices --locked
sh scripts/cargo.sh test -p pyrustc --test compat_server --test compat_imports --locked
ldd /out/compat-server-app > /out/compat-server-dependencies.txt
if grep -E 'libpython|rustc_driver|not found' /out/compat-server-dependencies.txt; then
    echo 'unexpected native HTTP application dependency' >&2
    exit 1
fi
echo 'Native ASGI/WSGI bridge verified; original framework execution remains a separate gate.'
