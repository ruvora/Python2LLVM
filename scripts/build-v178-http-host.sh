#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
output=${1:?usage: bash scripts/build-v178-http-host.sh ARCHIVE [--sanitize] [--scoped|--stock|--context|--order|--two|--headers|--stream|--protected|--lookups|--lifetime|--a7a]}
shift
flags=(-std=c11 -O2 -Wall -Wextra -Werror -fPIC)
entries=(pyr_http_frame http_a1_entry)
record_lists=false
for option in "$@"; do
    case $option in
        --sanitize) flags+=(-fsanitize=address,undefined -fno-omit-frame-pointer) ;;
        --scoped) entries=(http_a2_entry pyr_http_frame) ;;
        --stock) entries=(http_a3_entry); record_lists=true ;;
        --context) entries=(http_a3_context pyr_http_frame) ;;
        --order) entries=(http_a3_order); record_lists=true ;;
        --two) entries=(http_a3_two pyr_http_frame) ;;
        --headers) entries=(http_a4_headers) ;;
        --stream) entries=(http_a4_stream pyr_http_frame) ;;
        --protected) entries=(http_a5_protected) ;;
        --lookups) entries=(http_a5_lookups) ;;
        --lifetime) entries=(http_a5_lifetime pyr_http_frame) ;;
        --a7a) entries=(http_a5_a7a http_a3_context http_a3_order http_a4_headers http_a4_stream http_a5_protected http_a5_lookups http_a5_lifetime pyr_http_frame)
               flags+=(-DPYR_HTTP_COMPONENT); record_lists=true ;;
        *) echo "unknown host build option: $option" >&2; exit 2 ;;
    esac
done
archive_dir=${CARGO_TARGET_DIR:-$root/target}
if [[ -n ${CARGO_BUILD_TARGET:-} ]]; then
    archive_dir+=/$CARGO_BUILD_TARGET
fi
archive=$(mktemp -d)
trap 'rm -rf -- "$archive"' EXIT

cargo rustc --manifest-path "$root/Cargo.toml" --locked --offline --release \
    -p pyrustc-web-runtime --lib --features native-http-v1-a1 --crate-type staticlib
cp -- "$archive_dir/release/libpyrustc_web_runtime.a" "$archive/host.a"
sources=$root/web-runtime/native-http
objects=()
for name in "${entries[@]}"; do
    cc "${flags[@]}" -c "$sources/$name.c" -o "$archive/$name.o"
    objects+=("$archive/$name.o")
done
if "$record_lists"; then
    # The V177 standalone linker uses this companion without exporting it.
    cc "${flags[@]}" -ffunction-sections -c "$root/native/src/backend/record_list_support.c" \
        -o "$archive/native-record_list.o"
    objects+=("$archive/native-record_list.o")
fi
ar rcs "$archive/host.a" "${objects[@]}"
cp -- "$archive/host.a" "$output"
