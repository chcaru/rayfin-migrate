#requires -Version 5.1
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\export\export.ps1') -DeadlineTicks 0

foreach ($limit in $script:ExportLimits.Keys) {
    $maximum = [long]$script:ExportLimits[$limit]
    Assert-ExportLimit $maximum $limit
    try {
        Assert-ExportLimit ($maximum + 1) $limit
        throw "The exporter accepted a value over $limit."
    } catch {
        $data = $_.Exception.Data
        if ($data['AccessRefusalKind'] -cne 'collectionTooLarge' -or
            $data['AccessRefusalLimit'] -cne $limit) { throw }
    }
}
