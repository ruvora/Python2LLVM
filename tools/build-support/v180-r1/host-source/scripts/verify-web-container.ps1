param([string] $ImageTag = 'pyrustc-native-sqlite:local')
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$resourcePrefix = 'pyrustc-http-sqlite-' + [guid]::NewGuid().ToString('N').Substring(0, 12)
$baseEvidenceDirectory = Join-Path $projectRoot 'target/web-compat/linux-http-sqlite'
$evidenceDirectory = Join-Path $baseEvidenceDirectory $resourcePrefix
New-Item -ItemType Directory -Path $evidenceDirectory -Force | Out-Null
@{ RunId = $resourcePrefix; Status = 'running'; Directory = $evidenceDirectory } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $baseEvidenceDirectory 'latest.json') -Encoding utf8
$volumeName = $resourcePrefix + '-data'
$containerNames = @(($resourcePrefix + '-first'), ($resourcePrefix + '-second'))
$client = [System.Net.Http.HttpClient]::new()
$client.Timeout = [TimeSpan]::FromSeconds(5)
$payload = [byte[]](0, 255, 128, 65, 13, 10)
$observations = [System.Collections.Generic.List[object]]::new()

function Invoke-DockerChecked {
    param([string[]] $DockerArguments)
    $dockerOutput = & docker @DockerArguments 2>&1
    if ($LASTEXITCODE -ne 0) { throw "docker $($DockerArguments[0]) failed: $($dockerOutput -join [Environment]::NewLine)" }
    return ($dockerOutput -join [Environment]::NewLine)
}
function Read-Response {
    param([string] $Url)
    $response = $client.GetAsync($Url).GetAwaiter().GetResult()
    try {
        return @{ Status = [int] $response.StatusCode; Body = $response.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult() }
    } finally { $response.Dispose() }
}
function Assert-Payload {
    param($Response)
    if ($Response.Status -ne 200 -or [Convert]::ToHexString($Response.Body) -ne [Convert]::ToHexString($payload)) {
        throw 'SQLite HTTP binary round-trip or restart persistence failed'
    }
}

