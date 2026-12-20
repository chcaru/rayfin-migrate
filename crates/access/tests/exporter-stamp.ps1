#requires -Version 5.1
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\export\export.ps1') -DeadlineTicks 0
. (Join-Path $PSScriptRoot '..\export\package.ps1')

function Assert-Stamp([string]$Path, [bool]$Rows, [string]$InputText, [string]$Expected, [int]$Count) {
    $bytes = $script:Utf8.GetBytes($InputText)
    $entry = [pscustomobject]@{ FullName = $Path; Length = $bytes.Length; Bytes = $bytes }
    $entry | Add-Member -MemberType ScriptMethod -Name Open -Value { [IO.MemoryStream]::new($this.Bytes, $false) }
    $destination = [IO.MemoryStream]::new()
    $counts = @{ savedAt = 0 }
    try {
        Copy-PackagePart $entry $destination 2048 $Rows $counts
        if ($script:Utf8.GetString($destination.ToArray()) -cne $Expected -or $counts.savedAt -ne $Count) {
            throw 'Unexpected save timestamp rewrite.'
        }
    } finally { $destination.Dispose() }
}

$rows = 'template/database/sampleData/table1.xml'
$navpane = 'template/database/navpane.xml'
$root = '<dataroot generated="replace" />'
$sample = "<root>`r`n<!-- <dataroot generated='keep'/> -->`r`n<dataroot`r`n  generated = 'replace' />`r`n</root>"
$fixed = '2000-01-01T00:00:00'
Assert-Stamp $rows $true $sample ($sample.Replace('replace', $fixed)) 1
Assert-Stamp $rows $true $root ($root.Replace('replace', $fixed)) 1
Assert-Stamp $navpane $false $sample ($sample.Replace('replace', $fixed)) 1
Assert-Stamp 'template/database/other.xml' $false $sample $sample 0

function Assert-UnexpectedStamp([string]$InputText) {
    try {
        Assert-Stamp $rows $true $InputText $InputText 0
        throw 'An unexpected save timestamp was accepted.'
    } catch {
        if ($_.Exception.Data['AccessRefusalKind'] -cne 'unexpectedStamp') { throw }
    }
}

Assert-UnexpectedStamp '<root><group><dataroot generated="keep"/></group></root>'
Assert-UnexpectedStamp '<group><dataroot generated="keep"/></group>'
Assert-UnexpectedStamp '<x:dataroot xmlns:x="urn:invented" generated="keep"/>'
Assert-UnexpectedStamp '<root><record generated="keep"/></root>'
Assert-UnexpectedStamp '<dataroot xmlns:x="urn:invented" x:generated="keep"/>'
Assert-UnexpectedStamp '<root><dataroot generated="first"/><dataroot generated="second"/></root>'
