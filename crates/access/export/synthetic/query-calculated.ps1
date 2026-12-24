#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
$root = New-FixtureFolder $Directory
$original = Join-Path (New-FixtureFolder (Join-Path $root 'originals')) 'note.txt'
[IO.File]::WriteAllText($original, 'invented calculation attachment', $script:Utf8)
$unicode = ([string][char]0x6587) + [char]::ConvertFromUtf32(0x1F9EA)

Invoke-FixtureEngine (Join-Path $root 'query-calculated.accdb') $true {
    param($db)
    $table = $db.CreateTableDef('CalculatedRows')
    $table.Fields.Append($table.CreateField('Id', 4))
    foreach ($column in @(@('LeftText', 121), @('RightText', 122))) {
        $field = $table.CreateField($column[0], 10, $column[1])
        $field.AllowZeroLength = $true
        $table.Fields.Append($field)
    }
    $table.Fields.Append($table.CreateField('Attachment', 101))
    $calc = $table.CreateField('CalcText', 10, 243)
    $calc.Expression = '[LeftText] & [RightText]'
    $table.Fields.Append($calc)
    $key = $table.CreateIndex('PrimaryKey')
    $key.Primary = $true
    $key.Fields.Append($key.CreateField('Id'))
    $table.Indexes.Append($key)
    $db.TableDefs.Append($table)

    $fullLeft = 'a' * 121
    $fullRight = 'b' * 122
    foreach ($row in "1,NULL,NULL", "2,'',''", "3,'',NULL", "4,NULL,''",
        "5,'$unicode','tail  '", "6,'$fullLeft','$fullRight'") {
        $db.Execute("INSERT INTO CalculatedRows (Id, LeftText, RightText) VALUES ($row)", 128)
    }
    $record = $db.OpenRecordset('SELECT * FROM CalculatedRows WHERE Id=5')
    try {
        $record.Edit()
        $child = $record.Fields.Item('Attachment').Value
        try {
            $child.AddNew()
            $child.Fields.Item('FileData').LoadFromFile($original)
            $child.Update()
        } finally { $child.Close() }
        $record.Update()
    } finally { $record.Close() }

    $query = $db.CreateQueryDef('CalculatedRead', 'SELECT CalcText FROM CalculatedRows;')
    $query.Close()
}
