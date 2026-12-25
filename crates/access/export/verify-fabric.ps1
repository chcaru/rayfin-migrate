#requires -Version 7.6
[CmdletBinding(DefaultParameterSetName='Verify')]
param(
    [Parameter(Mandatory, ParameterSetName='Verify')][string]$CasesFile,
    [Parameter(Mandatory, ParameterSetName='Verify')][string]$DacHost,
    [Parameter(Mandatory, ParameterSetName='Verify')]
    [Parameter(Mandatory, ParameterSetName='Observe')][string]$ReceiptDirectory,
    [Parameter(ParameterSetName='Verify')]
    [Parameter(Mandatory, ParameterSetName='Observe')][string]$WorkspaceFile,
    [string]$AzProgram = 'az',
    [string[]]$AzPrefix = @(),
    [Parameter(ParameterSetName='Verify')][ValidateRange(60, 1200)][int]$WorkSeconds = 900,
    [Parameter(ParameterSetName='Verify')][switch]$Live,
    [Parameter(ParameterSetName='Verify')][switch]$SyntheticChecks,
    [Parameter(ParameterSetName='Verify')][string]$QueryCli,
    [Parameter(Mandatory, ParameterSetName='Observe')][switch]$Observe,
    [Parameter(Mandatory, ParameterSetName='Library')][switch]$Library
)

. (Join-Path $PSScriptRoot 'fabric\requests.ps1')

$script:ScratchPrefix = 'rfm_access_readback_'

function Read-Json([string]$Path) { Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json }

function Write-Receipt([string]$Path, $Value) {
    $next = "$Path.new"
    ConvertTo-Json -InputObject $Value -Depth 20 | Set-Content -LiteralPath $next -Encoding utf8NoBOM
    [IO.File]::Move($next, $Path, $true)
}

function Read-AttachmentHashes([string]$Path, [string]$Digest, [long]$Count) {
    if ((Get-FileHash -LiteralPath $Path -ErrorAction Stop).Hash -ine $Digest) {
        throw 'Attachment export does not match the manifest.'
    }
    $hashes = @(foreach ($line in [IO.File]::ReadLines($Path)) {
        $parent = ConvertFrom-Json -InputObject $line -ErrorAction Stop
        foreach ($file in $parent.files) {
            if ($file.rowSha256 -cnotmatch '^[0-9a-f]{64}$' -or
                $file.sha256 -cnotmatch '^[0-9a-f]{64}$' -or $null -eq $file.byteLength) {
                throw 'An attachment is missing exporter evidence.'
            }
            $file.rowSha256
        }
    })
    if ($hashes.Count -ne $Count) { throw 'Exporter attachment count does not match the manifest.' }
    $hashes
}

