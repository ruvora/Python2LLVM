param([switch] $Msvc)
$ErrorActionPreference = 'Stop'
$projectDirectory = Split-Path -Parent $PSScriptRoot
$toolDirectory = Join-Path $projectDirectory 'target\toolchain'
$rustupExecutable = Join-Path $env:USERPROFILE '.cargo\bin\rustup.exe'
$toolchain = 'nightly-2026-12-03-x86_64-pc-windows-gnu'
New-Item -ItemType Directory -Path $toolDirectory -Force | Out-Null
if (-not (Test-Path -LiteralPath $rustupExecutable)) {
    $installer = Join-Path $toolDirectory 'rustup-init.exe'
    Invoke-WebRequest 'https://win.rustup.rs/x86_64' -OutFile $installer
    & $installer -y --no-modify-path --default-toolchain none --default-host x86_64-pc-windows-gnu
    if ($LASTEXITCODE -ne 0) { throw 'Rustup installation failed' }
}
& $rustupExecutable toolchain install $toolchain --profile minimal --component rustc-dev --component llvm-tools --component rust-src --component rustfmt
if ($LASTEXITCODE -ne 0) { throw 'Pinned Rust toolchain installation failed' }
if ($Msvc) {
    & $rustupExecutable target add --toolchain $toolchain x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'MSVC Rust target installation failed' }
    $xwinDirectory = Join-Path $toolDirectory 'xwin'
    $xwin = Join-Path $xwinDirectory 'xwin-0.10.0-x86_64-pc-windows-msvc\xwin.exe'
    if (-not (Test-Path -LiteralPath $xwin)) {
        New-Item -ItemType Directory -Path $xwinDirectory -Force | Out-Null
        $archive = Join-Path $xwinDirectory 'xwin.tar.gz'
        Invoke-WebRequest 'https://github.com/Jake-Shadle/xwin/releases/download/0.10.0/xwin-0.10.0-x86_64-pc-windows-msvc.tar.gz' -OutFile $archive
        $expectedHash = '96E83665EF5C1406AABD0BE603A8D08E67E604F36FDA630B6807EE948A614E26'
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $expectedHash) { throw 'xwin archive checksum mismatch' }
        & tar -xzf $archive -C $xwinDirectory
        if ($LASTEXITCODE -ne 0) { throw 'xwin extraction failed' }
    }
    $sdkDirectory = Join-Path $toolDirectory 'msvc-winsysroot'
    # xwin displays Microsoft's SDK license and records acceptance in its cache.
    & $xwin --accept-license --cache-dir (Join-Path $toolDirectory 'xwin-cache') --arch x86_64 splat --disable-symlinks --use-winsysroot-style --preserve-ms-arch-notation --output $sdkDirectory
    if ($LASTEXITCODE -ne 0) { throw 'Windows SDK preparation failed' }
}
& (Join-Path $PSScriptRoot 'setup-c-toolchain.ps1')
if ($LASTEXITCODE -ne 0) { throw 'Native C toolchain preparation failed' }
Push-Location -LiteralPath $projectDirectory
try {
    & (Join-Path $PSScriptRoot 'cargo.ps1') build --workspace --locked
    if ($LASTEXITCODE -ne 0) { throw 'Workspace build failed' }
    if ($Msvc) {
        & (Join-Path $PSScriptRoot 'cargo.ps1') build -p pyrustc-runtime -p pyrustc-sdk-example --locked --target x86_64-pc-windows-msvc
        if ($LASTEXITCODE -ne 0) { throw 'MSVC runtime build failed' }
    }
} finally { Pop-Location }
Write-Output 'Build tools are ready. The user PATH was not changed.'
