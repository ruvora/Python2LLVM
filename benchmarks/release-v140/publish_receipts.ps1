param([Parameter(Mandatory)][string] $Evidence, [Parameter(Mandatory)][int] $FollowupPid)
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$Evidence = (Resolve-Path $Evidence).Path
Set-Location -LiteralPath $source

function Assert-Exit([string] $operation) {
    if ($LASTEXITCODE -ne 0) { throw "$operation failed with exit $LASTEXITCODE" }
}

if (Get-Process -Id $FollowupPid -ErrorAction SilentlyContinue) {
    Wait-Process -Id $FollowupPid
}
if ((git branch --show-current) -cne 'release/v1.4.0' -or (git status --porcelain=v1)) {
    throw 'The qualification branch contains concurrent changes. Review receipts remain in the evidence directory.'
}
if (!(Test-Path -LiteralPath (Join-Path $Evidence 'gate-results.json'))) {
    throw 'The campaign did not emit a gate report.'
}
$mount = "type=bind,source=$Evidence,target=/out"
$image = 'sha256:535ececde9153ebd2c546e251baec1f5675f012e136150ffb631438860da3d0a'
docker run --rm --network none --mount $mount --volume 'python2llvm-a4-llvm-cargo:/build:ro' $image bash -euc 'cd /build/v140-r1; find scored postgresql-score -type f -name "*.gz" -print0 | sort -z | xargs -0r sha256sum > /out/raw-linux.sha256'
Assert-Exit 'Checksum retained Linux samples'
$destination = 'docs/benchmarks/evidence/v1.4.0/r1'
python -B benchmarks/release-v140/publish_receipts.py $Evidence $destination
Assert-Exit 'Prepare review evidence'
git add -- $destination
Assert-Exit 'Stage review evidence'
git diff --cached --check
Assert-Exit 'Verify the staged evidence'
git commit -m 'docs: record v1.4.0 qualification results'
Assert-Exit 'Commit review evidence'
git push
Assert-Exit 'Publish receipt commit to Draft PR'