function Read-Case($Entry, [string]$Root) {
    if ($Entry.name -cnotmatch '^[a-z][a-z0-9-]{0,30}$') { throw 'Invalid case label.' }
    $bundle = [IO.Path]::GetFullPath($Entry.bundle, $Root)
    $oracle = Read-Json (Join-Path $bundle 'oracle\oracle.json')
    $report = Read-Json ([IO.Path]::GetFullPath($Entry.report, $Root))
    $dacpac = [IO.Path]::GetFullPath($Entry.dacpac, $Root)
    if (!$oracle.complete -or !$report.published -or $report.counts.undescribedTables -ne 0 -or
        @($report.tables).Count -ne @($oracle.tables).Count -or !(Test-Path -LiteralPath $dacpac -PathType Leaf)) {
        throw "Incomplete readback inputs for $($Entry.name)."
    }
    $tables = [Collections.Generic.List[object]]::new()
    $ids = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($t in $report.tables) {
        if ($t.id -cnotmatch '^t[0-9]{4,}$' -or !$ids.Add($t.id)) { throw 'Invalid or duplicate table id.' }
        $src = @($oracle.tables | Where-Object { $_.id -ceq $t.id -and $_.name -ceq $t.name })
        if ($src.Count -ne 1) { throw 'Report table is not uniquely bound to the export.' }
        $hashes = @()
        if ($t.carried) {
            $file = Join-Path $bundle "oracle\tables\$($t.id).hashes"
            if ($null -eq $src[0].rows -or (Get-FileHash -LiteralPath $file).Hash -ine $src[0].rows.hashesSha256) {
                throw 'Exporter hash file does not match the manifest.'
            }
            $hashes = @(Get-Content -LiteralPath $file)
            if ($hashes.Count -ne $src[0].rows.count -or $hashes.Count -ne $t.rowsProved -or
                @($hashes | Where-Object { $_ -cnotmatch '^[0-9a-f]{64}$' }).Count) {
                throw 'Export and report disagree on the carried rows.'
            }
        }
        $tables.Add([pscustomobject]@{
            name=$t.name; id=$t.id; carried=$t.carried; hashes=$hashes
            sourceRows=$src[0].rows.count; reasons=$t.reasons
        })
        if ($t.carried) {
            $fields = @($src[0].fields | Where-Object { $_.typeCode -eq 101 })
            if ($fields.Count -ne @($t.attachments | Where-Object { $null -ne $_ }).Count) {
                throw 'Report does not account for all carried attachment fields.'
            }
            foreach ($child in $t.attachments) {
                $field = @($fields | Where-Object name -CEQ $child.field)
                $ordinal = if ($field.Count -eq 1) { [Array]::IndexOf($src[0].fields, $field[0]) + 1 }
                $id = "$($t.id)-a$ordinal"
                $part = "tables/$id.jsonl"
                if (!$ordinal -or $child.id -cne $id -or !$ids.Add($id) -or
                    $child.name -cne "$($t.name)__$($child.field)__attachments" -or
                    $field[0].complex.attachment.file -cne $part -or
                    $child.rowsProved -ne $field[0].complex.entries) {
                    throw 'Attachment readback inputs do not match the proved export.'
                }
                $expected = @(Read-AttachmentHashes (Join-Path $bundle "oracle/$part") `
                    $field[0].complex.attachment.sha256 $field[0].complex.entries)
                $tables.Add([pscustomobject]@{
                    name=$child.name; id=$id; carried=$true; hashes=$expected
                    sourceRows=$field[0].complex.entries; reasons=@()
                })
            }
        }
    }
    $queries = @(Read-QueryCases $Entry $bundle $oracle $report)
    [pscustomobject]@{ name=$Entry.name; tables=$tables.ToArray(); queries=$queries; dacpac=$dacpac }
}

function Read-QueryCases($Entry, [string]$Bundle, $Oracle, $Report) {
    $carried = @($Report.queries | Where-Object live -CEQ 'pending')
    $hasSavedQueries = $Oracle.queries.Count -gt 0 -or @($Oracle.findings | Where-Object {
        $_.kind -ceq 'readFailed' -and $_.objectKind -ceq 'query'
    }).Count -gt 0
    if (!$hasSavedQueries -and !$carried.Count -and $null -eq $Entry.expectedQueries -and
        $null -eq $Entry.expectedQueryRows -and $null -eq $Entry.expectedQueryIds) { return }
    $errorText = 'Query readback inventory differs from the frozen acceptance counts or IDs.'
    $viewCount = $Entry.expectedQueries
    $rowCount = $Entry.expectedQueryRows
    $frozenIds = $Entry.expectedQueryIds
    if (($viewCount -isnot [int] -and $viewCount -isnot [long]) -or
        ($rowCount -isnot [int] -and $rowCount -isnot [long]) -or
        $carried.Count -ne $viewCount -or $rowCount -lt 0 -or
        ($null -ne $frozenIds -and $frozenIds -isnot [array])) {
        throw $errorText
    }
    if (!$viewCount) {
        if ($rowCount -ne 0 -or $frozenIds.Count -ne 0) { throw $errorText }
        return
    }
    $ids = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($id in $frozenIds) {
        if ($id -isnot [string] -or $id -cnotmatch '^q[0-9]{4,}$' -or !$ids.Add($id)) { throw $errorText }
    }
    if ($ids.Count -ne $viewCount) { throw $errorText }
    foreach ($q in $carried) {
        if (!$ids.Remove($q.id)) { throw $errorText }
    }
    if (!$QueryCli) { throw 'Provide -QueryCli for verified DAO query hashes.' }
    $requested = @($carried.id)
    $json = & $QueryCli access query-hashes $Bundle @requested
    if ($LASTEXITCODE -ne 0) { throw 'The verified DAO query hashes could not be read.' }
    $bags = ($json -join "`n") | ConvertFrom-Json -NoEnumerate
    $total = 0L
    foreach ($q in $carried) {
        $sources = @($Oracle.queries | Where-Object { $_.id -ceq $q.id -and $_.name -ceq $q.name })
        $tables = @($Oracle.tables | Where-Object id -CEQ $q.source)
        $joined = $q.proof -ceq 'offlineJoinEvaluation'
        if ($sources.Count -ne 1 -or (!$joined -and $tables.Count -ne 1) -or $null -eq $sources[0].result -or
            [long]$q.rows -ne $sources[0].result.count) { throw 'Query is not bound to the export.' }
        if ($joined -and ($q.source -or $q.columns.Count -ne $sources[0].result.columns.Count)) {
            throw 'Query is not bound to the export.'
        }
        $hashes = @(foreach ($tuple in $bags) {
            if ($tuple[0] -ceq $q.id) {
                if ($tuple[2] -lt 1 -or $tuple[2] -gt $sources[0].result.count) { throw 'Invalid query occurrence count.' }
                for ($i = 0; $i -lt $tuple[2]; $i++) { $tuple[1] }
            }
        })
        if ($hashes.Count -ne $sources[0].result.count) { throw 'DAO query evidence is missing.' }
        $total += $hashes.Count
        $columns = @(for ($n = 0; $n -lt $sources[0].result.columns.Count; $n++) {
            $col = $sources[0].result.columns[$n]
            $source = $tables
            $fieldName = $col.name
            if ($joined) {
                $slot = $q.columns[$n]
                $source = @($Oracle.tables | Where-Object id -CEQ $slot.table)
                if ($source.Count -ne 1 -or
                    ($null -ne $slot.alias -and $slot.alias -cne $col.name) -or
                    ($null -eq $slot.alias -and $slot.field -cne $col.name)) { throw 'Result field differs from the export.' }
                $fieldName = $slot.field
            }
            $field = @($source[0].fields | Where-Object name -CEQ $fieldName)
            if ($field.Count -ne 1 -or $field[0].type -cne $col.type -or
                $field[0].typeCode -ne $col.typeCode) { throw 'Result field differs from the export.' }
            $type = switch -CaseSensitive ($col.type) {
                'integer' { 'smallint' }
                'longInteger' { 'int' }
                'currency' { 'decimal(19,4)' }
                'dateTime' { 'datetime2(3)' }
                'text' { "nvarchar($($field[0].size))" }
                'longText' { 'nvarchar(max)' }
                default { throw 'Unexpected DAO query column type.' }
            }
            "$($col.name)|$type"
        })
        [pscustomobject]@{ name=$q.name; id=$q.id; columns=$columns; hashes=$hashes; countsOnly=[bool]$Entry.countsOnly }
    }
    if ($total -ne $Entry.expectedQueryRows) { throw 'Query readback row count differs from the prediction.' }
}

function Compare-Hashes([string[]]$Expected, [string[]]$Actual) {
    $delta = [Collections.Generic.Dictionary[string,int]]::new([StringComparer]::Ordinal)
    foreach ($h in $Expected) {
        if (!$delta.ContainsKey($h)) { $delta[$h] = 0 }
        $delta[$h]++
    }
    foreach ($h in $Actual) {
        if ($h -cnotmatch '^[0-9a-f]{64}$') { throw 'SQL returned an invalid row hash.' }
        if (!$delta.ContainsKey($h)) { $delta[$h] = 0 }
        $delta[$h]--
    }
    @(foreach ($h in ($delta.Keys | Sort-Object -CaseSensitive)) {
        if ($delta[$h]) { [pscustomobject]@{ hash=$h; missing=$delta[$h] } }
    })
}

function Sql-Name([string]$Name) { '[' + $Name.Replace(']', ']]') + ']' }

function Read-Sql($Connection, $Transaction, [string]$Sql, [Threading.CancellationToken]$Cancellation) {
    $cmd = $Connection.CreateCommand()
    try {
        $cmd.Transaction = $Transaction
        $cmd.CommandTimeout = 10
        $cmd.CommandText = $Sql
        $reader = $cmd.ExecuteReaderAsync($Cancellation).GetAwaiter().GetResult()
        try { while ($reader.ReadAsync($Cancellation).GetAwaiter().GetResult()) { $reader.GetValue(0) } }
        finally { $reader.Dispose() }
    } finally { $cmd.Dispose() }
}

function Read-SqlChecked($Run, $Connection, $Transaction, [string]$Site, [string]$Sql, [switch]$Mutation) {
    $method = if ($Mutation) { 'EXECUTE' } else { 'READ' }
    Invoke-SqlRequest $Run $Site $method $Connection.DataSource {
        param($attempt)
        if ($attempt -gt 1) {
            $Connection.Close()
            Open-ReadbackConnection $Run $Connection
        }
        Read-Sql $Connection $Transaction $Sql $Run.Cancellation
    } -RetryRead:(!$Mutation -and !$Transaction)
}

function Compare-Tables($Case, [scriptblock]$Read) {
    $catalog = @(& $Read "SELECT CASE WHEN schema_id=SCHEMA_ID('dbo') THEN name END FROM sys.tables WHERE is_ms_shipped=0")
    $views = @(& $Read 'SELECT QUOTENAME(SCHEMA_NAME(schema_id)) + ''.'' + QUOTENAME(name) FROM sys.views WHERE is_ms_shipped = 0')
    $wanted = @($Case.tables | Where-Object carried)
    $names = @($wanted | ForEach-Object name)
    $checkViews = @($wanted | ForEach-Object { '[rfm_check].' + (Sql-Name $_.id) })
    $extra = @($catalog | Where-Object { $_ -cnotin $names })
    $queryViews = @(foreach ($q in $Case.queries) { '[rfm_query].' + (Sql-Name $q.name); '[rfm_check].' + (Sql-Name $q.id) })
    $extraViews = @($views | Where-Object { $_ -cnotin $checkViews -and $_ -cnotin $queryViews })
    $checks = @(foreach ($t in $Case.tables) {
        $present = $t.name -cin $catalog
        $checkView = '[rfm_check].' + (Sql-Name $t.id)
        $view = $checkView -cin $views
        if (!$t.carried -or !$present -or !$view) {
            [pscustomobject]@{
                name=$t.name; id=$t.id; carried=$t.carried; sourceRows=$t.sourceRows; reasons=$t.reasons
                present=$present; view=$view; matched=(!$t.carried -and !$present -and !$view)
            }
            continue
        }
        $sqlCount = @(& $Read ('SELECT COUNT(*) FROM [dbo].' + (Sql-Name $t.name)))
        if ($sqlCount.Count -ne 1 -or $sqlCount[0] -is [DBNull]) { throw 'SQL did not return a row count.' }
        $hashes = @(& $Read "SELECT [h] FROM $checkView")
        $diff = @(Compare-Hashes $t.hashes $hashes)
        $missing = [int]($diff | Where-Object missing -gt 0 | Measure-Object missing -Sum).Sum
        [pscustomobject]@{
            name=$t.name; id=$t.id; carried=$true; sourceRows=$t.sourceRows; sqlRows=$sqlCount[0]
            matchedHashes=($t.hashes.Count - $missing); differences=$diff
            matched=($sqlCount[0] -eq $t.hashes.Count -and $diff.Count -eq 0)
        }
    })
    $queries = @(foreach ($q in $Case.queries) {
        try { Compare-Query $q $views $Read }
        catch { if ($q.countsOnly) { throw 'Query catalog or hash read failed.' }; throw }
    })
    if (@($Case.queries | Where-Object countsOnly).Count) {
        $extraViews = @($extraViews | ForEach-Object { 'unexpectedView' })
        $extra = @($extra | ForEach-Object { 'unexpectedTable' })
        $checks = @($checks | Select-Object carried, matched, sourceRows, sqlRows, matchedHashes)
    }
    [pscustomobject]@{
        matched=(!$extra.Count -and !$extraViews.Count -and !@(($checks + $queries) | Where-Object { !$_.matched }).Count)
        tables=$checks; unexpectedTables=$extra; unexpectedViews=$extraViews
        queries=$queries
    }
}

function Compare-Query($Query, [string[]]$Views, [scriptblock]$Read) {
    $view = '[rfm_query].' + (Sql-Name $Query.name)
    $check = '[rfm_check].' + (Sql-Name $Query.id)
    $matched = $false
    if ($view -cin $Views -and $check -cin $Views) {
        $literal = $view.Replace("'", "''")
        $columns = @(& $Read @"
SELECT CONCAT(c.name,'|',t.name,CASE t.name
 WHEN 'nvarchar' THEN CONCAT('(',CASE c.max_length WHEN -1 THEN 'max' ELSE CONVERT(varchar(8),c.max_length/2) END,')')
 WHEN 'decimal' THEN CONCAT('(',c.precision,',',c.scale,')')
 WHEN 'datetime2' THEN CONCAT('(',c.scale,')') ELSE '' END)
FROM sys.columns c JOIN sys.types t ON c.user_type_id=t.user_type_id
WHERE c.object_id=OBJECT_ID(N'$literal','V') ORDER BY c.column_id
"@)
        if (($columns.Count -eq $Query.columns.Count) -and
            !(Compare-Object $columns $Query.columns -CaseSensitive -SyncWindow 0)) {
            $limit = $Query.hashes.Count + 1
            $actual = @(& $Read "SELECT TOP ($limit) [h] FROM $check")
            $matched = $actual.Count -eq $Query.hashes.Count -and !(Compare-Hashes $Query.hashes $actual)
        }
    }
    $result = @{ matched=$matched; sourceRows=$Query.hashes.Count; schemaOnly=($Query.hashes.Count -eq 0) }
    if (!$Query.countsOnly) { $result.name=$Query.name; $result.id=$Query.id }
    [pscustomobject]$result
}

function Assert-FabricUrl($Run, [string]$Value, [string]$CallSite, [uri]$From) {
    $uri = $null
    $absolute = [uri]::TryCreate($Value, [UriKind]::Absolute, [ref]$uri)
    $parts = [regex]::Match($Value, '\A(?:(?<scheme>[A-Za-z][A-Za-z0-9+.-]*):)?//(?<authority>[^/?#]*)(?<path>/[^?#]*)?')
    $path = if ($parts.Success) { $parts.Groups['path'].Value } else { ($Value -split '[?#]', 2)[0] }
    $hostName = if ($absolute) { $uri.IdnHost }
    $apiHost = 'api.fabric.microsoft.com'
    $guid = $script:RequestGuid
    $operation = $CallSite -ceq 'operationLocation'
    $expectedList = ([uri]$Run.Base).AbsolutePath + '/sqlDatabases'
    $failed = if (!$absolute -or !$parts.Groups['scheme'].Success -or $Value -match '[\x00-\x20\x7f\\]') { 'absoluteUrl' }
        elseif ($uri.Scheme -cne 'https') { 'scheme' }
        elseif ($hostName -cne $apiHost -and $hostName -cnotmatch
            '^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+(?:fabric\.microsoft\.com|analysis\.windows\.net)$') { 'host' }
        # A regional response cannot authorize another regional destination, even itself.
        elseif ($hostName -cne $apiHost -and (!$From -or $From.IdnHost -cne $apiHost)) { 'origin' }
        elseif (!$uri.IsDefaultPort) { 'port' }
        elseif ($uri.UserInfo -or $parts.Groups['authority'].Value.Contains('@')) { 'userInfo' }
        elseif ($Value.Contains('#')) { 'fragment' }
        elseif ($path -cne $uri.AbsolutePath -or
            ($operation -and $path -cnotmatch "\A/(?:v1/)?operations/$guid(?:/result)?\z") -or
            (!$operation -and $path -cne $expectedList)) { 'path' }
        elseif ($operation -and $Value.Contains('?')) { 'query' }
    if ($failed -or $Run.Observe) {
        $shape = Get-RequestPath $path
        $observedHost = if ($absolute -and $parts.Groups['scheme'].Success) { $hostName }
            elseif ($parts.Groups['authority'].Value -match '(?:\A|@)([a-zA-Z0-9.-]+)(?::[0-9]+)?\z') { $Matches[1] }
        $safeHost = Get-RequestHost $observedHost
        $receipt = & $Run.UrlJournal ([ordered]@{
            callSite=$CallSite; failedTest=$failed
            scheme=$parts.Groups['scheme'].Value.ToLowerInvariant(); host=$safeHost; path=$shape
        })
        if ($failed) { throw "Fabric URL refused. See private receipt: $receipt" }
    }
    $Uri.AbsoluteUri
}

function Get-Items($Run) {
    $uri = "$($Run.Base)/sqlDatabases"
    for ($page = 0; $uri -and $page -lt 100; $page++) {
        $site = if ($page) { 'listContinuation' } else { 'listItems' }
        $body = (Invoke-FabricRequest $Run $site GET $uri @(200) -JsonStatus @(200)).Json
        if ($body.value -isnot [array]) { throw 'Fabric listing did not return an item array.' }
        $body.value | Where-Object { $null -ne $_ }
        $uri = if ($body.continuationUri) { Assert-FabricUrl $Run $body.continuationUri listContinuation $uri }
    }
    if ($uri) { throw 'Fabric listing exceeded the page bound.' }
}

function Resolve-Item($Run, [string]$Name) {
    $matches = @(Get-Items $Run | Where-Object displayName -ceq $Name)
    if ($matches.Count -gt 1) { throw 'Fabric create correlation is ambiguous.' }
    if ($matches.Count) {
        $id = [guid]::Parse($matches[0].id).ToString()
        $Run.Owned[$Name] = $id
        & $Run.Journal $Run
        return $id
    }
}

function New-ScratchItem($Run, [string]$Name) {
    if (@(Get-Items $Run | Where-Object displayName -ceq $Name).Count) { throw 'Scratch name already exists.' }
    $Run.Pending.Add($Name)
    & $Run.Journal $Run
    $create = "$($Run.Base)/sqlDatabases"
    try {
        if ($Run.Control) { $Run.Control.CreateInFlight = $true }
        try { $response = Invoke-FabricRequest $Run createItem POST $create @(201,202) @{ displayName=$Name } -JsonStatus @(201) }
        finally { if ($Run.Control) { $Run.Control.CreateInFlight = $false } }
    }
    catch {
        $createError = $_
        if ($createError.Exception.Data['status'] -in 400,401,403,404,409,429) {
            [void]$Run.Pending.Remove($Name)
            & $Run.Journal $Run
        }
        # Reconcile a lost create response without sending a second POST.
        if ($createError.Exception.Data['ambiguous'] -and $createError.Exception.Data['retryDelay']) {
            try {
                for ($poll = 0; $poll -lt 12; $poll++) {
                    $id = Resolve-Item $Run $Name
                    if ($id) { return $id }
                    & $Run.Delay
                }
            } catch { throw $createError }
        }
        throw $createError
    }
    if ($Run.Observe) { & $Run.CreateJournal $response.StatusCode }
    $operation = $null
    if ($response.StatusCode -eq 202) {
        $location = Assert-FabricUrl $Run ($response.Headers.Location | Select-Object -First 1) operationLocation $create
        # List correlation supplies the owned ID; observation needs no operation request.
        if (!$Run.Observe -and $location -cnotmatch '/result$') { $operation = $location }
    } else {
        $body = $response.Json
        if ($body.displayName -ceq $Name -and $body.id) {
            $Run.Owned[$Name] = [guid]::Parse($body.id).ToString()
            & $Run.Journal $Run
            return $Run.Owned[$Name]
        }
    }
    for ($poll = 0; $poll -lt 30; $poll++) {
        if ($operation) {
            $op = Invoke-FabricRequest $Run pollOperation GET $operation @(200,202,404) -JsonStatus @(200)
            if ($op.StatusCode -eq 200) {
                $state = $op.Json.status
                if ($state -in 'Failed','Canceled','Cancelled') { throw "Fabric create operation $state." }
                if ($state -eq 'Succeeded') { $operation = $null }
            }
        }
        if (!$operation) {
            $id = Resolve-Item $Run $Name
            if ($id) { return $id }
        }
        & $Run.Delay
    }
    throw 'Fabric create did not settle within the polling bound.'
}

function Invoke-OwnedDelete($Run, [guid]$Id, $DeleteReceipt, [string]$Mode, [int]$Attempt) {
    $Hard = $Mode -ceq 'hard'
    $uri = if ($Hard) { "$($Run.Base)/items/${Id}?hardDelete=true" }
        else { "$($Run.Base)/sqlDatabases/$Id" }
    $call = [ordered]@{ id=$Id.ToString(); hardDelete=$Hard; mode=$Mode; status=$null; operation=$null }
    $DeleteReceipt.Add($call)
    $failure = $null
    try {
        $rejectCodes = if ($Hard) { $script:PermanentPlainDeleteCodes }
        $response = Invoke-FabricRequest $Run deleteItem DELETE $uri @(200,202,204,404) `
            -FirstAttempt $Attempt -RejectCodes $rejectCodes
        $call.status = $response.StatusCode
        $headers = $response.Headers
    } catch {
        $failure = $_
        $call.status = $_.Exception.Data['status']
        $headers = $_.Exception.Data['headers']
        $_.Exception.Data['deleteRequestFailed'] = $true
    }
    $location = if ($headers) { $headers['Location'] | Select-Object -First 1 }
    $operation = if ($headers) { $headers['x-ms-operation-id'] | Select-Object -First 1 }
    if ($operation -cmatch "\A$script:RequestGuid\z") { $call.operation = $operation }
    elseif ($location -cmatch "/operations/($script:RequestGuid)(?:/result)?\z") { $call.operation = $Matches[1] }
    if ($failure) { throw $failure }
    if ($call.status -ne 202 -or (!$location -and !$call.operation)) { return }
    $url = if ($location) {
        (Assert-FabricUrl $Run $location operationLocation $uri) -replace '/result$', ''
    } else { "https://api.fabric.microsoft.com/v1/operations/$($call.operation)" }
    for ($i = 0; $i -lt 12; $i++) {
        $state = Invoke-FabricRequest $Run pollOperation GET $url @(200,202,404) -JsonStatus @(200)
        if ($state.Json.status -ceq 'Succeeded') { return }
        if ($state.Json.status -in 'Failed','Canceled','Cancelled') { break }
        & $Run.Delay
    }
    throw 'Fabric delete did not reach terminal success.'
}

function Remove-OwnedItem($Run, [guid]$Id, $DeleteReceipt, [int]$Attempt) {
    try { Invoke-OwnedDelete $Run $Id $DeleteReceipt hard $Attempt }
    catch {
        $data = $_.Exception.Data
        if (!$data['deleteRequestFailed']) { throw }
        if ($data['errorCode'] -cin $script:PermanentPlainDeleteCodes) {
            Invoke-OwnedDelete $Run $Id $DeleteReceipt plainPermanent $Attempt
        } elseif ($data['status'] -eq 403 -and
            $data['errorCode'] -in $null,'InsufficientWorkspaceRole','InsufficientPrivileges','Forbidden') {
            Invoke-OwnedDelete $Run $Id $DeleteReceipt plainRecoverable $Attempt
        } else { throw }
    }
}

function Get-CleanupMessage($Cleanup) {
    if (!$Cleanup.verified -or $Cleanup.remaining -ne 0 -or $Cleanup.faults.Count) {
        return 'Cleanup incomplete or unverified.'
    }
    $message = 'No owned items are listed'
    if (@($Cleanup.deleteCalls | Where-Object { $_.mode -ceq 'hard' -and $_.status -in 200,202,204 }).Count) {
        $message += '; hard delete succeeded'
    }
    if (@($Cleanup.deleteCalls | Where-Object mode -CEQ 'plainPermanent').Count) {
        $message += '; fallback items were permanently removed by plain delete'
    }
    if (@($Cleanup.deleteCalls | Where-Object mode -CEQ 'plainRecoverable').Count) {
        $message += '; fallback items were deleted from the list; recoverable until the retention period ends'
    }
    "$message."
}

function Remove-OwnedItems($Run) {
    $faults = [Collections.Generic.List[string]]::new()
    $deleteReceipt = [Collections.Generic.List[object]]::new()
    foreach ($name in $Run.Pending) {
        if (!$Run.Owned.Contains($name)) {
            try {
                for ($i = 0; $i -lt 12; $i++) {
                    if (Resolve-Item $Run $name) { break }
                    & $Run.Delay
                }
                if (!$Run.Owned.Contains($name)) { $faults.Add('Unconfirmed create; consult ownership receipt.') }
            } catch { $faults.Add('Could not reconcile an ambiguous create.') }
        }
    }
    foreach ($id in $Run.Owned.Values) {
        try {
            Remove-OwnedItem $Run $id $deleteReceipt 1
        } catch {
            if (!$_.Exception.Data['deleteRequestFailed'] -or !$_.Exception.Data['retryDelay']) {
                $faults.Add("Delete request failed for $id."); continue
            }
            $delay = $_.Exception.Data['retryDelay']
            try {
                & $Run.RetryDelay $delay
                if (@(Get-Items $Run | Where-Object id -eq $id).Count) {
                    Remove-OwnedItem $Run $id $deleteReceipt 2
                }
            } catch { $faults.Add("Delete could not be reconciled or failed again for $id.") }
        }
    }
    $left = @()
    $verified = $true
    if ($Run.Pending.Count -or $Run.Owned.Count) {
        try {
            for ($i = 0; $i -lt 12; $i++) {
                $left = @(Get-Items $Run | Where-Object { $_.id -in $Run.Owned.Values -or $_.displayName -cin $Run.Pending })
                if (!$left.Count) { break }
                & $Run.Delay
            }
            if ($left.Count) { $faults.Add('Owned items remain after cleanup.') }
        } catch {
            $verified = $false
            $faults.Add('Cleanup listing failed; absence is unverified.')
        }
    }
    $remainingIds = @(if ($verified) {
        $left | Where-Object { $_.id -in $Run.Owned.Values } | ForEach-Object id
    } else { $Run.Owned.Values })
    $cleanup = @{
        owned=$Run.Owned.Count; verified=$verified; remaining=if ($verified) { $left.Count }
        remainingIds=$remainingIds; faults=$faults.ToArray()
        deleteCalls=$deleteReceipt.ToArray()
        unconfirmedCreates=@($Run.Pending | Where-Object { !$Run.Owned.Contains($_) }).Count
    }
    $cleanup.message = Get-CleanupMessage $cleanup
    if ($faults.Count) {
        $ids = if ($remainingIds.Count) { ' Remaining or unverified recorded IDs: ' + ($remainingIds -join ', ') + '.' }
        $failure = [InvalidOperationException]::new(($faults -join ' ') + $ids)
        $failure.Data['cleanup'] = $cleanup
        throw $failure
    }
    $cleanup
}

function Get-Token([string]$Resource) {
    try {
        $raw = & $AzProgram @AzPrefix account get-access-token --resource $Resource --only-show-errors `
            --query '{value:accessToken,expires:expires_on}' -o json 2>$null
        if ($LASTEXITCODE -ne 0 -or !$raw) { throw 'No token response.' }
        $response = ($raw -join "`n") | ConvertFrom-Json
        $expires = [DateTimeOffset]::FromUnixTimeSeconds([long]$response.expires)
        if ($response.value -isnot [string] -or !$response.value -or $expires -le [DateTimeOffset]::UtcNow) {
            throw 'Invalid token response.'
        }
        @{ value=$response.value; expires=$expires }
    } catch { throw 'Required Azure CLI sign-in or token request failed.' }
}

function Get-UsableToken($State, [int]$MinimumSeconds = 30) {
    $required = [DateTimeOffset]::UtcNow.AddSeconds($MinimumSeconds)
    if (!$State.current -or $State.current.expires -le $required) {
        $State.current = Get-Token $State.resource
        if ($State.current.expires -le $required) { throw 'Required Azure CLI sign-in or token request failed.' }
    }
    $State.current.value
}

function Open-ReadbackConnection($Run, $Connection) {
    $Connection.AccessToken = Get-UsableToken $Run.SqlToken
    [void]$Connection.OpenAsync($Run.Cancellation).GetAwaiter().GetResult()
}

function New-SqlConnectionString([string]$Server, [string]$Database) {
    $builder = [System.Data.SqlClient.SqlConnectionStringBuilder]::new()
    # PowerShell sets members on this dictionary through its SQL keyword indexer.
    $builder['Data Source'] = $Server
    $builder['Initial Catalog'] = $Database
    $builder['Connect Timeout'] = 10
    $builder['Encrypt'] = $true
    $builder['TrustServerCertificate'] = $false
    $builder.ToString()
}

function Invoke-FabricRun($Cases, $Dac, $Clock = [Diagnostics.Stopwatch]::StartNew(), $Control) {
    if (!$WorkspaceFile) { throw 'Live verification needs a private workspace configuration file.' }
    $workspace = Read-Json $WorkspaceFile
    $base = 'https://api.fabric.microsoft.com/v1/workspaces/' + [guid]::Parse($workspace.workspaceId).ToString()
    $receipts = (New-Item -ItemType Directory -Path $ReceiptDirectory).FullName
    $fabric = @{ resource='https://api.fabric.microsoft.com' }
    $sqlToken = @{ resource='https://database.windows.net/' }
    $limit = @{ seconds=if ($Observe) { 75 } else { $WorkSeconds } }
    $urlReceipts = [Collections.Generic.List[object]]::new()
    $requestReceipts = [Collections.Generic.List[object]]::new()
    $run = @{
        Base=$base; Pending=[Collections.Generic.List[string]]::new(); Owned=[ordered]@{}; Observe=$Observe; SqlToken=$sqlToken
        Control=$Control
        Cancellation=if ($Control) { $Control.Cancellation.Token } else { [Threading.CancellationToken]::None }
        RenewFabric={ $fabric.current = Get-Token $fabric.resource }
        Api={ param($method,$uri,$body)
            $token = Get-UsableToken $fabric
            $remaining = [int]($limit.seconds - $clock.Elapsed.TotalSeconds)
            if ($remaining -lt 1) { throw 'Fabric deadline exceeded.' }
            $call = @{
                Method=$method; Uri=$uri; Authentication='Bearer'
                SkipHttpErrorCheck=$true; MaximumRedirection=0; MaximumRetryCount=0
                ConnectionTimeoutSeconds=[Math]::Min(10,$remaining); OperationTimeoutSeconds=[Math]::Min(10,$remaining)
                Debug=$false; Verbose=$false; ErrorAction='Stop'
            }
            if ($method -eq 'POST') { $call.ContentType='application/json'; $call.Body=ConvertTo-Json -InputObject $body -Compress }
            $call.Token = ConvertTo-SecureString $token -AsPlainText
            try { Invoke-WebRequest @call }
            finally { $call.Token.Dispose() }
        }
        Delay={ Start-Sleep -Seconds 2 }
        RetryDelay={
            param($seconds)
            if ($clock.Elapsed.TotalSeconds + $seconds -ge $limit.seconds) { throw 'Request retry exceeds the run deadline. See private request receipt.' }
            Start-Sleep -Seconds $seconds
        }
        Journal={ param($state) Write-Receipt (Join-Path $receipts 'ownership.json') @{pending=$state.Pending; owned=$state.Owned} }
        CreateJournal={ param($status) Write-Receipt (Join-Path $receipts 'create-response.json') @{status=$status} }
        FailureJournal={ param($entry)
            $requestReceipts.Add($entry)
            Write-Receipt (Join-Path $receipts 'request-failures.json') ($requestReceipts.ToArray())
        }
        PublishJournal={ param($site,$presence)
            Write-Receipt (Join-Path $receipts 'failed-publish.json') @{callSite=$site; itemPresence=$presence; repeated=$false}
        }
        UrlJournal={ param($entry)
            $urlReceipts.Add($entry)
            $path = Join-Path $receipts 'fabric-urls.json'
            Write-Receipt $path ($urlReceipts.ToArray())
            $path
        }
    }
    $failure = @{ primary=$null }
    $cleanupError = $null
    $work = {
        if ($Control) {
            [Threading.Monitor]::Enter($Control)
            try {
                if ($Control.Stopped) { return }
                $Control.Worker = $pipeline
            } finally { [Threading.Monitor]::Exit($Control) }
        }
        try {
        $fabric.current = Get-Token $fabric.resource
        if (!$Observe) { $sqlToken.current = Get-Token $sqlToken.resource }
        $nonce = [guid]::NewGuid().ToString('N')
        if ($Observe) {
            $null = New-ScratchItem $run "${script:ScratchPrefix}${nonce}_observe"
            'Observation: one scratch database created; no SQL or DACPAC.'
        }
        foreach ($case in $cases) {
            $id = New-ScratchItem $run "${script:ScratchPrefix}${nonce}_$($case.name)"
            $properties = (Invoke-FabricRequest $run getItem GET "$base/sqlDatabases/$id" @(200) -JsonStatus @(200)).Json.properties
            if ($properties.serverFqdn -cnotmatch '^[a-z0-9.-]+\.fabric\.microsoft\.com,1433$' -or !$properties.databaseName) {
                throw 'Fabric did not supply an expected SQL endpoint.'
            }
            $connectionString = Invoke-SqlRequest $run connectionString CONFIGURE $properties.serverFqdn {
                New-SqlConnectionString $properties.serverFqdn $properties.databaseName
            }
            $publish = {
                param([string]$site)
                Invoke-OwnedPublish $run $id $properties.serverFqdn $site {
                    $remaining = [int]($limit.seconds - $clock.Elapsed.TotalSeconds)
                    if ($remaining -lt 1) { throw 'Publish deadline exceeded.' }
                    $dac.GetMethod('Publish').Invoke($null, @($case.dacpac, $connectionString,
                        $properties.databaseName, (Get-UsableToken $sqlToken 120), [int][Math]::Min(90,$remaining),
                        $run.Cancellation))
                }
            }
            & $publish publish
            $conn = [System.Data.SqlClient.SqlConnection]::new($connectionString)
            try {
                Invoke-SqlRequest $run openConnection CONNECT $conn.DataSource { Open-ReadbackConnection $run $conn } -RetryRead
                $read = { param($sql) Read-SqlChecked $run $conn $null compareTables $sql }
                $result = Compare-Tables $case $read
                Write-Receipt (Join-Path $receipts "$($case.name).json") $result
                if (!$result.matched) { throw "G0 failed for $($case.name). See private receipt." }
                if ($SyntheticChecks) { Invoke-SyntheticChecks $run $case $conn $publish $receipts }
                $matches = @($result.tables | Where-Object carried)
                $hashCount = ($matches | Measure-Object matchedHashes -Sum).Sum
                "$($case.name): $($matches.Count) matching counts, $hashCount matching hashes."
                if ($result.queries.Count) {
                    $queryRows = ($result.queries | Measure-Object sourceRows -Sum).Sum
                    "$($case.name): $($result.queries.Count) query views, $queryRows matching query hashes."
                }
            } finally { $conn.Dispose() }
        }
        } catch { $failure.primary = $_ }
    }
    try {
        if ($Control) {
            # Stop only the nested work pipeline, even if delivery is delayed until cleanup.
            $Control.Pipeline = $pipeline = [powershell]::Create([System.Management.Automation.RunspaceMode]::CurrentRunspace)
            $null = $pipeline.AddScript($work.ToString(), $true)
            if ($null -ne $Control.Output) { $pipeline.Invoke[psobject,psobject]($null,$Control.Output,$null) }
            else { $pipeline.Invoke() }
        } else { & $work }
    } catch { if (!$failure.primary) { $failure.primary = $_ } }
    finally {
        if ($Control) {
            [Threading.Monitor]::Enter($Control)
            try { $Control.Cleaning = $true }
            finally { [Threading.Monitor]::Exit($Control) }
        }
        $run.Cancellation = [Threading.CancellationToken]::None
        $limit.seconds = $clock.Elapsed.TotalSeconds + $(if ($Observe) { 60 } else { 240 })
        try { $cleanup = Remove-OwnedItems $run }
        catch {
            $cleanupError = $_
            $cleanup = $_.Exception.Data['cleanup']
        }
        if ($Control) { [Threading.Monitor]::Enter($Control) }
        try {
            if ($cleanup) {
                $cleanup.stopped = [bool]($Control -and $Control.Stopped)
                $cleanup.createInFlightAtStop = [bool]($Control -and $Control.CreateInFlightAtStop)
                if ($failure.primary) { $cleanup.primaryError = $failure.primary.Exception.Message }
                try { Write-Receipt (Join-Path $receipts 'cleanup.json') $cleanup }
                catch { if (!$cleanupError) { $cleanupError = $_ } }
            }
        } finally {
            if ($Control) {
                $Control.Cleanup = $cleanup
                $Control.CleanupFailed = [bool]$cleanupError
                $Control.Finished = $true
                [Threading.Monitor]::Exit($Control)
            }
        }
        if (!$cleanupError) { "Cleanup: $($cleanup.message)" }
    }
    if ($failure.primary -and $cleanupError) { throw "$($failure.primary.Exception.Message) Cleanup: $($cleanupError.Exception.Message)" }
    if ($failure.primary) { throw $failure.primary }
    if ($cleanupError) { throw $cleanupError }
}

function Write-ReadbackStop([string]$Message) {
    # The caller's warning stream can already be stopped.
    if ($Host.UI) { $Host.UI.WriteWarningLine($Message) }
}

function Invoke-ReadbackRunspace([scriptblock]$Action, [hashtable]$Arguments, [string]$ReceiptPath) {
    function Report-ReadbackStop([string]$Message) {
        try { Write-ReadbackStop $Message } catch { } # The stopped caller's host can also reject writes.
    }
    # Caught provider errors can still populate a caller's -ErrorVariable in the same runspace.
    $worker = [powershell]::Create()
    $output = [System.Management.Automation.PSDataCollection[psobject]]::new()
    $control = [hashtable]::Synchronized(@{
        Cancellation=[Threading.CancellationTokenSource]::new(); Cleaning=$false; Stopped=$false; Finished=$false
        CreateInFlight=$false; CreateInFlightAtStop=$false
        Output=$output
    })
    $invocation = $null
    try {
        $null = $worker.AddScript({
            param($Command, $Options, $Control)
            $ErrorActionPreference = 'Stop'
            try { & ([scriptblock]::Create($Command)) @Options -Control $Control }
            catch { @{ readbackFailure=$_.Exception.Message } }
        }.ToString()).AddArgument($Action.ToString()).AddArgument($Arguments).AddArgument($control)
        $invocation = $worker.BeginInvoke[psobject,psobject]($null,$output)
        do {
            $finished = $invocation.IsCompleted
            foreach ($result in $output.ReadAll()) {
                if ($result.readbackFailure) { throw [InvalidOperationException]::new($result.readbackFailure) }
                $result
            }
            if (!$finished) { Start-Sleep -Milliseconds 100 }
        } until ($finished)
        $null = $worker.EndInvoke($invocation)
    } finally {
        try {
            if ($invocation -and !$invocation.IsCompleted) {
                $workToStop = $null
                [Threading.Monitor]::Enter($control)
                try {
                    if (!$control.Finished) {
                        $control.Stopped = $true
                        $control.CreateInFlightAtStop = $control.CreateInFlight
                    }
                    if (!$control.Cleaning) { $workToStop = $control.Worker }
                } finally { [Threading.Monitor]::Exit($control) }
                try {
                    try { $stop = if ($workToStop) { $workToStop.BeginStop($null,$null) } }
                    finally {
                        try { $control.Cancellation.Cancel() }
                        finally {
                            Report-ReadbackStop 'Stop requested. Waiting for owned-item cleanup.'
                            if ($stop) { $workToStop.EndStop($stop) }
                        }
                    }
                } catch { Report-ReadbackStop 'Stop signaling failed. Cleanup still runs.' }
                finally { [void]$invocation.AsyncWaitHandle.WaitOne() }
                if ($control.CreateInFlightAtStop) { Report-ReadbackStop 'Create was in flight at stop; check the cleanup result.' }
                if ($control.CleanupFailed -or !$control.Cleanup.verified) {
                    $counts = if ($control.Cleanup) {
                        " ($($control.Cleanup.remainingIds.Count) recorded IDs outstanding or unverified; $($control.Cleanup.unconfirmedCreates) unconfirmed create(s))"
                    }
                    Report-ReadbackStop "Cleanup incomplete or unverified$counts. Check ownership.json and cleanup.json in '$ReceiptPath'."
                } else {
                    Report-ReadbackStop "Cleanup verified: $($control.Cleanup.message)"
                }
            }
        } finally {
            $worker.Dispose()
            if ($control.Pipeline) { $control.Pipeline.Dispose() }
            $output.Dispose()
            $control.Cancellation.Dispose()
        }
    }
}

function Invoke-LiveReadback($Inputs, $Dac) {
    $receiptPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ReceiptDirectory)
    $workspacePath = if ($WorkspaceFile) { $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($WorkspaceFile) }
    Invoke-ReadbackRunspace {
        param($Path, $Cases, $Publisher, $Settings, $Control)
        . $Path -Library
        . (Join-Path (Split-Path -Parent $Path) 'fabric\checks.ps1')
        foreach ($entry in $Settings.GetEnumerator()) { Set-Variable -Name $entry.Key -Value $entry.Value }
        Invoke-FabricRun $Cases $Publisher -Control $Control
    } @{
        Path=$PSCommandPath; Cases=$Inputs; Publisher=$Dac
        Settings=@{
            WorkspaceFile=$workspacePath; ReceiptDirectory=$receiptPath
            WorkSeconds=$WorkSeconds; Observe=$Observe; SyntheticChecks=$SyntheticChecks
            AzProgram=$AzProgram; AzPrefix=$AzPrefix
        }
    } $receiptPath
}

if ($Library) { return }
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use 64-bit PowerShell 7 on Windows.' }
if ($Observe) { Invoke-LiveReadback; return }
. (Join-Path $PSScriptRoot 'fabric\checks.ps1')
$root = Split-Path -Parent (Resolve-Path -LiteralPath $CasesFile).Path
$cases = @(Read-Json $CasesFile | ForEach-Object { Read-Case $_ $root })
if (!$cases.Count -or @($cases.name | Sort-Object -Unique).Count -ne $cases.Count) { throw 'Provide unique readback cases.' }
if ($SyntheticChecks) { Assert-SyntheticCases $cases }
$entry = (Resolve-Path -LiteralPath $DacHost).Path
if (!('AccessDacLoadContext' -as [type])) { Add-Type -Path (Join-Path $PSScriptRoot 'fabric\LoadContext.cs') }
$loader = [AccessDacLoadContext]::new($entry)
try {
    $dac = $loader.LoadFromAssemblyPath($entry).GetType('AccessDacHost')
    $versions = @($cases | ForEach-Object { $dac.GetMethod('Check').Invoke($null, @($_.dacpac)) } | Sort-Object -Unique)
    if (!$Live) { "Preflight: $($cases.Count) verified inputs, DacFx $versions; no sign-in or Fabric calls."; return }
    Invoke-LiveReadback $cases $dac
} finally { $loader.Unload() }
