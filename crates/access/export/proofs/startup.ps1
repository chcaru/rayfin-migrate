#requires -Version 5.1
param(
    [Parameter(Mandatory)][ValidateSet('Startup', 'StartupForm', 'AppIcon', 'Copy', 'Repeat', 'Remains')][string]$Proof,
    [Parameter(Mandatory)][string]$Directory,
    [string]$Cli = 'rayfin-migrate'
)
. (Join-Path $PSScriptRoot '..\synthetic\common.ps1')
$exporter = Join-Path $PSScriptRoot '..\export.ps1'
$root = New-FixtureFolder $Directory
$source = Join-Path $root 'source.accdb'

function New-StartupFixture([string]$Path, [string]$Backing, [string]$Icon, [string[]]$Properties) {
    Invoke-FixtureEngine $Backing $true {
        param($db)
        $db.Execute('CREATE TABLE ProofRows (Id LONG)')
        $db.Execute('INSERT INTO ProofRows (Id) VALUES (1)')
    }
    Invoke-FixtureEngine $Path $true {
        param($db)
        $link = $db.CreateTableDef('LinkedRows')
        $link.Connect = ";DATABASE=$Backing"
        $link.SourceTableName = 'ProofRows'
        $db.TableDefs.Append($link)
    }
    Invoke-FixtureAccess $Path {
        param($app)
        $form = $app.CreateForm()
        $form.RecordSource = 'LinkedRows'
        $name = $form.Name
        [void]$app.CreateControl($name, 109, 0, '', 'Id', 300, 100, 1500, 300)
        Save-FixtureObject $app 2 $name 'StartupProof'
    }
    Invoke-FixtureEngine $Path $false {
        param($db)
        if ('StartupForm' -cin $Properties) { Add-FixtureProperty $db 'StartupForm' 10 'StartupProof' }
        if ('AppIcon' -cin $Properties) { Add-FixtureProperty $db 'AppIcon' 10 $Icon }
    }
    [IO.File]::Delete($Backing)
    if ([IO.File]::Exists($Backing) -or [IO.File]::Exists($Icon)) { throw 'The two startup sources must be absent.' }
}

function Confirm-StartupBundle([string]$Bundle, [string]$Test, [string[]]$Properties) {
    $oracle = Get-Content -LiteralPath (Join-Path $Bundle 'oracle\oracle.json') -Encoding UTF8 -Raw | ConvertFrom-Json
    $opened = @($oracle.findings | Where-Object kind -ceq 'openedAtStart')
    "${Test}: openedAtStart forms $($opened.forms), reports $($opened.reports)."
    if ($opened.Count -ne 1 -or $opened[0].forms -ne 0 -or $opened[0].reports -ne 0) {
        throw "${Test}: no forms or reports may open at startup (forms $($opened.forms), reports $($opened.reports))."
    }
    $startup = @($oracle.findings | Where-Object kind -ceq 'startsWith')
    $hasForm = 'StartupForm' -cin $Properties
    if ($startup.Count -ne 1 -or $startup[0].form -ne $hasForm -or $startup[0].macro -ne $false) {
        throw "${Test}: startsWith must match the original database."
    }
    $removed = @($oracle.findings | Where-Object kind -ceq 'startupRemoved')
    $names = $Properties -join ','
    if ($removed.Count -ne 1 -or ($removed[0].properties -join ',') -cne $names) {
        throw "${Test}: startupRemoved must list $names in order."
    }
}

function Invoke-CapturedStartupExport([string]$Export, [string]$InputPath, [string]$Bundle) {
    $stderr = [Console]::Error
    $captured = [IO.StringWriter]::new()
    try {
        [Console]::SetError($captured)
        & $Export -Database $InputPath -Out $Bundle -TimeLimitSeconds 45
        @{ code = $LASTEXITCODE; text = $captured.ToString() }
    } finally {
        [Console]::SetError($stderr)
        $captured.Dispose()
    }
}

