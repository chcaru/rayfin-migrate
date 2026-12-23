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
    "Export limit passed: $limit"
}

function Test-AttachmentLimits {
    class InventedFileData {
        [int]$Size
        [bool]$Fails
        [bool]$Pattern
        [void] SaveToFile([string]$Path) {
            if ($this.Fails) { throw [Runtime.InteropServices.COMException]::new('invented private marker', 3421) }
            $bytes = if ($this.Pattern) { ,([byte[]](13,26,255)) } else { ,([byte[]]::new($this.Size)) }
            [IO.File]::WriteAllBytes($Path, $bytes)
        }
    }

    class InventedFields {
        [int]$Count = 6
        [hashtable]$Values
        [object] Item([object]$Name) { return $this.Values[$Name] }
    }

    class InventedAttachmentCursor {
        [InventedFields]$Fields
        [bool]$EOF = $false
        [long]$RecordCount
        [int[]]$Sizes
        [int]$Row = -1
        [bool]$Fails
        [bool]$Pattern
        [string]$Url
        [string]$Name = 'invented.bin'
        [void] MoveNext() {
            $this.Row++
            $this.EOF = $this.Row -ge $this.Sizes.Count
            if ($this.EOF) { return }
            $data = [InventedFileData]::new()
            $data.Size = $this.Sizes[$this.Row]
            $data.Fails = $this.Fails
            $data.Pattern = $this.Pattern
            $this.Fields = [InventedFields]::new()
            $this.Fields.Values = @{
                FileData = $data
                FileName = @{ Value = $this.Name }
                FileType = @{ Value = 'bin' }
                FileFlags = @{ Value = 7 }
                FileTimeStamp = @{ Value = [datetime]::new(2001, 2, 3, 4, 5, 6) }
                FileURL = @{ Value = $(if ($this.Row -eq $this.RecordCount - 1) { $this.Url } else { '' }) }
            }
        }
        [void] MoveLast() { }
        [void] Close() {
            $this.Row = -1
            $this.MoveNext()
        }
    }

    function Assert-WithheldRowsMarkAttachmentFields {
        function Get-SortedNames($Collection, $Limit) { ,@('Invented') }
        function Get-TableDescription($Definition) {
            [ordered]@{ name = 'Invented'; rows = $null; fields = @(
                @{ complex = [ordered]@{ kind = 'attachment' } }
                @{ complex = [ordered]@{ kind = 'attachment'; attachmentFailure = @{ cause = 'ioError' } } }
            ) }
        }
        function Read-TableValues($Db, $Definition, $Table, $Folder, $Budget, $Findings) { }
        $definitions = [InventedFields]::new()
        $definitions.Values = @{ Invented = @{ Connect = '' } }
        $read = Read-Tables @{ TableDefs = $definitions } '.' @{} @() @{} @{}
        $fields = $read.tables[0].fields
        if ($fields[0].complex.attachmentFailure.cause -cne 'tableUnavailable' -or
            $fields[1].complex.attachmentFailure.cause -cne 'ioError') {
            throw 'Withheld table rows must name unavailable attachment fields and preserve earlier failures.'
        }
    }

    function Test-AttachmentWrite([int[]]$Sizes, [long]$Bytes, [long]$Entries, [string]$Url,
        [bool]$Fail = $false, [long]$Remaining = $script:MaxBundleBytes,
        [string]$Name = 'invented.bin', $KeyValue = 1, [switch]$Pattern) {
        $files = [InventedAttachmentCursor]::new()
        $files.Sizes = $Sizes
        $files.RecordCount = $Sizes.Count
        $files.Fails = $Fail
        $files.Url = $Url
        $files.Name = $Name
        $files.Pattern = $Pattern
        $files.MoveNext()
        $fields = [InventedFields]::new()
        $fields.Values = @{ Id = @{ Value = $KeyValue }; 0 = @{ Value = $files } }
        $key = @(@{ name = 'Id'; inRow = $true
            typeCode = $(if ($KeyValue -is [string]) { 10 } else { 4 }) })
        $child = @{ ordinal = 0; schema = @{ complex = [ordered]@{} }; parents = 0L; entries = 0L
            failed = $false; countsFailed = $false; bytes = 0L; lines = [Collections.Generic.List[string]]::new() }
        Read-AttachmentField @{ Fields = $fields } $key $child $payload @{
            bytes = $Bytes; entries = $Entries; remaining = $Remaining
        } $true
        $child
    }

    function Assert-AttachmentWrite($Child, [bool]$Accepted, [int]$Count, [string]$Case) {
        if ($Child.failed -eq $Accepted -or $Child.lines.Count -ne [int]$Accepted -or
            $Child.entries -ne $Count -or $Child.parents -ne 1 -or $Child.countsFailed) {
            throw ("$Case expected accepted=$Accepted and count=$Count, got " +
                "failed=$($Child.failed), lines=$($Child.lines.Count), entries=$($Child.entries), " +
                "parents=$($Child.parents), bytes=$($Child.bytes), cause=$($Child.schema.complex.attachmentFailure.cause).")
        }
        if (!$Accepted -and $Child.schema.complex.attachmentFailure.cause -cne 'attachmentLimit') {
            throw "$Case did not give the field's limit refusal."
        }
    }

    $target = Join-Path $PSScriptRoot '..\..\..\target'
    $scratch = Join-Path $target ('access-attachment-limits-' + [guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($scratch)
    $payload = Join-Path $scratch 'attachment-file'
    try {
        Assert-WithheldRowsMarkAttachmentFields
        $unpaired = [string][char]0xd800
        foreach ($inputName in 'Name', 'KeyValue') {
            $inputValue = @{ $inputName = $unpaired }
            $invalid = Test-AttachmentWrite @(0) 0 0 '' @inputValue
            if (!$invalid.failed -or $invalid.entries -ne 1 -or $invalid.countsFailed -or
                $invalid.schema.complex.attachmentFailure.cause -cne 'invalidUnicode') {
                throw "Invalid Unicode in $inputName must be a named field failure with known counts."
            }
        }
        $max = $script:MaxAttachmentBytes
        $wide = @($max) * 5
        $base = Test-AttachmentWrite $wide 0 0 ''
        $padding = $script:MaxRowBytes - $base.bytes
        $single = Test-AttachmentWrite @(0) 0 0 ''
        foreach ($over in 0,1) {
            $accept = $over -eq 0
            Assert-AttachmentWrite (Test-AttachmentWrite @($max + $over) 0 0 '') $accept 1 'File bytes'
            Assert-AttachmentWrite (Test-AttachmentWrite @(1 + $over) ($script:MaxTableAttachmentBytes - 1) 0 '') $accept 1 'Table bytes'
            Assert-AttachmentWrite (Test-AttachmentWrite @(0) 0 ($script:MaxTableAttachmentEntries - 1 + $over) '') $accept 1 'Table entries'
            Assert-AttachmentWrite (Test-AttachmentWrite $wide 0 0 ('x' * ($padding + $over))) $accept 5 "Encoded parent (+$over)"
            Assert-AttachmentWrite (Test-AttachmentWrite @(0) 0 0 ('x' * ($script:MaxCellBytes + $over))) $accept 1 "Metadata bytes (+$over)"
            Assert-AttachmentWrite (Test-AttachmentWrite @(0) 0 0 '' -Remaining ($single.bytes - $over)) $accept 1 "Remaining bundle bytes (+$over)"
        }
        Assert-AttachmentWrite (Test-AttachmentWrite (@($max) * 6) 0 0 '') $false 6 'Six maximum-size files'
        $result = Test-AttachmentWrite @(3) 0 0 'https://example.invalid/invented' -Pattern
        $file = ($result.lines[0] | ConvertFrom-Json).files[0]
        if ($file.bytes -cne 'DRr/' -or $file.byteLength -ne 3 -or
            $file.sha256 -cne 'df8431187b514bee2f2054a06a79b5a407c028ab796926b1e56730e09fe289de') {
            throw 'The writer must record the original bytes with their length and hash.'
        }
        if ($file.flags -cne '7' -or $file.timestamp -cne '2001-02-03T04:05:06.000' -or
            $file.url -cne 'https://example.invalid/invented' -or $file.rowSha256 -cnotmatch '^[0-9a-f]{64}$') {
            throw 'The writer must carry set flags, timestamp and URL into the row evidence.'
        }
        "Attachment metadata row hash: $($file.rowSha256)"
        $failed = Test-AttachmentWrite @(3) 0 0 '' $true
        if (!$failed.failed -or $failed.lines.Count -or $failed.entries -ne 1 -or $failed.countsFailed -or
            $failed.schema.complex.attachmentFailure.cause -cne 'engineError' -or
            $failed.schema.complex.attachmentFailure.error -ne 3421 -or
            ($failed.schema.complex | ConvertTo-Json -Compress) -match 'private marker') {
            throw 'An unreadable attachment must keep known counts and the sanitized field failure.'
        }
        $script:DeadlineTicks = 1
        try { $null = Test-AttachmentWrite @(1) 0 0 ''; throw 'The deadline was swallowed.' }
        catch { if ($_.Exception.Data['AccessRefusalLimit'] -cne 'MaxTimeLimitSeconds') { throw } }
        finally { $script:DeadlineTicks = 0 }
        'Attachments: six exact and six over-limit writer cases, six-file cap, original hash, metadata, read error and deadline passed.'
    } finally {
        [IO.Directory]::Delete($scratch, $true)
    }
}

Test-AttachmentLimits
