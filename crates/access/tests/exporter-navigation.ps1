#requires -Version 5.1
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\export\export.ps1') -DeadlineTicks 0
. (Join-Path $PSScriptRoot '..\export\package.ps1')

$navpane = 'template/database/navpane.xml'
$utf16 = [Text.UnicodeEncoding]::new($false, $true, $true)
$old = 'f_ABCDEF0123456789ABCDEF0123456789_Synthetic'
$new = 'f_0000000000000000000000000000001a_Synthetic'
$row = '<MSysNavPaneObjectIDs><Name>{0}</Name><Type>{1}</Type><Id>{2}</Id></MSysNavPaneObjectIDs>'
$folder = Join-Path $PSScriptRoot ('..\..\..\target\test-navigation-' + [Guid]::NewGuid().ToString('N'))

function Write-TestPackage([string]$Path, $Parts) {
    $file = [IO.File]::Open($Path, 'CreateNew')
    try {
        $archive = [IO.Compression.ZipArchive]::new($file, 'Create', $true)
        try {
            foreach ($name in $Parts.Keys) {
                [byte[]]$bytes = $Parts[$name]
                $stream = $archive.CreateEntry($name).Open()
                try { $stream.Write($bytes, 0, $bytes.Length) }
                finally { $stream.Dispose() }
            }
        } finally { $archive.Dispose() }
    } finally { $file.Dispose() }
}

function Assert-Navigation([string]$Case, [string]$Source, [string]$Expected, $Other = @{}, [string]$Refusal) {
    $inputPath = Join-Path $folder "$Case-input.accdt"
    $outputPath = Join-Path $folder "$Case-output.accdt"
    $parts = @{
        'template/template.xml' = $script:Utf8.GetBytes('<Template/>')
        $navpane = $utf16.GetPreamble() + $utf16.GetBytes($Source)
    }
    foreach ($name in $Other.Keys) { $parts.Add($name, $Other[$name]) }
    Write-TestPackage $inputPath $parts
    $hash = (Get-FileIdentity $inputPath).sha256
    try {
        Rewrite-SavedPackage $inputPath $outputPath @{ savedAt = 0; printer = 0; dataSource = 0; connection = 0 }
        if ($Refusal) { throw 'A navigation rewrite that must refuse was accepted.' }
    } catch {
        if (-not $Refusal -or -not $_.Exception.Data['AccessRefusal'] -or
            $_.Exception.Message -cne $Refusal -or [IO.File]::Exists($outputPath)) { throw }
    }
    if ((Get-FileIdentity $inputPath).sha256 -cne $hash) { throw 'The input package changed.' }
    if ($Refusal) { return }

    $parts[$navpane] = $utf16.GetPreamble() + $utf16.GetBytes($Expected)
    $file = [IO.File]::OpenRead($outputPath)
    try {
        $archive = [IO.Compression.ZipArchive]::new($file, 'Read', $true)
        try {
            foreach ($name in $parts.Keys) {
                $expectedBytes = [byte[]]$parts[$name]
                $entry = $archive.GetEntry($name)
                if ($null -eq $entry -or (Get-Hex (Read-PackagePart $entry)) -cne (Get-Hex $expectedBytes)) {
                    throw 'The navigation rewrite changed unexpected bytes.'
                }
            }
        } finally { $archive.Dispose() }
    } finally { $file.Dispose() }
}

[void][IO.Directory]::CreateDirectory($folder)
try {
    $qualified = $row -f $old, 1, 26
    $selected = "<root>`r`n<dataroot>`r`n$qualified`r`n</dataroot>`r`n</root>"
    Assert-Navigation 'selected' $selected ($selected.Replace($old, $new)) @{
        'template/database/other.xml' = $script:Utf8.GetBytes("<root><dataroot>$($row -f 'f_0123456789abcdef0123456789abcdef_Other', 1, 26)</dataroot></root>")
    }

    $unchanged = @(
        $row -f 'Ordinary', 1, 27
        $row -f $old, 5, 28
        $row -f 'f_XBCDEF0123456789ABCDEF0123456789_Synthetic', 1, 29
    )
    $negative = "<root><other><dataroot>$qualified</dataroot></other><dataroot>$unchanged</dataroot></root>"
    Assert-Navigation 'unselected' $negative $negative

    $collision = '<root><dataroot>' + $qualified + ($row -f $new, 1, 27) + '</dataroot></root>'
    Assert-Navigation 'collision' $collision '' @{} 'A cleaned navigation name collides with another name.'

    $repeatedId = '<root><dataroot>' + $qualified + ($row -f 'Ordinary', 1, 26) + '</dataroot></root>'
    Assert-Navigation 'ambiguous' $repeatedId '' @{} 'A saved navigation part has ambiguous generated rows.'

    Assert-Navigation 'elsewhere' $selected '' @{
        'template/database/other.xml' = $utf16.GetPreamble() + $utf16.GetBytes("<other>&#102;$($old.Substring(1))</other>")
    } 'A generated navigation name occurs elsewhere in the package.'
} finally { [IO.Directory]::Delete($folder, $true) }
