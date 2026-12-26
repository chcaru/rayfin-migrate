#requires -Version 5.1
Add-Type -AssemblyName System.IO.Compression

$script:MaxPackageBytes = 402653184L
$script:MaxDirectoryBytes = 2621440L
$script:MaxPackageContentBytes = 2147483648L
$script:MaxPartBytes = 33554432
$script:MaxRowsPartBytes = 67108864
$script:MaxXmlNodes = 2000000
$script:MaxXmlDepth = 128
$script:MaxPartNameBytes = 4096
$script:RegexTimeout = [TimeSpan]::FromSeconds(5)
$script:NavigationPart = 'template/database/navpane.xml'
$script:NavigationNamePrefix = 'f_[0-9A-Fa-f]{32}_'

function Confirm-PackageDirectory([IO.Stream]$Stream) {
    if ($Stream.Length -lt 22 -or $Stream.Length -gt $script:MaxPackageBytes) {
        Stop-Export 'The saved package exceeds its byte limit or is truncated.'
    }
    $Stream.Position = $Stream.Length - 22
    $end = [IO.BinaryReader]::new($Stream, $script:Utf8, $true)
    try {
        if ($end.ReadUInt32() -ne 0x06054b50 -or $end.ReadUInt16() -ne 0 -or $end.ReadUInt16() -ne 0) {
            Stop-Export 'The saved package does not have a supported ZIP directory.'
        }
        $diskEntries = $end.ReadUInt16()
        $entries = $end.ReadUInt16()
        $bytes = [long]$end.ReadUInt32()
        $position = [long]$end.ReadUInt32()
        if ($entries -ne $diskEntries -or $entries -eq 65535 -or $bytes -gt $script:MaxDirectoryBytes -or
            $position + $bytes + 22 -ne $Stream.Length -or $end.ReadUInt16() -ne 0) {
            Stop-Export 'The saved package does not have a supported ZIP directory.'
        }
        $entries
    } finally { $end.Dispose(); $Stream.Position = 0 }
}

function Open-PackageText([byte[]]$Bytes) {
    $encoding = $script:Utf8
    $skip = 0
    if ($Bytes.Length -ge 2 -and $Bytes[0] -eq 255 -and $Bytes[1] -eq 254) {
        $encoding = [Text.UnicodeEncoding]::new($false, $true, $true)
        $skip = 2
    } elseif ($Bytes.Length -ge 2 -and $Bytes[0] -eq 254 -and $Bytes[1] -eq 255) {
        $encoding = [Text.UnicodeEncoding]::new($true, $true, $true)
        $skip = 2
    } elseif ($Bytes.Length -ge 3 -and $Bytes[0] -eq 239 -and $Bytes[1] -eq 187 -and $Bytes[2] -eq 191) {
        $skip = 3
    } elseif ($Bytes.Length -ge 4 -and $Bytes[0] -eq 60 -and $Bytes[1] -eq 0 -and $Bytes[3] -eq 0) {
        $encoding = [Text.UnicodeEncoding]::new($false, $false, $true)
    } elseif ($Bytes.Length -ge 4 -and $Bytes[0] -eq 0 -and $Bytes[1] -eq 60 -and $Bytes[2] -eq 0) {
        $encoding = [Text.UnicodeEncoding]::new($true, $false, $true)
    }
    @{ text = $encoding.GetString($Bytes, $skip, $Bytes.Length - $skip); encoding = $encoding; skip = $skip }
}

function Format-RedactedSource([string]$Value) {
    'kind:{0};digest:{1}' -f (Get-ConnectionKind $Value), (Get-ConnectionDigest $Value)
}

function Repair-SaveTimestamp([string]$Text, [int]$Line, [int]$Column) {
    # XmlReader locates the actual attribute, not lookalike text in a comment or a value.
    $lineEnds = [char[]]"`r`n"
    $start = 0
    for ($n = 1; $n -lt $Line; $n++) {
        Assert-ExportTime
        $end = $Text.IndexOfAny($lineEnds, $start)
        if ($end -lt 0) { Stop-Export 'A saved package XML part has an unsupported save timestamp.' }
        $start = $end + 1
        if ($Text[$end] -eq "`r" -and $start -lt $Text.Length -and $Text[$start] -eq "`n") { $start++ }
    }
    $offset = $start + $Column - 1
    $stamp = [regex]::new('\Ggenerated[ \t\r\n]*=[ \t\r\n]*(?:"(?<value>[^"]*)"|''(?<value>[^'']*)'')',
        'CultureInvariant', $script:RegexTimeout)
    if ($offset -lt 0 -or $offset -ge $Text.Length) {
        Stop-Export 'A saved package XML part has an unsupported save timestamp.'
    }
    $match = $stamp.Match($Text, $offset)
    if (-not $match.Success) { Stop-Export 'A saved package XML part has an unsupported save timestamp.' }
    $value = $match.Groups['value']
    $Text.Substring(0, $value.Index) + '2000-01-01T00:00:00' + $Text.Substring($value.Index + $value.Length)
}

