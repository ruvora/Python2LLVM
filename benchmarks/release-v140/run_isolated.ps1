param(
    [Parameter(Mandatory)][string] $Evidence,
    [ValidatePattern('^/build/[a-z0-9/-]+$')][string] $QualificationRoot = '/build/v140-r1'
)

$ErrorActionPreference = 'Stop'
$source = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$history = (Resolve-Path (Join-Path $source '../..')).Path
$image = 'sha256:535ececde9153ebd2c546e251baec1f5675f012e136150ffb631438860da3d0a'
$volume = 'python2llvm-a4-llvm-cargo:/build'
$partition = 'pyrustc-env07-app03'
$container = 'python2llvm-v140-r1-scoring'
$root = $QualificationRoot

function Check-Exit([string] $operation) {
    if ($LASTEXITCODE -ne 0) { throw "$operation failed ($LASTEXITCODE)" }
}

function Use-Partition([string] $operation, [string[]] $arguments = @()) {
    docker run --rm --privileged --network none --cgroupns=host --pid=host `
        --volume '/sys/fs/cgroup:/cg:rw' --volume $volume $image `
        python -B /build/v110-r1/wsl-isolation-02/partition.py $operation $partition '4-7' @arguments
    Check-Exit "$operation partition"
}

$servicePid = docker inspect --format '{{.State.Pid}}' open-webui
Check-Exit 'Read existing service PID'
$created = $false
$started = $false
try {
    Use-Partition 'create'
    $created = $true
    $barrier = @'
set -euo pipefail
root=$1
cd /source
test "$(uname -r)" = 6.6.87.2-microsoft-standard-WSL2
group="/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)"
test "$(cat "$group/cpu.max")" = "max 100000"
test "$(cat "$group/memory.max")" = 4294967296
test "$(cat "$group/cpuset.cpus.effective")" = 4,6
test "$(cat "$group/../cpuset.cpus.partition")" = isolated
mkdir "$root/scored"
touch "$root/scored/ready"
for tick in $(seq 1 150); do
    if test -f "$root/scored/go"; then
        sleep 2
        exec bash benchmarks/release-v140/run_scored.sh "$root"
    fi
    sleep .2
done
exit 2
'@
    docker run -d --name $container --network none --cgroupns=host --cgroup-parent="/$partition" `
        --cpuset-cpus=4,6 --memory=4g --volume $volume --volume "${source}:/source:ro" --volume "${history}:/history:ro" `
        $image bash -ec ($barrier -replace [char]13, '') scored $root
    Check-Exit 'Start isolated runner'
    $started = $true
    $ready = $false
    for ($attempt = 0; $attempt -lt 25; $attempt++) {
        docker exec $container test -f "$root/scored/ready" 2>$null
        if ($LASTEXITCODE -eq 0) { $ready = $true; break }
        Start-Sleep -Milliseconds 400
    }
    if (!$ready) { docker logs $container; throw 'Scoring preflight failed' }
    $benchmarkPid = docker inspect --format '{{.State.Pid}}' $container
    Check-Exit 'Read benchmark PID'
    Use-Partition 'verify' @($benchmarkPid, $servicePid) |
        Set-Content -LiteralPath (Join-Path $Evidence 'scoring-isolation.json') -Encoding utf8NoBOM
    docker exec $container touch "$root/scored/go"
    Check-Exit 'Release scoring barrier'
    $result = docker wait $container
    Check-Exit 'Wait for scoring'
    if ([int]$result -ne 0) { throw "Scoring runner returned $result" }
} finally {
    try {
        if ($started) {
            if ((docker inspect --format '{{.State.Running}}' $container) -eq 'true') {
                docker stop --time 6 $container | Out-Null
                Check-Exit 'Stop owned runner'
            }
            docker logs $container 2>&1 |
                Set-Content -LiteralPath (Join-Path $Evidence 'scoring.log') -Encoding utf8NoBOM
            docker rm $container | Out-Null
            Check-Exit 'Remove owned runner'
        }
    } finally {
        if ($created) {
            Use-Partition 'remove' |
                Set-Content -LiteralPath (Join-Path $Evidence 'scoring-restored.json') -Encoding utf8NoBOM
        }
    }
}
