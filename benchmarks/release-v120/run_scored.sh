#!/bin/bash
set -euo pipefail
root=${1:?qualification root}
cd "$(dirname "$0")/../.."
export PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$PWD/benchmarks/release-v110"
sha256sum --check --quiet "$root/frozen-scoring.sha256"
sha256sum --check --quiet "$root/candidate/outputs.sha256"
mapfile -t workloads < <(python3 -B -c '
import json,sys
data=json.load(open(sys.argv[1]))
print("\n".join(data["pending"]))
' "$root/plan.json")
priority=$(python3 -B -c 'import json,sys; print(json.load(open(sys.argv[1])).get("blocking_cpu_workload", ""))' "$root/plan.json")
result=0
for name in "${workloads[@]}"; do
    code=0
    python3 -Bu benchmarks/release-v120/qualify.py run \
        --plan "$root/plan.json" --out "$root/scored" --name "$name" || code=$?
    printf '%s %s\n' "$name" "$code" >> "$root/scored/status"
    if test "$code" -ne 0; then result=1; fi
    if test "$name" = "$priority"; then
        verdict=$(python3 -B -c '
import json,sys
from pathlib import Path
receipt=Path(sys.argv[1])
result=json.loads(receipt.read_text()) if receipt.exists() else {}
print(result.get("rust", {}).get("cpu", {}).get("verdict", "NOT_RUN"))
' "$root/scored/$name/results.json")
        if test "$verdict" != PASS; then
            printf '%s %s\n' "$name" "$verdict" > "$root/scored/blocked"
            break
        fi
    fi
done
sha256sum --check --quiet "$root/frozen-scoring.sha256"
sha256sum --check --quiet "$root/candidate/outputs.sha256"
printf '%s\n' "$result" > "$root/scored/exit-status"
exit "$result"
