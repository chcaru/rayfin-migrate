#requires -Version 5.1
param(
    [Parameter(Mandatory)]
    [ValidateSet('Sources', 'Watchdog', 'Launcher', 'Cleanup', 'CleanupPath', 'CleanupPathExport', 'Links', 'LinkHelper', 'LinkCheckUnavailable', 'TemporaryMacros')]
    [string]$Proof,
    [Parameter(Mandatory)][string]$Directory,
    [string]$Database,
    [scriptblock]$Run = { param($Work, $Arguments) & $Work @Arguments }
)
$source = $Database
. (Join-Path $PSScriptRoot '..\synthetic\common.ps1')
$exporter = Join-Path $PSScriptRoot '..\export.ps1'
$root = New-FixtureFolder $Directory
$adviceFailures = [Collections.Generic.List[string]]::new()

function Invoke-FixtureJunction([string]$Link, [string]$Target, [scriptblock]$Check) {
    [void](New-Item -ItemType Junction -Path $Link -Target $Target)
    try { & $Check }
    finally { [IO.Directory]::Delete($Link) }
}

function Invoke-CapturedFixtureExport([string]$Export, [string]$InputPath, [string]$OutPath,
    [hashtable]$Options = @{}) {
    $stdout = [Console]::Out
    $stderr = [Console]::Error
    $report = [IO.StringWriter]::new()
    try {
        [Console]::SetOut($report)
        [Console]::SetError($report)
        $streams = @(& $Export -Database $InputPath -Out $OutPath @Options *>&1)
        @{ code = $LASTEXITCODE; text = $report.ToString() + ($streams -join "`n") }
    } finally {
        [Console]::SetError($stderr)
        [Console]::SetOut($stdout)
        $report.Dispose()
    }
}

