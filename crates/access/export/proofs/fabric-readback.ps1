#requires -Version 7.6
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\verify-fabric.ps1') -Library

function Assert-Case([bool]$Condition, [string]$Message) {
    if (!$Condition) { throw $Message }
}

$server = 'invented.example.invalid,1433'
$catalog = 'invented;TrustServerCertificate=True'
$connectionString = New-SqlConnectionString $server $catalog
$parsed = [System.Data.SqlClient.SqlConnectionStringBuilder]::new($connectionString)
$connection = [System.Data.SqlClient.SqlConnection]::new($connectionString)
try {
    Assert-Case ($connection.DataSource -ceq $server -and $connection.Database -ceq $catalog -and
        $connection.ConnectionTimeout -eq 10 -and $parsed['Encrypt'] -and
        !$parsed['TrustServerCertificate']) 'The live SQL connection string must parse with its exact catalog and encrypted, certificate-validated settings.'
} finally { $connection.Dispose() }
'SQL connection string: round-trips through SqlConnection without connecting.'

$a = 'a' * 64
$b = 'b' * 64
$case = @{ tables=@(
    @{ name='Rows'; id='t0001'; carried=$true; hashes=@($a,$a,$b); sourceRows=3 },
    @{ name='Empty'; id='t0002'; carried=$true; hashes=@(); sourceRows=0 },
    @{ name='Refused'; id='t0003'; carried=$false; sourceRows=1 }
) }
$sql = @{ names=@('Rows','Empty'); views=@('t0001','t0002'); shipped=$false; stray=$null; count=3; hashes=@($b,$a,$a); fail=$false }
$read = {
    param($q)
    if ($sql.fail -and $q -match '\[h\]') { throw 'Simulated SQL read failure.' }
    switch -Regex ($q) {
        'sys.tables' { $sql.names; break }
        'sys.views' {
            Assert-Case ($q -ceq 'SELECT QUOTENAME(SCHEMA_NAME(schema_id)) + ''.'' + QUOTENAME(name) FROM sys.views WHERE is_ms_shipped = 0') 'View inventory must cover every schema and exclude only shipped views.'
            $sql.views | ForEach-Object { "[rfm_check].[$_]" }
            if ($sql.shipped -and $q -notmatch '\bWHERE\s+is_ms_shipped\s*=\s*0\b') { '[sys].[ShippedView]' }
            if ($sql.stray) { $sql.stray }
            break
        }
        'COUNT.*\[Rows\]' { $sql.count; break }
        'COUNT.*\[Empty\]' { 0; break }
        '\[t0001\]' { $sql.hashes; break }
    }
}
Assert-Case (Compare-Tables $case $read).matched 'Clean readback with duplicates and an empty table must pass.'
$sql.shipped = $true
Assert-Case (Compare-Tables $case $read).matched 'A shipped catalog view must not fail the inventory.'
foreach ($stray in '[other].[UserView]', '[sys].[UserView]', '[rfm_query].[t0001]') {
    $sql.stray = $stray
    $unexpected = Compare-Tables $case $read
    Assert-Case (!$unexpected.matched -and $unexpected.unexpectedViews -ceq $stray) 'A non-shipped view outside the expected inventory must fail in any schema.'
}
$sql.stray = '[rfm_query].[t0001]'
$sql.views = @('t0002')
$unexpected = Compare-Tables $case $read
Assert-Case (!$unexpected.matched -and !$unexpected.tables[0].view) 'A view elsewhere must not replace a missing check view.'
$sql.views = @('t0001','t0002')
$sql.stray = $null
$sql.hashes = @($a,$b,$b)
$different = Compare-Tables $case $read
Assert-Case (!$different.matched -and $different.tables[0].differences.Count -eq 2) 'Equal counts cannot hide a hash multiplicity change.'
$sql.hashes = @($a,$a,$b)
$sql.names = @('Rows')
Assert-Case (!(Compare-Tables $case $read).matched) 'An absent empty table must not pass.'
$sql.names = @('Rows','Empty','Refused','Other')
Assert-Case (!(Compare-Tables $case $read).matched) 'A refused or extra table in SQL must not pass.'
$sql.names = @('Rows','Empty')
$sql.fail = $true
try { $null = Compare-Tables $case $read; throw 'SQL failure did not propagate.' }
catch { if ($_.Exception.Message -cne 'Simulated SQL read failure.') { throw } }
'SQL comparison: pass, multiplicity, empty/missing, refused/extra and read failures.'

