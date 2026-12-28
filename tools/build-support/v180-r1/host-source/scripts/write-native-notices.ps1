param([Parameter(Mandatory)] [string] $Destination, [string] $Target='x86_64-pc-windows-gnu')
$ErrorActionPreference = 'Stop'
$projectDirectory = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $projectDirectory
try {
    $metadataText = & (Join-Path $PSScriptRoot 'cargo.ps1') metadata --locked --offline --filter-platform $Target --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read locked native dependency metadata' }
    $metadata = ($metadataText -join "`n") | ConvertFrom-Json
    $packages = @{}
    foreach ($package in $metadata.packages) { $packages[$package.id] = $package }
    $nodes = @{}
    foreach ($node in $metadata.resolve.nodes) { $nodes[$node.id] = $node }
    $visited = [Collections.Generic.HashSet[string]]::new()
    $pending = [Collections.Generic.Queue[string]]::new()
    foreach ($package in $metadata.packages) {
        if ($package.name -in @('pyrustc-runtime', 'pyrustc-sdk-example')) { $pending.Enqueue($package.id) }
    }
    while ($pending.Count -gt 0) {
        $id = $pending.Dequeue()
        if (-not $visited.Add($id)) { continue }
        foreach ($dependency in $nodes[$id].dependencies) { $pending.Enqueue($dependency) }
    }
    $contents = [Collections.Generic.List[string]]::new()
    $contents.Add("Third-party notices for the native integration executable`nGenerated from Cargo.lock and the installed pinned Rust distribution.`nCompiler-only parser dependencies are not linked into this executable.")
    foreach ($id in ($visited | Sort-Object)) {
        $package = $packages[$id]
        if (-not $package.source) { continue }
        $contents.Add("`n============================================================`n$($package.name) $($package.version)`nLicense expression: $($package.license)`nSource: $($package.source)`n")
        $directory = Split-Path -Parent $package.manifest_path
        $licenses = @(Get-ChildItem -LiteralPath $directory -File | Where-Object { $_.Name -match '^(LICENSE|LICENCE|NOTICE|COPYRIGHT)' } | Sort-Object Name)
        if ($licenses.Count -eq 0) { throw "License text missing for $($package.name)" }
        foreach ($license in $licenses) { $contents.Add("--- $($license.Name) ---`n" + [IO.File]::ReadAllText($license.FullName)) }
    }
    $rustc = Join-Path $env:USERPROFILE '.cargo\bin\rustc.exe'
    $toolchainRoot = (& $rustc '+nightly-2026-12-03-x86_64-pc-windows-gnu' --print sysroot).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot locate pinned Rust license texts' }
    $rustDocumentation = Join-Path $toolchainRoot 'share\doc\rust'
    $contents.Add("`n============================================================`nRust standard library and bundled compiler support`n" + ((& $rustc '+nightly-2026-12-03-x86_64-pc-windows-gnu' -vV) -join "`n"))
    $rustCopyright = Join-Path $rustDocumentation 'COPYRIGHT-library.html'
    if (-not (Test-Path -LiteralPath $rustCopyright)) { throw 'Rust standard library copyright document missing' }
    $licenseDirectory = Join-Path ([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($Destination))) 'licenses'
    New-Item -ItemType Directory -Path $licenseDirectory -Force | Out-Null
    Copy-Item -LiteralPath $rustCopyright -Destination (Join-Path $licenseDirectory 'Rust-COPYRIGHT-library.html')
    $contents.Add('The complete, unmodified Rust standard library copyright and license document is included in licenses/Rust-COPYRIGHT-library.html.')
    $contents.Add("`n============================================================`ngcd 0.1.0`n" + [IO.File]::ReadAllText((Join-Path $projectDirectory 'examples\integration\gcd\LICENSE')))
    $contents -join "`n" | Set-Content -LiteralPath $Destination -Encoding utf8
} finally { Pop-Location }
