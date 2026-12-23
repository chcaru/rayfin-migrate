# Synthetic Access databases

Run `synthetic1.ps1` through `synthetic6.ps1` with Windows PowerShell 5.1 in
the same bitness as Access and its database engine. Each builder creates an
absent directory and writes an invented `.accdb`. For example:

```powershell
$scripts = '.\crates\access\export'
& "$scripts\synthetic\synthetic1.ps1" -Directory .\synthetic1-db
& "$scripts\export.ps1" -Database .\synthetic1-db\synthetic1.accdb -Out .\synthetic1-bundle
& "$scripts\synthetic\unpack.ps1" -Bundle .\synthetic1-bundle -Directory .\synthetic1-fixture
```

Run the unpacker only on bundles from these invented databases. It preserves
the exported oracle and records each cleaned package part's encoding, byte
order mark and line endings. Replace the corresponding fixture under
`crates/testkit/fixtures/access/` with the unpacked result. Do not commit the
database, template archive or export log. Tests rebuild the archive from the
text and placeholder binary resources and update its length and digest in
the test copy of the oracle.

`calculated-text.ps1 -Directory <new-folder>` creates `calculated-text.accdb`
and an edited copy. Export and unpack the first database as above to refresh
the `calculated-text` fixture used by the offline SQL project and row proof test.

The second database uses the invented connection `ODBC;DSN=NoSuchSource` for its pass-through query.
It names no real host, account, share or file, contains no credential, and resolves to nothing.
A separate link points to the invented backing database that the same builder makes at `C:\synthetic\synthetic2-back.accdb`.
The builder refuses if `C:\synthetic` already exists and removes the backing database and directory when it finishes creating the link.

Run the fourth and sixth builders in PowerShell started with `-Mta` so they can attach to their own Access processes.
The generators apply the `DPIUNAWARE` 96-DPI compatibility layer only to the
Access processes they start, so fixture geometry does not depend on the display scale.
A second generation at 96 DPI reproduces all geometry and rows, but Access
assigns new identities to a new database, so those lines and the package digest differ.
Before building forms or reports, each process must round-trip attachment geometry at 96 DPI.
No display setting or registry entry is changed.

The `Sources` proof uses a disposable copy with `InventedBoundaryDsn` and `InventedBoundaryPassword` as redaction canaries.
They do not name a real data source or credential.
The proof checks that neither string, the backing path, nor the generation directory or its digests appear in the export.

`readback-edges.ps1 -Directory <new-folder>` creates `zero.accdb` and `wide.accdb`
for the Fabric readback: one invented row with negative zero and one with 255 fields.
Use the [Fabric readback guide](../fabric/README.md) to build the SQL projects.
