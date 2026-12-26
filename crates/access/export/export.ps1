#requires -Version 5.1
[CmdletBinding()]
param(
    [string]$Database,
    [string]$Out,
    [ValidateRange(1, 1000000)][int]$MaxRowsPerTable = 100000,
    [ValidatePattern('^DAO\.DBEngine\.[0-9]{1,6}$')][string]$EngineProgId = 'DAO.DBEngine.120',
    [int]$TimeLimitSeconds = 900,
    [switch]$EngineOnly,
    [switch]$FormsSources,
    [switch]$AllowAutoExec,
    [Parameter(DontShow)][long]$DeadlineTicks,
    [Parameter(DontShow)][ValidatePattern('^[0-9a-f]{32}$')][string]$WorkId
)

$script:ExporterVersion = '1.1.0'
$script:MaxAttachmentBytes = 524288
$script:MaxTableAttachmentBytes = 16777216
$script:MaxTableAttachmentEntries = 10000
$script:MaxStatementBytes = 1048576
$script:MaxCellBytes = 1048576
$script:MaxRowBytes = 4194304
$script:MaxOracleBytes = 33554432
$script:MaxFormsSourceBytes = 8MB
$script:MaxBundleBytes = 536870912
$script:MaxRows = 1000000
$script:MaxTables = 32768
$script:MaxQueries = 32768
$script:MaxColumns = 255
$script:MaxNameScalars = 1024
$script:MaxDatabaseBytes = 2147483648L
$script:MaxTimeLimitSeconds = 3600
$script:MaxIndexes = 255
$script:MaxRelationships = 32768
$script:MaxDocuments = 32768
$script:MaxConnectionBytes = 1048576
$script:MaxParameters = 255
$script:MaxChildOutputBytes = 65536
$script:ExportLimits = [ordered]@{
    MaxDatabaseBytes = $script:MaxDatabaseBytes
    MaxTimeLimitSeconds = $script:MaxTimeLimitSeconds
    MaxTables = $script:MaxTables
    MaxQueries = $script:MaxQueries
    MaxColumns = $script:MaxColumns
    MaxIndexes = $script:MaxIndexes
    MaxRelationships = $script:MaxRelationships
    MaxDocuments = $script:MaxDocuments
    MaxConnectionBytes = $script:MaxConnectionBytes
    MaxParameters = $script:MaxParameters
    MaxChildOutputBytes = $script:MaxChildOutputBytes
}
$script:IsWorker = $DeadlineTicks -ne 0
$script:Utf8 = [Text.UTF8Encoding]::new($false, $true)
$script:Invariant = [Globalization.CultureInfo]::InvariantCulture
$script:Ordinal = [StringComparer]::Ordinal
$script:OrdinalIgnoreCase = [StringComparer]::OrdinalIgnoreCase
$script:ValueTypes = @{
    1 = 'yesNo'; 2 = 'byte'; 3 = 'integer'; 4 = 'longInteger'
    5 = 'currency'; 6 = 'single'; 7 = 'double'; 8 = 'dateTime'
    9 = 'binary'; 10 = 'text'; 11 = 'oleObject'; 12 = 'longText'
    15 = 'guid'; 16 = 'largeNumber'; 17 = 'varBinary'; 20 = 'decimal'
}
$script:QueryKinds = @{
    0 = 'select'; 16 = 'crosstab'; 32 = 'delete'; 48 = 'update'; 64 = 'append'
    80 = 'makeTable'; 96 = 'dataDefinition'; 112 = 'passThrough'; 128 = 'union'
}

function Write-JsonString([IO.TextWriter]$Writer, [string]$Value) {
    $Writer.Write('"')
    foreach ($unit in $Value.ToCharArray()) {
        switch ([int]$unit) {
            8 { $Writer.Write('\b') }
            9 { $Writer.Write('\t') }
            10 { $Writer.Write('\n') }
            12 { $Writer.Write('\f') }
            13 { $Writer.Write('\r') }
            34 { $Writer.Write('\"') }
            92 { $Writer.Write('\\') }
            default {
                if ([int]$unit -lt 32) {
                    $Writer.Write('\u' + ([int]$unit).ToString('x4', $script:Invariant))
                } else {
                    $Writer.Write([char]$unit)
                }
            }
        }
    }
    $Writer.Write('"')
}

function Write-OracleValue([IO.TextWriter]$Writer, $Value, [int]$Depth = 0) {
    if ($null -eq $Value) {
        $Writer.Write('null')
    } elseif ($Value -is [string]) {
        Write-JsonString $Writer $Value
    } elseif ($Value -is [bool]) {
        $Writer.Write($(if ($Value) { 'true' } else { 'false' }))
    } elseif ($Value -is [int] -or $Value -is [long] -or $Value -is [uint32] -or $Value -is [uint64]) {
        $Writer.Write($Value.ToString($script:Invariant))
    } elseif ($Value -is [Collections.Specialized.OrderedDictionary] -or $Value -is [Collections.IList]) {
        $isObject = $Value -is [Collections.Specialized.OrderedDictionary]
        $Writer.Write($(if ($isObject) { '{' } else { '[' }))
        $indent = '  ' * ($Depth + 1)
        $first = $true
        $items = if ($isObject) { $Value.GetEnumerator() } else { $Value }
        foreach ($item in $items) {
            if (-not $first) { $Writer.Write(',') }
            $first = $false
            $Writer.Write("`n" + $indent)
            if ($isObject) {
                Write-JsonString $Writer $item.Key
                $Writer.Write(': ')
                Write-OracleValue $Writer $item.Value ($Depth + 1)
            } else {
                Write-OracleValue $Writer $item ($Depth + 1)
            }
        }
        if (-not $first) { $Writer.Write("`n" + ('  ' * $Depth)) }
        $Writer.Write($(if ($isObject) { '}' } else { ']' }))
    } else {
        throw [InvalidOperationException]::new('The exporter constructed a non-oracle value.')
    }
}

function Get-Hex([byte[]]$Bytes) {
    [BitConverter]::ToString($Bytes).Replace('-', '').ToLowerInvariant()
}

function Get-CodeUnitBytes([AllowEmptyString()][string]$Text) {
    # An encoder would replace an unpaired surrogate, changing the row and its hash.
    $bytes = [byte[]]::new($Text.Length * 2)
    [Buffer]::BlockCopy($Text.ToCharArray(), 0, $bytes, 0, $bytes.Length)
    return ,$bytes
}

function Get-ConnectionDigest([string]$Connection) {
    Assert-ExportLimit (2L * $Connection.Length) 'MaxConnectionBytes' 'Connection text exceeds the byte limit.'
    $sha = [Security.Cryptography.SHA256]::Create()
    try { Get-Hex ($sha.ComputeHash((Get-CodeUnitBytes $Connection))) }
    finally { $sha.Dispose() }
}