$cols = @(
    @{ name='Field'; type='longInteger'; typeCode=4 },
    @{ name='Other'; type='text'; typeCode=10; size=20 }
)
$queryOracle = @{
    queries=@(@{ id='q0001'; name='Projection'; result=@{ count=3; columns=$cols } })
    tables=@(@{ id='t0001'; fields=$cols })
}
$queryReport = @{ queries=@(@{ id='q0001'; name='Projection'; source='t0001'; live='pending'; rows=3 }) }
$dropped = @{ queries=@() }
$describedOnlyByFinding = @{ queries=@(); findings=@(@{ kind='readFailed'; objectKind='query'; name='Unreadable' }) }
$frozen = @{ expectedQueries=1; expectedQueryRows=3; expectedQueryIds=@('q0001') }
$zero = @{ expectedQueries=0; expectedQueryRows=0 }
function Invoke-InventedQueryHashes {
    Assert-Case (($args -join ' ') -ceq 'access query-hashes invented-bundle q0001') 'Hash request must use the frozen view.'
    $global:LASTEXITCODE = 0
    '[["q0001","' + $a + '",2],["q0001","' + $b + '",1]]'
}
$QueryCli = 'Invoke-InventedQueryHashes'
foreach ($test in @(
    @{ label='dropped'; entry=@{}; oracle=$queryOracle; report=$dropped },
    @{ label='description failure'; entry=@{}; oracle=$describedOnlyByFinding; report=$dropped },
    @{ label='missing row count'; entry=@{ expectedQueries=0 }; oracle=$queryOracle; report=$dropped },
    @{ label='missing IDs'; entry=@{ expectedQueries=1; expectedQueryRows=3 } },
    @{ label='duplicate IDs'; entry=@{ expectedQueries=1; expectedQueryRows=3; expectedQueryIds=@('q0001','q0001') } },
    @{ label='case mismatch'; entry=@{ expectedQueries=1; expectedQueryRows=3; expectedQueryIds=@('Q0001') } },
    @{ label='equal-count swap'; entry=@{ expectedQueries=1; expectedQueryRows=3; expectedQueryIds=@('q0002') } },
    @{ label='one of two views missing'; entry=@{ expectedQueries=2; expectedQueryRows=3; expectedQueryIds=@('q0001','q0002') } },
    @{ label='no views carried'; entry=$frozen; report=$dropped },
    @{ label='unexpected view for zero'; entry=$zero },
    @{ label='negative rows'; entry=@{ expectedQueries=1; expectedQueryRows=-1; expectedQueryIds=@('q0001') } },
    @{ label='extra frozen ID'; entry=@{ expectedQueries=1; expectedQueryRows=3; expectedQueryIds=@('q0001','q0002') } },
    @{ label='zero with rows'; entry=@{ expectedQueries=0; expectedQueryRows=1 }; oracle=$queryOracle; report=$dropped },
    @{ label='zero with IDs'; entry=@{ expectedQueries=0; expectedQueryRows=0; expectedQueryIds=@('q0001') }; oracle=$queryOracle; report=$dropped }
)) {
    try {
        $null = Read-QueryCases $test.entry 'invented-bundle' ($test.oracle ?? $queryOracle) ($test.report ?? $queryReport)
        throw "Unexpected acceptance: $($test.label)."
    } catch { if ($_.Exception.Message -cne 'Query readback inventory differs from the frozen acceptance counts or IDs.') { throw } }
}
try {
    $wrongTotal = $frozen + @{}
    $wrongTotal.expectedQueryRows = 4
    $null = Read-QueryCases $wrongTotal 'invented-bundle' $queryOracle $queryReport
    throw 'Unexpected acceptance: wrong row total.'
} catch { if ($_.Exception.Message -cne 'Query readback row count differs from the prediction.') { throw } }
Assert-Case (@(Read-QueryCases $zero 'invented-bundle' $queryOracle $dropped).Count -eq 0) 'Explicit zero views and rows must pass.'
Assert-Case (@(Read-QueryCases $zero 'invented-bundle' $describedOnlyByFinding $dropped).Count -eq 0) 'Explicit zero must pass with a description failure.'
Assert-Case (@(Read-QueryCases @{} 'invented-bundle' @{ queries=@() } $dropped).Count -eq 0) 'An export without saved queries needs no query expectations.'
$queryCase = @{ tables=@(); queries=@(Read-QueryCases $frozen 'invented-bundle' $queryOracle $queryReport) }
Assert-Case ($queryCase.queries.Count -eq 1 -and $queryCase.queries[0].name -ceq 'Projection') 'Frozen positive case must bind the named query.'
$viewNames = @('[rfm_query].[Projection]', '[rfm_check].[q0001]')
$observed = @{ views=$viewNames; columns=@('Field|int','Other|nvarchar(20)'); hashes=@($b,$a,$a) }
$readQuery = {
    param($stmt)
    switch -Regex ($stmt) {
        'sys.tables' { break }
        'sys.views' { $observed.views; break }
        'sys.columns' { $observed.columns; break }
        '\[h\] FROM \[rfm_check\]\.\[q0001\]' { $observed.hashes; break }
        default { throw 'Unexpected SQL in the query readback.' }
    }
}
Assert-Case (Compare-Tables $queryCase $readQuery).matched 'Typed query readback with duplicate rows must match.'
foreach ($view in $viewNames) {
    $observed.views = @($viewNames | Where-Object { $_ -cne $view })
    Assert-Case (!(Compare-Tables $queryCase $readQuery).matched) "Missing query catalog view: $view"
}
$observed.views = $viewNames
$observed.hashes = @($a,$b,$b)
Assert-Case (!(Compare-Tables $queryCase $readQuery).matched) 'An equal-count query hash difference must fail.'
$observed.hashes = @($a,$a,$b)
$observed.columns = @('Other|nvarchar(20)','Field|int')
Assert-Case (!(Compare-Tables $queryCase $readQuery).matched) 'Swapping the catalog column order must fail.'
$observed.columns = @('Field|int','Other|nvarchar(21)')
Assert-Case (!(Compare-Tables $queryCase $readQuery).matched) 'A query column with the wrong width must fail.'
$queryOracle.tables += @{ id='t0002'; fields=@(@{ name='Other'; type='text'; typeCode=10; size=9 }) }
$joined = @{ queries=@(@{ id='q0001'; name='Projection'; live='pending'; rows=3; proof='offlineJoinEvaluation'
    columns=@(@{table='t0001';field='Field'},@{table='t0002';field='Other'}) }) }
