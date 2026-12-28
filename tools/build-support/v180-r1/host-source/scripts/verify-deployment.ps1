param([Parameter(Mandatory)] [string] $Executable, [string] $ExpectedOutput, [string] $InputText = '')
$ErrorActionPreference = 'Stop'
$binary = (Resolve-Path -LiteralPath $Executable).Path
$rustc = Join-Path $env:USERPROFILE '.cargo\bin\rustc.exe'
$toolchainRoot = (& $rustc '+nightly-2026-12-03-x86_64-pc-windows-gnu' --print sysroot).Trim()
$readobj = Join-Path $toolchainRoot 'lib\rustlib\x86_64-pc-windows-gnu\bin\llvm-readobj.exe'
$imports = (& $readobj --coff-imports $binary) -join "`n"
if ($LASTEXITCODE -ne 0) { throw 'PE import inspection failed' }
$dlls = [regex]::Matches($imports, '(?m)^\s*Name: (.+\.dll)\s*$') | ForEach-Object { $_.Groups[1].Value }
if (-not $dlls) { throw 'No Windows DLL imports were found' }
$allowed = '^(?i)(api-ms-win-.+|ext-ms-win-.+|kernel32|ntdll|advapi32|bcrypt|bcryptprimitives|userenv|ws2_32|shell32|ole32|secur32|normaliz|dbghelp|msvcrt|ucrtbase)\.dll$'
foreach ($dll in $dlls) { if ($dll -notmatch $allowed) { throw "External runtime dependency: $dll" } }
$startInfo = [System.Diagnostics.ProcessStartInfo]::new()
$startInfo.FileName = $binary
$startInfo.WorkingDirectory = Split-Path -Parent $binary
$startInfo.UseShellExecute = $false
$startInfo.RedirectStandardInput = $true
$startInfo.RedirectStandardOutput = $true
$startInfo.RedirectStandardError = $true
$systemRoot = $env:SystemRoot
$startInfo.Environment.Clear()
$startInfo.Environment['SystemRoot'] = $systemRoot
$startInfo.Environment['WINDIR'] = $systemRoot
$startInfo.Environment['PATH'] = ''
$process = [System.Diagnostics.Process]::new()
$process.StartInfo = $startInfo
[void] $process.Start()
$stdout = $process.StandardOutput.ReadToEndAsync()
$stderr = $process.StandardError.ReadToEndAsync()
$process.StandardInput.Write($InputText)
$process.StandardInput.Close()
if (-not $process.WaitForExit(60000)) { $process.Kill($true); $process.Dispose(); throw 'Isolated process exceeded 60 seconds' }
$output = $stdout.GetAwaiter().GetResult().Replace("`r`n", "`n")
$errorText = $stderr.GetAwaiter().GetResult()
if ($process.ExitCode -ne 0) { throw "Isolated process failed: $errorText" }
if ($PSBoundParameters.ContainsKey('ExpectedOutput') -and $output.TrimEnd() -ne $ExpectedOutput.TrimEnd()) { throw "Unexpected output: $output" }
[pscustomobject]@{ Binary = $binary; Sha256 = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash; DllImports = @($dlls); ExitCode = $process.ExitCode; Output = $output; Environment = 'Only Windows system variables; empty PATH; no Python/Rust environment' }
$process.Dispose()
