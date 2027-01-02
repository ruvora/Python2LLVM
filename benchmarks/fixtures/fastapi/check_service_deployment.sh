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

if [[ ${2:-} == --cweather ]]; then
    IFS= read -r BASE_URL < /provider/provider.url
    export BASE_URL API_KEY=cweather-fixture-key FRONTEND_URL=https://weather.example
    export PYTHON_DOTENV_DISABLED=1 SSL_CERT_FILE=/provider/provider.pem no_proxy=127.0.0.1
    for profile in native hybrid; do
        probe "cweather/cweather-$profile" 18047 / '{"message":"Backend FastAPI funcionando!"}' exact
        probe "cweather/cweather-$profile" 18047 '/weather?city=Seoul' \
            '{"location":{"name":"Seoul"},"current":{"temp_c":21.5},"ok":true}' exact
    done
    exit
fi

if [[ ${2:-} == --postgresql-adoption || ${2:-} == --postgresql-adoption-tls ]]; then
    probe "${2#--}" 18046 /users/ada@example.org '{"name":"Ada","email":"ada@example.org"}' exact
    exit
fi

if [[ ${2:-} == --postgresql ]]; then
    probe postgresql 18046 /count 3 exact
    exit
fi

if [[ ${2:-} == --v130 ]]; then
    probe calculator 18045 / '{"message":"Welcome to FastAPI Calculator!"}' exact
    probe hello-v13 18045 / '{"Hello":"World"}' exact
    probe hello-v12 18045 / '{"Hello":"World"}' exact
    probe combined 18045 '/combined?value=2' '19' exact
    test "$("$root/hybrid-hello.elf")" = 42
    printf 'v1.3.0 offline Native and Hybrid deployment PASS\n'
    exit
fi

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