function Open-PackageXml([string]$Text, [int]$Limit) {
    $settings = [Xml.XmlReaderSettings]::new()
    $settings.DtdProcessing = [Xml.DtdProcessing]::Prohibit
    $settings.XmlResolver = $null
    $settings.MaxCharactersInDocument = $Limit
    [Xml.XmlReader]::Create([IO.StringReader]::new($Text), $settings)
}

function Repair-PackageXml([string]$Text, [int]$Limit, [bool]$Stamp, [bool]$Link, $Counts) {
    $reader = Open-PackageXml $Text $Limit
    $source = $null
    $wrapped = $false
    $seenGenerated = $false
    $line = 0
    $column = 0
    try {
        $nodes = 0
        while ($reader.Read()) {
            if ((++$nodes) -gt $script:MaxXmlNodes -or $reader.Depth -gt $script:MaxXmlDepth) {
                Stop-Export 'A saved package XML part exceeds its structural limit.'
            }
            if ($reader.NodeType -ne [Xml.XmlNodeType]::Element) { continue }
            if ($Stamp) {
                if ($reader.Depth -eq 0) { $wrapped = $reader.Name -ceq 'root' }
                $canRewrite = ($reader.Name -ceq 'dataroot') -and
                    ($reader.Depth -eq 0 -or ($wrapped -and $reader.Depth -eq 1))
                while ($reader.MoveToNextAttribute()) {
                    if ($reader.LocalName -cne 'generated' -or
                        $reader.NamespaceURI -ceq 'http://www.w3.org/2000/xmlns/') { continue }
                    if (-not $canRewrite -or $reader.Name -cne 'generated') {
                        Stop-Export 'A selected package XML part has an unexpected save timestamp.' 'unexpectedStamp'
                    }
                    if ($seenGenerated) {
                        Stop-Export 'A saved package XML part repeats its save timestamp.' 'unexpectedStamp'
                    }
                    $seenGenerated = $true
                    $location = [Xml.IXmlLineInfo]$reader
                    $line = $location.LineNumber
                    $column = $location.LinePosition
                    if ($line -le 0 -or $column -le 0) {
                        Stop-Export 'A saved package XML part has an unsupported save timestamp.'
                    }
                }
                [void]$reader.MoveToElement()
            }
            if ($reader.LocalName -eq 'Relationship' -and $reader.GetAttribute('TargetMode') -ieq 'External') {
                Stop-Export 'A saved package relationship points outside the package.'
            }
            if ($Link -and $reader.LocalName -eq 'DataSourceName') {
                if ($null -ne $source) { Stop-Export 'A linked table has an unsupported source description.' }
                $subtree = $reader.ReadSubtree()
                try { [void]$subtree.Read(); $source = $subtree.ReadElementContentAsString() }
                finally { $subtree.Dispose() }
            }
        }
    } finally { $reader.Dispose() }
    if ($line -ne 0) {
        $Text = Repair-SaveTimestamp $Text $line $column
        $Counts.savedAt++
    }
    if ($Link) {
        $field = [regex]::new('(<DataSourceName>)[^<]*(</DataSourceName>)', 'CultureInvariant', $script:RegexTimeout)
        if ($null -eq $source -or $field.Matches($Text).Count -ne 1) {
            Stop-Export 'A linked table has an unsupported source description.'
        }
        $Text = $field.Replace($Text, ('${1}' + (Format-RedactedSource $source) + '${2}'))
        $Counts.dataSource++
    }
    $Text
}

