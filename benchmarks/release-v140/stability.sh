#!/bin/bash
set -euo pipefail
root=/build/v140-r1
stage="$root/stability"
mkdir "$stage"
for app in stock-4096 a8a a8b; do ln -s "$root/candidate/$app-native" "$stage/$app"; done
result=0
bash benchmarks/release-v110/run_soak.sh "$stage" || result=1
sha=$(sha256sum "$root/candidate/a7a-native" | cut -d" " -f1)
taskset -c 4,6 python -Bu benchmarks/release-v130/legacy_soak.py /history "$root/candidate/a7a-native" "$stage/legacy" "$sha" || result=1
for app in a7b a8a a8b; do
    if test -f "$stage/soak/$app/result.json"; then cp "$stage/soak/$app/result.json" "/out/soak-$app.json"; fi
done
if test -f "$stage/legacy/result.json"; then cp "$stage/legacy/result.json" /out/soak-a7a.json; fi
exit "$result"
