#requires -Version 5.1
param(
    [int]$AccessId,
    [long]$StartTicks,
    [int]$Milliseconds,
    [string]$State
)

$ErrorActionPreference = 'Stop'
try { $process = [Diagnostics.Process]::GetProcessById($AccessId) }
catch { exit 1 }
try {
    if ($process.StartTime.ToUniversalTime().Ticks -ne $StartTicks) { exit 1 }
    [void]$process.Handle
    [IO.File]::WriteAllText($State, 'armed')
    if (-not $process.WaitForExit($Milliseconds)) {
        [IO.File]::WriteAllText($State, 'fired')
        try {
            if (-not $process.HasExited) { Stop-Process -Id $AccessId -Force }
            if (-not $process.WaitForExit(2000)) { throw 'Access did not exit.' }
            [IO.File]::WriteAllText($State, 'ended')
        } catch {
            [IO.File]::WriteAllText($State, 'failed')
            exit 1
        }
    }
} finally { $process.Dispose() }
