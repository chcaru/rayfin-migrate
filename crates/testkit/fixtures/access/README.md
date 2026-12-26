# Synthetic Access template packages

These fixtures hold templates saved by Access from databases of invented content and their
engine oracles. Text parts are stored as UTF-8 with LF. Each `parts.json` entry records the
part's `name`, size as saved (`bytes`), `encoding` (`utf-8`, `utf-16le` or `utf-16be`),
`bom`, and `newline` (`crlf`, `lf` or `none`). When a CRLF part also has bare LF endings,
`lfLines` gives their one-based line numbers. A binary resource has `binary: true` and no file
unless it is an invented resource marked `stored: true`.

The exporter resets the navigation pane's `generated` timestamp and keeps object dates.
It zero-fills printer settings and, in `synthetic7`, embedded `ImageData`. The exporter
records each link's source only as a digest. The `synthetic2` connection string and the link path
`C:\synthetic\synthetic2-back.accdb` are invented, resolve to nothing after generation,
and are committed only as digests in the bundle payloads.

| Fixture | Parts | Holds |
|---|---:|---|
| `synthetic1` | 44 | 3 tables, 3 queries, a form with a combo box, a report, a module, 2 relationships |
| `synthetic2` | 79 | a table of 21 fields (3 with no stated type, an attachment, multi-valued Text and Long fields, a calculated field), composite and descending indexes, 4 relationships (cascades, one not enforced, one to itself), a linked table, a data macro, 11 queries (select, parameter, union, crosstab, update, append, delete, make-table, data definition, pass-through), a hidden query that the package leaves out, a form, a report, a macro, a module |
| `synthetic3` | 23 | names: spaces, apostrophe, double quote, a literal `_x0020_`, slash, percent, question mark, non-ASCII |
| `synthetic4` | 44 | controls inside controls (attached labels, an option group, a tab control with a subform on a page), events handled in each of the four ways (code behind the form, a macro embedded with and without its event property, a named macro, an expression), header and footer sections, a report with a group level, a query held as a design tree, a macro, a module |
| `synthetic5` | 47 | numbers at representation limits, dates finer than milliseconds, binary and text edge values, parameterized and divide-by-zero queries |
| `synthetic6` | 36 | each control kind that Access can create through its object model, and a form with labels in all five section kinds |
| `synthetic7` | 98 | parts, lots, lot lines and stages; nine saved selects; five form shapes with linked and unlinked subforms, embedded macros and a shared image; six views for measuring defaults and layout |
| `attachments` | 13 | three keyed parents, two attachment fields and seven invented file occurrences, including an empty file and a file with every byte value. `originals/` holds separate copies for comparison. |
| `query-star` | 30 | three tables, both whole-table star spellings, and three views with five rows total, including one schema-only view |
| `query-calculated` | 16 | one table with an attachment field before a calculated Short Text field, and one view with six rows |
| `query-join-tree` | 56 | five tables of five rows, nine saved SELECTs: five grouped inner joins of three to five tables (52 rows; one has none), a one-table control of five rows, and three refused (two aliases, one expression) |
| `unbound-single` | 19 | one unbound Single form with a label, rectangle, shared picture, button and unsupported toggle button that the command keeps by name with a render slot |

`calculated-text` and `synthetic1` through `synthetic6` keep their recorded format 1
oracles on purpose. `attachments`, `query-star`, `query-calculated` and `query-join-tree`
are format 2.

The `query-calculated` package has no sample rows for its table, although Access
recorded six in the database. The test compares the projected result against the
engine oracle, not the package's sample data. `calculated-text` also has a
calculated-text table with no package sample rows.

Every database name, object name and value in `query-join-tree` is invented. It
has no connection strings or source paths. To recreate it, use 64-bit Access
with matching DAO. In a new local database, create the five table schemas from
the template parts, including the calculated Short Text field (create it with
width 255; Access records 243), enter the five rows per table from `oracle/tables/`,
and save the nine statements from
`oracle/oracle.json`. Keep the saved ascending sort by the query-qualified
`ChosenMark` alias on the fork query. Open each query with DAO to record the
result order and labels, and its `SourceTable` and `SourceField` by ordinal for
comparison. Run `crates/access/export/export.ps1` with the database and a
new output directory, then unpack the bundle with `crates/access/export/synthetic/unpack.ps1`
and keep this fixture's `.gitattributes`. The oracle, not the template's sample
data, supplies the proof rows.

To recreate `synthetic6`, start a new database with one table. Create a form and a report
with one control per `AcControlType` code that `CreateControl` and `CreateReportControl`
accept, naming each `k<code>` where Access permits it (a tab has two default pages). Add a
form with detail, form header and footer, and page header and footer, and put one label in
each, `s0` to `s4` in that order. Save the database as a template with its rows. These methods
cannot create an empty cell, or create a web browser or navigation control on a report.

To recreate `synthetic7`, run this at the source root on Windows with Access, Python 3, and
pywin32. The `--out` directory must be new and under the source root.

```powershell
python -B crates\testkit\fixtures\access\forms\forms_access.py --out .synthetic7-record
```

The script builds a database with invented rows, saves the template, and measures forms in a
separate copy with code disabled. Review and replace the committed `synthetic7/` part tree
with the generated `synthetic7/` directory, and update `forms/engine.json`,
`forms/measured.json`, and `forms/access.json` from the generated recordings.
The DAO readings come from a copy Access does not open.
The second open repeats only geometry, using the same forms, controls and record traversal.
The per-read watchdog is 840 seconds: twice the longest reference read measured on
2026-12-20 (398.760 seconds), rounded up to a whole minute.

Regenerate the reader's `crates/access/tests/expected/forms_f*.json` goldens from the
committed parts and engine record:

```powershell
$env:RFM_WRITE_FORM_GOLDENS = '1'
try {
    cargo test -p rfm-access --test forms each_form_shape_has_a_complete_and_stable_input -- --exact
} finally {
    Remove-Item Env:RFM_WRITE_FORM_GOLDENS
}
```

CI compares the Rust reader's output with the committed goldens. It does not regenerate the
fixture or goldens, check them against a fresh Access recording, or run the Python tests.
Run `python -B crates\testkit\fixtures\access\forms\test_forms_access.py` manually to check
the fixture exporter and geometry repeat with COM fakes. This does not need Access or pywin32.

To recreate `unbound-single`, make an unbound form named `UnboundWitness` with `DefaultView = 0`
and add the five controls with the names, types, captions and twip rectangles in
`unbound-single/reference.json`. Add the invented `EMBLEM` PNG from `forms/forms_access.py` with
`AddSharedImage` as `WitnessMark` and set `Mark` to use that shared picture. Save and reopen the
form in Access, read its current view, binding and control properties, and save the database as
a template without rows.

The recorded `CurrentView = 1` means the form was open in form view; Single comes from the
fixture's `DefaultView`, not the recording. The image digest is from the invented original PNG.
`engine.json` supplies the recorded regional settings with no entities. The CLI test rebuilds
the template from the committed parts and compares `access forms` with the recording without
starting Access or reading a service:

```powershell
cargo test -p rayfin-migrate --test access forms_match_unbound_access_recording -- --exact
```
