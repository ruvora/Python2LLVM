#!/bin/bash
# Run compiled examples on a plain Linux installation with loopback only.
set -euo pipefail
ulimit -s 8192
root=${1:?expected the installed qualification directory}
for tool in python python3 cc cargo rustc; do
    if command -v "$tool"; then
        exit 1
    fi
done

probe() {
    local name=$1 port=$2 path=$3 expected=$4
    local log response
    log=$(mktemp)
    "$root/$name.elf" --listen "127.0.0.1:$port" >"$log" 2>&1 &
    server=$!
    trap 'kill -TERM "$server" 2>/dev/null || true' EXIT
    for _ in $(seq 1 80); do
        if { exec 8<>"/dev/tcp/127.0.0.1/$port"; } 2>/dev/null; then
            break
        fi
        kill -0 "$server" || { cat "$log"; return 1; }
        sleep 0.05
    done
    printf 'GET %s HTTP/1.1\r\nHost: testserver\r\nConnection: close\r\n\r\n' "$path" >&8
    response=$(timeout 5 cat <&8)
    exec 8>&-
    grep -Fq 'HTTP/1.1 200 OK' <<<"$response"
    if [[ ${5:-} == exact ]]; then
        test "${response#*$'\r\n\r\n'}" = "$expected"
    else
        grep -Fq "$expected" <<<"$response"
    fi
    kill -TERM "$server"
    wait "$server"
    trap - EXIT
    printf '%s TCP PASS\n' "$name"
}

if [[ ${2:-} == --adoption ]]; then
    probe adoption/hello-v12 18045 / '{"Hello":"World"}' exact
    probe adoption/hello-v11 18045 / '{"Hello":"World"}' exact
    printf 'a4 offline service rollback PASS\n'
    exit
fi

probe a7b 18041 /stock/notebook '"available":5'
probe a8a 18042 /api/v1/cards/summary '"size":0'
probe a8b 18043 / '"Hello world"'
probe parcel-ledger 18044 /depot/parcels/totals '"bays":0'
test "$("$root/hello.elf")" = 42
printf 'hello CLI PASS\n'
