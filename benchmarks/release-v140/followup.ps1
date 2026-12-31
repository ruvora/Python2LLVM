param([Parameter(Mandatory)][string] $Evidence, [Parameter(Mandatory)][int] $LoopbackPid)
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$history = (Resolve-Path (Join-Path $source '../..')).Path
$Evidence = (Resolve-Path $Evidence).Path
Set-Location -LiteralPath $source
$image = 'sha256:535ececde9153ebd2c546e251baec1f5675f012e136150ffb631438860da3d0a'
$debian = 'sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e'
$auditImage = 'sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c'
$volume = 'python2llvm-a4-llvm-cargo:/build'
$files = "type=bind,source=$source,target=/source,readonly"
$workspace = "type=bind,source=$history,target=/history,readonly"
$output = "type=bind,source=$Evidence,target=/out"
$status = Join-Path $Evidence 'followup-status.jsonl'
$oldArchive = Join-Path $history 'target/python2llvm-v130-r1-evidence/release-download-verify-v130/python2llvm-v1.3.0-linux-x86_64.tar.gz'
$failed = $false

function Assert-Exit([string] $operation) {
    if ($LASTEXITCODE -ne 0) { throw "$operation failed with exit $LASTEXITCODE" }
}

function Status([string] $stage, [string] $state, [string] $detail = '') {
    $row = [ordered]@{stage=$stage; state=$state; detail=$detail; utc=[DateTime]::UtcNow.ToString('o')}
    $row | ConvertTo-Json -Compress | Add-Content -LiteralPath $status -Encoding utf8NoBOM
}

function Step([string] $name, [scriptblock] $action) {
    Status $name 'running'
    try {
        $global:LASTEXITCODE = 0
        & $action
        Assert-Exit $name
        Status $name 'complete'
    } catch {
        Status $name 'error' $_.Exception.Message
        $script:failed = $true
    }
}

function Offline([string] $script, [string[]] $extra = @()) {
    $options = @('run','--rm','--network','none','--workdir','/source','--mount',$files,
                 '--mount',$workspace,'--mount',$output,'--volume',$volume,'-e',
                 'PYTHONPATH=/source/benchmarks/release-v110:/source/tools/packaging')
    docker @options @extra $image bash -eu $script
    Assert-Exit 'Offline validation'
}

Status 'loopback' 'waiting'
if (Get-Process -Id $LoopbackPid -ErrorAction SilentlyContinue) {
    Wait-Process -Id $LoopbackPid
}
if ((docker ps --filter 'name=^/python2llvm-v140-r1-scoring$' --format '{{.Names}}') -or
    !(Test-Path -LiteralPath (Join-Path $Evidence 'scoring-restored.json'))) {
    throw 'Loopback did not restore CPU isolation'
}
Status 'loopback' 'restored'
Step 'external-ipv4' {
    $options = @($history, (Join-Path $Evidence 'external'),
                 (Join-Path $Evidence 'external-plan.json'), (Join-Path $Evidence 'impact.json'))
    python -Bu benchmarks/release-v140/run_external.py @options
}
Step 'postgresql' {
    & (Join-Path $PSScriptRoot 'run_postgresql.ps1') -Evidence $Evidence
}
Step 'stability' {
    Offline 'benchmarks/release-v140/stability.sh'
}
Step 'common-elf' {
    $options = @('run','--rm','--network','none','--workdir','/source','--mount',$files,
                 '--mount',$output,'--mount',"type=bind,source=$history,target=/repo,readonly",
                 '--volume',$volume,'-e','PYRUSTC_AUDIT_RECEIPT=v140-r1',$auditImage)
    docker @options bash -euc 'bash benchmarks/release-v110/replay_common.sh /build/v140-r1/candidate/native/payload/bin/pyrustc-native /build/v140-r1/common; cp /build/v140-r1/common/v140-r1-regression.json /out/common-elf-regression.json'
}
Step 'debian-standalone' {
    $options = @('run','--rm','--network','none','--workdir','/source','--mount',$files,'--volume',$volume,$debian)
    docker @options bash benchmarks/release-v130/check_deployment.sh /build/v140-r1/candidate
}
Step 'offline-restore' {
    $freeze = Get-Content -LiteralPath (Join-Path $Evidence 'candidate-freeze.json') -Raw | ConvertFrom-Json
    git archive --format=tar --prefix=source/ -o (Join-Path $Evidence 'source.tar') $freeze.source_revision
    Assert-Exit 'Export frozen source'
    Offline 'benchmarks/release-v140/extract_restore.sh' @('--mount',"type=bind,source=$oldArchive,target=/approved.tar.gz,readonly")
    $options = @('run','--rm','--network','none','--workdir','/source','--volume',$volume,
              '--mount','type=volume,source=python2llvm-a4-llvm-cargo,volume-subpath=v140-r1/frozen-source,target=/source,readonly',
              '--mount',"type=bind,source=$source,target=/harness,readonly",
              '--volume','python2llvm-a4-llvm-registry:/usr/local/cargo/registry',
              '-e','PYRUSTC_R1_ROOT=/build/v140-r1/cold',$image)
    docker @options bash /harness/benchmarks/release-v140/build_candidate.sh
    Assert-Exit 'Rebuild the compiler and both hosts offline'
    Offline 'benchmarks/release-v140/verify_restore.sh'
}
Step 'collect' {
    Offline 'benchmarks/release-v140/collect.sh'
}
if ($failed) { exit 1 }
