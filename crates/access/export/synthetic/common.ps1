#requires -Version 5.1
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\export.ps1') -DeadlineTicks 0
. (Join-Path $PSScriptRoot '..\package.ps1')
. (Join-Path $PSScriptRoot 'fixture-dpi.ps1')
$script:FixtureWatchdog = Join-Path $PSScriptRoot '..\watchdog.ps1'
$script:FixtureAccessMilliseconds = 150000
$script:FixtureLocale = ';LANGID=0x0409;CP=1252;COUNTRY=0'

function New-FixtureFolder([string]$Directory) {
    (New-Item -ItemType Directory -Path $Directory).FullName
}

function Invoke-FixtureEngine([string]$Path, [bool]$Create, [scriptblock]$Build) {
    $engine = New-Object -ComObject DAO.DBEngine.120
    try {
        $db = if ($Create) { $engine.CreateDatabase($Path, $script:FixtureLocale, 128) }
            else { $engine.OpenDatabase($Path) }
        try { & $Build $db }
        finally {
            try { $db.Close() }
            finally { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($db) }
        }
    } finally { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($engine) }
}

function Add-FixtureRelation($Db, [string]$Name, [string]$Table, [string]$Foreign,
    [string]$Column, [string]$ForeignColumn, [int]$Flags) {
    $relation = $Db.CreateRelation($Name, $Table, $Foreign, $Flags)
    $field = $relation.CreateField($Column)
    $field.ForeignName = $ForeignColumn
    $relation.Fields.Append($field)
    $Db.Relations.Append($relation)
}

function Add-FixtureProperty($Object, [string]$Name, [int]$Type, $Value) {
    $Object.Properties.Append($Object.CreateProperty($Name, $Type, $Value))
}

function Invoke-FixtureAccess([string]$Database, [scriptblock]$Build, [switch]$Layout96Dpi) {
    $app = $process = $watch = $probeFolder = $null
    $opened = $false
    $folder = [IO.Path]::GetDirectoryName($Database)
    $signal = Join-Path $folder 'fixture-watch'
    try {
        if ($Layout96Dpi) {
            $probeFolder = New-FixtureFolder (Join-Path $folder 'layout-probe')
            $probe = Join-Path $probeFolder 'probe.accdb'
            Invoke-FixtureEngine $probe $true {
                param($db)
                $db.Execute('CREATE TABLE ProbeRows (Id AUTOINCREMENT CONSTRAINT pk_probe PRIMARY KEY, Label TEXT(20))')
            }
            $process = Start-FixtureLayoutAccess $probe
        } else {
            $before = @(Get-Process -Name MSACCESS -ErrorAction SilentlyContinue | ForEach-Object Id)
            $app = New-Object -ComObject Access.Application
            $created = @(Get-Process -Name MSACCESS -ErrorAction SilentlyContinue | Where-Object { $_.Id -notin $before })
            if ($created.Count -ne 1) { throw 'Could not identify exactly one new Access process.' }
            $process = $created[0]
        }
        [void]$process.Handle
        $args = @('-NoLogo', '-NoProfile', '-NonInteractive', '-File', $script:FixtureWatchdog,
            '-AccessId', [string]$process.Id, '-StartTicks', [string]$process.StartTime.ToUniversalTime().Ticks,
            '-Milliseconds', [string]$script:FixtureAccessMilliseconds, '-State', $signal)
        $info = [Diagnostics.ProcessStartInfo]::new((Get-WindowsPowerShell ([Environment]::Is64BitProcess)), (Format-ProcessArguments $args))
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $watch = [Diagnostics.Process]::Start($info)
        $ready = [Diagnostics.Stopwatch]::StartNew()
        while ($null -eq (Get-WatchState $signal) -and -not $watch.HasExited -and $ready.ElapsedMilliseconds -lt 5000) {
            Start-Sleep -Milliseconds 25
        }
        if ((Get-WatchState $signal) -ne 'armed') { throw 'The fixture watchdog did not arm.' }
        if ($Layout96Dpi) {
            $app = Get-FixtureLayoutApplication $process $probe
            $opened = $true
        }
        # Access does not let automation hide a window opened by its launcher.
        if (-not $Layout96Dpi) { $app.Visible = $false }
        $app.AutomationSecurity = 3
        if ($app.AutomationSecurity -ne 3 -or (-not $Layout96Dpi -and $app.Visible)) {
            throw 'Access did not confirm safe automation settings.'
        }
        if ($Layout96Dpi) {
            Assert-FixtureLayout96Dpi $app $probeFolder
            $app.CloseCurrentDatabase()
            $opened = $false
        }
        $app.OpenCurrentDatabase($Database, $true)
        $opened = $true
        & $Build $app
    } finally {
        try {
            if ($null -ne $process -and -not $process.HasExited -and (Get-WatchState $signal) -notin 'fired', 'failed') {
                if ($opened) {
                    try {
                        [void](Close-StartupObjects $app 'Forms' 2)
                        [void](Close-StartupObjects $app 'Reports' 3)
                        $app.CloseCurrentDatabase()
                    } finally { try { $app.Quit(2) } catch { } }
                } elseif ($null -ne $app) { try { $app.Quit(2) } catch { } }
                if (-not $process.WaitForExit(2000) -and (Get-WatchState $signal) -notin 'fired', 'failed') {
                    Stop-Process -Id $process.Id -Force
                    if (-not $process.WaitForExit(2000)) { throw 'Access did not exit when ended after Quit.' }
                }
            }
        } finally {
            try {
                if ($null -ne $watch) {
                    if ((Get-WatchState $signal) -eq 'fired') { [void]$watch.WaitForExit(2500) }
                    if ((Get-WatchState $signal) -in 'fired', 'ended', 'failed') {
                        throw 'The fixture watchdog fired; Access did not finish in time.'
                    }
                }
            } finally {
                if ($null -ne $watch) {
                    if (-not $watch.HasExited) { Stop-Process -Id $watch.Id -Force }
                    $watch.Dispose()
                }
                if ($null -ne $process) { $process.Dispose() }
                if ($null -ne $app) { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
                [IO.File]::Delete($signal)
                if ($probeFolder) { [IO.Directory]::Delete($probeFolder, $true) }
            }
        }
    }
}

function Save-FixtureObject($App, [int]$Kind, [string]$Original, [string]$Name) {
    $App.DoCmd.Save($Kind, $Original)
    $App.DoCmd.Close($Kind, $Original, 1)
    $App.DoCmd.Rename($Name, $Kind, $Original)
}

function Import-FixtureText($App, [int]$Kind, [string]$Name, [string]$Text, [Text.Encoding]$Encoding) {
    $path = Join-Path ([IO.Path]::GetDirectoryName($App.CurrentProject.FullName)) 'import.txt'
    [IO.File]::WriteAllText($path, $Text, $Encoding)
    try { $App.LoadFromText($Kind, $Name, $path) }
    finally { [IO.File]::Delete($path) }
}
