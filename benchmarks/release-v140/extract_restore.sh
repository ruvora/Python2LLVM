#!/bin/bash
set -euo pipefail
root=/build/v140-r1
mkdir "$root/frozen-source"
tar -xf /out/source.tar -C "$root/frozen-source" --strip-components=1
sha=$(python -B -c 'import json; print(json.load(open("archive/releases/v1.3.0/RELEASE-BASELINE.json"))["installer_asset"]["sha256"])')
printf "%s  %s\n" "$sha" /approved.tar.gz | sha256sum -c -
mkdir "$root/approved"
tar -xzf /approved.tar.gz -C "$root/approved" python2llvm-v1.3.0-linux-x86_64/install
