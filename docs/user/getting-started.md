# Getting started

This guide is for someone using rayfin-migrate on their own workbooks, not developing it. It goes
from prerequisites to the offline path (no service, nothing leaves your machine), then the
end-to-end path on Microsoft Fabric, then batches. Sections 1 to 5 were followed command by command
on a fresh clone of this repository; section 6 was run on `lod` with a build of the tree of
2026-12-14 ([the changelog](../../CHANGELOG.md) says what has changed since); section 7 (batches)
was run by the project and not re-verified from this document. All on Windows in PowerShell; on
Linux or macOS, drop `.exe` and use `/`.

Run the offline path first. It needs no account and tells you what share of your workbooks plans
and what holds the rest back.

## 0. Prerequisites

| For | You need |
|---|---|
| Everything | Git, and Rust through [rustup](https://rustup.rs). The repository's `rust-toolchain.toml` pins the toolchain (1.97); rustup installs it on the first `cargo` command. |
| Generating apps (`assemble`, the census's last stage, `run`) | Node.js **22.22.2 or later in the 22 line, or 24.15.0 or later in the 24 line** (`.node-version` says 24). Node 23, 25 and 26 are refused (the Rayfin CLI does not accept them). npm comes with Node. The Rayfin packages (`@microsoft/rayfin-*`) are ordinary npm dependencies. |
| Checking against Tableau | Microsoft Edge, Google Chrome or Chromium (or set `RFM_BROWSER`), and network access to the published view. Signed-out capture works on Tableau Public only. |
| The end-to-end path | A Microsoft Fabric capacity (runs were made on F8 and F16) and a workspace on it; the Azure CLI, signed in (`az login`) with an account that has the workspace **Admin** role (Contributor can create items, but only an admin can delete the tool's job notebooks permanently; see [limits.md](limits.md)). |

Every dependency, including those of the apps the tool generates, resolves from crates.io and the
public npm registry with no credentials. Two Tableau components are not part of this repository
and are fetched at run time under Tableau's own terms, which you accept by running the tool:
`tableauhyperapi` (Tableau's Hyper API, installed with pip inside your Fabric notebook when an
extract is staged) and Tableau's Embedding API (loaded from the Tableau server that hosts a view
when the tool captures it). See [THIRD-PARTY-NOTICES.md](../../THIRD-PARTY-NOTICES.md).

## 1. Build

```powershell
git clone https://github.com/chcaru/rayfin-migrate
cd rayfin-migrate
cargo build --release -p rayfin-migrate
```

The CLI is `target\release\rayfin-migrate.exe` (the package is `rayfin-migrate`, in `crates/cli`).
A first release build takes about 10 minutes on a quiet machine and longer on a loaded one. The
commands below call it `rfm`; set that up once per shell:

```powershell
Set-Alias rfm "$PWD\target\release\rayfin-migrate.exe"
rfm --version
```

For anything that generates an app, also build the npm workspace. The four variables are the
semantic-model ids the two example apps read; placeholders are enough for a build (CI uses the
same):

```powershell
$z = '00000000-0000-0000-0000-000000000000'
$env:SKELETON_MODEL_WORKSPACE_ID = $z; $env:SKELETON_MODEL_ID = $z
$env:GOLDEN_ORDERS_MODEL_WORKSPACE_ID = $z; $env:GOLDEN_ORDERS_MODEL_ID = $z
npm ci
npm run build
```

On a fresh clone this took about 8 minutes for `npm ci` and 8 more for the build on a busy
machine. `npm ci` warns that it did not run some packages' install scripts (`npm warn install-scripts`,
for example `protobufjs`); the builds and tests pass without them, so leave them. The
generator's build builds the component library first (its `prebuild`), so `npm run build` needs
nothing built beforehand, and neither does `npm run build -w @rayfin-migrate/assembler`. An
example app's build alone (`npm run build -w <its package>`) still needs the library built:
`npm run build:kit`.

## 2. The offline path on one workbook

Each command reads a `.twb` or `.twbx` and prints JSON on stdout; nothing is sent anywhere. The
examples use the synthetic workbook in the repository, `crates/assemble/tests/golden/golden-orders.twb`;
use your own file in its place.

Tableau workbooks are the only source the tool reads. `rfm sources` lists the sources it knows
and the state of each; given a file of another of them (a Power BI report, an Access database),
a command says so by name and points at that source's page, instead of failing on the file as a
workbook.

| Command | What it tells you |
|---|---|
| `rfm inspect <wb>` | File facts: hashes, packaged or not, Tableau version, bundled assets. |
| `rfm extract --coverage <wb>` | How much of the workbook's XML the reader understood: elements and attributes consumed, generic, ignored, **unhandled** (anything unhandled is a reader gap). |
| `rfm resolve --summary <wb>` | Fields, calculations (by level, LOD, clock, parameter), worksheets (visible, on a dashboard, in a tooltip, in a story), filters, actions, diagnostics. |
| `rfm visual --summary <wb>` | Per worksheet, whether its chart plan is exact, approximate or not planned; marks; diagnostics. |
| `rfm layout --summary <wb>` | Dashboard zones by kind and where their rectangles came from. |
| `rfm migrate plan <wb>...` | **The main answer**: per worksheet, planned (its query is emitted) or blocked, with each blocker's code, construct and message. |

Drop `--coverage` or `--summary` to get the full document instead of the counts.

```powershell
rfm extract --coverage crates\assemble\tests\golden\golden-orders.twb
```

```
{
  "fileName": "golden-orders.twb",
  "coverage": {
    "elements": { "total": 269, "consumed": 269, "generic": 1, "ignored": 0, "unhandled": 0 },
    ...
  "diagnostics": { "total": 0, ... }
```

```powershell
rfm migrate plan crates\assemble\tests\golden\golden-orders.twb
```

```
{
  "planned": 4,
  "blocked": 1,
  "constructs": { "clock:asOf": 1 },
  ...
  "workbooks": [ { "workbook": "golden-orders.twb", ...
      "worksheets": [
        { "name": "Monthly Sales", "planned": true, "module": "complete" },
        ...
        { "name": "Segment Summary", "planned": false,
          "blockers": [ { "code": "PLN0207", "construct": "clock:asOf",
            "message": "TODAY() reads the clock, and the plan is made without a reading of it ..." } ] },
```

A workbook that reads `TODAY()` or `NOW()` needs the instant and the Tableau site's time zone to
plan against. With them, all 5 worksheets plan, and `--out` writes the plan, the Spark SQL that
derives the tables and one DAX query per worksheet:

```powershell
rfm migrate plan --as-of "2026-01-31T09:00:00Z[America/Los_Angeles]" --out out\plan crates\assemble\tests\golden\golden-orders.twb
```

```
{ "planned": 5, "blocked": 0, "constructs": {}, ... }
```

`out\plan\golden_orders\` then holds `plan.json`, `conformance.json`, `diagnostics.json`,
`derive\orders.sql`, one `queries\<worksheet>.dax` per worksheet, `queries\fused\` (queries that
answer several worksheets of one dashboard together) and `queries\requests\` (what each dashboard
sends together, the app's default path to the model). What each blocker name means and what to do about it:
[blockers.md](blockers.md).

Optionally, generate the app's source offline (needs step 1's npm build):

```powershell
rfm assemble --no-gates --data-plan out\plan\golden_orders\plan.json --out out\fleet crates\assemble\tests\golden\golden-orders.twb
```

It writes the app under `out\fleet\apps\golden-orders\` and prints what it drew. This workbook
exits 1 with `error: the app is not complete`, because it holds an image and a web-page zone the
app draws as placeholders (`"placeholders": {"dashboardObject": 1, "image": 1}`). Without
`--no-gates` it also installs, builds and tests the app (minutes).

## 3. The census over a folder

The census runs every offline stage on every workbook of a folder and writes one report: which
causes hold your workbooks back, ranked by how many workbooks each holds back. **This is the first
thing to run on your portfolio** ([plan.md](plan.md) says why). It is a repository command
(`cargo xtask census`), not a CLI command: run it from the clone's root, after both builds of step 1.
Two commands, the first pointed at your folder of workbooks:

```powershell
cargo xtask census run --from <folder of .twb/.twbx> --dir <output dir> --cli <path to rayfin-migrate.exe>
cargo xtask census report --dir <output dir>
```

For example, with your workbooks in `C:\work\tableau`, the census written to `C:\work\census`
(outside the clone, so that nothing of it can be committed) and the CLI of step 1:

```powershell
cargo xtask census run --from C:\work\tableau --dir C:\work\census --cli "$PWD\target\release\rayfin-migrate.exe"
cargo xtask census report --dir C:\work\census
```

| Argument | What it is |
|---|---|
| `--from` | The folder of your workbooks. Every file ending in `.twb` or `.twbx`, in the folder and its subfolders, is read **where it is**: nothing is copied, uploaded or fetched, and no network is used. Each workbook's id is its file name made safe (lower-case letters and digits, other characters `-`) and unique (`-2`, `-3`, …). |
| `--dir` | Where the census writes: `list.json` (the list built from the folder), `runs\<id>\` (each stage's output per workbook) and, after `report`, the report. Default: `.rayfin-migrate\census` in your home directory. |
| `--cli` | The CLI from step 1 (if you set `CARGO_TARGET_DIR`, it is under that folder). Default: the release build, then the debug build, of this clone. |

Each workbook runs every offline stage (inspect, extract, resolve, plan, visual, layout, assemble),
each in its own process with a time limit (`--timeout`, 180 seconds per stage by default; one
complex workbook's plan took 5 minutes, so on a large portfolio pass `--timeout 1200` rather than
see it counted as a timeout). Measured on the project's machine: the 8 sample workbooks in 3
minutes 9 seconds (about 24 seconds each; the largest workbook's plan took 71 seconds), and 300
public workbooks in 83 minutes (about 17 seconds each). `--jobs 2` runs two workbooks at a time. A
workbook already run is skipped on the next `run`, unless its file's content changed or you pass
`--force`, so an interrupted census continues where it stopped. Put a path that holds a space in
double quotes.

It refuses by name, and writes no report, rather than run a census of nothing:

- a `--from` that is not a folder (`--from <path>: not a folder`);
- a folder with no workbook in it (`--from <path>: no workbook (a file ending in .twb or .twbx, in the folder or its subfolders)`);
- a list that names no workbook, or names a file that is missing.

The run prints one line per workbook (`[3/8] <id>: inspect Ok, extract Ok, …, assemble Ok`). The
report is `<output dir>\report.md` (and `report.json`, the same in JSON). On the 8 samples it
begins:

```
# Census report

## Sample

- list: built by `census run --from` from a local folder of 8 workbook files (.twb and .twbx, subfolders included), read in place, with no network; ids from file names
- found: 8
...
## Stages

| Stage | ok | incomplete | error | crash | timeout | median s | max s |
|---|---|---|---|---|---|---|---|
| inspect | 8 | 0 | 0 | 0 | 0 | 0.4 | 0.6 |
...
| plan | 8 | 0 | 0 | 0 | 0 | 2.9 | 71.3 |
...
| assemble | 4 | 4 | 0 | 0 | 0 | 5.2 | 10.3 |
...
## Worksheets

- blocked: 12
- planned: 104
...
## Wholly migrated

- wholly migrated as planned (tooltips not evaluated): 3 of 8 workbooks
...
## Held back, by cause

| Key | Workbooks | Count |
|---|---|---|
| generated | 3 | 6 |
| channel | 3 | 4 |
...
## Blocking constructs

| Construct | Lane | Workbooks | Worksheets | Sole blocker |
|---|---|---|---|---|
| `generated:GeneratedLatitude` | model | 3 | 4 | 0 |
...
```

How to read every section: [reading-results.md](reading-results.md#the-census-report).

**What to send back**: from `report.md`, the two tables **"Held back, by cause"** and **"Blocking
constructs"** (counts and cause names); the Stages table and the "Saved dashboards at opening",
"Worksheets" and "Wholly migrated" lines hold only counts and help too. `report.md` holds no
workbook, worksheet or field name (a diagnostic that would quote a field shows it as `[…].[…]`),
but read it before you send it. Do not send `report.json` as it is: it holds the id of every
workbook that ran, and the ids are your file names. Never send `list.json` or anything under
`runs\`: they hold your file names and paths, worksheet and field names, calculations and generated
queries
([reporting.md](reporting.md)).

To run the census on another set of workbooks, pass its folder to `cargo xtask census run` with
`--from`, then run `cargo xtask census report` for that run's output directory.

## 4. Organize a portfolio into waves

`fleet organize` profiles a folder offline (copies, shared data, reuse) and writes batch manifests
of at most 12 workbooks each, ready for `fleet run` (section 7):

```powershell
rfm fleet organize --out out\organize --as-of "2026-01-31T09:00:00Z[America/Los_Angeles]" --staging-prefix dp_ --model-prefix dp_ <folder of .twb/.twbx>
```

It took 10 seconds on three workbooks. It writes `out\organize\organize.html` (the page to read),
`organize.json`, `waves\wave-01.toml` onward, one profile and one log per workbook under
`profiles\` and `logs\`, and a catalog entry per workbook under `fleet\catalog\`. The manifests set each `view_url` to `https://unknown.invalid/...`:
replace it with the workbook's published view before a run.

## 5. The sample workbooks

The 8 public samples (corpus ids `lod`, `window`, `crunch`, `drill`, `hr`, `kpi`, `seattle`,
`twoeras`) are not in the clone; they are downloaded from Tableau Public and checked against the
lock in [corpus/manifest.lock.toml](../../corpus/manifest.lock.toml):

```powershell
cargo xtask corpus list                # each id, missing or present, its title and author
cargo xtask corpus fetch --id lod      # into corpus\workbooks\lod.twbx
```

Each entry of [corpus/manifest.toml](../../corpus/manifest.toml) gives the workbook's published
view (`source_page`), which the end-to-end path needs.

## 6. End to end on Microsoft Fabric

`run` takes one packaged workbook (`.twbx`) with an extract and its published view, and: captures
the view in a headless browser; stages the extract into a lakehouse; builds a Direct Lake semantic
model; plans and runs one DAX query per worksheet and compares the rows with Tableau's (G1);
generates, builds and tests the app and compares it with Tableau's rendering; lands it in a fleet
repository; and writes the scorecard.

Point it at your workspace with `--workspace <id>`, `RFM_FABRIC_WORKSPACE_ID`, or `workspaceId` in
`~/.rayfin-migrate/dev-environment.json` (checked in that order). It signs in through the Azure
CLI. Ids (`--staging-id`, `--model-id`) are lowercase letters, digits and `_`.

```powershell
$env:RFM_FABRIC_WORKSPACE_ID = '<workspace id>'
# the published view of lod, read from corpus\manifest.toml
$view = [regex]::Match((Get-Content corpus\manifest.toml -Raw), '(?s)id = "lod".*?source_page = "([^"]+)"').Groups[1].Value
# what Tableau's page renders (text styles, legends, axes, colours, tooltips), for gate G4c
rfm oracle evidence $view --out out\lod.evidence.json
rfm run corpus\workbooks\lod.twbx `
  --view-url $view --evidence out\lod.evidence.json `
  --staging-id dp_lod --out out\run-lod --fleet out\fleet-dp
```

`oracle evidence` opens the view in a browser (Edge on this machine), hovers marks for tooltips, and
prints a summary (on `lod` it took under a minute):

```json
{ "out": "...\\out\\lod.evidence.json", "scenarios": 1, "sheets": 1, "screenshots": 1,
  "tooltips": 0, "hovers": 9, "notHovered": 1923, "tooltipsOff": 3, "vizInTooltip": 0, "failures": 0 }
```

`run` prints its progress on stderr, one line per step (`run: plan`, `run: generate`,
`run: install`, `run: G6 (...)`, the gates, `run: land the app in the fleet checkout`, the fleet's
checks), and the scorecard as JSON on stdout. After each render of the app (fixture, then live) it
says how long the pages took and which were slowest; the scorecard's `fixture-gates` and
`live-gates` steps give each page's time in `pages` (its load, the wait for it to settle, the
reading of the evidence and screenshots, and whether it settled). On `lod` it ends:

