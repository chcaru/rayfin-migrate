#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
Assert-FixtureLayoutHost
$folder = New-FixtureFolder $Directory
$database = Join-Path $folder 'synthetic6.accdb'

Invoke-FixtureEngine $database $true {
    param($db)
    $db.Execute('CREATE TABLE Thing (ThingId AUTOINCREMENT CONSTRAINT pk_thing PRIMARY KEY, Label TEXT(20), Picture OLEOBJECT)')
}

function Add-FixtureControls($App, [string]$Owner, [int[]]$Codes, [bool]$Report) {
    $top = 100
    foreach ($code in $Codes) {
        $parent = if ($code -eq 130) { 'k129' } else { '' }
        if ($Report) {
            $control = $App.CreateReportControl($Owner, $code, 0, $parent, '', 300, $top, 1500, 300)
        } else {
            $control = $App.CreateControl($Owner, $code, 0, $parent, '', 300, $top, 1500, 300)
        }
        # Access gives the tab its own name and two pages.
        if ($code -eq 123) { continue }
        $control.Name = "k$code"
        $top += 400
    }
}

$usual = 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 118, 122, 123, 126

Invoke-FixtureAccess $database -Layout96Dpi -Build {
    param($app)
    $form = $app.CreateForm()
    $form.RecordSource = 'Thing'
    Add-FixtureControls $app $form.Name ($usual + @(129, 130)) $false
    Save-FixtureObject $app 2 $form.Name 'FormUsual'
}

Invoke-FixtureAccess $database -Layout96Dpi -Build {
    param($app)
    $form = $app.CreateForm()
    $form.RecordSource = 'Thing'
    Add-FixtureControls $app $form.Name @(114, 119, 128) $false
    Save-FixtureObject $app 2 $form.Name 'FormOther'
}

Invoke-FixtureAccess $database -Layout96Dpi -Build {
    param($app)
    $report = $app.CreateReport()
    $report.RecordSource = 'Thing'
    Add-FixtureControls $app $report.Name $usual $true
    Save-FixtureObject $app 3 $report.Name 'ReportUsual'
}

Invoke-FixtureAccess $database -Layout96Dpi -Build {
    param($app)
    $report = $app.CreateReport()
    $report.RecordSource = 'Thing'
    Add-FixtureControls $app $report.Name @(114, 119) $true
    Save-FixtureObject $app 3 $report.Name 'ReportOther'
}

Invoke-FixtureAccess $database -Layout96Dpi -Build {
    param($app)
    $form = $app.CreateForm()
    $form.RecordSource = 'Thing'
    $app.DoCmd.RunCommand(36)
    $app.DoCmd.RunCommand(182)
    foreach ($section in 0..4) {
        $control = $app.CreateControl($form.Name, 100, $section, '', '', 300, 100, 1500, 300)
        $control.Name = "s$section"
        $control.Caption = "Section $section"
    }
    Save-FixtureObject $app 2 $form.Name 'FormSections'
}
