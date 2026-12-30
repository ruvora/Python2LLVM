#!/usr/bin/env bash
# Build the legacy services through the same public installer used by release bundles.
set -euo pipefail
work=$(realpath -- "${1:?expected the qualification directory}")
compiler=${2:?expected the Native compiler}
legacy="$work/ipv4"
mkdir -p "$legacy"
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$legacy/target}/legacy" \
    bash tools/build/build-service-hosts.sh "$legacy/hosts"
python -B tools/packaging/make-bundle.py --out "$legacy/bundle" \
    --engine "$compiler" --llvm /usr/lib/llvm-19/lib/libLLVM.so.19.1 \
    --version v1.3.0-a3-preview --service-workspace . --service-hosts "$legacy/hosts"
bash "$legacy/bundle/install.sh" --prefix "$legacy/installed"
cli="$legacy/installed/bin/pyrustc"
"$cli" check --project examples/order-service/pyrustc.toml
"$cli" build --project examples/order-service/pyrustc.toml -o "$work/legacy-order.elf"
"$cli" check --project examples/inventory-service/pyrustc.toml
"$cli" build --project examples/inventory-service/pyrustc.toml -o "$work/legacy-inventory.elf"
