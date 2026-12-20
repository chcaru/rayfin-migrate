#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
. (Join-Path $PSScriptRoot 'synthetic2-backing.ps1')
$folder = New-FixtureFolder $Directory
$database = Join-Path $folder 'synthetic2.accdb'

$createTables = {
    param($db)
    $db.Execute('CREATE TABLE Shelf (ShelfId AUTOINCREMENT CONSTRAINT pk_shelf PRIMARY KEY, Label TEXT(40) NOT NULL, Capacity LONG, Notes MEMO, ParentShelfId LONG)')
    $db.Execute('CREATE TABLE Item (ItemId AUTOINCREMENT CONSTRAINT pk_item PRIMARY KEY, ShelfId LONG NOT NULL, Title TEXT(80) NOT NULL, Price CURRENCY, Qty SHORT, Weight DOUBLE, Ratio SINGLE, Level BYTE, Added DATETIME, Active YESNO, Tag GUID, Picture OLEOBJECT, Code TEXT(12))')
    $db.Execute('CREATE TABLE ItemTag (ItemId LONG NOT NULL, Tag TEXT(20) NOT NULL, CONSTRAINT pk_itemtag PRIMARY KEY (ItemId, Tag))')
    $db.Execute('CREATE TABLE Kind (KindCode TEXT(4) CONSTRAINT pk_kind PRIMARY KEY, KindName TEXT(30) NOT NULL)')
    $db.Execute('CREATE UNIQUE INDEX ux_item_code ON Item (Code) WITH IGNORE NULL')
    $db.Execute('CREATE INDEX ix_item_title ON Item (Title, Added DESC)')

    $item = $db.TableDefs.Item('Item')
    $quantity = $item.Fields.Item('Qty')
    $quantity.DefaultValue = '1'
    $quantity.ValidationRule = '>=0'
    $quantity.ValidationText = 'Quantity cannot be negative'
    $item.ValidationRule = '[Price] Is Null Or [Price]>=0'
    $item.ValidationText = 'Price cannot be negative'
    Add-FixtureProperty $item.Fields.Item('Title') 'Description' 10 'What the item is called'
    Add-FixtureProperty $item.Fields.Item('Price') 'Caption' 10 'Unit price'
    Add-FixtureProperty $item.Fields.Item('Price') 'Format' 10 'Currency'
    $lookup = $item.Fields.Item('ShelfId')
    Add-FixtureProperty $lookup 'DisplayControl' 3 111
    Add-FixtureProperty $lookup 'RowSourceType' 10 'Table/Query'
    Add-FixtureProperty $lookup 'RowSource' 12 'SELECT ShelfId, Label FROM Shelf ORDER BY Label'
    Add-FixtureProperty $lookup 'BoundColumn' 3 1
    Add-FixtureProperty $lookup 'ColumnCount' 3 2
    $total = $item.CreateField('LineTotal', 5)
    $total.Expression = '[Price]*[Qty]'
    $item.Fields.Append($total)
    $link = $item.CreateField('Link', 12)
    $link.Attributes = 0x8000
    $item.Fields.Append($link)
    foreach ($field in @{ Big = 16 }, @{ Exact = 20 }, @{ AddedExact = 26 }, @{ Files = 101 }, @{ Colours = 109 }, @{ Numbers = 104 }) {
        foreach ($name in $field.Keys) { $item.Fields.Append($item.CreateField($name, $field[$name])) }
    }
    Add-FixtureProperty $db.TableDefs.Item('Shelf').Fields.Item('Notes') 'TextFormat' 2 1
    Add-FixtureRelation $db 'ShelfItem' 'Shelf' 'Item' 'ShelfId' 'ShelfId' 0x100
    Add-FixtureRelation $db 'ItemItemTag' 'Item' 'ItemTag' 'ItemId' 'ItemId' 0x1000
    Add-FixtureRelation $db 'ShelfParent' 'Shelf' 'Shelf' 'ShelfId' 'ParentShelfId' 0
    Add-FixtureRelation $db 'KindItemLoose' 'Kind' 'Item' 'KindCode' 'Code' 2

    $depot = $db.CreateTableDef('Depot')
    $depot.Connect = ";DATABASE=$backing"
    $depot.SourceTableName = 'Depot'
    $db.TableDefs.Append($depot)

    $db.Execute("INSERT INTO Shelf (Label, Capacity, Notes) VALUES ('North', 10, 'first')")
    $db.Execute("INSERT INTO Shelf (Label, Capacity, ParentShelfId) VALUES ('South', 4, 1)")
    $db.Execute("INSERT INTO Kind (KindCode, KindName) VALUES ('LAMP', 'Lamps')")
    $db.Execute("INSERT INTO Item (ShelfId, Title, Price, Qty, Weight, Ratio, [Level], Added, Active, Code) VALUES (1, 'Lamp', 12.5, 2, 1.25, 0.1, 3, #2026-01-15 10:30:00#, True, 'LAMP')")
    $db.Execute("INSERT INTO Item (ShelfId, Title, Price, Qty, Weight, Added, Active) VALUES (1, 'Chair', 80, 1, 7.5, #2026-02-01#, False)")
    $db.Execute("INSERT INTO Item (ShelfId, Title, Price, Active) VALUES (2, 'Vase', 30.25, True)")
    $db.Execute("INSERT INTO Item (ShelfId, Title, Active) VALUES (2, 'Bowl with ""quotes"", <angle> & ampersand', False)")
    $db.Execute("INSERT INTO ItemTag (ItemId, Tag) VALUES (1, 'light')")
    $db.Execute("INSERT INTO ItemTag (ItemId, Tag) VALUES (1, 'home')")

    $remote = $db.CreateQueryDef('Remote')
    $remote.Connect = 'ODBC;DSN=NoSuchSource'
    $remote.SQL = 'SELECT 1 AS One'
    $remote.ReturnsRecords = $true
    $queries = [ordered]@{
        ItemsPerShelf = 'SELECT Shelf.Label, Count(Item.ItemId) AS Items, Sum(Item.Price) AS Total FROM Shelf LEFT JOIN Item ON Shelf.ShelfId = Item.ShelfId GROUP BY Shelf.Label'
        ItemsOver = 'PARAMETERS MinPrice Currency; SELECT Title, Price FROM Item WHERE Price > [MinPrice] ORDER BY Title'
        ItemsLike = "SELECT Title, IIf([Active], 'yes', 'no') AS IsActive, Nz([Price], 0) AS PriceOrZero, Format([Added], 'yyyy-mm') AS AddedMonth FROM Item WHERE Title Like 'C*' OR Added > #2026-01-31#"
        AllLabels = 'SELECT Label AS Name FROM Shelf UNION ALL SELECT Title FROM Item'
        PriceByShelf = 'TRANSFORM Sum(Item.Price) AS SumOfPrice SELECT Item.Active FROM Item GROUP BY Item.Active PIVOT Item.ShelfId'
        Deactivate = 'UPDATE Item SET Active = False WHERE Price < 20'
        AppendTag = "INSERT INTO ItemTag (ItemId, Tag) SELECT ItemId, 'new' FROM Item WHERE Active = True"
        DeleteTags = "DELETE FROM ItemTag WHERE Tag = 'old'"
        MakeCopy = 'SELECT Item.* INTO ItemCopy FROM Item'
        AddColumn = 'ALTER TABLE Kind ADD COLUMN Remark TEXT(20)'
        OnQuery = 'SELECT Label, Items FROM ItemsPerShelf WHERE Items > 0'
    }
    foreach ($name in $queries.Keys) { [void]$db.CreateQueryDef($name, $queries[$name]) }
    Add-FixtureProperty $db.QueryDefs.Item('OnQuery') 'Description' 10 'Reads another saved query'
    Add-FixtureProperty $db.QueryDefs.Item('ItemsPerShelf') 'My Note' 10 'invented'
}

