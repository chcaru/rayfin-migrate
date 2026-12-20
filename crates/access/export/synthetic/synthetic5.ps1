#requires -Version 5.1
[CmdletBinding(DefaultParameterSetName = 'Build')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Build')][string]$Directory,
    [Parameter(Mandatory, ParameterSetName = 'Decimal')][string]$DeclaredDecimal
)
. (Join-Path $PSScriptRoot 'common.ps1')

if ($PSCmdlet.ParameterSetName -eq 'Decimal') {
    $source = [System.Data.OleDb.OleDbConnectionStringBuilder]::new()
    $source.Provider = 'Microsoft.ACE.OLEDB.12.0'
    $source['Data Source'] = $DeclaredDecimal
    $connection = New-Object -ComObject ADODB.Connection
    try {
        $connection.Open($source.ConnectionString)
        try { [void]$connection.Execute('ALTER TABLE Edge ADD COLUMN Dec2 DECIMAL(28,10)') }
        finally { $connection.Close() }
    } finally { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($connection) }
    return
}

$folder = New-FixtureFolder $Directory
$database = Join-Path $folder 'synthetic5.accdb'
$invariant = [Globalization.CultureInfo]::InvariantCulture

function Convert-FixtureCodeUnits([int[]]$Codes) {
    -join ($Codes | ForEach-Object { [char]$_ })
}

function Add-FixtureRows($Db, [string]$Table, [hashtable[]]$Rows) {
    $record = $Db.OpenRecordset($Table)
    try {
        foreach ($row in $Rows) {
            $record.AddNew()
            foreach ($name in $row.Keys) {
                [void][System.__ComObject].InvokeMember('Value', [Reflection.BindingFlags]::SetProperty,
                    $null, $record.Fields.Item($name), @(, $row[$name]))
            }
            $record.Update()
        }
    } finally { $record.Close() }
}

Invoke-FixtureEngine $database $true {
    param($db)
    $db.Execute('CREATE TABLE Edge (Id AUTOINCREMENT CONSTRAINT pk_edge PRIMARY KEY, Label TEXT(60) NOT NULL, B YESNO, U1 BYTE, I2 SHORT, I4 LONG, R4 SINGLE, R8 DOUBLE, Cy CURRENCY, Dt DATETIME, Tx TEXT(255), Mm MEMO, Gu GUID, Bin LONGBINARY)')
    $db.Execute('CREATE TABLE ImplicitDecimal (Label TEXT(60) CONSTRAINT pk_implicit PRIMARY KEY)')
    $edge = $db.TableDefs.Item('Edge')
    $edge.Fields.Append($edge.CreateField('Big', 16))
    $edge.Fields.Item('Tx').AllowZeroLength = $true
    $edge.Fields.Item('Mm').AllowZeroLength = $true
    $calculated = $edge.CreateField('NextByte', 4)
    $calculated.Expression = '[U1]+1'
    $edge.Fields.Append($calculated)

    $implicit = $db.TableDefs.Item('ImplicitDecimal')
    $implicit.Fields.Append($implicit.CreateField('Dec', 20))
    $db.Execute('CREATE TABLE NonFinite (Label TEXT(60) CONSTRAINT pk_nonfinite PRIMARY KEY, R4 SINGLE, R8 DOUBLE)')
    $db.Execute('CREATE TABLE Pair (A LONG NOT NULL, K TEXT(10) NOT NULL, V DOUBLE, CONSTRAINT pk_pair PRIMARY KEY (A, K))')
    $db.Execute('CREATE TABLE Loose (N LONG, S TEXT(10))')
}

# Set a declared decimal scale through the provider in a separate process.
$args = @('-NoProfile', '-NonInteractive', '-File', $PSCommandPath, '-DeclaredDecimal', $database)
$info = [Diagnostics.ProcessStartInfo]::new((Get-WindowsPowerShell ([Environment]::Is64BitProcess)), (Format-ProcessArguments $args))
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
$worker = [Diagnostics.Process]::Start($info)
try {
    if (-not $worker.WaitForExit(120000) -or $worker.ExitCode -ne 0) {
        throw 'The provider did not create the declared decimal field.'
    }
} finally {
    if (-not $worker.HasExited) { Stop-Process -Id $worker.Id -Force }
    $worker.Dispose()
}