function Confirm-NoValue([byte[]]$Bytes, [string[]]$Values) {
    foreach ($encoding in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode, [Text.Encoding]::BigEndianUnicode) {
        $lastOffset = if ($encoding -eq [Text.Encoding]::UTF8 -or $Bytes.Length -eq 0) { 0 } else { 1 }
        for ($offset = 0; $offset -le $lastOffset; $offset++) {
            $text = $encoding.GetString($Bytes, $offset, $Bytes.Length - $offset)
            foreach ($value in $Values) {
                if ($value -and $text.IndexOf($value, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                    throw 'An exported file contains a private source or machine value.'
                }
            }
        }
    }
}

function Confirm-BundleRedaction([string]$Path, [string[]]$Values) {
    foreach ($file in Get-ChildItem -LiteralPath $Path -File -Recurse) {
        if ($file.Length -gt $script:MaxBundleBytes) { throw 'A file exceeds the bundle limit.' }
        Confirm-NoValue ([IO.File]::ReadAllBytes($file.FullName)) $Values
    }
    $file = [IO.File]::OpenRead((Join-Path $Path 'package.accdt'))
    try {
        $entries = Confirm-PackageDirectory $file
        $zip = [IO.Compression.ZipArchive]::new($file, 'Read', $true, $script:Utf8)
        try {
            if ($zip.Entries.Count -ne $entries) { throw 'The package entry count does not match.' }
            $total = 0L
            foreach ($entry in $zip.Entries) {
                $limit = if ($entry.FullName -cmatch '/sampleData/[^/]+\.xml$') { $script:MaxRowsPartBytes }
                    else { $script:MaxPartBytes }
                $total += $entry.Length
                if ($entry.Length -gt $limit -or $total -gt $script:MaxPackageContentBytes) {
                    throw 'The package exceeds its expanded limit.'
                }
                Confirm-NoValue ($script:Utf8.GetBytes($entry.FullName)) $Values
                Confirm-NoValue (Read-PackagePart $entry) $Values
            }
        } finally { $zip.Dispose() }
    } finally { $file.Dispose() }
}

if ($Proof -eq 'TemporaryMacros') {
    $documents = @('User~Macro', '~TemporaryMacro', 'AutoExec' | ForEach-Object {
        [pscustomobject]@{ Name = $_ }
    })
    $db = @{ Containers = @{ Scripts = @{ Documents = $documents } } }
    $skipped = 0L
    $names = Read-Documents $db 'Scripts' @{ value = '' } ([ref]$skipped)
    if (($names -join ',') -cne 'AutoExec,User~Macro' -or $skipped -ne 1) {
        throw 'TemporaryMacros: omit and count the temporary macro, retaining ordinary and startup macros.'
    }
    'TemporaryMacros: omitted and counted one temporary macro; retained both permanent macros.'
    return
}

if ($Proof -eq 'Sources') {
    . (Join-Path $PSScriptRoot '..\synthetic\synthetic2-backing.ps1')
    $built = Join-Path $root 'source'
    $backing = Get-Synthetic2BackingPath
    $dsn = 'InventedBoundaryDsn'
    $password = 'InventedBoundaryPassword'
    $names = 'OverDepot', 'InOtherFile', 'OverRemote', 'OverExternalQuery'
    $paired = Join-Path $root 'paired'
    & $Run {
        param($Builder, $Repeat, $Folder, $Data, $Pair, $Dsn, $Password)
        & $Builder -Directory $Folder
        Invoke-Synthetic2Backing {
            param($LinkedFile)
            Invoke-FixtureEngine $Data $false {
                param($db)
                $db.QueryDefs.Item('Remote').Connect = "ODBC;DSN=$Dsn;PWD=$Password"
                [void]$db.CreateQueryDef('OverDepot', 'SELECT DepotId FROM Depot')
                [void]$db.CreateQueryDef('InOtherFile', "SELECT DepotId FROM Depot IN '$($LinkedFile.Replace("'", "''"))'")
                [void]$db.CreateQueryDef('OverRemote', 'SELECT One FROM Remote')
                [void]$db.CreateQueryDef('OverExternalQuery', 'SELECT DepotId FROM InOtherFile')
            }
            $engine = New-Object -ComObject DAO.DBEngine.120
            try {
                if (-not (Test-EngineSandbox $engine $Folder)) { throw 'The sandbox probe did not refuse.' }
            } finally { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($engine) }

            & $Repeat -Database $Data -Directory $Pair -RunExport {
                param($Executable, $InputDb, $Destination)
                $moveLink = (Split-Path -Leaf $Destination) -eq 'second'
                if ($moveLink) { [IO.File]::Move($LinkedFile, "$LinkedFile.absent") }
                try {
                    if ($moveLink -and (Test-Path -LiteralPath $LinkedFile)) { throw 'The synthetic backing file was not removed.' }
                    & $Executable -Database $InputDb -Out $Destination
                } finally { if ($moveLink) { [IO.File]::Move("$LinkedFile.absent", $LinkedFile) } }
            }
            $sidecar = [IO.Path]::ChangeExtension($LinkedFile, '.laccdb')
            if ([IO.File]::Exists($sidecar)) {
                [IO.FileStream]::new($sidecar, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite,
                    [IO.FileShare]::None, 1, [IO.FileOptions]::DeleteOnClose).Dispose()
            }
        }
    } @((Join-Path $PSScriptRoot '..\synthetic\synthetic2.ps1'), (Join-Path $PSScriptRoot 'repeat.ps1'),
        $built, (Join-Path $built 'synthetic2.accdb'), $paired, $dsn, $password)
    $bundle = Join-Path $paired 'first'
    $oracle = Get-Content -LiteralPath (Join-Path $bundle 'oracle\oracle.json') -Encoding UTF8 -Raw | ConvertFrom-Json
    foreach ($name in $names) {
        $query = @($oracle.queries | Where-Object name -ceq $name)
        if ($query.Count -ne 1 -or $null -ne $query[0].result -or
            @($oracle.findings | Where-Object {
                $_.kind -eq 'queryNotRun' -and $_.query -eq $query[0].id -and $_.reason -eq 'externalSource'
            }).Count -ne 1) { throw 'An external query was not refused by the boundary.' }
    }
    $paths = @($dsn, $password, $backing, $built, [Environment]::UserName)
    foreach ($path in $built, (Join-Path $built 'synthetic2-back.accdb')) {
        $paths += Get-ConnectionDigest $path
        $paths += Get-ConnectionDigest ";DATABASE=$path"
    }
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows NT\CurrentVersion\Devices')
    if ($null -ne $key) {
        try { $paths += $key.GetValueNames() } finally { $key.Dispose() }
    }
    Confirm-BundleRedaction $bundle $paths
    'Privacy: no planted, path, user or printer values in the bundle.'
    'Boundary: four externalSource refusals, identical with the linked file absent; the sandbox probe refused with 3085.'
} elseif ($Proof -eq 'CleanupPath') {
    foreach ($suffix in '', '.') {
        $case = if ($suffix) { 'trailing-dot' } else { 'ordinary' }
        $out = New-FixtureFolder (Join-Path $root "cleanup-$case")
        $work = New-FixtureFolder (Join-Path $out '.work')
        $id = [Guid]::NewGuid().ToString('N')
        [IO.File]::WriteAllText((Join-Path $work "owner-$id"), '')
        [IO.File]::WriteAllText((Join-Path $work 'copy.accdb'), 'Fixture')
        $folder = Resolve-ExportOutputPath "$out$suffix"
        $stdout = [Console]::Out
        $stderr = [Console]::Error
        $report = [IO.StringWriter]::new()
        try {
            [Console]::SetOut($report)
            [Console]::SetError($report)
            $removed = Remove-ExportWork $folder $id $false
            $code = Complete-Export 0 $removed $folder $true
            $message = $report.ToString()
        } finally {
            [Console]::SetError($stderr)
            [Console]::SetOut($stdout)
            $report.Dispose()
        }
        $workRemains = [IO.Directory]::Exists($work)
        "CleanupPath ($case): exit $code; .work remains=$workRemains; message='$message'."
        if (-not $removed -or $code -ne 0 -or $workRemains -or $message -cne '') {
            throw 'Cleanup must remove .work silently and allow exit 0.'
        }
    }
} elseif ($Proof -eq 'CleanupPathExport') {
    if (-not $source) { throw 'CleanupPathExport needs -Database pointing to synthetic1.accdb.' }
    $bundle = Join-Path $root 'cleanup-trailing-dot'
    $stderr = [Console]::Error
    $captured = [IO.StringWriter]::new()
    try {
        [Console]::SetError($captured)
        & $exporter -Database $source -Out "$bundle." -TimeLimitSeconds 45 2>&1 | ForEach-Object {
            if ($_ -is [Management.Automation.ErrorRecord]) { [Console]::Error.WriteLine([string]$_) }
        }
        $code = $LASTEXITCODE
        $stderrLines = @($captured.ToString() -split '\r\n?|\n' | Where-Object Length -GT 0)
    } finally {
        [Console]::SetError($stderr)
        $captured.Dispose()
    }
    $published = [IO.File]::Exists((Join-Path $bundle 'package.accdt')) -and
        [IO.File]::Exists((Join-Path $bundle 'oracle\oracle.json'))
    $workRemains = Test-Path -LiteralPath (Join-Path $bundle '.work')
    $logPath = Join-Path $bundle 'export.log'
    $logged = [IO.File]::Exists($logPath)
    $logLines = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    if ($logged) {
        $utf8 = [Text.UTF8Encoding]::new($false, $true)
        foreach ($line in [IO.File]::ReadAllLines($logPath, $utf8)) { [void]$logLines.Add($line) }
    }
    $summary = '\AAccess process (?:(?:ended|exited) after Quit; watchdog did not fire\. Quit to exit: (?:0|[1-9][0-9]*) ms\.|exited before Quit; watchdog did not fire\.)\z'
    $sawLogLine = $false
    $unexpected = @(foreach ($line in $stderrLines) {
        if ($logLines.Contains($line)) { $sawLogLine = $true }
        elseif ($line -cnotmatch $summary) { $line }
    })
    "CleanupPathExport: exit $code; bundle published=$published; .work remains=$workRemains; stderr lines=$($stderrLines.Count); unexpected=$($unexpected.Count); export.log present=$logged."
    if ($unexpected.Count) { throw "CleanupPathExport: unexpected stderr: $($unexpected[0])" }
    if ($code -ne 0 -or -not $published -or $workRemains -or -not $logged) {
        throw 'Trailing-dot -Out must publish a bundle and log in the normalized folder and remove .work silently.'
    }
    if (-not $sawLogLine) { throw 'CleanupPathExport: stderr must contain an exact line of export.log.' }
} elseif ($Proof -eq 'Cleanup') {
    $bad = Join-Path $root 'invalid.accdb'
    [IO.File]::WriteAllText($bad, 'Not an Access database.')
    $existing = New-FixtureFolder (Join-Path $root 'existing')
    & $Run {
        param($Export, $InputPath, $OutPath)
        $witness = Join-Path $OutPath 'witness.txt'
        [IO.File]::WriteAllText($witness, 'untouched')
        $result = Invoke-CapturedFixtureExport $Export $InputPath $OutPath
        $result.text.TrimEnd()
        if ($result.code -ne 2 -or -not $result.text.Contains('The output folder must be empty') -or
            [IO.File]::ReadAllText($witness) -cne 'untouched' -or
            [IO.Directory]::Exists((Join-Path $OutPath '.work'))) {
            throw 'A nonempty output must refuse before creating .work without changing the user file.'
        }
        $log = Join-Path $OutPath 'export.log'
        if ($result.text -match '\bdelete\b' -or
            ([IO.File]::Exists($log) -and [IO.File]::ReadAllText($log) -match '\bdelete\b')) {
            $adviceFailures.Add('Refusal before .work: must not give delete advice.')
        } else { 'Refusal before .work: exit 2, no delete advice, user file untouched.' }
    } @($exporter, $bad, $existing)

    foreach ($createdOut in $true, $false) {
        $name = if ($createdOut) { 'refusal-created' } else { 'refusal-existing' }
        $destination = Join-Path $root $name
        if (-not $createdOut) { [void](New-FixtureFolder $destination) }
        $target = if ($createdOut) { '<Out>' } else { '<Out>\.work' }
        & $Run {
            param($Export, $InputPath, $OutPath, $Target)
            $result = Invoke-CapturedFixtureExport $Export $InputPath $OutPath
            $pattern = 'Refused at database: The engine could not open the database*'
            $console = @($result.text -split '\r?\n' | Where-Object { $_ -clike $pattern })
            $log = @(Get-Content -LiteralPath (Join-Path $OutPath 'export.log') -Encoding UTF8 |
                Where-Object { $_ -clike $pattern })
            if ($result.code -ne 2 -or $console.Count -ne 1 -or $log.Count -ne 1) {
                throw 'The invalid database must refuse with exit 2 after copying, in the console and log.'
            }
            if (Test-Path -LiteralPath (Join-Path $OutPath '.work')) { throw 'A late refusal left .work.' }
            "Console ($Target): $($console[0])"
            "export.log ($Target): $($log[0])"
            $ending = "delete $Target after its processes have stopped."
            if (-not $console[0].EndsWith($ending, [StringComparison]::Ordinal) -or
                -not $log[0].EndsWith($ending, [StringComparison]::Ordinal)) {
                $adviceFailures.Add("Late refusal: both the console and export.log must end with '$ending'")
            }
            "Late refusal ($Target): exit 2, no .work."
        } @($exporter, $bad, $destination, $target)
    }

    foreach ($createdOut in $false, $true) {
        $case = if ($createdOut) { 'created' } else { 'pre-existing' }
        $out = New-FixtureFolder (Join-Path $root "locked-$case")
        $work = New-FixtureFolder (Join-Path $out '.work')
        $id = [Guid]::NewGuid().ToString('N')
        [IO.File]::WriteAllText((Join-Path $work "owner-$id"), '')
        $path = Join-Path $work 'locked.accdb'
        $errorStream = [Console]::Error
        $report = [IO.StringWriter]::new()
        $hold = [IO.File]::Open($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::ReadWrite, [IO.FileShare]::Read)
        try {
            [Console]::SetError($report)
            $removed = Remove-ExportWork $out $id $createdOut
            $message = $report.ToString().TrimEnd()
            if ($removed -or -not [IO.File]::Exists($path)) { throw 'Locked cleanup must retain the locked file.' }
        } finally {
            [Console]::SetError($errorStream)
            $hold.Dispose()
            $report.Dispose()
        }
        $message
        $target = if ($createdOut) { "'$out'" } else { 'it' }
        if ($message -cne "Could not remove '$work'. Delete $target after the export's processes have stopped.") {
            $adviceFailures.Add("Locked cleanup with $case <Out>: must advise deleting only the folder this run created.")
        }
        if (-not (Remove-ExportWork $out $id $createdOut) -or [IO.Directory]::Exists($work)) {
            throw 'Cleanup did not remove .work after the handle closed.'
        }
        "Locked cleanup with $case <Out>: .work retained while locked, removed after unlock."
    }

    foreach ($case in @(
        @{ name = 'Published'; worker = 0; removed = $true; inspect = $false; expected = 0 },
        @{ name = 'Blocked publication'; worker = 0; removed = $false; inspect = $false; expected = 1 },
        @{ name = 'Refusal'; worker = 2; removed = $false; inspect = $false; expected = 2 },
        @{ name = 'Blocked engine-only'; worker = 0; removed = $false; inspect = $true; expected = 1 }
    )) {
        $folder = Join-Path $root $case.name
        $oracle = [IO.Directory]::CreateDirectory((Join-Path $folder 'oracle')).FullName
        $manifest = Join-Path $oracle 'oracle.json'
        if (-not $case.inspect -and $case.worker -eq 0) {
            [IO.File]::WriteAllText("$manifest.pending", '{"complete":true}')
        }
        $code = Complete-Export $case.worker $case.removed $folder $case.inspect
        if ($code -ne $case.expected) {
            throw "$($case.name): expected exit $($case.expected), got $code."
        }
        if ($case.expected -eq 0) {
            if ([IO.File]::Exists("$manifest.pending") -or [IO.File]::ReadAllText($manifest) -cne '{"complete":true}') {
                throw 'Successful cleanup must publish the pending manifest.'
            }
        } elseif ([IO.File]::Exists($manifest)) { throw "$($case.name): published a complete manifest." }
        "$($case.name): exit $code."
    }
} elseif ($Proof -eq 'Links') {
    $source = (Get-Item -LiteralPath $source).FullName

    $ancestor = Join-Path $root 'ancestor'
    $real = New-FixtureFolder (Join-Path $root 'real')
    Invoke-FixtureJunction $ancestor $real {
        & $Run {
            param($Export, $InputPath, $OutPath)
            & $Export -Database $InputPath -Out $OutPath
            if ($LASTEXITCODE -ne 0) { throw "A junction ancestor blocked export (exit $LASTEXITCODE)." }
            if ((Test-Path -LiteralPath (Join-Path $OutPath '.work')) -or
                -not (Test-Path -LiteralPath (Join-Path $OutPath 'oracle\oracle.json'))) {
                throw 'Export below a junction must publish the oracle and remove .work.'
            }
        } @($exporter, $source, (Join-Path $ancestor 'bundle'))
    }
    'Junction ancestor: export exited 0, complete oracle published, no .work.'

    $direct = Join-Path $root 'direct'
    $empty = New-FixtureFolder (Join-Path $root 'empty')
    Invoke-FixtureJunction $direct $empty {
        & $Run {
            param($Export, $InputPath, $OutPath, $Target)
            $result = Invoke-CapturedFixtureExport $Export $InputPath $OutPath
            $result.text.TrimEnd()
            if ($result.code -ne 2) { throw 'A junction output must refuse with exit 2.' }
            $refusal = @($result.text -split '\r?\n' | Where-Object { $_ -clike 'Refused at input:*' })
            if ($refusal.Count -ne 1 -or
                $refusal[0] -cne 'Refused at input: The output folder must be empty and must not be a link or junction.') {
                throw 'Junction at output: must give the ordinary link refusal.'
            }
            if ($result.text -match '\bdelete\b' -or
                $result.text.IndexOf($Target, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                $adviceFailures.Add('Junction at output: must not name its target or give delete advice.')
            }
        } @($exporter, $source, $direct, $empty)
        if ([IO.Directory]::GetFileSystemEntries($empty).Length) { throw 'The exporter wrote through the junction.' }
    }
    'Junction at output: exit 2, target still empty.'

    $out = New-FixtureFolder (Join-Path $root 'owned')
    $work = New-FixtureFolder (Join-Path $out '.work')
    $outside = New-FixtureFolder (Join-Path $root 'outside')
    $witness = Join-Path $outside 'witness.txt'
    [IO.File]::WriteAllText($witness, 'untouched')
    $id = [Guid]::NewGuid().ToString('N')
    $claim = Join-Path $work "owner-$id"
    [IO.File]::WriteAllText($claim, '')
    $inside = Join-Path $work 'inside'
    Invoke-FixtureJunction $inside $outside {
        $errorStream = [Console]::Error
        $report = [IO.StringWriter]::new()
        try {
            [Console]::SetError($report)
            $removed = Remove-ExportWork $out $id $false
            $message = $report.ToString().TrimEnd()
        } finally {
            [Console]::SetError($errorStream)
            $report.Dispose()
        }
        $message
        if ($removed -or -not [IO.Directory]::Exists($inside) -or
            -not [IO.File]::Exists($claim) -or [IO.File]::ReadAllText($witness) -cne 'untouched') {
            throw 'Scratch cleanup must leave the junction, the claim and its outside target intact.'
        }
        $expected = "Could not remove '$work': it holds a link or a folder this export did not create, " +
            'so nothing more in it was deleted.'
        if ($message -cne $expected) {
            $adviceFailures.Add('Junction in .work: must report that nothing was deleted, without delete advice.')
        }
    }
    'Junction in .work: cleanup refused; outside file untouched.'
} elseif ($Proof -eq 'LinkHelper') {
    if ('RfmAccess.ExportPathTags' -as [type]) { throw 'Run LinkHelper in a fresh PowerShell process.' }
    $hostLabel = "PowerShell $($PSVersionTable.PSVersion)"
    $failures = [Collections.Generic.List[string]]::new()
    $link = Join-Path $root 'junction'
    $target = New-FixtureFolder (Join-Path $root 'target')
    Invoke-FixtureJunction $link $target {
        $script:ExportLinkCheckUnavailable = $false
        if (-not (Test-ExportPathLink $link ([IO.File]::GetAttributes($link))) -or $script:ExportLinkCheckUnavailable) {
            $failures.Add("${hostLabel}: link helper must compile and classify a junction as a link.")
        } else { "${hostLabel}: link helper compiled; junction classified as a link." }
    }

    $oneDrive = $env:OneDrive
    $attributes = if ($oneDrive -and [IO.Directory]::Exists($oneDrive)) { [IO.File]::GetAttributes($oneDrive) }
    if ($null -ne $attributes -and ($attributes -band [IO.FileAttributes]::ReparsePoint)) {
        $script:ExportLinkCheckUnavailable = $false
        if (Test-ExportPathLink $oneDrive $attributes) {
            $failures.Add("${hostLabel}: link helper must not classify the synced folder as a link.")
        } else { "${hostLabel}: synced folder is not a link." }
    } else { 'Synced folder check skipped: no OneDrive folder.' }

    if ($failures.Count) {
        foreach ($failure in $failures) { [Console]::Error.WriteLine($failure) }
        throw 'Link helper checks failed.'
    }
} elseif ($Proof -eq 'LinkCheckUnavailable') {
    if ($PSVersionTable.PSEdition -ne 'Desktop' -or ('RfmAccess.ExportPathTags' -as [type])) {
        throw 'Run LinkCheckUnavailable in a fresh Windows PowerShell 5.1 session.'
    }
    $bad = Join-Path $root 'invalid.accdb'
    [IO.File]::WriteAllText($bad, 'Not an Access database.')
    $direct = Join-Path $root 'direct'
    $empty = New-FixtureFolder (Join-Path $root 'empty')
    Invoke-FixtureJunction $direct $empty {
        # The worker must run in this host to see the shadow.
        function Add-Type { throw 'The proof blocked helper compilation.' }
        $deadline = [Diagnostics.Stopwatch]::GetTimestamp() + 60L * [Diagnostics.Stopwatch]::Frequency
        $result = Invoke-CapturedFixtureExport $exporter $bad $direct @{
            DeadlineTicks = $deadline; WorkId = [Guid]::NewGuid().ToString('N')
        }
        $result.text.TrimEnd()
        $expected = 'The output folder is a link or a synced folder, and its link check could not run because ' +
            'Windows PowerShell could not compile its helper. Choose an output folder that is not synced.'
        if ($result.code -ne 2 -or [IO.Directory]::GetFileSystemEntries($empty).Length) {
            throw 'An unavailable link check must refuse with exit 2 before writing.'
        }
        if (-not $result.text.Contains($expected)) {
            throw 'Unavailable link check: must explain the failed compilation.'
        }
        if ($result.text -match '\bdelete\b') { throw 'An unavailable link check must not give delete advice.' }
    }
    'Unavailable link check: exit 2 with the compiler refusal, target still empty.'
} elseif ($Proof -eq 'Watchdog') {
    $inputDb = Join-Path $root 'proof.accdb'
    $refused = Join-Path $root 'refused'
    $partial = Join-Path $root 'partial'
    & $Run {
        param($InputPath, $Export, $Refused, $OutPath)
        $failures = [Collections.Generic.List[string]]::new()
        Invoke-FixtureEngine $InputPath $true {
            param($db)
            $db.Execute('CREATE TABLE Example (Id LONG)')
        }
        Invoke-FixtureAccess $InputPath {
            param($app)
            $macro = @'
Version =196611
ColumnsShown =0
Begin
    Action ="MsgBox"
    Argument ="Synthetic proof"
    Argument ="-1"
    Argument ="0"
End
'@
            Import-FixtureText $app 4 'AutoExec' $macro ([Text.Encoding]::ASCII)
        }
        $advice = ' If the export is ended from outside, or an interrupt leaves Access running, ' +
            '<Out>\.work can keep up to three database copies; delete <Out> after its processes have stopped.'
        $expected = 'Refused at input: The database has an AutoExec macro, which Access runs ' +
            'when it opens a database. Export it with -AllowAutoExec only if you trust what that macro does.' + $advice
        $before = @(Get-Process -Name MSACCESS -ErrorAction SilentlyContinue | ForEach-Object Id)
        # The receipt precedes COM startup, even if Access exits before the call returns.
        $watch = [IO.FileSystemWatcher]::new((Split-Path -Parent $Refused), 'access-process')
        $watch.IncludeSubdirectories = $true
        $watchId = [Guid]::NewGuid().ToString('N')
        Register-ObjectEvent -InputObject $watch -EventName Created -SourceIdentifier $watchId
        try {
            $watch.EnableRaisingEvents = $true
            $result = Invoke-CapturedFixtureExport $Export $InputPath $Refused @{ TimeLimitSeconds = 25 }
            $result.text.TrimEnd()
            if ($result.code -ne 2) {
                throw "AutoExec default: must refuse with exit 2 before Access starts (got $($result.code))."
            }
            if ((Wait-Event -SourceIdentifier $watchId -Timeout 1) -or
                (Get-Process -Name MSACCESS -ErrorAction SilentlyContinue | Where-Object Id -NotIn $before)) {
                throw 'AutoExec default: Access must not start.'
            }
            $inspection = Join-Path (Split-Path -Parent $Refused) 'engine-only'
            $engineResult = Invoke-CapturedFixtureExport $Export $InputPath $inspection @{
                TimeLimitSeconds = 25; EngineOnly = $true
            }
            $engineResult.text.TrimEnd()
            "AutoExec engine-only: exporter exit $($engineResult.code)."
            if ((Wait-Event -SourceIdentifier $watchId -Timeout 1) -or
                (Get-Process -Name MSACCESS -ErrorAction SilentlyContinue | Where-Object Id -NotIn $before)) {
                throw 'AutoExec engine-only: Access must not start.'
            }
            if ($engineResult.code -ne 0) {
                $failures.Add("AutoExec engine-only: must export with exit 0 (got $($engineResult.code)).")
            } else {
                $oracle = Get-Content -LiteralPath (Join-Path $inspection 'engine-oracle.json') -Encoding UTF8 -Raw |
                    ConvertFrom-Json
                $startup = @($oracle.findings | Where-Object kind -ceq 'startsWith')
                if ($startup.Count -ne 1 -or $startup[0].macro -ne $true) {
                    throw 'AutoExec engine-only: the engine oracle must report the macro.'
                }
                'AutoExec engine-only: exit 0, Access did not start, startsWith.macro true.'
            }
        } finally {
            $watch.Dispose()
            Unregister-Event -SourceIdentifier $watchId
            Remove-Event -SourceIdentifier $watchId -ErrorAction SilentlyContinue
        }
        $logPath = Join-Path $Refused 'export.log'
        if ($result.text.TrimEnd() -cne $expected -or
            ([IO.File]::ReadAllLines($logPath) -join "`n") -cne $expected) {
            throw 'AutoExec default: the console and export.log must give the exact refusal.'
        }
        $entries = [IO.Directory]::GetFileSystemEntries($Refused)
        if ($entries.Length -ne 1 -or $entries[0] -ine $logPath) {
            throw 'AutoExec default: only export.log may remain.'
        }
        'AutoExec default: exit 2, Access did not start, only export.log remains.'

        Invoke-FixtureEngine $InputPath $false {
            param($db)
            Add-FixtureProperty $db 'StartupForm' 10 'RemovedBeforeAccess'
        }
        $result = Invoke-CapturedFixtureExport $Export $InputPath $OutPath @{ TimeLimitSeconds = 25; AllowAutoExec = $true }
        $result.text.TrimEnd()
        if ($result.code -ne 1 -or (Test-Path -LiteralPath (Join-Path $OutPath 'oracle\oracle.json'))) {
            throw 'The watchdog must exit 1 without publishing an oracle.'
        }
        if (Test-Path -LiteralPath (Join-Path $OutPath '.work')) { throw 'The watchdog timeout left .work.' }
        $log = [IO.File]::ReadAllLines((Join-Path $OutPath 'export.log'))
        $expected = 'Refused at Access package save: The exporter could not finish this phase.' + $advice
        if ($log -cnotcontains 'Access did not finish; a startup dialog is the likely cause.' -or
            $log -ccontains 'The Access watchdog did not end the process.' -or $log -cnotcontains $expected -or
            ($result.text -split '\r?\n') -cnotcontains $expected) {
            throw 'The watchdog did not confirm that it ended Access.'
        }
        'Watchdog: exit 1, owned process ended, no oracle and no .work.'
        $startupMessage = 'The database has an AutoExec macro. ' +
            'The exporter removed its startup properties from the private copy. ' +
            'Because -AllowAutoExec was given, Access opens that copy, with code disabled; ' +
            'startup actions that need no trust may run. The exporter quits Access without saving and discards that copy; the original is not changed.'
        if ($log -cnotcontains $startupMessage -or ($result.text -split '\r?\n') -cnotcontains $startupMessage) {
            $failures.Add('AutoExec opt-in: the console and export.log must give the exact startup message.')
        } else { 'AutoExec opt-in: exact startup message in the console and export.log.' }
        if ($failures.Count) { throw ($failures -join "`n") }
    } @($inputDb, $exporter, $refused, $partial)
} else {
    $pwsh = (Get-Command pwsh.exe).Path
    $shipped32 = Join-Path $env:SystemRoot 'SysWOW64\WindowsPowerShell\v1.0\powershell.exe'
    function Invoke-LauncherExport([string]$ShellPath, [string]$Export, [string]$InputPath,
        [string]$OutPath, [string]$Engine) {
        $arguments = @('-NoLogo', '-NoProfile', '-NonInteractive')
        # A Restricted 32-bit host needs scripts enabled for this process.
        if ($ShellPath -ceq $shipped32) { $arguments += '-ExecutionPolicy', 'RemoteSigned' }
        $arguments += '-File', $Export, '-Database', $InputPath, '-Out', $OutPath
        if ($Engine) { $arguments += '-EngineProgId', $Engine }
        & $ShellPath @arguments
    }
    $pair = Join-Path $root 'paired'
    & (Join-Path $PSScriptRoot 'repeat.ps1') -Database $source -Directory $pair -RunExport {
        param($Executable, $InputDb, $Destination)
        $shell = if ((Split-Path -Leaf $Destination) -eq 'first') { $pwsh } else { $shipped32 }
        & $Run {
            param($ShellPath, $Export, $InputPath, $OutPath)
            Invoke-LauncherExport $ShellPath $Export $InputPath $OutPath
        } @($shell, $Executable, $InputDb, $Destination)
    }
    $oracle = Get-Content -LiteralPath (Join-Path $pair 'first\oracle\oracle.json') -Encoding UTF8 -Raw | ConvertFrom-Json
    if ($oracle.engine.bits -ne 64) { throw 'The bundle was not exported by a 64-bit worker.' }
    'Launcher: identical 64-bit worker exports from both shells.'
    & $Run {
        param($ShellPath, $Export, $InputPath, $OutPath, $Missing)
        $report = @(Invoke-LauncherExport $ShellPath $Export $InputPath $OutPath $Missing 2>&1)
        if ($LASTEXITCODE -ne 2 -or (Test-Path -LiteralPath $OutPath) -or
            -not ($report -join "`n").Contains("No supported Access database engine was found (tried $Missing).")) {
            throw 'A missing engine must refuse by name before writing.'
        }
        "Missing engine: $Missing refused by name, exit 2."
    } @($shipped32, $exporter, $source, (Join-Path $root 'missing'), 'DAO.DBEngine.999999')
}
if ($adviceFailures.Count) {
    foreach ($failure in $adviceFailures) { [Console]::Error.WriteLine($failure) }
    throw 'One or more delete-advice checks failed.'
}
