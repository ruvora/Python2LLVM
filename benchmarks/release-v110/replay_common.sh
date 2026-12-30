#!/bin/bash
# Run the archived functional and executable identity audit with the candidate.
set -euo pipefail
candidate="${1:?expected the frozen Native compiler}"
output="${2:?expected a fresh output directory}"
mkdir /approved /frozen /distribution "$output"
ln -s "$(realpath "$output")" /results
ln -s "$candidate" /frozen/r177-s13-compiler

for version in 172 173 174; do
    archive="pyrustc-v$version-linux-x86_64.tar.gz"
    ln -s "/repo/dist/$archive" "/distribution/$archive"
    tar -xzf "/distribution/$archive" -C /approved
done

# The unchanged archived auditor expects the V174 S03 selector. It validates
# the archive and transitive inputs against this historical receipt itself.
cat > /distribution/pyrustc-native-baseline.json <<'JSON'
{
  "release": "V174",
  "candidate": "S03",
  "archive": "pyrustc-v174-linux-x86_64.tar.gz",
  "archive_sha256": "87ffda946fc10222947722bb349053a6593648eca7253b824f2e21b627f480b5",
  "release_manifest_sha256": "3af0ba4d5f1b3b99f4bceb0134c6732910baad9b5b5acd72643c30d371a23f18",
  "compiler_sha256": "013cd16f113a6ef37fba2ca4ed1572dce5d982633feae4373e1d9fe28fc8a446"
}
JSON
export PYRUSTC_AUDIT_IMAGE=sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c
export PYRUSTC_AUDIT_COMPILER
PYRUSTC_AUDIT_COMPILER=$(sha256sum "$candidate" | cut -d' ' -f1)
export PYRUSTC_AUDIT_RECEIPT=${PYRUSTC_AUDIT_RECEIPT:-v110-r1}
python3 -B /repo/scripts/audit-v177-frozen-regression.py