```text
error: the run did not pass: G4c (fixture) fails: <dashboard>/<chart> guideColours, <dashboard>/<text zone> text, <dashboard>/<text zone> text, <dashboard>/<chart> axes; G4c (live) fails: ...
```

with exit code 1. Every other gate that could judge passed: G0, G1, G2, G6, G4a and G4b in both
modes and the live-data check. G3 and the `modules` gate were not evaluable (no captured scenario
changes an input of this app), and G5 did not run (no `--deploy`). So the numbers matched Tableau
and the four failing checks are differences in the look (a guide colour, two text styles, an
axis). [Reading a result](reading-results.md) explains each of these and how to see the details.

**Without `--evidence`** (and with no `<id>.evidence.json` beside a `--capture` file), G4c is
`notEvaluable` with the reason "no evidence capture was given", and the run does not compare the
look at all. On `lod` the result then reads `passed, not fully evaluated` with exit code 5, and
stderr, the scorecard's `unevaluated` and the first line of its page name G4c and the command
that takes the evidence. It is not a pass: pass `--evidence` for the visual comparison.

The output directory then holds `scorecard.json` and `scorecard.html` (the result),
`app-input.json`, `data/` (the capture, staging and model, G0's report, and G1's under `data/scenarios/`),
`reports/` (every other gate's report), `screenshots/`, `live/` (each query's live result), and for the fleet `catalog.yaml`, `commit-message.txt` and
`pull-request.md`. The fleet checkout `out\fleet-dp` is created when absent; the app is in
`apps\lod`, on the branch `migrate/lod` (see [After migration](after-migration.md)).

