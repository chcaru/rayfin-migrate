# Access export bundle, versions 1 and 2

A bundle contains two accounts of one Access database: a cleaned template that Access
saved, and the engine's inventory and values. The package is a second witness, not the
source of the bundle's row values. The reader in `rfm-access` needs neither Access nor its
database engine.

A bundle contains private database values, including rows, expressions and whole attached files.
The exporter removes saved timestamps and printer blocks and represents structured connections
by kind and digest, not by their original strings. With `-FormsSources` it also holds your
Windows regional settings.
The inventory of a standalone template keeps its original values and is private too.
Only the inventory command's `--summary` is intended for sharing counts.

## Files and publication

```text
package.accdt
oracle/
  oracle.json
  tables/<id>.rows
  tables/<id>.hashes
  tables/<id>-a<n>.jsonl
  queries/<id>.rows
export.log
forms-sources.json     only with -FormsSources
```

`package.accdt` is the template including rows. `oracle.json` indexes the package, every
exported table's row and hash files, each complete version 2 attachment part,
and every exported query result. The table and query folders
exist only if they contain an indexed file. A reader refuses other files and directories,
including `.work`, links, and junctions. Two root files are exceptions: `export.log` and
`forms-sources.json`. The writer produces `export.log` for a person, without object names,
values, host details, or a time of export. Neither file is indexed and the bundle reader
never opens either.

The writer requires an absent or empty output folder. Neither the output folder nor
its `.work` may itself be a link or junction. The writer keeps private copies in
`<Out>\.work` and removes its work folder before publishing `oracle.json`. If the
export is ended from outside, or an interrupt leaves Access running, `<Out>\.work`
can keep up to three database copies. The export advises deleting `<Out>\.work`
after its processes have stopped only if it created `.work`. It names `<Out>`
instead only if it also created `<Out>`. If `.work` holds a link or a folder the
export did not create, cleanup leaves it alone and gives no delete advice.
Failed cleanup preserves refusal and error exit codes, but an otherwise successful
run, including engine-only, exits 1 without publishing a complete manifest.

Use an output folder outside any synced location. OneDrive or a similar service
can upload the private copies in `.work` during the export and keep them in the
cloud after the exporter removes them from the machine. Use a folder that only
you can write to. Another program that can write to `<Out>` during the export
could replace `.work` with a link between the check for links and the deletion
of its files.

The first time the link check encounters a reparse point, as on a synced folder,
Windows PowerShell compiles a small helper with the .NET compiler. If policy
blocks compilation, the exporter refuses with exit 2 and asks for an output
folder that is not synced.

Write the manifest to a temporary file beside its final name, with `"complete": true` as
the final member, then rename it into place. A partial manifest, a missing manifest, or a
manifest not marked complete is never a successful export. Two exports of the same
database on the same Windows and .NET Framework build and, with `-FormsSources`, the same
regional settings must produce identical files.

Text is UTF-8 without a byte order mark, with LF line endings. Paths in the oracle use `/`
and are relative to `oracle/`. Table ordinals are `t0001`, `t0002`, and so on; query
ordinals are `q0001`, `q0002`, and so on. The numeric part has at least four digits. Each
sequence starts at one, ordering names by their UTF-16 code units, not by locale and
without folding case. A database name is never used in a filesystem path.

From the clone's root, export a database you own or trust. Use an input file
and an unused output path outside the clone:

```powershell
powershell.exe -NoProfile -File .\crates\access\export\export.ps1 -Database ..\synthetic.accdb -Out ..\private-access-export
```

If the PowerShell host's policy is `Restricted`, allow scripts for that one process.

To regenerate the test fixtures, see [synthetic Access databases](synthetic/README.md).
To publish generated SQL projects to an isolated scratch workspace and compare their
rows over SQL, see [Fabric SQL readback](fabric/README.md). The exporter and
`access data` themselves do not deploy anything.

The exporter runs on Windows PowerShell in the engine's bitness. Add `-EngineOnly` to
inspect only a private database copy without starting Access. That mode leaves
`<Out>\engine-oracle.json` with `package: null` and `complete: false`. It does
not write `oracle\oracle.json` and cannot produce a complete bundle. The exporter
refuses compiled or password-protected databases and databases with a lock file beside them.