$joinCase = @{ tables=@(); queries=@(Read-QueryCases $frozen 'invented-bundle' $queryOracle $joined) }
$observed.columns = @('Field|int','Other|nvarchar(9)')
Assert-Case (Compare-Tables $joinCase $readQuery).matched 'A join uses its bound source table width.'
$observed.columns = @('Field|int','Other|nvarchar(20)')
Assert-Case (!(Compare-Tables $joinCase $readQuery).matched) 'A same-name field from the wrong table must fail.'
foreach ($fault in 'source','count','table','field') {
    $wrong = $joined.queries[0].Clone()
    $why = 'Query is not bound to the export.'
    switch ($fault) {
        'source' { $wrong.source = 't0001' }
        'count' { $wrong.columns = @($wrong.columns[0]) }
        'table' { $wrong.columns = @($wrong.columns[0], @{table='t9999';field='Other'}); $why = 'Result field differs from the export.' }
        'field' { $wrong.columns = @($wrong.columns[0], @{table='t0002';field='Field'}); $why = 'Result field differs from the export.' }
    }
    try {
        $null = Read-QueryCases $frozen 'invented-bundle' $queryOracle @{queries=@($wrong)}
        throw "Unexpected acceptance of joined report fault: $fault."
    } catch { if ($_.Exception.Message -cne $why) { throw } }
}
$queryOracle.queries[0].result.count = $joined.queries[0].rows = $frozen.expectedQueryRows = 0
function Invoke-EmptyQueryHashes { $global:LASTEXITCODE = 0; '[]' }
$QueryCli = 'Invoke-EmptyQueryHashes'
$emptyJoin = @{ tables=@(); queries=@(Read-QueryCases $frozen 'invented-bundle' $queryOracle $joined) }
$observed.hashes = @()
$observed.columns = @('Field|int','Other|nvarchar(9)')
Assert-Case (Compare-Tables $emptyJoin $readQuery).matched 'An empty joined view with the exact catalog columns matches.'
$observed.columns = @('Field|int','Other|nvarchar(20)')
Assert-Case (!(Compare-Tables $emptyJoin $readQuery).matched) 'Empty join must reject the wrong source width.'
$queryOracle.queries[0].result.columns[1].name = 'Banner'
$joined.queries[0].columns[1].alias = 'Banner'
$emptyAlias = @{ tables=@(); queries=@(Read-QueryCases $frozen 'invented-bundle' $queryOracle $joined) }
$observed.columns = @('Field|int','Banner|nvarchar(9)')
Assert-Case (Compare-Tables $emptyAlias $readQuery).matched 'DAO names the empty alias; its bound source supplies the width.'
foreach ($columns in @(@('Field|int','Other|nvarchar(9)'), @('Field|int','Banner|nvarchar(20)'))) {
    $observed.columns = $columns
    Assert-Case (!(Compare-Tables $emptyAlias $readQuery).matched) 'An underlying name or wrong width cannot match an empty alias.'
}
foreach ($bad in 'Other','banner') {
    $joined.queries[0].columns[1].alias = $bad
    try {
        $null = Read-QueryCases $frozen 'invented-bundle' $queryOracle $joined
        throw "Unexpected acceptance of a non-exact reported alias: $bad."
    } catch { if ($_.Exception.Message -cne 'Result field differs from the export.') { throw } }
}
$joined.queries[0].columns[1] = @{ table='t0001'; field='Field'; alias='Banner' }
try {
    $null = Read-QueryCases $frozen 'invented-bundle' $queryOracle $joined
    throw 'Unexpected acceptance of an alias bound to a field of another type.'
} catch { if ($_.Exception.Message -cne 'Result field differs from the export.') { throw } }
$QueryCli = $null
'Query readback: column order and facets, hash occurrences and reserved schemas.'

