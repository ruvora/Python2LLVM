#!/bin/bash
# Verify the runtime in a Debian image with neither Python nor build tools.
set -euo pipefail
root=${1:?candidate directory}
! command -v python3
! command -v cc
! command -v rustc

check() {
    local file=$1 path=$2 reply
    local log
    log=$(mktemp)
    "$file" --listen 127.0.0.1:18083 >"$log" 2>&1 &
    server=$!
    trap 'kill "$server" 2>/dev/null || true; wait "$server" || true' EXIT
    for _ in $(seq 1 50); do
        if { exec 3<>/dev/tcp/127.0.0.1/18083; } 2>/dev/null; then
            break
        fi
        sleep .1
    done
    printf 'GET %s HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n' "$path" >&3
    reply=$(timeout 5 cat <&3)
    exec 3>&-
    [[ "$reply" == "HTTP/1.1 200 "* ]]
    kill "$server"
    wait "$server"
    trap - EXIT
    printf '%s (%s)\n' "$(sha256sum "$file")" "$path"
}

check "$root/a7a-native" /health
check "$root/stock-2048-native" /stock/notebook
check "$root/a8a-hybrid" /api/v1/cards/summary
check "$root/a8b-hybrid" /products/