Add `-FormsSources` to a complete export to write `<Out>\forms-sources.json` for `access forms`.
The private record holds saved-query and field names, field type codes, sizes, precision
and scale, and your Windows regional settings, including Access's month and day names.
Unread queries have a reason and, when available, an engine error number.
The file has no rows, SQL, connection paths or credentials. A field name can hold a value
from your data in one case: a query that reads a crosstab without fixed headings.
It is limited to 8 MiB and is installed before the complete bundle manifest. Do not combine
`-FormsSources` with `-EngineOnly`. If the export stops late, a `forms-sources.json.pending`
can stay in the output folder. It is private too: delete it after the export's processes
have stopped.

The version 2 record's `packageSha256` is the SHA-256 of the final cleaned
`package.accdt`. A byte-for-byte renamed copy still matches. `access forms` refuses
version 1 records and records for a different package. Use the `export.ps1` that came
with your version of the tool. The digest does not check regional settings; if you
change them, export again and use the new record.

`-TimeLimitSeconds` defaults to 900 and accepts 1–3,600. Access opens a separate private
copy with code disabled. The exporter removes startup properties from that copy and
checks that none remains; if one remains, the export stops before Access starts.
The original and the engine copy are not changed. The package is saved from that copy,
so it does not carry the removed properties. `startsWith` reports the original
startup macro and form flags.

The exporter refuses a database with an `AutoExec` macro with exit 2 before starting
Access. Use `-AllowAutoExec` only if you trust what that macro does. With that switch,
its startup actions may run. `-EngineOnly` never starts Access, so it exports such a
database without the switch.

By default no startup form, menu bar, ribbon or `AutoExec` macro runs. The copy keeps
its linked tables and pass-through queries. The calls to `SaveAsTemplate` and
`GetHiddenAttribute` may still reach a linked file, share or ODBC source with your
credentials. ODBC access during package export has not been measured. The exporter
closes any open objects without saving.

On Access 16.0.20729.20100 (64-bit), with an exclusive open, the window hidden
and code disabled, `OpenForm` in macros named `AutoExec` and `autoexec` opened a
test form. A macro named `ＡｕｔｏＥｘｅｃ` did not open it. The default exporter
refused the first two copies with exit 2 and exported the third with exit 0.

On separate copies, setting `AppTitle`, setting `UseAppIconForFrmRpt` to `True`,
or setting `StartupShowDBWindow`, `StartupShowStatusBar`, `AllowFullMenus`,
`AllowSpecialKeys`, `AllowBypassKey`, `AllowShortcutMenus` or
`AllowBuiltInToolbars` to `False` did not open the test form.
Neither did an `AutoKeys` macro assigned to Ctrl+F12, with no
key sent, or a DAO `WebDisplayForm` property pointing to the test form. The full
exports of all these copies exited 0 with a 45-second time limit.

The watchdog ends only the identified Access process when it exceeds the time limit.
A hung Access run has exit code 1 and no complete manifest. An interrupt stops the
worker, but hidden Access can stay running until the watchdog deadline (900 seconds
by default). The final console line of a successful run states whether the process
needed to be ended after `Quit` and the time from the `Quit` call to process exit.
This timing is not written into the bundle.

Refusals exit with code 2, including when a startup property remains on the private copy.
`timeLimit` means the requested time limit was not positive.
The terminal finding `collectionTooLarge` reports a `limit` from this closed list.
It is not an entry in an oracle, because the export did not finish.

| `limit` | Limit |
|---|---|
| `MaxDatabaseBytes` | 2 GiB source database, checked on the opened file |
| `MaxTimeLimitSeconds` | The configured whole-export time limit, at most 3,600 seconds |
| `MaxTables` | 32,768 tables per collection |
| `MaxQueries` | 32,768 saved queries per collection |
| `MaxColumns` | 255 columns per table or query result, or fields per index or relationship |
| `MaxIndexes` | 255 indexes per table |
| `MaxRelationships` | 32,768 relationships per collection |
| `MaxDocuments` | 32,768 documents per collection |
| `MaxConnectionBytes` | 1 MiB of connection text in UTF-16 |
| `MaxParameters` | 255 parameters per saved query |
| `MaxChildOutputBytes` | 64 KiB across stdout and stderr of an exporter subprocess |

### Bundle limits

