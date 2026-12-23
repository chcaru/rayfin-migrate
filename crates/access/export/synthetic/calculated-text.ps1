#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
$root = New-FixtureFolder $Directory
$original = Join-Path $root 'calculated-text.accdb'
$edited = Join-Path $root 'calculated-text-edited.accdb'
$unicode = ([string][char]0x6587) + [char]::ConvertFromUtf32(0x1F9EA)
$label = "'" + $unicode

function Add-Text($Table, [string]$Name, [int]$Size, [string]$Expression) {
    $field = $Table.CreateField($Name, 10, $Size)
    if ($Expression) { $field.Expression = $Expression }
    else { $field.AllowZeroLength = $true }
    $Table.Fields.Append($field)
}

Invoke-FixtureEngine $original $true {
    param($db)
    $table = $db.CreateTableDef('TextSamples')
    $table.Fields.Append($table.CreateField('Id', 4))
    Add-Text $table 'InputA' 20
    Add-Text $table 'InputB' 20
    # DAO reported 243 for these calculated fields, regardless of the requested sizes below.
    Add-Text $table 'SameText' 20 '[InputA]'
    Add-Text $table 'EmptyLiteral' 1 '""'
    Add-Text $table 'Joined' 40 '[InputA] & [InputB]'
    Add-Text $table 'Labelled' 44 ('[InputA] & "' + $label + '" & [InputB]')
    $key = $table.CreateIndex('PrimaryKey')
    $key.Primary = $true
    $key.Fields.Append($key.CreateField('Id'))
    $table.Indexes.Append($key)
    $db.TableDefs.Append($table)

    $refused = $db.CreateTableDef('UnsupportedText')
    Add-Text $refused 'InputA' 20
    Add-Text $refused 'UpperText' 20 'UCase([InputA])'
    $db.TableDefs.Append($refused)
    $db.Execute("INSERT INTO [UnsupportedText] ([InputA]) VALUES ('a')", 128)

    $values = @(
        "1,NULL,NULL", "2,'',''", "3,'$unicode',NULL", "4,NULL,'$unicode'",
        "5,' ',''", "6,'','tail'", "7,'plain','text'"
    )
    foreach ($row in $values) {
        $db.Execute("INSERT INTO [TextSamples] ([Id], [InputA], [InputB]) VALUES ($row)", 128)
    }
}

Copy-Item -LiteralPath $original -Destination $edited
Invoke-FixtureEngine $edited $false {
    param($db)
    $db.Execute("UPDATE [TextSamples] SET [InputA] = 'changed' WHERE [Id] = 3", 128)
    if ($db.RecordsAffected -ne 1) { throw 'Expected one edited row.' }
}
