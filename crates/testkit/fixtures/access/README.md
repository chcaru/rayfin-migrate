# Synthetic Access template packages

These five packages were saved by Access from databases of invented content, then turned into
folders for the repository. Text parts are stored as UTF-8 with LF. Each `parts.json` entry
records the part's `name`, its size as saved (`bytes`), `encoding` (`utf-8` or `utf-16le`), `bom`
and `newline` (`crlf` or `none`). A binary resource has `binary: true` and no file: the theme
shipped by Access is not the project's to commit.

Three replacements are listed per part under `scrubbed`: the time of saving (set to
`2000-01-01T00:00:00`), printer settings (zeros of equal length), and the linked table's data
source (set to `C:\synthetic\linked.accdb`). Every file and each hex block decoded both ways was
checked for the original user, machine and path; none are present.

The `synthetic2` connection string `ODBC;DSN=NoSuchSource` and linked-table path
`C:\synthetic\linked.accdb` are invented, resolve to nothing and exist for the secrets test.

| Fixture | Parts | Holds |
|---|---:|---|
| `synthetic1` | 44 | 3 tables, 3 queries, a form with a combo box, a report, a module, 2 relationships |
| `synthetic2` | 79 | a table of 20 fields of as many kinds (3 with no stated type, an attachment, a multi-valued field, a calculated field), composite and descending indexes, 4 relationships (cascades, one not enforced, one to itself), a linked table, a data macro, 11 queries (select, parameter, union, crosstab, update, append, delete, make-table, data definition, pass-through), a hidden query that the package leaves out, a form, a report, a macro, a module |
| `synthetic3` | 23 | names: spaces, apostrophe, double quote, a literal `_x0020_`, slash, percent, question mark, non-ASCII |
| `synthetic4` | 44 | controls inside controls (attached labels, an option group, a tab control with a subform on a page), events handled in each of the four ways (code behind the form, a macro embedded with and without its event property, a named macro, an expression), header and footer sections, a report with a group level, a query held as a design tree, a macro, a module |
| `synthetic6` | 36 | each control kind that Access can create through its object model, and a form with labels in all five section kinds |

`synthetic5`, the database of edge values, arrives with the exporter.

To recreate `synthetic6`, start a new database with one table. Create a form and a report
with one control per `AcControlType` code that `CreateControl` and `CreateReportControl`
accept, naming each `k<code>` where Access permits it (a tab has two default pages). Add a
form with detail, form header and footer, and page header and footer, and put one label in
each, `s0` to `s4` in that order. Save the database as a template with its rows. These methods
cannot create an empty cell, or create a web browser or navigation control on a report.
