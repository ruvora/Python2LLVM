param(
    [ValidateRange(0, 20000000)] [int] $Count = 0,
    [ValidateRange(3, 30)] [int] $Repetitions = 7,
    [string] $PythonVersion = '3.14',
    [ValidateSet('all', 'loop', 'list', 'function', 'string', 'shared', 'parallel')]
    [string] $Workload = 'all',
    [switch] $SkipBuild
)

$ErrorActionPreference = 'Stop'
$projectDirectory = Split-Path -Parent $PSScriptRoot
$benchmarkDirectory = Join-Path $projectDirectory 'target\benchmarks'
$toolchain = '+nightly-2026-12-03-x86_64-pc-windows-gnu'
$rustc = Join-Path $env:USERPROFILE '.cargo\bin\rustc.exe'
$originalPath = $env:PATH
if ($PSBoundParameters.ContainsKey('Count') -and $Count -eq 0) { throw 'Count must be positive when supplied' }
if (-not ('PyrustcBench.ProcessMemory' -as [type])) { Add-Type -Path (Join-Path $PSScriptRoot 'ProcessMemory.cs') }
New-Item -ItemType Directory -Path $benchmarkDirectory -Force | Out-Null

$definitions = [ordered]@{
    loop = @{ Count = 2000000; Rust = 'reference.rs'; Workers = 1; Algorithm = 'Sum i*i for 0 <= i < count, with checked i64 arithmetic' }
    list = @{ Count = 2000000; Rust = 'list_reference.rs'; Workers = 1; Algorithm = 'Append 0..count to a private list, then sum by indexed reads' }
    function = @{ Count = 2000000; Rust = 'function_reference.rs'; Workers = 1; Algorithm = 'Call contribution(i) = (i % 97)*3+1 once per iteration and sum' }
    string = @{ Count = 100000; Rust = 'string_reference.rs'; Workers = 1; Algorithm = 'Strip and lowercase a Unicode string, slice code points 1:6, count and test its prefix' }
    shared = @{ Count = 200000; Rust = 'shared_reference.rs'; Workers = 2; Algorithm = 'Two workers append disjoint intervals to one shared list, then iterate and sum' }
    parallel = @{ Count = 8000000; Rust = 'parallel_reference.rs'; Workers = 2; Algorithm = 'Two workers sum (i % 97)*(i % 89) over disjoint intervals and combine results' }
}

