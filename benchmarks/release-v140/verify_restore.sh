#!/bin/bash
set -euo pipefail
root=/build/v140-r1
python -B benchmarks/release-v140/restore.py "$root" "$root/approved/python2llvm-v1.3.0-linux-x86_64" "$root/cold" /out/installer-verification.json
