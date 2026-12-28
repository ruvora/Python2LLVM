# Runs inside the extracted native package using built-in Windows PowerShell.
# No Python, Rust compiler, LLVM tools, or repository checkout is required.
$ErrorActionPreference = 'Stop'
$executable = Join-Path $PSScriptRoot 'integration.exe'
$record = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'verification.json') -Raw | ConvertFrom-Json
$hash = (Get-FileHash -LiteralPath $executable -Algorithm SHA256).Hash
if ($hash -ne $record.Normal.Sha256 -or $hash -ne $record.NativeError.Sha256) { throw 'Executable checksum does not match the package verification record' }
$results = @()
foreach ($mode in 0, 1) {
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = $executable
    $start.WorkingDirectory = $PSScriptRoot
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.EnvironmentVariables.Clear()
    $start.EnvironmentVariables['SystemRoot'] = $env:SystemRoot
    $start.EnvironmentVariables['WINDIR'] = $env:SystemRoot
    $start.EnvironmentVariables['PATH'] = ''
    $process = New-Object System.Diagnostics.Process
    try {
        $process.StartInfo = $start
        [void] $process.Start()
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $process.StandardInput.WriteLine($mode)
        $process.StandardInput.Close()
        if (-not $process.WaitForExit(30000)) { $process.Kill(); throw 'Native integration example exceeded 30 seconds' }
        $output = $stdout.GetAwaiter().GetResult().Replace("`r`n", "`n")
        $errorOutput = $stderr.GetAwaiter().GetResult()
        $expected = if ($mode -eq 0) { $record.Normal.Output } else { $record.NativeError.Output }
        if ($process.ExitCode -ne 0 -or $errorOutput -ne '' -or $output -ne $expected) { throw "Mode $mode failed: exit $($process.ExitCode)`n$errorOutput`n$output" }
        $results += [pscustomobject]@{Mode=$mode;ExitCode=$process.ExitCode;Output=$output}
    } finally { $process.Dispose() }
}
$report = [pscustomobject]@{
    ExecutableSha256=$hash
    WindowsVersion=[Environment]::OSVersion.VersionString
    Is64BitOperatingSystem=[Environment]::Is64BitOperatingSystem
    PowerShellVersion=$PSVersionTable.PSVersion.ToString()
    TestedAtUtc=[DateTime]::UtcNow.ToString('o')
    Environment='Only Windows system variables; empty PATH'
    Results=$results
}
$report | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $PSScriptRoot 'execution-report.json') -Encoding UTF8
Write-Output 'Both native modes passed. Results saved in execution-report.json.'
