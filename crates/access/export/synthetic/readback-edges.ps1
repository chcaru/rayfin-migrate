#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
$root = New-FixtureFolder $Directory
Invoke-FixtureEngine (Join-Path $root 'zero.accdb') $true {
    param($db)
    $db.Execute('CREATE TABLE Bits (Id LONG CONSTRAINT pk PRIMARY KEY, F DOUBLE)')
    $rs = $db.OpenRecordset('Bits', 2)
    try {
        $rs.AddNew()
        $rs.Fields.Item('Id').Value = 1
        $rs.Fields.Item('F').Value = [BitConverter]::Int64BitsToDouble([long]::MinValue)
        $rs.Update()
    } finally { $rs.Close() }
}
Invoke-FixtureEngine (Join-Path $root 'wide.accdb') $true {
    param($db)
    $columns = @(1..255 | ForEach-Object { 'C{0:D3}' -f $_ })
    $db.Execute('CREATE TABLE Wide (' + (($columns | ForEach-Object { "$_ LONG" }) -join ',') + ')')
    $db.Execute('INSERT INTO Wide (' + ($columns -join ',') + ') VALUES (' + ((1..255) -join ',') + ')')
}