| Limit | Maximum | Basis |
|---|---:|---|
| Tables including links or saved queries | 32,768 each | Access objects per database |
| Columns per table or query result | 255 | Access columns per table |
| Name | 1,024 Unicode scalars | Template inventory's name limit |
| Rows per table or query result | 1,000,000 | Data gate |
| Statement or expression | 1 MiB UTF-8 | Version 1 |
| Encoded cell | 1 MiB | Version 1 |
| Encoded row | 4 MiB including tabs and LF | Version 1 |
| Manifest | 32 MiB | Version 1 |
| Bundle | 512 MiB including manifest and indexed files, not `export.log`; the exporter also counts `forms-sources.json` | Version 1 |
| Version 2 attachment data | 512 KiB per file, 16 MiB and 10,000 occurrences per table; 4 MiB per encoded parent line | Bounds for reading and writing child tables |

`-MaxRowsPerTable` defaults to 100,000, because the writer holds one table's rows to
sort them. The rows of a table over that count are omitted, but the table stays in
the inventory with a `tableTooLarge` finding. A query result over its own row limit
is omitted. The package Access saves still holds every local table's rows. If they
pass a package limit (2,000,000 XML nodes or 64 MiB in one part), the whole export
is refused. An oversized cell or line omits the entire table's rows and hashes, or the
entire result; never write a prefix or a substitute. A manifest or bundle over its byte
limit cannot be published. The reader enforces the format's ceilings; callers
can lower their verification byte limits without changing the format.
Do not modify the bundle directory during verification. Its file count is bounded by
the manifest's index, and the reader checks type and length on the opened file before
reading its contents.
The reader streams one encoded and decoded row at a time, with the previous
table hash for ordering. It checks file digests as it streams. A row visitor's
results are provisional until the entire bundle passes verification.

Before decoding a typed manifest, the reader limits JSON to depth 16, 262,144 total
array elements, 1,310,733 container starts and 6 MiB of encoded bytes within one string.
The memory allowance is at most 384 MiB: four times the sum of the manifest byte length
and 256 bytes per array element. The manifest types assert the largest element fits
those 256 bytes; the multiplier covers allocation growth, the input and parser scratch.

## Manifest

The following defines the object shapes and member order. The sample names and numbers are
invented; the digests show the digest of an empty file. The layout is exactly
`serde_json::to_string_pretty` plus one final LF: every object member and every array
element on its own line, two spaces per level, `: ` after a key, and no trailing spaces.
Empty arrays and objects are `[]` and `{}`. Use `\"`, `\\`, `\b`, `\f`, `\n`, `\r`, `\t`
and lowercase `\u00xx` for the other code units below U+0020. Leave all other characters
as they are. An unpaired surrogate in an oracle name or expression is a refusal (exit
code 2): report the kind and ordinal, not the text. The rows format below preserves
unpaired surrogates.

```json
{
  "format": "rayfin-migrate/access-oracle",
  "version": 2,
  "exporter": "1.1.0",
  "engine": {
    "version": "16.0",
    "bits": 64
  },
  "database": {
    "bytes": 0,
    "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
  },
  "package": {
    "bytes": 0,
    "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
  },
  "tables": [
    {
      "id": "t0001",
      "name": "Items",
      "hidden": false,
      "validationRule": null,
      "fields": [
        {
          "name": "Number",
          "typeCode": 4,
          "type": "longInteger",
          "size": 4,
          "required": true,
          "allowZeroLength": false,
          "autoNumber": false,
          "precision": null,
          "scale": null,
          "expression": null,
          "defaultValue": null,
          "validationRule": null,
          "complex": null,
          "inRow": true
        },
        {
          "name": "Parent",
          "typeCode": 4,
          "type": "longInteger",
          "size": 4,
          "required": false,
          "allowZeroLength": false,
          "autoNumber": false,
          "precision": null,
          "scale": null,
          "expression": null,
          "defaultValue": null,
          "validationRule": null,
          "complex": null,
          "inRow": true
        }
      ],
      "indexes": [
        {
          "name": "ByNumber",
          "fields": [
            {
              "name": "Number",
              "descending": false
            }
          ],
          "primary": true,
          "unique": true,
          "ignoreNulls": false,
          "required": true,
          "foreign": false
        }
      ],
      "rows": {
        "count": 0,
        "file": "tables/t0001.rows",
        "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "hashesSha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
      }
    }
  ],
  "links": [
    {
      "name": "Linked",
      "kind": "access",
      "digest": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    }
  ],
  "relationships": [
    {
      "name": "ByParent",
      "table": "Items",
      "foreignTable": "Items",
      "fields": [
        {
          "name": "Number",
          "foreignName": "Parent"
        }
      ],
      "attributes": 2,
      "enforced": false,
      "cascadeUpdate": false,
      "cascadeDelete": false
    }
  ],
  "queries": [
    {
      "id": "q0001",
      "name": "Numbers",
      "hidden": false,
      "typeCode": 0,
      "kind": "select",
      "sql": "SELECT [Number] FROM [Items];",
      "parameters": [],
      "connection": null,
      "result": {
        "columns": [
          {
            "name": "Number",
            "typeCode": 4,
            "type": "longInteger",
            "scale": null
          }
        ],
        "count": 0,
        "file": "queries/q0001.rows",
        "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
      }
    }
  ],
  "forms": [],
  "reports": [],
  "macros": [],
  "modules": [],
  "findings": [
    {
      "kind": "hiddenNotRead",
      "exporter": "1.1.0"
    }
  ],
  "complete": true
}
```