function Get-TextHash([string] $Text) {
    $hasher = [System.Security.Cryptography.SHA256]::Create()
    try { return [Convert]::ToHexString($hasher.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($Text))) }
    finally { $hasher.Dispose() }
}
function Get-SourceFingerprint {
    $paths = @(& rg --files compiler/src runtime/src) + @('Cargo.toml', 'compiler/Cargo.toml', 'runtime/Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml')
    if ($LASTEXITCODE -ne 0) { throw 'cannot enumerate compiler/runtime sources' }
    foreach ($buildScript in @('compiler/build.rs', 'runtime/build.rs')) {
        if (Test-Path -LiteralPath (Join-Path $projectDirectory $buildScript) -PathType Leaf) {
            $paths += $buildScript
        }
    }
    $records = foreach ($path in ($paths | Sort-Object -Unique)) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $projectDirectory $path) -Algorithm SHA256).Hash
        "$($path.Replace('\', '/')) $hash"
    }
    return Get-TextHash ($records -join "`n")
}
function Get-ExpectedResult([string] $Name, [int] $InputCount) {
    $n = [bigint] $InputCount
    switch ($Name) {
        loop { return ($n * ($n - 1) * (2 * $n - 1) / 6).ToString() }
        { $_ -in 'list', 'shared' } { return ($n * ($n - 1) / 2).ToString() }
        function {
            $complete = [bigint]::Divide($n, 97); $rest = $n % 97
            return ($complete * 14065 + 3 * $rest * ($rest - 1) / 2 + $rest).ToString()
        }
        string { return (6 * $n).ToString() }
        parallel {
            $period = 97 * 89; $periodSum = [bigint] 0; $partial = [bigint] 0; $rest = $InputCount % $period
            for ($i = 0; $i -lt $period; $i++) {
                $term = [bigint] (($i % 97) * ($i % 89)); $periodSum += $term
                if ($i -lt $rest) { $partial += $term }
            }
            return ([bigint]::Divide($n, $period) * $periodSum + $partial).ToString()
        }
    }
}
function Measure-Program([string] $Executable, [string[]] $ProgramArguments, [int] $InputCount, [string] $Expected, [bool] $Native) {
    $startInfo = [System.Diagnostics.ProcessStartInfo]::new()
    $startInfo.FileName = $Executable
    $startInfo.WorkingDirectory = $projectDirectory
    $startInfo.UseShellExecute = $false
    $startInfo.RedirectStandardInput = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    foreach ($argument in $ProgramArguments) { $startInfo.ArgumentList.Add($argument) }
    [void] $startInfo.Environment.Remove('PYTHONHOME')
    [void] $startInfo.Environment.Remove('PYTHONPATH')
    if ($Native) { $startInfo.Environment['PATH'] = '' }
    $process = [System.Diagnostics.Process]::new()
    $process.StartInfo = $startInfo
    try {
        $timer = [System.Diagnostics.Stopwatch]::StartNew()
        [void] $process.Start()
        $processHandle = $process.Handle
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $process.StandardInput.NewLine = "`n"
        $process.StandardInput.WriteLine($InputCount)
        $process.StandardInput.Close()
        if (-not $process.WaitForExit(120000)) { $process.Kill($true); throw "$Executable exceeded 120 seconds" }
        $timer.Stop()
        $peakBytes = [PyrustcBench.ProcessMemory]::PeakWorkingSet($processHandle)
        $result = $stdout.GetAwaiter().GetResult().Trim()
        $errorText = $stderr.GetAwaiter().GetResult()
        if ($process.ExitCode -ne 0) { throw "$Executable failed: $errorText" }
        if ($errorText.Trim()) { throw "$Executable wrote unexpected stderr: $errorText" }
        if ($result -ne $Expected) { throw "Incorrect result from $Executable; expected $Expected, received $result" }
        return [pscustomobject]@{ Seconds = $timer.Elapsed.TotalSeconds; PeakWorkingSetBytes = $peakBytes; Result = $result; ExitCode = $process.ExitCode }
    } finally { $process.Dispose() }
}
function Get-Statistics($Runs) {
    $times = @($Runs.Seconds | Sort-Object)
    $middle = [int] [Math]::Floor($times.Count / 2)
    $median = if ($times.Count % 2) { $times[$middle] } else { ($times[$middle - 1] + $times[$middle]) / 2 }
    $mean = ($times | Measure-Object -Average).Average
    $variance = 0.0
    foreach ($time in $times) { $variance += ($time - $mean) * ($time - $mean) }
    return [pscustomobject]@{
        MedianMilliseconds = [Math]::Round(1000 * $median, 3)
        MinimumMilliseconds = [Math]::Round(1000 * $times[0], 3)
        MaximumMilliseconds = [Math]::Round(1000 * $times[-1], 3)
        StandardDeviationMilliseconds = [Math]::Round(1000 * [Math]::Sqrt($variance / $times.Count), 3)
        PeakWorkingSetBytes = ($Runs.PeakWorkingSetBytes | Measure-Object -Maximum).Maximum
    }
}