Invoke-Synthetic2Backing {
    param($backing)
    Invoke-FixtureEngine $database $true $createTables
}

Invoke-FixtureAccess $database {
    param($app)
    $form = $app.CreateForm()
    $form.RecordSource = 'ItemTag'
    $form.DefaultView = 1
    $name = $form.Name
    $control = $app.CreateControl($name, 109, 0, '', 'Tag', 300, 100, 2000, 300)
    $control.Name = 'txtTag'
    Save-FixtureObject $app 2 $name 'ItemTagList'
}

Invoke-FixtureAccess $database {
    param($app)
    $report = $app.CreateReport()
    $report.RecordSource = 'Item'
    $name = $report.Name
    [void]$app.CreateGroupLevel($name, 'ShelfId', $true, $true)
    [void]$app.CreateReportControl($name, 109, 0, '', 'Title', 300, 100, 3000, 300)
    [void]$app.CreateReportControl($name, 109, 0, '', 'Price', 3600, 100, 1500, 300)
    $total = $app.CreateReportControl($name, 109, 6, '', '=Sum([Price])', 3600, 100, 1500, 300)
    $total.Name = 'txtGroupTotal'
    Save-FixtureObject $app 3 $name 'ItemsByShelf'

    $module = @'
Option Compare Database
Option Explicit

Public Function Doubled(ByVal n As Long) As Long
    Doubled = n * 2
End Function
'@
    $macro = @'
Version =196611
ColumnsShown =0
Begin
    Action ="MsgBox"
    Argument ="Saved"
    Argument ="-1"
    Argument ="0"
End
'@
    $dataMacro = @'
<?xml version="1.0" encoding="utf-16" standalone="no"?>
<DataMacros xmlns="http://schemas.microsoft.com/office/accessservices/2009/11/application"><DataMacro Event="BeforeChange"><Statements><ConditionalBlock><If><Condition>IsNull([Notes])</Condition><Statements><Action Name="SetField"><Argument Name="Field">Notes</Argument><Argument Name="Value">"none"</Argument></Action></Statements></If></ConditionalBlock></Statements></DataMacro></DataMacros>
'@
    Import-FixtureText $app 5 'Helpers' $module ([Text.Encoding]::ASCII)
    Import-FixtureText $app 4 'ShowSaved' $macro ([Text.Encoding]::ASCII)
    Import-FixtureText $app 12 'Shelf' $dataMacro ([Text.Encoding]::Unicode)
    $app.SetHiddenAttribute(1, 'OnQuery', $true)
}
