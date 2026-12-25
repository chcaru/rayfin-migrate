# Verify Access tables and saved query views in Fabric

The opt-in `verify-fabric.ps1` in the parent folder publishes generated DACPACs to disposable SQL database
items and compares table counts and every row-hash occurrence over SQL. It checks for
missing and extra tables or views across schemas, excluding only views the service marks
as shipped, and confirms that refused tables are absent. For query views it checks
column names, order and types (including facets) and compares the bag of row hashes from
the paired hash view with the exported DAO result, including duplicates. For joins,
the report names each column's table and field. The expected name and type are those of
Access's result; the expected width is that of the reported field in the export. A reported
alias must equal the result's name exactly. For an empty join only column names, order,
types and widths are checked, not source fields or join keys. Table readback
does not check table types or constraints. The runner does not exercise the app or connector,
check Access relationships, or test Fabric REST deployment of a database definition.
The `access data` command remains offline.

## Prepare inputs offline

Use licensed 64-bit Access and matching DAO in an interactive Windows profile, and
Windows PowerShell 5.1 for generation and export. Use 64-bit PowerShell 7.6 or newer
for the readback. Install .NET SDK 11.0.101: `global.json` pins that SDK with no
roll-forward. The generated project uses Microsoft.Build.Sql SDK 2.1, and the
publisher uses DacFx 170.6.60. From the repository root in PowerShell:

```powershell
Push-Location .\crates\access\export\fabric
try { dotnet build DacHost.csproj --artifacts-path ..\..\..\..\target\access-fabric }
finally { Pop-Location }
$dacHost = '.\target\access-fabric\bin\DacHost\debug_win-x64\DacHost.dll'
```

The DACPAC publisher and SQL client run in the PowerShell process. Azure CLI's
tokens are held in memory: they never appear on a command line or in runner
diagnostics, including with `-Debug` or `-Verbose`.
PowerShell parameter tracing such as `Trace-Command`, or module logging that
records command parameter values, can record a token. Do not run on a host that
records those values.

Build the six inputs using `synthetic1.ps1` through `synthetic6.ps1`, as described in
the `synthetic/README.md` in the parent folder. From that same parent folder, build `zero.accdb` and `wide.accdb` with
`synthetic/readback-edges.ps1 -Directory <new-folder>`. Export each database with
`export.ps1`, run `rayfin-migrate access data <bundle> --out <project>` without
`--summary` (save stdout as the private report), and run
`dotnet build <project>\database.sqlproj`. Specify each bundle, report and resulting
`database.dacpac` in a JSON array, with paths relative to that file or absolute:

```json
[
  {
    "name": "invented",
    "bundle": "invented-bundle",
    "report": "invented-data.json",
    "dacpac": "invented-project/bin/Debug/database.dacpac",
    "expectedQueries": 1,
    "expectedQueryRows": 3,
    "expectedQueryIds": ["q0001"]
  }
]
```

For any export with saved queries (even if there are only query-description failures),
freeze `expectedQueries` and `expectedQueryRows` from reviewed acceptance evidence before
running the converter. A positive view count also requires the exact, unique, case-sensitive
`expectedQueryIds` array. With zero views, specify both counts as `0` and omit the IDs or
give an empty array. A bundle with no saved queries needs none of these fields. Optional
`countsOnly: true` suppresses names and row hashes in the comparison receipts for
sensitive query cases; keep the case file and full converter report private either way.
The checker cannot distinguish a swap of two views with the same schema and the same rows.

The invented readback cases use these frozen counts:

| Case | Parent tables / rows | Child tables / rows | Query views / rows |
|---|---:|---:|---:|
| Synthetic 3 | 2 / 2 | 0 / 0 | 2 / 4 |
| Synthetic 4 | 2 / 5 | 0 / 0 | 1 / 2 |
| Attachments | 1 / 3 | 2 / 7 | 0 / 0 |
| Query star | 3 / 5 | 0 / 0 | 3 / 5 (one schema-only) |
| Query calculated | 1 / 6 | 1 / 1 | 1 / 6 |

Use `expectedQueryIds: ["q0001", "q0002"]` for Synthetic 3 and
`expectedQueryIds: ["q0001"]` for Synthetic 4 and Query calculated.
Use `expectedQueryIds: ["q0001", "q0002", "q0003"]` for Query star, including its
schema-only view. Both new query cases use format 2 exports. Synthetic 1, 2 and 5 have saved
queries but no carried views: give `expectedQueries: 0` and `expectedQueryRows: 0`
and omit the IDs or give an empty array.

For the full set of invented checks, use names `synthetic1` through `synthetic6`, `zero`
and `wide`, and pass `-SyntheticChecks`. This also requires the committed synthetic
rows for the six fixtures. It runs eight rollback mutations in the disposable copies,
republishes Synthetic 2 through 6, checks the next AutoNumber and counts the wide
table's columns. Only these invented cases are mutated. Other sources, including the
public sample described in the Access guide, use readback only.