All shown members are required. The nullable fields deliberately use JSON `null`; do not
omit them. JSON numbers are integers, including counts, sizes and engine codes. All
digests are SHA-256 written in 64 lowercase hex digits. `database` describes the original
file, which is not included; `package` describes the cleaned archive.

- `tables` lists local user tables. Omit system tables beginning with `MSys` (ASCII
  case-insensitive), `~`, or `f_` and exactly 32 hexadecimal digits followed by `_`. Fields
  are in the table's order; indexes by name, their fields in index order. Expressions are
  the engine's text, or `null` when empty. Precision and scale are non-null only for
  Decimal. An unknown value `typeCode` has `type: null`. `rows: null` means the table was
  not exported; a finding gives the reason. A zero-row table has two empty files and a
  non-null index. If the engine cannot read an object's description, the object is
  omitted and named in a `readFailed` finding instead of recording an empty description.
- `complex` is null for value fields. For attachments (code 101) and multi-valued fields
  (102–109), it is `{ "kind": "attachment" | "multiValue", "parentRows": n, "entries": m }`.
  The counts are parents with at least one entry and all child entries, respectively.
  Complex fields have `inRow: false`. A calculated value field has `inRow: true`
  and its `expression` is stated. Version 1 and multi-value fields carry counts only.
  An unreadable multi-value field has null counts, `rows: null` for the table,
  and a `readFailed` finding. An attachment failure has an `attachmentFailure`
  cause on the named field instead of a payload. An engine error also records
  its numeric code, not the message or file name. Counts are kept when readable.
  Version 2 requires exactly one of `attachment` or `attachmentFailure`;
  a complete part also requires both counts.
- A complete version 2 attachment field adds `attachment: { file, sha256 }` to
  `complex`. Its `tables/<table-id>-a<one-based-field-ordinal>.jsonl` contains one
  object per parent row: `key` holds canonical values in primary-key order, with
  types taken from the declared parent fields; `files` holds the complete list.
  `[]` means no children. Each entry has Base64 `bytes`, `byteLength`, `sha256`,
  and nullable `name`, `type`, `flags`, `timestamp` and `url`. An empty byte
  string means a zero-byte file. The exporter asks DAO for the original file,
  not its storage representation, and hashes those original bytes. Each occurrence's
  `rowSha256` covers the ordered parent key, occurrence number, the five
  metadata values and original bytes, using the same tagged framing as parent
  hashes. Occurrences sort within a parent by metadata (null first, then UTF-8
  byte order) and original bytes. Both SQL proofs compare against the exporter's
  hashes, not the converter's report. The writer emits LF-ended lines; the reader
  accepts JSON whitespace, member order changes or a missing final LF only when
  the digest matches those exact bytes.
  Non-null flags, timestamps and URLs were verified only with synthetic stand-ins;
  they were not observed in the tested Access files. Compressed attachment storage
  inside Access was not observed. DAO attachment dates handed over through COM
  have already been rounded to milliseconds; the live attachment check cannot
  detect finer source precision after this rounding.
  Each file is limited to 512 KiB (1 MiB of SQL hex digits); across all fields of
  a source table the limit is 16 MiB (32 MiB of hex digits) and 10,000 occurrences.
  The existing 4 MiB encoded row limit includes the whole JSON line and LF.
  For instance, six 512 KiB files on one parent exceed it in Base64 alone.
  A project at the documented limits was built and preflighted offline; a
  maximum-size live Fabric publish was not shown. Multiple tables contribute to
  one load batch and can exceed the server's batch limit. If this happens before
  execution the batch is rejected; an error during the transactional load fails
  the publish rather than committing a partial load.
  The cell and bundle limits also apply. Missing, damaged or unreadable
  content, unsupported keys and collisions refuse the whole parent in `access data`
  rather than emitting any of its tables. A count of zero alone is not an empty list.
