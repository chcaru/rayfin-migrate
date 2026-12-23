#requires -Version 5.1
param(
    [Parameter(Mandatory)][string]$Bundle,
    [Parameter(Mandatory)][string]$Directory
)
. (Join-Path $PSScriptRoot 'common.ps1')

$oracle = Join-Path $Bundle 'oracle'
$package = Get-Item -LiteralPath (Join-Path $Bundle 'package.accdt')
$manifest = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $oracle 'oracle.json') | ConvertFrom-Json
if ($manifest.complete -ne $true -or $manifest.format -cne 'rayfin-migrate/access-oracle' -or
    $manifest.version -notin 1, 2 -or $manifest.package.bytes -ne $package.Length -or
    $manifest.package.sha256 -ne (Get-FileHash -LiteralPath $package.FullName).Hash) {
    throw 'Specify a complete synthetic export whose package matches its oracle.'
}

$folder = New-FixtureFolder $Directory
$parts = [Collections.Generic.List[object]]::new()
$names = [Collections.Generic.HashSet[string]]::new($script:OrdinalIgnoreCase)
$stream = [IO.File]::OpenRead($package.FullName)
try {
    $expected = Confirm-PackageDirectory $stream
    $archive = [IO.Compression.ZipArchive]::new($stream, 'Read', $true, $script:Utf8)
    try {
        if ($archive.Entries.Count -ne $expected) { throw 'Inconsistent package entry count.' }
        $total = 0L
        foreach ($entry in $archive.Entries) {
            $name = $entry.FullName
            if ($name -match '[:\\\x00-\x1f<>\"|?*]|(^|/)\.{1,2}(/|$)|^/|//|/$' -or
                $script:Utf8.GetByteCount($name) -gt $script:MaxPartNameBytes -or
                -not $names.Add($name)) {
                throw 'Invalid or repeated fixture part name.'
            }
            $size = if ($name -cmatch '/sampleData/[^/]+\.xml$') { $script:MaxRowsPartBytes }
                else { $script:MaxPartBytes }
            $total += $entry.Length
            if ($entry.Length -gt $size -or $total -gt $script:MaxPackageContentBytes) {
                throw 'Fixture part exceeds its byte limit.'
            }
            $part = [ordered]@{ name = $name; bytes = $entry.Length }
            $extension = [IO.Path]::GetExtension($name)
            if ($extension -in '.thmx', '.png', '.jpg', '.jpeg', '.gif', '.bmp', '.ico') {
                $part.binary = $true
                $parts.Add($part)
                continue
            }
            if ($extension -notin '.xml', '.rels', '.axl', '.xsd', '.txt' -and $name -cne '_rels/.rels') {
                throw 'Unsupported fixture part type.'
            }
            $reader = [IO.BinaryReader]::new($entry.Open())
            try {
                $bytes = $reader.ReadBytes([int]$entry.Length)
                if ($bytes.Length -ne $entry.Length -or $reader.BaseStream.ReadByte() -ne -1) {
                    throw 'Fixture part has the wrong length.'
                }
            } finally { $reader.Dispose() }
            $decoded = Open-PackageText $bytes
            if ($decoded.skip -eq 0 -and $decoded.encoding.WebName -eq 'utf-8' -and $bytes.Length -ge 4) {
                if ($bytes[0] -ne 0 -and $bytes[1] -eq 0 -and $bytes[3] -eq 0) {
                    $encoding = [Text.UnicodeEncoding]::new($false, $false, $true)
                    $decoded = @{ encoding = $encoding; skip = 0; text = $encoding.GetString($bytes) }
                } elseif ($bytes[0] -eq 0 -and $bytes[1] -ne 0 -and $bytes[2] -eq 0) {
                    $encoding = [Text.UnicodeEncoding]::new($true, $false, $true)
                    $decoded = @{ encoding = $encoding; skip = 0; text = $encoding.GetString($bytes) }
                }
            }
            $text = $decoded.text
            $lf = $text.Replace("`r`n", "`n")
            if ($lf.Contains("`r")) { throw 'Unexpected bare carriage return in a fixture part.' }
            $part.encoding = switch ($decoded.encoding.WebName) {
                'utf-8' { 'utf-8' }
                'utf-16' { 'utf-16le' }
                'utf-16BE' { 'utf-16be' }
                default { throw 'Unsupported fixture encoding.' }
            }
            $part.bom = $decoded.skip -ne 0
            $part.newline = if ($text.Contains("`r`n")) { 'crlf' }
                elseif ($text.Contains("`n")) { 'lf' } else { 'none' }
            if ($part.newline -eq 'crlf' -and $text.Replace("`r`n", '').Contains("`n")) {
                $lines = $text.Split([char]"`n")
                $part.lfLines = @(for ($i = 0; $i -lt $lines.Length - 1; $i++) {
                    if (-not $lines[$i].EndsWith("`r")) { $i + 1 }
                })
            }
            $target = Join-Path $folder ($name.Replace('/', '\'))
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target))
            [IO.File]::WriteAllText($target, $lf, $script:Utf8)
            $parts.Add($part)
        }
    } finally { $archive.Dispose() }
} finally { $stream.Dispose() }

$json = (ConvertTo-Json -InputObject @($parts.ToArray()) -Depth 3).Replace("`r`n", "`n")
[IO.File]::WriteAllText((Join-Path $folder 'parts.json'), $json + "`n", $script:Utf8)
Copy-Item -LiteralPath $oracle -Destination (Join-Path $folder 'oracle') -Recurse
