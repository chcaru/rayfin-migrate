#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
$root = New-FixtureFolder $Directory
Invoke-FixtureEngine (Join-Path $root 'datasheet.accdb') $true {
    param($db)
    foreach ($name in 'Populated','Vacant','Paged','AtLimit','OverLimit','OtherRows','HiddenRows') {
        $db.Execute("CREATE TABLE $name (Id LONG CONSTRAINT pk_$name PRIMARY KEY, Caption TEXT(64), OtherCaption TEXT(64))", 128)
        $db.TableDefs.Refresh()
        $db.TableDefs.Item($name).Fields.Item('Caption').AllowZeroLength = $true
    }
    $markup = '<b>' + [char]0x6587 + [char]::ConvertFromUtf32(0x1F9EA) + '</b>  '
    foreach ($values in "63,'$markup','not markup'", "-7,NULL,'not null'", "12,'','not empty'") {
        $db.Execute("INSERT INTO Populated VALUES ($values)", 128)
    }
    $db.Execute("INSERT INTO OtherRows VALUES (-7,'different','elsewhere')", 128)
    $db.Execute("INSERT INTO HiddenRows VALUES (1,'hidden','not shown')", 128)
    $db.Execute('CREATE TABLE CompositeRows (Id LONG, Part LONG, Caption TEXT(64), CONSTRAINT pk_composite PRIMARY KEY (Id,Part))', 128)
    $db.Execute('CREATE TABLE UnkeyedRows (Id LONG, Caption TEXT(64))', 128)
    $db.Execute('CREATE TABLE ShortKeyRows (Id SMALLINT CONSTRAINT pk_short PRIMARY KEY, Caption TEXT(64))', 128)
    $db.CreateQueryDef('SavedRows', 'SELECT Id, Caption FROM Populated').Close()
    foreach ($case in @(@('Paged',101), @('AtLimit',500), @('OverLimit',501))) {
        $name, $count = $case
        $rows = $db.OpenRecordset($name)
        try {
            for ($n = $count; $n -gt 0; $n--) {
                $rows.AddNew()
                $rows.Fields.Item('Id').Value = [int](3 * $n - 280)
                $rows.Fields.Item('Caption').Value = "row $n"
                $rows.Fields.Item('OtherCaption').Value = "other $n"
                $rows.Update()
            }
        } finally { $rows.Close() }
    }
}
Invoke-FixtureAccess (Join-Path $root 'datasheet.accdb') {
    param($app)
    $app.SetHiddenAttribute(0, 'HiddenRows', $true)
}
