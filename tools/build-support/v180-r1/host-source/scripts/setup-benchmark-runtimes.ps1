# Downloads official Windows builds into the workspace without installation or PATH changes.
$ErrorActionPreference = 'Stop'
$projectDirectory = Split-Path -Parent $PSScriptRoot
$runtimeDirectory = Join-Path $projectDirectory 'target\toolchain\bench-runtimes'
New-Item -ItemType Directory -Path $runtimeDirectory -Force | Out-Null

$downloads = @(
    [pscustomobject]@{
        Name = 'PyPy archive'
        File = 'pypy3.12-v8.1.1-win64.zip'
        Url = 'https://downloads.python.org/pypy/pypy3.12-v8.1.1-win64.zip'
        Sha256 = '39B99A9D44966EB7E3DADDB62263667D36015D8A6CB781F66A98E9E5C6791DB7'
        ChecksumSource = 'https://pypy.org/checksums.html'
    },
    [pscustomobject]@{
        Name = 'CPython 3.12 embeddable archive'
        File = 'python-3.12.10-embed-amd64.zip'
        Url = 'https://www.python.org/ftp/python/3.12.10/python-3.12.10-embed-amd64.zip'
        Sha256 = '4ACBED6DD1C744B0376E3B1CF57CE906F9DC9E95E68824584C8099A63025A3C3'
        ChecksumSource = 'https://www.python.org/ftp/python/3.12.10/python-3.12.10-embed-amd64.zip.sigstore'
    },
    [pscustomobject]@{
        Name = 'RustPython executable'
        File = 'rustpython.exe'
        Url = 'https://github.com/RustPython/RustPython/releases/download/2026-12-07-main-111/rustpython-release-Windows-x86_64-pc-windows-msvc.exe'
        Sha256 = 'CD0DBF7F9A7C74C352FE68D411F83B938C3FA7D374B1C31891AF462B44B05C90'
        ChecksumSource = 'https://api.github.com/repos/RustPython/RustPython/releases/tags/2026-12-07-main-111'
    },
    [pscustomobject]@{
        Name = 'RustPython standard library'
        File = 'rustpython-lib.zip'
        Url = 'https://github.com/RustPython/RustPython/releases/download/2026-12-07-main-111/rustpython-lib.zip'
        Sha256 = '3CAF2EC780C82DF0B22BF6DFE373D975357941BA839EBDC4C3C8659E6DFB6CB7'
        ChecksumSource = 'https://api.github.com/repos/RustPython/RustPython/releases/tags/2026-12-07-main-111'
    }
)
foreach ($download in $downloads) {
    $path = Join-Path $runtimeDirectory $download.File
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        Invoke-WebRequest $download.Url -OutFile $path
    }
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $download.Sha256) {
        throw "Checksum mismatch: $($download.Name)"
    }
}

$pypyDirectory = Join-Path $runtimeDirectory 'pypy3.12-v8.1.1-win64'
$cpythonDirectory = Join-Path $runtimeDirectory 'cpython-3.12.10'
$rustpythonLibrary = Join-Path $runtimeDirectory 'rustpython-2026-12-07-lib'
if (-not (Test-Path -LiteralPath (Join-Path $pypyDirectory 'pypy3.exe'))) {
    Expand-Archive -LiteralPath (Join-Path $runtimeDirectory 'pypy3.12-v8.1.1-win64.zip') -DestinationPath $runtimeDirectory
}
if (-not (Test-Path -LiteralPath (Join-Path $cpythonDirectory 'python.exe'))) {
    Expand-Archive -LiteralPath (Join-Path $runtimeDirectory 'python-3.12.10-embed-amd64.zip') -DestinationPath $cpythonDirectory
}
if (-not (Test-Path -LiteralPath (Join-Path $rustpythonLibrary 'Lib\os.py'))) {
    Expand-Archive -LiteralPath (Join-Path $runtimeDirectory 'rustpython-lib.zip') -DestinationPath $rustpythonLibrary -Force
}

