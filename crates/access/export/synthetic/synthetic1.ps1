#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
$folder = New-FixtureFolder $Directory
$database = Join-Path $folder 'synthetic1.accdb'

Invoke-FixtureEngine $database $true {
    param($db)
    $db.Execute('CREATE TABLE Shelf (ShelfId AUTOINCREMENT CONSTRAINT pk_shelf PRIMARY KEY, Label TEXT(40) NOT NULL, Capacity LONG, Notes MEMO)')
    $db.Execute('CREATE TABLE Item (ItemId AUTOINCREMENT CONSTRAINT pk_item PRIMARY KEY, ShelfId LONG NOT NULL, Title TEXT(80) NOT NULL, Price CURRENCY, Weight DOUBLE, Added DATETIME, Active YESNO)')
    $db.Execute('CREATE TABLE ItemTag (ItemId LONG NOT NULL, Tag TEXT(20) NOT NULL, CONSTRAINT pk_itemtag PRIMARY KEY (ItemId, Tag))')
    Add-FixtureRelation $db 'ShelfItem' 'Shelf' 'Item' 'ShelfId' 'ShelfId' 0x100
    Add-FixtureRelation $db 'ItemItemTag' 'Item' 'ItemTag' 'ItemId' 'ItemId' 0x1000
    $db.Execute("INSERT INTO Shelf (Label, Capacity, Notes) VALUES ('North', 10, 'first')")
    $db.Execute("INSERT INTO Shelf (Label, Capacity) VALUES ('South', 4)")
    $db.Execute("INSERT INTO Item (ShelfId, Title, Price, Weight, Added, Active) VALUES (1, 'Lamp', 12.5, 1.25, #2026-01-15 10:30:00#, True)")
    $db.Execute("INSERT INTO Item (ShelfId, Title, Price, Weight, Added, Active) VALUES (1, 'Chair', 80, 7.5, #2026-02-01#, False)")
    $db.Execute("INSERT INTO Item (ShelfId, Title, Price, Active) VALUES (2, 'Vase', 30.25, True)")
    $db.Execute("INSERT INTO ItemTag (ItemId, Tag) VALUES (1, 'light')")
    $db.Execute("INSERT INTO ItemTag (ItemId, Tag) VALUES (1, 'home')")
    [void]$db.CreateQueryDef('ItemsPerShelf', 'SELECT Shelf.Label, Count(Item.ItemId) AS Items, Sum(Item.Price) AS Total FROM Shelf LEFT JOIN Item ON Shelf.ShelfId = Item.ShelfId GROUP BY Shelf.Label')
    [void]$db.CreateQueryDef('ItemsOver', 'PARAMETERS MinPrice Currency; SELECT Title, Price FROM Item WHERE Price > [MinPrice] ORDER BY Title')
    [void]$db.CreateQueryDef('Deactivate', 'UPDATE Item SET Active = False WHERE Price < 20')
}

Invoke-FixtureAccess $database {
    param($app)
    $form = $app.CreateForm()
    $form.RecordSource = 'Item'
    $form.Caption = 'Item detail'
    $name = $form.Name
    $control = $app.CreateControl($name, 109, 0, '', 'Title', 1500, 300, 3000, 300)
    $control.Name = 'txtTitle'
    $control = $app.CreateControl($name, 109, 0, '', 'Price', 1500, 700, 1500, 300)
    $control.Name = 'txtPrice'
    $control = $app.CreateControl($name, 106, 0, '', 'Active', 1500, 1100, 300, 300)
    $control.Name = 'chkActive'
    $control = $app.CreateControl($name, 111, 0, '', 'ShelfId', 1500, 1500, 2000, 300)
    $control.Name = 'cboShelf'
    $control.RowSource = 'SELECT ShelfId, Label FROM Shelf ORDER BY Label'
    $control.ColumnCount = 2
    $control.BoundColumn = 1
    Save-FixtureObject $app 2 $name 'ItemDetail'
}

Invoke-FixtureAccess $database {
    param($app)
    $report = $app.CreateReport()
    $report.RecordSource = 'ItemsPerShelf'
    $name = $report.Name
    [void]$app.CreateReportControl($name, 109, 0, '', 'Label', 300, 100, 3000, 300)
    [void]$app.CreateReportControl($name, 109, 0, '', 'Total', 3600, 100, 1500, 300)
    Save-FixtureObject $app 3 $name 'ShelfTotals'
    $module = @'
Option Compare Database
Option Explicit

Public Function Doubled(ByVal n As Long) As Long
    Doubled = n * 2
End Function
'@
    Import-FixtureText $app 5 'Helpers' $module ([Text.Encoding]::ASCII)
}