function Repair-QueryText([string]$Text, $Counts) {
    $start = '(?im)^(?<key>[ \t]*db\w+[ \t]+"(?<name>Connect|SQL)"[ \t]*=[ \t]*)'
    $quoted = '"(?:[^"\\\r\n]|\\[^\r\n])*"'
    $options = [Text.RegularExpressions.RegexOptions]::CultureInvariant
    $property = [regex]::new($start + "(?<value>$quoted(?:\r?\n[ \t]+$quoted)*)[ \t]*(?=\r?$)",
        $options, $script:RegexTimeout)
    $markers = [regex]::new($start, $options, $script:RegexTimeout)
    $fields = $property.Matches($Text)
    if ($fields.Count -ne $markers.Matches($Text).Count) {
        Stop-Export 'A saved query has an unsupported source property.'
    }
    $literal = [regex]::new($quoted, $options, $script:RegexTimeout)
    $escape = [regex]::new('\\(?<octal>[0-7]{3}|(?<literal>.))', $options, $script:RegexTimeout)
    $property.Replace($Text, {
        param($field)
        $value = [Text.StringBuilder]::new()
        foreach ($fragment in $literal.Matches($field.Groups['value'].Value)) {
            $decoded = $escape.Replace($fragment.Value.Substring(1, $fragment.Length - 2), {
                param($code)
                if ($code.Groups['literal'].Success) { return $code.Groups['literal'].Value }
                [string][char][Convert]::ToInt32($code.Groups['octal'].Value, 8)
            })
            [void]$value.Append($decoded)
        }
        if ($field.Groups['name'].Value -ieq 'Connect') {
            if ($value.Length -eq 0) { return $field.Value }
            $redacted = Format-RedactedSource $value.ToString()
            $Counts.connection++
        } else {
            $plan = Protect-Statement $value.ToString()
            if ($plan.replacements -eq 0) { return $field.Value }
            $redacted = $plan.sql
            $Counts.connection += $plan.replacements
        }
        $escaped = $redacted.Replace('\', '\\').Replace('"', '\"').Replace("`r", '\015').Replace("`n", '\012')
        $field.Groups['key'].Value + '"' + $escaped + '"'
    })
}

function Repair-PrinterText([string]$Text, $Counts) {
    $start = '(?m)^(?<indent>[ \t]*)(?:PrtMip|PrtDevModeW?|PrtDevNamesW?) = Begin[ \t]*\r?$'
    $blocks = [regex]::new($start + '\n(?<payload>(?:[ \t]*0x[0-9A-Fa-f]+[ \t]*,?[ \t]*\r?\n)+)\k<indent>End[ \t]*(?=\r?$)',
        'CultureInvariant', $script:RegexTimeout)
    if ($blocks.Matches($Text).Count -ne [regex]::new($start, 'CultureInvariant', $script:RegexTimeout).Matches($Text).Count) {
        Stop-Export 'A saved printer block has an unsupported form.'
    }
    $hex = [regex]::new('(?<=0x)[0-9A-Fa-f]+', 'CultureInvariant', $script:RegexTimeout)
    $blocks.Replace($Text, {
        param($block)
        $payload = $block.Groups['payload']
        $offset = $payload.Index - $block.Index
        $Counts.printer++
        $zeroed = $hex.Replace($payload.Value, { param($digits) '0' * $digits.Length })
        $block.Value.Substring(0, $offset) + $zeroed +
            $block.Value.Substring($offset + $payload.Length)
    })
}

function Read-PackagePart($Entry) {
    $inputStream = $Entry.Open()
    try {
        $bytes = [byte[]]::new([int]$Entry.Length)
        $offset = 0
        while ($offset -lt $bytes.Length) {
            Assert-ExportTime
            $got = $inputStream.Read($bytes, $offset, [Math]::Min($bytes.Length - $offset, 65536))
            if ($got -eq 0) { Stop-Export 'A saved package part is truncated.' }
            $offset += $got
        }
        if ($inputStream.ReadByte() -ne -1) { Stop-Export 'A saved package part has the wrong length.' }
    } finally { $inputStream.Dispose() }
    return ,$bytes
}

function Read-GeneratedNavigationRows([string]$Text, [int]$Limit) {
    $reader = Open-PackageXml $Text $Limit
    $prefix = [regex]::new('\A' + $script:NavigationNamePrefix, 'CultureInvariant', $script:RegexTimeout)
    $ids = [Collections.Generic.HashSet[long]]::new()
    $repeatedIds = [Collections.Generic.HashSet[long]]::new()
    $changes = [Collections.Generic.List[object]]::new()
    $ambiguous = 'A saved navigation part has ambiguous generated rows.'
    $root = $false
    $data = $false
    $dataRoots = 0
    $row = $null
    $field = $null
    $nodes = 0
    try {
        while ($reader.Read()) {
            if ((++$nodes) -gt $script:MaxXmlNodes -or $reader.Depth -gt $script:MaxXmlDepth) {
                Stop-Export 'A saved package XML part exceeds its structural limit.'
            }
            if (($nodes -band 1023) -eq 0) { Assert-ExportTime }
            $depth = $reader.Depth
            if ($reader.NodeType -eq [Xml.XmlNodeType]::Element) {
                if ($depth -eq 0) {
                    $root = $reader.Name -ceq 'root' -and -not $reader.NamespaceURI
                } elseif ($depth -eq 1) {
                    $data = $root -and $reader.Name -ceq 'dataroot' -and -not $reader.NamespaceURI
                    if ($data) { $dataRoots++ }
                } elseif ($depth -eq 2 -and $data -and $reader.Name -ceq 'MSysNavPaneObjectIDs' -and
                    -not $reader.NamespaceURI -and -not $reader.IsEmptyElement) {
                    $row = [Collections.Generic.List[object]]::new()
                } elseif ($depth -eq 3 -and $null -ne $row -and -not $reader.NamespaceURI -and
                    $reader.Name -cin 'Name', 'Type', 'Id') {
                    $value = @{ key = $reader.Name; text = [Text.StringBuilder]::new(); line = 0; column = 0; nested = $false }
                    $row.Add($value)
                    if (-not $reader.IsEmptyElement) { $field = $value }
                } elseif ($null -ne $field) {
                    $field.nested = $true
                }
            } elseif ($reader.NodeType -eq [Xml.XmlNodeType]::EndElement) {
                if ($depth -eq 3) { $field = $null }
                if ($depth -ne 2 -or $null -eq $row) { continue }
                $id = 0L
                $table = $false
                $name = $null
                $nested = $false
                foreach ($value in $row) {
                    $textValue = $value.text.ToString()
                    $nested = $nested -or $value.nested
                    if ($value.key -ceq 'Name') {
                        if ($prefix.IsMatch($textValue)) {
                            $name = @{ text = $textValue; line = $value.line; column = $value.column }
                        }
                    } else {
                        $number = 0L
                        if (-not [long]::TryParse($textValue, 'AllowLeadingSign', $script:Invariant, [ref]$number)) { continue }
                        if ($value.key -ceq 'Type') {
                            $table = $table -or $number -eq 1L
                        } elseif ($number -gt 0L) {
                            $id = $number
                            if (-not $ids.Add($id)) { [void]$repeatedIds.Add($id) }
                        }
                    }
                }
                if ($table -and $null -ne $name) {
                    if ($row.Count -ne 3 -or $nested -or $id -eq 0L -or $name.line -le 0 -or $name.column -le 0) {
                        Stop-Export $ambiguous
                    }
                    $name.id = $id
                    $changes.Add($name)
                }
                $row = $null
            } elseif ($depth -eq 4 -and $null -ne $field -and $reader.NodeType -in
                [Xml.XmlNodeType]::Text, [Xml.XmlNodeType]::CDATA, [Xml.XmlNodeType]::Whitespace, [Xml.XmlNodeType]::SignificantWhitespace) {
                if ($field.line -eq 0) {
                    $location = [Xml.IXmlLineInfo]$reader
                    $field.line = $location.LineNumber
                    $field.column = $location.LinePosition
                }
                [void]$field.text.Append($reader.Value)
            }
        }
    } finally { $reader.Dispose() }
    foreach ($change in $changes) {
        if ($dataRoots -ne 1 -or $repeatedIds.Contains($change.id)) { Stop-Export $ambiguous }
        $change
    }
}

function Add-NavigationAlias($Aliases, [string]$Name) {
    $prefix = $Name.Substring(0, 35)
    if (-not $Aliases.ContainsKey($prefix)) {
        $Aliases.Add($prefix, [Collections.Generic.HashSet[string]]::new($script:OrdinalIgnoreCase))
    }
    if (-not $Aliases[$prefix].Add($Name)) { Stop-Export 'A cleaned navigation name collides with another name.' }
}

function Confirm-NavigationReferences([string]$Text, $Aliases, [regex]$Prefix) {
    for ($match = $Prefix.Match($Text); $match.Success; $match = $Prefix.Match($Text, $match.Index + 2)) {
        Assert-ExportTime
        if ($Aliases.ContainsKey($match.Value)) {
            foreach ($name in $Aliases[$match.Value]) {
                if ($Text.Length - $match.Index -ge $name.Length -and
                    [string]::Compare($Text, $match.Index, $name, 0, $name.Length, [StringComparison]::OrdinalIgnoreCase) -eq 0) {
                    Stop-Export 'A generated navigation name occurs elsewhere in the package.'
                }
            }
        }
    }
}

function Repair-NavigationNames([string]$Text, [int]$Limit, $Entries) {
    $changes = @(Read-GeneratedNavigationRows $Text $Limit)
    if ($changes.Count -eq 0) { return $null }

    # Access writes a new generated name on each export.
    $aliases = [Collections.Generic.Dictionary[string, object]]::new($script:OrdinalIgnoreCase)
    $clean = [Text.StringBuilder]::new($Text.Length)
    $masked = [Text.StringBuilder]::new($Text.Length)
    $lineEnds = [char[]]"`r`n"
    $line = 1
    $lineStart = 0
    $cursor = 0
    foreach ($change in $changes) {
        Assert-ExportTime
        while ($line -lt $change.line) {
            $end = $Text.IndexOfAny($lineEnds, $lineStart)
            if ($end -lt 0) { Stop-Export 'A generated navigation name has no source position.' }
            $lineStart = $end + 1
            if ($Text[$end] -eq "`r" -and $lineStart -lt $Text.Length -and $Text[$lineStart] -eq "`n") { $lineStart++ }
            $line++
        }
        $start = $lineStart + $change.column - 1
        $name = $change.text
        if ($start -lt $cursor -or $Text.Length - $start -lt 35 -or
            [string]::CompareOrdinal($Text, $start, $name, 0, 35) -ne 0) {
            Stop-Export 'A generated navigation name has no literal source prefix.'
        }
        $digits = $change.id.ToString('x32', $script:Invariant)
        $new = 'f_' + $digits + $name.Substring(34)
        Add-NavigationAlias $aliases $name
        if (-not $script:OrdinalIgnoreCase.Equals($name, $new)) { Add-NavigationAlias $aliases $new }
        $start += 2
        [void]$clean.Append($Text, $cursor, $start - $cursor).Append($digits)
        [void]$masked.Append($Text, $cursor, $start - $cursor).Append('g' * 32)
        $cursor = $start + 32
    }
    [void]$clean.Append($Text, $cursor, $Text.Length - $cursor)
    [void]$masked.Append($Text, $cursor, $Text.Length - $cursor)

    $prefix = [regex]::new($script:NavigationNamePrefix, 'CultureInvariant, IgnoreCase', $script:RegexTimeout)
    $remainder = $masked.ToString()
    Confirm-NavigationReferences $remainder $aliases $prefix
    Confirm-NavigationReferences ([Net.WebUtility]::HtmlDecode($remainder)) $aliases $prefix
    foreach ($entry in $Entries) {
        Assert-ExportTime
        $name = $entry.FullName
        Confirm-NavigationReferences $name $aliases $prefix
        if ($name -ceq $script:NavigationPart -or $entry.Length -eq 0) { continue }
        if ($name.EndsWith('/')) { Stop-Export 'A saved package directory has content.' }
        $bytes = Read-PackagePart $entry
        $kind = [IO.Path]::GetExtension($name)
        if ($kind -in '.xml', '.rels', '.axl', '.xsd' -or $name -ceq '_rels/.rels') {
            $textPart = (Open-PackageText $bytes).text
            Confirm-NavigationReferences $textPart $aliases $prefix
            if ($textPart.Contains('&')) {
                Confirm-NavigationReferences ([Net.WebUtility]::HtmlDecode($textPart)) $aliases $prefix
            }
        } else {
            Confirm-NavigationReferences ([Text.Encoding]::UTF8.GetString($bytes)) $aliases $prefix
            foreach ($encoding in [Text.Encoding]::Unicode, [Text.Encoding]::BigEndianUnicode) {
                foreach ($offset in 0, 1) {
                    Confirm-NavigationReferences ($encoding.GetString($bytes, $offset, $bytes.Length - $offset)) $aliases $prefix
                }
            }
        }
    }
    $clean.ToString()
}

function Copy-PackagePart($Entry, $Destination, [int]$Limit, [bool]$Rows, $Counts, [string]$Navigation) {
    $bytes = Read-PackagePart $Entry
    $name = $Entry.FullName
    $kind = [IO.Path]::GetExtension($name)
    if ($kind -in '.xml', '.rels', '.axl', '.xsd', '.txt') {
        $decoded = Open-PackageText $bytes
        $text = $decoded.text
        if ($kind -ne '.txt') {
            if ($name -ceq $script:NavigationPart -and $Navigation) { $text = $Navigation }
            $stamp = $Rows -or $name -ceq $script:NavigationPart
            $text = Repair-PackageXml $text $Limit $stamp ($name -cmatch '^template/database/objects/link[^/]+\.axl$') $Counts
        } elseif ($name -cmatch '^template/database/objects/query[^/]+\.txt$') {
            $text = Repair-QueryText $text $Counts
        } elseif ($name -cmatch '^template/database/objects/(?:form|report)[^/]+\.txt$') {
            $text = Repair-PrinterText $text $Counts
        }
        if ($text -cne $decoded.text) {
            if ($decoded.encoding.GetByteCount($text) + $decoded.skip -gt $Limit) {
                Stop-Export 'A cleaned package part exceeds the byte limit.'
            }
            if ($decoded.skip -ne 0) { $Destination.Write($bytes, 0, $decoded.skip) }
            $bytes = $decoded.encoding.GetBytes($text)
        }
    }
    $Destination.Write($bytes, 0, $bytes.Length)
}

function Rewrite-SavedPackage([string]$Source, [string]$Path, $Counts) {
    $inputFile = [IO.File]::OpenRead($Source)
    try {
        $expected = Confirm-PackageDirectory $inputFile
        $inputZip = [IO.Compression.ZipArchive]::new($inputFile, 'Read', $true, $script:Utf8)
        try {
            if ($inputZip.Entries.Count -ne $expected) { Stop-Export 'The saved ZIP directory count did not match.' }
            $parts = [Collections.Generic.SortedDictionary[string, object]]::new($script:Ordinal)
            $total = 0L
            foreach ($entry in $inputZip.Entries) {
                $name = $entry.FullName
                if ($name -match '[:\\\x00-\x1f]|(^|/)\.{1,2}(/|$)|^/|//' -or
                    $script:Utf8.GetByteCount($name) -gt $script:MaxPartNameBytes) {
                    Stop-Export 'The saved package has an invalid entry name.'
                }
                if ($name.EndsWith('/')) { continue }
                $rows = $name -cmatch '/sampleData/[^/]+\.xml$'
                $limit = if ($rows) { $script:MaxRowsPartBytes } else { $script:MaxPartBytes }
                $total += $entry.Length
                if ($entry.Length -gt $limit -or $total -gt $script:MaxPackageContentBytes) {
                    Stop-Export 'The saved package exceeds its expanded byte limit.'
                }
                if ($parts.ContainsKey($name)) { Stop-Export 'The saved package repeats an entry.' }
                $parts.Add($name, @{ entry = $entry; rows = $rows; limit = $limit })
            }
            if (-not $parts.ContainsKey('template/template.xml')) { Stop-Export 'The saved package has no template part.' }
            $navigation = $null
            if ($parts.ContainsKey($script:NavigationPart)) {
                $part = $parts[$script:NavigationPart]
                $text = (Open-PackageText (Read-PackagePart $part.entry)).text
                $navigation = Repair-NavigationNames $text $part.limit $inputZip.Entries
            }
            $names = [string[]]::new($parts.Count)
            $parts.Keys.CopyTo($names, 0)
            # For supplementary characters, UTF-16 order is not UTF-8 byte order.
            $keys = [string[]]::new($names.Length)
            for ($i = 0; $i -lt $names.Length; $i++) { $keys[$i] = Get-Hex ($script:Utf8.GetBytes($names[$i])) }
            [Array]::Sort($keys, $names, [Collections.IComparer]$script:Ordinal)
            $file = [IO.File]::Open($Path, 'CreateNew', 'Write', 'None')
            try {
                $zip = [IO.Compression.ZipArchive]::new($file, 'Create', $true, $script:Utf8)
                try {
                    foreach ($name in $names) {
                        Assert-ExportTime
                        $part = $parts[$name]
                        $target = $zip.CreateEntry($name, [IO.Compression.CompressionLevel]::Optimal)
                        $target.LastWriteTime = [DateTimeOffset]::new(2000, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
                        $stream = $target.Open()
                        try { Copy-PackagePart $part.entry $stream $part.limit $part.rows $Counts $navigation }
                        finally { $stream.Dispose() }
                        if ($file.Length -gt $script:MaxPackageBytes) { Stop-Export 'The cleaned package exceeds its byte limit.' }
                    }
                } finally { $zip.Dispose() }
                if ($file.Length -gt $script:MaxPackageBytes) { Stop-Export 'The cleaned package exceeds its byte limit.' }
            } finally { $file.Dispose() }
        } finally { $inputZip.Dispose() }
    } finally { $inputFile.Dispose() }
}

function Get-WatchState([string]$Path) {
    if ([IO.File]::Exists($Path) -and [IO.FileInfo]::new($Path).Length -le 8) {
        try {
            $value = [IO.File]::ReadAllText($Path)
            if ($value -in 'armed', 'fired', 'ended', 'failed') { $value }
        } catch [IO.IOException] { }
    }
}

function Close-StartupObjects($Application, [string]$Collection, [int]$Kind) {
    $objects = $Application.$Collection
    $count = 0L
    while ($objects.Count -gt 0) {
        Assert-ExportLimit ($count + 1) 'MaxDocuments'
        $Application.DoCmd.Close($Kind, $objects.Item(0).Name, 2)
        $count++
    }
    $count
}

function Read-AccessHidden($Application, $State) {
    $complete = $true
    foreach ($table in $State.manifest.tables) {
        try { $table.hidden = [bool]$Application.GetHiddenAttribute(0, $table.name) }
        catch { $complete = $false }
    }
    foreach ($query in $State.manifest.queries) {
        try { $query.hidden = [bool]$Application.GetHiddenAttribute(1, $query.name) }
        catch { $complete = $false }
    }
    if ($complete) {
        $State.findings.RemoveAll([Predicate[object]]{ param($finding) $finding.kind -eq 'hiddenNotRead' }) | Out-Null
    }
}

function Test-StartupProperty($Database, [string]$Name) {
    try {
        [void]$Database.Properties.Item($Name)
        $true
    } catch {
        if ((Get-ReadFailure $_).error -ne 3270) { throw }
        $false
    }
}

function Remove-AccessStartupProperties([string]$Path) {
    $names = 'AppIcon', 'CustomRibbonID', 'StartupForm', 'StartupMenuBar', 'StartupShortcutMenuBar'
    $removed = [Collections.Generic.List[string]]::new()
    $engine = New-Object -ComObject $EngineProgId
    try {
        $db = $engine.OpenDatabase($Path, $false, $false)
        try {
            foreach ($name in $names) {
                if (Test-StartupProperty $db $name) {
                    $db.Properties.Delete($name)
                    $removed.Add($name)
                }
            }
        } finally { $db.Close() }
        $db = $engine.OpenDatabase($Path, $false, $true)
        try {
            foreach ($name in $names) {
                if (Test-StartupProperty $db $name) {
                    Stop-Export 'A startup property remained on the private copy after removal, so Access was not started.'
                }
            }
        } finally { $db.Close() }
    } finally { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($engine) }
    $removed
}

function Read-FormsRegional($App) {
    $keys = [ordered]@{
        localeName = 'LocaleName'; decimal = 'sDecimal'; groupingSymbol = 'sThousand'; grouping = 'sGrouping'
        digits = 'iDigits'; leadingZero = 'iLZero'; negativeNumber = 'iNegNumber'; negativeSign = 'sNegativeSign'
        currencySymbol = 'sCurrency'; currencyPositive = 'iCurrency'; currencyNegative = 'iNegCurr'; currencyDigits = 'iCurrDigits'
        currencyDecimal = 'sMonDecimalSep'; currencyGroupingSymbol = 'sMonThousandSep'; currencyGrouping = 'sMonGrouping'
        dateSeparator = 'sDate'; shortDate = 'sShortDate'; longDate = 'sLongDate'; timeSeparator = 'sTime'
        longTime = 'sTimeFormat'; shortTime = 'sShortTime'; am = 's1159'; pm = 's2359'
    }
    $settings = [ordered]@{}
    foreach ($key in $keys.Keys) {
        $settings[$key] = Get-ItemPropertyValue -LiteralPath 'HKCU:\Control Panel\International' -Name $keys[$key] -ErrorAction Stop
    }
    foreach ($key in 'digits', 'negativeNumber', 'currencyPositive', 'currencyNegative', 'currencyDigits') { $settings[$key] = [int]$settings[$key] }
    $settings.leadingZero = $settings.leadingZero -ceq '1'
    $patterns = [ordered]@{ months = 'mmmm'; monthsShort = 'mmm'; days = 'dddd'; daysShort = 'ddd' }
    foreach ($key in $patterns.Keys) {
        $last = if ($key.StartsWith('months')) { 12 } else { 7 }
        $settings[$key] = @(for ($i = 1; $i -le $last; $i++) {
            $date = if ($last -eq 12) { "2000, $i, 1" } else { "2000, 1, 1 + $i" }
            [string]$App.Eval(('Format(DateSerial({0}), "{1}")' -f $date, $patterns[$key]))
        })
    }
    $settings
}

function Save-AccessPackage($State, [string]$Package) {
    $copy = Join-Path $State.work 'access.accdb'
    [void](Copy-EngineDatabase $State.database $copy)
    $properties = @(Remove-AccessStartupProperties $copy)
    if ($properties.Count) {
        $State.findings.Add((New-Finding 'startupRemoved' ([ordered]@{ properties = $properties })))
    }
    $startup = $State.findings | Where-Object { $_.kind -eq 'startsWith' } | Select-Object -First 1
    if ($startup.macro) {
        $removal = if ($properties.Count) { ' The exporter removed its startup properties from the private copy.' } else { '' }
        Write-ExportLog $State.log ("The database has an AutoExec macro.$removal " +
            'Because -AllowAutoExec was given, Access opens that copy, with code disabled; startup actions that need no trust may run. ' +
            'The exporter quits Access without saving and discards that copy; the original is not changed.')
    } elseif ($properties.Count) {
        Write-ExportLog $State.log 'The exporter removed startup properties from the private copy before Access opens it with code disabled. The exporter quits Access without saving and discards that copy; the original is not changed.'
    } else {
        Write-ExportLog $State.log 'No startup macro or startup form was found, so neither runs at startup. Access opens a private copy with code disabled. The exporter quits Access without saving and discards that copy; the original is not changed.'
    }
    $before = @(Get-Process -Name MSACCESS -ErrorAction SilentlyContinue | ForEach-Object Id)
    $app = $watch = $process = $null
    $signal = Join-Path $State.work 'access-watch'
    $receipt = Join-Path $State.work 'access-process'
    $ended = $false
    $quitMilliseconds = $null
    [IO.File]::WriteAllText($receipt, 'starting', $script:Utf8)
    try {
        $app = New-Object -ComObject Access.Application
        $created = @(Get-Process -Name MSACCESS -ErrorAction SilentlyContinue | Where-Object { $_.Id -notin $before })
        if ($created.Count -ne 1) { Stop-Export 'Could not identify exactly one new Access process.' }
        $process = $created[0]
        [void]$process.Handle
        $started = $process.StartTime.ToUniversalTime().Ticks
        [IO.File]::WriteAllText($receipt, "$($process.Id) $started", $script:Utf8)
        $arguments = @('-NoLogo', '-NoProfile', '-NonInteractive', '-File', (Join-Path $PSScriptRoot 'watchdog.ps1'),
            '-AccessId', [string]$process.Id, '-StartTicks', [string]$started,
            '-Milliseconds', [string](Get-TimeLeft), '-State', $signal)
        $info = [Diagnostics.ProcessStartInfo]::new((Get-WindowsPowerShell ([Environment]::Is64BitProcess)), (Format-ProcessArguments $arguments))
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $watch = [Diagnostics.Process]::Start($info)
        $ready = [Diagnostics.Stopwatch]::StartNew()
        while ($null -eq (Get-WatchState $signal) -and -not $watch.HasExited -and $ready.ElapsedMilliseconds -lt 5000) {
            Assert-ExportTime
            Start-Sleep -Milliseconds 25
        }
        if ((Get-WatchState $signal) -ne 'armed') { Stop-Export 'The Access watchdog did not arm.' }
        $app.Visible = $false
        $app.AutomationSecurity = 3
        if ($app.Visible -or $app.AutomationSecurity -ne 3) { Stop-Export 'Access did not confirm safe automation settings.' }
        if ($FormsSources) { $State.regional = Read-FormsRegional $app }
        $app.OpenCurrentDatabase($copy, $true)
        $forms = Close-StartupObjects $app 'Forms' 2
        $reports = Close-StartupObjects $app 'Reports' 3
        $State.findings.Add((New-Finding 'openedAtStart' ([ordered]@{ forms = $forms; reports = $reports })))
        foreach ($set in @(
            @{ objects = $app.CurrentData.AllTables; kind = 0 },
            @{ objects = $app.CurrentData.AllQueries; kind = 1 },
            @{ objects = $app.CurrentProject.AllMacros; kind = 4 },
            @{ objects = $app.CurrentProject.AllModules; kind = 5 }
        )) {
            Assert-ExportLimit $set.objects.Count 'MaxDocuments'
            foreach ($item in $set.objects) {
                if ($item.IsLoaded) { $app.DoCmd.Close($set.kind, $item.Name, 2) }
            }
        }
        Read-AccessHidden $app $State
        $missing = [Type]::Missing
        $app.SaveAsTemplate($Package, 'Access export', '', '', 'Export', $missing,
            'Access database export', $missing, $missing, $true)
        $app.CloseCurrentDatabase()
    } finally {
        try {
            if ($null -ne $process -and -not $process.HasExited -and (Get-WatchState $signal) -notin 'fired', 'failed') {
                $quit = [Diagnostics.Stopwatch]::StartNew()
                try { $app.Quit(2) } catch { }
                if (-not $process.WaitForExit(2000) -and (Get-WatchState $signal) -notin 'fired', 'failed') {
                    Stop-Process -Id $process.Id -Force
                    $ended = $true
                    if (-not $process.WaitForExit(2000)) { Stop-Export 'Access did not exit when ended after Quit.' }
                }
                if ($process.HasExited) { $quitMilliseconds = $quit.ElapsedMilliseconds }
            }
            if ($null -ne $watch) {
                if ((Get-WatchState $signal) -eq 'fired') { [void]$watch.WaitForExit(2500) }
                $watchState = Get-WatchState $signal
                if ($watchState -in 'fired', 'ended', 'failed') {
                    Write-ExportLog $State.log 'Access did not finish; a startup dialog is the likely cause.'
                    if ($watchState -ne 'ended') { Write-ExportLog $State.log 'The Access watchdog did not end the process.' }
                    throw [IO.IOException]::new('The Access watchdog fired.')
                }
            }
        } finally {
            if ($null -ne $watch) {
                if ($process.HasExited -and -not $watch.HasExited) {
                    Stop-Process -Id $watch.Id -Force -ErrorAction SilentlyContinue
                    [void]$watch.WaitForExit(2000)
                }
                $watch.Dispose()
            }
            if ($null -eq $process) {
                try { [IO.File]::Delete($receipt) } catch [IO.IOException] { } catch [UnauthorizedAccessException] { }
            }
            if ($null -ne $process) { $process.Dispose() }
            if ($null -ne $app) { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($app) }
        }
    }
    $closed = if ($ended) { 'ended after Quit' } elseif ($null -ne $quitMilliseconds) { 'exited after Quit' }
        else { 'exited before Quit' }
    $duration = if ($null -ne $quitMilliseconds) { " Quit to exit: $quitMilliseconds ms." } else { '' }
    "Access process $closed; watchdog did not fire.$duration"
}

function Write-FormsSources($State, [string]$PackageSha256) {
    $regional = ConvertTo-Json -InputObject $State.regional -Compress -Depth 4
    $record = '{"version":2,"complete":true,"packageSha256":"' + $PackageSha256 + '","regional":' + $regional +
        ',"entities":{' + ($State.budget.forms -join ',') + "}}`n"
    $bytes = $script:Utf8.GetBytes($record)
    if ($bytes.Length -gt $script:MaxFormsSourceBytes) { Stop-Export 'The forms source record exceeds the byte limit.' }
    Test-PayloadBudget $State.budget $bytes.Length
    $path = Join-Path $State.folder 'forms-sources.json.pending'
    $file = [IO.File]::Open($path, [IO.FileMode]::CreateNew)
    try { $file.Write($bytes, 0, $bytes.Length) } finally { $file.Dispose() }
    $State.budget.remaining -= $bytes.Length
}

function Complete-AccessExport($State, $Locus) {
    $Locus.value = 'Access package save'
    $raw = Join-Path $State.work 'saved.accdt'
    $outcome = Save-AccessPackage $State $raw
    $Locus.value = 'package cleaning'
    $package = Join-Path $State.work 'clean.accdt'
    $counts = [ordered]@{ savedAt = 0L; printer = 0L; dataSource = 0L; connection = 0L }
    Rewrite-SavedPackage $raw $package $counts
    foreach ($kind in $counts.Keys) {
        if ($counts[$kind] -gt 0) {
            $State.findings.Add((New-Finding 'packageCleaned' ([ordered]@{ what = $kind; count = $counts[$kind] })))
        }
    }
    $manifest = $State.manifest
    $manifest.package = Get-FileIdentity $package
    Test-PayloadBudget $State.budget $manifest.package.bytes
    $State.budget.remaining -= $manifest.package.bytes
    $manifest.findings = Get-OrderedFindings $State.findings
    $manifest.complete = $true
    $Locus.value = 'bundle publication'
    $oracle = Join-Path $State.folder 'oracle'
    [void][IO.Directory]::CreateDirectory($oracle)
    if ($FormsSources) { Write-FormsSources $State $manifest.package.sha256 }
    Write-PrivateManifest $State.work $manifest $State.budget
    $pending = Join-Path $oracle 'oracle.json.pending'
    [IO.File]::Move((Join-Path $State.work 'engine-oracle.json'), $pending)
    [IO.File]::Move($package, (Join-Path $State.folder 'package.accdt'))
    # The launcher publishes the final manifest after the worker exits and scratch is removed.
    Assert-ExportTime
    Write-ExportConsole $outcome
}