- `links` lists linked tables by name. `kind` is one of `access`, `odbc`, `excel`, `text`,
  `sharepoint`, `other`. `digest` hashes the connection string's UTF-16 code units, low
  byte first, without a mark. Never write the connection string or follow the link.
- `relationships` are in name order, excluding system names as for `tables` and not
  counted in `systemObjectsSkipped`. Field pairs are in relationship order. `enforced`
  means bit 2 is absent from `attributes`; `cascadeUpdate` and `cascadeDelete` test
  `0x100` and `0x1000`, respectively.
- `queries` lists saved queries in name order, excluding names starting with `~`. Kinds
  are `select`, `union`, `crosstab`, `append`, `update`, `delete`, `makeTable`,
  `dataDefinition`, `passThrough`, or `null` for an unmapped code. The engine's SQL is
  included except for external source literals. Replace a quoted source after `IN` or
  the content of brackets containing a connect string with `kind:<kind>;digest:<digest>`,
  retaining the enclosing quotes or brackets and leaving the rest unchanged. A
  `sourceRedacted` finding counts the replacements. A parameter is `{ "name": string,
  "typeCode": integer, "type": string or null }`, in engine order. An empty array
  means the query takes no parameters. If its parameters could not be enumerated,
  `parameters` is null, the query is not run, and there is no result. A pass-through
  connection is `{ "kind": string, "digest": string }`, as for links; otherwise it is
  null. A query that runs and exports its result has a non-null `result` even if it
  returns no rows (`count: 0` and an empty file). The columns are in engine order, with
  `scale` set only for a Decimal. A query with unsupported result column types has no
  result file.
- Read-only, parameterless `select` and `union` queries are eligible for execution, and a
  crosstab is eligible only when `PIVOT` has a fixed `IN (…)` headings list. Actions,
  pass-throughs and data-definition statements never run. An absent result has a finding.
- A table's or query's `hidden` is what Access reports for the object in the copy it
  opened. If Access cannot state the flag, `hidden` is null; one `hiddenNotRead` finding
  covers this for the bundle. Forms, reports, macros and modules are arrays of names in
  UTF-16 order, hidden ones included.

### Attachment export failures

| `attachmentFailure.cause` | Meaning |
|---|---|
| `engineError` | DAO reports a read or extraction error; only its numeric code is kept. |
| `emptyHandOver` | The engine handed over no usable value or an inconsistent attachment record. |
| `unsupportedKey` | The primary key is missing or cannot be represented in an attachment part. |
| `attachmentLimit` | The file, field, table, parent line or remaining bundle exceeds a limit. |
| `ioError` | The temporary original file could not be read, written or removed. |
| `tableUnavailable` | The parent rows were not exported. |
| `invalidUnicode` | A parent key or file metadata could not be encoded as UTF-8. |

## Findings

Each finding writes `kind`, `exporter` (the same script version as at the top level), then
the following members in order. Findings are sorted by kind, then by the id or name they
concern. `table` and `query` are local ids; `field` and `name` are engine names.

