param([ValidateSet('x86_64-pc-windows-gnu','x86_64-pc-windows-msvc')] [string] $Target='x86_64-pc-windows-msvc')
$ErrorActionPreference='Stop'
$projectDirectory=Split-Path -Parent $PSScriptRoot
$stageDirectory=Join-Path $projectDirectory ('target\packages\integration-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stageDirectory -Force | Out-Null
$executable=Join-Path $stageDirectory 'integration.exe'
Push-Location -LiteralPath $projectDirectory
try {
    & (Join-Path $PSScriptRoot 'cargo.ps1') build --release --workspace --locked
    if ($LASTEXITCODE -ne 0) {throw 'Release workspace build failed'}
    if ($Target -ne 'x86_64-pc-windows-gnu') {
        & (Join-Path $PSScriptRoot 'cargo.ps1') build --release --locked -p pyrustc-runtime --target $Target
        if ($LASTEXITCODE -ne 0) {throw 'Target runtime build failed; prepare the target with scripts/setup.ps1 -Msvc'}
    }
    & (Join-Path $PSScriptRoot 'cargo.ps1') run --release -p pyrustc -- build examples/integration/main.py --target $Target -O -o $executable
    if ($LASTEXITCODE -ne 0) {throw 'Native program build failed'}
    $prefix="thread 6 [6] True`nstream 1 7`nreturn 9`nclosure 7 9`nasync [6, 6] 11.0`n"
    $expectedNormal=$prefix+"events ['enter', 'throw', 'generator-finally', 'exit', 'async-enter', 'cancel-clean', 'cancel', 'async-exit']`n"
    $expectedError=$prefix+"events ['enter', 'native-error', 'throw', 'generator-finally', 'exit', 'async-enter', 'cancel-clean', 'cancel', 'async-exit']`n"
    $normalVerification=& (Join-Path $PSScriptRoot 'verify-deployment.ps1') -Executable $executable -InputText "0`n" -ExpectedOutput $expectedNormal
    $verification=& (Join-Path $PSScriptRoot 'verify-deployment.ps1') -Executable $executable -InputText "1`n" -ExpectedOutput $expectedError
    [pscustomobject]@{Normal=$normalVerification;NativeError=$verification} | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $stageDirectory 'verification.json') -Encoding utf8
    @'
# pyrustc native integration example

Run on Windows x86_64 from PowerShell:

```powershell
"0" | .\integration.exe
"1" | .\integration.exe
.\test-package.ps1
```

Mode 1 additionally handles an error from the native Rust SDK. Both modes
exercise modules, generics, shared objects, closures, native threads,
generators, async cancellation, awaited cleanup, and the gcd package.
Python, Rust and the project sources are not needed to run this executable.

`verification.json` records the SHA256, Windows DLL imports and an execution
with an empty PATH and no Python/Rust environment. This was tested on the
development Windows host; a separate clean Windows installation has not yet
been verified. `THIRD-PARTY-NOTICES.txt` contains distribution license terms.
`test-package.ps1` checks the packaged hash and both expected outputs using
built-in Windows PowerShell. Run it on the destination Windows machine and
keep its `execution-report.json` as the separate machine's validation record.
'@ | Set-Content -LiteralPath (Join-Path $stageDirectory 'README.md') -Encoding utf8
    Copy-Item -LiteralPath examples/integration/gcd/LICENSE -Destination (Join-Path $stageDirectory 'gcd-MIT-LICENSE.txt')
    Copy-Item -LiteralPath examples/integration/gcd/PROVENANCE.json -Destination (Join-Path $stageDirectory 'gcd-PROVENANCE.json')
    Copy-Item -LiteralPath scripts/test-package.ps1 -Destination (Join-Path $stageDirectory 'test-package.ps1')
    & (Join-Path $PSScriptRoot 'write-native-notices.ps1') -Destination (Join-Path $stageDirectory 'THIRD-PARTY-NOTICES.txt') -Target $Target
    $destination=Join-Path $projectDirectory "dist\integration-$Target.zip"
    New-Item -ItemType Directory -Path (Split-Path -Parent $destination) -Force | Out-Null
    Compress-Archive -Path (Join-Path $stageDirectory '*') -DestinationPath $destination -Force
    [pscustomobject]@{Package=$destination;Sha256=(Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash;Target=$Target;Validation='PE imports plus isolated host process; separate clean Windows test still required'}
} finally {Pop-Location}