For calculated text, generate the two invented databases with
`synthetic/calculated-text.ps1 -Directory <new-folder>`. Export, build and run
readback for each separately, without `-SyntheticChecks`. This compares full
row hashes, including computed values, not individual cells or an in-place edit.

For attachments, use an export with per-occurrence evidence. Readback compares
the SQL hash of each child's key, occurrence, metadata and stored bytes with the
hash in the exporter's attachment part. The converter report supplies the
carried table names and counts, not the expected hashes.

For the pinned template, download the Starter edition and verify its size and
SHA-256 against the [Access sample](../../../../docs/sources/access.md#samples).
In an interactive Windows PowerShell 5.1 session, start an owned `Access.Application`
COM instance, set `AutomationSecurity = 3` and verify it reads back as `3`.
Use `NewCurrentDatabase($databasePath, 12, $templatePath)` with absolute private paths
and a new `.accdb` destination. Close the two startup forms without saving, then close
the database and quit that instance. Stop on any extra object, prompt or failure to close.
If `Quit()` leaves Access running, end only that instance after confirming its
process ID. If you cannot identify it, stop without exporting.
The default export refuses `AutoExec`; use `export.ps1 -Database $databasePath -Out
<new-bundle-folder> -AllowAutoExec` only for this verified pin. `-EngineOnly`
retains rows and hashes but does not produce the complete bundle for `access data`.
Add its project, report and bundle to the cases array.

Preflight from the repository root (adjust the paths to your private files):

```powershell
$runner = '.\crates\access\export\verify-fabric.ps1'
$cases = 'C:\readback\cases.json'
$queryCli = '.\target\debug\rayfin-migrate.exe'
& $runner -CasesFile $cases -DacHost $dacHost -QueryCli $queryCli `
    -ReceiptDirectory 'C:\readback\preflight'
```

Without `-Live`, it loads DACPACs and validates report counts, the frozen query set
and exporter hash evidence without a sign-in or a Fabric call. With query views, the
runner uses the hidden `access query-hashes` helper of `-QueryCli` to read private DAO
occurrences from the verified export; its output must not be shared. Preflight does not construct
an endpoint connection string, authenticate, publish, or read SQL.

## Run on a scratch workspace

Use an active Fabric capacity that supports SQL database items. Sign the Azure CLI
into the workspace's tenant (`az login --tenant <tenant-id>`). Use the
[Contributor workspace role](https://learn.microsoft.com/en-us/fabric/database/sql/create)
or higher and verify Fabric create/list/delete and SQL connect, DDL, DML and read
rights, including mutation rights for the invented checks. Port 1433 must allow
encrypted SQL connections. Supply a private workspace JSON file of this form:

```json
{"workspaceId":"00000000-0000-0000-0000-000000000000"}
```

From the same PowerShell session, run all nine prepared cases:

```powershell
& $runner -Live -SyntheticChecks -CasesFile $cases -DacHost $dacHost -QueryCli $queryCli `
    -WorkspaceFile 'C:\readback\workspace.json' -ReceiptDirectory 'C:\readback\live' -WorkSeconds 1200
```

`-WorkSeconds` accepts 60 to 1200 seconds (default 900); use 1200 for all nine
cases. The runner waits at most 90 seconds per publish, or the remaining work
time if shorter; the DacFx command limit is at most 60 seconds. A blocked DacFx
connection may outlast the wait. The runner requests cancellation, does not replay
the publish, and cleans up the recorded item without waiting for DacFx to return.
SQL connect and read-command timeouts are 10 seconds.
Relative workspace and receipt paths start from the caller's PowerShell location.
The runner does not resume or pause capacity. Active capacity time is billed:
budget about 25 minutes for nine cases, including cleanup. Verify cleanup and
pause the capacity afterwards, even after a failure, if you resumed it for
this run. Never pause a capacity others are using.

The [complete nine-project run](../../../../docs/sources/access-sql-evidence.md#complete-readback-with-the-repository-runner-2026-12-22)
took 13.20 capacity minutes, including removal and verification of all nine database items.

Keep the ownership journal,
per-table receipts, configuration, reports, bundles and projects outside version
control. Reports and receipts can contain names, ids and row hashes.

The runner creates uniquely named items with one POST each, polls Fabric only at
validated operation URLs and correlates by exact name. It does not follow redirects.
Operation URLs must be HTTPS operation state or result routes. Continuation URLs
must be HTTPS list routes in the same workspace. The API host is
`api.fabric.microsoft.com`; subdomains of `fabric.microsoft.com` and
`analysis.windows.net` are accepted only for URLs returned by a request directly
to that API host in the current run. If a link is refused, `fabric-urls.json`
records its call site, failed check, scheme, host and masked path, never its query.

Failed requests produce a private `request-failures.json` with the call site,
method, masked destination, HTTP status when available, exception type, scrubbed
message and attempt number, including recognized Fabric error codes and SQL
error numbers when available. Unrecognized codes are marked, and arbitrary
provider text is redacted. Tokens are renewed before expiry; a first Fabric
HTTP 401 triggers one renewal and can
retry a read, not a create or publish. Fabric reads and SQL reads outside a transaction may retry transient
timeouts and connection resets up to three times. Fabric reads also retry HTTP
429 and 5xx with growing waits that honor `Retry-After` within the run deadline.
On an ambiguous create the runner looks for the exact scratch name, without
posting again. A failed publish checks for the recorded target but is not
replayed: the target's existence does not prove what the publish applied.
A transient delete failure permits at most one repeat, only after a list still
shows its recorded id. SQL writes and transaction-bound reads are not retried.

To observe just the create response and any list continuations, use
`verify-fabric.ps1 -Observe -WorkspaceFile <json> -ReceiptDirectory <new-private-folder>`.
This creates one database, records scrubbed URL shapes and correlates by name
without polling the operation, loading a DACPAC or opening a SQL connection.

Both modes delete only recorded owned IDs in a `finally` block and verify their
absence from the active list. The runner requests `hardDelete=true` through the
workspace items API, which requires the workspace Admin role. If the caller
lacks that right, the runner uses the plain SQL database delete. Its result
means deleted from the list; recoverable until the retention period ends.
If the hard-delete request returns `FeatureNotAvailable`, `UnsupportedItemType`
or `TenantSwitchDisabled`, the runner uses the plain SQL database delete regardless
of the error's HTTP status. In those cases the plain delete is permanent.
Fabric's [item recovery documentation](https://learn.microsoft.com/en-us/fabric/admin/retention-recovery)
lists SQL databases; the default retention is three days and the tenant setting
can change it. Absence from the active list by itself is not proof of permanent deletion.
The live cleanup reserve of four minutes starts when cleanup starts.
Press Ctrl+C once to stop the work, then allow cleanup to finish. The console
reports the stop and whether cleanup is verified or requires follow-up. The private
`cleanup.json` records whether the run was stopped, its original failure if
any, each DELETE's mode, returned HTTP status and operation reference when
provided, and whether the owned databases were verified absent from the active list. Both the console
and receipt identify a create request in flight at stop and count any creates
still unconfirmed after cleanup, even when no item ID was recorded.
Requests already sent to Fabric can still take time to settle.
Live verification stops on mismatches and reads the rollback state before
continuing. If a synthetic check and its rollback both fail, the original error
is reported first. Sign-in, permissions, timeouts, missing items and failed cleanup
are failures, not skipped passes.

If interrupted or cleanup fails, use `ownership.json` and `cleanup.json` in the
private receipt directory. Verify the workspace and recorded item id before
deleting the individual SQL database in the Fabric portal; alternatively use
`DELETE https://api.fabric.microsoft.com/v1/workspaces/{workspaceId}/sqlDatabases/{itemId}`
and verify absence by listing. A plain delete can leave the database recoverable.
For an unresolved pending create, first reconcile
the exact journaled name (prefix `rfm_access_readback_`) to one item and record its
id. Never delete by prefix or blindly repeat the DELETE.

## What is not proven

Live hash evidence covers Yes/No, Byte, Integer, Long, Double, Currency, Date,
Text and Long Text. BigInt, Single, Decimal, GUID and OLE have SQL snapshots
only, not live hash evidence. Coverage on private databases is not measurable on
the public samples.

A Fabric round trip on 2026-12-23 matched 3 parent row hashes in 1 parent table and
7 attachment hashes in 2 child tables for an invented export, including one parent
with no attachments. The pinned template matched 233 parent row hashes in 9 parent
tables and 9 attachment hashes in 1 child table. Neither case had an unexpected
table or view. Both scratch databases were hard-deleted (HTTP 200) and verified
absent from the active list. The round trip was repeated after the final cleanup
correction, with the same counts and two hard deletes. Plain-delete fallbacks
were tested only with stand-ins. See the [Access guide](../../../../docs/sources/access.md)
and [export bundle notes](../README.md) for what was not shown: maximum-size live
publishing, compressed storage inside Access, and non-null flags, timestamps
and URLs from Access rather than stand-ins.

CI does not run the PowerShell scripts. Run `proofs/fabric-readback.ps1` and
`proofs/fabric-runner.ps1` from the parent folder with PowerShell 7.6. Retries,
token expiry and renewal, failure redaction, cancellation, destination refusals,
ambiguous create responses and failed-delete reconciliation were exercised with
stand-ins, not observed in the complete run. The connection-string proof parses
an invented connection string without connecting. The publish deadline proof
compiles the host against a stand-in that ignores cancellation; it does not
exercise DacFx deployment. No live stop or rollback failure was observed.
