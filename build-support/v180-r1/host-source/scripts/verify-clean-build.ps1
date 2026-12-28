$ErrorActionPreference = 'Stop'
$projectDirectory = Split-Path -Parent $PSScriptRoot
$verificationDirectory = Join-Path $projectDirectory ('target\repro\' + [guid]::NewGuid().ToString('N'))
$oldTargetDirectory = $env:CARGO_TARGET_DIR
$oldColor = $env:CARGO_TERM_COLOR
New-Item -ItemType Directory -Path $verificationDirectory -Force | Out-Null
$log = Join-Path $verificationDirectory 'verification.log'
Push-Location -LiteralPath $projectDirectory
try {
    # An unused target directory forces every compiler/runtime/dependency to be
    # rebuilt. SDK subprocesses inherit the same directory for coherent linking.
    $env:CARGO_TARGET_DIR = Join-Path $verificationDirectory 'build'
    $env:CARGO_TERM_COLOR = 'never'
    & (Join-Path $PSScriptRoot 'cargo.ps1') test --workspace --locked --no-fail-fast 2>&1 | Tee-Object -FilePath $log
    $result = $LASTEXITCODE
    $output = [IO.File]::ReadAllText($log)
    $passed = 0
    foreach ($match in [regex]::Matches($output, 'test result: ok\. (\d+) passed;')) { $passed += [int] $match.Groups[1].Value }
    [pscustomobject]@{
        Command='scripts/cargo.ps1 test --workspace --locked --no-fail-fast'
        Toolchain='nightly-2026-12-03-x86_64-pc-windows-gnu'
        TargetDirectory=$env:CARGO_TARGET_DIR
        ExitCode=$result
        Passed=$passed
        CompletedAtUtc=[DateTime]::UtcNow.ToString('o')
        Log=$log
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $verificationDirectory 'result.json') -Encoding utf8
    if ($result -ne 0) { throw "Clean workspace verification failed; see $log" }
    Write-Output "Clean build passed: $passed tests. Evidence: $verificationDirectory"
} finally {
    $env:CARGO_TARGET_DIR = $oldTargetDirectory
    $env:CARGO_TERM_COLOR = $oldColor
    Pop-Location
}
