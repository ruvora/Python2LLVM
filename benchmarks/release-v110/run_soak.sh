#!/bin/bash
# Run the three 30-minute stability workloads on separate physical core pairs.
set -euo pipefail
stage=${1:?expected the staging directory}
work="$stage/soak"
runner="$(dirname "$0")/soak.py"
mkdir "$work"
taskset -c 0,2 python -B "$runner" --stage "$stage" --out "$work/a7b" --app a7b --server-cpu 0 --load-cpu 2 &
a7b=$!
taskset -c 4,6 python -B "$runner" --stage "$stage" --out "$work/a8a" --app a8a --server-cpu 4 --load-cpu 6 &
a8a=$!
taskset -c 8,10 python -B "$runner" --stage "$stage" --out "$work/a8b" --app a8b --server-cpu 8 --load-cpu 10 &
a8b=$!
result=0
for pid in "$a7b" "$a8a" "$a8b"; do
    wait "$pid" || result=1
done
printf '%s\n' "$result" > "$work/exit-status"
exit "$result"