| Kind | Remaining members | Exported fixture |
|---|---|---|
| `notFinite` | `table`, `field`, `count` | `synthetic5` |
| `finerThanMillisecond` | `table`, `field`, `count` | `synthetic5` |
| `tableTooLarge` | `table`, `count`, `limit` | Not yet measured |
| `noCanonicalForm` | `table`, `field`, `typeCode` | `synthetic2`, `synthetic5` |
| `complexField` | `table`, `field`, `complexKind`, `parentRows`, `entries` | `synthetic2` |
| `startsWith` | `macro`, `form` (booleans) | All six |
| `unknownType` | `table` or `query`, `field`, `typeCode` | `synthetic2` |
| `unknownQueryKind` | `query`, `typeCode` | Not yet measured |
| `link` | `name`, `linkKind` | `synthetic2` |
| `queryNotRun` | `query`, `reason`, then `cause`, `error` only when `reason` is `failed` | `synthetic1`, `synthetic2`, `synthetic5` |
| `readFailed` | `table`, `cause`, `error` for unreadable rows or complex counts; `name`, `objectKind`, `cause`, `error` for an unreadable description | Not yet measured |
| `resultTooLarge` | `query`, `count` (null if the exact count is unknown), `limit` | Not yet measured |
| `valueTooLarge` | `table` or `query`, `column` (one-based schema ordinal), `count`, `bytes`, `limit` | Not yet measured |
| `rowTooLarge` | `table` or `query`, `count`, `bytes`, `limit` | Not yet measured |
| `sourceRedacted` | `query`, `count` | Not yet measured |
| `hiddenNotRead` | none | Not yet measured |
| `systemObjectsSkipped` | `count` | All six |
| `openedAtStart` | `forms`, `reports` (zero counts show that no forms or reports opened at startup) | All six |
| `startupRemoved` | `properties` (nonempty list of removed property names, in name order) | Startup proof |
| `packageCleaned` | `what`, `count` | All six |

| Closed member | Values | Exported fixture |
|---|---|---|
| `complexField.complexKind` | `attachment`, `multiValue` | Both in `synthetic2` |
| `link.linkKind` | `access`, `odbc`, `excel`, `text`, `sharepoint`, `other` | `access`: `synthetic2`. Others: not yet measured. |
| `queryNotRun.reason` | `parameters`, `action`, `dataDefinition`, `passThrough`, `crosstab`, `columnType`, `unknownKind`, `externalSource`, `engineNotSandboxed`, `failed` | `parameters`, `action`: `synthetic1`, `synthetic2`, `synthetic5`; `crosstab`, `failed`: `synthetic2`, `synthetic5`; `dataDefinition`, `passThrough`: `synthetic2`. Others: not yet measured. |
| `readFailed.objectKind` | `table`, `query` | Not yet measured |
| `startupRemoved.properties` | `AppIcon`, `CustomRibbonID`, `StartupForm`, `StartupMenuBar`, `StartupShortcutMenuBar` | `AppIcon`, `StartupForm`: startup proofs. Others: removed in the copy proof; not yet seen in an export. |
| `packageCleaned.what` | `savedAt`, `printer`, `dataSource`, `connection` | `savedAt`: all six; `printer`: `synthetic1`, `synthetic2`, `synthetic4`, `synthetic6`; `dataSource`, `connection`: `synthetic2`. |

The `failed` reason covers both execution and parameter enumeration errors and does
not also produce `readFailed`. Both failure findings require `cause` and `error`;
the reader refuses a missing or mismatched member.

| `cause` | Meaning | Required `error` value | Exported fixture |
|---|---|---|---|
| `engineError` | The engine or automation layer reported an error. | The error number reported: a DAO error number, or, for an error the automation layer raises, its HRESULT as a signed 32-bit integer (negative). | `synthetic2` (3085), `synthetic5` (-2147352558) |
| `emptyHandOver` | The engine supplied no value, not even `DBNull`. | `null` | Not yet measured; the affected table is excluded before row export |
| `nullCountDisagrees` | The received null count differs from the engine's count. | `null` | Not yet measured |

An engine error's text is never written. For a `valueTooLarge` or `rowTooLarge`
finding, `count` is the number of affected rows and `bytes` is the largest size
found.
`unknownKind` also produces `unknownQueryKind`.

### Query execution limit

The engine must first demonstrate its expression sandbox: a scratch database's query
calling `CurDir()` must fail with engine error 3085. If not, do not run the database's
queries. Refuse statements referencing external sources through `IN`, a linked table, a
pass-through query, or a saved query that does any of those things. Run eligible queries
on a separate private copy with linked tables and pass-through queries removed. Count
the queries to run and the refusals by reason before execution. These rules keep an
ordinary database's queries inside the database; they are not a defence against a
database made to attack the machine that exports it; export a database you own or
trust.

### Bundle verification example