$runtimeSpecifications = @(
    [pscustomobject]@{
        Name = 'CPython 3.12'; Executable = (Join-Path $cpythonDirectory 'python.exe'); Environment = @{}
        Download = 'python-3.12.10-embed-amd64.zip'; ExecutionMode = 'Official release bytecode interpreter'
    },
    [pscustomobject]@{
        Name = 'PyPy'; Executable = (Join-Path $pypyDirectory 'pypy3.exe'); Environment = @{}
        Download = 'pypy3.12-v8.1.1-win64.zip'; ExecutionMode = 'Default tracing JIT enabled'
    },
    [pscustomobject]@{
        Name = 'RustPython'; Executable = (Join-Path $runtimeDirectory 'rustpython.exe')
        Environment = @{ RUSTPYTHONPATH = (Join-Path $rustpythonLibrary 'Lib') }
        Download = 'rustpython.exe'; ExecutionMode = 'Default bytecode execution; explicit function.__jit__() is available'
    }
)
$probe = @'
import json, platform, sys, time, threading
print(json.dumps({
    "Version": sys.version,
    "Implementation": platform.python_implementation(),
    "Executable": sys.executable,
    "LanguageVersion": list(sys.version_info),
    "GilEnabled": sys._is_gil_enabled() if hasattr(sys, "_is_gil_enabled") else None,
    "JitApiAvailable": hasattr(lambda: None, "__jit__")
}))
'@
$originalRustPythonPath = $env:RUSTPYTHONPATH
try {
    $runtimes = foreach ($runtime in $runtimeSpecifications) {
        $env:RUSTPYTHONPATH = $runtime.Environment['RUSTPYTHONPATH']
        $version = (& $runtime.Executable -c $probe) | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw "Runtime smoke test failed: $($runtime.Name)" }
        $relativeExecutable = [IO.Path]::GetRelativePath($projectDirectory, $runtime.Executable).Replace('\', '/')
        $version.Executable = $relativeExecutable
        $recordedEnvironment = @{}
        if ($runtime.Environment.ContainsKey('RUSTPYTHONPATH')) {
            $recordedEnvironment['RUSTPYTHONPATH'] = [IO.Path]::GetRelativePath($projectDirectory, $runtime.Environment['RUSTPYTHONPATH']).Replace('\', '/')
        }
        [pscustomobject]@{
            Name = $runtime.Name
            Executable = $relativeExecutable
            ExecutableRelativePath = $relativeExecutable
            ExecutableSha256 = (Get-FileHash -LiteralPath $runtime.Executable -Algorithm SHA256).Hash
            Environment = $recordedEnvironment
            ExecutionMode = $runtime.ExecutionMode
            Version = $version
            Download = $runtime.Download
        }
    }
} finally {
    $env:RUSTPYTHONPATH = $originalRustPythonPath
}
$record = [pscustomobject]@{
    SchemaVersion = 1
    PreparedAtUtc = [DateTime]::UtcNow.ToString('o')
    SetupCommand = 'pwsh -NoProfile -File scripts/setup-benchmark-runtimes.ps1'
    Downloads = $downloads
    Runtimes = @($runtimes)
    RustPythonCommit = '9ebf94835fd58450d632779bf327605e3b255d1e'
    RustPythonRelease = '2026-12-07-main-111 (pre-release)'
    RustPythonReleaseBuildFeatures = @('stdlib','stdio','importlib','encodings','sqlite','host_env','ssl-rustls-aws-lc','threading','jit','doc')
    RustPythonReleaseWorkflow = 'https://github.com/RustPython/RustPython/blob/9ebf94835fd58450d632779bf327605e3b255d1e/.github/workflows/release.yml'
    RustPythonJitApiSource = 'https://github.com/RustPython/RustPython/blob/9ebf94835fd58450d632779bf327605e3b255d1e/crates/vm/src/builtins/function.rs'
    RustPythonStandardLibraryRelativePath = 'target/toolchain/bench-runtimes/rustpython-2026-12-07-lib/Lib'
    PythonVersionCaveat = 'PyPy implements Python 3.12.15. CPython 3.12.10 is the last full-maintenance release with official Windows binaries: same minor language version, different micro version. RustPython is a Python 3.15 alpha implementation, not CPython 3.12 parity.'
    Python312ReleaseSource = 'https://www.python.org/downloads/release/python-31210/'
    HostChanges = 'Workspace-local extraction only; no system installation and no user PATH changes'
}
$recordPath = Join-Path $projectDirectory 'benchmarks\runtime-provenance.json'
$record | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $recordPath -Encoding utf8
$runtimes | Select-Object Name,Executable,ExecutionMode | Format-Table
Write-Output "Runtime provenance: $recordPath"