Push-Location -LiteralPath $projectRoot
try {
    & docker build --target runtime --build-arg PYRUSTC_INPUT=examples/web_sqlite_native.py -t $ImageTag . *> (Join-Path $evidenceDirectory 'build.log')
    if ($LASTEXITCODE -ne 0) { throw "Image build failed; see $evidenceDirectory/build.log" }
    $image = @(Invoke-DockerChecked @('image', 'inspect', $ImageTag) | ConvertFrom-Json)[0]
    if ($image.Config.User -ne '65532:65532' -or $image.Config.StopSignal -ne 'SIGTERM') { throw 'Unexpected image user or stop signal' }
    Invoke-DockerChecked @('volume', 'create', $volumeName) | Out-Null
    for ($iteration = 0; $iteration -lt 2; $iteration++) {
        $containerName = $containerNames[$iteration]
        Invoke-DockerChecked @('run', '-d', '--name', $containerName, '-e', 'PATH=/nonexistent', '-p', '127.0.0.1::8080', '--mount', "type=volume,source=$volumeName,target=/data", $image.Id) | Out-Null
        $address = 'http://' + (Invoke-DockerChecked @('port', $containerName, '8080/tcp')).Trim()
        $deadline = [DateTime]::UtcNow.AddSeconds(30)
        $ready = $false
        while ([DateTime]::UtcNow -lt $deadline) {
            try {
                $health = Read-Response ($address + '/health')
                if ($health.Status -eq 200) { $ready = $true; break }
            } catch { }
            Start-Sleep -Milliseconds 100
        }
        if (-not $ready) { throw 'Native SQLite HTTP server did not become ready' }
        if ([Text.Encoding]::UTF8.GetString($health.Body) -ne 'native-http-sqlite-ready') { throw 'Unexpected health body' }
        if ($iteration -eq 0) {
            if ((Read-Response ($address + '/record')).Status -ne 404) { throw 'Fresh named volume should be empty' }
            $content = [System.Net.Http.ByteArrayContent]::new($payload)
            try {
                $posted = $client.PostAsync($address + '/record', $content).GetAwaiter().GetResult()
                try { if ([int] $posted.StatusCode -ne 201) { throw 'SQLite insert over HTTP failed' } }
                finally { $posted.Dispose() }
            } finally { $content.Dispose() }
        }
        $record = Read-Response ($address + '/record')
        Assert-Payload $record
        if ((Read-Response ($address + '/missing')).Status -ne 404) { throw 'Missing route did not return 404' }
        $beforeStop = @(Invoke-DockerChecked @('inspect', $containerName) | ConvertFrom-Json)[0]
        if (-not $beforeStop.State.Running -or $beforeStop.State.Pid -le 0 -or $beforeStop.Image -ne $image.Id -or $beforeStop.Path -ne '/app/app') { throw 'Unexpected native process before shutdown' }
        $actualUid = (Invoke-DockerChecked @('exec', $containerName, '/usr/bin/id', '-u')).Trim()
        if ($actualUid -ne '65532') { throw 'Native application did not run as configured UID' }
        $startedStop = [DateTime]::UtcNow
        Invoke-DockerChecked @('stop', '--time', '10', $containerName) | Out-Null
        $stopDuration = ([DateTime]::UtcNow - $startedStop).TotalMilliseconds
        $container = @(Invoke-DockerChecked @('inspect', $containerName) | ConvertFrom-Json)[0]
        Invoke-DockerChecked @('logs', $containerName) | Set-Content -LiteralPath (Join-Path $evidenceDirectory "container-$iteration.log") -Encoding utf8
        if ($container.State.ExitCode -ne 0) { throw "Shutdown failed: exit $($container.State.ExitCode)" }
        $observations.Add(@{ Iteration = $iteration; ImageId = $container.Image; HealthStatus = $health.Status; RecordStatus = $record.Status; RecordHex = [Convert]::ToHexString($record.Body); ReadPreviouslyPersistedRecord = ($iteration -eq 1); RuntimePath = '/nonexistent'; Uid = $actualUid; RunningBeforeStop = $beforeStop.State.Running; PidBeforeStop = $beforeStop.State.Pid; Signal = 'SIGTERM'; ShutdownScope = 'idle-server'; ExitCode = $container.State.ExitCode; StopMilliseconds = $stopDuration })
        if ($iteration -eq 1) {
            Invoke-DockerChecked @('cp', "${containerName}:/data/records.sqlite3", (Join-Path $evidenceDirectory 'records.sqlite3')) | Out-Null
            Invoke-DockerChecked @('cp', "${containerName}:/app/build-inputs.sha256", (Join-Path $evidenceDirectory 'build-inputs.sha256')) | Out-Null
            Invoke-DockerChecked @('cp', "${containerName}:/app/source-inputs.sha256", (Join-Path $evidenceDirectory 'source-inputs.sha256')) | Out-Null
        }
    }
    $toolsAndDependencies = Invoke-DockerChecked @('run', '--rm', '--entrypoint', '/bin/sh', $image.Id, '-c', 'set -eu; for tool in python python3 rustc cargo; do if command -v "$tool"; then exit 1; fi; done; id; ldd /app/app')
    if ($toolsAndDependencies -match 'libpython|rustc_driver|not found') { throw 'Unexpected application dynamic dependency' }
    $toolsAndDependencies | Set-Content -LiteralPath (Join-Path $evidenceDirectory 'runtime-dependencies.log') -Encoding utf8
    $receipt = @{ SchemaVersion = 1; RunId = $resourcePrefix; Status = 'passed'; Scope = 'Native HTTP/SQLite SDK container foundation; original FastAPI/Django not executed'; NativeFrameworkSupportDemonstrated = $false; CreatedUtc = [DateTime]::UtcNow.ToString('o'); Image = @{ Tag = $ImageTag; Id = $image.Id; Os = $image.Os; Architecture = $image.Architecture; SizeBytes = $image.Size; User = $image.Config.User }; PythonRustDevelopmentToolsAbsentFromPath = $true; NoPythonOrRustCompilerDynamicDependency = $true; Checks = $observations.ToArray(); DatabaseSha256 = (Get-FileHash -LiteralPath (Join-Path $evidenceDirectory 'records.sqlite3') -Algorithm SHA256).Hash; Artifacts = @('build.log', 'build-inputs.sha256', 'source-inputs.sha256', 'runtime-dependencies.log', 'container-0.log', 'container-1.log', 'records.sqlite3') }
    $receipt | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $evidenceDirectory 'result.json') -Encoding utf8
    @{ RunId = $resourcePrefix; Status = 'passed'; Directory = $evidenceDirectory } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $baseEvidenceDirectory 'latest.json') -Encoding utf8
    Write-Output "Native HTTP/SQLite binary persistence across container replacement and SIGTERM shutdown verified: $evidenceDirectory/result.json"
} catch {
    @{ RunId = $resourcePrefix; Status = 'failed'; Error = $_.ToString(); Checks = $observations.ToArray() } | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $evidenceDirectory 'result.json') -Encoding utf8
    @{ RunId = $resourcePrefix; Status = 'failed'; Directory = $evidenceDirectory } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $baseEvidenceDirectory 'latest.json') -Encoding utf8
    throw
} finally {
    $client.Dispose()
    # Only resources named by this invocation are removed. Existing containers
    # and volumes are never enumerated, stopped or pruned.
    foreach ($containerName in $containerNames) { & docker rm -f $containerName 2>$null | Out-Null }
    & docker volume rm $volumeName 2>$null | Out-Null
    Pop-Location
}