How long it took here: the first run of `lod` took 40 minutes on a heavily loaded machine (staging,
model and query 8 minutes; the first `npm` install of the app 14 minutes; the app's checks (G6) 8
minutes; landing and the fleet's checks 7 minutes). The rerun with `--evidence` took 9 minutes,
because every step whose inputs had not changed was skipped. The project's own measurements on unloaded runs are under **How long** below.

Useful options (all in `rfm run --help`): `--deploy` deploys the app with the Rayfin CLI;
`--time-zone <IANA>` is needed for workbooks that read the clock, and must be the source server's zone (UTC for Tableau Public, the server's own zone for a Tableau Server); `--no-land` skips the fleet;
`--lakehouse rfm_<scope>_<name>` (default `rfm_slice_lakehouse`, created when absent).

**What it creates in the workspace.** The lakehouse (kept across runs), and items named from the
lakehouse's scope and your ids: `rfm_<scope>_stage_<staging id>` and `rfm_<scope>_stats_<staging id>`,
`rfm_<scope>_derive_<model id>`, the model `rfm_<scope>_model_<model id>`, and with `--deploy` the
app backend and its connector. Job notebooks are deleted when their job ends. List and remove what
a prefix created:

```powershell
rfm fabric items --prefix dp_
rfm fabric clean --prefix dp_ --dry-run     # what would be deleted
rfm fabric clean --prefix dp_               # deletes permanently; never deletes the lakehouse
```

