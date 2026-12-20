#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
$folder = New-FixtureFolder $Directory
$database = Join-Path $folder 'synthetic3.accdb'

Invoke-FixtureEngine $database $true {
    param($db)
    $column = [string][char]0x00dc + 'nits per Box'
    $db.Execute(('CREATE TABLE [Order Details] ([Order ID] AUTOINCREMENT CONSTRAINT [pk order] PRIMARY KEY, [Unit Price] CURRENCY, [Qty/Box] LONG, [{0}] LONG, [100% Done?] YESNO, [Name] TEXT(30), [a-b_c] TEXT(5))' -f $column))
    $db.Execute('CREATE INDEX [by price and name] ON [Order Details] ([Unit Price] DESC, [Name])')
    $db.Execute('CREATE TABLE Tbl_x0020_Odd (Id LONG, [Order ID] LONG, CONSTRAINT pk_odd PRIMARY KEY (Id))')
    Add-FixtureRelation $db 'Odd to Order Details' 'Order Details' 'Tbl_x0020_Odd' 'Order ID' 'Order ID' 0
    $db.Execute("INSERT INTO [Order Details] ([Unit Price], [Qty/Box], [Name]) VALUES (1.5, 2, 'x')")
    $db.Execute("INSERT INTO [Order Details] ([Unit Price], [Name]) VALUES (2.25, 'y & <z>')")
    [void]$db.CreateQueryDef("It's mine", 'SELECT [Order ID], [Unit Price] FROM [Order Details]')
    [void]$db.CreateQueryDef('say "hi"', 'SELECT [Name] FROM [Order Details]')
}
