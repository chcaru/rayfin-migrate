#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
Assert-FixtureLayoutHost
$folder = New-FixtureFolder $Directory
$database = Join-Path $folder 'synthetic4.accdb'

Invoke-FixtureEngine $database $true {
    param($db)
    $db.Execute('CREATE TABLE Crate (CrateId AUTOINCREMENT CONSTRAINT pk_crate PRIMARY KEY, Label TEXT(40) NOT NULL, Kind LONG, Sealed YESNO)')
    $db.Execute('CREATE TABLE Parcel (ParcelId AUTOINCREMENT CONSTRAINT pk_parcel PRIMARY KEY, CrateId LONG NOT NULL, Remark TEXT(50))')
    Add-FixtureRelation $db 'CrateParcel' 'Crate' 'Parcel' 'CrateId' 'CrateId' 0x1000
    $db.Execute("INSERT INTO Crate (Label, Kind, Sealed) VALUES ('Blue', 1, True)")
    $db.Execute("INSERT INTO Crate (Label, Kind, Sealed) VALUES ('Green', 2, False)")
    $db.Execute("INSERT INTO Parcel (CrateId, Remark) VALUES (1, 'first')")
    $db.Execute("INSERT INTO Parcel (CrateId, Remark) VALUES (1, 'second')")
    $db.Execute("INSERT INTO Parcel (CrateId, Remark) VALUES (2, 'third')")
    [void]$db.CreateQueryDef('CrateLabels', 'SELECT CrateId, Label FROM Crate ORDER BY Label')
    [void]$db.CreateQueryDef('ParcelsPerCrate', 'SELECT Crate.Label, Count(Parcel.ParcelId) AS Parcels FROM Crate LEFT JOIN Parcel ON Crate.CrateId = Parcel.CrateId WHERE Crate.Sealed = True GROUP BY Crate.Label ORDER BY Crate.Label')
}

function Add-FixtureEvent([string]$Text, [string]$Anchor, [string[]]$Lines) {
    $at = $Text.IndexOf($Anchor, [StringComparison]::Ordinal)
    if ($at -lt 0) { throw 'The text form is missing the expected event control.' }
    $start = $Text.LastIndexOf("`n", $at) + 1
    $indent = $Text.Substring($start, $at - $start)
    $end = $Text.IndexOf("`n", $at) + 1
    $insert = ($Lines | ForEach-Object { "$indent$_`r`n" }) -join ''
    $Text.Insert($end, $insert)
}

Invoke-FixtureAccess $database -Layout96Dpi -Build {
    param($app)
    $form = $app.CreateForm()
    $form.RecordSource = 'Parcel'
    $form.DefaultView = 1
    $name = $form.Name
    $control = $app.CreateControl($name, 109, 0, '', 'Remark', 1500, 100, 2500, 300)
    $control.Name = 'txtRemark'
    $label = $app.CreateControl($name, 100, 0, 'txtRemark', '', 100, 100, 1300, 300)
    $label.Name = 'lblRemark'
    $label.Caption = 'Remark'
    Save-FixtureObject $app 2 $name 'ParcelList'
}

