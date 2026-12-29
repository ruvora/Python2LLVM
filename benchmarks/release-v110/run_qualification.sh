#!/bin/bash
# Wait for the stability runs, then measure one workload at a time.
set -euo pipefail

stage=${1:?expected the frozen staging directory}
history=${2:?expected the read-only historical inputs}
here="$(dirname "$0")"
cd "$stage"
until test -f soak/exit-status && test -f relative-service-status; do
    sleep 10
done
sha256sum --check measurement-inputs.sha256
mkdir formal
result=0
run_app() {
    local label="$1"
    shift
    local code=0
    "$@" || code=$?
    printf '%s %s\n' "$label" "$code" >> formal/status
    if test "$code" -ne 0; then
        result=1
    fi
}
for app in APP05 APP06 APP07; do
    run_app "$app" python -B "$here/baseline_service.py" --stage "$stage" --history "$history" \
        --out "$stage/formal/$app" --mode paired --app "$app"
done
for app in a8a a8b; do
    run_app "$app" python -B "$here/catalogs.py" --stage "$stage" \
        --out "$stage/formal/$app" --mode paired --app "$app"
done
for app in APP01 APP02 APP03 APP04 APP09 APP08; do
    run_app "$app" python -B "$here/baseline_service.py" --stage "$stage" --history "$history" \
        --out "$stage/formal/$app" --mode paired --app "$app"
done
sha256sum --check measurement-inputs.sha256
printf '%s\n' "$result" > formal/exit-status
exit "$result"
