#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
$root = New-FixtureFolder $Directory
$unicode = ([string][char]0x6587) + [char]::ConvertFromUtf32(0x1F9EA)

Invoke-FixtureEngine (Join-Path $root 'query-star.accdb') $true {
    param($db)
    $db.Execute('CREATE TABLE StarRows (Zulu LONG, Alpha LONG)', 128)
    $db.Execute('ALTER TABLE StarRows ADD COLUMN StarNote TEXT(12)', 128)
    $note = $db.TableDefs.Item('StarRows').Fields.Item('StarNote')
    $note.AllowZeroLength = $true
    foreach ($row in "7,7,'$unicode  '", "7,7,'$unicode  '", "8,8,''") {
        $db.Execute("INSERT INTO StarRows (Zulu, Alpha, StarNote) VALUES ($row)", 128)
    }

    $db.Execute('CREATE TABLE OrderedRows (PositionKey INTEGER, Caption TEXT(20))', 128)
    $db.Execute("INSERT INTO OrderedRows (PositionKey, Caption) VALUES (2,'second')", 128)
    $db.Execute('INSERT INTO OrderedRows (PositionKey, Caption) VALUES (1,NULL)', 128)
    $db.Execute('CREATE TABLE VacantRows (VacantText TEXT(9))', 128)

    $sql = [ordered]@{
        StarAll = 'SELECT * FROM StarRows;'
        StarQualified = 'SELECT OrderedRows.* FROM OrderedRows ORDER BY PositionKey DESC;'
        StarZero = 'SELECT * FROM VacantRows;'
    }
    foreach ($name in $sql.Keys) {
        $query = $db.CreateQueryDef($name, $sql[$name])
        $query.Close()
    }
}
