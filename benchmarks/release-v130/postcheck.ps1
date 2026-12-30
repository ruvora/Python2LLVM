param([Parameter(Mandatory)][string] $Evidence)
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$history = (Resolve-Path (Join-Path $source '../..')).Path
$Evidence = (Resolve-Path $Evidence).Path
Set-Location -LiteralPath $source
$image = 'sha256:535ececde9153ebd2c546e251baec1f5675f012e136150ffb631438860da3d0a'
$debian = 'sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e'
$auditImage = 'sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c'
$volume = 'python2llvm-a4-llvm-cargo:/build'
$absoluteSource = "type=bind,source=$source,target=/source,readonly"
$legacyRoot = "type=bind,source=$history,target=/history,readonly"
$outside = "type=bind,source=$Evidence,target=/out"
$scoring = 'python2llvm-v130-r1-scoring'
$statusPath = Join-Path $Evidence 'postcheck-status.jsonl'
$freeze = Get-Content -LiteralPath (Join-Path $Evidence 'freeze.json') -Raw | ConvertFrom-Json
$failed = $false

function Save-Status([string] $stage, [string] $status, [string] $detail = '') {
    $row = [ordered]@{stage=$stage; status=$status; utc=[DateTime]::UtcNow.ToString('o'); detail=$detail}
    Add-Content -LiteralPath $statusPath -Value ($row | ConvertTo-Json -Compress) -Encoding utf8NoBOM
}

function Assert-Exit([string] $operation) {
    if ($LASTEXITCODE -ne 0) { throw "$operation returned $LASTEXITCODE" }
}

function Invoke-Stage([string] $name, [scriptblock] $work) {
    Save-Status $name 'running'
    try {
        & $work
        Assert-Exit $name
        Save-Status $name 'complete'
    } catch {
        Save-Status $name 'error' $_.Exception.Message
        $script:failed = $true
    }
}

function Invoke-Offline([string] $worker) {
    $opts = @('run','--rm','--network','none','--workdir','/source','--mount',$absoluteSource,
        '--mount',$legacyRoot,'--mount',$outside,'--volume',$volume,'-e','CARGO_HOME=/build/v130-a1/cargo',
        '-e','CARGO_NET_OFFLINE=true','-e','LLVM_SYS_191_PREFIX=/usr/lib/llvm-19',$image)
    docker @opts bash -euc ($worker -replace [char]13, '')
    Assert-Exit 'Offline validation'
}

Save-Status 'loopback' 'waiting'
$restore = Join-Path $Evidence 'scoring-restored.json'
$stoppedSince = $null
while ((docker ps -a --filter "name=^/$scoring$" --format '{{.Names}}') -eq $scoring) {
    Assert-Exit 'Read loopback runner'
    $status = docker ps -a --filter "name=^/$scoring$" --format '{{.State}}'
    Assert-Exit 'Read loopback container state'
    if ($status -eq 'exited') {
        if (!$stoppedSince) { $stoppedSince = Get-Date }
        if (((Get-Date) - $stoppedSince).TotalSeconds -ge 60) {
            $isolation = Get-Content -LiteralPath (Join-Path $Evidence 'scoring-isolation.json') -Raw | ConvertFrom-Json
            $id = docker inspect --format '{{.Id}}' $scoring
            Assert-Exit 'Identify exited loopback container'
            if ($isolation.benchmark_cgroup -ne "pyrustc-env07-app03/$id") {
                throw 'Exited container does not match the verified loopback runner'
            }
            docker logs $id 2>&1 | Set-Content -LiteralPath (Join-Path $Evidence 'scoring.log') -Encoding utf8NoBOM
            docker rm $id | Out-Null
            Assert-Exit 'Remove the exited loopback container'
            $opts = @('run','--rm','--privileged','--network','none','--cgroupns=host','--pid=host',
                '--volume','/sys/fs/cgroup:/cg:rw','--volume',$volume,$image)
            $restored = docker @opts python -B /build/v110-r1/wsl-isolation-02/partition.py remove pyrustc-env07-app03 4-7
            Assert-Exit 'Restore the loopback partition'
            $restored | Set-Content -LiteralPath $restore -Encoding utf8NoBOM
            break
        }
    } else {
        $stoppedSince = $null
    }
    Start-Sleep -Seconds 20
}
for ($index = 0; $index -lt 10 -and !(Test-Path -LiteralPath $restore); $index++) {
    Start-Sleep -Seconds 1
}
if (!(Test-Path -LiteralPath $restore)) { throw 'The loopback partition cleanup receipt is missing' }
Save-Status 'loopback' 'runner exited'