$bundle = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..\..\testkit\fixtures\access\attachments'))
$oraclePath = Join-Path $bundle 'oracle\oracle.json'
$manifest = Read-Json $oraclePath
$source = $manifest.tables[0]
$sqlHashes = @{}
function Get-TestAttachmentHash($Parent, $File, [byte[]]$Bytes) {
    $canonical = [IO.MemoryStream]::new()
    try {
        foreach ($value in @($Parent.key) + @('1', $File.name, $File.type, $File.flags, $File.timestamp, $File.url)) {
            if ($null -eq $value) { $canonical.WriteByte(0); continue }
            $encoded = [Text.Encoding]::Unicode.GetBytes($value)
            $canonical.WriteByte(2)
            $canonical.Write([BitConverter]::GetBytes([Net.IPAddress]::HostToNetworkOrder([long]$encoded.Length)))
            $canonical.Write($encoded)
        }
        $canonical.WriteByte(1)
        $canonical.Write([BitConverter]::GetBytes([Net.IPAddress]::HostToNetworkOrder([long]$Bytes.Length)))
        $canonical.Write($Bytes)
        [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($canonical.ToArray())).ToLowerInvariant()
    } finally { $canonical.Dispose() }
}
$children = @(foreach ($ordinal in 3, 4) {
    $field = $source.fields[$ordinal - 1]
    $id = "$($source.id)-a$ordinal"
    $part = Join-Path $bundle "oracle\$($field.complex.attachment.file)"
    $rows = @(Get-Content -LiteralPath $part | ForEach-Object { ConvertFrom-Json $_ -DateKind String })
    $sqlHashes[$id] = @($rows.files.rowSha256)
    if ($ordinal -eq 3) {
        $parent = $rows[0]
        $file = $parent.files[0]
        $bytes = [Convert]::FromBase64String($file.bytes)
        Assert-Case ((Get-TestAttachmentHash $parent $file $bytes) -ceq $file.rowSha256) `
            'The stand-in encoder must match the unaltered exporter row hash.'
        $bytes[0] = $bytes[0] -bxor 1
        $sqlHashes[$id][0] = Get-TestAttachmentHash $parent $file $bytes
    }
    @{
        field = $field.name; id = $id; name = "$($source.name)__$($field.name)__attachments"
        rowsProved = $field.complex.entries; hashes = $sqlHashes[$id]
    }
})
$sqlHashes[$source.id] = @(Get-Content -LiteralPath (Join-Path $bundle "oracle\tables\$($source.id).hashes"))
$scratch = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot ('..\..\..\..\target\access-readback-proof-' + [guid]::NewGuid().ToString('N'))))
[void][IO.Directory]::CreateDirectory($scratch)
try {
    $reportPath = Join-Path $scratch 'report.json'
    @{
        published = $true; counts = @{ undescribedTables = 0 }
        tables = @(@{ id = $source.id; name = $source.name; carried = $true; rowsProved = $source.rows.count; attachments = $children })
    } | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $reportPath
    $bound = Read-Case @{ name = 'invented'; report = $reportPath; bundle = $bundle; dacpac = $oraclePath } $scratch
    $query = {
        param($statement)
        if ($statement -match 'sys.tables') { $bound.tables.name; return }
        if ($statement -match 'sys.views') { $bound.tables.id | ForEach-Object { "[rfm_check].[$_]" }; return }
        if ($statement -match 'COUNT') {
            ($bound.tables | Where-Object { $statement.EndsWith("[$($_.name)]") }).sourceRows
            return
        }
        if ($statement -match '\[(t\d+(?:-a\d+)?)\]$') { $sqlHashes[$Matches[1]] }
    }
    Assert-Case (!(Compare-Tables $bound $query).matched) 'Altered stored bytes must fail against the export even if the report repeats the changed hash.'
    $sqlHashes['t0001-a3'][0] = ($bound.tables | Where-Object id -CEQ 't0001-a3').hashes[0]
    Assert-Case (Compare-Tables $bound $query).matched 'The unaltered SQL rows must match the export with the same report.'
    $copy = Join-Path $scratch 'bundle'
    [void][IO.Directory]::CreateDirectory($copy)
    Copy-Item -LiteralPath (Join-Path $bundle 'oracle') -Destination $copy -Recurse
    foreach ($mutation in 'omitted child','wrong child id','altered part digest') {
        $report = Read-Json $reportPath
        switch ($mutation) {
            'omitted child' {
                $report.tables[0].attachments = @($report.tables[0].attachments[1])
                $expectedError = 'Report does not account for all carried attachment fields.'
            }
            'wrong child id' {
                $report.tables[0].attachments[0].id = 't0001-a5'
                $expectedError = 'Attachment readback inputs do not match the proved export.'
            }
            default {
                Add-Content -LiteralPath (Join-Path $copy 'oracle\tables\t0001-a3.jsonl') -Value ' '
                $expectedError = 'Attachment export does not match the manifest.'
            }
        }
        $mutated = Join-Path $scratch 'mutated.json'
        $report | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $mutated
        $observed = try {
            $null = Read-Case @{ name = 'invented'; report = $mutated; bundle = $copy; dacpac = $oraclePath } $scratch
            'accepted'
        } catch { $_.Exception.Message }
        Assert-Case ($observed -ceq $expectedError) "Readback must refuse $mutation by name; observed: $observed"
    }
} finally {
    [IO.Directory]::Delete($scratch, $true)
}
'Attachment readback: bound to the export, not the converter report.'

$workspace = [guid]::NewGuid()
$operation = [guid]::NewGuid()
$owned = [guid]::NewGuid()
$other = [guid]::NewGuid()
$fake = @{ posts=0; polls=0; creates=$false; deleted=@(); badUrl=$false; ambiguous=$false; receipts=@() }
$run = @{
    Base="https://api.fabric.microsoft.com/v1/workspaces/$workspace"
    Pending=[Collections.Generic.List[string]]::new()
    Owned=[ordered]@{}
    Journal={ param($ignored) }
    FailureJournal={ param($ignored) }
    UrlJournal={ param($entry) $fake.receipts += $entry; 'invented-receipt.json' }
    CreateJournal={ param($status) $fake.createStatus = $status }
    Delay={}
    Api={
        param($method,$uri,$body)
        if ($method -eq 'POST') {
            $fake.posts++
            $fake.creates=$true
            if ($fake.ambiguous) { throw 'Simulated transport failure.' }
            $location = if ($fake.badUrl) { "https://example.invalid/v1/operations/${operation}?private=not-a-real-token" }
                else { "https://api.fabric.microsoft.com/v1/operations/$operation" }
            return @{ StatusCode=202; Headers=@{Location=$location} }
        }
        if ($method -eq 'DELETE') {
            $fake.deleted += ([uri]$uri).AbsolutePath.Split('/')[-1]
            $fake.creates=$false
            return @{ StatusCode=204 }
        }
        if ($uri -like '*/operations/*') {
            $fake.polls++
            $status = if ($fake.polls -eq 2) { 'Succeeded' } else { 'Running' }
            return @{ StatusCode=200; Content=(@{status=$status} | ConvertTo-Json) }
        }
        $value = @(@{ id=$other; displayName='unrelated' })
        if ($fake.creates -and ($fake.polls -ge 2 -or $fake.badUrl -or $fake.ambiguous -or $run.Observe)) {
            $value += @{ id=$owned; displayName='owned' }
        }
        @{ StatusCode=200; Content=(@{value=$value} | ConvertTo-Json -Depth 4) }
    }
}
Assert-Case ((New-ScratchItem $run 'owned') -eq $owned -and $fake.posts -eq 1 -and $fake.polls -eq 2) 'HTTP 202 must settle without another POST.'
$null = Remove-OwnedItems $run
Assert-Case (($fake.deleted -join ',') -eq $owned -and !$fake.creates) 'Cleanup must delete only the owned id.'
foreach ($fault in 'badUrl','ambiguous') {
    $fake[$fault]=$true
    $fake.deleted=@()
    $fake.posts=$fake.polls=0
    $run.Pending.Clear()
    $run.Owned.Clear()
    try { $null = New-ScratchItem $run 'owned'; throw 'Create unexpectedly succeeded.' }
    catch {
        $expected = if ($fault -eq 'badUrl') { 'Fabric URL refused. See private receipt: invented-receipt.json' }
            else { 'Fabric createItem failed. See private request receipt.' }
        Assert-Case ($_.Exception.Message -ceq $expected) 'The refusal must give only the private receipt location.'
    }
    $null = Remove-OwnedItems $run
    Assert-Case ($fake.posts -eq 1 -and $fake.polls -eq 0 -and ($fake.deleted -join ',') -eq $owned) 'Failed create must reconcile by exact name and delete by id.'
    $fake[$fault]=$false
}
Assert-Case ($fake.receipts.Count -eq 1 -and $fake.receipts[0].callSite -ceq 'operationLocation' -and
    $fake.receipts[0].failedTest -ceq 'host' -and $fake.receipts[0].scheme -ceq 'https' -and
    $fake.receipts[0].host -ceq 'example.invalid' -and $fake.receipts[0].path -ceq '/v1/operations/<id>' -and
    ($fake.receipts | ConvertTo-Json -Compress) -notmatch "$operation|private=|not-a-real-token") 'The operation refusal must record only scrubbed metadata.'
'Fabric simulation: delayed create, denied destination, ambiguous result and owned-only cleanup.'

$run.Observe = $true
$run.Pending.Clear()
$run.Owned.Clear()
$fake.posts=$fake.polls=0
$fake.deleted=@()
$fake.receipts=@()
Assert-Case ((New-ScratchItem $run 'owned') -eq $owned -and $fake.posts -eq 1 -and $fake.polls -eq 0 -and
    $fake.createStatus -eq 202 -and $fake.receipts.Count -eq 1 -and !$fake.receipts[0].failedTest) 'Observation must capture the accepted shape without polling.'
$null = Remove-OwnedItems $run
Assert-Case (($fake.deleted -join ',') -eq $owned -and !$fake.creates) 'Observation must leave no owned item.'
$run.Observe = $false

$api = "$($run.Base)/sqlDatabases"
$regional = $api -replace 'api\.fabric\.microsoft\.com', 'fictional.analysis.windows.net'
foreach ($url in "https://api.fabric.microsoft.com/v1/operations/$operation",
    "https://fictional.fabric.microsoft.com/operations/$operation",
    "https://fictional.analysis.windows.net/v1/operations/$operation/result",
    "https://api.fabric.microsoft.com/operations/$operation/result") {
    Assert-Case ((Assert-FabricUrl $run $url operationLocation $api) -ceq $url) 'A documented operation or result URL from the API must pass.'
}
foreach ($url in "${api}?continuationToken=invented", "${regional}?continuationToken=invented") {
    Assert-Case ((Assert-FabricUrl $run $url listContinuation $api) -ceq $url) 'A same-workspace continuation from the API must pass.'
}

$denied = @(
    @{url="/v1/operations/$operation"; test='absoluteUrl'},
    @{url="http://api.fabric.microsoft.com/v1/operations/$operation"; test='scheme'},
    @{url="https://api.fabric.microsoft.com.example.invalid/v1/operations/$operation"; test='host'},
    @{url="https://notfabric.microsoft.com/v1/operations/$operation"; test='host'},
    @{url="https://analysis.windows.net/v1/operations/$operation"; test='host'},
    @{url="https://fictional.fabric.microsoft.com/v1/operations/$operation"; test='origin'; from=$regional},
    @{url="https://fictional.fabric.microsoft.com/v1/operations/$operation"; test='origin'; from=$null},
    @{url="https://api.fabric.microsoft.com:8443/v1/operations/$operation"; test='port'},
    @{url="https://invented@api.fabric.microsoft.com/v1/operations/$operation"; test='userInfo'},
    @{url="https://api.fabric.microsoft.com/v1/operations/${operation}#invented"; test='fragment'},
    @{url="https://api.fabric.microsoft.com/v1/operations/${operation}?private=invented"; test='query'},
    @{url="https://api.fabric.microsoft.com/v1/operations/${operation}/unrecognized"; test='path'},
    @{url="https://api.fabric.microsoft.com/v1/operations/------------------------------------"; test='path'},
    @{url="https://api.fabric.microsoft.com/v1/other/../operations/$operation"; test='path'}
)
foreach ($entry in $denied) {
    $from = if ($entry.ContainsKey('from')) { $entry.from } else { $api }
    $before = $fake.receipts.Count
    try { $null = Assert-FabricUrl $run $entry.url operationLocation $from; throw 'URL unexpectedly accepted.' }
    catch {
        Assert-Case ($_.Exception.Message -ceq 'Fabric URL refused. See private receipt: invented-receipt.json') 'An unexpected operation URL must be refused.'
    }
    Assert-Case ($fake.receipts.Count -eq ($before + 1) -and $fake.receipts[-1].failedTest -ceq $entry.test) "Expected refusal predicate: $($entry.test)."
}
try { $null = Assert-FabricUrl $run "//example.invalid/v1/operations/${operation}?private=invented" operationLocation $api; throw 'Relative URL accepted.' }
catch {
    Assert-Case ($_.Exception.Message -ceq 'Fabric URL refused. See private receipt: invented-receipt.json') 'A protocol-relative URL must be refused.'
}
Assert-Case (!$fake.receipts[-1].scheme -and $fake.receipts[-1].host -ceq 'example.invalid' -and
    $fake.receipts[-1].path -ceq '/v1/operations/<id>') 'A refused protocol-relative URL still has a host and masked path.'

$run.Api = {
    param($method,$uri)
    if ($method -cne 'GET' -or $uri -cne $api) { throw 'Refused continuation was requested.' }
    @{ StatusCode=200; Content=(@{value=@(); continuationUri="https://fictional.fabric.microsoft.com/v1/workspaces/$other/sqlDatabases?continuationToken=invented"} | ConvertTo-Json) }
}
try { $null = Get-Items $run; throw 'Continuation unexpectedly accepted.' }
catch {
    Assert-Case ($_.Exception.Message -ceq 'Fabric URL refused. See private receipt: invented-receipt.json') 'Cross-workspace pagination must stop before transport.'
}
Assert-Case ($fake.receipts[-1].callSite -ceq 'listContinuation' -and $fake.receipts[-1].failedTest -ceq 'path' -and
    $fake.receipts[-1].path -ceq '/v1/workspaces/<id>/sqlDatabases') 'Continuation refusal must record a masked workspace.'

$pageUrls = [Collections.Generic.List[string]]::new()
$run.Api = {
    param($method,$uri)
    if ($method -cne 'GET') { throw 'Pagination must only list.' }
    $pageUrls.Add($uri)
    $next = if ($uri -ceq $api) { "${regional}?continuationToken=invented" }
        else { "${regional}?continuationToken=chained" }
    @{ StatusCode=200; Content=(@{value=@(); continuationUri=$next} | ConvertTo-Json) }
}
try { $null = Get-Items $run; throw 'Regional continuation unexpectedly chained.' }
catch {
    Assert-Case ($_.Exception.Message -ceq 'Fabric URL refused. See private receipt: invented-receipt.json') 'An alternate host cannot authorize a further alternate request.'
}
Assert-Case ($pageUrls.Count -eq 2 -and $pageUrls[1] -ceq "${regional}?continuationToken=invented" -and
    $fake.receipts[-1].failedTest -ceq 'origin') 'Only the continuation returned directly by the exact API may use the alternate host.'
'Fabric URL simulation: accepted paths and destinations, blocked chaining, and scrubbed refusals.'

$failures = [Collections.Generic.List[object]]::new()
$waits = [Collections.Generic.List[double]]::new()
$calls = [Collections.Generic.List[string]]::new()
$state = @{ attempt=0; exists=$true; fault=0 }
$run.FailureJournal = { param($entry) $failures.Add($entry) }
$run.RetryDelay = { param($seconds) $waits.Add($seconds) }
$run.Api = {
    param($method,$uri)
    $calls.Add($method)
    switch (++$state.attempt) {
        1 { throw [TimeoutException]::new("Operation $operation timed out.") }
        2 { throw [Net.Sockets.SocketException]::new([int][Net.Sockets.SocketError]::ConnectionReset) }
        3 { return @{ StatusCode=429; Headers=@{'Retry-After'='9'} } }
        4 { return @{ StatusCode=200; Content='{}' } }
    }
}
$reply = Invoke-FabricRequest $run listContinuation GET "${regional}?continuationToken=invented" @(200)
Assert-Case ($reply.StatusCode -eq 200 -and $state.attempt -eq 4 -and ($waits -join ',') -ceq '1,2,9') 'A read must retry timeout, reset and throttling with bounded Retry-After aware waits.'
Assert-Case ($failures.Count -eq 3 -and $failures[0].callSite -ceq 'listContinuation' -and
    $failures[0].method -ceq 'GET' -and $failures[0].host -ceq 'fictional.analysis.windows.net' -and
    $failures[0].path -ceq '/v1/workspaces/<id>/sqlDatabases' -and $failures[0].exceptionType -ceq 'System.TimeoutException' -and
    $failures[0].message -ceq 'Operation <id> timed out.' -and $failures[2].status -eq 429 -and
    ($failures.attempt -join ',') -ceq '1,2,3' -and
    ($failures | ConvertTo-Json -Compress) -notmatch "$workspace|$operation|continuationToken|invented") 'Read failures must preserve diagnostic shape and attempts without identifiers or queries.'

foreach ($status in 503,403) {
    $state.attempt=0
    $state.fault=$status
    $run.Api = { $state.attempt++; @{ StatusCode=$state.fault } }
    try { $null = Invoke-FabricRequest $run getItem GET "$api/$owned" @(200); throw 'Failed read succeeded.' }
    catch { Assert-Case ($_.Exception.Message -like 'Fabric getItem failed*') 'An exhausted or denied read must stop.' }
    $expected = if ($status -eq 503) { 4 } else { 1 }
    Assert-Case ($state.attempt -eq $expected) 'Only transient reads use the bounded retry budget.'
}

$state.attempt=0
$run.Api = { $state.attempt++; @{ StatusCode=200; Content='not json' } }
try { $null = Get-Items $run; throw 'Malformed response succeeded.' }
catch { Assert-Case ($_.Exception.Message -like 'Fabric listItems failed*') 'A malformed response must fail safely.' }
Assert-Case ($state.attempt -eq 1 -and $failures[-1].status -eq 200 -and $failures[-1].exceptionType) 'Unusable JSON must retain its HTTP status and parse failure.'

$run.Pending.Clear()
$run.Owned.Clear()
$calls.Clear()
$state.exists=$false
$run.Api = {
    param($method,$uri)
    $calls.Add($method)
    if ($method -eq 'POST') {
        $state.exists=$true
        throw [TimeoutException]::new('The request timed out.')
    }
    $value = if ($state.exists) { @{ id=$owned; displayName='owned' } }
    @{ StatusCode=200; Content=(@{value=@($value)} | ConvertTo-Json -Depth 4) }
}
Assert-Case ((New-ScratchItem $run 'owned') -eq $owned -and ($calls -join ',') -ceq 'GET,POST,GET' -and
    $run.Owned['owned'] -eq $owned) 'A lost create response must recover the exact owned id, not replay POST.'

$run.Pending.Clear()
$run.Owned.Clear()
$run.Pending.Add('owned')
$run.Owned['owned'] = $owned.ToString()
foreach ($scenario in 'accepted','notAccepted','failsAgain') {
    $calls.Clear()
    $state.exists=$true
    $state.delete=0
    $run.Api = {
        param($method,$uri)
        $calls.Add($method)
        if ($method -eq 'DELETE') {
            Assert-Case ($uri -ceq "$($run.Base)/items/${owned}?hardDelete=true") 'Delete must use exactly the recorded id.'
            $state.delete++
            if ($state.delete -eq 1 -or $scenario -eq 'failsAgain') {
                if ($scenario -eq 'accepted') { $state.exists=$false }
                throw [TimeoutException]::new('The request timed out.')
            }
            $state.exists=$false
            return @{ StatusCode=204 }
        }
        $value = if ($state.exists) { @(@{ id=$owned; displayName='owned' }) } else { @() }
        @{ StatusCode=200; Content=(@{value=@($value)} | ConvertTo-Json -Depth 4) }
    }
    try {
        $null = Remove-OwnedItems $run
        Assert-Case ($scenario -ne 'failsAgain') 'A second delete failure must stop.'
    } catch { Assert-Case ($scenario -eq 'failsAgain' -and $_.Exception.Message -like '*failed again*') 'Delete must fail after its second failure.' }
    $expected = if ($scenario -eq 'accepted') { 'DELETE,GET,GET' } else { 'DELETE,GET,DELETE,GET' }
    Assert-Case (($calls[0..3] -join ',') -ceq $expected -and
        $state.delete -eq $(if ($scenario -eq 'accepted') { 1 } else { 2 })) 'Delete must reconcile by id before any repeat and never repeat an accepted or twice-failed delete.'
}

$state.attempt=0
$waits.Clear()
$values = @(Invoke-SqlRequest $run compareTables READ $server {
    $state.attempt++
    if ($state.attempt -eq 1) { 999; throw [TimeoutException]::new('The request timed out.') }
    42
} -RetryRead)
Assert-Case (($values -join ',') -ceq '42' -and $state.attempt -eq 2) 'A SQL read retry must not emit a partial first result.'
$state.attempt=0
$calls.Clear()
try {
    Invoke-OwnedPublish $run $owned $server publish {
        $state.attempt++
        throw [TimeoutException]::new('Server=private;Database=private;AccessToken=private')
    }
    throw 'Failed publish succeeded.'
} catch { Assert-Case ($_.Exception.Message -like 'SQL publish failed*') 'A failed publish must stop.' }
Assert-Case ($state.attempt -eq 1 -and ($calls -join ',') -ceq 'GET' -and $failures[-1].method -ceq 'PUBLISH' -and
    $failures[-1].exceptionType -ceq 'System.TimeoutException' -and
    $failures[-1].message -notmatch 'Server=|Database=|AccessToken=|private') 'Publish must check the recorded target without replay, and never leak a connection string.'
'Request simulation: bounded read recovery, denied reads, reconciled delete and unrepeated publish.'