Invoke-FixtureAccess $database -Layout96Dpi -Build {
    param($app)
    $form = $app.CreateForm()
    $form.RecordSource = 'Crate'
    $form.Caption = 'Crate card'
    $name = $form.Name
    $control = $app.CreateControl($name, 109, 0, '', 'Label', 1500, 300, 3000, 300)
    $control.Name = 'txtLabel'
    $label = $app.CreateControl($name, 100, 0, 'txtLabel', '', 300, 300, 1100, 300)
    $label.Name = 'lblLabel'
    $label.Caption = 'Label'
    $control = $app.CreateControl($name, 106, 0, '', 'Sealed', 1500, 700, 300, 300)
    $control.Name = 'chkSealed'
    $label = $app.CreateControl($name, 100, 0, 'chkSealed', '', 300, 700, 1100, 300)
    $label.Name = 'lblSealed'
    $label.Caption = 'Sealed'
    $control = $app.CreateControl($name, 111, 0, '', '', 1500, 1100, 2000, 300)
    $control.Name = 'cboJump'
    $control.RowSource = 'CrateLabels'
    $control.ColumnCount = 2
    $control.BoundColumn = 1
    $control = $app.CreateControl($name, 107, 0, '', 'Kind', 300, 1600, 2600, 900)
    $control.Name = 'grpKind'
    $option = $app.CreateControl($name, 105, 0, 'grpKind', '', 500, 1900, 300, 300)
    $option.Name = 'optSmall'
    $option.OptionValue = 1
    $label = $app.CreateControl($name, 100, 0, 'optSmall', '', 850, 1900, 700, 300)
    $label.Name = 'lblSmall'
    $label.Caption = 'Small'
    $option = $app.CreateControl($name, 105, 0, 'grpKind', '', 1700, 1900, 300, 300)
    $option.Name = 'optLarge'
    $option.OptionValue = 2
    $label = $app.CreateControl($name, 100, 0, 'optLarge', '', 2050, 1900, 700, 300)
    $label.Name = 'lblLarge'
    $label.Caption = 'Large'
    $button = $app.CreateControl($name, 104, 0, '', '', 3200, 1700, 1500, 400)
    $button.Name = 'cmdBeep'
    $button.Caption = 'Beep'
    $button = $app.CreateControl($name, 104, 0, '', '', 3200, 2200, 1500, 400)
    $button.Name = 'cmdBeepTwo'
    $button.Caption = 'Beep twice'
    $button = $app.CreateControl($name, 104, 0, '', '', 4800, 1700, 1300, 400)
    $button.Name = 'cmdRing'
    $button.Caption = 'Ring'
    $button.OnClick = 'Ring'
    $form.Controls.Item('txtLabel').AfterUpdate = '=Shout()'
    $tab = $app.CreateControl($name, 123, 0, '', '', 300, 2800, 5200, 2400)
    $tab.Name = 'tabMore'
    if ($tab.Pages.Count -lt 1) { [void]$app.CreateControl($name, 124, 0, 'tabMore', '', 0, 0, 0, 0) }
    $tab.Pages.Item(0).Name = 'pgParcels'
    $tab.Pages.Item(0).Caption = 'Parcels'
    if ($tab.Pages.Count -lt 2) { [void]$tab.Pages.Add() }
    $tab.Pages.Item(1).Name = 'pgNotes'
    $tab.Pages.Item(1).Caption = 'Notes'
    $control = $app.CreateControl($name, 112, 0, 'pgParcels', '', 500, 3400, 4600, 1500)
    $control.Name = 'subParcels'
    $control.SourceObject = 'Form.ParcelList'
    $control.LinkChildFields = 'CrateId'
    $control.LinkMasterFields = 'CrateId'
    $app.DoCmd.RunCommand(36)
    $label = $app.CreateControl($name, 100, 1, '', '', 300, 100, 3000, 400)
    $label.Name = 'lblHeading'
    $label.Caption = 'Crate'
    Save-FixtureObject $app 2 $name 'CrateCard'

    $app.DoCmd.OpenForm('CrateCard', 1)
    $form = $app.Forms.Item('CrateCard')
    $form.HasModule = $true
    $form.Controls.Item('txtLabel').OnDblClick = '[Event Procedure]'
    $form.Module.InsertText("Private Sub txtLabel_DblClick(Cancel As Integer)`r`n    Me.txtLabel = UCase(Me.txtLabel)`r`nEnd Sub")
    $app.DoCmd.Close(2, 'CrateCard', 1)

    $textPath = Join-Path $folder 'form.txt'
    try {
        $app.SaveAsText(2, 'CrateCard', $textPath)
        $text = [IO.File]::ReadAllText($textPath)
        $macro = @('    Version =196611', '    ColumnsShown =0', '    Begin', '        Action ="Beep"', '    End')
        $text = Add-FixtureEvent $text 'Name ="cmdBeep"' (@('OnClick ="[Embedded Macro]"', 'OnClickEmMacro = Begin') + $macro + @('End'))
        $text = Add-FixtureEvent $text 'Name ="cmdBeepTwo"' (@('OnClickEmMacro = Begin') + $macro + @('    Begin', '        Action ="Beep"', '    End', 'End'))
        [IO.File]::WriteAllText($textPath, $text, [Text.Encoding]::Unicode)
        $app.DoCmd.DeleteObject(2, 'CrateCard')
        $app.LoadFromText(2, 'CrateCard', $textPath)
    } finally { [IO.File]::Delete($textPath) }
}

Invoke-FixtureAccess $database -Layout96Dpi -Build {
    param($app)
    $report = $app.CreateReport()
    $report.RecordSource = 'Crate'
    $report.Caption = 'Crates by kind'
    $name = $report.Name
    [void]$app.CreateGroupLevel($name, 'Kind', $true, $true)
    $control = $app.CreateReportControl($name, 100, 3, '', '', 300, 100, 3000, 300)
    $control.Name = 'lblColumn'
    $control.Caption = 'Label'
    $control = $app.CreateReportControl($name, 109, 5, '', 'Kind', 300, 100, 1500, 300)
    $control.Name = 'txtKind'
    $control = $app.CreateReportControl($name, 109, 0, '', 'Label', 300, 100, 3000, 300)
    $control.Name = 'txtLabel'
    $control = $app.CreateReportControl($name, 106, 0, '', 'Sealed', 3600, 100, 300, 300)
    $control.Name = 'chkSealed'
    $control = $app.CreateReportControl($name, 109, 6, '', '=Count(*)', 300, 100, 1500, 300)
    $control.Name = 'txtCount'
    $control = $app.CreateReportControl($name, 109, 4, '', '="Page " & [Page]', 300, 100, 1500, 300)
    $control.Name = 'txtPage'
    $app.DoCmd.RunCommand(37)
    $control = $app.CreateReportControl($name, 100, 1, '', '', 300, 100, 3000, 400)
    $control.Name = 'lblTitle'
    $control.Caption = 'Crates'
    Save-FixtureObject $app 3 $name 'CratesByKind'
}

Invoke-FixtureAccess $database -Layout96Dpi -Build {
    param($app)
    $app.DoCmd.OpenQuery('ParcelsPerCrate', 1)
    $app.DoCmd.Save(1, 'ParcelsPerCrate')
    $app.DoCmd.Close(1, 'ParcelsPerCrate', 1)
    $macro = @'
Version =196611
ColumnsShown =0
Begin
    Action ="Beep"
End
'@
    $module = @'
Option Compare Database
Option Explicit

Public Function Shout() As Boolean
    Shout = True
End Function
'@
    Import-FixtureText $app 4 'Ring' $macro ([Text.Encoding]::ASCII)
    Import-FixtureText $app 5 'Helpers' $module ([Text.Encoding]::ASCII)
}