After the `lod` run, `fabric items --prefix dp_` listed one item, the model (the stage and derive
notebooks had already been deleted for good when their jobs ended), with the workspace's totals:

```json
{ "total": <n>, "limit": 1000, "live": <n>, "recoverable": <n>, ...,
  "items": [ { "id": "<id>", "type": "SemanticModel", "name": "rfm_slice_model_dp_lod",
               "role": "model", "scope": "rfm_slice_", "modelId": "dp_lod", "createdAt": "..." } ] }
```

`recoverable` counts soft-deleted items still in the recycle bin; they count toward the 1,000.
`fabric clean --prefix dp_ --dry-run` printed `"dryRun": true, "deleted": 1` with the model's
`"action": "delete"`; the real `clean` printed `delete SemanticModel rfm_slice_model_dp_lod` and
the same summary with `"dryRun": false`; `fabric items --prefix dp_` then listed `"items": []`.
The scorecard's `items` field also lists what the run `created`, `deleted` and `left`.

**How long.** About 11 minutes for one workbook from scratch; about 5 minutes per workbook in a
wave of 12; seconds when nothing changed (every step is skipped when its inputs have not changed;
`--force` reruns them).

## 7. Batches: `fleet run`

`fleet run` runs every workbook of a manifest through `run` and writes one portfolio page. Write
the manifest by hand or start from a wave of `fleet organize`. Paths are relative to the manifest:

```toml
version = 1

[defaults]
staging_prefix = "dp_"
model_prefix = "dp_"
time_zones = ["UTC"]                   # the source server's zone (UTC on Tableau Public), for workbooks that read the clock

[workspaces.east]                      # optional: name workspaces, then pick one per workbook
id = "<workspace id>"

[[workbook]]
id = "lod"
workbook = "../corpus/workbooks/lod.twbx"
view_url = "<source_page of lod in corpus/manifest.toml>"
workspace = "east"                     # optional; else [defaults] workspace (a name), else fleet run --workspace or RFM_FABRIC_WORKSPACE_ID
```

```powershell
rfm fleet run wave.toml --out out\batch
```

It captures each workbook's view (every data capture first, then the rendered views, never more
than two requests to Tableau Public at once) and runs each workbook in a process of its own
(`--jobs` at once) as soon as its data capture is in. A stamped capture is taken again when
its view URL or workbook no longer matches. If the retake fails, earlier data and rendered
evidence are kept; the run is given them only when they are from the same workbook. Rendered
evidence from another or an unknown workbook is kept with its screenshots and stamp record
in `<id>.evidence.kept\` beside the usual evidence path (with the default filenames). The
portfolio names that folder, and a later successful take removes it. A placeholder view URL
starts no take, but the capture step still recovers interrupted swaps and moves ineligible
evidence aside. It writes `out\batch\workbooks\<id>\` (one run directory
each, with its scorecard), `portfolio.html` and `portfolio.json`, and `truth.json` (the verdict
per worksheet). It does not land apps in a fleet and does not deploy unless `--deploy` is given.
Before it starts, it counts the items the batch would create against the workspace's 1,000. A
workbook whose last run finished with the same inputs is not started again, so an interrupted
batch resumes. Exit codes: 1 when any workbook failed or did not finish, else 5 when any
passed not fully evaluated, else 3 when any passed with accepted deviations, else 0. Running two workspaces in one live batch is unit-tested only ([limits.md](limits.md)).

## Next

- [Reading a result](reading-results.md): the scorecard, the portfolio, why "failed" while the
  numbers are right.
- [After migration](after-migration.md): the generated app and how to change it.
