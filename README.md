# rayfin-migrate

Migrates BI reports and data applications into full-code Microsoft Fabric apps built on Rayfin,
and checks the result against the source. Tableau workbooks are the only supported source.

A file of a source goes in: a BI report, or a data application, which owns its data. A full-code
Fabric app comes out, with proof against the source: a scorecard that compares the app with what
the source itself shows and names, object by object, what is right, what the tool refused to
migrate and why, and what is wrong. For a Tableau report, the app comes with its data staged, a
semantic model and one query per visual. The app is the source code of an ordinary Rayfin app
(React and TypeScript, drawn with a shared component library) that people and agents can keep
changing. The same input and tool version give byte-identical output. No language model is
involved in the conversion.

For a Tableau workbook (`.twb` or `.twbx`), the tool stages its extract data in a Fabric
lakehouse, builds a Direct Lake semantic model, plans one DAX query per worksheet, generates an
app that reproduces the workbook's dashboards, and checks it against Tableau through a series of
gates.

For Power BI, inventory, app input and the default scorecard are offline. On Windows only, `power-bi run` with `--workspace`, `--report` and `--model` can compare one of two pinned projects with its published copy and a capture. It refuses any other project. The [Power BI guide](docs/sources/power-bi.md#report-scorecard) names the projects and explains capture trust, permissions, quota and exit codes. The comparison does not migrate a report end to end, and no result is a full pass.

Access commands inventory a template or export bundle, write input for read-only forms and
check a fixture build, and write and check a SQL database project from an export. No Access
command deploys to Fabric. See [Sources](#sources) for what each can do.

rayfin-migrate is a personal, unofficial project by Chris Caruso, who works at Microsoft as the
product owner of Rayfin. It is MIT-licensed. It is not a Microsoft product or release, it is not
supported by Microsoft, and it does not speak for Microsoft. It is not affiliated with, sponsored
by or endorsed by Salesforce or Tableau. Microsoft Fabric, Power BI and Rayfin are Microsoft's
names and trademarks; Tableau and Salesforce are Salesforce's. They are named here only to say what
the tool writes and what it reads.

**Using the tool?** Start with [Getting started](docs/user/getting-started.md). Coding agents:
read the first section of [AGENTS.md](AGENTS.md).

## What it produces

- Offline, with no service: a plan per worksheet (planned, or blocked by named constructs), the
  DAX and Spark SQL it would run, chart and layout plans, and a census report over a folder of
  workbooks.
- With a Fabric capacity: staged Delta tables, a semantic model, a generated app that builds and
  passes its own tests, optionally deployed, and a scorecard (`scorecard.json` and a page to read)
  with every gate result and every failed check by name.
- With a fleet repository: the app landed in a Git repository of apps with a catalog entry, ready
  for people and agents to change. A later migration merges with their edits.

## Sources

A *source* is a kind of file or artifact the tool reads and migrates to a Fabric app: a report
format such as a Tableau workbook, or a data application such as a desktop database. Each source
states its target and its gates in its proposal ([adding a source](docs/sources/README.md)). A
source counts as supported when it has three things: a census over a public set of its files, a
value gate against the source's own output, and the gates on what the app shows and does, which
are never weaker for one source than for another ([what supporting a source
means](docs/roadmap.md#what-supporting-a-source-means)).

| Source | State |
|---|---|
| Tableau workbooks (`.twb`, `.twbx`) | Supported: see [Status](#status) and the [source guide]. |
| Power BI reports | In progress: offline inventory, app input and scorecard. On Windows only, an opt-in comparison of one of two pinned projects; it refuses any other project. [For one bar chart, the tool's query returned the five values that Power BI sent to the page; 1 of 7 visuals, not fully compared.](docs/sources/power-bi.md#2026-12-27-published-sample) |
| Access databases | In progress: inventory, read-only forms, SQL project and an opt-in datasheet that reads exported rows, not Fabric. No deploy to Fabric. |

[source guide]: docs/sources/tableau.md

The planner shares one row set across a Tableau dual axis with different measures only in the
same-grain arrangements described in
[The shape of the result](docs/architecture.md#the-shape-of-the-result).

See the [Power BI guide](docs/sources/power-bi.md#report-scorecard) for the scorecard
and the Windows-only comparison.

For [Access](docs/sources/access.md), `inventory` lists the database's parts, `forms` writes app
input for read-only forms, and `form-gates` checks a built fixture app against a reference.
`datasheet` plans one read-only page from exported rows, not Fabric.
`data` writes an offline SQL database project with supported tables, rows, primary keys,
attachment child tables, Short Text computed columns, and views for supported saved SELECTs,
including inner joins of up to five tables and column aliases in those joins.
It checks the written rows and views against the export without running a SQL database.

The states are proposed, planned, in progress and supported
([what each means](docs/sources/README.md#status-words)). The status and limits below, and the first
part of the quick start, are for Tableau workbooks.

## How this project is built

This project is built largely by AI coding agents, directed by its maintainer; an agent that did
not write a change reads it before it lands. The agents write the tool; the conversion itself uses
no language model, as above. A change to code is rerun on the census before it merges. The one
exception is a change confined to another source's own files, which the Tableau conversion does
not use: its pull request says where its changed files are and that no census was run. A change
that can move a Tableau result is also held to the gates that compare a migrated app with its
source ([docs/validation.md](docs/validation.md)) on the samples; what each merge moved is in
[CHANGELOG.md](CHANGELOG.md). Contributions made with agents are welcome: the bar is evidence,
not authorship ([CONTRIBUTING.md](CONTRIBUTING.md)).

## Status

This section was last updated with the changelog entry
[Show a placeholder for a Gantt chart that has nothing to place its bars][latest-merge]
(2027-01-02); later changes are listed above that entry. The Tableau results below are for public
workbooks, not your portfolio, and each row gives the date and the set it was measured on.

| Measure | Result | Measured on |
|---|---|---|
| Saved dashboards with a query behind every worksheet at opening | **196 of 690 (28%)** | 2027-01-01, paired offline census, maps off |
| The same, with four or more worksheets at opening | **52 of 385 (14%)** | 2027-01-01, paired offline census, maps off |
| Worksheets planned without the data | **3,861 of 6,190 (62%)** | 2027-01-01, paired offline census, maps off |
| Planned worksheets with a sheet module | **3,762 of 3,861 (97%)** | 2027-01-01, paired offline census, maps off |
| Complete apps | **52 of 300 (17%)** | 2027-01-01, paired offline census, maps off |
| Workbooks wholly migrated as planned | **27 of 300 (9%)** | 2027-01-01, paired offline census, maps off |
| Values (2,652 ready) | **2,442 right; 20 wrong** | 2026-12-20, 135 workbooks |
| Other ready worksheets | 122 not judged; 65 held; 3 refused | 2026-12-20, 135 workbooks |
| Sample worksheets planned | 106 of 116 | 2026-12-23, 8 live samples |
| Sample worksheets drawn | 112 drawn: 106 with a query, 6 from captured rows alone; 4 placeholders | 2026-12-23, 8 live samples |
| Sample values (106 ready) | 97 right; 0 wrong | 2026-12-23, 8 live samples |
| Other ready sample worksheets | 8 not judged; 1 held | 2026-12-23, 8 live samples |
| Sample workbooks wholly migrated | 2 of 8 | 2026-12-23, 8 live samples |
| Samples passing all gates | 0 of 8 | 2026-12-23, 8 live samples |
| Sample value gate (G1) | 5 pass; 1 fails; 2 not evaluable | 2026-12-23, 8 live samples |
| Sample formats (G2) | 7 pass; 1 not evaluable | 2026-12-23, 8 live samples |
| Sample interactions (G3) | 1 passes; 7 not evaluable | 2026-12-23, 8 live samples |
| Sample chart bindings (G4a) | 4 pass; 1 fails, on a chart from captured rows alone; 3 not evaluable | 2026-12-23, 8 samples, fixtures |
| Sample layout (G4b) | 4 pass; 4 fail | 2026-12-23, 8 live samples |
| Sample load speed (G5) | not run | 2026-12-23, 8 live samples |
| Sample rendering (G4c) | 1 passes; 6 fail; 1 not evaluable | 2026-12-23, 8 live samples |
| Failing rendered checks (G4c) | 94 across 6 samples; 4 in the places of charts from captured rows alone | 2026-12-23, 8 live samples |
| Sample code health (G6) | 8 pass | 2026-12-23, 8 live samples |

The first two rows count saved dashboards that show a worksheet when they open, and only the
worksheets shown then. A query behind a worksheet means that the tool wrote one for a chart of the
app: the app was not built, no query ran, and no number was compared with Tableau.

A run with the data can refuse some of the worksheets planned without the data when a key
repeats or text differs only in case. Of the worksheets not planned, 112 in 22 workbooks read an
extract in Tableau's old `.tde` format: refresh or upgrade the extract in Tableau Desktop 10.5 or
later, save the packaged workbook, and run again ([blockers](docs/user/blockers.md)).

[latest-merge]: CHANGELOG.md#2027-01-02-show-a-placeholder-for-a-gantt-chart-that-has-nothing-to-place-its-bars

The dashboard, planning and assembly counts come from a 2027-01-01 paired offline census of the
same 300 public Tableau workbooks with maps off. Both builds planned the same worksheets with the
same query text. The census reads each workbook, plans its queries and writes its app's files; it
does not build an app, run a query or compare a value.
A complete app has no placeholder and no named omission on a sheet or dashboard. One such omission
is a drawable dashboard zone that a recognized parameter condition shows or hides in Tableau and
that the app keeps as it opens. Complete does not mean built, or that every chart has its query: 25
of the 52 hold 98 charts without one, and the finished app shows a notice in place of each.
To count as wholly migrated as planned, every worksheet a viewer can reach must also plan,
including published tabs. A worksheet shown inside a tooltip holds its workbook back, because the
app's tooltips draw none. The census does not judge tooltip contents or visual fidelity.

A chart **from captured rows alone** is one the converter built without writing its query. A run on
fixtures draws and judges it from the rows captured from Tableau, where the capture holds them; the
finished app shows a notice in its place until someone writes the query. Without the 6 such charts,
the sample that fails G4a would be not evaluable, and the same samples would pass and fail G4b and
G4c.

The 135 workbooks were last run together against Tableau on 2026-12-20, with a build of the day
before. The planner's rules were made and corrected on these 135, so their result says less about
other workbooks. Of the census's 3,861 planned worksheets, 769 are in 111 other workbooks: 60 of
those matched Tableau's values on older builds, and for 709 no comparison is on record. Of the 20
worksheets the value gate marked wrong, 18 had a column the gate could not map, 1 was compared to
newer published data than the file held, and 1 had the same values but listed its layers
differently. A value match is not a tooltip match: a differing tooltip can fail a worksheet whose
numbers are right.

In the value rows of the table, a worksheet is *ready* when the app draws it and its query is
planned, or when only something the run finds in the staged data can still block it. It is *right*
when its query returns Tableau's numbers, row by row, on at least one row, and *wrong* when that
comparison fails. It is *not judged* when it could not be compared, mostly because Tableau's data
for it was not captured or was empty; *held* (blocked at run) when a check on the staged data
stopped it during the run; and *refused* when the service refused its query. See [Reading a
result](docs/user/reading-results.md) for the full definitions.

The latest live Tableau sample run was made on 2026-12-23 on pull request #79 before its last
commits, built on `main` as of #74, with maps off. Its gate verdicts and worksheet results equal
those of `main` as of #74, run the same day. No other change merged since #74 has been run live on
the Tableau samples. In that run, 51 sample worksheets passed their available checks and 33 passed
with some states refused. Another 5 passed with tooltips unjudged, 16 failed (10 of them do not
plan) and 11 could not be evaluated. The one sample that fails the value gate (G1) had no
worksheet that could be judged, because Tableau's data for it was not captured; no wrong value was
found in it. See [CHANGELOG.md](CHANGELOG.md) for what changed between runs and when completeness
rules became stricter.

In one sentence: of the saved dashboards in the census that show a worksheet when they open, 28%
have a query behind every one; about three in five worksheets are planned without the data, one
workbook in eleven is wholly migrated as planned, and 2,442 of the 2,462 worksheets judged in the
last large values rerun were right.

## What it does not do yet

- Capture from Tableau Server or Tableau Cloud with a sign-in. Capture works signed-out on Tableau
  Public only. Without a capture the tool plans and generates but cannot check against Tableau.
- Data that is not an extract inside the workbook (published data sources, live connections).
- Row-level security and user filters.
- Maps, except behind `--experimental-maps`.
- A worksheet inside a tooltip, stories, forecasts, extensions.
- The app follows a parameter that chooses between zones in one place, or that opens panels
  floating on a dashboard, under the conditions in [limits](docs/user/limits.md), item 8.
  It does not follow Tableau's other value-driven zone visibility: changing the value does not
  reveal a zone hidden at opening or hide a zone shown at opening. A way back that the author
  placed in a zone hidden at opening is missing too; the app's own Reset button returns the app
  to how it opened.
- Automatically finish what is left. `rayfin-migrate repair` lists the items, writes a brief for
  one item, and rechecks the resulting edit. You still drive the coding agent
  ([Finishing with an agent](docs/user/finishing-with-an-agent.md)).
- Verify interactions without a capture of those states. See the latest sample results in
  [Status](#status).

The full list, with platform limits: [Limits](docs/user/limits.md).

## Quick start (offline after the build)

Needs Rust (the toolchain in `rust-toolchain.toml` installs itself through
[rustup](https://rustup.rs)) and Git. Planning reads the workbook locally and sends nothing to
a service.

```powershell
git clone https://github.com/chcaru/rayfin-migrate
cd rayfin-migrate
cargo build --release -p rayfin-migrate          # the CLI: target/release/rayfin-migrate(.exe)
./target/release/rayfin-migrate migrate plan crates/assemble/tests/golden/golden-orders.twb
```

`migrate plan` prints, per worksheet, whether it plans and, if not, the blocker that stops it
(the synthetic workbook above has one: a `TODAY()` that needs `--as-of`). Run it on your own
workbook next. Then read, in order:

1. [Getting started](docs/user/getting-started.md): prerequisites, every offline command, the
   census over a folder, an end-to-end run on Fabric, batches.
2. [Reading a result](docs/user/reading-results.md): scorecard, portfolio, worksheet classes,
   why a workbook reads "failed" while its numbers are right.
3. [Blockers and omissions](docs/user/blockers.md): what each name means and what to do.
4. [After migration](docs/user/after-migration.md): the generated app and how to change it.
   [Finishing with an agent](docs/user/finishing-with-an-agent.md): handing what a run left
   undone to a coding agent, one bounded brief at a time.
5. [Limits](docs/user/limits.md), [the plan](docs/user/plan.md),
   [reporting a finding](docs/user/reporting.md).

For Power BI, run `rayfin-migrate power-bi inventory <path> [--summary]` on a local project.
Run `rayfin-migrate power-bi app-input <path> --out <new-file> [--summary]` to write assembly
input for supported pages. The full JSON and the assembly input are as sensitive as the report;
`--summary` prints shareable counts and codes to stdout. See
[Power BI reports](docs/sources/power-bi.md#current-offline-reader) for the accepted inputs.
Use `rayfin-migrate power-bi run <project> --out <dir> [--capture <file>]` for offline JSON and
HTML report scorecards. For the two projects eligible for Windows-only comparison, see the
[Power BI guide](docs/sources/power-bi.md#report-scorecard).

For Access, run `rayfin-migrate access inventory <PATH> [--summary]` on a database saved as a
template (`.accdt`) or an export bundle folder. Full JSON includes the objects, stored SQL,
coverage and diagnostics, plus engine counts and findings for a bundle. Use `--summary` for
counts and codes without the file's name, object names or SQL.
Run `rayfin-migrate access data <BUNDLE> --out <DIR> [--summary]` to write and check a SQL
database project. It names refused tables and queries and what it leaves behind. It does not
apply the project to Fabric. The project and full JSON are as sensitive as the database.

## Repository layout

| Path | Package | Purpose |
|---|---|---|
| `crates/cli` | `rayfin-migrate` | The command-line tool |
| `crates/tableau` | `rfm-tableau` | Reader for `.twb` and `.twbx` files |
| `crates/powerbi` | `rfm-powerbi` | PBIR and TMDL reader, app input and comparison library |
| `crates/access` | `rfm-access` | Access inventory, form input and offline SQL projects |
| `crates/bounded` | `rfm-bounded` | Shared budgets, XML and archive reading |
| `crates/calc` | `rfm-calc` | Lexer and parser for the Tableau calculation language |
| `crates/ir` | `rfm-ir` | Shared contracts: the workbook and semantic IR, plans, gate reports, scorecard |
| `crates/resolve` | `rfm-resolve` | Source IR to semantic IR (fields, calculations, filters, reach) |
| `crates/plan` | `rfm-plan` | Planner: model design, per-worksheet query plans, Spark SQL and DAX; the blocker registry |
| `crates/model` | `rfm-model` | Direct Lake semantic model design and TMDL writer |
| `crates/visual` | `rfm-visual` | Chart plan of every visible worksheet |
| `crates/layout` | `rfm-layout` | Rectangle of every dashboard zone |
| `crates/geo` | `rfm-geo` | Geographic roles and the open gazetteer for maps |
| `crates/assemble` | `rfm-assemble` | Builds the assembly input the app generator reads |
| `crates/fabric` | `rfm-fabric` | Client for the public Fabric REST APIs and OneLake; staging notebook; workspace items |
| `crates/validate` | `rfm-validate` | Tableau capture harness (headless browser) and gates |
| `crates/pipeline` | `rfm-pipeline` | The data path: capture, stage, derive, plan, model, query, G1 |
| `crates/run` | `rfm-run` | `run` and `fleet`: orchestration, scorecard, portfolio, fleet landing; `crates/run/fleet/` is the fleet repository template |
| `crates/testkit` | `rfm-testkit` | Test helpers and synthetic fixtures (dev-dependency only) |
| `xtask` | `xtask` | Repository automation: `cargo xtask corpus`, `cargo xtask census` |
| `packages/kit` | `@rayfin-migrate/kit` | The component library generated apps draw with |
| `packages/assembler` | `@rayfin-migrate/assembler` | Generates an app's source from the assembly input |
| `examples/generated-app` | | An app generated from the synthetic golden workbook (generated output; never edited by hand) |
| `examples/skeleton-app` | | A hand-written reference app with invented data; the generator copies its app shell (authentication, theme, build configuration) into every app it writes |
| `corpus` | | Sample manifests, conformance workbooks and map fixtures ([guide][corpus-guide]) |
| `docs` | | User guides in `docs/user/`; design and engineering records ([docs/README.md](docs/README.md)) |
| `scripts` | | Helper scripts for developers |

[corpus-guide]: corpus/README.md

## Licence

MIT, copyright (c) 2026 Chris Caruso: see [LICENSE](LICENSE). That licence covers this project's
own code and documentation. It does not cover the bundled third-party data, fonts and template
code, which keep their own licences: see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). In
particular, the Rayfin app template files under `examples/*/packages/frontend` whose headers say
"Copyright (c) Microsoft Corporation" are under Microsoft's MIT licence, reproduced in full in the
notices. An app the tool generates belongs to whoever runs the tool; the third-party files copied
into it keep their licences.

## Contributing

Read [AGENTS.md](AGENTS.md) first. It holds the rules for everyone developing this repository,
human or agent: determinism, error handling, tests, data boundaries and workflow.

Changes land on `main` through pull requests. [CHANGELOG.md](CHANGELOG.md) says, for each merge,
what it changes for someone who runs the tool and which results can move when you rerun.