Measured again on 2026-12-22 on the first sample ([Samples](../../../docs/sources/access.md#samples)),
counts only, the verified bundle and its input package agree on 9 tables, 87 fields, 233 rows,
5 relationships and 30 queries.
The exporter retains SQL for all 30 queries.
The export log accounts for all queries before any result recordset is opened.

| Query outcome | Count |
|---|---:|
| Preflight refused: `parameters` | 2 |
| Preflight refused: `failed`, `engineError` 3085 | 6 |
| Attempted, result verified | 21 |
| Attempted, `columnType` (attachment) | 1 |
| Other attempted failures | 0 |

There are 22 planned attempts and 8 preflight refusals.
The attempted query with an unsupported result column has no published result.

| Diagnostic or finding | Count | Outcome |
|---|---:|---|
| `ACC0104` | 77 | Package text coverage warnings, both before and after the filter; the difference from the earlier published 71 is unexplained |
| `ACC0814` | 9 | Eight preflight refusals and one unsupported result column |
| `complexField` | 1 | Attachment |
| `openedAtStart` | 1 | Two forms and no reports |
| `packageCleaned` | 2 | Timestamps and printer blocks |
| `queryNotRun` | 9 | The query outcomes above |
| `startsWith` | 1 | Startup macro and no startup form |
| `systemObjectsSkipped` | 1 | 16 objects, including one macro whose name starts with `~` |
| `unknownType` | 1 | The unsupported result column |

The proof checks these outcomes and confirms that the inventories agree. The exporter
skips engine macro names beginning with `~` and includes them in `systemObjectsSkipped`.
All five `notExactInDouble` counts are zero.
The proof prints no object names, values or SQL. This sample contains an `AutoExec`
macro; repeating its full export requires `-AllowAutoExec`.

### Running the proofs

The Rust library tests cover inventories, verified engine rows, the independent package row witness, and partial-bundle refusals on synthetic fixtures.
The optional counts-only check takes the bundle and source template paths from `RFM_ACCESS_EXPORT_SAMPLE_BUNDLE` and `RFM_ACCESS_EXPORT_SAMPLE_PACKAGE`.

On Windows, `proofs/repeat.ps1` repeats a full export of a synthetic database and checks every file.
`proofs/one-row.ps1` mutates one row in a copy of the fifth synthetic database and compares the engine-only exports.
`proofs/windows-boundaries.ps1` checks privacy and query refusal, cleanup and links,
and relaunch and missing-engine refusal. Its `Watchdog` proof checks the default
`AutoExec` refusal, an `-EngineOnly` export of the same database, and a timed-out
export with `-AllowAutoExec`. `-Proof CleanupPath`
checks cleanup with a trailing-dot `-Out` without starting Access.
`-Proof CleanupPathExport` passes a trailing-dot `-Out` to the full exporter,
using the database from `synthetic/synthetic1.ps1` as `-Database`. It checks exit
0, a published bundle and `export.log` in the normalized folder, no `.work`,
and that stderr holds only lines of `export.log` and the Access process summary.
`-Proof TemporaryMacros` checks that temporary macro names are skipped and counted
without dropping ordinary or startup macros.
`proofs/startup.ps1` checks a synthetic startup form and icon together (`-Proof Startup`)
and separately (`-Proof StartupForm` and `-Proof AppIcon`), using `-Cli` to name the
inventory executable. It also checks copy isolation (`-Proof Copy`) and repeatability
(`-Proof Repeat`).
`proofs/fabric-readback.ps1` and `proofs/fabric-runner.ps1` exercise the readback
runner with invented inputs and stand-ins; see the [Fabric guide](fabric/README.md).

## Rows and hashes

A canonical row is the concatenation of its cells in field order, skipping fields with
`inRow: false`. A result row uses column order. Each cell has the following binary form:

1. Null: byte `00` only.
2. Binary: byte `01`, an unsigned 8-byte big-endian byte length, then that many bytes.
3. Text (including canonical numeric or date text): byte `02`, an unsigned 8-byte
   big-endian **byte** length, then the original UTF-16 code units, low byte first.

Do not pass the UTF-16 units through a Unicode encoder; an unpaired surrogate must remain
the same two bytes. Compute the row SHA-256 directly from engine values, before writing
the rows files.

Every file line ends in LF. Separate the cells on the line with literal tabs. The entire
cell `\N` is null. A binary cell is nonempty lowercase hexadecimal; the column type
distinguishes it from text. In a text cell write `\\` for `\`, `\t` for tab, `\n` for LF
and `\r` for CR. Escape the other controls below U+0020, U+007F, and unpaired surrogates
as `\uXXXX` with uppercase digits. Leave surrogate pairs as the characters they are.
Escape U+FEFF as `\uFEFF` only if it would otherwise be the first code unit of the file.
An empty cell is empty text, not null. A row with no value fields is just LF, and a file
with no rows is empty.

Sort table rows by lowercase hexadecimal hash; keep duplicate rows. Write the hashes in
the same order, one lowercase digest and LF per row. Write query results in engine order
with no separate hashes file. The file digest covers exactly the stored bytes; the row
hash covers the canonical binary form, not the escaped line.

| Engine code | `type` | Canonical value |
|---|---|---|
| 1 | `yesNo` | `1` or `0`, never null |
| 2 | `byte` | Unsigned decimal digits |
| 3 | `integer` | Signed 16-bit decimal integer |
| 4 | `longInteger` | Signed 32-bit decimal integer |
| 16 | `largeNumber` | Signed 64-bit decimal integer |
| 5 | `currency` | Exactly four decimal places |
| 20 | `decimal` | Exactly the field's scale, no point for scale zero |
| 6 | `single` | Eight uppercase hex digits of the IEEE 754 bits |
| 7 | `double` | Sixteen uppercase hex digits of the IEEE 754 bits |
| 8 | `dateTime` | `yyyy-MM-ddTHH:mm:ss.fff`; rounded on hand-over |
| 10 | `text` | Text as held |
| 12 | `longText` | Text as held, including hyperlinks |
| 15 | `guid` | 36 lowercase characters with hyphens, no braces |
| 9 | `binary` | Bytes; an empty engine value is null |
| 11 | `oleObject` | Bytes; an empty engine value is null |
| 17 | `varBinary` | Bytes; an empty engine value is null |

Other value types have no version 1 canonical form. Integer and decimal forms are
locale-independent, with `-` for a negative value. Floating point bits preserve negative
zero, NaN and infinities. `notFinite` reports their non-finite count; the values are
still written. `finerThanMillisecond` counts source date values that lose precision in the
engine's hand-over.

## Clean package and reader

The cleaned package is for the tool's reader and does not require Access to open.

Access saves the template with rows from a second private copy, never the copy the engine
read. In each rows part and `template/database/navpane.xml`, the exporter fixes the
`generated` time on a `dataroot` at the root or directly below `root` to
`2000-01-01T00:00:00`. A `generated` attribute elsewhere in a selected part or a second
one in the same part is refused as `unexpectedStamp`. Unselected parts are not scanned
for timestamps.

In `root/dataroot/MSysNavPaneObjectIDs/Name` of `template/database/navpane.xml`, the exporter replaces the 32 hex digits of a generated name with the zero-padded hex `Id` of its row.
Only rows of `Type` 1 with a unique positive `Id` qualify.
The exporter refuses ambiguous rows, collisions and occurrences of either name elsewhere in the package.
The occurrence check does not decode compressed or base64 content inside a package part.

The exporter zeroes the printer blocks (`PrtMip`, `PrtDevMode`, `PrtDevModeW`, `PrtDevNames`,
`PrtDevNamesW`) without changing payload lengths, and replaces linked `DataSourceName`
and query `Connect` values with `kind:<kind>;digest:<digest>`. Redact outside sources in
a package query's SQL the same way as in the oracle's SQL. Rewrite the ZIP with names
in byte order, fixed entry times and no extra field. The oracle's package digest is over
this rewritten ZIP. Before rewriting, the exporter caps the compressed package at
384 MiB, its central directory at 2.5 MiB and expanded parts at 2 GiB in total.
Parts are capped at 32 MiB, or 64 MiB for rows. XML has no DTD or external resolver
and is limited to 2,000,000 nodes and a depth of 128 per part.

Before using any payload, `rfm_access::bundle::open` checks for the final complete
manifest and a known format and version. It refuses noncanonical bytes or name order,
unresolved object and field references, and results for ineligible queries. Unknown
members and file references outside the ordinal scheme are refused. Then it verifies
the package's bytes and SHA-256, reads the
template, and checks all indexed row and hash files. A text file starting with the
UTF-8 mark is refused. It checks row counts and table hash order, verifies each decoded
cell against its column's canonical value form, and rebuilds each row hash for comparison.
It identifies a malformed cell by the table or query id, one-based line and one-based
column, without quoting the value. The same bytes checked for the digest are used for
parsing. The reader has explicit limits on byte lengths, rows, cells and archive parts.
