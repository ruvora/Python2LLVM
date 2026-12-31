#!/bin/bash
set -euo pipefail
root=${1:?qualification root}
cd "$(dirname "$0")/../.."
export PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$PWD/benchmarks/release-v110"
sha256sum --check --quiet "$root/frozen-scoring.sha256"
(cd "$root/candidate"; sha256sum --check --quiet "$root/candidate.sha256")

mapfile -t workloads < <(python3 -B -c '
import json,sys
print("\n".join(json.load(open(sys.argv[1]))["pending"]))
' "$root/plan.json")
result=0
if python3 -B -c 'import json,sys; sys.exit(not json.load(open(sys.argv[1]))["mixed"]["measure"])' "$root/plan.json"; then
    code=0
    python3 -Bu benchmarks/release-v130/mixed.py "$root/plan.json" "$root/scored/mixed" || code=$?
    printf '%s %s\n' mixed "$code" >> "$root/scored/status"
    if [[ "$code" -ne 0 ]]; then result=1; fi
fi
# Preserve the pre-registered held-chunk workload and put it last.
for name in "${workloads[@]}"; do
    code=0
    python3 -Bu benchmarks/release-v120/qualify.py run \
        --plan "$root/plan.json" --out "$root/scored" --name "$name" || code=$?
    printf '%s %s\n' "$name" "$code" >> "$root/scored/status"
    if [[ "$code" -ne 0 ]]; then result=1; fi
done
sha256sum --check --quiet "$root/frozen-scoring.sha256"
(cd "$root/candidate"; sha256sum --check --quiet "$root/candidate.sha256")
printf '%s\n' "$result" > "$root/scored/exit-status"
exit "$result"
