#!/usr/bin/env bash
set -euo pipefail

compiler=$(realpath "${1:?usage: $0 COMPILER HOST_DIR OUTPUT [--llvm-opt 0|2] [--sanitize-host]}")
hosts=$(realpath "${2:?provide the prebuilt host directory}")
out=${3:?provide a fresh output directory}
shift 3
args=("$@")
link_options=()
for option in "${args[@]}"; do
    if [[ $option == --sanitize-host ]]; then
        link_options+=("$option")
    fi
done
source=compat/web/apps/fastapi_reference/app.py
parts=(order context headers stream protected lookups lifetime)
builders=(a3-order a3-context a4-headers a4-stream a5-protected a5-lookups a5-lifetime)
link_inputs=()
for i in "${!parts[@]}"; do
    part=${parts[i]}
    python3 "scripts/build-v178-http-${builders[i]}.py" "$source" \
        --compiler "$compiler" --host "$hosts/$part.a" --out "$out/$part" "${args[@]}"
    link_inputs+=("--$part" "$out/$part")
done
python3 scripts/link-v178-http-a5.py "${link_inputs[@]}" --source "$source" \
    --host "$hosts/a7a.a" --out "$out/a7a" "${link_options[@]}"
python3 scripts/build-v178-http-a3-stock.py compat/web/apps/stock_reservation/app.py \
    --compiler "$compiler" --host "$hosts/stock.a" --out "$out/a7b" "${args[@]}"
