function Assert-SyntheticCases($Cases) {
    $fixtures = Join-Path $PSScriptRoot '..\..\..\testkit\fixtures\access'
    foreach ($name in @('zero','wide') + @(1..6 | ForEach-Object { "synthetic$_" })) {
        $case = @($Cases | Where-Object name -ceq $name)
        if ($case.Count -ne 1) { throw "Synthetic checks need the $name case." }
        if ($name -in 'zero','wide') {
            $table = if ($name -eq 'zero') { 'Bits' } else { 'Wide' }
            if ($case[0].tables.Count -ne 1 -or $case[0].tables[0].name -cne $table -or
                $case[0].tables[0].hashes.Count -ne 1) { throw 'Unexpected supplemental fixture.' }
            continue
        }
        $reference = Join-Path $fixtures "$name\oracle"
        $oracle = Read-Json (Join-Path $reference 'oracle.json')
        foreach ($t in $case[0].tables | Where-Object carried) {
            $ref = @($oracle.tables | Where-Object name -ceq $t.name)
            if ($ref.Count -ne 1 -or !$ref[0].rows -or
                @(Compare-Hashes @(Get-Content -LiteralPath (Join-Path $reference ($ref[0].rows.file -replace '\.rows$','.hashes'))) $t.hashes).Count) {
                throw 'Mutation checks require the committed invented fixture rows.'
            }
        }
    }
}

function Invoke-SyntheticTransaction($Run, $Connection, [string]$Kind, [scriptblock]$Action) {
    $server = $Connection.DataSource
    $tx = Invoke-SqlRequest $Run "begin$Kind" BEGIN $server { $Connection.BeginTransaction() }
    $first = $cleanup = $null
    try { & $Action $tx }
    catch { $first = $_ }
    finally {
        try { Invoke-SqlRequest $Run "rollback$Kind" ROLLBACK $server { $tx.Rollback() } }
        catch { $cleanup = $_ }
        finally {
            try { Invoke-SqlRequest $Run "dispose$Kind" DISPOSE $server { $tx.Dispose() } }
            catch { if (!$cleanup) { $cleanup = $_ } }
        }
    }
    if ($first -and $cleanup) {
        throw "$($first.Exception.Message) Transaction cleanup: $($cleanup.Exception.Message)"
    }
    if ($first) { throw $first }
    if ($cleanup) { throw $cleanup }
}

function Invoke-SyntheticChecks($Run, $Case, $Connection, [scriptblock]$Publish, [string]$Receipts) {
    $tests = switch -CaseSensitive ($Case.name) {
        'synthetic2' {
            @{ name='null to empty'; key=2; table='Shelf'; missing=1; extra=1
               sql="UPDATE [dbo].[Shelf] SET [Notes]=N'' WHERE [ShelfId]=2;" }
        }
        'synthetic3' {
            @{ name='decrease integer'; key=1; table='Order Details'; missing=1; extra=1
               sql='UPDATE [dbo].[Order Details] SET [Qty/Box]=[Qty/Box]-1 WHERE [Order ID]=1;' }
            @{ name='append space'; key=1; table='Order Details'; missing=1; extra=1
               sql="UPDATE [dbo].[Order Details] SET [Name]=[Name]+N' ' WHERE [Order ID]=1;" }
            @{ name='swap fields'; key=1; table='Order Details'; missing=1; extra=1
               sql='UPDATE [dbo].[Order Details] SET [Qty/Box]=[Ünits per Box], [Ünits per Box]=[Qty/Box] WHERE [Order ID]=1;' }
        }
        'synthetic5' {
            @{ name='change double'; key=@(1,'one'); table='Pair'; missing=1; extra=1
               sql="UPDATE [dbo].[Pair] SET [V]=1.5000000000000002E0 WHERE [A]=1 AND [K]=N'one';" }
            @{ name='remove duplicate'; table='Loose'; missing=1; extra=0
               sql="DELETE TOP (1) FROM [dbo].[Loose] WHERE [N]=7 AND [S]=N'same';" }
            @{ name='add row'; table='Loose'; missing=0; extra=1
               sql="INSERT INTO [dbo].[Loose] ([N],[S]) VALUES (9,N'invented');" }
        }
        'zero' {
            @{ name='positive zero'; key=1; table='Bits'; missing=1; extra=1
               sql='UPDATE [dbo].[Bits] SET [F]=0.0E0 WHERE [Id]=1;' }
        }
    }
    $receipt = [ordered]@{ mutations=@(); republished=$false }
    foreach ($test in $tests) {
        $delta = @(Invoke-SyntheticTransaction $Run $Connection Mutation {
            param($tx)
            $rows = @(Read-SqlChecked $Run $Connection $tx mutateRow ($test.sql + ' SELECT @@ROWCOUNT;') -Mutation)
            if ($rows.Count -ne 1 -or $rows[0] -ne 1) { throw 'Expected to mutate exactly one invented row.' }
            $changed = Compare-Tables $Case { param($sql) Read-SqlChecked $Run $Connection $tx compareMutation $sql }
            $failed = @($changed.tables | Where-Object { !$_.matched })
            if ($changed.matched -or $failed.Count -ne 1 -or $failed[0].name -cne $test.table) {
                throw 'Synthetic mutation did not surface exactly the expected changed table.'
            }
            $delta = $failed[0].differences
            $missing = [int]($delta | Where-Object missing -gt 0 | Measure-Object missing -Sum).Sum
            $extra = -[int]($delta | Where-Object missing -lt 0 | Measure-Object missing -Sum).Sum
            if ($missing -ne $test.missing -or $extra -ne $test.extra) { throw 'Unexpected mutation hash occurrences.' }
            $delta
        })
        if (!(Compare-Tables $Case { param($sql) Read-SqlChecked $Run $Connection $null compareRollback $sql }).matched) {
            throw 'G0 did not match after rollback.'
        }
        $receipt.mutations += @{ name=$test.name; key=$test.key; table=$test.table; differences=$delta; rolledBack=$true }
        Write-Receipt (Join-Path $Receipts "$($Case.name)-synthetic.json") $receipt
    }
    if ($Case.name -cmatch '^synthetic[2-6]$') {
        $Connection.Close()
        & $Publish republish
        Invoke-SqlRequest $Run reopenConnection CONNECT $Connection.DataSource { Open-ReadbackConnection $Run $Connection } -RetryRead
        if (!(Compare-Tables $Case { param($sql) Read-SqlChecked $Run $Connection $null compareRepublish $sql }).matched) {
            throw 'G0 did not match after republish.'
        }
        $receipt.republished = $true
    }
    if ($Case.name -ceq 'synthetic3') {
        $receipt.nextAutoNumber = Invoke-SyntheticTransaction $Run $Connection AutoNumber {
            param($tx)
            $next = @(Read-SqlChecked $Run $Connection $tx insertAutoNumber @'
INSERT INTO [dbo].[Order Details] ([Unit Price],[100% Done?])
OUTPUT inserted.[Order ID] VALUES (3.25,0);
'@ -Mutation)[0]
            if ($next -ne 3) { throw 'Unexpected next AutoNumber.' }
            $next
        }
    }
    if ($Case.name -ceq 'wide') {
        $receipt.columns = @(Read-SqlChecked $Run $Connection $null countWideColumns "SELECT COUNT(*) FROM sys.columns WHERE object_id=OBJECT_ID(N'dbo.Wide')")[0]
        if ($receipt.columns -ne 255) { throw 'Expected 255 wide-table columns.' }
    }
    Write-Receipt (Join-Path $Receipts "$($Case.name)-synthetic.json") $receipt
}
