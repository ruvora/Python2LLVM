#!/bin/sh
set -eu

pyrustc_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$pyrustc_root"
pyrustc_compiler=${PYRUSTC_COMPILER:-"$pyrustc_root/target/release/pyrustc"}
pyrustc_artifacts=${PYRUSTC_LINUX_ARTIFACT_DIR:-"$pyrustc_root/target/linux-verification"}
mkdir -p "$pyrustc_artifacts"

sh scripts/cargo.sh test -p pyrustc --lib platform::tests --locked
sh scripts/cargo.sh test -p pyrustc --test web_http --locked
sh scripts/cargo.sh test -p pyrustc-web-db --locked
sh scripts/cargo.sh test -p pyrustc --test web_db --test sdk_bindings --locked
sh scripts/cargo.sh test -p pyrustc --test package_sources --test compat_codegen --locked
sh scripts/cargo.sh test -p pyrustc-web-compat-runtime --locked
"$pyrustc_compiler" check examples/choose_max.py
"$pyrustc_compiler" build examples/choose_max.py -O
test -x dist/choose_max
test ! -e dist/choose_max.exe
test "$(env -i PATH=/nonexistent "$pyrustc_root/dist/choose_max")" = 7

cat > "$pyrustc_artifacts/bytes.py" <<'PY'
from typing import Callable
value: bytes = b'\x00\xff'
print(len(value), value[0], value[-1], value[::-1], value == b'\x00\xff')
print("한".encode().decode())
invalid: bytes = b'a\xe2\x82'
decoder: Callable[[], str] = invalid.decode
try:
    print(decoder())
except UnicodeError as error:
    print(type(error).__name__, error.start, error.end, error.object)
PY
pyrustc_expected=$(cat <<'OUTPUT'
2 0 255 b'\xff\x00' True
한
UnicodeDecodeError 1 3 b'a\xe2\x82'
OUTPUT
)
for pyrustc_mode in debug optimized; do
    if test "$pyrustc_mode" = optimized; then
        "$pyrustc_compiler" build "$pyrustc_artifacts/bytes.py" -O -o "$pyrustc_artifacts/bytes-$pyrustc_mode"
    else
        "$pyrustc_compiler" build "$pyrustc_artifacts/bytes.py" -o "$pyrustc_artifacts/bytes-$pyrustc_mode"
    fi
    test "$(env -i PATH=/nonexistent "$pyrustc_artifacts/bytes-$pyrustc_mode")" = "$pyrustc_expected"
done

"$pyrustc_compiler" build examples/integration/main.py -O -o "$pyrustc_artifacts/integration"
pyrustc_expected=$(cat <<'OUTPUT'
thread 6 [6] True
stream 1 7
return 9
closure 7 9
async [6, 6] 11.0
events ['enter', 'throw', 'generator-finally', 'exit', 'async-enter', 'cancel-clean', 'cancel', 'async-exit']
OUTPUT
)
test "$(printf '0\n' | env -i PATH=/nonexistent "$pyrustc_artifacts/integration")" = "$pyrustc_expected"
pyrustc_expected=$(cat <<'OUTPUT'
thread 6 [6] True
stream 1 7
return 9
closure 7 9
async [6, 6] 11.0
events ['enter', 'native-error', 'throw', 'generator-finally', 'exit', 'async-enter', 'cancel-clean', 'cancel', 'async-exit']
OUTPUT
)
test "$(printf '1\n' | env -i PATH=/nonexistent "$pyrustc_artifacts/integration")" = "$pyrustc_expected"

for pyrustc_binary in "$pyrustc_artifacts/bytes-optimized" "$pyrustc_artifacts/integration"; do
    pyrustc_dependencies=$(ldd "$pyrustc_binary")
    printf '%s\n' "$pyrustc_dependencies" > "$pyrustc_binary.dependencies.txt"
    case "$pyrustc_dependencies" in
        *libpython*|*rustc_driver*|*'not found'*)
            printf 'unexpected application dependency: %s\n' "$pyrustc_dependencies" >&2
            exit 1
            ;;
    esac
done
printf 'Linux GNU platform, binary bytes, native SDK and isolated app execution verified.\n'
