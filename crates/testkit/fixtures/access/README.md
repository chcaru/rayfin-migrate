# Synthetic Access template packages

These six bundles hold templates saved by Access from databases of invented content and their
engine oracles. Text parts are stored as UTF-8 with LF. Each `parts.json` entry records the
part's `name`, size as saved (`bytes`), `encoding` (`utf-8`, `utf-16le` or `utf-16be`),
`bom`, and `newline` (`crlf`, `lf` or `none`). When a CRLF part also has bare LF endings,
`lfLines` gives their one-based line numbers. A binary resource has `binary: true` and no file.

The exporter zeroes the time of saving and the printer settings, and records each link's
source only as a digest. The `synthetic2` connection string and the link path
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

To recreate `synthetic6`, start a new database with one table. Create a form and a report
with one control per `AcControlType` code that `CreateControl` and `CreateReportControl`
accept, naming each `k<code>` where Access permits it (a tab has two default pages). Add a
form with detail, form header and footer, and page header and footer, and put one label in
each, `s0` to `s4` in that order. Save the database as a template with its rows. These methods
cannot create an empty cell, or create a web browser or navigation control on a report.