Invoke-FixtureEngine $database $false {
    param($db)
    $subnormal = [BitConverter]::ToSingle([BitConverter]::GetBytes([int]1), 0)
    $negativeZero = [BitConverter]::Int64BitsToDouble([long]::MinValue)
    Add-FixtureRows $db 'Edge' @(
        @{ Label = 'all null' }
        @{ Label = 'high'; B = $true; U1 = [byte]255; I2 = [int16]::MaxValue; I4 = [int]::MaxValue; R4 = [single]::MaxValue; R8 = [double]::MaxValue; Cy = [decimal]::Parse('922337203685477.5807', $invariant); Dt = [datetime]'9999-12-31T23:59:59'; Big = [long]::MaxValue }
        @{ Label = 'low'; B = $false; U1 = [byte]0; I2 = [int16]::MinValue; I4 = [int]::MinValue; R4 = [single]::MinValue; R8 = [double]::MinValue; Cy = [decimal]::Parse('-922337203685477.5808', $invariant); Dt = [datetime]'0100-01-01T00:00:00'; Big = [long]::MinValue }
        @{ Label = 'small'; R4 = $subnormal; R8 = [double]::Epsilon; Cy = [decimal]::Parse('0.0001', $invariant); Dt = [datetime]'1899-12-30T00:00:00' }
        @{ Label = 'tenth'; R4 = [single]0.1; R8 = [double]0.1; Cy = [decimal]::Parse('12.5', $invariant) }
        @{ Label = 'needs seventeen digits'; R8 = ([double]0.1 + [double]0.2); R4 = [single]16777217 }
        @{ Label = 'negative zero'; R8 = $negativeZero; R4 = [single]$negativeZero }
        @{ Label = 'date before the zero date, with a time'; Dt = [datetime]'1899-12-29T12:00:00' }
        @{ Label = 'date 1752'; Dt = [datetime]'1752-09-13T00:00:00' }
        @{ Label = 'date with milliseconds'; Dt = ([datetime]'2026-01-15T10:30:00').AddMilliseconds(123) }
        @{ Label = 'time only'; Dt = [datetime]'1899-12-30T18:45:10' }
        @{ Label = 'text empty'; Tx = ''; Mm = '' }
        @{ Label = 'text spaces'; Tx = '  lead and trail  '; Mm = ' ' }
        @{ Label = 'text controls'; Tx = "tab`tcr-lf`r`nlf`nend"; Mm = "line one`r`nGO`r`n:r nothing`r`nlast" }
        @{ Label = 'text quotes and variables'; Tx = 'it''s "quoted" $(name) $name [x] -- /* */ ; N'''; Mm = '\N \t \\ %' }
        @{ Label = 'text outside the first plane'; Tx = ('face ' + (Convert-FixtureCodeUnits 0xD83D, 0xDE00) + ' end'); Mm = (Convert-FixtureCodeUnits 0x65, 0x301, 0x130, 0x131, 0xFF21, 0xFEFF, 0x200B) }
        @{ Label = 'text lone surrogate'; Tx = ('a' + [char]0xD800 + 'b') }
        @{ Label = 'text nul'; Tx = ('a' + [char]0 + 'b') }
        @{ Label = 'text long'; Tx = ('x' * 255); Mm = (('0123456789' * 7000) + 'end') }
        @{ Label = 'hash and link-like text'; Tx = 'shown#https://example.invalid/a#part#' }
        @{ Label = 'guid'; Gu = '{guid {0F8FAD5B-D9CB-469F-A165-70867728950E}}' }
        @{ Label = 'binary'; Bin = [byte[]](0, 1, 2, 255, 254) }
        @{ Label = 'binary empty'; Bin = [byte[]]::new(0) }
        @{ Label = 'decimal scale'; Dec2 = [decimal]::Parse('123456789012345678.0123456789', $invariant) }
        @{ Label = 'decimal scale small'; Dec2 = [decimal]::Parse('-0.0000000001', $invariant) }
        @{ Label = 'decimal scale whole'; Dec2 = [decimal]5 }
    )
    $db.Execute("INSERT INTO Edge (Label, Dt) VALUES ('date finer than a millisecond', CDate(46037.4375004321))")
    $db.Execute("INSERT INTO Edge (Label, Cy) VALUES ('currency by SQL', -0.5)")
    Add-FixtureRows $db 'ImplicitDecimal' @(
        @{ Label = 'high'; Dec = [decimal]::Parse('999999999999999999', $invariant) }
        @{ Label = 'low'; Dec = [decimal]::Parse('-999999999999999999', $invariant) }
    )
    Add-FixtureRows $db 'NonFinite' @(
        @{ Label = 'not a number'; R8 = [double]::NaN }
        @{ Label = 'infinity'; R8 = [double]::PositiveInfinity }
        @{ Label = 'negative infinity single'; R4 = [single]::NegativeInfinity }
    )
    $db.Execute("INSERT INTO Pair (A, K, V) VALUES (1, 'one', 1.5)")
    $db.Execute("INSERT INTO Pair (A, K, V) VALUES (1, 'two', Null)")
    $db.Execute("INSERT INTO Pair (A, K) VALUES (2, 'one')")
    Add-FixtureRelation $db 'EdgePair' 'Edge' 'Pair' 'Id' 'A' 0x1100
    $db.Execute("INSERT INTO Loose (N, S) VALUES (7, 'same')")
    $db.Execute("INSERT INTO Loose (N, S) VALUES (7, 'same')")
    $db.Execute('INSERT INTO Loose (N, S) VALUES (8, Null)')

    $queries = [ordered]@{
        Labels = 'SELECT Label FROM Edge UNION ALL SELECT K FROM Pair'
        FixedCounts = 'TRANSFORM Count(*) AS Copies SELECT N FROM Loose GROUP BY N PIVOT S IN ("same", "other")'
        DynamicCounts = 'TRANSFORM Count(*) AS Copies SELECT N FROM Loose GROUP BY N PIVOT S'
        Above = 'PARAMETERS Minimum Long; SELECT Id FROM Edge WHERE Id > [Minimum]'
        ClearLoose = 'DELETE FROM Loose'
        Divide = 'SELECT Id FROM Edge WHERE 1/(Id-1) > 0'
    }
    foreach ($name in $queries.Keys) { [void]$db.CreateQueryDef($name, $queries[$name]) }
}