Push-Location -LiteralPath $projectDirectory
try {
    $toolchainRoot = (& $rustc $toolchain --print sysroot).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'pinned Rust toolchain is unavailable' }
    $rustLld = Join-Path $toolchainRoot 'lib\rustlib\x86_64-pc-windows-gnu\bin\rust-lld.exe'
    $env:PATH = "$(Join-Path $toolchainRoot 'bin');$(Split-Path -Parent $rustLld);$(Join-Path $projectDirectory 'target\toolchain');$originalPath"
    $rustVersion = (& $rustc $toolchain -vV) -join "`n"
    if ($LASTEXITCODE -ne 0) { throw 'cannot query pinned Rust version' }
    $python = (& py "-$PythonVersion" -c 'import sys; print(sys.executable)').Trim()
    if ($LASTEXITCODE -ne 0) { throw 'requested CPython is unavailable' }
    $pythonInfo = (& $python -c 'import json, platform, sys; print(json.dumps({"Version":sys.version,"Executable":sys.executable,"Implementation":platform.python_implementation(),"GilEnabled":sys._is_gil_enabled() if hasattr(sys,"_is_gil_enabled") else None}))') | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cannot query CPython version' }
    $processorInfo = @(Get-CimInstance -ClassName Win32_Processor | ForEach-Object { [pscustomobject]@{ Name = $_.Name.Trim(); PhysicalCores = $_.NumberOfCores; LogicalProcessors = $_.NumberOfLogicalProcessors } })
    $harnessHash = (Get-FileHash -LiteralPath $PSCommandPath -Algorithm SHA256).Hash
    $compiler = Join-Path $projectDirectory 'target\release\pyrustc.exe'
    $beforeBuild = Get-SourceFingerprint
    $compilerBuildSeconds = $null
    if (-not $SkipBuild) {
        $timer = [System.Diagnostics.Stopwatch]::StartNew()
        & (Join-Path $PSScriptRoot 'cargo.ps1') build --release --locked -p pyrustc
        if ($LASTEXITCODE -ne 0) { throw 'release compiler build failed' }
        $timer.Stop(); $compilerBuildSeconds = $timer.Elapsed.TotalSeconds
    }
    if (-not (Test-Path -LiteralPath $compiler)) { throw 'release compiler is missing; omit -SkipBuild' }
    $afterBuild = Get-SourceFingerprint
    $compilerInfo = [pscustomobject]@{
        Version = (& $compiler --version) -join "`n"
        BinarySha256 = (Get-FileHash -LiteralPath $compiler -Algorithm SHA256).Hash
        SourceFingerprintBeforeBuild = $beforeBuild
        SourceFingerprintAfterBuild = $afterBuild
        SourcesChangedDuringBuild = $beforeBuild -ne $afterBuild
        CompilerBuildSeconds = $compilerBuildSeconds
        Toolchain = $toolchain.TrimStart('+')
        RustVersion = $rustVersion
    }
    $selected = if ($Workload -eq 'all') { @($definitions.Keys) } else { @($Workload) }
    $reports = foreach ($name in $selected) {
        $definition = $definitions[$name]
        $inputCount = if ($Count) { $Count } else { $definition.Count }
        if ($name -eq 'loop' -and $inputCount -gt 3000000) { throw 'loop count exceeds the checked-i64 sum-of-squares limit of 3000000' }
        $pythonSource = Join-Path $projectDirectory "benchmarks\$name.py"
        $rustSource = Join-Path $projectDirectory "benchmarks\$($definition.Rust)"
        $adapter = Join-Path $projectDirectory 'benchmarks\cpython_runner.py'
        $compiledProgram = Join-Path $benchmarkDirectory "$name-compiled.exe"
        $rustProgram = Join-Path $benchmarkDirectory "$name-reference.exe"
        $manifestPath = Join-Path $benchmarkDirectory "$name-build.json"
        $pythonHash = (Get-FileHash -LiteralPath $pythonSource -Algorithm SHA256).Hash
        $rustHash = (Get-FileHash -LiteralPath $rustSource -Algorithm SHA256).Hash
        if (-not $SkipBuild) {
            $timer = [System.Diagnostics.Stopwatch]::StartNew()
            & $compiler build $pythonSource -O -o $compiledProgram | Out-Host
            if ($LASTEXITCODE -ne 0) { throw "$name benchmark compilation failed" }
            $timer.Stop(); $applicationBuildSeconds = $timer.Elapsed.TotalSeconds
            $timer = [System.Diagnostics.Stopwatch]::StartNew()
            & $rustc $toolchain $rustSource --edition=2024 -O -C overflow-checks=yes -Z unstable-options -C linker-flavor=gnu-lld -C link-self-contained=yes -C "linker=$rustLld" -o $rustProgram
            if ($LASTEXITCODE -ne 0) { throw "$name Rust reference compilation failed" }
            $timer.Stop()
            $manifest = [pscustomobject]@{
                BuiltAtUtc = [DateTime]::UtcNow.ToString('o'); Compiler = $compilerInfo
                PythonSourceSha256 = $pythonHash; RustSourceSha256 = $rustHash
                CompiledBinarySha256 = (Get-FileHash -LiteralPath $compiledProgram -Algorithm SHA256).Hash
                RustBinarySha256 = (Get-FileHash -LiteralPath $rustProgram -Algorithm SHA256).Hash
                AppBuildSeconds = $applicationBuildSeconds; RustBuildSeconds = $timer.Elapsed.TotalSeconds
                CompilerFlags = @('-O'); RustFlags = @('--edition=2024', '-O', '-C', 'overflow-checks=yes', 'link-self-contained=yes')
            }
            $manifest | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $manifestPath -Encoding utf8
        } else {
            if (-not (Test-Path -LiteralPath $manifestPath)) { throw "$name build manifest is missing; omit -SkipBuild" }
            $manifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json
            if ($manifest.PythonSourceSha256 -ne $pythonHash -or $manifest.RustSourceSha256 -ne $rustHash) { throw "$name sources changed; omit -SkipBuild" }
            if ($manifest.CompiledBinarySha256 -ne (Get-FileHash -LiteralPath $compiledProgram).Hash -or $manifest.RustBinarySha256 -ne (Get-FileHash -LiteralPath $rustProgram).Hash) { throw "$name executable does not match its build manifest" }
            if ($manifest.Compiler.Toolchain -ne $compilerInfo.Toolchain) { throw "$name executable was built using another toolchain" }
        }
        $expected = Get-ExpectedResult $name $inputCount
        $programs = @(
            [pscustomobject]@{ Name = 'pyrustc'; Executable = $compiledProgram; Arguments = @(); Native = $true; Runs = [System.Collections.Generic.List[object]]::new() },
            [pscustomobject]@{ Name = 'Rust'; Executable = $rustProgram; Arguments = @(); Native = $true; Runs = [System.Collections.Generic.List[object]]::new() },
            [pscustomobject]@{ Name = 'CPython'; Executable = $python; Arguments = $(if ($definition.Workers -gt 1) { @($adapter, $pythonSource) } else { @($pythonSource) }); Native = $false; Runs = [System.Collections.Generic.List[object]]::new() }
        )
        $executionOrder = [System.Collections.Generic.List[string]]::new()
        foreach ($program in $programs) { $program | Add-Member -NotePropertyName Warmup -NotePropertyValue (Measure-Program $program.Executable $program.Arguments $inputCount $expected $program.Native) }
        for ($iteration = 0; $iteration -lt $Repetitions; $iteration++) {
            for ($offset = 0; $offset -lt $programs.Count; $offset++) {
                $program = $programs[($iteration + $offset) % $programs.Count]
                $executionOrder.Add($program.Name)
                $run = Measure-Program $program.Executable $program.Arguments $inputCount $expected $program.Native
                $run | Add-Member -NotePropertyName Iteration -NotePropertyValue ($iteration + 1)
                $program.Runs.Add($run)
            }
        }
        $results = foreach ($program in $programs) {
            $statistics = Get-Statistics $program.Runs
            [pscustomobject]@{
                Name = $program.Name; Executable = $program.Executable; Arguments = $program.Arguments
                BinarySha256 = (Get-FileHash -LiteralPath $program.Executable -Algorithm SHA256).Hash
                MedianMilliseconds = $statistics.MedianMilliseconds; MinimumMilliseconds = $statistics.MinimumMilliseconds
                MaximumMilliseconds = $statistics.MaximumMilliseconds; StandardDeviationMilliseconds = $statistics.StandardDeviationMilliseconds
                PeakWorkingSetBytes = $statistics.PeakWorkingSetBytes; Warmup = $program.Warmup; Runs = $program.Runs.ToArray()
            }
        }
        $report = [pscustomobject]@{
            SchemaVersion = 2; GeneratedAtUtc = [DateTime]::UtcNow.ToString('o'); Workload = $name; Algorithm = $definition.Algorithm
            Count = $inputCount; RecommendedCount = $definition.Count; Workers = $definition.Workers; Repetitions = $Repetitions
            IncludesProcessStartup = $true; WarmupsPerProgram = 1; ExecutionOrder = $executionOrder.ToArray()
            Input = [pscustomobject]@{ Stdin = "$inputCount`n"; Sha256 = Get-TextHash "$inputCount`n"; ExpectedResult = $expected; Validator = 'Independent exact integer formula (parallel uses its 8633-element residue period)' }
            BuildWasSkipped = [bool] $SkipBuild; AppBuildSeconds = $manifest.AppBuildSeconds; RustBuildSeconds = $manifest.RustBuildSeconds
            Build = $manifest; Python = $pythonInfo
            Sources = [pscustomobject]@{ Python = $pythonSource; PythonSha256 = $pythonHash; Rust = $rustSource; RustSha256 = $rustHash; Adapter = $adapter; AdapterSha256 = (Get-FileHash -LiteralPath $adapter).Hash; AdapterUsed = $definition.Workers -gt 1; HarnessSha256 = $harnessHash }
            Environment = [pscustomobject]@{ OS = [System.Runtime.InteropServices.RuntimeInformation]::OSDescription; Architecture = [System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString(); LogicalProcessors = [Environment]::ProcessorCount; Processors = $processorInfo; NativePath = ''; PythonEnvironmentRemoved = @('PYTHONHOME', 'PYTHONPATH') }
            Results = @($results)
        }
        $report | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath (Join-Path $benchmarkDirectory "$name-results.json") -Encoding utf8
        Write-Host "$name (count=$inputCount, workers=$($definition.Workers), app build=$([Math]::Round($manifest.AppBuildSeconds, 3))s)"
        $results | Select-Object Name, MedianMilliseconds, PeakWorkingSetBytes | Format-Table | Out-Host
        $report
    }
    if ($Workload -eq 'all') {
        [pscustomobject]@{ SchemaVersion = 2; GeneratedAtUtc = [DateTime]::UtcNow.ToString('o'); Reports = @($reports) } |
            ConvertTo-Json -Depth 14 | Set-Content -LiteralPath (Join-Path $benchmarkDirectory 'all-results.json') -Encoding utf8
    }
} finally {
    $env:PATH = $originalPath
    Pop-Location
}
