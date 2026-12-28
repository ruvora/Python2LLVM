param()
$ErrorActionPreference = 'Stop'

# Official release metadata checked on 2026-12-11:
# https://api.github.com/repos/mstorsjo/llvm-mingw/releases/tags/20261202
# asset digest: sha256:89853ceeae5863c9e69b13576d0da910b586aff5b250a3a4c2951cd71b497158
$releaseTag = '20261202'
$assetName = 'llvm-mingw-20261202-ucrt-x86_64.zip'
$assetUrl = 'https://github.com/mstorsjo/llvm-mingw/releases/download/20261202/llvm-mingw-20261202-ucrt-x86_64.zip'
$expectedHash = '89853CEEAE5863C9E69B13576D0DA910B586AFF5B250A3A4C2951CD71B497158'
$projectDirectory = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
$toolDirectory = Join-Path $projectDirectory 'target\toolchain\llvm-mingw'
$archive = Join-Path $toolDirectory $assetName
$installation = Join-Path $toolDirectory 'llvm-mingw-20261202-ucrt-x86_64'

function Assert-WorkspacePath([string] $Path) {
    $absolute = [IO.Path]::GetFullPath($Path)
    $workspacePrefix = $projectDirectory + [IO.Path]::DirectorySeparatorChar
    if (-not $absolute.StartsWith($workspacePrefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Tool path is outside the workspace: $absolute"
    }
    $toolPrefix = [IO.Path]::GetFullPath((Join-Path $projectDirectory 'target\toolchain')) + [IO.Path]::DirectorySeparatorChar
    if (-not $absolute.StartsWith($toolPrefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Tool path is outside target/toolchain: $absolute"
    }
    # Refuse existing links/junctions instead of assuming textual containment
    # also guarantees filesystem containment.
    $ancestor = $absolute
    while ($ancestor.Length -gt $projectDirectory.Length) {
        if (Test-Path -LiteralPath $ancestor) {
            $item = Get-Item -LiteralPath $ancestor -Force
            if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Tool path contains a link or junction: $ancestor"
            }
        }
        $ancestor = [IO.Path]::GetDirectoryName($ancestor)
    }
    return $absolute
}

$toolDirectory = Assert-WorkspacePath $toolDirectory
$archive = Assert-WorkspacePath $archive
$installation = Assert-WorkspacePath $installation
New-Item -ItemType Directory -Path $toolDirectory -Force | Out-Null
if (-not (Test-Path -LiteralPath $archive -PathType Leaf)) {
    Invoke-WebRequest -Uri $assetUrl -OutFile $archive
}
$actualHash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
if ($actualHash -ne $expectedHash) {
    throw "LLVM MinGW archive SHA256 mismatch. Expected $expectedHash; received $actualHash. The archive was not extracted."
}

$compiler = Join-Path $installation 'bin\x86_64-w64-mingw32-clang.exe'
$archiver = Join-Path $installation 'bin\llvm-ar.exe'
if (-not ((Test-Path -LiteralPath $compiler -PathType Leaf) -and (Test-Path -LiteralPath $archiver -PathType Leaf))) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    if (Test-Path -LiteralPath $installation) {
        $links = @(Get-ChildItem -LiteralPath $installation -Force -Recurse | Where-Object { ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0 })
        if ($links.Count -ne 0) { throw 'Partial LLVM installation contains a link or junction; extraction stopped.' }
    }
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        $expectedPrefix = 'llvm-mingw-20261202-ucrt-x86_64/'
        foreach ($entry in $zip.Entries) {
            if (-not $entry.FullName.StartsWith($expectedPrefix, [StringComparison]::Ordinal)) {
                throw "Unexpected archive root: $($entry.FullName)"
            }
            $destination = [IO.Path]::GetFullPath((Join-Path $toolDirectory $entry.FullName))
            if (-not $destination.StartsWith($installation + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase) -and $destination.TrimEnd('\', '/') -ne $installation) {
                throw "Archive entry escapes installation: $($entry.FullName)"
            }
            # POSIX symlink mode in a ZIP must not be interpreted as a safe file.
            if ((($entry.ExternalAttributes -shr 16) -band 0xF000) -eq 0xA000) {
                throw "Archive contains an unexpected symbolic link: $($entry.FullName)"
            }
        }
    } finally { $zip.Dispose() }
    [IO.Compression.ZipFile]::ExtractToDirectory($archive, $toolDirectory, $true)
}
$compiler = Assert-WorkspacePath $compiler
$archiver = Assert-WorkspacePath $archiver
if (-not ((Test-Path -LiteralPath $compiler -PathType Leaf) -and (Test-Path -LiteralPath $archiver -PathType Leaf))) {
    throw 'Verified LLVM MinGW archive did not contain the expected compiler and archiver.'
}
$compilerVersion = (& $compiler --version | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $compilerVersion -notmatch 'clang version 23\.1\.7') {
    throw "LLVM MinGW compiler version check failed: $compilerVersion"
}
$archiverVersion = (& $archiver --version | Out-String).Trim()
if ($LASTEXITCODE -ne 0) { throw 'LLVM MinGW archiver version check failed.' }
$receipt = [ordered]@{
    schema = 1
    release = $releaseTag
    release_metadata = "https://api.github.com/repos/mstorsjo/llvm-mingw/releases/tags/$releaseTag"
    asset = $assetName
    source = $assetUrl
    archive_sha256 = $actualHash
    installation = $installation
    compiler = $compiler
    compiler_sha256 = (Get-FileHash -LiteralPath $compiler -Algorithm SHA256).Hash
    compiler_version = $compilerVersion
    archiver = $archiver
    archiver_sha256 = (Get-FileHash -LiteralPath $archiver -Algorithm SHA256).Hash
    archiver_version = $archiverVersion
    environment = [ordered]@{
        CC_x86_64_pc_windows_gnu = $compiler
        AR_x86_64_pc_windows_gnu = $archiver
    }
    user_path_changed = $false
}
$receiptPath = Assert-WorkspacePath (Join-Path $toolDirectory 'installation.json')
$receipt | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $receiptPath -Encoding utf8
$receipt | ConvertTo-Json -Depth 5
