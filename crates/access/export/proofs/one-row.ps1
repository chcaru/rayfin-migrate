#requires -Version 5.1
param(
    [Parameter(Mandatory)][string]$Database,
    [Parameter(Mandatory)][string]$Directory,
    [scriptblock]$Run = { param($Action, $Arguments) & $Action @Arguments }
)
$source = (Get-Item -LiteralPath $Database).FullName
. (Join-Path $PSScriptRoot '..\synthetic\common.ps1')
$exporter = Join-Path $PSScriptRoot '..\export.ps1'
$sourceHash = (Get-FileHash -LiteralPath $source).Hash
$root = New-FixtureFolder $Directory
$changed = Join-Path $root 'changed.accdb'
[IO.File]::Copy($source, $changed)
& $Run {
    param($Name)
    Invoke-FixtureEngine $Name $false {
        param($db)
        $db.Execute("UPDATE Pair SET V = 2 WHERE A = 1 AND K = 'two'", 128)
        if ($db.RecordsAffected -ne 1) { throw 'The proof must change exactly one row.' }
    }
} @($changed)
$first = Join-Path $root 'first'
$second = Join-Path $root 'second'
foreach ($copy in @(@($source, $first), @($changed, $second))) {
    & $Run {
        param($Exporter, $Source, $Output)
        & $Exporter -Database $Source -Out $Output -EngineOnly
        if ($LASTEXITCODE -ne 0) { throw 'The engine-only export failed.' }
        if (Test-Path -LiteralPath (Join-Path $Output '.work')) { throw 'Engine-only export left .work.' }
        if (Test-Path -LiteralPath (Join-Path $Output 'oracle\oracle.json')) {
            throw 'Engine-only export published a bundle.'
        }
    } @($exporter, $copy[0], $copy[1])
}
if ((Get-FileHash -LiteralPath $source).Hash -ne $sourceHash) { throw 'The input database changed.' }
$before = Get-Content -LiteralPath (Join-Path $first 'engine-oracle.json') -Encoding UTF8 -Raw | ConvertFrom-Json
$after = Get-Content -LiteralPath (Join-Path $second 'engine-oracle.json') -Encoding UTF8 -Raw | ConvertFrom-Json
foreach ($manifest in $before, $after) {
    if ($null -ne $manifest.package -or $manifest.complete -isnot [bool] -or $manifest.complete) {
        throw 'The engine-only oracle must be explicitly incomplete.'
    }
}
$oldTable = @($before.tables | Where-Object name -ceq 'Pair')
$newTable = @($after.tables | Where-Object name -ceq 'Pair')
if ($oldTable.Count -ne 1 -or $newTable.Count -ne 1 -or $oldTable[0].id -cne $newTable[0].id) {
    throw 'The mutated table is missing or renamed.'
}
$id = $oldTable[0].id
$rows = "oracle\tables\$id.rows"
$hashes = "oracle\tables\$id.hashes"

function Get-EngineFiles([string]$Folder) {
    $files = @(Get-ChildItem -LiteralPath (Join-Path $Folder 'oracle') -File -Recurse)
    @($files + (Get-Item -LiteralPath (Join-Path $Folder 'export.log')) | ForEach-Object {
        $_.FullName.Substring($Folder.Length + 1)
    } | Sort-Object)
}
if (@(Compare-Object (Get-EngineFiles $first) (Get-EngineFiles $second)).Count) {
    throw 'The indexed engine file lists differ.'
}
foreach ($relative in Get-EngineFiles $first) {
    $left = Join-Path $first $relative
    $right = Join-Path $second $relative
    if ($relative -in $rows, $hashes) {
        $a = [IO.File]::ReadAllLines($left)
        $b = [IO.File]::ReadAllLines($right)
        if ($a.Length -ne $b.Length) { throw 'The changed table must have the same row count.' }
        $different = @(for ($i = 0; $i -lt $a.Length; $i++) { if ($a[$i] -cne $b[$i]) { $i } })
        if ($different.Count -ne 1 -or $different[0] -ne 2) {
            throw 'Only line 3 may change in the rows and hashes.'
        }
    } elseif ((Get-FileHash -LiteralPath $left).Hash -ne (Get-FileHash -LiteralPath $right).Hash) {
        throw "An unrelated engine file changed: $relative."
    }
}
if ($before.database.sha256 -eq $after.database.sha256 -or
    $oldTable[0].rows.sha256 -eq $newTable[0].rows.sha256 -or
    $oldTable[0].rows.hashesSha256 -eq $newTable[0].rows.hashesSha256) {
    throw 'The three digests must change.'
}
$after.database.sha256 = $before.database.sha256
$newTable[0].rows.sha256 = $oldTable[0].rows.sha256
$newTable[0].rows.hashesSha256 = $oldTable[0].rows.hashesSha256
if (($after | ConvertTo-Json -Depth 100 -Compress) -cne ($before | ConvertTo-Json -Depth 100 -Compress)) {
    throw 'The engine manifest changed outside the three digests.'
}
'Row mutation: one row line, one hash line and three digests changed.'