function Get-FileIdentity([string]$Path) {
    $file = [IO.File]::OpenRead($Path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { [ordered]@{ bytes = $file.Length; sha256 = (Get-Hex ($sha.ComputeHash($file))) } }
    finally { $sha.Dispose(); $file.Dispose() }
}

function ConvertTo-CellText($Value, [int]$Code, [int]$Scale) {
    switch ($Code) {
        1 { if ($Value) { '1' } else { '0' } }
        { $_ -in 2, 3, 4, 16 } { ([long]$Value).ToString($script:Invariant) }
        5 { ([decimal]$Value).ToString('F4', $script:Invariant) }
        20 { ([decimal]$Value).ToString("F$Scale", $script:Invariant) }
        6 { [BitConverter]::ToInt32([BitConverter]::GetBytes([single]$Value), 0).ToString('X8', $script:Invariant) }
        7 { [BitConverter]::DoubleToInt64Bits([double]$Value).ToString('X16', $script:Invariant) }
        8 { ([datetime]$Value).ToString("yyyy-MM-dd'T'HH:mm:ss.fff", $script:Invariant) }
        { $_ -in 10, 12 } { [string]$Value }
        15 {
            $text = [string]$Value
            if ($text.StartsWith('{guid {', [StringComparison]::OrdinalIgnoreCase) -and $text.EndsWith('}}')) {
                $text = $text.Substring(7, $text.Length - 9)
            }
            [guid]::ParseExact($text, 'D').ToString('D')
        }
        default { throw [InvalidOperationException]::new('The value has no canonical text type.') }
    }
}

function ConvertTo-RowText([AllowEmptyString()][string]$Text, [bool]$FirstCell) {
    if ($Text -cnotmatch '[\\\x00-\x1f\x7f\uD800-\uDFFF]' -and
        -not ($FirstCell -and $Text.Length -gt 0 -and $Text[0] -eq [char]0xfeff)) {
        $size = $script:Utf8.GetByteCount($Text)
        return @{ bytes = $size; text = $(if ($size -le $script:MaxCellBytes) { $Text }) }
    }

    $escaped = [Text.StringBuilder]::new()
    $size = 0L
    for ($i = 0; $i -lt $Text.Length; $i++) {
        $unit = $Text[$i]
        $part = switch ([int]$unit) {
            9 { '\t' }
            10 { '\n' }
            13 { '\r' }
            92 { '\\' }
            default {
                if ([char]::IsHighSurrogate($unit) -and $i + 1 -lt $Text.Length -and
                    [char]::IsLowSurrogate($Text[$i + 1])) {
                    $Text.Substring($i, 2)
                    $i++
                } elseif ([int]$unit -lt 32 -or [int]$unit -eq 127 -or [char]::IsSurrogate($unit) -or
                    ($FirstCell -and $i -eq 0 -and $unit -eq [char]0xfeff)) {
                    '\u' + ([int]$unit).ToString('X4', $script:Invariant)
                } else {
                    [string]$unit
                }
            }
        }
        $size += $script:Utf8.GetByteCount($part)
        if ($size -le $script:MaxCellBytes) { [void]$escaped.Append($part) }
    }
    @{ bytes = $size; text = $(if ($size -le $script:MaxCellBytes) { $escaped.ToString() }) }
}

function Write-HashCell([IO.Stream]$Stream, [byte]$Tag, [byte[]]$Bytes) {
    $Stream.WriteByte($Tag)
    if ($Tag -ne 0) {
        Write-HashLength $Stream $Bytes.Length
        $Stream.Write($Bytes, 0, $Bytes.Length)
    }
}

function Write-HashLength([IO.Stream]$Stream, [long]$Bytes) {
    $length = [BitConverter]::GetBytes($Bytes)
    [Array]::Reverse($length)
    $Stream.Write($length, 0, $length.Length)
}

function Write-HashText([IO.Stream]$Stream, [AllowEmptyString()][string]$Text) {
    $block = 4096
    if ($Text.Length -le $block) {
        Write-HashCell $Stream 2 (Get-CodeUnitBytes $Text)
        return
    }

    # Even a cell too large to publish may determine which row would sort first.
    $Stream.WriteByte(2)
    Write-HashLength $Stream (2L * $Text.Length)
    $units = [char[]]::new($block)
    $bytes = [byte[]]::new(2 * $block)
    for ($at = 0; $at -lt $Text.Length; $at += $block) {
        $count = [Math]::Min($block, $Text.Length - $at)
        $Text.CopyTo($at, $units, 0, $count)
        [Buffer]::BlockCopy($units, 0, $bytes, 0, 2 * $count)
        $Stream.Write($bytes, 0, 2 * $count)
    }
}

function Get-ConnectionKind([string]$Value) {
    $type = ($Value -split ';', 2)[0].Trim()
    if ($type -imatch '^ODBC(?:$|\s)') { return 'odbc' }
    if ($type -imatch '^Excel(?:$|\s)' -or $Value -imatch '\.xlsx?$') { return 'excel' }
    if ($type -imatch '^Text(?:$|\s)' -or $Value -imatch '\.(?:csv|txt)$') { return 'text' }
    if ($type -imatch '^(?:WSS|SharePoint)$') { return 'sharepoint' }
    if ($Value -imatch '\.(?:accdb|mdb|accde|mde)$') { return 'access' }
    'other'
}

function Read-StatementToken([AllowEmptyString()][string]$Sql, [ref]$At) {
    $offset = $At.Value
    while ($offset -lt $Sql.Length -and [char]::IsWhiteSpace($Sql[$offset])) { $offset++ }
    if ($offset -eq $Sql.Length) { return $null }
    $first = $Sql[$offset]
    $start = $offset
    if ($first -in '[', '"', "'") {
        $bracketed = $first -eq '['
        $close = if ($bracketed) { [char]']' } else { $first }
        $type = if ($bracketed) { 'name' } else { 'literal' }
        $offset++
        while ($true) {
            $offset = $Sql.IndexOf($close, $offset)
            if ($offset -lt 0) { Stop-Export 'A saved query has an unclosed SQL token.' }
            $offset++
            if ($bracketed -or $offset -eq $Sql.Length -or $Sql[$offset] -ne $close) { break }
            $offset++
        }
        $value = $Sql.Substring($start + 1, $offset - $start - 2)
        if (-not $bracketed) { $value = $value.Replace(([string]$close) * 2, [string]$close) }
    } elseif ([char]::IsLetterOrDigit($first) -or $first -in '_', '$') {
        $type = 'word'
        do { $offset++ } while ($offset -lt $Sql.Length -and
            ([char]::IsLetterOrDigit($Sql[$offset]) -or $Sql[$offset] -in '_', '$'))
        $value = $Sql.Substring($start, $offset - $start)
    } else {
        $type = 'punctuation'
        $value = [string]$first
        $offset++
    }
    $At.Value = $offset
    @{ type = $type; value = $value; start = $start; end = $offset }
}

function Test-QualifiedPath([string]$Name) {
    if ($Name.StartsWith('\\', [StringComparison]::Ordinal)) { return $true }
    if ($Name.Length -ge 3 -and $Name[0] -cmatch '^[A-Za-z]$' -and
        $Name[1] -eq ':' -and $Name[2] -in '/', '\') { return $true }
    $separator = [Math]::Max($Name.LastIndexOf('/'), $Name.LastIndexOf('\'))
    $dot = $Name.LastIndexOf('.')
    $separator -ge 0 -and $dot -gt $separator -and $Name.Length - $dot -in 3, 4, 5, 6 -and
        $Name.Substring($dot + 1) -cmatch '^[A-Za-z]+$'
}

function Protect-Statement([AllowEmptyString()][string]$Sql, $KnownNames = $null) {
    Assert-Statement $Sql
    $names = [Collections.Generic.HashSet[string]]::new($script:OrdinalIgnoreCase)
    $output = [Text.StringBuilder]::new()
    $previous = 0
    $replacements = 0
    $heading = 'none'
    $pivot = $false
    $depth = 0
    $offset = 0
    $priorToken = $null
    $token = Read-StatementToken $Sql ([ref]$offset)
    while ($null -ne $token) {
        $next = Read-StatementToken $Sql ([ref]$offset)
        $afterIn = $null -ne $priorToken -and $priorToken.type -eq 'word' -and $priorToken.value -ieq 'IN'
        $beforeDot = $null -ne $next -and $next.type -eq 'punctuation' -and $next.value -eq '.'
        $qualifiedPath = $token.type -eq 'name' -and $beforeDot -and (Test-QualifiedPath $token.value)
        if (($afterIn -and $token.type -in 'literal', 'name') -or
            ($token.type -eq 'name' -and $token.value.Contains(';')) -or $qualifiedPath) {
            [void]$output.Append($Sql, $previous, $token.start + 1 - $previous)
            $kind = Get-ConnectionKind $token.value
            $digest = Get-ConnectionDigest $token.value
            [void]$output.Append("kind:$kind;digest:$digest")
            $previous = $token.end - 1
            $replacements++
        } elseif ($token.type -in 'name', 'word' -and
            ($null -eq $KnownNames -or $KnownNames.Contains($token.value))) {
            [void]$names.Add($token.value)
        }
        $punctuation = $token.type -eq 'punctuation'
        switch ($heading) {
            'none' {
                if ($depth -eq 0 -and $token.type -eq 'word' -and $token.value -ieq 'PIVOT') { $pivot = $true }
                if ($pivot -and $afterIn -and $depth -eq 0 -and $punctuation -and $token.value -eq '(') {
                    $heading = 'value'
                }
            }
            'value' {
                $heading = if ($token.type -in 'word', 'name', 'literal') { 'separator' } else { 'invalid' }
            }
            'separator' {
                $heading = if ($punctuation -and $token.value -eq ')') { 'closing' }
                    elseif ($punctuation -and $token.value -eq ',') { 'value' }
                    else { 'invalid' }
            }
            'closing' { $heading = if ($punctuation -and $token.value -eq ';') { 'end' } else { 'invalid' } }
            'end' { $heading = 'invalid' }
        }
        if ($punctuation) {
            if ($token.value -eq '(') { $depth++ }
            if ($token.value -eq ')') { $depth-- }
        }
        $priorToken = $token
        $token = $next
    }
    [void]$output.Append($Sql, $previous, $Sql.Length - $previous)
    $text = $output.ToString()
    Assert-Statement $text
    @{ sql = $text; names = $names; replacements = $replacements; fixedHeadings = ($heading -in 'closing', 'end') }
}

function Stop-ValueRead([string]$Cause) {
    $failure = [IO.InvalidDataException]::new('A database value could not be read.')
    $failure.Data['AccessCause'] = $Cause
    throw $failure
}

function Get-ReadFailure([Management.Automation.ErrorRecord]$Failure) {
    for ($exception = $Failure.Exception; $null -ne $exception; $exception = $exception.InnerException) {
        if ($exception.Data.Contains('AccessRefusal')) { throw $Failure }
        if ($exception.Data.Contains('AccessCause')) {
            return @{ cause = $exception.Data['AccessCause']; error = $null }
        }
        if ($exception -is [Runtime.InteropServices.COMException]) {
            $number = $exception.ErrorCode
            if (($number -band 0xffff0000) -eq 0x800a0000) { $number = $number -band 0xffff }
            return @{ cause = 'engineError'; error = $number }
        }
    }
    throw $Failure
}

function Stop-Export([string]$Message, [string]$Finding = '', [string]$Limit = '') {
    $failure = [IO.InvalidDataException]::new($Message)
    $failure.Data['AccessRefusal'] = $true
    $failure.Data['AccessRefusalKind'] = $Finding
    if ($Limit) { $failure.Data['AccessRefusalLimit'] = $Limit }
    throw $failure
}

function Stop-ExportLimit([string]$Limit, [string]$Message) {
    Stop-Export $Message 'collectionTooLarge' $Limit
}

function Stop-ExportAutoExec {
    Stop-Export ('The database has an AutoExec macro, which Access runs when it opens a database. ' +
        'Export it with -AllowAutoExec only if you trust what that macro does.')
}

function Get-TimeLeft([int]$GraceMilliseconds = 0) {
    $ticks = $script:DeadlineTicks - [Diagnostics.Stopwatch]::GetTimestamp()
    [int][Math]::Max(0, [Math]::Ceiling(1000.0 * $ticks / [Diagnostics.Stopwatch]::Frequency) + $GraceMilliseconds)
}

function Assert-ExportTime {
    if ($script:DeadlineTicks -ne 0 -and (Get-TimeLeft) -eq 0) {
        Stop-ExportLimit 'MaxTimeLimitSeconds' 'The export exceeded the time limit.'
    }
}

function Assert-ExportLimit([long]$Count, [string]$Limit, [string]$Message = 'An engine collection exceeds the item limit.') {
    $maximum = $script:ExportLimits[$Limit]
    if ($null -eq $maximum) { throw [InvalidOperationException]::new('Unknown exporter limit.') }
    if ($Count -gt $maximum) {
        Stop-ExportLimit $Limit $Message
    }
}

function New-Finding([string]$Kind, [Collections.Specialized.OrderedDictionary]$Members) {
    $finding = [ordered]@{ kind = $Kind; exporter = $script:ExporterVersion }
    foreach ($key in $Members.Keys) { $finding.Add($key, $Members[$key]) }
    $finding
}

function Get-ReadProperty($Object, [string]$Name) {
    try { return ,$Object.Properties.Item($Name).Value }
    catch {
        $failure = Get-ReadFailure $_
        if ($failure.error -ne 3270) { throw }
        return $null
    }
}

function Get-OptionalText($Value) {
    if ($null -eq $Value -or $Value -is [DBNull] -or [string]$Value -ceq '') { return $null }
    $text = [string]$Value
    Assert-Statement $text
    $text
}

function Assert-Statement([AllowEmptyString()][string]$Text) {
    if ($script:Utf8.GetByteCount($Text) -gt $script:MaxStatementBytes) {
        Stop-Export 'An engine statement or expression exceeds the statement byte limit.'
    }
}

function Test-SystemName([string]$Name) {
    $Name.StartsWith('MSys', [StringComparison]::OrdinalIgnoreCase) -or
        $Name.StartsWith('~', [StringComparison]::Ordinal) -or
        $Name -cmatch '^f_[0-9A-Fa-f]{32}_'
}

function Read-Name([string]$Name) {
    [void]$script:Utf8.GetByteCount($Name)
    $scalars = $Name.Length
    if ($scalars -gt $script:MaxNameScalars) {
        foreach ($unit in $Name.ToCharArray()) {
            if ([char]::IsHighSurrogate($unit)) { $scalars-- }
        }
        if ($scalars -gt $script:MaxNameScalars) {
            Stop-Export 'An engine name exceeds the name limit.'
        }
    }
    $Name
}

function Get-SortedNames($Collection, [string]$Limit) {
    $names = [Collections.Generic.List[string]]::new()
    foreach ($item in $Collection) {
        Assert-ExportLimit ($names.Count + 1) $Limit
        $names.Add([string]$item.Name)
    }
    $names.Sort($script:Ordinal)
    return ,$names.ToArray()
}

function Get-TableDescription($Definition) {
    $fields = [Collections.Generic.List[object]]::new()
    foreach ($field in $Definition.Fields) {
        Assert-ExportLimit ($fields.Count + 1) 'MaxColumns' 'A table exceeds the column limit.'
        $code = [int]$field.Type
        $type = $script:ValueTypes[$code]
        $precision = $null
        $scale = $null
        if ($code -eq 20) {
            $precision = Get-ReadProperty $field 'Precision'
            $scale = Get-ReadProperty $field 'Scale'
            if ($null -eq $precision -or $null -eq $scale) { Stop-ValueRead 'emptyHandOver' }
            $precision = [int]$precision
            $scale = [int]$scale
        }
        $complex = if ($code -ge 101 -and $code -le 109) {
            [ordered]@{
                kind = $(if ($code -eq 101) { 'attachment' } else { 'multiValue' })
                parentRows = $null; entries = $null
            }
        }
        $fields.Add([ordered]@{
            name = (Read-Name $field.Name); typeCode = $code; type = $type; size = [int]$field.Size
            required = [bool]$field.Required; allowZeroLength = ($code -in 10, 12 -and $field.AllowZeroLength)
            autoNumber = (([int]$field.Attributes -band 16) -ne 0)
            precision = $precision; scale = $scale
            expression = (Get-OptionalText (Get-ReadProperty $field 'Expression'))
            defaultValue = (Get-OptionalText (Get-ReadProperty $field 'DefaultValue'))
            validationRule = (Get-OptionalText (Get-ReadProperty $field 'ValidationRule'))
            complex = $complex; inRow = ($null -ne $type -and ($code -ne 20 -or $precision -le 28))
        })
    }
    $indexes = [Collections.Generic.List[object]]::new()
    foreach ($name in (Get-SortedNames $Definition.Indexes 'MaxIndexes')) {
        $index = $Definition.Indexes.Item($name)
        Assert-ExportLimit $index.Fields.Count 'MaxColumns'
        $indexFields = @(
            foreach ($field in $index.Fields) {
                [ordered]@{ name = (Read-Name $field.Name); descending = (([int]$field.Attributes -band 1) -ne 0) }
            }
        )
        $indexes.Add([ordered]@{
            name = (Read-Name $name); fields = $indexFields; primary = [bool]$index.Primary; unique = [bool]$index.Unique
            ignoreNulls = [bool]$index.IgnoreNulls; required = [bool]$index.Required; foreign = [bool]$index.Foreign
        })
    }
    [ordered]@{
        id = $null; name = [string]$Definition.Name; hidden = $null
        validationRule = (Get-OptionalText (Get-ReadProperty $Definition 'ValidationRule'))
        fields = $fields.ToArray(); indexes = $indexes.ToArray(); rows = $null
    }
}

function Quote-AccessName([string]$Name) {
    # Access does not permit a closing bracket in a saved object's name.
    if ($Name.Contains(']')) { Stop-Export 'An identifier is not valid in Access SQL.' }
    '[' + $Name + ']'
}

function Get-Count($Db, [string]$Statement) {
    $result = $Db.OpenRecordset($Statement, 4)
    try {
        if ($result.EOF) { Stop-ValueRead 'emptyHandOver' }
        $value = $result.Fields.Item(0).Value
        if ($null -eq $value -or $value -is [DBNull]) { Stop-ValueRead 'emptyHandOver' }
        [long]$value
    } finally { $result.Close() }
}

function Get-ComplexCount($Child) {
    if ($null -eq $Child) { Stop-ValueRead 'emptyHandOver' }
    if ($Child -is [DBNull]) { return 0L }
    try {
        if ($Child.EOF) { return 0L }
        $Child.MoveLast()
        [long]$Child.RecordCount
    } finally { $Child.Close() }
}

function Get-AttachmentFailure([Management.Automation.ErrorRecord]$Failure) {
    for ($ex = $Failure.Exception; $null -ne $ex; $ex = $ex.InnerException) {
        if ($ex.Data.Contains('AccessRefusal')) { throw $Failure }
        if ($ex.Data.Contains('AccessCause') -or $ex -is [Runtime.InteropServices.COMException]) {
            $known = Get-ReadFailure $Failure
            $result = [ordered]@{ cause = $known.cause }
            if ($null -ne $known.error) { $result['error'] = $known.error }
            return $result
        }
        if ($ex -is [IO.IOException] -or $ex -is [UnauthorizedAccessException]) {
            return [ordered]@{ cause = 'ioError' }
        }
        if ($ex -is [Text.EncoderFallbackException]) {
            return [ordered]@{ cause = 'invalidUnicode' }
        }
    }
    throw $Failure
}

function Read-AttachmentList($Child, [string]$Payload, $Budget) {
    if ($null -eq $Child -or $Child -is [DBNull]) { Stop-ValueRead 'emptyHandOver' }
    $files = [Collections.Generic.List[object]]::new()
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        while (!$Child.EOF) {
            Assert-ExportTime
            if (++$Budget.entries -gt $script:MaxTableAttachmentEntries) { Stop-ValueRead 'attachmentLimit' }
            $fields = $Child.Fields
            if ($fields.Count -ne 6) { Stop-ValueRead 'emptyHandOver' }
            $data = $fields.Item('FileData')
            # FileData.Value is Access's storage envelope, not the original file.
            try {
                $data.SaveToFile($Payload)
                $size = ([IO.FileInfo]::new($Payload)).Length
                $Budget.bytes += $size
                if ($size -gt $script:MaxAttachmentBytes -or $Budget.bytes -gt $script:MaxTableAttachmentBytes) {
                    Stop-ValueRead 'attachmentLimit'
                }
                $original = [IO.File]::ReadAllBytes($Payload)
                if ($original.Length -ne $size) { Stop-ValueRead 'emptyHandOver' }
                $item = [ordered]@{
                    bytes = [Convert]::ToBase64String($original)
                    byteLength = $size
                    sha256 = (Get-Hex ($hash.ComputeHash($original)))
                }
            } finally { [IO.File]::Delete($Payload) }
            foreach ($spec in @(
                @('name', 'FileName', 10), @('type', 'FileType', 10), @('flags', 'FileFlags', 4),
                @('timestamp', 'FileTimeStamp', 8), @('url', 'FileURL', 12)
            )) {
                $value = Read-CellValue $fields.Item($spec[1])
                $item[$spec[0]] = $null
                if ($value -isnot [DBNull]) {
                    if ($spec[2] -eq 8 -and ([datetime]$value).Ticks % [TimeSpan]::TicksPerMillisecond) {
                        Stop-ValueRead 'emptyHandOver'
                    }
                    $item[$spec[0]] = ConvertTo-CellText $value $spec[2] $null
                }
                if ($null -ne $item[$spec[0]] -and $script:Utf8.GetByteCount($item[$spec[0]]) -gt $script:MaxCellBytes) {
                    Stop-ValueRead 'attachmentLimit'
                }
            }
            $files.Add(@{ item = $item; original = $original })
            $Child.MoveNext()
        }
    } finally { $hash.Dispose(); $Child.Close() }
    return ,($files.ToArray())
}

function Complete-AttachmentList([object[]]$Files, [object[]]$ParentKey) {
    $metadata = 'name', 'type', 'flags', 'timestamp', 'url'
    $keys = [string[]]@(foreach ($file in $Files) {
        # Hex of UTF-8 has the same ordinal order as Rust Strings; the separator sorts before hex.
        $parts = foreach ($name in $metadata) {
            $value = $file.item[$name]
            if ($null -eq $value) { '0!' }
            else { '1' + (Get-Hex ($script:Utf8.GetBytes($value))) + '!' }
        }
        ($parts -join '') + (Get-Hex $file.original)
    })
    [Array]::Sort($keys, $Files, [Collections.IComparer]$script:Ordinal)
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        for ($i = 0; $i -lt $Files.Count; $i++) {
            $file = $Files[$i]
            $hash.Initialize()
            $stream = [Security.Cryptography.CryptoStream]::new(
                [IO.Stream]::Null, $hash, [Security.Cryptography.CryptoStreamMode]::Write)
            try {
                foreach ($value in $ParentKey) { Write-HashText $stream $value }
                Write-HashText $stream (($i + 1).ToString($script:Invariant))
                foreach ($name in $metadata) {
                    if ($null -eq $file.item[$name]) { Write-HashCell $stream 0 $null }
                    else { Write-HashText $stream $file.item[$name] }
                }
                Write-HashCell $stream 1 $file.original
                $stream.FlushFinalBlock()
                $file.item['rowSha256'] = Get-Hex $hash.Hash
            } finally { $stream.Dispose() }
            ConvertTo-Json -InputObject $file.item -Compress
        }
    } finally { $hash.Dispose() }
}

function Read-AttachmentParent($Records, $Key, $Child, [string]$Payload, $Limit) {
    if (!$Key.Count -or $Key.Count -gt $script:MaxColumns) { Stop-ValueRead 'unsupportedKey' }
    $values = @(
        foreach ($field in $Key) {
            $value = Read-CellValue $Records.Fields.Item($field.name)
            if (!$field.inRow -or $field.typeCode -in 9,11,17 -or $value -is [DBNull]) { Stop-ValueRead 'unsupportedKey' }
            $text = ConvertTo-CellText $value $field.typeCode $field.scale
            if ($script:Utf8.GetByteCount($text) -gt $script:MaxCellBytes) { Stop-ValueRead 'attachmentLimit' }
            $text
        }
    )
    $raw = Read-AttachmentList (Read-CellValue $Records.Fields.Item([int]$Child.ordinal)) $Payload $Limit
    $files = @(Complete-AttachmentList $raw $values)
    $line = '{"key":' + (ConvertTo-Json -InputObject $values -Compress) + ',"files":[' + ($files -join ',') + ']}'
    $size = $script:Utf8.GetByteCount($line) + 1
    if ($size -gt $script:MaxRowBytes -or $size -gt $Limit.remaining) { Stop-ValueRead 'attachmentLimit' }
    $Limit.remaining -= $size
    $Child.bytes += $size
    $Child.lines.Add($line)
    if ($files.Count -gt 0) { $Child.parents++; $Child.entries += $files.Count }
}

function Read-AttachmentField($Records, $Key, $Child, [string]$Payload, $Budget, [bool]$Export) {
    if (!$Child.failed) {
        try {
            if (!$Export) { Stop-ValueRead 'tableUnavailable' }
            Read-AttachmentParent $Records $Key $Child $Payload $Budget
            return
        } catch {
            $Child.schema.complex['attachmentFailure'] = Get-AttachmentFailure $_
            $Child.failed = $true
            $Child.lines.Clear()
        }
    }
    if (!$Child.countsFailed) {
        try {
            $entries = Get-ComplexCount (Read-CellValue $Records.Fields.Item([int]$Child.ordinal))
            if ($entries -gt 0) { $Child.parents++; $Child.entries += $entries }
        } catch {
            $null = Get-AttachmentFailure $_
            $Child.countsFailed = $true
        }
    }
}

function Read-CellValue($Field) {
    $value = $Field.Value
    if ($null -eq $value) { Stop-ValueRead 'emptyHandOver' }
    return ,$value
}

function Read-CanonicalRecord($Recordset, [object[]]$Columns, [bool]$First,
    [Security.Cryptography.SHA256]$Hash, [long[]]$Nulls, [long[]]$NotFinite) {
    $line = [Text.StringBuilder]::new()
    $stream = if ($null -ne $Hash) {
        $Hash.Initialize()
        [Security.Cryptography.CryptoStream]::new([IO.Stream]::Null, $Hash, [Security.Cryptography.CryptoStreamMode]::Write)
    }
    $tooLarge = @{}
    $size = 1L
    $firstEscape = $null
    $fields = $Recordset.Fields
    try {
        for ($i = 0; $i -lt $Columns.Length; $i++) {
            $column = $Columns[$i]
            $code = $column.schema.typeCode
            $value = Read-CellValue $fields.Item([int]$column.ordinal)
            if ($value -is [DBNull]) {
                if ($code -eq 1) { Stop-ValueRead 'nullCountDisagrees' }
                if ($null -ne $Nulls) { $Nulls[$i]++ }
                $tag = 0
                $cell = @{ text = '\N'; bytes = 2L }
            } elseif ($code -in 9, 11, 17) {
                if ($value -isnot [byte[]] -or $value.Length -eq 0) { Stop-ValueRead 'emptyHandOver' }
                $tag = 1
                $bytes = 2L * $value.Length
                $cell = @{ bytes = $bytes; text = $(if ($bytes -le $script:MaxCellBytes) { Get-Hex $value }) }
            } else {
                if ($null -ne $NotFinite -and $code -in 6, 7 -and
                    ([double]::IsNaN([double]$value) -or [double]::IsInfinity([double]$value))) {
                    $NotFinite[$i]++
                }
                $tag = 2
                $text = ConvertTo-CellText $value $code $column.schema.scale
                $cell = ConvertTo-RowText $text ($First -and $i -eq 0)
                if ($i -eq 0 -and -not $First -and $text.Length -gt 0 -and $text[0] -eq [char]0xfeff) {
                    $firstEscape = @{ column = 1 + $column.ordinal; bytes = $cell.bytes }
                }
            }
            $size += $cell.bytes + [int]($i -gt 0)
            if ($cell.bytes -gt $script:MaxCellBytes) { $tooLarge[1 + $column.ordinal] = $cell.bytes }
            if ($size -le $script:MaxRowBytes -and $tooLarge.Count -eq 0) {
                if ($i -gt 0) { [void]$line.Append("`t") }
                [void]$line.Append($cell.text)
            }
            if ($null -ne $stream) {
                switch ($tag) {
                    0 { Write-HashCell $stream 0 $null }
                    1 { Write-HashCell $stream 1 $value }
                    2 { Write-HashText $stream $text }
                }
            }
        }
        $digest = if ($null -ne $stream) {
            $stream.FlushFinalBlock()
            Get-Hex $Hash.Hash
        }
        @{
            bytes = $size; oversized = $tooLarge; hash = $digest; firstEscape = $firstEscape
            line = $(if ($size -le $script:MaxRowBytes -and $tooLarge.Count -eq 0) { $line.ToString() })
        }
    } finally {
        if ($null -ne $stream) { $stream.Dispose() }
    }
}

function Add-SizeCounts($Counts, $Row) {
    if ($Row.bytes -gt $script:MaxRowBytes) {
        $Counts.rows++
        $Counts.bytes = [Math]::Max([long]$Counts.bytes, [long]$Row.bytes)
    }
    foreach ($column in $Row.oversized.Keys) {
        if (-not $Counts.cells.ContainsKey($column)) { $Counts.cells[$column] = @{ count = 0L; bytes = 0L } }
        $Counts.cells[$column].count++
        $Counts.cells[$column].bytes = [Math]::Max([long]$Counts.cells[$column].bytes, [long]$Row.oversized[$column])
    }
}

function Add-SizeFindings($Findings, [string]$Kind, [string]$Id, $Counts) {
    foreach ($column in ($Counts.cells.Keys | Sort-Object)) {
        $cell = $Counts.cells[$column]
        $details = [ordered]@{}
        $details[$Kind] = $Id
        $details['column'] = $column
        $details['count'] = $cell.count
        $details['bytes'] = $cell.bytes
        $details['limit'] = $script:MaxCellBytes
        $Findings.Add((New-Finding 'valueTooLarge' $details))
    }
    if ($Counts.rows -gt 0) {
        $details = [ordered]@{}
        $details[$Kind] = $Id
        $details['count'] = $Counts.rows
        $details['bytes'] = $Counts.bytes
        $details['limit'] = $script:MaxRowBytes
        $Findings.Add((New-Finding 'rowTooLarge' $details))
    }
}

function Write-Lines([string]$Path, [string[]]$Lines) {
    $writer = [IO.StreamWriter]::new($Path, $false, $script:Utf8)
    try {
        $writer.NewLine = "`n"
        foreach ($line in $Lines) { $writer.WriteLine($line) }
    } finally { $writer.Dispose() }
}

function Test-PayloadBudget($Budget, [long]$Bytes) {
    if ($Bytes -gt $Budget.remaining) {
        Stop-Export 'The export exceeds the bundle byte limit.'
    }
}

function Add-FirstEscapeSize($Counts, $FirstRow) {
    # U+FEFF is three UTF-8 bytes but six bytes when escaped at the start of the file.
    $first = $FirstRow.firstEscape
    if ($null -eq $first) { return }
    $rowBytes = $FirstRow.bytes + 3
    if ($rowBytes -gt $script:MaxRowBytes) {
        if ($FirstRow.bytes -le $script:MaxRowBytes) { $Counts.rows++ }
        $Counts.bytes = [Math]::Max([long]$Counts.bytes, [long]$rowBytes)
    }
    $cellBytes = $first.bytes + 3
    if ($cellBytes -gt $script:MaxCellBytes) {
        $column = $first.column
        if (-not $Counts.cells.ContainsKey($column)) { $Counts.cells[$column] = @{ count = 0L; bytes = 0L } }
        if ($first.bytes -le $script:MaxCellBytes) { $Counts.cells[$column].count++ }
        $Counts.cells[$column].bytes = [Math]::Max([long]$Counts.cells[$column].bytes, [long]$cellBytes)
    }
}

function Save-TableRows($Table, [string]$Folder, $Lines, $Hashes, [long]$Bytes, $Budget) {
    $sortedLines = $Lines.ToArray()
    $sortedHashes = $Hashes.ToArray()
    [Array]::Sort($sortedHashes, $sortedLines, [Collections.IComparer]$script:Ordinal)
    if ($sortedLines.Length -gt 0 -and $sortedLines[0].StartsWith([string][char]0xfeff, [StringComparison]::Ordinal)) {
        $sortedLines[0] = '\uFEFF' + $sortedLines[0].Substring(1)
        $Bytes += 3
    }
    Test-PayloadBudget $Budget $Bytes
    $Budget.remaining -= $Bytes
    $tables = [IO.Directory]::CreateDirectory((Join-Path $Folder 'oracle\tables')).FullName
    $rowsPath = Join-Path $tables ($Table.id + '.rows')
    $hashPath = Join-Path $tables ($Table.id + '.hashes')
    Write-Lines $rowsPath $sortedLines
    Write-Lines $hashPath $sortedHashes
    [ordered]@{
        count = $sortedLines.Length; file = ('tables/' + $Table.id + '.rows')
        sha256 = (Get-FileIdentity $rowsPath).sha256; hashesSha256 = (Get-FileIdentity $hashPath).sha256
    }
}

function Read-Connection([string]$Connect) {
    if ($Connect.Length -eq 0) { return $null }
    [ordered]@{ kind = (Get-ConnectionKind $Connect); digest = (Get-ConnectionDigest $Connect) }
}

function Add-ReadFailure($Findings, [Collections.Specialized.OrderedDictionary]$Details, $Failure) {
    $Details.Add('cause', $Failure.cause)
    $Details.Add('error', $Failure.error)
    $Findings.Add((New-Finding 'readFailed' $Details))
}

function Read-Tables($Db, [string]$Folder, $Budget, $Findings, $External, $Locus) {
    $tables = [Collections.Generic.List[object]]::new()
    $links = [Collections.Generic.List[object]]::new()
    $skipped = 0L
    $names = Get-SortedNames $Db.TableDefs 'MaxTables'
    for ($i = 0; $i -lt $names.Length; $i++) {
        $name = $names[$i]
        $Locus.value = 'table entry ' + ($i + 1)
        if (Test-SystemName $name) {
            # A user query must not obtain metadata from a skipped table.
            [void]$External.Add($name)
            $skipped++
            continue
        }
        try {
            [void](Read-Name $name)
            $definition = $Db.TableDefs.Item($name)
            $link = Read-Connection ([string]$definition.Connect)
            if ($null -ne $link) {
                [void]$External.Add($name)
                $links.Add([ordered]@{ name = $name; kind = $link.kind; digest = $link.digest })
                $Findings.Add((New-Finding 'link' ([ordered]@{ name = $name; linkKind = $link.kind })))
                continue
            }
            $table = Get-TableDescription $definition
        } catch {
            $failure = Get-ReadFailure $_
            [void]$External.Add($name)
            Add-ReadFailure $Findings ([ordered]@{ name = $name; objectKind = 'table' }) $failure
            continue
        }
        $table.id = 't' + ($tables.Count + 1).ToString('D4', $script:Invariant)
        $Locus.value = 'table ' + $table.id
        $tables.Add($table)
        try { Read-TableValues $Db $definition $table $Folder $Budget $Findings }
        catch {
            Add-ReadFailure $Findings ([ordered]@{ table = $table.id }) (Get-ReadFailure $_)
        }
        if ($null -eq $table.rows) {
            foreach ($field in $table.fields) {
                if ($field.complex.kind -ceq 'attachment' -and !$field.complex.attachmentFailure) {
                    $field.complex['attachmentFailure'] = [ordered]@{ cause = 'tableUnavailable' }
                }
            }
        }
    }
    @{ tables = $tables.ToArray(); links = $links.ToArray(); skipped = $skipped }
}

function Read-Relationships($Db, $Locus) {
    $relationships = [Collections.Generic.List[object]]::new()
    $byName = [Collections.Generic.SortedDictionary[string, object]]::new($script:Ordinal)
    foreach ($relation in $Db.Relations) {
        Assert-ExportLimit ($byName.Count + 1) 'MaxRelationships'
        $byName.Add([string]$relation.Name, $relation)
    }
    foreach ($name in $byName.Keys) {
        if (Test-SystemName $name) { continue }
        $Locus.value = 'relationship ' + ($relationships.Count + 1)
        $relation = $byName[$name]
        Assert-ExportLimit $relation.Fields.Count 'MaxColumns'
        $flags = [int]$relation.Attributes
        $fields = @(
            foreach ($field in $relation.Fields) {
                [ordered]@{ name = (Read-Name $field.Name); foreignName = (Read-Name $field.ForeignName) }
            }
        )
        $relationships.Add([ordered]@{
            name = (Read-Name $name); table = (Read-Name $relation.Table)
            foreignTable = (Read-Name $relation.ForeignTable); fields = $fields
            attributes = $flags; enforced = (($flags -band 2) -eq 0)
            cascadeUpdate = (($flags -band 0x100) -ne 0); cascadeDelete = (($flags -band 0x1000) -ne 0)
        })
    }
    return ,$relationships.ToArray()
}

function Read-Documents($Db, [string]$Container, $Locus, [ref]$SkippedTemporary) {
    $Locus.value = "$Container container"
    try { $documents = $Db.Containers.Item($Container).Documents }
    catch {
        # A database made only through DAO can have no container for Access documents.
        if ((Get-ReadFailure $_).error -eq 3265) { return ,@() }
        throw
    }
    $names = Get-SortedNames $documents 'MaxDocuments'
    $kept = [Collections.Generic.List[string]]::new()
    for ($i = 0; $i -lt $names.Length; $i++) {
        $Locus.value = "$Container entry " + ($i + 1)
        $name = $names[$i]
        if ($null -ne $SkippedTemporary -and $name.StartsWith('~', [StringComparison]::Ordinal)) {
            $SkippedTemporary.Value++
            continue
        }
        $kept.Add((Read-Name $name))
    }
    return ,$kept.ToArray()
}

function Test-EngineSandbox($Engine, [string]$Work) {
    $path = Join-Path $Work 'sandbox.accdb'
    $scratch = $Engine.CreateDatabase($path, ';LANGID=0x0409;CP=1252;COUNTRY=0', 128)
    try {
        $scratch.Execute('CREATE TABLE Probe (N LONG)')
        $scratch.Execute('INSERT INTO Probe (N) VALUES (1)')
        try {
            $rows = $scratch.OpenRecordset('SELECT CurDir() AS ProbeValue FROM Probe', 4)
            try { $null = $rows.Fields.Item(0).Value }
            finally { $rows.Close() }
            $false
        } catch { (Get-ReadFailure $_).error -eq 3085 }
    } finally { $scratch.Close(); [IO.File]::Delete($path) }
}

function Read-QueryDescriptions($Db, $External, $Findings, $Locus) {
    $names = Get-SortedNames $Db.QueryDefs 'MaxQueries'
    $sources = [Collections.Generic.HashSet[string]]::new($script:OrdinalIgnoreCase)
    $sources.UnionWith($External)
    $sources.UnionWith($names)
    $queries = [Collections.Generic.List[object]]::new()
    $dependents = [Collections.Generic.Dictionary[string, Collections.Generic.List[int]]]::new($script:OrdinalIgnoreCase)
    $sqlBytes = 0L
    $skipped = 0L
    for ($i = 0; $i -lt $names.Length; $i++) {
        $name = $names[$i]
        $Locus.value = 'query entry ' + ($i + 1)
        if ($name.StartsWith('~', [StringComparison]::Ordinal)) {
            [void]$External.Add($name)
            $skipped++
            continue
        }
        try {
            [void](Read-Name $name)
            $definition = $Db.QueryDefs.Item($name)
            $code = [int]$definition.Type
            $kind = $script:QueryKinds[$code]
            $rawSql = $definition.SQL
            if ($null -eq $rawSql) { Stop-ValueRead 'emptyHandOver' }
            $connect = Read-Connection ([string]$definition.Connect)
        } catch {
            Add-ReadFailure $Findings ([ordered]@{ name = $name; objectKind = 'query' }) (Get-ReadFailure $_)
            [void]$External.Add($name)
            continue
        }
        $id = 'q' + ($queries.Count + 1).ToString('D4', $script:Invariant)
        $Locus.value = "query $id"
        $sql = Protect-Statement $rawSql $sources
        $sqlBytes += $script:Utf8.GetByteCount($sql.sql)
        if ($sqlBytes -gt $script:MaxOracleBytes) { Stop-Export 'The export exceeds the manifest byte limit.' }
        if ($null -ne $connect -or $kind -eq 'passThrough' -or $sql.replacements -gt 0) {
            [void]$External.Add($name)
        }
        if ($sql.replacements -gt 0) {
            $Findings.Add((New-Finding 'sourceRedacted' ([ordered]@{ query = $id; count = $sql.replacements })))
        }
        if ($null -eq $kind) {
            $Findings.Add((New-Finding 'unknownQueryKind' ([ordered]@{ query = $id; typeCode = $code })))
        }
        foreach ($source in $sql.names) {
            if (-not $dependents.ContainsKey($source)) { $dependents[$source] = [Collections.Generic.List[int]]::new() }
            $dependents[$source].Add($queries.Count)
        }
        $queries.Add(@{
            item = [ordered]@{
                id = $id; name = $name; hidden = $null; typeCode = $code; kind = $kind
                sql = $sql.sql; parameters = $null
                connection = $(if ($kind -eq 'passThrough') { $connect }); result = $null
            }
            fixedHeadings = $sql.fixedHeadings; reason = $null; failure = $null
        })
    }
    # One walk over reverse references also closes cycles without re-scanning their SQL.
    $queue = [Collections.Generic.Queue[string]]::new($External)
    while ($queue.Count -ne 0) {
        $source = $queue.Dequeue()
        if (-not $dependents.ContainsKey($source)) { continue }
        foreach ($index in $dependents[$source]) {
            $name = $queries[$index].item.name
            if ($External.Add($name)) { $queue.Enqueue($name) }
        }
    }
    @{ queries = $queries.ToArray(); skipped = $skipped }
}

function Open-IsolatedQueries($Engine, [string]$EngineCopy, [string]$Work) {
    $path = Join-Path $Work 'queries.accdb'
    [IO.File]::Copy($EngineCopy, $path)
    $copy = $Engine.OpenDatabase($path, $false, $false)
    try {
        foreach ($name in (Get-SortedNames $copy.QueryDefs 'MaxQueries')) {
            $query = $copy.QueryDefs.Item($name)
            if ([int]$query.Type -eq 112 -or $query.Connect) { $copy.QueryDefs.Delete($name) }
        }
        foreach ($name in (Get-SortedNames $copy.TableDefs 'MaxTables')) {
            if ($copy.TableDefs.Item($name).Connect) { $copy.TableDefs.Delete($name) }
        }
    } finally { $copy.Close() }
    $copy = $Engine.OpenDatabase($path, $false, $true)
    try {
        foreach ($query in $copy.QueryDefs) {
            if ([int]$query.Type -eq 112 -or $query.Connect) {
                Stop-Export 'The query copy still has an external query; no queries were run.'
            }
        }
        foreach ($table in $copy.TableDefs) {
            if ($table.Connect) { Stop-Export 'The query copy still has an external table; no queries were run.' }
        }
        return ,$copy
    } catch { $copy.Close(); throw }
}

function Get-QueryReason($Plan, $External, [bool]$Sandbox) {
    if (-not $Sandbox) { return 'engineNotSandboxed' }
    $kind = $Plan.item.kind
    if ($null -eq $kind) { return 'unknownKind' }
    if ($kind -eq 'passThrough') { return 'passThrough' }
    if ($External.Contains($Plan.item.name)) { return 'externalSource' }
    if ($kind -eq 'dataDefinition') { return 'dataDefinition' }
    if ($kind -in 'append', 'update', 'delete', 'makeTable') { return 'action' }
    if ($kind -eq 'crosstab' -and -not $Plan.fixedHeadings) { return 'crosstab' }
    return $null
}

function Read-QueryParameters($Definition, $Query, $Findings) {
    $parameters = [Collections.Generic.List[object]]::new()
    foreach ($parameter in $Definition.Parameters) {
        Assert-ExportLimit ($parameters.Count + 1) 'MaxParameters' 'A saved query exceeds the parameter limit.'
        $code = [int]$parameter.Type
        $name = Read-Name $parameter.Name
        $type = $script:ValueTypes[$code]
        if ($null -eq $type) {
            $Findings.Add((New-Finding 'unknownType' ([ordered]@{ query = $Query.id; field = $name; typeCode = $code })))
        }
        $parameters.Add([ordered]@{ name = $name; typeCode = $code; type = $type })
    }
    return ,$parameters.ToArray()
}

function Read-ResultColumns($Recordset) {
    $columns = [Collections.Generic.List[object]]::new()
    foreach ($field in $Recordset.Fields) {
        Assert-ExportLimit ($columns.Count + 1) 'MaxColumns' 'A query result exceeds the column limit.'
        $code = [int]$field.Type
        $precision = $null
        $scale = $null
        if ($code -eq 20) {
            $precision = Get-ReadProperty $field 'Precision'
            $scale = Get-ReadProperty $field 'Scale'
        }
        $name = Read-Name $field.Name
        $columns.Add(@{
            ordinal = $columns.Count
            schema = [ordered]@{
                name = $name; typeCode = $code; type = $script:ValueTypes[$code]
                scale = $(if ($null -ne $scale) { [int]$scale })
            }
            source = $(if ($FormsSources) {
                try { [ordered]@{ name = $name; type = $code; size = [int]$field.Size; precision = $precision; scale = $scale } }
                catch { $null }
            })
            supported = ($null -ne $script:ValueTypes[$code] -and
                ($code -ne 20 -or ($null -ne $scale -and $null -ne $precision -and [int]$precision -le 28)))
        })
    }
    return ,$columns.ToArray()
}

function Read-QueryResult($Definition, $Plan, [string]$Folder, [string]$Work, $Budget, $Findings,
    [long]$Limit = $script:MaxRows) {
    $query = $Plan.item
    $temporary = Join-Path $Work 'query.rows'
    try { $records = $Definition.OpenRecordset(4) }
    catch [System.DivideByZeroException] {
        $Plan.reason = 'failed'
        $Plan.failure = @{ cause = 'engineError'; error = $_.Exception.HResult }
        return
    }
    try {
        $columns = Read-ResultColumns $records
        if ($FormsSources) { $Plan.formsColumns = $columns }
        $supported = $true
        foreach ($column in $columns) {
            if ($column.supported) { continue }
            if ($null -eq $column.schema.type) {
                $Findings.Add((New-Finding 'unknownType' ([ordered]@{
                    query = $query.id; field = $column.schema.name; typeCode = $column.schema.typeCode
                })))
            }
            $supported = $false
        }
        if (-not $supported) { $Plan.reason = 'columnType'; return }

        $sizes = @{ rows = 0L; bytes = 0L; cells = @{} }
        $count = 0L
        $bytes = 0L
        $writer = [IO.StreamWriter]::new($temporary, $false, $script:Utf8)
        try {
            $writer.NewLine = "`n"
            while (-not $records.EOF) {
                $count++
                if ($count -gt $Limit) {
                    $Findings.Add((New-Finding 'resultTooLarge' ([ordered]@{ query = $query.id; count = $null; limit = $Limit })))
                    return
                }
                $row = Read-CanonicalRecord $records $columns ($count -eq 1) $null $null $null
                Add-SizeCounts $sizes $row
                $bytes += $row.bytes
                if ($sizes.rows -eq 0 -and $sizes.cells.Count -eq 0 -and $bytes -le $Budget.remaining) {
                    $writer.WriteLine($row.line)
                }
                $records.MoveNext()
            }
        } finally { $writer.Dispose() }
        if ($sizes.rows -ne 0 -or $sizes.cells.Count -ne 0) {
            Add-SizeFindings $Findings 'query' $query.id $sizes
            return
        }
        Test-PayloadBudget $Budget $bytes
        $queries = [IO.Directory]::CreateDirectory((Join-Path $Folder 'oracle\queries')).FullName
        $file = $query.id + '.rows'
        $path = Join-Path $queries $file
        [IO.File]::Move($temporary, $path)
        $Budget.remaining -= $bytes
        $query.result = [ordered]@{
            columns = @($columns | ForEach-Object { $_.schema })
            count = $count; file = ('queries/' + $file); sha256 = (Get-FileIdentity $path).sha256
        }
    } finally { $records.Close(); [IO.File]::Delete($temporary) }
}

function Write-ExportLog([string]$Path, [string]$Line) {
    [IO.File]::AppendAllText($Path, $Line + "`n", $script:Utf8)
    Write-ExportConsole $Line
}

function Write-ExportConsole([string]$Line) {
    $prefix = if ($script:IsWorker) { 'rfm: ' } else { '' }
    [Console]::Error.WriteLine($prefix + $Line)
}
function Add-FormsSource($Plan, $Budget) {
    Assert-ExportTime
    $id = 'query:' + $Plan.item.name.Replace('%', '%25').Replace('/', '%2F')
    $columns = @($Plan.formsColumns | ForEach-Object { $_.source })
    $entity = if ($columns.Count -and $null -notin $columns) { [ordered]@{ columns = $columns } } else {
        [ordered]@{ notJudged = $(if ($Plan.reason) { $Plan.reason } else { 'noFields' }); engineErrorNumber = $Plan.failure.error }
    }
    $json = ConvertTo-Json -InputObject ([ordered]@{ $id = $entity }) -Compress -Depth 5
    $Budget.formsBytes += $script:Utf8.GetByteCount($json) - 1
    if ($Budget.formsBytes -gt $script:MaxFormsSourceBytes) { Stop-Export 'The forms source record exceeds the byte limit.' }
    $Budget.forms.Add($json.Substring(1, $json.Length - 2))
}

function Read-Queries($Engine, $Descriptions, $External, [bool]$Sandbox, [string]$Folder,
    [string]$Work, [string]$EngineCopy, [string]$Log, $Budget, $Findings, $Locus) {
    $copy = $null
    $isolating = $null
    $Locus.value = 'query copy'
    if ($Sandbox -and $Descriptions.Length -gt 0) {
        try { $copy = Open-IsolatedQueries $Engine $EngineCopy $Work }
        catch { $isolating = Get-ReadFailure $_ }
    }
    $skips = [Collections.Generic.SortedDictionary[string, int]]::new($script:Ordinal)
    $attempts = 0
    try {
        foreach ($plan in $Descriptions) {
            $query = $plan.item
            $Locus.value = 'query ' + $query.id
            $plan.reason = Get-QueryReason $plan $External $Sandbox
            if ($Sandbox -and $null -ne $query.kind -and -not $External.Contains($query.name)) {
                if ($null -ne $isolating) {
                    if ($null -eq $plan.reason) {
                        $plan.reason = 'failed'
                        $plan.failure = $isolating
                    }
                } else {
                    try {
                        $definition = $copy.QueryDefs.Item($query.name)
                        $query.parameters = Read-QueryParameters $definition $query $Findings
                        if ($null -eq $plan.reason -and $query.parameters.Length -ne 0) { $plan.reason = 'parameters' }
                    } catch {
                        $failure = Get-ReadFailure $_
                        if ($null -eq $plan.reason) {
                            $plan.reason = 'failed'
                            $plan.failure = $failure
                        }
                    }
                }
            }
            if ($null -eq $plan.reason) { $attempts++ }
            else {
                if (-not $skips.ContainsKey($plan.reason)) { $skips.Add($plan.reason, 0) }
                $skips[$plan.reason]++
            }
        }
        $byReason = @($skips.GetEnumerator() | ForEach-Object { $_.Key + '=' + $_.Value }) -join ', '
        $report = "Query results planned: $attempts; skipped: " + ($Descriptions.Length - $attempts)
        if ($byReason) { $report += " ($byReason)" }
        Write-ExportLog $Log ($report + '.')
        foreach ($plan in $Descriptions) {
            $query = $plan.item
            $Locus.value = 'query ' + $query.id
            if ($null -eq $plan.reason) {
                try {
                    $definition = $copy.QueryDefs.Item($query.name)
                    Read-QueryResult $definition $plan $Folder $Work $Budget $Findings
                } catch { $plan.reason = 'failed'; $plan.failure = Get-ReadFailure $_ }
            }
            if ($FormsSources -and $plan.reason -eq 'parameters') {
                try { $plan.formsColumns = Read-ResultColumns ($copy.QueryDefs.Item($query.name)) }
                catch { [void](Get-ReadFailure $_) }
            }
            if ($FormsSources) { Add-FormsSource $plan $Budget }
            if ($null -ne $plan.reason) {
                $details = [ordered]@{ query = $query.id; reason = $plan.reason }
                if ($plan.reason -eq 'failed') {
                    $details.Add('cause', $plan.failure.cause)
                    $details.Add('error', $plan.failure.error)
                }
                $Findings.Add((New-Finding 'queryNotRun' $details))
            }
        }
    } finally { if ($null -ne $copy) { $copy.Close() } }
}

function Get-OrderedFindings($Findings) {
    $items = $Findings.ToArray()
    $keys = [string[]]::new($items.Length)
    for ($i = 0; $i -lt $items.Length; $i++) {
        $item = $items[$i]
        $subject = if ($item.Contains('table')) { $item.table }
            elseif ($item.Contains('query')) { $item.query }
            elseif ($item.Contains('name')) { $item.name }
            else { '' }
        $keys[$i] = $item.kind + [char]0 + $subject + [char]0 + $i.ToString('D10', $script:Invariant)
    }
    [Array]::Sort($keys, $items, [Collections.IComparer]$script:Ordinal)
    return ,$items
}

function Write-PrivateManifest([string]$Work, $Manifest, $Budget) {
    $path = Join-Path $Work 'engine-oracle.json'
    $writer = [IO.StreamWriter]::new($path, $false, $script:Utf8)
    try {
        Write-OracleValue $writer $Manifest
        $writer.Write("`n")
    } finally { $writer.Dispose() }
    $bytes = [IO.FileInfo]::new($path).Length
    if ($bytes -gt $script:MaxOracleBytes) { Stop-Export 'The export exceeds the manifest byte limit.' }
    Test-PayloadBudget $Budget $bytes
}

function Assert-UnlockedDatabase([string]$Path) {
    foreach ($extension in '.laccdb', '.ldb') {
        if ([IO.File]::Exists([IO.Path]::ChangeExtension($Path, $extension))) {
            Stop-Export 'The database has a lock file beside it. Close it before exporting.'
        }
    }
}

function Copy-EngineDatabase([string]$Source, [string]$Destination) {
    Assert-ExportTime
    Assert-UnlockedDatabase $Source
    $original = [IO.File]::Open($Source, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        Assert-ExportLimit $original.Length 'MaxDatabaseBytes' 'The source database exceeds the byte limit.'
        $copy = [IO.File]::Open($Destination, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        try { $original.CopyTo($copy) } finally { $copy.Dispose() }
        Assert-UnlockedDatabase $Source
    } finally { $original.Dispose() }
    Get-FileIdentity $Destination
}

function Test-ExportPathLink([string]$Path, [IO.FileAttributes]$Attributes) {
    if (($Attributes -band [IO.FileAttributes]::ReparsePoint) -eq 0) { return $false }
    try {
        if (-not ('RfmAccess.ExportPathTags' -as [type])) {
            Add-Type -ErrorAction Stop -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

namespace RfmAccess {
    public static class ExportPathTags {
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct FindData {
            public uint Attributes;
            public System.Runtime.InteropServices.ComTypes.FILETIME Creation, LastAccess, LastWrite;
            public uint SizeHigh, SizeLow, ReparseTag, Reserved;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string Name;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 14)] public string AlternateName;
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        private static extern IntPtr FindFirstFileW(string path, out FindData data);

        [DllImport("kernel32.dll")]
        private static extern bool FindClose(IntPtr handle);

        public static bool IsLinkOrUnreadable(string path) {
            const uint reparsePoint = 0x400u, nameSurrogate = 0x20000000u;
            FindData data;
            IntPtr handle = FindFirstFileW(path, out data);
            if (handle == new IntPtr(-1)) return true;
            try {
                return (data.Attributes & reparsePoint) == 0 || data.ReparseTag == 0 ||
                    (data.ReparseTag & nameSurrogate) != 0;
            } finally {
                FindClose(handle);
            }
        }
    }
}
'@
        }
    } catch {
        $script:ExportLinkCheckUnavailable = $true
        return $true
    }
    try { [RfmAccess.ExportPathTags]::IsLinkOrUnreadable($Path.TrimEnd('\')) }
    catch { $true }
}

function Test-PlainExportDirectory([IO.DirectoryInfo]$Directory) {
    $script:ExportLinkCheckUnavailable = $false
    $attributes = [IO.File]::GetAttributes($Directory.FullName)
    ($attributes -band [IO.FileAttributes]::Directory) -ne 0 -and
        -not (Test-ExportPathLink $Directory.FullName $attributes)
}

function Stop-ExportIfLinkCheckUnavailable([string]$Name) {
    if ($script:ExportLinkCheckUnavailable) {
        Stop-Export ("The $Name is a link or a synced folder, and its link check could not run because " +
            'Windows PowerShell could not compile its helper. Choose an output folder that is not synced.')
    }
}

function Test-ExportOutputAbsent([string]$Folder) {
    try { [void][IO.File]::GetAttributes($Folder) }
    catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] { return $true }
    catch { }
    $false
}

function Get-ExportRefusalLine([string]$Line, $Locus) {
    if (-not $Locus.workCreated) { return $Line }
    $target = if ($Locus.createdOut) { '<Out>' } else { '<Out>\.work' }
    $Line + ' If the export is ended from outside, or an interrupt leaves Access running, ' +
        "<Out>\.work can keep up to three database copies; delete $target after its processes have stopped."
}

function Write-ExportWorkRemovalWarning([string]$Folder, [bool]$CreatedOut) {
    $workPath = [IO.Path]::Combine($Folder, '.work')
    $target = if ($CreatedOut) { "'$Folder'" } else { 'it' }
    [Console]::Error.WriteLine("Could not remove '$workPath'. Delete $target after the export's processes have stopped.")
}

function Test-ExportAccessRunning([string]$Work) {
    $receipt = [IO.FileInfo]::new([IO.Path]::Combine($Work, 'access-process'))
    if (-not $receipt.Exists) { return $false }
    if ((Test-ExportPathLink $receipt.FullName $receipt.Attributes) -or $receipt.Length -gt 32) {
        return $true
    }
    if ([IO.File]::ReadAllText($receipt.FullName) -cnotmatch '\A([0-9]{1,10}) ([0-9]{1,19})\z') { return $true }
    $id = [int]$Matches[1]
    $started = [long]$Matches[2]
    try { $process = [Diagnostics.Process]::GetProcessById($id) }
    catch [ArgumentException] { return $false }
    try { -not $process.HasExited -and $process.StartTime.ToUniversalTime().Ticks -eq $started }
    finally { $process.Dispose() }
}

function Remove-ExportWork([string]$Folder, [string]$WorkId, [bool]$CreatedOut) {
    $workPath = [IO.Path]::Combine($Folder, '.work')
    $work = [IO.DirectoryInfo]::new($workPath)
    $claim = [IO.Path]::Combine($work.FullName, "owner-$WorkId")
    $owned = $false
    $unsafeEntry = $false
    for ($attempt = 0; $attempt -lt 5; $attempt++) {
        try {
            if ($work.Parent.FullName.TrimEnd('\') -ine $Folder.TrimEnd('\') -or
                -not (Test-PlainExportDirectory $work.Parent) -or
                -not (Test-PlainExportDirectory $work)) {
                $owned = $false
                break
            }
            if (-not [IO.File]::Exists($claim)) {
                if ($owned) { break }
                return $false
            }
            $owned = $true
            if (Test-ExportAccessRunning $work.FullName) {
                [Console]::Error.WriteLine('Access may still be running until the watchdog deadline.')
                break
            }
            # Scratch files are flat. Never recurse or read through a link.
            $entries = $work.GetFileSystemInfos()
            foreach ($entry in $entries) {
                if ((Test-ExportPathLink $entry.FullName $entry.Attributes) -or
                    ($entry.Attributes -band [IO.FileAttributes]::Directory) -ne 0) {
                    $unsafeEntry = $true
                    throw [InvalidOperationException]::new()
                }
            }
            foreach ($entry in $entries) {
                if ($entry.FullName -ine $claim) { [IO.File]::Delete($entry.FullName) }
            }
            [IO.File]::Delete($claim)
            [IO.Directory]::Delete($work.FullName)
            return $true
        } catch {
            $failure = $_.Exception.GetBaseException()
            if ($failure -is [IO.DirectoryNotFoundException] -or $failure -is [IO.FileNotFoundException]) {
                $work.Refresh()
                if (-not $work.Exists) { return $true }
            }
            if ($failure -isnot [IO.IOException]) { break }
            if ($attempt -lt 4) { [Threading.Thread]::Sleep(100) }
        }
    }
    if ($owned) {
        if ($unsafeEntry) {
            [Console]::Error.WriteLine("Could not remove '$workPath': it holds a link or a folder this export did not create, " +
                'so nothing more in it was deleted.')
        } else { Write-ExportWorkRemovalWarning $Folder $CreatedOut }
    }
    $false
}

function Complete-Export([int]$Status, [bool]$Clean, [string]$Folder, [bool]$InspectOnly) {
    if ($Status -ne 0) { return $Status }
    if (-not $Clean) { return 1 }
    if (-not $InspectOnly) {
        $manifest = [IO.Path]::Combine($Folder, 'oracle', 'oracle.json')
        if ($FormsSources) {
            [IO.File]::Move([IO.Path]::Combine($Folder, 'forms-sources.json.pending'), [IO.Path]::Combine($Folder, 'forms-sources.json'))
        }
        [IO.File]::Move("$manifest.pending", $manifest)
    }
    0
}

function Invoke-EngineExport($Engine, [string]$Source, [string]$Folder, $Locus) {
    $Locus.createdOut = Test-ExportOutputAbsent $Folder
    $folderInfo = [IO.Directory]::CreateDirectory($Folder)
    if (-not (Test-PlainExportDirectory $folderInfo)) {
        Stop-ExportIfLinkCheckUnavailable 'output folder'
        Stop-Export 'The output folder must be empty and must not be a link or junction.'
    }
    foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($Folder)) {
        Stop-Export 'The output folder must be empty and must not be a link or junction.'
    }
    $workInfo = New-Item -ItemType Directory -Path (Join-Path $Folder '.work')
    if (-not (Test-PlainExportDirectory $workInfo)) {
        Stop-ExportIfLinkCheckUnavailable 'work folder'
        Stop-Export 'The work folder must not be a link or junction.'
    }
    $work = $workInfo.FullName
    $claim = [IO.File]::Open((Join-Path $work "owner-$($Locus.workId)"), [IO.FileMode]::CreateNew)
    $Locus.workCreated = $true
    $claim.Dispose()
    $log = Join-Path $Folder 'export.log'
    $Locus.log = $log
    $engineCopy = Join-Path $work 'engine.accdb'
    $identity = Copy-EngineDatabase $Source $engineCopy
    $Locus.value = 'sandbox probe'
    $sandbox = Test-EngineSandbox $Engine $work
    $Locus.value = 'database'
    try {
        $db = $Engine.OpenDatabase($engineCopy, $false, $true)
    } catch {
        $failure = Get-ReadFailure $_
        if ($failure.error -eq 3031) { Stop-Export 'A password-protected database cannot be exported.' }
        Stop-Export ('The engine could not open the database (error ' + $failure.error + ').')
    }
    $findings = [Collections.Generic.List[object]]::new()
    $external = [Collections.Generic.HashSet[string]]::new($script:OrdinalIgnoreCase)
    $budget = @{ remaining = [long]$script:MaxBundleBytes }
    if ($FormsSources) { $budget.forms = [Collections.Generic.List[string]]::new(); $budget.formsBytes = 0L }
    try {
        $skippedMacros = 0L
        $macros = Read-Documents $db 'Scripts' $Locus ([ref]$skippedMacros)
        $hasAutoExec = 'AutoExec' -iin $macros
        if ($hasAutoExec -and -not $AllowAutoExec -and -not $EngineOnly) {
            $Locus.value = 'input'
            Stop-ExportAutoExec
        }
        $objects = Read-Tables $db $Folder $budget $findings $external $Locus
        $relationships = Read-Relationships $db $Locus
        $saved = Read-QueryDescriptions $db $external $findings $Locus
        $forms = Read-Documents $db 'Forms' $Locus
        $reports = Read-Documents $db 'Reports' $Locus
        $modules = Read-Documents $db 'Modules' $Locus
        $Locus.value = 'startup properties'
        $startForm = Get-ReadProperty $db 'StartupForm'
        $findings.Add((New-Finding 'startsWith' ([ordered]@{
            macro = $hasAutoExec
            form = ($null -ne $startForm -and $startForm -isnot [DBNull] -and [string]$startForm -ne '')
        })))
    } finally { $db.Close() }

    $skipped = $objects.skipped + $saved.skipped + $skippedMacros
    if ($skipped -gt 0) {
        $findings.Add((New-Finding 'systemObjectsSkipped' ([ordered]@{ count = $skipped })))
    }
    if ($objects.tables.Length -gt 0 -or $saved.queries.Length -gt 0) {
        $findings.Add((New-Finding 'hiddenNotRead' ([ordered]@{})))
    }
    Read-Queries $Engine $saved.queries $external $sandbox $Folder $work $engineCopy $log $budget $findings $Locus
    $Locus.value = 'engine manifest'
    $manifest = [ordered]@{
        format = 'rayfin-migrate/access-oracle'; version = 2; exporter = $script:ExporterVersion
        engine = [ordered]@{ version = [string]$Engine.Version; bits = ([IntPtr]::Size * 8) }
        database = $identity; package = $null
        tables = $objects.tables; links = $objects.links; relationships = $relationships
        queries = @($saved.queries | ForEach-Object { $_.item })
        forms = $forms; reports = $reports; macros = $macros; modules = $modules
        findings = (Get-OrderedFindings $findings); complete = $false
    }
    Write-ExportLog $log ('Engine phase finished: {0} tables; {1} queries; {2} findings.' -f
        $manifest.tables.Length, $manifest.queries.Length, $manifest.findings.Length)
    @{ folder = $Folder; work = $work; log = $log; database = $engineCopy
       manifest = $manifest; budget = $budget; findings = $findings }
}

function Get-WindowsPowerShell([bool]$Want64) {
    $system = if (-not [Environment]::Is64BitOperatingSystem -or ($Want64 -and [Environment]::Is64BitProcess)) {
        'System32'
    } elseif ($Want64) { 'Sysnative' }
    else { 'SysWOW64' }
    Join-Path $env:SystemRoot "$system\WindowsPowerShell\v1.0\powershell.exe"
}

function Format-ProcessArguments([string[]]$Arguments) {
    $quoted = foreach ($argument in $Arguments) {
        if ($argument.Contains('"')) { Stop-Export 'A process argument is not valid.' }
        '"' + ($argument -replace '(\\+)$', '$1$1') + '"'
    }
    $quoted -join ' '
}

function Invoke-ExportWorker([string]$Shell, [string]$Source, [string]$Folder, $Locus) {
    Assert-ExportTime
    $arguments = @('-NoLogo', '-NoProfile', '-NonInteractive', '-File', $PSCommandPath,
        '-Database', $Source, '-Out', $Folder, '-MaxRowsPerTable', [string]$MaxRowsPerTable,
        '-EngineProgId', $EngineProgId, '-TimeLimitSeconds', [string]$TimeLimitSeconds,
        '-DeadlineTicks', [string]$script:DeadlineTicks, '-WorkId', $Locus.workId)
    if ($EngineOnly) { $arguments += '-EngineOnly' }
    if ($FormsSources) { $arguments += '-FormsSources' }
    if ($AllowAutoExec) { $arguments += '-AllowAutoExec' }
    $info = [Diagnostics.ProcessStartInfo]::new($Shell, (Format-ProcessArguments $arguments))
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $worker = [Diagnostics.Process]::Start($info)
    $Locus.workerStopped = $false
    try {
        $streams = @($worker.StandardOutput.BaseStream, $worker.StandardError.BaseStream)
        $buffers = @([byte[]]::new(8192), [byte[]]::new(8192))
        $text = @('', '')
        $tasks = @($streams[0].ReadAsync($buffers[0], 0, $buffers[0].Length),
            $streams[1].ReadAsync($buffers[1], 0, $buffers[1].Length))
        $total = 0
        while ($null -ne $tasks[0] -or $null -ne $tasks[1]) {
            $wait = Get-TimeLeft 5000
            if ($wait -eq 0) { Assert-ExportTime }
            $pending = @($tasks | Where-Object { $null -ne $_ })
            [void][Threading.Tasks.Task]::WaitAny($pending, [Math]::Min($wait, 1000))
            for ($i = 0; $i -lt $streams.Length; $i++) {
                if ($null -eq $tasks[$i] -or -not $tasks[$i].IsCompleted) { continue }
                $count = $tasks[$i].GetAwaiter().GetResult()
                if ($count -eq 0) { $tasks[$i] = $null; continue }
                $total += $count
                Assert-ExportLimit $total 'MaxChildOutputBytes' 'Exporter subprocess output exceeds the byte limit.'
                $text[$i] += [Text.Encoding]::ASCII.GetString($buffers[$i], 0, $count)
                while (($end = $text[$i].IndexOf("`n")) -ge 0) {
                    $line = $text[$i].Substring(0, $end).TrimEnd("`r")
                    if ($line.StartsWith('rfm: ', [StringComparison]::Ordinal)) {
                        Write-ExportConsole ($line.Substring(5))
                    }
                    $text[$i] = $text[$i].Substring($end + 1)
                }
                $tasks[$i] = $streams[$i].ReadAsync($buffers[$i], 0, $buffers[$i].Length)
            }
        }
        if (-not $worker.WaitForExit((Get-TimeLeft 5000))) { Assert-ExportTime }
        $worker.ExitCode
    } finally {
        try {
            if (-not $worker.HasExited) {
                $worker.Kill()
                [void]$worker.WaitForExit(2000)
            }
        } catch { }
        finally {
            try { $Locus.workerStopped = $worker.HasExited } catch { }
            $worker.Dispose()
        }
    }
}

function Resolve-ExportOutputPath([string]$Path) {
    [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path))
}

function Invoke-Exporter($Locus) {
    if ($FormsSources -and $EngineOnly) { Stop-Export 'Do not combine -FormsSources with -EngineOnly.' }
    if (-not $Database -or -not $Out) {
        Stop-Export 'Specify -Database and -Out.'
    }
    if ($TimeLimitSeconds -lt 1) {
        Stop-Export 'The requested time limit must be positive.' 'timeLimit'
    }
    if ($script:IsWorker -ne [bool]$WorkId) { Stop-Export 'The worker arguments are incomplete.' }
    Assert-ExportLimit $TimeLimitSeconds 'MaxTimeLimitSeconds' 'The requested time limit exceeds the supported range.'
    $source = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Database)
    $folder = Resolve-ExportOutputPath $Out
    $extension = [IO.Path]::GetExtension($source)
    if ($extension -in '.accde', '.mde') { Stop-Export 'A compiled Access database cannot be exported.' }
    if ($extension -notin '.accdb', '.mdb' -or -not [IO.File]::Exists($source)) {
        Stop-Export 'Specify an existing .accdb or .mdb database.'
    }
    if (([IO.File]::GetAttributes($source) -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        Stop-Export 'The database must not be a filesystem link.'
    }
    Assert-UnlockedDatabase $source
    if (-not $script:IsWorker) {
        $Locus.createdOut = Test-ExportOutputAbsent $folder
        $script:DeadlineTicks = [Diagnostics.Stopwatch]::GetTimestamp() +
            [Diagnostics.Stopwatch]::Frequency * $TimeLimitSeconds
        $clean = $false
        try {
            $want64 = [Environment]::Is64BitProcess
            $shell = Get-WindowsPowerShell $want64
            $status = if ([IO.File]::Exists($shell)) { Invoke-ExportWorker $shell $source $folder $Locus } else { 3 }
            if ($status -eq 3 -and [Environment]::Is64BitOperatingSystem) {
                $shell = Get-WindowsPowerShell (-not $want64)
                if ([IO.File]::Exists($shell)) { $status = Invoke-ExportWorker $shell $source $folder $Locus }
            }
        } finally {
            if ($Locus.workerStopped) {
                $clean = Remove-ExportWork $folder $Locus.workId $Locus.createdOut
            } else {
                [Console]::Error.WriteLine('The export worker may still be running.')
                $work = [IO.Path]::Combine($folder, '.work')
                if ([IO.File]::Exists([IO.Path]::Combine($work, "owner-$($Locus.workId)"))) {
                    Write-ExportWorkRemovalWarning $folder $Locus.createdOut
                }
            }
        }
        if ($status -eq 3) {
            Stop-Export "No supported Access database engine was found (tried $EngineProgId). Install Microsoft Access or the Access Runtime."
        }
        return (Complete-Export $status $clean $folder $EngineOnly.IsPresent)
    }
    $engine = $null
    try {
        try { $engine = New-Object -ComObject $EngineProgId }
        catch { return 3 }
        $state = Invoke-EngineExport $engine $source $folder $Locus
    } finally {
        if ($null -ne $engine) { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($engine) }
    }
    if ($EngineOnly) {
        Write-PrivateManifest $state.work $state.manifest $state.budget
        [IO.File]::Move((Join-Path $state.work 'engine-oracle.json'), (Join-Path $folder 'engine-oracle.json'))
        Write-ExportLog $state.log 'No bundle was published.'
    } else {
        . (Join-Path $PSScriptRoot 'package.ps1')
        Complete-AccessExport $state $Locus
    }
    0
}

function Read-TableValues($Db, $Definition, $Table, [string]$Folder, $Budget, $Findings) {
    $id = $Table.id
    $source = Quote-AccessName $Table.name
    $columns = [Collections.Generic.List[object]]::new()
    $complex = [Collections.Generic.List[object]]::new()
    $supported = $true
    for ($i = 0; $i -lt $Table.fields.Length; $i++) {
        $field = $Table.fields[$i]
        if ($null -ne $field.complex) {
            $complex.Add(@{ ordinal = $i; schema = $field; parents = 0L; entries = 0L; failed = $false; countsFailed = $false
                lines = [Collections.Generic.List[string]]::new(); bytes = 0L })
        } elseif ($field.inRow) {
            $columns.Add(@{ ordinal = $i; schema = $field })
        } else {
            if ($null -eq $field.type) {
                $Findings.Add((New-Finding 'unknownType' ([ordered]@{ table = $id; field = $field.name; typeCode = $field.typeCode })))
            }
            $Findings.Add((New-Finding 'noCanonicalForm' ([ordered]@{ table = $id; field = $field.name; typeCode = $field.typeCode })))
            $supported = $false
        }
    }
    $count = Get-Count $Db "SELECT Count(*) FROM $source"
    if ($count -gt $MaxRowsPerTable) {
        $Findings.Add((New-Finding 'tableTooLarge' ([ordered]@{ table = $id; count = $count; limit = $MaxRowsPerTable })))
    }
    $export = $supported -and $count -le $MaxRowsPerTable
    if (-not $export -and $complex.Count -eq 0) { return }
    $primary = @($Table.indexes | Where-Object primary)
    $key = @(if ($primary.Count -eq 1) {
        foreach ($component in $primary[0].fields) {
            $Table.fields | Where-Object name -CEQ $component.name
        }
    })
    $attachmentBudget = @{ entries = 0L; bytes = 0L; remaining = $Budget.remaining }
    $payload = Join-Path $Folder '.work\attachment-file'

    $width = $columns.ToArray()
    $nulls = [long[]]::new($width.Length)
    $nonFinite = [long[]]::new($width.Length)
    $lines = [Collections.Generic.List[string]]::new()
    $hashes = [Collections.Generic.List[string]]::new()
    $sizes = @{ rows = 0L; bytes = 0L; cells = @{} }
    $bytes = 0L
    $seen = 0L
    $failure = $null
    $firstRow = $null
    $records = $Definition.OpenRecordset(4)
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        while (-not $records.EOF) {
            $seen++
            foreach ($child in $complex) {
                if ($child.schema.complex.kind -ceq 'attachment') {
                    Read-AttachmentField $records $key $child $payload $attachmentBudget $export
                    continue
                }
                if ($child.failed) { continue }
                try {
                    $entries = Get-ComplexCount (Read-CellValue $records.Fields.Item([int]$child.ordinal))
                    if ($entries -gt 0) { $child.parents++; $child.entries += $entries }
                } catch {
                    $readError = Get-ReadFailure $_
                    $child.failed = $true
                    if ($null -eq $failure) { $failure = $readError }
                }
            }
            if ($export -and $null -eq $failure) {
                try {
                    $row = Read-CanonicalRecord $records $width $false $hash $nulls $nonFinite
                    Add-SizeCounts $sizes $row
                    if ($null -eq $firstRow -or $script:Ordinal.Compare($row.hash, $firstRow.hash) -lt 0) {
                        $firstRow = @{ hash = $row.hash; bytes = $row.bytes; firstEscape = $row.firstEscape }
                    }
                    if ($sizes.rows -eq 0 -and $sizes.cells.Count -eq 0) {
                        $bytes += $row.bytes + 65
                        if ($bytes -le $Budget.remaining) {
                            $lines.Add($row.line)
                            $hashes.Add($row.hash)
                        } else {
                            $lines.Clear()
                            $hashes.Clear()
                        }
                    } else {
                        $lines.Clear()
                        $hashes.Clear()
                    }
                } catch { $failure = Get-ReadFailure $_ }
            }
            $records.MoveNext()
        }
    } catch {
        $failure = Get-ReadFailure $_
        foreach ($child in $complex) {
            $child.failed = $true
            $child.countsFailed = $true
            if ($child.schema.complex.kind -ceq 'attachment' -and !$child.schema.complex.attachmentFailure) {
                $child.schema.complex['attachmentFailure'] = [ordered]@{ cause = 'tableUnavailable' }
            }
        }
    } finally { $hash.Dispose(); $records.Close() }

    foreach ($child in $complex) {
        if ($child.countsFailed -or ($child.failed -and $child.schema.complex.kind -cne 'attachment')) { continue }
        $child.schema.complex.parentRows = $child.parents
        $child.schema.complex.entries = $child.entries
        $Findings.Add((New-Finding 'complexField' ([ordered]@{
            table = $id; field = $child.schema.name; complexKind = $child.schema.complex.kind
            parentRows = $child.parents; entries = $child.entries
        })))
    }
    if ($null -ne $failure) {
        $Findings.Add((New-Finding 'readFailed' ([ordered]@{ table = $id; cause = $failure.cause; error = $failure.error })))
    } elseif ($export) {
        if ($seen -ne $count) { Stop-ValueRead 'nullCountDisagrees' }
        for ($i = 0; $i -lt $width.Length; $i++) {
            $field = $width[$i].schema
            $name = Quote-AccessName $field.name
            if ((Get-Count $Db "SELECT Count(*) FROM $source WHERE $name Is Null") -ne $nulls[$i]) {
                Stop-ValueRead 'nullCountDisagrees'
            }
            if ($nonFinite[$i] -gt 0) {
                $Findings.Add((New-Finding 'notFinite' ([ordered]@{ table = $id; field = $field.name; count = $nonFinite[$i] })))
            }
            if ($field.typeCode -eq 8) {
                $millis = "CDbl(IIf($name Is Null, 0, $name)) * 86400000"
                $finer = Get-Count $Db "SELECT Count(*) FROM $source WHERE Abs($millis - Round($millis, 0)) > 0.01"
                if ($finer -gt 0) {
                    $Findings.Add((New-Finding 'finerThanMillisecond' ([ordered]@{ table = $id; field = $field.name; count = $finer })))
                }
            }
        }
        if ($null -ne $firstRow) { Add-FirstEscapeSize $sizes $firstRow }
        if ($sizes.rows -eq 0 -and $sizes.cells.Count -eq 0) {
            Test-PayloadBudget $Budget $bytes
            $Table.rows = Save-TableRows $Table $Folder $lines $hashes $bytes $Budget
        }
        Add-SizeFindings $Findings 'table' $id $sizes
    }
    if ($null -ne $Table.rows) {
        foreach ($child in $complex) {
            if ($child.failed -or $child.schema.complex.kind -cne 'attachment') { continue }
            if ($child.bytes -gt $Budget.remaining -or $child.lines.Count -ne $count) {
                $child.schema.complex['attachmentFailure'] = [ordered]@{ cause = 'attachmentLimit' }
                continue
            }
            $file = "tables/$id-a$($child.ordinal + 1).jsonl"
            $path = Join-Path $Folder ("oracle/" + $file)
            $sorted = $child.lines.ToArray()
            [Array]::Sort($sorted, [Collections.IComparer]$script:Ordinal)
            Write-Lines $path $sorted
            $Budget.remaining -= $child.bytes
            $child.schema.complex['attachment'] = [ordered]@{ file = $file; sha256 = (Get-FileIdentity $path).sha256 }
        }
    }
}

if ($MyInvocation.InvocationName -ne '.') {
    $ErrorActionPreference = 'Stop'
    $locus = @{ value = 'input'; log = $null; workerStopped = $true; createdOut = $false; workCreated = $false
        workId = if ($script:IsWorker) { $WorkId } else { [Guid]::NewGuid().ToString('N') } }
    try { exit (Invoke-Exporter $locus) }
    catch {
        $message = 'The exporter could not finish this phase.'
        $kind = ''
        $limit = ''
        $exitCode = 1
        for ($exception = $_.Exception; $null -ne $exception; $exception = $exception.InnerException) {
            if ($exception.Data.Contains('AccessRefusal')) {
                $message = $exception.Message
                $kind = [string]$exception.Data['AccessRefusalKind']
                $limit = [string]$exception.Data['AccessRefusalLimit']
                $exitCode = 2
                break
            }
            if ($exception -is [Text.EncoderFallbackException]) {
                $message = 'A name or an expression is not valid Unicode.'
                $exitCode = 2
                break
            }
        }
        $label = if ($limit) { "Refused [$kind limit=$limit]" }
            elseif ($kind) { "Refused [$kind]" } else { 'Refused' }
        $line = Get-ExportRefusalLine "$label at $($locus.value): $message" $locus
        if ($null -ne $locus.log) {
            try { Write-ExportLog $locus.log $line }
            catch { Write-ExportConsole $line }
        } else { Write-ExportConsole $line }
        exit $exitCode
    }
}