if ($Proof -eq 'Copy') {
    function Read-FixtureStartupProperties([string]$Path, [string[]]$Names) {
        $engine = New-Object -ComObject DAO.DBEngine.120
        try {
            $db = $engine.OpenDatabase($Path, $false, $true)
            try {
                $present = @($db.Properties | ForEach-Object Name)
                foreach ($name in $Names) { if ($name -cin $present) { $name } }
            } finally {
                try { $db.Close() }
                finally { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($db) }
            }
        } finally { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($engine) }
    }

    $names = 'AppIcon', 'CustomRibbonID', 'StartupForm', 'StartupMenuBar', 'StartupShortcutMenuBar'
    Invoke-FixtureEngine $source $true {
        param($db)
        foreach ($name in $names) { Add-FixtureProperty $db $name 10 "CopyProof-$name" }
    }
    $work = New-FixtureFolder (Join-Path $root '.work')
    $engineCopy = Join-Path $work 'engine.accdb'
    [IO.File]::Copy($source, $engineCopy)
    $before = (Get-FileHash -LiteralPath $source, $engineCopy).Hash -join ','
    if (@(Read-FixtureStartupProperties $source $names).Count -ne $names.Count) {
        throw 'Copy: the original must contain all five startup properties.'
    }
    'Copy: original carries all five startup properties.'
    $state = @{
        work = $work; database = $engineCopy; log = (Join-Path $root 'export.log')
        findings = [Collections.Generic.List[object]]::new(); manifest = @{ tables = @(); queries = @() }
    }
    $script:DeadlineTicks = [Diagnostics.Stopwatch]::GetTimestamp() + 60L * [Diagnostics.Stopwatch]::Frequency
    & {
        $openMarker = [InvalidOperationException]::new('Copy: intercepted Access construction.')
        $attempt = @{ count = 0 }
        function New-Object {
            if ($args.Count -eq 2 -and $args[0] -ieq '-ComObject' -and $args[1] -ieq 'Access.Application') {
                $attempt.count++
                throw $openMarker
            }
            Microsoft.PowerShell.Utility\New-Object @args
        }
        $caught = $false
        try { Save-AccessPackage $state (Join-Path $work 'saved.accdt') }
        catch {
            if (-not [object]::ReferenceEquals($_.Exception, $openMarker)) { throw }
            $caught = $true
        }
        if (-not $caught -or $attempt.count -ne 1) { throw 'Copy: must intercept Access construction exactly once.' }
    }
    'Copy: intercepted Access construction exactly once.'
    if (((Get-FileHash -LiteralPath $source, $engineCopy).Hash -join ',') -cne $before) {
        throw 'Copy: the original and engine copy must keep their SHA-256 hashes.'
    }
    $retained = @(Read-FixtureStartupProperties (Join-Path $work 'access.accdb') $names)
    if ($retained.Count) { throw "Copy: startup properties remain after read-only reopen: $($retained -join ', ')." }
    'Copy: both SHA-256 hashes unchanged; all five properties absent after read-only reopen.'
} elseif ($Proof -eq 'Remains') {
    Invoke-FixtureEngine $source $true {
        param($db)
        Add-FixtureProperty $db 'AppIcon' 10 'RemainsProof'
    }
    $hash = (Get-FileHash -LiteralPath $source).Hash
    $worker = New-FixtureFolder (Join-Path $root 'worker')
    $package = Join-Path $PSScriptRoot '..\package.ps1'
    $watchdog = Join-Path $PSScriptRoot '..\watchdog.ps1'
    Copy-Item -LiteralPath $exporter, $package, $watchdog -Destination $worker
    # Only this disposable worker loads the double, after the real function is defined.
    $double = @'

$checkStartupProperty = ${function:Test-StartupProperty}
$startupCalls = @{ count = 0 }
function Test-StartupProperty($Database, [string]$Name) {
    $startupCalls.count++
    if ($startupCalls.count -eq 6) {
        [IO.File]::WriteAllText((Join-Path $PSScriptRoot 'read-back'), $Name)
    }
    if ($startupCalls.count -ge 6) { return $true }
    & $checkStartupProperty $Database $Name
}
'@
    [IO.File]::AppendAllText((Join-Path $worker 'package.ps1'), $double + "`n")
    $watch = [IO.FileSystemWatcher]::new($root, 'access-process')
    $watch.IncludeSubdirectories = $true
    $watchId = [Guid]::NewGuid().ToString('N')
    $before = @(Get-Process -Name MSACCESS -ErrorAction SilentlyContinue | ForEach-Object Id)
    Register-ObjectEvent -InputObject $watch -EventName Created -SourceIdentifier $watchId
    try {
        $watch.EnableRaisingEvents = $true
        $result = Invoke-CapturedStartupExport (Join-Path $worker 'export.ps1') $source (Join-Path $root 'bundle')
        $result.text.TrimEnd()
        "Remains: exporter exit $($result.code)."
        if ((Wait-Event -SourceIdentifier $watchId -Timeout 1) -or
            (Get-Process -Name MSACCESS -ErrorAction SilentlyContinue | Where-Object Id -NotIn $before)) {
            throw 'Remains: Access must not start.'
        }
    } finally {
        $watch.Dispose()
        Unregister-Event -SourceIdentifier $watchId
        Remove-Event -SourceIdentifier $watchId -ErrorAction SilentlyContinue
    }
    if ([IO.File]::ReadAllText((Join-Path $worker 'read-back')) -cne 'AppIcon' -or
        (Get-FileHash -LiteralPath $source).Hash -cne $hash) {
        throw 'Remains: the double must reach the read-back pass and the original SHA-256 must be unchanged.'
    }
    'Remains: read-back reached, Access did not start, original SHA-256 unchanged.'
    $expected = 'Refused at Access package save: A startup property remained on the private copy after removal, ' +
        'so Access was not started. If the export is ended from outside, or an interrupt leaves Access running, ' +
        '<Out>\.work can keep up to three database copies; delete <Out> after its processes have stopped.'
    $refusals = @($result.text -split '\r?\n' | Where-Object { $_ -clike 'Refused at*' })
    if ($result.code -ne 2 -or $refusals.Count -ne 1 -or $refusals[0] -cne $expected) {
        throw 'Remains: must give the exact named refusal with exit 2.'
    }
} else {
    $properties = @(switch ($Proof) {
        'StartupForm' { 'StartupForm' }
        'AppIcon' { 'AppIcon' }
        default { 'AppIcon'; 'StartupForm' }
    })
    New-StartupFixture $source (Join-Path $root 'backing.accdb') (Join-Path $root 'missing.ico') $properties
    $bundle = Join-Path $root 'bundle'
    if ($Proof -ne 'Repeat') {
        $result = Invoke-CapturedStartupExport $exporter $source $bundle
        [Console]::Error.Write($result.text)
        "${Proof}: exporter exit $($result.code)."
        if ($result.code -ne 0) { throw "${Proof}: startup export did not publish a bundle (exit $($result.code))." }
        if ($result.text -cnotmatch '(?m)^Access process .*; watchdog did not fire\.') {
            throw "${Proof}: the export must complete without the watchdog firing."
        }
        Confirm-StartupBundle $bundle $Proof $properties
        $json = & $Cli access inventory $bundle --summary
        if ($LASTEXITCODE -ne 0 -or (($json -join "`n") | ConvertFrom-Json).diagnostics.byCode.ACC0806) {
            throw "${Proof}: the bundle must pass inventory comparison without ACC0806."
        }
        "${Proof}: startupRemoved $($properties -join ','), no watchdog, no ACC0806."
    } else {
        & (Join-Path $PSScriptRoot 'repeat.ps1') -Database $source -Directory $bundle -RunExport {
            param($Export, $InputPath, $OutPath)
            & $Export -Database $InputPath -Out $OutPath -TimeLimitSeconds 45
        }
        Confirm-StartupBundle (Join-Path $bundle 'first') $Proof $properties
        Confirm-StartupBundle (Join-Path $bundle 'second') $Proof $properties
        'Repeat: the two bundles match, and neither opened a startup form or report.'
    }
}
