#requires -Version 5.1
param(
    [Parameter(Mandatory)][string]$Database,
    [Parameter(Mandatory)][string]$Directory,
    [scriptblock]$RunExport = {
        param($Exporter, $Source, $Output)
        & $Exporter -Database $Source -Out $Output
    }
)
$ErrorActionPreference = 'Stop'
$exporter = Join-Path $PSScriptRoot '..\export.ps1'
$source = (Get-Item -LiteralPath $Database).FullName
$sourceHash = (Get-FileHash -LiteralPath $source).Hash
$root = (New-Item -ItemType Directory -Path $Directory).FullName
$first = Join-Path $root 'first'
$second = Join-Path $root 'second'
foreach ($output in $first, $second) {
    & $RunExport $exporter $source $output
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath (Join-Path $output 'oracle\oracle.json'))) {
        throw 'A repeated export did not publish a bundle.'
    }
    if (Test-Path -LiteralPath (Join-Path $output '.work')) { throw 'A repeated export left .work.' }
}
if ((Get-FileHash -LiteralPath $source).Hash -ne $sourceHash) { throw 'The input database changed.' }
$files = @(Get-ChildItem -LiteralPath $first -File -Recurse)
if ($files.Count -ne @(Get-ChildItem -LiteralPath $second -File -Recurse).Count) {
    throw 'The repeated bundles have different file counts.'
}
$bytes = 0L
foreach ($file in $files) {
    $relative = $file.FullName.Substring($first.Length + 1)
    $other = Get-Item -LiteralPath (Join-Path $second $relative)
    if ($file.Length -ne $other.Length -or
        (Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath $other.FullName).Hash) {
        throw "Repeated synthetic exports differ in $relative."
    }
    $bytes += $file.Length
}
"Repeat export: $($files.Count) identical files / $bytes bytes."
