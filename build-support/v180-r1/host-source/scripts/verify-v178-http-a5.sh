#!/usr/bin/env bash
set -euo pipefail

candidate=${1:?usage: $0 CANDIDATE OUTPUT}
out=${2:?provide a fresh output directory}
mkdir "$out"
original=compat/web/apps/fastapi_reference/app.py
stock=compat/web/apps/stock_reservation

for component in a3-order a3-context a4-headers a4-stream a5-protected a5-lookups; do
    options=()
    if [[ $component == a4-stream ]]; then
        options+=(--failure)
    fi
    python3 "scripts/verify-v178-http-$component.py" "$original" "$candidate/a7a/app" \
        --out "$out/$component" "${options[@]}"
done
python3 scripts/verify-v178-http-a5-lifetime.py "$candidate/a7a/app" --out "$out/a5-lifetime"
python3 scripts/verify-v178-http-a3-stock.py "$stock" "$candidate/a7b/app" --out "$out/stock"
python3 scripts/verify-v178-http-a3-order.py "$stock" "$candidate/a7b/app" \
    --stock --prefix /reservations --out "$out/stock-json"
python3 - "$candidate/a7a/app" "$out" <<'PY'
from pathlib import Path
import json
import runpy
import sys

app, out = map(Path, sys.argv[1:])
check = runpy.run_path("scripts/verify-v178-http-a1.py")
cases = (("POST", "/upload", 501), ("GET", "/ws/echo", 501), ("GET", "/openapi.json", 501),
         ("GET", "/docs", 501), ("GET", "/docs/oauth2-redirect", 501), ("GET", "/redoc", 501),
         ("GET", "/unknown", 404), ("POST", "/health", 405), ("GET", "/protected", 401))
with check["server"]([str(app.resolve())], out / "native-boundary.log") as port:
    replies = [check["request"](port, method, path) for method, path, _ in cases]
assert [reply[0] for reply in replies] == [expected for _, _, expected in cases], replies
assert all(reply[1]["x-reference-framework"] == ["fastapi"] for reply in replies), replies
(out / "native-boundary.json").write_text(json.dumps(replies, indent=2) + "\n")
markers = ("ERROR: AddressSanitizer", "ERROR: LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:")
for log in out.rglob("*.log"):
    assert all(marker not in log.read_text(errors="replace") for marker in markers), log
print("9/9 Native profile boundary responses passed")
PY
