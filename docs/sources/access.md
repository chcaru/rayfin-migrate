# Microsoft Access databases as a source

**Status: in progress.** `rayfin-migrate access inventory` reads a database saved as a template
(`.accdt`) or the exporter's bundle folder and reports its inventory, coverage and diagnostics.
[`rayfin-migrate access data`](#the-tools-output-for-the-data) writes and checks an offline SQL
database project for an export bundle. It does not deploy to Fabric.
This document says what reading and migrating an Access database takes and what the result
would be, slice by slice. A statement marked "checked" or
"measured" was tried by hand or with a prototype: with Access 16.0 (build 20729) and its engine
on synthetic databases made for the purpose, on the first sample in counts only, or against a
SQL database in a Fabric workspace, as each says. A statement about Access that was not tried
says "to be established". Statements about Rayfin are taken from its public documentation and
link to the page.

Terms used here:

- A **source** is a kind of file or artifact the tool reads and migrates to a Fabric app; each
  source states its target. A **front end** is the part of the tool that reads one source and
  produces what the rest of the tool works from ([roadmap](../roadmap.md#sources)).
- An **Access database** is one `.accdb` or `.mdb` file. It holds **tables** with their rows,
  **relationships** between tables, **saved queries**, **forms**, **reports**, **macros** and
  **modules** (VBA code). A database is often split in two files, one with the tables and one
  with everything else, the second holding **linked tables** that point at the first.
- The **engine** is the Access database engine, which stores the tables and runs the queries.
  **Access** is the application on top of it, which draws the forms and reports and runs the
  macros and the code. The engine can be installed and used without Access.
- A **bundle** is the portable, text form of one database that the front end reads: the package
  Access writes when a database is saved as a template, and beside it the engine's own answers,
  written by an **exporter** that runs where the engine and Access are installed
  ([below](#what-it-reads-a-bundle)).
- The **oracle** is the source's own output, read by a script, used as the reference. A **gate**
  is a pass/fail check against it ([validation.md](../validation.md#gates)).
- **Residue** is what the tool does not convert: each item named, with what it is and where it
  is, for a person or a finishing agent
  ([finishing with an agent](../user/finishing-with-an-agent.md)).

## Goal

An Access database goes in. A full-code Fabric app built on Rayfin comes out.

**The target is an app that owns its data**, not a report over a copy of it:

- the tables, with their rows, keys, relationships and constraints, in **a SQL database in
  Fabric**, which the app reads and writes;
- the saved select queries as **views** in that database;
- the reports as read-only pages;
- the forms as pages with bound controls that create, read, update and delete;
- macros and code **translated in the finishing step, not by the tool's own pass**: each is
  inventoried, classified, and handed to a finishing agent with a brief and a check against
  Access running the original ([below](#code-and-macros)).

A scorecard proves the result against the engine and against Access.

Moving the tables of an Access database to a SQL database and keeping a front end is the path
people already know for Access; Microsoft's SQL Server Migration Assistant for Access does it
for SQL Server. Here the Fabric app is the new front end.

The method is the one the tool applies to Tableau workbooks:

1. Read everything, and account for every object: converted, refused by name, or a diagnostic.
2. Convert deterministically what can be proven. The same database and tool version give
   byte-identical output. No language model takes part in the conversion.
3. Prove it against the source itself.
4. Hand the exact residue, item by item, to a person or a finishing agent.

It is not "an agent rewrites the application". An agent finishes what the tool's own pass
leaves, one bounded item at a time, and each of its edits is checked.

Supporting the source means the three conditions in the
[roadmap](../roadmap.md#what-supporting-a-source-means). Until they hold it is listed as in
progress, under its own commands, and its numbers are kept apart from the Tableau source's.

## What is different in kind

| | Tableau source (built) | Access source (proposed) |
|---|---|---|
| What the source is | A report over data | An application that owns its data: people enter and change rows through it |
| What is read | One workbook file: XML, with the data in an extract | A bundle: the database saved by Access as a package of text files (schema, rows, queries, forms, reports, macros and modules), and the engine's own answers beside it |
| The target | A read-only app over a semantic model, one DAX query per visual | An app over a SQL database it writes to: tables, views, pages with bound controls |
| Data | Staged to a lakehouse; a semantic model is written over it | Loaded into a SQL database with its own keys, relationships, constraints and types |
| Calculations | A calculation language, parsed and translated to DAX | Saved queries in Access SQL, translated to the SQL of the target; expressions on controls; code |
| Writing | None: a report does not write | The point of most forms. A gate has to prove that a create, an update and a delete do what Access does |
| Layout | Derived from Tableau's zone tree | Read: every control has its position and size in the form's text (checked) |
| Logic outside the declarative parts | Almost none | Macros and VBA behind forms, reports and controls. Residue, by name |
| Oracle | Tableau in a scripted browser, over the network | The engine itself, locally: exact, and repeatable offline |
| Where the work is | Semantics of the calculation language and the planner | The type map, the query dialect, the form controls, and an honest account of the residue |

## The proposed front end

### What it reads: a bundle

The engine and Access exist only on Windows, and reading the database file directly would mean
depending on a third-party reader of that format. So the front end does not open the database. It
reads a bundle: a portable, text form of one database. The Power BI proposal has the same shape
(a report saved as files).

This keeps the front end (`crates/access`, package `rfm-access`) free of any dependency on Access:
it runs offline on every platform, the continuous integration runs it, and its fixtures are
synthetic. No database file is ever committed.

A bundle has two parts:

| Part | Written by | Holds |
|---|---|---|
| The **template package** (`.accdt`) | Access itself, when a database is saved as a template | An archive of text files: per table its schema and, when asked for, its rows; the relationships; every query, form, report, macro and module as text; the database's properties, its navigation pane and its code references |
| The **oracle file** | The exporter, from the engine | The engine's own inventory: every object by kind, hidden ones included, and every field with its type. Per table, the row count and a hash of every row. Per saved query, its kind, its parameters and its SQL text as the engine reports them, and for a select query the rows the engine returns |

Access's own package is proposed as the text form, in place of a format of the tool's own, for three
reasons. Access writes it, through a documented method of its object model, so there is no reader
written by the project on the source side to trust. The templates Microsoft publishes for Access are in this
format, so a public sample is read as it is fetched, on any platform, with no export step. And it
already holds, per field, the SQL type Access itself gives for it.

### What a package keeps, and what it leaves out

Measured with Access 16.0 (build 20729), on one synthetic database made for the purpose and
saved as a template with its rows. It holds five tables of which one is linked, twenty kinds of
field, four relationships, twelve saved queries of every kind, a form, a report, a macro, a
module, a data macro on a table and one hidden query. Its package was compared with the engine's
own inventory, object by object. The inventory slice repeats this comparison as its evidence.
Three more synthetic databases were saved the same way for what that one lacks: names with
spaces and punctuation; controls inside controls and events handled in each of four ways; and a
query saved from the designer. The first sample's package ([below](#samples)) was read by
structure only: it holds no kind of part, no XML element or attribute and no form of line that
these four lack. It does hold kinds of control they lack (an image, a chart and others).

What the package keeps:

- Per table, a schema part: each field's name, its Access type and the SQL type Access states
  for it, its size, whether it is required, its default value, its validation rule and text, its
  description, caption and format, its lookup settings, and for a calculated field its
  expression. The table's own validation rule. Each index with its fields, their order, and
  whether it is primary or unique. A second part gives the rows.
- One part gives every relationship: its two tables, its field pairs and its integrity flags
  (enforced or not, cascading updates, cascading deletes), a self-reference included.
- Every saved query of every kind (select, union, crosstab, append, update, delete, make-table,
  data definition, pass-through), in one of two ways. A query that was created from SQL and
  never saved from the designer is held as its SQL text. A query that was saved from the
  designer is held as a design tree (its input tables, its output columns, its joins, its
  ordering and its grouping) and **its SQL is not in the package**. (Checked: opening a query
  in the designer and saving it turns the first form into the second.)
- A form or a report as a tree of sections and controls, each control with its type (text box,
  check box, combo box and so on), its name, the field it is bound to, its list's row source, and
  its left, top, width and height. The inventory reads the control and section kinds measured
  in Access packages, including form page headers and footers in the `synthetic6` fixture.
  A control can hold controls: the label attached to it, the
  option buttons of an option group, the pages of a tab control, a subform on a page with the
  fields that link it to its parent. Each event the form, a section or a control handles is
  stated, in one of four ways: code behind the form, a macro embedded in the event, a macro
  named by the event, or an expression. A macro and a data macro as their actions. A module as
  its code.

What it leaves out or changes, each of which the front end reports by name:

1. A linked table is recorded as a link only: no schema and no rows.
2. The database's hidden query was not written at all; only the navigation pane's part still names it.
   No hidden object of another kind was measured.
3. A field of one of the three newer types (Large Number, Decimal, Date/Time Extended) is
   present but carries no type.
4. An index's setting to ignore nulls is not stated.
5. An AutoNumber field and a Yes/No field are stated as not nullable where the engine's own
   "required" flag is off. The data is the same; the two descriptions differ.
   Access treats both kinds as never empty even when the engine's `Required` is false.
   For Long Text, Hyperlink, OLE Object and GUID, the package and engine write the size differently.
6. Two properties are written as they are and can hold a secret or name a person: a
   pass-through query's connection string, and a linked table's data source, which is a
   connection string or the full path of another file. Neither structured connection leaves
   the reader. Retained free text is reported as held, in the complete output only.
7. A query saved from the designer carries no SQL (above). In the first sample that is every
   query.

Because of the first three and the last, the oracle file carries the engine's own inventory and
its statement of every query's SQL, and the front end compares the two: an object, a type or a
statement the package lacks is a named difference, never a silent gap. The inventory says, per
query, whether its SQL is in the package or must come from the engine, and counts both.

Other facts, checked:

- **A part's name does not state the object's name.** Access drops spaces from it and writes
  some characters as a code. The name is stated in a small part beside the object's, which the
  package's own relationships point to. In a table's schema and rows, a name that is not a valid
  XML name is written with escapes (a space as `_x0020_`). The front end takes every name from
  where it is stated and never from a file name.
- A macro embedded in an event is written as a block of its own inside the control. The event
  property that would point to it is not written beside it: so for every embedded macro of the
  first sample.
- Access refuses to save a database as a template when a query's name holds `&`, `<` or `>`.
  Other punctuation (an apostrophe, a double quote, a slash, a percent sign, a question mark),
  spaces and letters outside ASCII are written. Not yet tried: the same three characters in the
  name of a table or a field. What the exporter then does is
  [open question 17](#open-questions).
- Two packages saved from the same database differed only in the time each was written, stated
  in the row parts and in the navigation pane's part.
- The text of a form or a report also holds blocks that describe neither its design nor its
  data: identifiers, a checksum, a cache of names and, for reports, the settings of the printer
  of the machine that saved it. The front end ignores each by name, with the reason recorded.
- The engine returns the rows of a table, of a saved select query and of a saved query with a
  parameter as typed values, and a hash over a canonical form of each row was the same on two
  runs.
- **The rows a package holds are not the rows the database holds.** On a synthetic table of
  edge values, against what the engine returns for the same cells, Access wrote: a Single to 7
  significant digits (16777216 as `1.677722E+07`) and a Double to 15 (0.30000000000000004 as
  `0.3`); a date and time to the second, without its milliseconds; a text that holds a NUL cut
  at the NUL; and a surrogate with no partner replaced. Whole numbers, a Currency, a Decimal
  declared with its precision, a GUID, a binary value and dates in the years 100 and 9999 were
  written as held. This is why the rows and their hashes come from the engine, and the
  package's rows are only compared with them, in this repository's tests.
- **The engine's hand-over to a script can be empty where the database holds a value.**
  Measured on a Decimal field made through the engine's object model without a declared
  precision: the field's properties state a precision of 38, above the engine's own limit of
  28; the engine reads back another number than was written (5 written, 21474836480 read); and
  the script receives nothing for the cell, which is not the database's null. A prototype that
  took that for a null wrote a null into the reference, and the data gate then passed on a cell
  that was wrong on both sides. So the exporter treats an empty hand-over as a failed read,
  checks each field's count of nulls against the engine's own, and does not export a table
  with such a field ([Known limits](#known-limits)).

In the invented attachment fixture, the package's sample data holds a wrapped, uncompressed
copy of each original file. This does not show compressed storage inside Access.
To be established: what a package holds for a database protected by a password, for a compiled
database, and for the content of embedded objects; what a form holds for
conditional formatting, a chart and an embedded image; and whether a query's design tree can be
read into the same statement the engine gives, as a check on both.

As everywhere in the tool, every part of a bundle and every property in it is read, ignored with
a recorded reason, or reported as a diagnostic.

### The exporter

One script, `crates/access/export/export.ps1`: plain PowerShell, with no build step, because
PowerShell is on every machine that has Access. Given a database file and an empty folder, it
has Access save the database as a template with its rows and writes the oracle file from the
engine. It is the only part that needs Windows.

Rules for driving the engine and Access. Each comes from a failure seen in practice:

- The engine and Access are driven by the script, never inside the tool's own process. What
  passes between the two is the bundle, whose format has a version.
- The script starts Access itself, records the process it started, and ends only that process.
  Nothing is ever ended by name. It runs under a time limit; past it, that process is ended and
  the run is a failure. (Checked: an Access instance driven by script stopped on a dialog nobody
  could see and would have waited for ever.)
- The database itself is never opened for writing. A file that has a lock file beside it
  (`.laccdb`, `.ldb`) is refused: someone has it open.
- **Two private copies.** The engine reads the rows, the SQL and the inventory from one copy
  that Access never opens: the engine runs no macro, no code and no startup object. The
  exporter removes startup properties from the second copy and verifies their absence;
  if one remains, the export stops before Access starts. Access opens that copy with code
  disabled, under the time limit. The package is saved from that copy, so it does not carry
  the removed properties. The oracle keeps the original `startsWith` flags and records any
  removed property names in `startupRemoved`. The original and the engine copy are not changed.
- By default no startup form, menu bar, ribbon or `AutoExec` macro runs. The exporter refuses
  a database with an `AutoExec` macro with exit 2 before starting Access. Use `-AllowAutoExec`
  only if you trust what that macro does. With the switch, its startup actions may run.
  `-EngineOnly` never starts Access, so it exports such a database without the switch.
- The copy retains linked tables and pass-through queries. `SaveAsTemplate` and
  `GetHiddenAttribute` may still reach a linked file, share or ODBC source with your
  credentials. ODBC access during package export has not been measured.
- The engine is read through its own object model in the script's process. (Checked: a script
  that read it through the general database driver crashed at exit, after its output was
  complete.)
- **Bitness.** A machine's Access can be 32-bit where its shell is 64-bit, and the engine loads
  only into a process of its own bitness. The script finds the engine's bitness and starts
  itself again, once, in the host of that bitness that Windows ships. Where there is no such
  host, or no engine, it names the attempted engine and asks you to install Microsoft Access
  or the Access Runtime. The refusal is tested.
- Access is asked to save the template from an instance that holds nothing else: every object
  is closed first, unsaved ones without saving. (Checked: an object left open and unsaved is
  what made Access stop on the dialog above.)
- It writes only inside the output folder it is given.
- A failed read is a recorded failure that blocks, never an empty answer.
- These are refused or reported by name and not worked around: a database protected by a
  password; a compiled database (`.accde`, `.mde`), whose code and designs cannot be read; a
  database Access will not save as a template ([open question 17](#open-questions)); a linked
  table, with the kind of thing it points at. In the first version also: a table too large to
  sort in memory, a field whose type has no canonical form yet (its table is then not
  exported), and a crosstab whose columns depend on the data. Each is counted on the first
  sample in the pull request. System tables and temporary objects are skipped, and the skip is
  recorded.
- **An attachment or a multi-valued field is not a value.** Access keeps it as a hidden child
  table, and the field in the parent is the link to it. The parent's value fields are exported
  and hashed whole; the field contributes nothing to a row; the oracle file states its kind, the
  number of rows that hold an entry and the number of entries. Version 2 also exports complete
  attachment lists. Multi-value data and counts without attachment contents are not read as
  empty, even when the count is zero
  ([Types](#types)).

Rules for what it writes:

- Two exports of the same database are byte-identical: what Access writes differently each time
  (the time of saving) is replaced by a fixed instant, and the log says so.
- For the exported bundle, the printer settings in a report's text are removed, and a linked
  table's data source and a pass-through query's connection string are replaced by their kind
  and a digest. Retained free text can still be sensitive.
- **A partial bundle is unmistakable.** The oracle file is written last and ends with a
  completeness flag, which is the only sign of success: never an exit code. The front end
  refuses, by name, a bundle whose oracle file is absent or lacks the flag, and reads no hash
  and no row from one. That refusal is a test in the front end, not only a property of the
  script.
- The oracle file states its format's version and the exporter's version, and so does every
  finding the exporter writes. The front end refuses a format it does not know, and recognises
  a bundle made by an older script.
- A synthetic bundle is committed with the crate. A round-trip test reads it, so that the
  continuous integration, which has no engine, checks the format on every change.

### The oracle file

```
<out>/
  package.accdt            the database saved as a template by Access, rows included
  oracle/
    oracle.json            the engine's inventory and answers; written last
    tables/<id>.rows       the table's rows from the engine, canonical, one per line
    tables/<id>.hashes     the hash of each of those rows, one per line, in the same order
    queries/<id>.rows      the rows a select query returns, canonical, one per line
  export.log               what was done, skipped and refused; no value from the database
  forms-sources.json       private query field metadata and regional settings; only with -FormsSources
```

- A root `forms-sources.json`, if present, is not read or indexed by the bundle proof.
  Older versions refuse a bundle with this file as an unexpected file or directory.
- `<id>` is an ordinal the exporter assigns (`t0001`, `q0001`): an object's name can hold any
  character and never becomes a file name. `oracle.json` maps ids to names.
- `oracle.json` holds: the versions; the database's size and digest and the package's digest;
  per table its name, whether it is hidden, its fields with the engine's own type by name and
  by code, size, precision and scale, its indexes with their ignore-nulls setting, its row
  count and the digest of its file of hashes; every relationship; per query its name, whether
  it is hidden, its kind, its parameters and **its SQL as the engine states it**, and for a
  select query that takes no parameter the columns, the row count and the digest of its file of
  rows; the names of forms, reports, macros and modules, hidden ones included; what was skipped;
  what failed; and last the completeness flag.
- **Rows come from the engine, never from the package.** A table's file of rows holds its
  values in canonical form, the rows sorted by their hash: it is what the data slice loads. Line
  for line beside it, its file of hashes holds each row's hash
  ([the canonical row](#the-oracle)). So the file of hashes is sorted, two tables are equal as
  multisets exactly when two files are equal, and a hash that finds no partner has its row
  beside it. The exporter computes the hashes from the engine's values itself, never from the
  file of rows, so that a fault in writing or reading that file shows as a row. The package's
  own row parts are a second witness: this repository's tests compare them with the engine's, and
  nothing else reads them for values.
- A query's file holds the canonical values themselves and not hashes, because the query gate
  compares floating-point values by the tool's rules, which need values. A query with
  parameters has a result for each set of values its owner records; with none recorded it has
  no result, and says so. An action query or a data-definition query is never run.
- A type or a kind the exporter does not know is kept by its code and reported, never dropped.
- A bundle is its owner's and is never committed. A census prints counts and codes only.

What proves the exporter: two exports of each synthetic database byte-identical; the oracle's
inventory against the front end's inventory of the same package, object by object, with every
difference named (the three untyped fields get their types, the hidden query appears, the
linked table is a link in both); a deliberately changed row changes exactly one line of its
table's hashes; no file of a bundle made from a database with a planted connection string and
a planted path holds either; and, on a machine with Access, the first sample's bundle as
counts.

Not yet checked: that the script behaves under the host Windows ships in both bitnesses as it
did under the newer shell these measurements were made with.
### What runs where

| | Runs in continuous integration (Linux, no engine) | Runs on a machine with the engine and Access |
|---|---|---|
| What | Everything that reads a bundle: the reader, the inventory, the coverage report, the plans and translations, on synthetic bundles | The exporter and the oracle |
| How it is shown | The tests | In the pull request's evidence, as counts, with the versions of the engine and of Access. The maintainers run it again before the change lands |

### What the front end produces

1. **An inventory**: the typed form of the bundle, in Access's own terms (tables, fields, keys,
   indexes, relationships, saved queries, and the forms, reports, macros and modules), with a
   coverage report: per kind of object, how many there are and how many are read, ignored with a
   reason, or unhandled. This is the first slice and needs nothing else. The shape of the
   inventory's JSON is not yet a contract: it can change between versions while this source is
   in progress, and nothing should be built on it.
2. **A data plan**: the target tables, keys, relationships and constraints, and the load.
3. **Query plans**: per saved select query, its translation or the named constructs that block it.
4. **Page plans**: per report and per form, its controls with their bindings and rectangles, or
   the named constructs that block it.
5. **The residue**: every macro, every module, every event procedure and every expression the
   tool does not convert, each with its location and what refers to it.

Its diagnostics have a code area of their own, `ACC`, with a band of numbers per subject: the
file and opening it, coverage, types, queries, keys and relationships, application objects,
forms and their assembly, the SQL database project, and the comparison of a package with the engine's inventory.
A code, once published, keeps its meaning. A diagnostic is of the tool's shared kind. It names
the part of the package it concerns and the object: a kind and the object's own name, a field
under its table. Such a name is one the database's author chose and can be a person's or an
organisation's; it never holds a value, a statement, a connection string or a path. So the
command has a summary that prints codes and counts only, and anything that reports on a
database that belongs to someone else (a census, a pull request) uses that.

### What the app is generated from

The assembly input the tool has today (`rfm_ir::app`) describes pages of visuals over a semantic
model, each with a query that only reads. Pages of bound controls over tables the app owns differ
from that in how data is reached, in the state a page holds and in the gates that judge it. So
the proposal is a second typed input, for a data application, and not a stretched first one:

- **entities**, with their fields, keys and relationships;
- **forms**, with their bound controls and each control's rectangle;
- **lists** (what a combo box or a list box offers) and **navigation** between pages and records;
- **actions as named items**: what a button, a macro or an event procedure was attached to, kept
  as a name and a location, never as converted code. The one thing read from a macro is
  navigation, from a closed list of actions ([below](#code-and-macros)).

Positions are carried in Access's own unit (the twip, 1,440 to the inch), as integers, and are
converted once, where the page is drawn. The report path's rectangles are whole pixels, and
Access's positions are not all whole pixels, so a plan that converted them would round.

It has its own path in the generator ([packages/assembler](../../packages/assembler)) and a forms
area in the component library ([packages/kit](../../packages/kit)). It shares with the report
path the app shell, the source map, the emitted tests and the repair briefs.

This is needed before the report and form slices and not before the inventory, data and query
slices. Its shape is settled on the first page to be proven
([open question 6](#open-questions)).

## Where the data goes

**A SQL database in Fabric**, read and written by the app through Rayfin's connector for it
([Connectors](https://rayfin.ai/docs/connectors),
[Fabric SQL sources](https://rayfin.ai/docs/connectors/sql-sources)). Why:

- A table's own keys (AutoNumber, text, composite), its relationships with their cascade rules,
  and its types carry over without anything being invented. Access itself states a SQL type for
  every field in the package it writes (checked).
- A saved query stays a query in SQL. The nearest dialect is the least translation.
- A load is a bulk load, not a row at a time.
- It is the path people already know for Access.

What Rayfin's public documentation says about that connector
([Fabric SQL sources](https://rayfin.ai/docs/connectors/sql-sources),
[Generating entity files](https://rayfin.ai/docs/connectors/entity-generation)):

- An entity over a table is read, created, updated and deleted through a typed client. A row is
  found by its key, and a composite key by naming every part. Related rows are reached through
  navigation fields. A write returns the stored row. A path over a self-reference cannot be
  queried.
- An entity declared with no primary key can be read, filtered, sorted, paged and aggregated,
  and has no read by key, no update and no delete.
- Identity columns, columns with a default and computed columns are recognised as filled by the
  server.
- Column types map to the app's types by family: `int`, `bigint`, `smallint` and `tinyint` to a
  number; `decimal`, `numeric`, `money`, `float` and `real` to a number; `bit` to a boolean; the
  date and time types to a date; `uniqueidentifier` to a string; the character types to a
  string. Any other type is read as text, with a warning.

What was measured on top of that, on one table and one view made for the purpose, follows.
The experimental record is not in this repository. The [generated project checks](#what-was-checked-with-the-generated-projects)
read the data over SQL and did not repeat these connector measurements:

- **Through the connector a page shows exactly text, booleans, dates as text, whole numbers up
  to 2^53 and decimals of up to fifteen significant digits.** The service writes a
  `decimal(19,4)` and a `bigint` with every digit; the app's client reads them as JavaScript
  numbers, which round them: 922337203685477.5807 arrives as 922337203685477.6, and
  9007199254740993 as 9007199254740992. A page shows such a value exactly only if the component
  library reads the response's text itself. The data and query gates judge the database and the
  response's text, never the rounded number.
- A `float` is written with 16 significant digits.
- A date and time arrives as text, with all seven digits of its fraction; dates in the years
  100, 1752, 1899 and 9999 arrive.
- **A view is read as an entity with no key.** The command that adds a connector discovers
  tables only, so the entity for a view is written by the tool; deployed, it is read like a
  table, with a filter.
- The connector's default identity is the app's owner; the signed-in caller is the alternative.

What its documentation does not say:

- The pages do not mention calling a function or a procedure with parameters. A filter on an
  entity is stated; so a query whose parameter only filters its result could be served by a view
  and a filter.
- A binary column is not in the list of types.

### The other home, and why it is not the default

Rayfin can also create an app's tables itself, from classes in `rayfin/data/`
([Data](https://rayfin.ai/docs/data)). Its public documentation says of those: every entity has
a UUID key named `id`, and composite keys and keys on another field are not supported
([Modeling entities](https://rayfin.ai/docs/data/modeling#entity-primary-key)); a relationship
is one-to-many through a generated `{property}_id` UUID column
([Relationships](https://rayfin.ai/docs/data/relationships)); the field types are UUID, text
with a maximum length, integer, decimal with a precision up to 28, boolean, date and time, and a
set of strings ([Field types](https://rayfin.ai/docs/data/field-types)); rows are seeded by a
script, one at a time ([Seeding data](https://rayfin.ai/docs/data/seeding)).

For an Access database that would mean a new key for every table, every foreign key rewritten,
no home for a floating-point number, and a load row by row. It stays the second option, to be
compared on the sample in the data slice. If it is ever used, three things follow from the
above: the original key is kept as ordinary columns and the new key is derived from the table
and the original key, so that the output stays deterministic; rows are imported in small
batches with a receipt per batch, while writes by anyone else are held off; and a table or field
whose name collides with a name the generated API reserves is renamed by a stated rule.

### The tool's output for the data

Run `rayfin-migrate access data <BUNDLE> --out <DIR> [--summary]` on an exported bundle
folder. The destination must be absent or an empty directory. `--out .` in an empty folder
fails because staging makes that folder nonempty; use a named destination instead. A killed
run may leave a `.access-data-*` staging directory, which contains rows, beside the output.
The command writes a
deterministic `database.sqlproj`, a table definition and a hash view per carried table, the
`rfm_check` schema, and `Script.PostDeployment.sql`. A carried query adds a view in the
reserved `rfm_query` schema and a paired hash view in `rfm_check`. The load uses a transaction and inserts
rows only into empty tables, keeping any integer AutoNumber values. The SQL filenames use
table IDs, not names. Primary key names start with `pk_` and the table ID; the tool takes the
first available numeric suffix if that name would collide with a table.

A table's columns, primary key and rows are written as the export holds them, or it is refused
with every applicable reason and field named. This
includes unsupported types and calculations, multi-valued fields and attachment fields without
complete, supported contents, unavailable rows, non-finite
numbers, dates finer than milliseconds, and names, keys or values the target cannot hold.
Only a table name beginning with `#` is refused on account of that character.
If the exporter could not describe a table, the report lists it separately in
`undescribedTables` with an `ACC0815` warning. It counts these tables separately from refusals,
and it then publishes nothing.
Columns, primary keys and complete attachment child tables with their parent foreign keys
are carried. The JSON names and counts the other indexes,
defaults, validation rules, restrictions on empty text, automatic Replication ID values,
relationships and links left behind. `leftBehind` and `counts` also name and count
`requiredAttachments`: Access's Required rule means at least one attachment per
record, and the SQL project does not carry that rule. The project and full JSON are as sensitive as the
database; `--summary` prints only counts and codes.

The tool translates a small subset of calculated Short Text fields into SQL computed
columns. A formula can use up to 16 terms separated by `&`: exact bracketed names of
ordinary Short Text fields in the same row, or double-quoted text literals without embedded
double quotes. The result must be nullable and unindexed, with `AllowZeroLength` disabled,
and the table must have at least one stored column. The sum of the input sizes Access
reports and the literal UTF-16 lengths must fit the result size Access reports. The generated SQL treats Null operands
in the concatenation as empty; the computed field returns Null for a zero-byte result
but preserves spaces. The `nvarchar` size is the size Access reports. The loader never
inserts the exported result. An unsupported formula or a disagreement with its exported
value is `ACC0701` on the field and refuses the entire table.
Fabric SQL mirroring [skips computed columns](https://learn.microsoft.com/en-us/fabric/database/sql/mirroring-limitations);
these fields are not available in OneLake or through the SQL analytics endpoint.

Before publishing anything, the command reads the entire bundle and independently parses
its written `INSERT` statements, evaluating supported calculated fields from the parsed inputs.
It compares row hashes with the exporter's as a multiset,
including duplicates. A parent-row difference is reported by primary key, or by hash for an
unkeyed table. The attachment proof takes its expected occurrences directly from the
exported parts; child differences name the field and the hash, even for a keyed parent.
This proves the offline script against the export, not that SQL parses it the same
way or that the hash views compute the same hashes. Those were checked on six synthetic projects in the
[live readback of the generated projects](#what-was-checked-with-the-generated-projects).
Nor does it show that the export equals the database, or check the table definitions.
The command exits 1 without publishing if table proof fails, the inventories disagree, a table
could not be described, or no table can be carried. Named table refusals otherwise do not
make the command fail. A query proof failure withholds all query views and exits 1.
The command publishes the tables, child tables and load script staged for the table proof
without rewriting or re-proving them.

Fabric's public REST API creates and updates a SQL database item from exactly such a project
([SQL database definition](https://learn.microsoft.com/en-us/rest/api/fabric/articles/item-management/definitions/sql-database-definition)):
the service builds it and deploys it. The offline command does not call this API. A
prototype measured the following; its record is not in this repository. The
[generated project checks](#what-was-checked-with-the-generated-projects) published with
DacFx and did not repeat the REST deployment:

- A project file of five lines and one `.sql` file per object created a database in one call,
  and updated it, with a project file that names version 2.1 of the SQL projects SDK.
- A post-deployment script in the project is run by the service. So the rows of a small
  database are loaded through the same call, as text the tool wrote offline.
- Deploying an app with the connector creates a GraphQL item beside it. In a test on 2026-12-19, decimals and 64-bit integers written to it as literals kept every digit.
- **The data gate needs no app.** A GraphQL item of the tool's own, over views that the tool
  wrote, was created through the public REST API and read with the tool's token. The whole
  prototype database (tables, indexes, the gate's views and the load) was created in one call
  to the general item endpoint.

None of these needs a SQL client in the tool. What a large table needs is
[open question 4](#open-questions).

#### What was checked with the generated projects

Access with DAO collating order 1033 accepted distinct fields in one table whose names
differed by one or two trailing ASCII spaces. The pair that differs by two was exported,
and the export preserved both spellings. For that pair, `access data` refused the table
with `ACC0707` on both fields and wrote no table definition, hash view or load script.
There was no project to build or deploy.
This tests the offline refusal, not whether SQL accepts both identifiers. No other Access
collating order was measured.

In the earlier checks on 2026-12-22, all six synthetic projects built locally and deployed with DacFx to SQL databases in
Fabric. Over SQL, all 13 table counts and 25 row hashes matched the Access exports,
including two empty tables and the multiplicity of duplicate rows. Eight deliberate
changes were reported: six by key, two by row hash. Publishing five of the six projects
again added no rows and changed no hashes. Synthetic 1 was not republished.
The next AutoNumber was 3 after a highest loaded
key of 2. A supplemental 255-field table deployed with all its columns and its row
hash matched. Those sessions did not cover the Fabric connector or the public template.
The complete run with the repository runner matched 13 table counts and 25 hash
occurrences in the six fixtures, and eight counts and 223 hash occurrences in
the pinned Starter template. It checked the two supplements separately.
See the [evidence](access-sql-evidence.md) for counts and limits and the
[Fabric readback guide](../../crates/access/export/fabric/README.md) to repeat the checks.

On 2026-12-25 the checker deployed two invented exports with saved joins to SQL databases in
Fabric. In the first, two inner joins over the same two 1,000-row tables gave 900 rows each and a
one-table view gave three; in the second, five views gave 12 rows, two of them none. For every
view the column names, their order and types, and the rows, duplicates included, matched what
Access had recorded. Each of three deliberately wrong versions of one join was reported as not
matching. No join near the limits was run in Fabric.

### Types

"Access states" is the SQL type in the package (checked for every row that has one).
The column is what `access data` writes; a field of a type marked refused makes the tool refuse its whole table. Notes
marked measured refer to prototype runs, not to the command's offline proof.

| Access type | Access states | Project column | Notes |
|---|---|---|---|
| Yes/No | `bit` | `bit not null` | Access stores -1 and 0; the target holds 1 and 0. A Yes/No in a table is never null; one that comes out of an outer join in a query can be |
| Byte | `tinyint` | `tinyint` | |
| Integer | `smallint` | `smallint` | |
| Long Integer | `int` | `int` | |
| AutoNumber | `int` | `int IDENTITY(1,1)`, with the original values kept on load | An AutoNumber that is a Replication ID becomes `uniqueidentifier`; its automatic value is left behind |
| Large Number | none | `bigint` | The type comes from the oracle file. Exact in the database and in the connector's response; a page shows a value above 2^53 rounded (measured) |
| Single | `real` | `real` | The bits are stored as held, the smallest subnormal and negative zero among them (measured) |
| Double | `float` | `float` | The bits are stored as held, the largest double and negative zero among them (measured). A double below the smallest normal one is stored as zero when it is written as a literal and exactly when it is made by arithmetic, so the load writes such a value as an expression (measured). The connector's response gives 16 significant digits, so the data gate does not read values back through it ([The gates](#the-gates)). Access accepts NaN and the infinities (measured) and the target does not: a field that holds one blocks its table by name |
| Currency | `money` | `decimal(19,4)` | The same range and scale as `money`, and exact in the database and in the connector's response; a page shows more than fifteen significant digits rounded (measured) |
| Decimal | `decimal` when the field was declared with a precision; none for one made through the engine's object model without one (measured) | `decimal(p,s)` with the field's own precision and scale | From the oracle file, which takes them from the engine's field properties (measured: 28 and 10 as declared, and its values are stored as held). A field without a stated precision or scale makes the tool refuse its table. A field whose stated precision is above the engine's 28 is not exported: the engine itself does not read it back as written (measured) |
| Date/Time | `datetime` | `datetime2(3)` | `datetime` cannot hold a date before 1753; Access can. A zero date in Access is 30 December 1899. A date has no time zone, in Access or in the target. The engine hands a date over to the millisecond; a field with a finer value makes the tool refuse its table |
| Date/Time Extended, Binary or unknown type | none | Refused by name | No mapped column |
| Short Text | `nvarchar(n)` | `nvarchar(n)` | |
| Long Text | `ntext` | `nvarchar(max)` | Known as Long Text by its type, never guessed from a size. `access data` does not flag rich text. |
| Hyperlink | `ntext` | `nvarchar(max)` | Holds display text, address and sub-address in one value, separated by `#`. The page plan parses it |
| Replication ID | `uniqueidentifier` | `uniqueidentifier` | |
| OLE Object | `image` | `varbinary(max)` | The bytes are stored as held (measured on a short value). What a page does with them is another matter: they are the object as Access wraps it, not a picture |
| Attachment | none (a complex type) | `dbo.<parent>__<field>__attachments` | Copies the supported parent key; preserves bytes and metadata, not the Access storage wrapper. Limited to 512 KiB per file, 16 MiB and 10,000 occurrences per source table, and 4 MiB per encoded parent. Incomplete or unkeyed fields refuse the parent table; re-export count-only bundles. |
| Multi-valued field | none (a complex type) | Refused by name | Child values are not exported. |
| Calculated field | the result's type | SQL computed `nvarchar(n)` for the supported Short Text subset | Exact same-row Short Text references and double-quoted literals, alone or joined with `&`, subject to the limits above; all other forms are refused by name |

Each attachment child holds `parent_key_1`, `parent_key_2`, and so on, a one-based
`occurrence`, nullable `file_name`, `file_type`, `file_flags`, `file_timestamp` and
`file_url`, and non-null `file_bytes`. The copied key and occurrence form the child primary key. The copied
key also has a foreign key back to the parent. The child can use 896 declared bytes
for the parent key: `occurrence` takes four bytes of the clustered key's 900.
The offline collision check uses simple Unicode case folding and ignores trailing spaces, not every SQL
collation equivalence. As with parent keys, the server can also reject a child
key with more than 32 columns at publish.
The report's `attachments` lists each carried field and its proved count;
`counts.attachmentRowsProved` totals them, including zero when a child is carried.

A Fabric round trip on 2026-12-23 matched 3 parent row hashes in 1 parent table and
7 attachment hashes in 2 child tables for an invented export, including one parent
with no attachments. The pinned template matched 233 parent row hashes in 9 parent
tables and 9 attachment hashes in 1 child table. Neither case had an unexpected
table or view. Both scratch databases were hard-deleted (HTTP 200) and verified
absent from the active list. The round trip was repeated after the final cleanup
correction, with the same counts and two hard deletes. Plain-delete fallbacks
were tested only with stand-ins. Compressed storage inside Access was not observed.
Non-null flags, timestamps and URLs were shown only with stand-ins, and maximum-size
live publishing was not shown. See the
[export bundle notes](https://github.com/chcaru/rayfin-migrate/blob/main/crates/access/export/README.md)
for the attachment and cumulative batch limits.

### Keys, relationships and constraints

- In the offline project, a primary key stays the primary key, in field order and direction.
  Required and key fields, Yes/No, and AutoNumber are `NOT NULL`. Secondary indexes,
  relationships, defaults and validation rules are reported but not written.

The fuller design, not yet implemented:

- A unique index stays unique.
- A relationship that enforces integrity becomes a foreign key with the same cascade rules. One
  that does not enforce it is recorded and reported, and is not made a constraint.
- A default value and a validation rule become a default and a
  check constraint when their expression translates, and are reported by name when it does not.
- An index that is neither primary nor unique is carried as an index. Its settings that the
  target has no equal for are reported.

## Queries

`access data` writes `[rfm_query].[Access name]` for an admitted saved SELECT over one
carried local table, with no aliases, predicates or expressions in the SELECT
list or `ORDER BY`.
The allowed types are Integer, Long Integer (including AutoNumber), Currency, Date/Time,
Short Text and Long Text. A sole `*` or `table.*` expands to every field in table order, or
is refused if any field cannot be included. It cannot include an attachment or calculated
field. The full report gives `expandedColumns` for an expanded view, counting only columns
expanded from stars in a mixed join projection. A column added later
does not join the view: re-export and regenerate to change its column list.
A named Short Text calculation already carried by the table can be read by name
(`readsCalculatedField` in the full report): the view reads the SQL computed column, not a
loaded Access value; offline proof uses the table evaluator, and live SQL is a separate check.
The export must contain the query part, an explicitly empty parameter list and an indexed
result with the same column names, order and types. Re-export a bundle missing its result.

A join can connect two to five different carried tables. Each join must be an `INNER JOIN` on one
equality between qualified stored Long Integer fields, one from each side. An inner join that is
an operand of another must be in parentheses. NULL matches nothing. A chain without parentheses,
an outer or comma join and a table alias are refused as `join` or `alias`; inside parentheses the
cause can be `expression` ([codes](#inventory-diagnostics)).

Named fields and `table.*` can be mixed. A named field in a join can have an alias, which must be
exactly the label Access recorded for that column. An unqualified name in the SELECT list or in
`ORDER BY` that equals an alias of the list is refused (`field`): qualify it with its table. A
saved datasheet sort can use the label, alone or qualified with the query's name.

In the full report, `columns` gives each column's `table` and `field`, and its `alias` if it has
one. Sort keys name their table, and a saved key its `alias`. `proof` is `offlineJoinEvaluation`.
The export records no source field or width for a result column: `field` and the width are what
the converter bound. Rows reveal a wrong field only where the values differ. A join key and its
partner hold equal values, and a view with no rows does not confirm the source field, width
behind an alias or join key. Only the live readback runs the SQL.

The offline evaluator indexes the next table's non-NULL keys at each step and counts actual
matches, including duplicates. The proof reads the load script once for all views. It retains
only join keys and projected columns, in arrays sized from verified table counts. A single very
long input line can still take tens of MiB to decode. Joins with at most 512 input rows and at most
4,096 recorded rows are checked first: two-table joins without an alias, then the others in
listing order. The rest follow by increasing total input rows, ties in that same order.
A shared column is counted once.

A join that exceeds a resource limit is refused alone, before the proof (ACC0715).
The tables are converted. This query is not: write its view by hand in Fabric, or change the
query and export again.

| Cause | Limit and what to do |
|---|---|
| `joinRows` | The tables of this join hold more than 500,000 rows together. |
| `joinMatches` | One step of this join gives more than 250,000 rows, or Access recorded more than 250,000 result rows. |
| `joinSize` | This join needs more memory or work than one query may use: 192 MiB charged or 128 million evaluation steps per pass. Selecting fewer columns, or shorter text, can bring it under the limit. |
| `joinShared` | The joins checked before this one used the space that all joins share: 384 MiB charged, 512 million evaluation steps per pass, or 2 GiB of table rows read while checking joins. It might fit alone: in a copy of the database, delete saved joins you do not need and export again. |

A charge counts, at worst case, what a join keeps in memory. It is not a cap on the memory the command uses. Each carried join is evaluated
twice, and each pass has the same step limits. Comparing a join's rows has no limit of its own:
the row, match and evaluation limits bound it. `joinPredicate` and
`joinSelf` refuse unsupported edges, `joinKeyType` (ACC0716) a key that is not a stored Long
Integer, and `joinSchema` (ACC0717) columns that differ from the export. An unreadable staged
table in preflight gives `queryProofUnreadable` (ACC0718). If the rows of any
admitted view differ from Access's, all query views are withheld.

The exporter defaults to `-MaxRowsPerTable 100000` and `-TimeLimitSeconds 900` (maximum
3,600 seconds). On one Windows machine while other work ran, a two-table export with
10,000 rows per table and one saved join finished in 97 seconds. The tables streamed in the
two runs at about 293 rows per second combined: 372–421 for the two-column table including startup and 224–243
for the four-column table. The saved result streamed at 738–833 rows per second. These rates are
observations, not a time guarantee.

A second run, with 100,000 rows per table, finished reading both tables and the saved result, then the
package cleaner refused at 851 seconds. It allows up to 2,000,000 nodes per XML part and
depth 128. Neither exporter flag changes that check. The smaller export's two table parts
had 120,056 and 200,060 nodes. A rough sum from those two measurements, not a rule for every
table, is `rows × (4 + 4 × columns)` plus a small header. At that serialization the cap
leaves about 166,000 rows at two columns, just under 100,000 at four, about 24,000 at 20, and
about 10,000 at 50. For a larger or wider table the exporter refuses the whole export: no complete
bundle is published, and lowering `-MaxRowsPerTable` does not help.

If export succeeds, these sums, not measurements, estimate how many projected columns
from the larger table fit in the join's memory allowance besides its key. They assume the
other table is small and every row matches. Count actual text lengths, not field widths;
Access's column limit also applies, including key columns.

| Largest table | Up to 12 characters | About 20 | About 50 | 255 | 1,000 | 4,000 |
|---|---:|---:|---:|---:|---:|---:|
| 10,000 rows | 255 | 245 | 136 | 35 | 9 | 2 |
| 50,000 rows | 55 | 44 | 24 | 6 | 1 | 0 |

The exporter's own cap is lower for short text. By the rough sum above, a table of 10,000 rows can hold about 48
columns and one of 50,000 about 8, key included. A larger figure in this table cannot be exported today.

The view is unordered. SQL `ORDER BY` and an active saved datasheet sort are reported
(`ACC0719`), including key, direction and whether the view exposes the field where they
can be resolved. A consumer can reapply only exposed keys. For a statement sort in a join,
`field` is the source field: match `table` and `field` in `columns` and use the alias where present. The source
name can be another column's alias. Collation and tie order are not promised. Nonempty saved
filter text or an unreadable filter block refuses the query unless
`FilterOnLoad` is explicitly off. An unset `OrderByOn` is treated like on; an active unreadable
sort block is reported as unresolved. An absent or empty sort value is not a setting. Older
manifests aggregate skipped system objects and cannot give a separate count of skipped temporary
queries. Saved datasheet hidden or moved columns are not applied to the view.

The SQL that is parsed is the engine's own statement of the query, from the oracle file. The
package states it only for a query that was never saved from the designer
([above](#what-a-package-keeps-and-what-it-leaves-out)), and for none of the first sample's 30.
The inventory compares objects; when the engine supplies SQL, it replaces the package's
statement without comparing the two SQL texts.

What this first slice does not translate:

- Access's operator precedence, which is that of its expression language and not that of SQL;
- `PARAMETERS` declarations, and a bracketed name that is no field, which Access treats as a
  parameter to prompt for;
- `DISTINCTROW`, `TOP n` and `TOP n PERCENT`;
- `!` between the parts of a name;
- `LIKE` with Access's wildcards (`*`, `?`, `#`, `[!x]`), and date literals between `#`;
- `TRANSFORM ... PIVOT`, the crosstab;
- a query that reads another saved query.

Possible later work, requiring separate rules and tests against the engine: other joins, grouping,
unions, the wildcards (`*` to `%`, `?` to `_`, `#` to `[0-9]`, `[!x]` to `[^x]`), date
literals, `IIf`, `Choose` and `Switch` as `CASE`, `Nz` with two arguments as `COALESCE`, the
string and date functions that have an exact equal, `CCur` as a conversion to `decimal(19,4)`,
and a crosstab whose column headings are fixed in the query.

What blocks by name, always:

- the domain functions (`DLookup`, `DCount`, `DSum`, `DFirst`, `DLast` and the rest);
- `Format`, `Eval`, `Environ`, `CurrentUser`, `Partition`;
- `First` and `Last`, whose answer depends on the order the engine happens to read rows in;
- a crosstab whose columns depend on the data;
- a call to a VBA function, and a reference to a control on an open form;
- an average or a division that Access computes in floating point, until its exactness is
  proven on the engine's own results;
- a pass-through query, whose text is in another server's dialect.

Reports read the views and the tables through the connector. There is no semantic model and no
DAX in this path.

A query with parameters cannot be a view. What it becomes (a function that takes the
parameters, or a view the page filters) is [open question 5](#open-questions). Action queries
(append, update, delete, make-table) and data-definition queries are inventoried and named as
residue at first.

Each blocker is an entry in the planner's registry and a row in the user guide's list of
blockers, as for every other source.

## Reports, forms and code

- **A report** becomes a read-only page: its record source as a view or a table, its group
  levels, its sorting and its totals, drawn with the component library's table and matrix. The
  page is for reading on a screen; for print, see [below](#a-report-for-print).
- **A form** becomes a page with bound controls that reads and writes through the connector. It
  needs the second assembly input and the forms area of the component library, and comes after
  the reports.
- **A macro, a module and an event procedure** are translated in the finishing step
  ([below](#code-and-macros)).

### A report for print

An Access report is made for paper: a page header and footer, a header and footer per group, a
detail band, totals. A page of an app is not that. A paginated report is.

The option, to be decided by the maintainers because it adds items beside the app: each Access
report also becomes a paginated report in Fabric, written by the tool as a file in the Report
Definition Language, with the same view in the SQL database as its dataset, and reached from the
report's page in the app. Its numbers are then the view's, which the query gate already judges,
and there is no second translation of the query.

Fabric's public REST API creates a paginated report item from a definition whose one required
part is that file
([Paginated Report definition](https://learn.microsoft.com/en-us/rest/api/fabric/articles/item-management/definitions/paginatedreport-definition)),
so the tool would write it as text, offline, under snapshot tests, and deploy it as it deploys
its other items. To be established: which of a report's bands, groupings, expressions and
controls have an exact equal in that language, and what the reference for a printed report is
(Access can write a report to a file).

### Code and macros

A language model translates VBA to another language well. The question is where that happens
and what proves the result.

It does not happen in the tool's own pass. That pass gives the same bytes for the same input and
is proven against the source, and a model's output is neither. It happens in the finishing step,
as for every other source ([finishing with an agent](../user/finishing-with-an-agent.md)): the
tool calls no model. It writes one bounded brief per item, an agent of the user's choosing does
the work, and the tool checks the result.

For code, the tool therefore produces three things:

1. **The inventory**: every macro, every module, every procedure in it, and every event
   procedure behind a form or a report, classified by what it is attached to (a button, an
   event of a form, a query that calls it), what it reads and writes (tables, controls, files,
   other programs) and what calls it.
2. **A brief per procedure**: its text, what the inventory says of it, the generated page or
   module the translation belongs in, what not to edit, and the command that checks the result.
3. **The reference**: what the original does, taken from Access itself. For a function, the
   values it returns for recorded arguments. For a procedure that changes data, the tables
   before and after, on a copy of the database. For an event procedure, the state of the form
   and of the tables after the same recorded steps.

A translation passes when it returns the same values, or leaves the tables in the same state,
as Access running the original. One that was deliberately made wrong fails. So a model's
translation is proven, not trusted.

What cannot be run that way is named, and left to a person with its brief: a procedure that
shows a dialog and waits, reads the clock, or calls the operating system or another program.

**Navigation is read, not converted.** A macro is a list of named actions with arguments,
declared in the database. For an embedded macro with actions only on a closed list (open a form,
open a report, close the window, go to a record), with no conditions and arguments the list
knows, the tool reads a typed navigation plan. Open Form admits literal data and window modes
and a single equality matching the target's one key to a field or bound control on the current
form. A path through a subform control is admitted for the form it contains at load only.
An unsupported filter, computed argument, or other condition takes the whole macro off the
list. That handler and any named macro handler stay finishing slots (`ACC0603`).

`export.ps1 -FormsSources` also writes `forms-sources.json`: your regional settings and the
names and types of saved-query fields, and no rows. A query that reads a crosstab without
fixed headings has values from your data as field names. With the record, `access forms`
prints the app input as JSON for a form that has no data, or that reads local tables and
saved queries. It names every source the exporter could not read. It refuses a form with
a list built from SQL text or a total over an expression. The app has no data source yet:
a form bound to data shows an error, not rows.

Run from the clone's root. Keep the input outside the clone and choose unused
paths outside it for the export and package copy:

```powershell
powershell.exe -NoProfile -File .\crates\access\export\export.ps1 -Database ..\Input.accdb -Out ..\private-access-export -FormsSources
Copy-Item ..\private-access-export\package.accdt ..\MyApp.accdt
rayfin-migrate access forms ..\MyApp.accdt --sources ..\private-access-export\forms-sources.json --form "MyForm"
```

The copy gives the app its name: use the file stem you want and keep the copy outside the
bundle. Use the package and the record of the same export. `access forms` refuses a record
written for a different package (`ACC0612`). It compares the package's bytes, so a renamed
copy is fine and a package saved again is not. It does not compare regional settings: after
you change them, export again and use the new record. The command writes no file; save its
stdout outside the clone, as UTF-8 without a byte order mark. Repeat `--form` for additional
hosts. Keep the export, sidecar and generated input private.
The sidecar is not fixture data and the bundle proof does not read it.
The package supplies the form designs and table schema. An untyped field without a matching
engine type stops assembly. The reference is used for validation, not assembly.

The kit's `RecordReader` reads records, counts, and aggregates one entity at a time. Columns
marked exact preserve all decimal digits when read from JSON numbers or decimal strings;
nulls stay null. Fixture readers return only the aggregates recorded for the requested filter
and field, rather than calculating them from displayed rows.

Measured with Access 16.0 (build 20729), on one synthetic database made for the purpose:
Access's automation ran a function and returned its value, and ran a procedure that changed a
table, on a copy, with the original left untouched. Which procedures it can run and observe in
general, and how an event procedure is driven, is to be established.

Three rules of care, from the start:

- Any text that comes from a database (a caption, a name, a value) is escaped wherever it
  reaches generated markup or code.
- Before a brief for a finishing agent carries any SQL or any code from a database, its
  literals, its comments and anything that looks like a credential are redacted. If the
  redaction cannot be done with certainty, the brief is not written.
- A query's structured connection and a linked table's structured data source never leave the
  reader. Each is reported by presence, not by value. Retained free text is stated as held
  in the private complete inventory only.

## How proof works

### The oracle

The engine, read by the exporter. It is local and exact: no browser, no network, no timing.

- **Per table**: the row count and a hash of every row, never of a sample.
- **Per saved select query**: the rows the engine returns. For a query with parameters, the rows
  for each recorded set of parameter values. (Checked: the engine returns both.)
- **Per form** (later slices): what Access shows when it opens the form, read through Access's
  automation. Checked on one synthetic database, on a copy: for each record, the value in each
  bound control, the option an option group holds, each control's rectangle, the rows a combo
  box lists and the rows a subform shows for that record. To be established: the text a format
  produces, a control's state where code changes it, and a form that runs code when it opens.
- **Per report** (later slices): what Access writes when it is asked to export the report. As
  text: the values in reading order, with each group's header, its totals and the page numbers.
  As a PDF: the page as Access prints it. Checked on the same database: both were written, and
  the text holds each group's value and count. Access's export of a report as XML is no
  reference: it gives the rows of the record source, not what the report computes. To be
  established: reading positions from the PDF.
- **Per function and procedure** (the last slice): what Access returns or changes when it runs
  the original, as [above](#code-and-macros). To be established.

It fails closed: a table or query the engine could not read is a recorded failure, never an empty
result.

The row hash has one canonical form, so that the exporter, the tool and the target database
compute the same bytes. Measured with the engine on a synthetic table of edge values:

- a null is the byte 0. A binary value is the byte 1, its length as eight bytes and its bytes.
  Any other value is the byte 2, the length of its text in bytes as eight bytes, and the text;
- **a text's bytes are its UTF-16 code units, low byte first, exactly as held.** That is what
  both Access and the target store, so nothing is converted. (An encoder is not used: the first
  prototype's encoder replaced a surrogate that had no partner, and hashed another text.)
- the text of a value is fixed per type. A boolean is `1` or `0`. A whole number is its digits.
  A Currency has exactly four decimals and a Decimal exactly its field's scale. **A
  floating-point number is the hexadecimal digits of its bits**, so that there is nothing to
  format and nothing to disagree about. A date and time is `yyyy-MM-ddTHH:mm:ss.fff`. A GUID is
  in the hyphenated form, in lowercase;
- the hash is the SHA-256 of the row's bytes.

Three things the engine holds that a reader would not expect, each measured, each counted per
field by the exporter and never changed in silence:

- **a number that is not finite.** The engine accepts and returns NaN and both infinities. The
  target's floating-point type holds none of them: such a field blocks its table by name;
- **a time finer than a millisecond.** A date is a number of days, and one computed from a
  number can be finer than the millisecond the engine hands over. The row holds the
  millisecond. The exporter reports the count by field, and `access data` refuses the table;
- a negative zero, a text that holds a NUL, and a surrogate with no partner are kept as they
  are.

**Not an oracle:** a result the tool computes from its own translation of a query, and a binding
read from the same form text the front end reads. The first checks the tool against itself. The
second is self-consistency; it is useful, and it is not proof.

### The gates

Every gate that applies is held at full strength. One that does not apply is named with its
reason. The numbering is the tool's ([validation.md](../validation.md#gates)).

| Gate | For the Access source |
|---|---|
| G0 Staging | **The data gate.** For every table, the rows in the target equal the engine's: the same count and the same hash of every row. Key uniqueness and every relationship hold in the target. Exact, with no tolerance. **The hash is computed inside the target database, from what it stores**, by a view the tool writes for each table, and read over HTTPS: no value is read back and reformatted ([below](#the-data-gate-as-measured)) |
| G1 Values | **The query gate.** For every saved select query that translates, the view's result equals the engine's as a multiset of rows, with the tool's existing rules. A query that could not be judged is counted as not judged |
| G2 Formats | A control or column with a format shows the same string as Access does for the same value. Needs the oracle for forms and reports |
| G3 Interactions | **The write gate.** Through the generated page: create a row, read it back, change it, delete it, and after each step the target's table equals what the engine holds after the same step on a copy of the database. Also: a combo box lists what Access lists; a subform shows the rows linked to its parent's record |
| G4a Bindings | Every bound control is bound to the same field, every list to the same row source, every subform to the same link fields |
| G4b Render and layout | Every control renders with no error, and its rectangle matches the form's or the report's |
| G4c Rendered fidelity | What the page renders against what Access renders. A later slice; the reader of Access's window is to be established |
| G5 Speed | Not defined yet. Access is a desktop program reading a local file; what a fair comparison is, is [open question 12](#open-questions) |
| G6 Code health | Unchanged: the generated project type-checks, lints, builds and passes its generated tests |

An offline row match checks the staged SQL load script without running it in a database.
For saved queries, the verifier parses each staged view on its own. It compares its labels
with Access's result and, for a join, its tables, join keys and columns with the converter's plan.
It then projects or joins the decoded load-script rows and compares the full hash multiset
with the indexed query export.
This is the converter's own evaluation: no database has parsed or run the SQL. `schemaOnly` means
the view's schema was checked against a verified zero-row result. `offlineMatched` means
the exported nonempty result matched that offline projection. Both carry `live: pending`
in the full report; neither means that the view was run by a database. The live gate is separate: after
publishing, it checks the actual view catalog and reads hashes from the paired
`[rfm_check].[qNNNN]` view, not from loaded query rows. Matching says nothing about future edits,
collation or display order. A query proof failure withholds all query views and exits nonzero.
The command publishes the tables, child tables and load script staged for the table proof
without rewriting or re-proving them.

An export with a saved query, including one whose description could not be read, adds
`queries` and `counts.queryCounts` to the full report even if no view carries. Each query
entry records its state and the applicable refusal or residue codes and causes; the full
report is private. `queryCounts` counts states and reason occurrences, `rowsProved` totals the query
row occurrences proved, and `livePending` counts the views awaiting live readback.
`--summary` prints the counts object (with `queryCounts` at the top level): counts and
codes only, with no names, source SQL, or data. The live checker requires frozen query IDs
and row counts and compares the views by schema and name. It reports any unexpected view
in any schema unless `sys.views.is_ms_shipped` marks
it as shipped by the database service.

### The data gate, as measured

The following was measured on a synthetic database of edge values, against a SQL database in
a Fabric workspace. The record is not in this repository. The
[generated project checks](#what-was-checked-with-the-generated-projects) have since repeated the
eight changes and the second application, and checked 25 row hashes. The rest is still to be repeated:

- **The row hashes computed in the target equalled the engine's for every row**, read through a
  SQL connection and through the gate's own GraphQL item: the limits of every numeric type,
  negative zero, subnormal numbers, dates in the years 100 and 9999, a text with a NUL, a text
  with a surrogate that has no partner, a text of 70,003 units, a binary value, the same row
  twice in a table with no key.
- **Before they did, the gate found two faults in the prototype**: the text it gave a date that
  has no milliseconds, and the smallest double, which the target had stored as zero from its
  literal. Both were faults the offline tests had passed.
- **Each of eight deliberate changes to the target failed the gate and named its row**: an
  integer lowered by one, a space added to the end of a text, a negative zero made a zero, the
  last digit of a double, a null made an empty text, the values of two columns of one row
  swapped, one of two equal rows deleted, a row added.
- A second application of the same project loaded nothing again.
- 50,000 hashes were read in one call in 4.4 seconds; the view computes them in 0.4 seconds.
- **What the gate cannot see is a value the reference itself lost.** It did not see the empty
  hand-over described [above](#what-a-package-keeps-and-what-it-leaves-out); the package, as
  second witness, did.

The gate's views and its GraphQL item are the tool's, not the database's: they are removed
after the gate unless the person asks to keep them, and the tool says which it did.

### A census

The offline census needs databases whose terms allow it. Candidates, each to be checked for its
terms before use:

- the templates Microsoft publishes for Access. Its page
  [Featured Access templates](https://support.microsoft.com/en-us/access/featured-access-templates)
  offers about thirty for download, the Northwind samples among them, each as a template package.
  A census can read those as they are fetched, on any platform. The page's text states no
  licence;
- public repositories that hold Access databases under an open licence. Each needs a Windows
  machine once, to export its bundle, and nothing after that.

The rules are the Tableau census's: keep the list and the files outside the repository, and
publish counts and names of blockers only. Whether a public set of useful size exists is
[open question 11](#open-questions).

### Samples

The source has no manifest of samples yet: `corpus/access/` does not exist, so nothing fetches
an Access sample and CI checks none. A developer who has downloaded a sample checks it locally:
`RFM_ACCESS_BUDGET_SAMPLE` names the template package, which the budget test and the form test
read, and `RFM_ACCESS_SAMPLE_ENGINE` names the engine record of the same template, recorded
independently, which the form test needs as well. A sample that is a database and not a
template package is exported locally first. Neither the sample nor anything taken from it is
ever committed. Tests in the repository use synthetic bundles, and the synthetic databases they
are exported from are built by a script, never copied from a real one. One ignored test in
`crates/access/tests/support/bundle.rs`, run only on request, checks counts from the public sample.

The first sample is Northwind, the sample Microsoft publishes for Access, in the edition the page
above calls the Starter Edition. The page states no licence, so the file is never committed and
is not yet listed in a manifest: a developer downloads it from that page.
The pinned download is 4,333,970 bytes, SHA-256 `fbb8c6761491b62965f961fbcafbd8a1e4004e01e4ed79f6fa2d91b48cf8e865`.
Counts of its objects by kind may be published. No value from it appears anywhere in the repository;
a few table and field names in one synthetic fixture are also names in it, and that fixture's values
are invented.

Read as it is downloaded, with no Access involved, the package holds 417 parts, each of a kind the
reader knows: 9 tables, all with rows (87 fields, 34 indexes, 233 rows), 5 relationships, 30
queries, 30 forms and 7 reports with 659 controls between them, 4 macros and 8 modules, beside
its properties, its navigation pane and its code references. Two of its numbers shape the plan:

- **None of its 30 queries carries its SQL.** Each is held as a design tree, so every query's
  statement must come from the engine.
- Its forms and reports handle 109 events: 40 in code behind a form or report (22 forms and one
  report have code), 62 by an embedded macro and 7 by a named macro.

That is the size of the first target.

A template package has no engine's answers beside it, so the sample is also opened once on a
machine with Access, to write its oracle file. Measured on the first sample, in counts only:

- Access made a database from the package in 49 seconds. The engine then stated the same 9
  tables, 87 fields, 233 rows, 5 relationships and 30 queries as the package's inventory. All 9
  tables have a primary key; 2 fields are calculated.
- The engine listed one extra macro whose name starts with `~`. The exporter skips such
  macro names and counts them with the other skipped objects. The permanent macro inventories agree.
- **The engine states the SQL of all 30 queries.** All are select queries; 2 take parameters, so
  28 can have a result in the bundle without anyone recording values.
- One field is an attachment: 9 rows hold 9 files.
- No number that is not finite, and none of the 15 date fields holds a time finer than a
  millisecond.
- Opened as the exporter would open it, the database opened two forms by itself
  ([Known limits](#known-limits)); Access then saved it as a template in 17 seconds.
- The package read here and the one Access saved again give the same inventory but for
  differences that each have a name: one more index per relationship (5), two fewer resource
  parts, one more property in each form and report, and larger metadata parts. The list of such
  named differences is closed: any other difference between a package and its engine fails the
  bundle until it has been looked at.

## The slices

Each slice is a pull request, or a few, with its evidence. Each is useful alone.

| Slice | Work | What proves it |
|---|---|---|
| A. Inventory | The front end reads a template package into a typed inventory with `ACC` diagnostics and coverage. The complete inventory keeps original values; `--summary` prints counts and codes. The exporter omits machine-specific metadata and represents recognized connection strings by kind and digest | Compare the package and engine inventories, reporting every difference. Repeat the export on matching Windows and .NET Framework builds and compare every file. Synthetic bundles exercise object coverage, connection redaction and refusals of malformed input |
| B. Data | The type map; tables, keys, relationships and constraints as a SQL database project; the load | G0 on every table of the sample: counts and row hashes equal the engine's. A deliberately changed row fails the gate by name. Every type that is mapped with a loss or blocked is listed. A test per row of the type map |
| C. Queries | The parser for Access SQL; saved select queries as views, each construct either translated or a named blocker | G1 against the engine for every query that translates; the count that translate and, for the rest, the blockers by name. A deliberately wrong translation fails |
| D. Reports | Reports as read-only pages, with their group levels, sorting and totals, from the second assembly input | G1 for each report's record source and totals, G4b, G6 |
| E. Forms | Three forms end to end: one that shows a single record, one that shows many, one with a subform | G4a, G4b and G6, and G3's round trip of a create, an update and a delete, each compared with the engine |
| F. Code and macros | Every macro, module and procedure listed and classified, with a brief and, where Access can run it, the reference of what the original does | The count equals the inventory's count of those objects; a brief names its object and location. On a synthetic database: a correct translation of a function and of a procedure that changes data passes the check, and a deliberately wrong one fails. The tool's own pass converts nothing |

Slice A needs no Fabric capacity, and for a template package no Windows either. Slices B and C
are written and tested offline as text, and need Fabric only for their gates. Slices D and E
need the second assembly input
([What the app is generated from](#what-the-app-is-generated-from)).

### Inventory diagnostics

Run `rayfin-migrate access inventory <PATH>` on a template package or an export bundle folder.
For a bundle, the reader verifies the exported files, uses the engine's SQL when supplied, and
reports engine row counts and findings under `oracle`. An unexplained difference between the
package and engine inventories produces an error and a failing exit status. Missing
or damaged attachment parts also produce a diagnostic and a failing inventory exit.
**The complete output is as sensitive as the database.** Use `--summary` for shareable counts
and codes; it does not print names, retained values or diagnostic details. A bundle summary
includes `oracle.notExactInDouble`: counts by type of exported table values that would change
when written through a double.
In both modes, `counts.notRead` counts the objects listed as not read (refused, missing,
without matching metadata or owner, or a data macro with another root). Its keys match the
plural inventory list names (such as `forms`), omitting kinds with no refusals; it is `{}`
if none.

| Code | Severity | Meaning |
|---|---|---|
| `ACC0001` | error | A part could not be decoded or parsed, so its contents were left out. |
| `ACC0002` | warning or refusal | A part exceeded a size, XML resource or text entry limit and was not read, or the package ran out of retained bytes or steps. |
| `ACC0003` | warning | The template did not state format 2; reading continued. |
| `ACC0004` | warning | The package diagnostic limit was reached; the message counts unlisted findings by severity. This finding belongs to the whole package and has no location. |
| `ACC0005` | warning | A name exceeds the 1,024-character limit and the object was not read. |
| `ACC0101` | warning | The part was of no known kind and was not read. |
| `ACC0102` | warning | The reader did not handle an XML element. |
| `ACC0103` | warning | The reader did not handle an XML attribute. |
| `ACC0104` | warning | Text properties or blocks are unhandled; the message gives both counts for the part. |
| `ACC0201` | warning | A field has no stated Access type; the engine is needed to find it. |
| `ACC0202` | warning | A field nests deeper than the reader follows. |
| `ACC0301` | warning | A query has a connection string that was not kept. |
| `ACC0302` | info | A query's SQL is not in the package and must come from the engine. |
| `ACC0401` | info | A relationship does not enforce integrity. |
| `ACC0402` | warning | A relationship refers to missing tables or fields, or its column counts disagree. |
| `ACC0501` | warning | The navigation pane names an object without a corresponding inventory entry. |
| `ACC0502` | warning | The package holds a linked table without its schema or rows. |
| `ACC0503` | warning | An object's metadata is missing, disagrees with its part, or shares a table companion. |
| `ACC0504` | warning | A navigation pane object's type code is absent, not a number, or unknown. |
| `ACC0505` | warning | A duplicate object of the same kind and name was assigned a suffixed node ID. |
| `ACC0506` | warning | A retained value may hold a connection or a credential. The message gives a fixed label or property ordinal, not input text. |
| `ACC0507` | warning | Whether a statement reads an external source was not decided. |
| `ACC0508` | warning | A shared picture name or relationship could not be resolved. |
| `ACC0509` | warning | The navigation pane part is absent, so the reader could not look for modules without parts. |
| `ACC0510` | warning | The navigation pane shape was not fully read, or diagnostic caps left findings for possible module rows unlisted. The message names each reason that applies. |
| `ACC0701` | refusal | A calculated field outside the supported subset or differing from the export. |
| `ACC0702` | refusal | A multi-valued field or an attachment field without a complete, supported and unambiguous SQL child table. The JSON names export failures, damaged parts and converter refusals. For count-only bundles, the full command names the field and the need to re-export on stderr, leaving version 1 JSON unchanged. |
| `ACC0703` | refusal | A field has no mapped column or canonical value form. |
| `ACC0704` | refusal | Rows were withheld because a table, row or value exceeded a limit or could not be read, or rows were not exported and no other reason explains it. |
| `ACC0705` | refusal | A field holds a non-finite value. |
| `ACC0706` | refusal | A field holds a time finer than a millisecond. |
| `ACC0707` | refusal | A table or field name cannot be used in the project: it is blank, longer than 128 UTF-16 units, contains a control character or `$(`, or collides when case and trailing spaces are ignored. A table name beginning with `#` is also refused; SQL treats it as temporary. |
| `ACC0708` | refusal | The primary key is invalid, contains a field without a bounded key size, or exceeds 900 declared bytes. |
| `ACC0709` | refusal | A null, text or number cannot be held by its target column. |
| `ACC0710` | error | The written rows could not be read or their hashes differ from the exporter's. No project is published. |
| `ACC0711` | refusal | Unsupported `kind` (a recorded action query also gets ACC0712: `actionNotRun`, unless the exporter recorded an earlier reason such as `externalSourceNotRun` or `engineNotSandboxed`), `action` for SQL with `INTO` that the engine lists as a select, or `descriptionAbsent` when the engine description could not be read. |
| `ACC0712` | refusal | No exported result: `noResult` if there is no relevant finding, or `parameters`, `actionNotRun`, `dataDefinition`, `passThrough`, `crosstab`, `columnType`, `unknownKind`, `externalSourceNotRun`, `engineNotSandboxed`, `failed`, `resultTooLarge`, `valueTooLarge`, or `rowTooLarge`. |
| `ACC0713` | refusal | `parameter`, `parameterMetadataUnknown`, or `controlReference`: the query might require a parameter or control value. |
| `ACC0714` | refusal | An external (`externalSource`), absent (`sourceAbsent`), ambiguous (`sourceAmbiguous`), or unusable (`sourceName`) source. Only a carried local table qualifies (`sourceNotLocalTable`, `sourceNotCarried`, `tablesNotPublished`). |
| `ACC0715` | refusal | Unsupported syntax: a table alias, or a column alias on a star or in a query without an `INNER JOIN` (`alias`), `join`, `filter`, `group`, `having`, `distinct`, `top`, `setOperation`, `statement`, `clause`, or `orderByUnsupported`. A join needs one equality between qualified fields from different sides (`joinPredicate`) and distinct tables (`joinSelf`). More than five tables or four levels of parentheses gives `joinLimit`; resource limits give `joinRows`, `joinMatches`, `joinSize`, or `joinShared`. A missing template part is `queryPartAbsent`. An active saved filter is `savedFilter`; an unreadable filter value block is active unless explicitly switched off. A statement of more than 4,096 tokens, a list of more than 255 items or exhaustion while parsing gets `limit`, including if the budget was already spent; exhaustion while binding fields or resolving sort keys gets `bindingLimit`. All statements are first parsed within one budget, which also covers the binding of two-table joins without an alias and the proof of one-table views. Other joins share a second budget for their second parse and binding. Checking and proving joins draw from neither. An unclosed token is `token`. |
| `ACC0716` | refusal | Unsupported `projection`, `expression`, field `type`, or a join key that is not a stored Long Integer (`joinKeyType`). A grouped outer join or table alias before any complete inner join, a grouped comma, a derived source, or redundant parentheses can give `expression`; the fifth nesting level gives `joinLimit`. A star over a non-inline (`starColumnNotCarried`) or calculated field (`starCalculatedField`) is refused. `starMixed` is a star mixed with another item on the single-table path, or any unqualified star in a join. |
| `ACC0717` | refusal | Unusable `identifier`, query `name` (including names starting with `#`), unresolved `field` (in a join, also an unqualified name that equals a column alias), unmatched `starQualifier`, or a mismatch with the exported `schema` or `starSchema` (also when a star field's name ends in a space). A join with mismatched columns or labels, duplicate names or more than 255 columns gets `joinSchema`. |
| `ACC0718` | error | `queryProof` marks an affected view and `withheldAfterQueryProof` its otherwise matched siblings. Whole-proof causes are `bundleChanged`, `queryProofLimit`, `queryProofOverflow`, and `queryProofUnreadable`. If the query proof fails, the command prints a fixed cause on stderr, withholds all query views, publishes the table project staged for the table proof without re-proving it, and exits nonzero. If join preflight cannot read a staged table, only that join gets `queryProofUnreadable`; other views can stay, and the command still exits nonzero. Without `--summary`, stderr still includes the count-only attachment re-export hints. |
| `ACC0719` | residue | Views are unordered. `orderBy` and `savedOrderBy` list the bound keys, their direction and exposure. A saved sort can qualify an exposed key by the query's own name. In a join a saved key can also use a column's alias. Unresolved settings, including an active unreadable sort block, report `savedOrderByUnresolved` without a guessed key. |
| `ACC0801` | info | The engine lists a hidden object absent from the package. |
| `ACC0803` | info | The engine supplies the field's type code. |
| `ACC0805` | info | The engine lists a relationship index absent from the package. |
| `ACC0806` | error | The two inventories differ in a way no other code names, for example a macro the engine lists and the package omits. |
| `ACC0811` | warning | The field has non-finite values. |
| `ACC0812` | info | The engine rounded dates to milliseconds. |
| `ACC0813` | warning | Rows not exported: the message gives the reason or says `no finding`. |
| `ACC0814` | info; warning when no finding explains the omission | Query not run or query result not exported: the message gives the reason or says `no finding`. |
| `ACC0815` | warning | The engine could not read the object or its rows. |
| `ACC0816` | info | The exporter predates the reader's known version. |
| `ACC0817` | error | An indexed attachment part is missing or damaged; the diagnostic identifies the field and reason. |

The first finding of each of `ACC0001`, `ACC0002`, `ACC0005`, `ACC0101`, `ACC0503`,
`ACC0509`, and `ACC0510` in each part is listed outside the caps, regardless of severity.
The other findings, including repeats of these codes in the same part, use the usual
caps: up to 100 individual findings per part and code and one aggregate for the rest.
The package lists up to 10,000 capped records, plus `ACC0004` if any findings could not
be represented. `diagnosticCounts` in the complete output and `diagnostics` in the
summary include unlisted findings in their totals by severity and code.
The `ACC0002` for exhausting the package retention or work
budget ends the read without a report, so it has no per-part finding to exempt.
Both inventory modes report `templateFormat` as an unsigned byte when valid; raw format text
is never reported.

Control `section` and `parent` references are zero-based indices into the same design's
`sections` and `controls`. Event `on` is a `section` or `control` index, or absent when the
design owns the event. Access names and property names longer than 1,024 Unicode scalars
leave the whole part unread, with one `ACC0005` at its file.

In the navigation pane, only the case-insensitive `MSys` prefix and the generated
`f_<32 hex digits>_` prefix identify system objects. A leading `~` does not suppress `ACC0501`.

### One generated datasheet from exported rows

`rayfin-migrate access datasheet <bundle> --table <id> --field <ordinal> --out <directory>`
writes `data-app-input.json` (existing version 2), `engine.json`, and `coverage.json` to an
absent or empty directory.
Use the table ID from `access data` and the one-based ordinal in the engine's full schema.
Run `rfm-assembler forms <data-app-input.json> --engine <engine.json> --out <app>`, then run
`npm run build:fixture` in the generated app. That build reads no Fabric.
Keep the command output, the generated app folder, and its fixture build private. `engine.json`
and the app's `packages/frontend/fixtures/records.json` hold exported rows, and the fixture build
contains them. The ordinary build has no data source and shows a missing-binding error, not an
empty table. Do not deploy this app.

The page shows one visible, carried base table's Long Integer primary key (including integer
AutoNumber) and one stored Short Text field (1–255), in ascending key order. It has no writes
or saved form layout. The page and database identities are generated; the columns carry their
individual source fields. The page uses fixed en-US settings. Null and empty remain distinct in the
fixture but both draw blank. Text is not markup. Display may clip text, collapse whitespace,
and omit or replace control characters or unpaired surrogates.
Coverage records the selection, not a whole-database migration. Failure writes no page.

| Code | Error |
|---|---|
| `ACC0620` | Table absent, hidden, of unknown visibility, non-local or not carried. |
| `ACC0621` | The key or selected projection is not admitted. |
| `ACC0622` | The table has more than 500 exported rows. |
| `ACC0623` | Row evidence is missing or does not match, or `access data` publishes no project. An empty table needs a recorded count of zero. |

Bundle integrity, inventory and SQL proof errors still apply.

### Forms: what is read

`rayfin-migrate access forms` combines a template's inventory with the engine's recorded
metadata. The assembler writes read-only form pages. Its fixture build uses the engine's
rows rather than a live connector. The independent Access reference is used only to check
that build, never to supply values to it.

The engine JSON passed to `access forms` and the input and reference JSON passed to
`access form-gates` are each limited to 8 MiB.
The form input includes the inventory diagnostics for the reached forms and source entities.

| What | From |
|---|---|
| Record sources, captions, sections, control kinds, bindings, links, rectangles and event handlers | Typed inventory |
| Default views, window flags, permissions, anchors, order, filters, and control display and interaction properties | Kept design text, interpreted with the applicable defaults |
| Fields, types, precision, required and AutoNumber flags, primary keys | Table inventory |
| Named macro arguments and conditions | The embedded macro's `_AXL` XML |
| Query inputs, columns, joins, predicates, grouping and order | Query design tree |
| Inline SQL list source text | Written RowSource in the inventory, kept for comparison and not emitted into the app |
| Shared picture bytes | The resource named by the template's shared-image relationships and name sidecars |
| Query and SQL list columns, rows, recorded aggregates, and regional settings | Engine record |
| Effective view and permissions, record-set updatability, shown text and runtime rectangles | Independent Access reference (checked against) |

Measured on 2026-12-19, Access reopened the invented forms' written view values `0`, `2` and
`5` as those values. The two designs that omitted the property reopened with `DefaultView = 1`.
At 96 dpi, all 1,256 corresponding edges agreed between opens and the written positions
agreed with runtime. The command button whose design omitted its height measured 360 twips.
G4b compares rendered edges with runtime twips divided by 15, at the recorded inside
size, with a tolerance of 1 CSS pixel. The opening size sets the frame without moving
controls; anchoring uses changes from that size. In a datasheet G4b checks the drawn
column order, hidden columns, written widths and written row height instead of
design rectangles.
Default widths and heights are counted separately rather than compared.
Without a written column order, the renderer uses the column's tab index where
available, including for columns that are not tab stops. A column with no written
index gets index zero. For equal tab indexes, the renderer puts the last declaration
first and keeps the others in source order.

On 2026-12-19, the recorder compared `.Text` after focus with the form's exported HTML cell.
Of 326 invented observations, both readers agreed in 129; only focus supplied text in 38, only
HTML in 11, and neither in 148. No change to the current record or its dirty state was observed.
The gate uses exported text for repeated details when available and pairs the displayed
values by independently observed record identity, not position. For a bound rich-text
box, the reference reads Access `PlainText(.Text)` after focus, including in repeated
details. The app shows the measured shapes as read-only plain text, without inserting
the source markup into the page. G2 compares that text exactly, including line breaks.
An unsupported rich-text value shows `Value unavailable` and fails G2 as
`unsupportedRichText`, rather than being counted as not judged. `richTextFormatting`
is a separate finding, counted once per bound rich-text control; preserving its
formatting is future parity work. An unpaired record or an ambiguous declared key
fails G2; ambiguity without a declared key remains not judged. A slot confirmed by
the reference is not judged as `valueSlot`; one found only in the app input is
`inputValueSlot`. List and unordered subform rows are checked as multisets, with
order differences reported separately. When the input states a form's order,
G4a checks the order of paired records and the rows of an ordered subform.
For a list cell read as text in the reference, empty text matches the app's null or
empty text. ASCII digits match a number with the same exact decimal. No other cross-type
pair matches in most list columns.
In a Currency column, decimal text can match the same exact number, allowing a minus
sign and fractional digits but no grouping, symbol or exponent. Text-to-text comparison
still requires the same text.
An inline SQL list must name its exact source entity and its text must match Access
apart from trailing whitespace and a final semicolon. A saved query that orders on
unprojected fields carries a read-only source-order column. The fixture fills it from
the recorded row positions. It is not a displayed column; live data must supply the
same column for ordered reads. An unbound option button
matches an empty ControlSource only when its option group's own binding matches.
Named list sources match by object kind and name, ignoring one pair of enclosing
brackets and ASCII case; value lists must reproduce the written list with either all
plain or all quoted values.
A probe without the form driver fails the form checks with `missingProbeDriver`;
an unexpected probe version is reported as `probeVersionMismatch`. The diagnostic
names the missing driver or the mismatched versions and asks for regeneration
with the current kit. It calls a probe older only when its observed version is
lower than the expected version.
An input form without a reference page fails G4b, and a gate with nothing compared
does not pass. Missing or unrecognized evidence is not a reason to skip a check.
Every recorded item needs text or a recognized reason, even if hidden or unbound.
The recorder uses Access captions for labels and buttons and records empty text for
items with no text of their own. A missing text read may be `sourceReaderLimit` for Access
error 2110 (cannot move focus) or 2427 (expression has no value). Error 2185 allows this
reason only when the reference records zero rows and the control's expression (`=`) matches
the input. This does not establish what an empty aggregate displays.
Other text-read errors fail, and the gate never classifies localized error messages.

Bound controls do not save input, and the tool does not run finishing slots.
Split forms and appearance beyond the measured layout are not covered. An embedded
or linked picture is not carried: an Image control keeps a named place (`ACC0601`).
The warning is the same for both kinds; `access inventory` shows `PictureType`.
An unshared picture on a button, or an Image control with no picture at all, still
refuses the form. A link set on a label, a button or an image is not carried, and
no diagnostic names it.
Live reading needs explicit entity and field bindings; the assembler leaves the binding
table empty. The reader reaches `skip` by reading ordered cursor pages, so this work
grows linearly with the number of skipped records. A live source without a key or an
explicitly bound non-null count field shows the position without claiming a total.

### Forms diagnostics

These are the codes reported when the tool builds the second assembly input
(`rfm_ir::data_app`, [above](#what-the-app-is-generated-from)) from the inventory. As with the
inventory's codes, a message names objects and never holds a value.

| Code | Severity | Meaning |
|---|---|---|
| `ACC0601` | warning | A control's kind, or the unshared picture of an Image control, is not carried; it is a residue item, and the form keeps a named place (a slot) for the finishing step to fill |
| `ACC0602` | warning | An expression could not be checked because the form's source was unread, is outside the admitted subset (literals, field and control references, `&`, `+`, `-`, `*`, `/`, `=`, `<>`, `<`, `<=`, `>`, `>=`, `IIf`, `Nz`, `Sum` and `Count`), or does arithmetic on exact numbers that is not admitted; its value comes from a slot |
| `ACC0603` | warning | A macro is off the closed list; it goes to the finishing step |
| `ACC0604` | warning | A form allows writes on a source the tool reads only (a view, a grouped or `DISTINCT` select, or a select that does not return one table's key); drawn read only |
| `ACC0605` | info | A subform is not linked by fields; the message gives the reason |
| `ACC0606` | info | Access's default was used for an absent or unsupported property value |
| `ACC0607` | warning | A colour has no usable stored colour or theme index |
| `ACC0608` | error | A record source or row source has parameters, a connection, a subquery, an external or unproved input or name, syntax the reader does not read, a saved-query chain deeper than 32 or circular, a call to a domain function, `Eval` or the database's VBA, or a form reference that cannot become a page filter |
| `ACC0609` | warning | A plain ControlSource does not name a field in its record source |
| `ACC0610` | warning | An engine metadata entry was skipped |
| `ACC0611` | warning | A named source of the form was not read, so its fields are not known |
| `ACC0612` | error | The forms source record is not a complete version 2 record or was written for a different package; the message names both files |

The form reader does not establish locality through a subquery in a saved query design.
A subquery in a field, criterion, join, `HAVING`, `ORDER BY` or `GROUP BY` is refused
with `ACC0608`. So is a design input that is a linked table or names another database,
whether by an `IN` clause or a connection.

References starting with `Forms`, `Screen`, `Reports` or `TempVars`, bare or bracketed
and followed by `!`, `.` or `(`, must become a page filter or are refused with
`ACC0608`. Prefix matching ignores case and spaces between tokens. `Forms!F!C`,
`[Forms]![F]![C]`, `Forms!F.C` and `Forms.F.C` can make the same filter. An
unmapped reference such as `Forms("F")!C`, `Screen.ActiveControl`,
`[Screen].ActiveForm!C`, `Reports!R!C` or `TempVars!X` is refused.

A name in an admitted query design or row source must resolve to a field of one proven
input, or to a mapped page filter. An unqualified field must be unique among the inputs.
`T.F` and `T!F` (including bracketed names) both require a declared local input `T`
and its field `F`. If a proved child query has no recorded columns, its unique aliases,
direct field projections and unambiguous wildcards can prove names, not results.
Recorded columns take precedence; this does not change whether a view was read.
An unresolved name, including an alias that exists only in the same design, refuses with
`ACC0608` and names the unresolved token, clause and query without including the SQL.
When no name can be identified, the reason is unsupported expression syntax.
Literals, the operators `And`, `Or`, `Not`, `Is`, `Like`, `Between` and `In`, symbol
operators, call names (including `Name$(`) and wildcards do not require field resolution;
function arguments do. Other word operators, such as `Mod`, are read as names.
For SQL text the reader proves names only in a flat `SELECT` with named local inputs;
a nested `SELECT` or a `UNION` in SQL text refuses as unsupported expression syntax,
or earlier for declared parameters (`PARAMETERS`), a form reference, or an input
that is not local.

Domain functions and `Eval` refuse by name with `ACC0608` in saved queries and inline
record or row source SQL. The domain functions read a table and criteria given as text; `Eval`
evaluates text as an expression. The reader does not interpret those arguments
or treat ordinary string literals as runtime references.

The reader refuses calls in saved queries and inline record or row source SQL to a
`Function` (including `Declare Function`) or `Property Get` declared in the database's
saved VBA modules, with `ACC0608`.
For each refused call, `ACC0608` names the saved query or inline row source and,
when known, the clause. When a saved query has both a design and engine SQL, the
reader checks the design expressions first so a refusal keeps the design's clause.
Names match without regard to case, and even pure VBA functions are refused.
A call to any other name, built-in or not, is not refused by this rule. In a saved
query the call is dropped from the app's input. A saved query's rows are those Access
returned when the database was exported, including the value then of functions such
as `Date()`, `Now()` or `CurrentUser()` (the query translation planned above blocks
`CurrentUser` by name; a form shows the recorded rows).
Saved views omit the expression in
[`forms/entities.rs:491–501`](../../crates/access/src/forms/entities.rs#L491-L501),
and only mapped form references become page filters in
[`forms/navigation.rs:504–528`](../../crates/access/src/forms/navigation.rs#L504-L528).
An inline row source keeps the whole `SELECT` text, including any call not refused.
If a module is not read, `rayfin-migrate access inventory` reports that its function
names are missing from the VBA check and that calls to them may be admitted.
That includes a module named in the navigation pane without a corresponding part,
even when its name starts with `MSys`. An unknown or absent pane type on a row with
no matching module part warns that the reader could not tell whether the row names a module.
If the pane part is absent (`ACC0509`), unreadable (`ACC0001`), oversized (`ACC0002`),
or refused for an overlong name (`ACC0005`), the reader reports that it could not look
for modules without parts. A present pane also gets one `ACC0510` for the reasons
below. It reads no-namespace `MSysNavPaneObjectIDs` children
of the first no-namespace `dataroot` child of a no-namespace `root`. It skips the
no-namespace `MSysNavPaneGroupCategories` and `MSysNavPaneGroupToObjects` tables
without warning. Shape reasons are a missing `root/dataroot`, more than one
`dataroot`, and unrecognized children under the first `dataroot`, including
namespaced elements and wrappers. Other elements under `root`, such as a row
directly under `root`, are not read and give no warning of their own.
The warning also counts findings that either diagnostic cap left unlisted for
`ACC0501` module rows and `ACC0504` rows without a matching module part. Without a
shape reason, it says only how many rows did not get individual findings and that
calls to those modules' functions may be admitted.
`access forms` repeats each of these notices the inventory lists in the app
input regardless of which form it builds.

Identical saved-query dependencies share one successful locality proof per forms
build. A reused proof still counts its full query depth toward the 32-query limit.
Cycles refuse, and a form's mapped filter does not become a standalone query proof.

When merged engine SQL repeats the same mapped `Where` equality, that reference is
already handled by the page filter. A different criterion or a runtime reference
elsewhere in the SQL still refuses with `ACC0608`.

### Inventory bounds

The reader checks the package's file length before hashing or opening the ZIP. The default
is 384 MiB, 21.2 times the largest measured template (19,016,218 bytes).
The raw directory preflight runs before the digest. It requires an uncommented ZIP32 end
record in the last 22 bytes: both disk fields are zero, the disk and total counts agree,
and no count, size or offset uses a ZIP64 sentinel. The count must be positive and at most
`max_entries`, with a ZIP32 ceiling of 65,534. The offset plus size must land at the end
record; a central header must start at that offset. The default `max_directory_bytes` is
2.5 MiB, about 61 times the largest of 33 measured directories (43,062 bytes) and room for
56,987 minimal records by size. The measured maxima were 417 records and 132 bytes per
record; no package had a comment, extra field or data descriptor.

The preflight reads the directory once, in order, and charges every byte. The 4,462-byte limit
on each record includes the 46 fixed bytes and the name, extra field and comment together.
The walk must cover exactly the stated directory in exactly the stated count. This layout
and `ArchiveOffset::Known(0)` make `zip` 9.9.0 decode exactly the end record and directory
the preflight checked. The decoded count must match.

Before the library validates local headers, the reader takes only the fixed header for
each entry and sorts the ranges from header start through compressed data. A range
cannot overlap another range or extend into the directory. A gap anywhere before the
directory must be shorter than the 30-byte fixed local header, which leaves room for a
data descriptor of up to 24 bytes. This prevents repeated reads of overlapping local
extra fields, and the library's handling of a gap that could hold a local header is not
reached. Each header's length plus an 8,192-byte refill is charged in the same units as the
digest. In the 33 measured packages the local ranges covered the whole area without gaps
or overlaps; the largest variable header portion was 86 bytes, all name.

A package rewritten by another tool in a different ZIP layout may be refused. A trailing
comment gives `the archive has no final ZIP end record`; a final record declaring a
comment gives `the ZIP end record declares an archive comment`. ZIP64 sentinels give
`ZIP64 template packages are not supported`; spanned archives give
`the ZIP end record does not describe one disk`; a non-abutting directory gives
`the central directory does not end at the ZIP end record`.

The preflight charges the byte budget 16 times the directory size for what the library keeps
while the archive is open, a bound derived from its retained types, counting the allocator's
block for every allocation: the worst record the limits admit keeps 15.88 bytes per directory
byte, a margin of 0.8 percent; a debug heap can exceed it. In release checks, ordinary archives
peaked below 3.81 bytes of private memory above baseline per directory byte. At the default
directory cap, the charge is 40 MiB, leaving at least half of the default byte budget for the
inventory.

The reader reads at most 64 MiB uncompressed per rows part and 32 MiB per other part. Before
parsing XML, it checks for at most 2,000,000 raw `<` and 2,000,000 raw `=` bytes per part,
256 attribute assignments per tag, 64 raw `xmlns` occurrences and 4,000,000 line feeds per
part. Namespace URIs are limited to 256 UTF-8 bytes as spelled (75 measured), bounding the
parser's expanded-name comparisons when it checks for duplicate attributes. The raw namespace
check allows up to 64 whitespace bytes on each side of `=`.
Element and attribute names, including any prefix and colon, share the 1,024-scalar
name limit. The parser also limits each part to 2,000,000 nodes. An over-limit rows part leaves the
row count unknown. A package that exceeds 2 GiB of actual decompressed content is refused;
unopened resources do not count against that budget.

Each XML part that passes the guard is charged before parsing, even if the parser will refuse it.
For `L` raw `<` and `E` raw `=` bytes, `P` unordered attribute pairs summed over tags, longest
namespace URI and qualified attribute name lengths `U` and `N` in bytes, `D` occurrences of
`xmlns`, and `B` decoded UTF-8 part bytes, the step estimate is
`(L + E) + ceil(P * (64 + U + N) / 64) + D * (L + E) + ceil(D * B / 64)`.
It charges the linear work, the duplicate-attribute comparisons (R2), and the namespace lookups,
including the prefix bytes compared (R4). On the measured public sample this adds 2,932,007
steps across 272 XML parts, at most 120,983 for any one part.

In a release-build calibration, these variants of one wide XML part had comparable
attribute counts. The times are measured for the whole run; the steps are computed
using the current parser charge.

| Shape | Steps charged | Whole run | ns per step |
|---|---:|---:|---:|
| No namespace | 272,927,846 | 1.54–1.81 s | 5.6–6.6 |
| One 1-byte URI, prefixed attributes | 291,202,804 | 3.30–3.90 s | 11.3–13.4 |
| One 256-byte URI | 1,307,153,408 | 4.71–5.85 s | 3.6–4.5 |
| Two 256-byte URIs | 1,309,491,906 | 4.09–4.59 s | 3.1–3.5 |

At the default 586 million steps, both long-URI cases are refused before parsing; the
highest measured time per step, for the short URI, gives about 7.85 s at that limit in that
calibration, including non-parser work, and is not a general time bound.
Narrower tags with a long URI took 0.9 s at a comparable total attribute count.

Block-text parsing admits at most 200,000 properties and blocks per part. Continuations and
lines of binary data are not separate entries. `CodeBehindForm` ends the layout of forms and
reports only; the remaining lines are counted as code, not parsed. In other block-text parts
the marker is unhandled and parsing continues.

The package has a separate budget for what the reader keeps and how much work it does.
After the directory charge, the byte counter charges the UTF-8 length plus 32 bytes per
retained string, and 64 bytes per list entry or map entry. This includes coverage, diagnostics,
and working records held across parts. The step counter charges file-derived item visits and each
64 bytes of per-item string work, rounded up. Retaining text adds one step plus that length
charge. The default of 80 MiB of charged bytes is at least twenty times the measured sample's
byte charge. The default of 586 million steps is at least a hundred times the measured sample's
steps. The synthetic fixtures used 0.39 to 0.83 steps per byte of decompressed archive content
and 2.28 to 2.89 steps per byte of the package file. At those densities the step limit is reached
at about 680 to 1,420 MiB of decompressed content, or about 193 to 245 MiB of package, before both
the 2 GiB decompression limit and the 384 MiB file limit.
The command uses the defaults; library callers can set
both limits and may need to raise `max_steps` for larger packages. Spending either refuses
the whole package with `ACC0002` and no JSON inventory; the error names only the counter and
its configured limit. The per-part input limits and the package's decompression limit remain
separate.

A rows or data macro part has one owner. The first table to name it in part-path order
gets its rows or macro; each later claimant gets `ACC0503` on its own table part.
Relationship checks index each table's field names once. On a form or report, each
event name is read once per owner, and later copies are unhandled.

#### Dependency audit

The bounds below apply to the versions locked by this reader. Before changing either
version, re-review every row of both tables against the new dependency source. Recheck the
ZIP directory retention bound if `indexmap` 2.14.2 or `hashbrown` 0.17.2 changes.

**`roxmltree` 0.21.2**

| ID | Place | What it multiplies | Bound | Closed by |
|---|---|---|---|---|
| R1 | Tree reservation, growth and shrink (`parse.rs`) | Raw markup counts times node and attribute record sizes; resizing adds transient copies | 2 million each of raw `<`, raw `=` and parsed nodes; one part's tree at a time | within threshold |
| R2 | Expanded-name duplicate check (`parse.rs`, `lib.rs`) | Attribute pairs in each tag times the compared URI and name lengths | Attribute, URI and name limits; pair estimate charged before parsing | the pair estimate charged before parsing |
| R3 | Namespace inheritance (`parse.rs`, `lib.rs`) | Elements declaring namespaces times inherited bindings copied or checked | 64 explicit namespace markers per part | bounded by the guard |
| R4 | Namespace prefix lookup (`parse.rs`) | Elements and prefixed attributes times bindings searched and prefix comparisons | Namespace and name limits; the prefix bytes compared are charged before parsing | the pair and prefix charges before parsing |
| R5 | Namespace insertion (`lib.rs`) | Namespace insertions times bindings shifted | 64 explicit namespace markers per part | bounded by the guard |
| R6 | Text joining (`parse.rs`, `after_text`) | Transient copies of text, CDATA and decoded references | Linear in the part's text | linear |
| R7 | Attribute value normalization (`parse.rs`) | Buffer work per attribute value byte | Linear in the part's input | linear |
| R8 | Text token buffering (`parse.rs`, `TextBuffer`) | Buffer work per text byte | Linear in the part's input | linear |
| R9 | Reference parsing (`tokenizer.rs`) | Reference work per input item | DTDs are refused; only predefined and character references are processed, without recursive expansion | linear |
| R10 | Error positioning (`tokenizer.rs`, `text_pos_at`) | A position scan over the input of a failed parse | One scan per failed part, within per-part and package input caps | linear |
| R11 | Pending subtrees (`parse.rs`, `awaiting_subtree`) | Subtree bookkeeping by node count | Amortized linear, within the node limit | linear |

**Read and found linear:** comments, processing instructions, CDATA, text, token and declaration scans, closing tags, root checks, marker counts and used node accessors.

**Not read:** formatting, the unreachable DTD and entity declaration paths, and APIs the reader does not call.

**`zip` 9.9.0**

| ID | Phase | Closed by |
|---|---|---|
| Z1 to Z6 | The library's search and recovery paths for an archive that is not in the plain form | Not reached: the preflight refuses any other layout |
| Z9 | The library's handling of gaps between local records | Not reached: the reader's own pass refuses any gap that could hold a fixed local header |

| ID | Place | What it multiplies | Bound | Closed by |
|---|---|---|---|---|
| Z7 | Central header and extra-field decoding (`zip_archive.rs`, `read/mod.rs`, `extra_field.rs`) | Records and variable fields times retained header metadata | Directory byte, record size and entry count caps and a byte-budget charge before decoding | the preflight and the byte-budget charge |
| Z8 | Local record validation (`zip_archive.rs`, `types.rs`) | Reads, decoding and allocation for each local name and extra field | Disjoint ranges fit before the directory; the reader charges the header work before library validation | the local-range check |

**Read and found linear:** field reads, name and extra-field decoding, range traversal after sorting, indexed entry positioning and the capped stored/deflate read path.

**Not read:** writing, streaming and extraction, encryption and disabled codecs, compression-library internals, and time types.

### Sources and coverage

The inventory does not alter retained free text. Linked tables, queries, forms and reports
have an `externalSource` state:

- `external`: a linked table, a query with nonempty `Connect`, or an object with a statement
  that names an external source. Certain evidence takes precedence over any doubt.
- `local`: the object was read, and none of its statements is external or undecided.
- `undecided`: there is not enough information to decide. This includes queries that need
  SQL from the engine and forms or reports without a recognised design root.

The reader checks query SQL and form and report record sources. Measured with Access 2026-12-19:
Access takes the control's type from `RowSourceTypeInt`, treats a control without it as
`Table/Query`, and opens a `Field List` source to get its fields. These measurements were made
on list boxes and combo boxes. The reader skips a row source only if all integer copies are
exactly `1` and all text copies are `Value List`, with at least one of each. With no integer or
agreeing copies of `0` or `10`, it checks the statement if the type text is absent or each copy
is `Table/Query`, `Field List` or `Value List`. It compares type text without regard to ASCII
case, but does not trim parsed values. Other combinations, including callback types and
disagreeing integers, leave the object undecided unless there is other evidence of an external
source. Measured with Access 2026-12-19 on the other kinds: Access refuses to import a modern
chart with a `RowSourceType` line, and opens a modern chart's statement with the number absent
or `1`. A chart of the older kind opened no other database in any combination, a table or
query included, so nothing was learned about it. Access refuses to import any of the four kinds
with a quoted `RowSourceTypeInt`. So the reader reads a list only on list boxes and combo boxes.
It checks a modern chart's statement with the number absent, `0`, `1` or `10`, and makes a
modern chart with type text undecided. It makes any other control with the number `1`
undecided, as it does any control whose number is quoted.

A qualified name in a table position is external, as is `INTO (archive) T`.
The reader tracks table clauses across up to 64 levels of parentheses and leaves a deeper
statement undecided. It still recognises `IN` before a literal or quoted identifier and
connections or paths in qualified identifiers quoted with brackets or backticks. A path starts with a
drive and separator or a UNC prefix, or has a separator and an extension of two to five
ASCII letters. The statement check does not inspect string literals. An unclosed token or
ambiguous source gives `ACC0507` unless the same statement names a certain external source.

In 13 Access trials, qualified table names in `FROM`, joins, table lists, parenthesised
tables, `SELECT ... INTO`, `INSERT INTO`, `UPDATE` and `DELETE ... FROM` referred to
database files in the current or Access default folder. This held for bare and bracketed
qualifiers, with or without extensions, even if the qualifier was also a local table
name. Access appended `.mdb` when there was no extension. It saved qualifiers in
brackets, dropped parentheses around a single table, and saved `INTO archive.T` as
`INTO (archive) T`. A form's record source and a row source kept the SQL as typed. A
qualified column name in the select list or `WHERE` remained local. This is why table
qualification alone is evidence of an external source.

In seven further trials, creating, altering or dropping a table and creating or dropping
an index changed the qualifier's file. A qualified `REFERENCES` target was a syntax
error. A qualified `TABLE` operand in a union was saved but did not run. The reader
treats a name after statement or union `TABLE`, and after `INDEX ... ON`, as a table
position, but not a name after `REFERENCES`. Access rejects a word between `CREATE` and
`TABLE` (measured in ANSI-89 and ANSI-92 on 2026-12-19).

Every canonical copy of `SQL`, `RecordSource` and a `RowSource` read as a statement is checked;
the last copy supplies the typed statement. Earlier design copies are kept as generic
properties, while earlier query SQL copies are unhandled. Any canonical nonempty
`Connect` counts as evidence, even if a later copy is empty.
An unchecked `RecordSource` or `RowSource` in a form or report, or a `SQL` or `Connect`
outside a query's root, makes the object at least `undecided`. This does not check
the statement or change how its text is kept.

The reader reports `ACC0507` at the object once per cause, even if it sees that
cause on several controls. Certain external evidence still takes precedence.
For an `Unknown` row source, only the first applicable reason is named: a quoted
integer, an invalid or conflicting integer, then disallowed type text or list.
SQL required from the engine is reported as `ACC0302`, not as another `ACC0507`;
independent causes on that query still receive `ACC0507`.

| Cause | `ACC0507` message |
| --- | --- |
| Noncanonical `SQL` | The SQL property has noncanonical letter case. |
| Noncanonical `Connect` | The Connect property has noncanonical letter case. |
| Noncanonical `RecordSource` | The RecordSource property has noncanonical letter case. |
| Noncanonical `RowSource` | The RowSource property has noncanonical letter case. |
| Noncanonical `RowSourceType` | The RowSourceType property has noncanonical letter case. |
| Noncanonical `RowSourceTypeInt` | The RowSourceTypeInt property has noncanonical letter case. |
| Missing design root | No recognised design root was found. |
| Quoted type integer | The RowSourceTypeInt property was written in quotes. |
| Invalid or conflicting type integer | The RowSourceTypeInt values are invalid or disagree. |
| Disallowed type text or list | The row source type text or list does not establish how to read the row source. |
| Ambiguous SQL statement | Whether this statement reads an external source was not decided (SQL). |
| Ambiguous record source statement | Whether this statement reads an external source was not decided (record source). |
| Ambiguous row source statement | Whether this statement reads an external source was not decided (row source). |
| Unchecked statement | A statement in a block the reader does not read was not checked. |

Both `external` and `undecided` block automatic migration. Their counts are available in
either mode as `counts.readsExternalSource` and `counts.externalSourceUndecided`. Objects
refused with `ACC0001`, `ACC0002` or `ACC0005`, objects missing with `ACC0501`, and
object bodies without matching metadata, data macros no table claims, and data macros a
table claims whose root is not a data macro list (`ACC0503`) also block migration.
Their own list records `read: false`, `refusedBy`, `position`, and a metadata `name` if
it is available within the name limit. Within each kind, the position
is zero-based in sorted package part order, then in navigation XML order for missing
objects. When an object's metadata is refused, missing or of another kind, its name is
not known, so the navigation pane can list it again as missing and `notRead` then counts
it twice. Read entries come first, sorted by name as before; unread entries follow in
position order. The ordinary per-kind counts still count only read entries. The lists
include object bodies that were refused or lack matching metadata, data macros that were
refused, have no owner or have another root, and metadata that prevents reading an object.
Other refusals, including those of packaging, unowned metadata, relationships, rows and
navigation parts, keep only their diagnostics.

`ACC0506` is advisory only. It recognises assignments to `pwd`, `password`, `database password`
or `jet oledb:database password`. In a run of two or more semicolon-separated assignments,
it also recognises `uid`, `user id`, `userid`, `user name`, `username`, `dsn`, `driver`,
`server`, `data source`, `provider`, `dbq` and `initial catalog`. It recognises a leading `ODBC;`
and URLs with user and password. **It can miss credentials:** it does not detect
positional credentials in calls such as `OPENROWSET`, anything built by concatenation, or
anything inside code. A value with no advisory is not safe to share.

Block-text coverage distinguishes interpreted values, uninterpreted values retained in the
inventory (`generic`, a subset of `consumed`), properties ignored by a named rule, and
unhandled properties. `[Event Procedure]` and `[Embedded Macro]` count as handlers only on
properties named `On…`, `Before…` or `After…`, with an uppercase letter after the prefix. A
value block ending in `EmMacro` is read as an embedded macro only for such a property;
otherwise the block is unhandled. An embedded macro keeps its legacy action names and reads
named arguments and simple enclosing `If` conditions from its `_AXL` comments. Positional
arguments do not supply steps. If the XML is malformed, or has alternate or nested branches,
the handler keeps no steps and reports `ACC0104`. Quoted property names can include spaces and
punctuation and use the same escapes as quoted values; bare property names are still words.
Access wrote only canonical property spelling in 40 parts measured on 2026-12-19. A noncanonical case of a
property the reader interprets is unhandled. A case variant of `SQL`, `Connect`, `RecordSource`,
`RowSource`, `RowSourceType` or `RowSourceTypeInt` makes the object at least `undecided`.
Every ASCII case of a query's `Connect` is redacted. Tables, fields, forms, reports, sections,
controls, control defaults and report group levels keep uninterpreted properties as ordered
name/text pairs, including duplicates.
XML properties named `GUID` are still ignored. The form or report owns its preamble. Saved
select designs keep their options, inputs, columns, joins, filter, groups and sort terms.
The design is omitted when a named block is unknown or does not match its record shape. The
design does not supply SQL; the query's SQL still comes from the engine. Unknown blocks and
those belonging to omitted objects are unhandled, not consumed.
Data macros without inventoried table owners and extra table declarations in one schema part
are also reported rather than counted as read.

Shared pictures are read through the template's `shared-image` relationships. Each relationship's
`<id>-name.txt` sidecar supplies the name; matching is case-insensitive without locale rules or
normalization. A missing sidecar or target, or a duplicate name, is refused. The inventory
keeps the part, its size and SHA-256, and its bytes as base64. The media type comes from the
binary signature, not the path extension. Other resource parts are not opened.

In the complete output, `coverage.text.ignored` counts scalar properties, and its
`occurrences` add up to `properties.ignored`. `ignoredBinary` counts binary or empty value
blocks instead; its sum plus `readBinaryBlocks` and `unhandledBinaryBlocks` equals
`binaryBlocks`. `PrtMip`, `PrtDevMode` and `PrtDevModeW` are unhandled because they carry
page layout. `PrtDevNames` and `PrtDevNamesW` are ignored because they carry device names.

Full output lists unhandled text in `coverage.text.unhandled`; `--summary` keeps only the
totals. Each path is an array starting with the part kind, then typed block keywords,
`(unnamed)`, a property name followed by `=` for a value block, or `(top)` for the part
itself. Rows count unhandled blocks, unhandled properties directly at that path, and the
subset of those properties in read blocks. Labels are limited to 64 Unicode scalars,
ending in `…` when cut (after `=` for value blocks).
Typed block keywords and syntax-error path segments have the same limit. A syntax-error
path keeps the outer eight block segments, followed by `/…` if it goes deeper.
Gaps beyond eight block labels count at the eighth ancestor, marked `pathTruncated`. If more
than 200 paths remain, the first 199 in sorted order are followed by one `overflow` row
with the remaining counts. `ACC0104` still reports the two totals once per affected part.

### What a contribution must show

The bar is evidence, not how the code was written
([CONTRIBUTING.md](../../CONTRIBUTING.md)). For every slice:

1. **Nothing dropped.** The coverage report over the sample: every object and property read,
   ignored with a recorded reason, or a diagnostic.
2. **An independent reference.** The numbers come from the engine, taken by the exporter, never
   written by hand and never computed by the tool's own translation.
3. **A gate that can fail.** The same run with one thing deliberately changed fails, by name.
4. **Determinism.** Two runs on the same bundle give byte-identical output.
5. **The Tableau source unchanged.** Its tests pass, and its census and value gate give the same
   counts.
6. **Nothing private in the repository.** Fixtures are synthetic bundles. The sample, its bundle
   and anything taken from them stay outside; a pull request carries counts and names of
   diagnostics only.

A pull request says which gates it did not run.

## Known limits

- **Saving a package is not an offline boundary.** Access may reach linked sources while
  saving the template or reading hidden flags (ODBC not measured). With `-AllowAutoExec`,
  the `AutoExec` actions that need no trust run although code is disabled; on the first
  sample, before startup properties were removed, two forms opened and no code ran. Before
  Access opens the copy, `export.log` says what will run. The exporter closes open objects
  without saving. A dialog at start does not leave the export waiting: it ends at the time
  limit with exit 1 and logs "Access did not finish; a startup dialog is the likely cause."
- **One large table can stop the whole export.** Access writes every local table's rows into the
  package it saves, whatever `-MaxRowsPerTable` says. If one table's rows pass 2,000,000 XML
  nodes there, the exporter refuses, and there is no complete bundle to use, not even an
  inventory. Rows it had already read stay in the output folder: they are private, and the next
  run needs an empty folder. In the tables measured, each row and each filled cell cost four
  nodes, so 100,000 rows with four filled columns are just over. The console says
  `Refused at package cleaning: A saved package XML part exceeds its structural limit.`
  It does not name the table. A rows part over 64 MiB is refused too, with
  `Refused at package cleaning: The saved package exceeds its expanded byte limit.`
  What works is a private copy with fewer rows in that table; the export then describes the
  copy, not the database. For inspection, `-EngineOnly` writes `engine-oracle.json` and the rows it
  reads, but no complete bundle.
- **The data gate proves the target against the exporter's reading, not against the database
  itself.** A value the exporter lost on the way is wrong on both sides and passes. What
  guards that reading: an empty hand-over is a failed read and never a null; each field's
  count of nulls is checked against the engine's own. Only this repository's tests compare the
  engine's rows with the rows Access wrote into the package; an export you run does not. The
  package is a second witness that shares none of the code. Measured: it showed a cell the
  first had lost.
- `access data` writes and checks a project offline; it does not deploy it or prove the live
  database. It cannot carry a table that would lose a row value, and it does not recreate
  relationships, secondary indexes, defaults, validation rules or linked tables.
  The offline check does not compare key values under the target's collation; two keys that
  collation treats as equal make the load fail.
- The complete output of the inventory command prints each query's SQL whole, and SQL can hold
  a literal. Its summary prints counts and codes only.
- A page shows a 64-bit integer above 2^53 and a decimal of more than fifteen significant
  digits rounded, although the database and the connector's response hold every digit
  ([Where the data goes](#where-the-data-goes)).

## Open questions

1. Answered by measurement ([above](#where-the-data-goes)): the response is exact and the app's
   reading of it rounds a 64-bit integer above 2^53 and a decimal of more than fifteen
   significant digits. Decided: the component library reads the response's text and keeps such
   a value as an exact number. Still open: writing such a value exactly, and what a page does
   when one value fails a read.
2. Answered by measurement: a view is read as an entity with no key.
3. As whom does the app read and write, and who may read and write what? Access has no
   row-level permissions; the target has them. The connector's default is the app's owner for
   every call. The default has to be stated and safe: a row is read by its owner only, unless
   the person migrating says otherwise.
4. Partly answered ([above](#the-tools-output-for-the-data)): a small database's rows load
   through a post-deployment script, and the data gate reads the target through a GraphQL item
   of its own, with the HTTP client the tool has. Still open: the size and the time such a
   script allows (measured only for 34 rows and 87 KB), the largest page the gate can read
   (50,000 rows in one call was measured), and what loads a large table. The tool has no SQL
   client, and the workspace takes no async runtime without a design discussion, so a client
   library that needs one is not the default answer.
5. What does a query with parameters become: a function that takes them, or a view that the
   page filters? The connector's documentation states filters and does not mention functions.
6. What exactly does the second assembly input hold
   ([above](#what-the-app-is-generated-from))? To be settled on the first page that is proven:
   which controls, which properties of each, how a subform refers to its parent, and how an
   action is named. Decided: a separate input, `rfm_ir::data_app::DataAppInput`, with its own
   version, holding forms first and reports from slice D.
7. The reference for a form and a report is Access itself
   ([above](#the-oracle)), checked on one synthetic form and one synthetic report. Still open:
   the text a format produces, a control's state where code changes it, a form that runs code
   when it opens, and reading positions from a report's PDF.
8. How do dates behave at the edges: a date before 1753, the zero date of 30 December 1899, a
   Date/Time Extended value?
9. Linked tables and split databases: does the exporter follow a link to another Access file?
   What of links to servers and to lists the exporter cannot reach?
10. Which versions are read: `.accdb` only, or `.mdb` too?
11. Is there a public set of Access databases large enough, and lawful to use, for a census?
12. What does the speed gate mean for this source?
13. What does "wholly migrated" mean for a database: every table, every select query, every
    report and form, with the residue named? (For Tableau it is defined once, in
    `rfm_ir::reach`.)
14. Action queries and data-definition queries: residue for good, or a later slice?
15. Is a semantic model later put over the same database, for analysis? Not part of this path.
16. Does a report also become a paginated report, for print
    ([above](#a-report-for-print))?
17. What does the exporter do with a database Access refuses to save as a template (a query
    whose name holds `&`, `<` or `>`)? It can report the database by name and stop, or assemble
    the same parts itself from Access's two other documented ways of writing an object as text
    and a table as XML. The second is to be tried before it is promised.

## Out of scope at first

- Converting macros and VBA in the tool's own pass. They are inventoried and classified, and
  their translation belongs to the finishing step, checked against Access. Navigation read
  from a closed list of macro actions is not conversion ([above](#code-and-macros)).
- Reading the database file without the engine.
- Databases protected by a password or by user-level security, and compiled databases. Each is
  a finding, reported by name.
- Replication, data access pages, projects that front a SQL Server database (`.adp`), and web
  databases.
- Charts, pivot views and ActiveX controls on forms and reports.
- Printing, unless a report also becomes a paginated report ([above](#a-report-for-print)).
