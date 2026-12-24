# rayfin-migrate

Migrates BI reports and data applications into full-code Microsoft Fabric apps built on Rayfin,
and checks the result against the source. Today it reads one source, Tableau workbooks.

A file of a source goes in: a BI report, or a data application, which owns its data. A full-code
Fabric app comes out, with proof against the source: a scorecard that compares the app with what
the source itself shows and names, object by object, what is right, what the tool refused to
migrate and why, and what is wrong. For a report, the app comes with its data staged, a semantic
model and one query per visual. The app is the source code of an ordinary Rayfin app (React and
TypeScript, drawn with a shared component library) that people and agents can keep changing. The
same input and tool version give byte-identical output. No language model is involved in the
conversion.

Tableau workbooks are the first source, and today the only one that works. For a workbook
(`.twb` or `.twbx`) the tool stages its extract data in a Fabric lakehouse, builds a Direct Lake
semantic model, plans one DAX query per worksheet, generates an app that reproduces the workbook's
dashboards, and checks it against Tableau through a series of gates. For Power BI, the tool
writes assembly input for supported report pages offline; it does not compare the result
with Power BI or migrate reports end to end. Access databases, the first data application, are
in progress: offline commands read a database's parts and forms and write its tables and rows as a
SQL database project from an export; these commands deploy nothing to Fabric
([Sources](#sources)).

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
| Tableau workbooks (`.twb`, `.twbx`) | Supported: works, within the limits below. Measured in [Status](#status). Where its parts live: [docs/sources/tableau.md](docs/sources/tableau.md) |
| Power BI reports | In progress: `rayfin-migrate power-bi inventory` reads enhanced PBIR reports and their local TMDL models; `power-bi app-input` writes assembly input for supported pages; `power-bi run` writes a report scorecard. All run offline, without value comparison or end-to-end migration. [docs/sources/power-bi.md](docs/sources/power-bi.md) |
| Access databases | In progress: `rayfin-migrate access inventory` reports what's in a template or export bundle; `rayfin-migrate access data` writes and checks a SQL database project offline. The Access commands deploy nothing to Fabric. See [Microsoft Access databases](docs/sources/access.md). |

The states are proposed, planned, in progress and supported
([what each means](docs/sources/README.md#status-words)). The status, limits and quick start below
are for Tableau workbooks.

## How this project is built

This project is built largely by AI coding agents, directed by its maintainer; an agent that did
not write a change reads it before it lands. The agents write the tool; the conversion itself uses
no language model, as above. Every change to code is rerun on the census before it merges, and a
change that can move a Tableau result is also held to the gates that compare a migrated app with
its source ([docs/validation.md](docs/validation.md)) on the samples; what each merge moved is in
[CHANGELOG.md](CHANGELOG.md). Contributions made with agents are welcome: the bar is evidence,
not authorship ([CONTRIBUTING.md](CONTRIBUTING.md)).

## Status

Measured on 2026-12-14, on the tree of that date (the census and the samples on
that tree; the 73 workbooks' correctness by builds up to it), on public Tableau workbooks: 300
workbooks for the offline census, 73 of them run end to end against Tableau and Fabric, and 8
sample workbooks. This is public showcase content, not your portfolio; nobody knows yet whether
yours is easier or harder. A census runs over a folder of workbooks you supply. The 8 sample
workbooks of the corpus are the set anyone can reproduce exactly.

| Question | Number | Definition |
|---|---|---|
| Worksheets that convert | **2,821 of 5,784 (49%)** | The worksheet *plans*: the tool emits its query and refuses nothing in it. |
| Ready worksheets that are right | **1,142 right, 7 wrong of 1,242 ready**, on 73 workbooks; 68 could not be judged (11 of them because Tableau's own data for the worksheet has no rows, so a match proves nothing), 25 blocked at run | *Right*: the worksheet's numbers equal Tableau's, row by row, on at least one row. Of the 1,149 that could be judged, 99.4% are right. Judged by builds of the tool up to the tree of 2026-12-14, not all by that tree. |
| Complete apps | **62 of 300 (21%)** | Every sheet on every dashboard is drawn, with no placeholder and no named omission. |
| Wholly migrated workbooks | **16 of 300 (5%)** | Everything a viewer can reach (dashboards, worksheet tabs, worksheets inside tooltips) plans and the app is complete. About completeness, not visual identity. |
| The 8 samples | **93 of 100 ready worksheets right, 0 wrong, 7 not judged**; 3 of 8 wholly migrated | Every generated app type-checks, builds and passes its own tests. 101 of 113 visible worksheets plan; 108 are drawn, 4 are placeholders. |
| How close the result looks (8 samples) | **No sample passes every gate.** Per worksheet: 55 pass every check that could be run, 34 pass in what they answer with some interaction states refused by name, 13 fail a check, 11 could not be evaluated. The rendered comparison finds 193 failing checks on the 7 samples it could compare; layout passes on 4 of 8. | No number is wrong where it could be compared. Per workbook, the numbers gate (G1) reads pass on 4, not evaluable on 3, and fail on 1 because Tableau's data could not be captured for it ("nothing judged": a failure to judge, not a wrong number). Formatted values match on the 7 samples where they could be compared; the build check passes on 8 of 8; the strict visual comparison passes on none. **The numbers are right and the structure is right; the look is close and not yet identical, and every remaining difference is named** in the scorecard. |

At the merge of 2026-12-20 ([CHANGELOG.md](CHANGELOG.md) has each merge), the offline census
plans **3,789 of 6,190 worksheets (61%)**. It includes worksheets published only as tabs.
**27 of 300** workbooks are wholly migrated as planned, and **53** apps are complete. Of those,
**27** are complete and fully planned; the other 26 include worksheets that do not plan.

Offline, a condition that needs the staged copy's counts is assumed to hold and a run checks
it; the two rules that refuse offline instead,
[`collation:accentInsensitive`](docs/user/blockers.md#collation) and
[`function:STR(real)`](docs/user/blockers.md#function), are named in the blockers reference.

As of the merge of 2026-12-19, **nine worksheets in six workbooks had been found wrong
against Tableau or predicted wrong**: the six listed at the merge of
2026-12-18 and three found since. The merge of 2026-12-19 fixes six of them (five proven on live
data; one sample worksheet is not judged), refuses one at plan by name, plans one by a new rule
that passes live, and refuses one at run when its data is not dense (not yet run against
Tableau); the changelog describes each. On 135 public workbooks rerun against Tableau with that
merge, **2,375 of 2,583 ready worksheets are right and 20 are wrong** (2,202 of 2,344 and 2 with
the merge of 2026-12-18). Of the 20, 18 are on two copies of one workbook whose data lists a
column the view does not draw, which the value gate cannot map; 1 is on a capture where Tableau's
published data is newer than the workbook file; and 1 is a newly planned dual axis that the app
lists once where Tableau lists it once per layer, with every value equal. 117 could not be
judged, 65 were held at run, and the service refused the query of 6.
(The report became stricter three times. On 2026-12-15: a tab page with a placeholder makes its
app incomplete, and so does a filter control whose list the tool cannot state. On 2026-12-17: an
action the app does not wire is named as an omission, where it was silent. On 2026-12-19: an
action that did nothing is named as an omission, where it was counted as working (no target or
no source has a planned query, or nothing drawn reads its parameter), and so is an action whose
source is a placeholder; and a treemap, packed bubbles or a word cloud, which the app drew as one
pile of marks, is a placeholder that names why.) At the merge of 2026-12-19, on the 8 samples run
live and in fixture, the value gate found **97** ready worksheets right, **none wrong**, 8 not
judged and 1 held at run, of 106 ready (96 right, none wrong and 8 not judged, of 104 ready, at
the merge of 2026-12-18). The truth table also counts tooltips, so on the samples it reads 90
pass, 1 fail (on a tooltip, with its numbers right), 6 with tooltips not judged, 8 not judged and
1 held at run. A tooltip that differs from Tableau's fails its worksheet, by design ([reading a
result](docs/user/reading-results.md#tooltips-why-a-worksheet-with-the-right-numbers-can-fail)).

In one sentence: about three in five of all worksheets convert today; of the ready
worksheets that could be judged against Tableau, 2,375 of 2,395 are right; about
one workbook in eleven comes out wholly migrated; the rest come out partly migrated with a named
list of what is left. [Reading a result](docs/user/reading-results.md) explains each term.

A workbook in the census is held back by several causes at once, so the share of wholly migrated
workbooks rises slowly at first ([the plan](docs/user/plan.md)).

## What it does not do yet

- Capture from Tableau Server or Tableau Cloud with a sign-in. Capture works signed-out on Tableau
  Public only. Without a capture the tool plans and generates but cannot check against Tableau.
- Data that is not an extract inside the workbook (published data sources, live connections).
- Row-level security and user filters.
- Maps, except behind `--experimental-maps`.
- A worksheet inside a tooltip, stories, forecasts, extensions.
- The loop that finishes what is left. `rayfin-migrate repair` hands a coding agent of your
  choosing one bounded item at a time and rechecks its edit ([Finishing with an
  agent](docs/user/finishing-with-an-agent.md)); driving the agent is left to you.
- Interactions are not verified against Tableau: the interaction gate was not evaluated on any
  sample in the latest batch.

The full list, with platform limits: [Limits](docs/user/limits.md).

## Quick start (offline, about five minutes after the build)

Needs Rust (the toolchain in `rust-toolchain.toml` installs itself through
[rustup](https://rustup.rs)) and Git. Nothing leaves your machine.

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
Use `rayfin-migrate power-bi run <project> --out <dir>` for offline JSON and HTML report
scorecards. This writes scope and evidence coverage, not a value comparison.

For Access, run `rayfin-migrate access inventory <PATH> [--summary]` on a database saved as a
template (`.accdt`) or an export bundle folder. Full JSON includes the objects, stored SQL,
coverage and diagnostics, plus engine counts and findings for a bundle. Use `--summary` for
counts and codes without the file's name, object names or SQL.
Run `rayfin-migrate access data <BUNDLE> --out <DIR> [--summary]` to write the bundle's
tables and primary keys as a SQL database project. It checks its written rows against the
exporter's hashes, names any refused tables and what it leaves behind, and does not apply
the project to Fabric. The project and full JSON are as sensitive as the database.

## Repository layout

| Path | Package | Purpose |
|---|---|---|
| `crates/cli` | `rayfin-migrate` | The command-line tool |
| `crates/tableau` | `rfm-tableau` | Reader for `.twb` and `.twbx` files |
| `crates/powerbi` | `rfm-powerbi` | Offline enhanced PBIR inventory, coverage and diagnostics; a source in progress |
| `crates/access` | `rfm-access` | Inventory, coverage and diagnostics for Access packages and bundles; offline SQL database project writer and row proof; a source in progress |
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
| `corpus` | | Manifest and lock of the 8 public sample workbooks, plus synthetic conformance workbooks ([corpus/README.md](corpus/README.md)) |
| `docs` | | User guides in `docs/user/`; design and engineering records ([docs/README.md](docs/README.md)) |
| `scripts` | | Helper scripts for developers |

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