Invoke-Stage 'loopback-report' {
    Invoke-Offline @'
export PYTHONPATH=benchmarks/release-v110
python -B benchmarks/release-v130/summarize.py /build/v130-r1/plan.json /build/v130-r1/scored /out/loopback-final.json
'@
}

Invoke-Stage 'common-elf' {
    $opts = @('run','--rm','--network','none','--workdir','/source','--mount',$absoluteSource,
        '--mount',$outside,'--mount',"type=bind,source=$history,target=/repo,readonly",'--volume',$volume,
        '-e','PYRUSTC_AUDIT_RECEIPT=v130-r1',$auditImage)
    $command = 'bash benchmarks/release-v110/replay_common.sh /build/v130-r1/candidate/native/payload/bin/pyrustc-native /build/v130-r1/common && cp /build/v130-r1/common/v130-r1-regression.json /out/common-elf-regression.json'
    docker @opts bash -euc $command
    Assert-Exit 'Common ELF audit'
}

Invoke-Stage 'standalone' {
    $opts = @('run','--rm','--network','none','--workdir','/source','--mount',$absoluteSource,'--volume',$volume,$debian)
    docker @opts bash benchmarks/release-v130/check_deployment.sh /build/v130-r1/candidate |
        Tee-Object -FilePath (Join-Path $Evidence 'standalone.log')
    Assert-Exit 'Standalone service tests'
}

Invoke-Stage 'distribution' {
    $archive = Join-Path $Evidence 'source.tar'
    git archive --format=tar --prefix=source/ -o $archive $freeze.source_revision
    Assert-Exit 'Export frozen source'
    Invoke-Offline @'
root=/build/v130-r1
out="$root/distribution"
bash benchmarks/release-v130/stage_installers.sh "$root" /out/source.tar \
    /build/v120-release/packaging-01/distribution/python2llvm-v1.2.0-linux-x86_64.tar.gz "$out" /build/v110-r1/apps
cp "$out"/{SHA256SUMS,installer-verification.json,relink-verification.txt,python2llvm-v1.3.0-{linux-x86_64,source}.tar.gz} /out/
'@
}

Invoke-Stage 'safety' {
    Invoke-Offline @'
root=/build/v130-r1
case=/build/v110-r1/apps/a8b
san="$root/sanitized"
fixtures=benchmarks/fixtures/fastapi
product="$root/safety-product"
mkdir "$product"
ln -s "$root/installed-native" "$product/installed"
python -B -m pip --disable-pip-version-check install --no-index --require-hashes -q \
    --target "$root/safety-python" --find-links /build/v130-a3/qualification/wheels \
    -r "$fixtures/requirements-linux-amd64.txt"
export PYTHONPATH="$root/safety-python"
CC=/source/crates/native/tests/service-sanitizer-cc CARGO_TARGET_DIR="$san" \
    cargo +nightly-2026-12-03 build --offline --locked --manifest-path crates/native/Cargo.toml
compiler="$san/debug/pyrustc-native"
host="$root/candidate/native/payload/service/generalized.a"
python -Bu "$fixtures/check_v130_coroutines.py" --compiler "$compiler" --host "$host" --product "$product"
python -Bu "$fixtures/check_service_safety.py" --compiler "$compiler" --host "$host" --external "$case"
printf '%s\n' 'Coroutine and service safety, failure injection and sanitizer checks passed' > /out/safety.txt
'@
}

