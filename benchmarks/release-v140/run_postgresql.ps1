param(
    [Parameter(Mandatory)][string] $Evidence,
    [ValidatePattern('^/build/[a-z0-9/-]+$')][string] $QualificationRoot = '/build/v140-r1'
)
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$build = 'python2llvm-a4-llvm-cargo:/build'
$image = 'sha256:535ececde9153ebd2c546e251baec1f5675f012e136150ffb631438860da3d0a'
$postgres = 'postgres@sha256:b05ed042e6779f57c6a9b67eb475035c254a7ac8b6dfb1280491aa5bd83da3b8'
$db = 'python2llvm-v140-r1-postgresql'
$runner = "$db-app"
$root = $QualificationRoot
$inputs = '/build/v140-r1'
$cgroup = '/pyrustc-v140-postgresql'
$files = "type=bind,source=$source,target=/source,readonly"

function Assert-Exit([string] $operation) {
    if ($LASTEXITCODE -ne 0) { throw "$operation failed with exit $LASTEXITCODE" }
}

function Partition([string] $action, [string[]] $arguments = @()) {
    $options = @('run','--rm','--privileged','--network','none','--cgroupns=host','--pid=host',
                 '--volume','/sys/fs/cgroup:/cg:rw','--mount',$files,$image)
    docker @options python -B /source/benchmarks/release-v140/db_partition.py $action @arguments
    Assert-Exit "PostgreSQL partition $action"
}

$options = @('run','--rm','--network','none','--mount',$files,'--volume',$build,'--workdir','/source',$image)
docker @options python -m pip --disable-pip-version-check install --no-index --require-hashes --target "$root/pg-python" --find-links "$inputs/pg-wheels" -r benchmarks/fixtures/fastapi/requirements-postgresql.txt
Assert-Exit 'Install the offline PostgreSQL load-runner wheel'
$created = $false
$databaseStarted = $false
$runnerStarted = $false
try {
    Partition 'create'
    $created = $true
    $options = @('run','-d','--rm','--name',$db,'--network','none','--cgroupns=host',"--cgroup-parent=$cgroup",
                 '--cpuset-cpus=8','--memory=4g','-e','POSTGRES_HOST_AUTH_METHOD=trust',$postgres)
    docker @options
    Assert-Exit 'Start the disposable PostgreSQL instance'
    $databaseStarted = $true
    $ready = $false
    for ($i = 0; $i -lt 30; $i++) {
        docker exec $db pg_isready -h 127.0.0.1 -U postgres -q
        if ($LASTEXITCODE -eq 0) { $ready = $true; break }
        Start-Sleep -Milliseconds 300
    }
    if (!$ready) { throw 'The isolated PostgreSQL instance could not start' }

    $options = @('run','-d','--name',$runner,'--network',"container:$db",'--pid',"container:$db",
                 '--cgroupns=host',"--cgroup-parent=$cgroup",'--cpuset-cpus=4,6','--memory=4g',
                 '--mount',$files,'--volume',$build,'--workdir','/source','-e',
                 "PYTHONPATH=$root/pg-python:/source/benchmarks/release-v110",$image)
    docker @options sleep infinity
    Assert-Exit 'Start PostgreSQL scorer'
    $appPid = docker inspect -f '{{.State.Pid}}' $runner
    $databasePid = docker inspect -f '{{.State.Pid}}' $db
    $otherPid = docker inspect -f '{{.State.Pid}}' open-webui
    Partition 'verify' @($appPid, $databasePid, $otherPid) |
        Set-Content -LiteralPath (Join-Path $Evidence 'postgresql-isolation.json') -Encoding utf8NoBOM
    foreach ($stage in @('smoke', 'score', 'soak')) {
        docker exec $runner python -Bu benchmarks/release-v140/postgresql.py $stage "$root/postgresql-plan.json" "$root/postgresql-$stage"
        Assert-Exit "PostgreSQL $stage"
        docker cp "${runner}:$root/postgresql-$stage/results.json" (Join-Path $Evidence "postgresql-$stage.json")
        Assert-Exit "Copy evidence for PostgreSQL $stage"
        if ($stage -eq 'score') {
            docker cp "${runner}:$root/postgresql-score/eligibility.json" (Join-Path $Evidence 'postgresql-eligibility.json')
            Assert-Exit 'Copy PostgreSQL A/A evidence'
        }
    }
} finally {
    if ($runnerStarted) { docker rm -f $runner | Out-Null }
    if ($databaseStarted) { docker stop $db | Out-Null }
    if ($created) {
        Partition 'remove' | Set-Content -LiteralPath (Join-Path $Evidence 'postgresql-restored.json') -Encoding utf8NoBOM
    }
}
