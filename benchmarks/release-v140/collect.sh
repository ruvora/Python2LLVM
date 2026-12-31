#!/bin/bash
set -euo pipefail
python -B benchmarks/release-v140/collect.py /build/v140-r1 /out/external /out/gate-results.json