Invoke-Stage 'external' {
    python -u benchmarks/release-v130/external.py $history (Join-Path $Evidence 'external')
    Assert-Exit 'External IPv4 campaign'
}

Invoke-Stage 'stability' {
    Invoke-Offline @'
root=/build/v130-r1
stage="$root/stability"
mkdir "$stage"
for app in stock-4096 a8a a8b; do ln -s "$root/candidate/$app-native" "$stage/$app"; done
export PYTHONPATH=benchmarks/release-v110
a7a=$(python -B -c 'import json,sys; print(json.load(open(sys.argv[1]))["elf"]["a7a"]["programs"]["native"]["sha256"])' "$root/candidate/freeze.json")
result=0
bash benchmarks/release-v110/run_soak.sh "$stage" || result=1
taskset -c 4,6 python -Bu benchmarks/release-v130/legacy_soak.py /history "$root/candidate/a7a-native" \
    "$stage/legacy" "$a7a" || result=1
for service in a7b a8a a8b; do
    if test -f "$stage/soak/$service/result.json"; then
        cp "$stage/soak/$service/result.json" "/out/soak-$service.json"
    fi
done
if test -f "$stage/legacy/result.json"; then cp "$stage/legacy/result.json" /out/soak-a7a.json; fi
exit "$result"
'@
}

Invoke-Stage 'record' {
    $reportDir = 'docs/benchmarks/evidence/v1.3.0/r1'
    $report = "$reportDir/results.md"
    $record = "$reportDir/final-evidence.json"
    $branch = git branch --show-current
    Assert-Exit 'Read qualification branch'
    if ($branch -ne 'release/v1.3.0' -or (git status --porcelain)) {
        throw 'The qualification worktree has changes that need review'
    }
    $pr = gh pr view 20 --repo ruvora/Python2LLVM --json isDraft,state,headRefName,baseRefName | ConvertFrom-Json
    Assert-Exit 'Read qualification pull request'
    if (!$pr.isDraft -or $pr.state -ne 'OPEN' -or $pr.headRefName -ne $branch -or $pr.baseRefName -ne 'main') {
        throw 'The release qualification needs the open draft PR targeting main'
    }
    python -B benchmarks/release-v130/record.py $Evidence $report $record
    Assert-Exit 'Summarize qualification results'
    git add -- $report $record
    Assert-Exit 'Stage qualification receipts'
    git diff --cached --check
    Assert-Exit 'Validate qualification receipt formatting'
    git commit -m 'test: record v1.3.0 release qualification results'
    Assert-Exit 'Commit qualification receipts'
    git push origin 'HEAD:refs/heads/release/v1.3.0'
    Assert-Exit 'Push qualification receipts'
    $commit = git rev-parse HEAD

    $deadline = (Get-Date).AddMinutes(40)
    while ((Get-Date) -lt $deadline) {
        $run = gh run list --repo ruvora/Python2LLVM --workflow workspace.yml --branch $branch --commit $commit --event pull_request --limit 1 --json databaseId,status,conclusion,headSha,url |
            ConvertFrom-Json
        Assert-Exit 'Read final PR CI'
        if ($run -and $run.headSha -eq $commit -and $run.status -eq 'completed') {
            $checks = gh run view $run.databaseId --repo ruvora/Python2LLVM --json conclusion,jobs,headSha,url
            Assert-Exit 'Record final PR CI jobs'
            $checks | Set-Content -LiteralPath (Join-Path $Evidence 'final-ci.json') -Encoding utf8NoBOM
            if ($run.conclusion -ne 'success') { throw "Final PR CI result $($run.conclusion)" }
            return
        }
        Start-Sleep -Seconds 25
    }
    throw 'Final PR CI is still pending'
}
if ($failed) { exit 1 }
