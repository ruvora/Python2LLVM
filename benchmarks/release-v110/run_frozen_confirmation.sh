#!/bin/bash
set -euo pipefail
cd /build/v110-r1
sha256sum --check measurement-inputs.sha256
runner=/source/benchmarks/release-v110/run_confirmation.py
lock=/source/docs/benchmarks/evidence/v1.1.0/confirmation-02.json
out=/build/v110-r1/confirmation-02
mkdir "$out"
sha256sum "$runner" "$lock" > "$out/confirmation-inputs.sha256"
run_suite() {
    local cores=$1 suite=$2 code=0
    taskset -c "$cores" python -Bu "$runner" --stage "$PWD" --history /history --lock "$lock"         --out "$out" --suite "$suite" || code=$?
    printf '%s %s\n' "$suite" "$code" >> "$out/exit-codes"
    if test "$code" -ne 0; then failures=1; fi
}
failures=0
run_suite 4,6 APP03_same_Rust
run_suite 0,2 historical_same_v180
run_suite 4,6 APP03
run_suite 4,6 APP01
run_suite 4,6 APP06
run_suite 4,6 APP07
run_suite 0,2 historical_relative_cpu
sha256sum --check "$out/confirmation-inputs.sha256"
sha256sum --check measurement-inputs.sha256
printf '%s\n' "$failures" > "$out/exit-status"
exit "$failures"
