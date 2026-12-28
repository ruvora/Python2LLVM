$ErrorActionPreference = 'Stop'
$cargoArguments = $args
$cargoExecutable = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
$rustcExecutable = Join-Path $env:USERPROFILE '.cargo\bin\rustc.exe'
$toolchain = '+nightly-2026-12-03-x86_64-pc-windows-gnu'
$toolchainRoot = (& $rustcExecutable $toolchain --print sysroot).Trim()
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$originalPath = $env:PATH
$originalCc = $env:CC_x86_64_pc_windows_gnu
$originalAr = $env:AR_x86_64_pc_windows_gnu
try {
    $compilerBin = Join-Path $toolchainRoot 'bin'
    $linkerBin = Join-Path $toolchainRoot 'lib\rustlib\x86_64-pc-windows-gnu\bin'
    $localToolBin = Join-Path $PSScriptRoot '..\target\toolchain'
    New-Item -ItemType Directory -Path $localToolBin -Force | Out-Null
    $dlltool = Join-Path $localToolBin 'dlltool.exe'
    if (!(Test-Path -LiteralPath $dlltool)) {
        Copy-Item -LiteralPath (Join-Path $linkerBin 'llvm-ar.exe') -Destination $dlltool
    }
    $env:PATH = "$compilerBin;$linkerBin;$localToolBin;$originalPath"
    $nativeCc = Join-Path $localToolBin 'llvm-mingw\llvm-mingw-20261202-ucrt-x86_64\bin\x86_64-w64-mingw32-clang.exe'
    $nativeAr = Join-Path $localToolBin 'llvm-mingw\llvm-mingw-20261202-ucrt-x86_64\bin\llvm-ar.exe'
    if (-not $originalCc -and (Test-Path -LiteralPath $nativeCc)) { $env:CC_x86_64_pc_windows_gnu = $nativeCc }
    if (-not $originalAr -and (Test-Path -LiteralPath $nativeAr)) { $env:AR_x86_64_pc_windows_gnu = $nativeAr }
    & $cargoExecutable $toolchain @cargoArguments
    $cargoResult = $LASTEXITCODE
} finally {
    $env:PATH = $originalPath
    if ($null -eq $originalCc) { Remove-Item Env:CC_x86_64_pc_windows_gnu -ErrorAction SilentlyContinue } else { $env:CC_x86_64_pc_windows_gnu=$originalCc }
    if ($null -eq $originalAr) { Remove-Item Env:AR_x86_64_pc_windows_gnu -ErrorAction SilentlyContinue } else { $env:AR_x86_64_pc_windows_gnu=$originalAr }
}
exit $cargoResult
