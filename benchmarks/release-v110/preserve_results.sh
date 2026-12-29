#!/bin/bash
# Preserve the closed batches together with the protocol and a rendered matrix.
set -euo pipefail

stage="${1:?expected the frozen candidate directory}"
output="${2:?expected a local review output directory}"
here="$(dirname "$0")"
cd "$stage"
until test -f formal/exit-status; do
    sleep 30
done
python -B "$here/report_results.py" "$stage" > "$output/performance-results.md"
tar --sort=name -czf "$output/qualification-evidence.tar.gz" \
    measurement-inputs.sha256 candidate-source-inputs.sha256 apps a8-qualification soak relative-service relative-service-status formal \
    common-audit/summary.json installation-compact/installation.json \
    build-times/builds.json cpython-informational/reference.json pypy-informational-02/reference.json
(
    cd "$output"
    sha256sum performance-results.md qualification-evidence.tar.gz > evidence-sha256.txt
)
