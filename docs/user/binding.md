# Binding a workbook to lakehouse tables

By default the tool copies each extract inside the workbook into the lakehouse (staging) and builds
the app on that copy. A **binding** tells it instead which lakehouse tables hold the data a data
source of the workbook reads, so that the app serves the rows those tables hold, not a copy of an
extract taken when the workbook was saved.

A binding is a JSON file you write and pass to `migrate data --binding <file>`:

```json
{
  "schemaVersion": 1,
  "bindingId": "orders_bind",
  "dataSources": [
    {
      "dataSource": "<the data source's name in the workbook>",
      "tables": [
        {
          "source": "[Orders$]",
          "deltaTable": "orders",
          "columns": { "Row ID": "row_id", "Order Date": "order_date" }
        }
      ]
    }
  ]
}
```

- `bindingId` is the staging id of the run (lower-case letters, digits and `_`). It must not be
  the id of a staged copy: one id is one kind of copy.
- `dataSource` is the data source's `name` attribute in the workbook (not its caption).
- `source` is the table the data source's connection reads, as the workbook's relation writes it:
  `[table]` or `[schema].[table]`.
- `deltaTable` is the lakehouse table that holds that table's rows: `table`, or `schema.table` in
  a lakehouse with schemas (see below). Each part is letters, digits and `_`, not starting with a
  digit.
- `columns` maps a column the connection reads (its remote name in the workbook's metadata
  records) to the lakehouse column that holds it. A column left out is read from the lakehouse
  column of exactly its name.

## Lakehouses with schemas

A lakehouse created with schemas enabled keeps each table at `Tables/<schema>/<table>`. The tool
reads the lakehouse's properties before it binds, and:

- in a lakehouse **with schemas**, `schema.table` is that table, and a name without a schema is
  in the lakehouse's default schema (`orders` is `dbo.orders` where the default schema is `dbo`).
  Two entries that are one table of the lakehouse (`orders` and `dbo.orders` there) are refused;
- in a lakehouse **without schemas**, a name with a schema is refused: there is no such table;
- when the service does not return the lakehouse's properties, so that whether it has schemas
  cannot be told, the run is refused rather than guess where a table is.

Inside a run, a table named with a schema is read under the name `<schema>__<table>` (in the
bind and statistics results, and in the name of its model table), so two entries that would be
read under one name (`a.b__c` and `a__b.c`) are refused. The model tables are written in the
default schema, and the semantic model names that schema for each of its tables. Only a bound run
supports a lakehouse with schemas: staging a copy writes its tables at `Tables/<table>`, and a
staged run does not check the lakehouse's kind.

## What the tool checks, and what it does not

Before any job runs, the tool refuses a binding that names a data source the workbook does not
have, a table its connection does not read, or that leaves out a table the connection reads.

The bind program then reads each table and writes its result to
`Files/rfm/bindings/<binding id>/bind.json`; it writes no table. The tool first lists each table's
Delta log, and every program of the run reads the table at the version listed then (Delta's
`versionAsOf`): the bind program, which records that version in its result, the statistics
program and the derive job. A table written while the run goes on is read as it was when the run
listed it; a run that finds the version gone (the table's log cleaned up or its files vacuumed)
fails rather than read another. The bind program counts rows, and NULL and distinct values of the
columns the workbook reads only; it computes no checksum, since nothing compares a bound table
with an extract. Its job waits up to 30 minutes, like the derive job's; a library caller can set
`bind_timeout` for a larger table. It runs again only when the binding, the program, the columns
the workbook reads or a table's Delta version changed. **G0b** compares the result with the
workbook, and the run stops when it fails:

- every column the connection reads must be in the table;
- its type must be the same kind of value as Tableau's (an integer column for a `real` field is
  refused, since its sums would be integers);
- no two source columns may be bound to one lakehouse column, and the binding may map no column
  the connection does not read;
- the result must be of each table at the version the run listed.

G0b checks names and types. It cannot tell that a column holds what the workbook means by it: two
columns of one type bound the wrong way round pass G0b. Only comparing the app's numbers with
Tableau's (G1) catches that, on the rows the capture was taken on.

## What the tool writes

The model tables of a bound run are always named `<model id>__<table>_model`, so that none is
named like a table of yours, and the run refuses a design whose model table would be one of the
tables the binding reads (in a lakehouse with schemas, one in the default schema). The derive job
reads the bound tables and never writes them.

The model tables are written once per run of the derive step. A table that changes after the
migration changes the app only when the migration is run again; keeping the app current inside
Fabric is not built yet.
