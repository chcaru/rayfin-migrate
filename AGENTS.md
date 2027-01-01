# AGENTS.md

## 0. If you are using the tool, not developing it

You are here to migrate workbooks, not to change this repository. Read
[README.md](README.md) (what the tool is and its measured status), then
[docs/user/getting-started.md](docs/user/getting-started.md), and run this first. Nothing in it
needs an account or leaves the machine:

```powershell
cargo build --release -p rayfin-migrate
Set-Alias rfm "$PWD\target\release\rayfin-migrate.exe"   # PowerShell
# alias rfm="$PWD/target/release/rayfin-migrate"            # bash or zsh
rfm migrate plan crates\assemble\tests\golden\golden-orders.twb --as-of "2026-01-15T12:00:00Z[UTC]"
rfm migrate plan <your workbook> --as-of "<an instant>[<the Tableau site's IANA zone>]"
rfm fleet organize <a folder of your workbooks> --out <a folder outside the repository>
```

Then read the result with [docs/user/reading-results.md](docs/user/reading-results.md) and look up
each blocker in [docs/user/blockers.md](docs/user/blockers.md). The other guides:
[after-migration.md](docs/user/after-migration.md) (the generated app),
[finishing-with-an-agent.md](docs/user/finishing-with-an-agent.md) (a brief for one item of a run),
[limits.md](docs/user/limits.md), [plan.md](docs/user/plan.md) and
[reporting.md](docs/user/reporting.md).

Do not:

- put anything from a workbook into the repository, an issue or a shared log: no names, titles,
  formulas, values or screenshots; counts and blocker names are fine ([reporting.md](docs/user/reporting.md));
- write output into the repository: give every `--out` a folder outside it;
- present a result as identical to Tableau: the numbers and the structure are checked; the look
  is close and not yet identical, and every remaining difference is named in the scorecard;
- edit `examples/generated-app`, a fleet's `packages/kit`, `apps/<slug>/migration/` or its
  `generated/<slug>` branches by hand (regeneration owns them; see
  [after-migration.md](docs/user/after-migration.md)), or create, edit or propose an entry in an
  app's `accepted-deviations.yaml` (a person decides those);
- change the Azure CLI's sign-in or account state of the machine you run on without being asked;
- run against Microsoft Fabric before the offline path has told you what will plan, and without
  removing what you created afterwards (`rfm fabric items --prefix <p>`, then
  `rfm fabric clean --prefix <p> --dry-run`, then without `--dry-run`).

The rest of this file is the manual for developing the tool.

## Rules for developing the tool

Operating rules for everyone working in this repository, human or agent. Read this before
changing anything. When a rule and the code disagree, fix one of them in the same change.

## 1. Layout and ownership

The repository is a Cargo workspace. Crates live in `crates/<name>`, with package name
`rfm-<name>` (the CLI package is `rayfin-migrate`). Repository automation lives in `xtask`.

| Crate | Owns |
|---|---|
| `rfm-ir` (`crates/ir`) | The shared, serializable contracts that cross crate and language boundaries: `NodeId`, `SourceLocation`, `Diagnostic` and friends, and JSON Schema generation. Its `workbook`, `calc`, `oracle` and `semantic` modules hold the source workbook IR, the calculation syntax tree, the oracle capture format and the semantic IR. Its `coverage` module holds the counts and lists a reader reports for the XML it read. Its `source` module is the list of sources: for each, its status, how its files are recognised, its diagnostic areas and its page. |
| `rfm-tableau` (`crates/tableau`) | Reading Tableau files. The file layer: `.twb`/`.twbx` detection, safe in-memory archive reading, the content digest. The extraction layer (`extract`): workbook XML into the source IR (`rfm_ir::workbook`), with diagnostics and a coverage report that accounts for every element and attribute. |
| `rfm-powerbi` (`crates/powerbi`) | Offline inventory, coverage, diagnostics and assembly input for supported pages in enhanced PBIR reports with local TMDL semantic models; strict capture reader and typed comparison rules. The CLI writes offline cards by default and has a Windows-only comparison for the two pinned projects named in the Power BI guide. |
| `rfm-access` (`crates/access`) | Reading Microsoft Access databases, a source in progress (`docs/sources/access.md`), by way of the template package Access writes (`.accdt`); the crate never opens a database file. Reads the typed inventory from XML and text parts, with coverage and diagnostics for what was not read. Writes a SQL database project from an export and checks the written rows against the export's hashes offline. |
| `rfm-calc` (`crates/calc`) | The calculation language: lexer, parser, printer, function table. The translation to Spark SQL and DAX is in `rfm-plan`. |
| `rfm-resolve` (`crates/resolve`) | The resolver: source IR to semantic IR (`rfm_ir::semantic`). Field catalog, calcs parsed with references resolved, dependency graph, classification by level, level-of-detail content and volatility, column instances with typed derivations, worksheet usage and grain, filters and calcs assigned to their order-of-operations stage, reachability, the interaction graph. |
| `rfm-validate` (`crates/validate`) | The oracle capture harness (`oracle`): a headless browser driven over the DevTools protocol that reads what a published Tableau view shows. Its evidence capture reads what Tableau renders from the page itself (text styles, legends, controls, axes, mark colours, tooltips, screenshots). The gates (`gates`): G1, the value gate, compares a candidate table with Tableau's data as a multiset with tolerance and classifies every difference; its report types are in `rfm_ir::gates`. `gates::evidence` holds the comparisons of rendered evidence and the similarity score over screenshots. |
| `rfm-fabric` (`crates/fabric`) | Microsoft Fabric: a blocking client for the Fabric REST API, OneLake and the Power BI REST API (tokens, retries, long-running operations, jobs), the generated staging notebook, the staging orchestration and gate G0, deploying a Direct Lake semantic model from TMDL, and running DAX with typed results. |
| `rfm-model` (`crates/model`) | The physical design of a semantic model (`ModelSpec`: tables, columns, relationships; no measures by construction) and its deterministic writer to a TMDL folder. |
| `rfm-plan` (`crates/plan`) | The data plan (`rfm_ir::plan`): the physical design with derived columns, and one query plan per visible worksheet or the typed constructs that block it. A typed, engine-neutral expression tree with one function-mapping table and two emitters: Spark SQL for derived columns and DAX for queries. Every unsupported construct is an entry in its blocker registry. Its `README.md` is the guide for adding support for a construct; read it before changing the planner. |
| `rfm-pipeline` (`crates/pipeline`) | Orchestration of the data path: capture, stage, plan, derive, deploy the model, run each worksheet's query and gate it against Tableau; skips each step whose product in Fabric is current, by content hash; waits for new tables to become readable; writes every artifact and a scorecard, and hands a typed result (`Migrated`) to programs that build on it. |
| `rfm-layout` (`crates/layout`) | The dashboard layout plan (`rfm_ir::layout`): every zone's rectangle, kind and content computed from the workbook file, and the comparison with the rectangles Tableau reports in an oracle capture. |
| `rfm-visual` (`crates/visual`) | The worksheet visual plan (`rfm_ir::visual`): the pane grid from the shelves, layers with resolved mark types and channel bindings, orders, axes, templates and assignments, and the comparison with what Tableau reports it drew. Infers "Automatic" mark types when no capture is given. |
| `rfm-assemble` (`crates/assemble`) | The assembly input (`rfm_ir::app`): everything the assembler needs for one app, built from the workbook, the semantic IR, the layout and visual plans, the data plan's queries and the oracle capture, with names derived deterministically. Runs the assembler and gates G6, G4b and G4a (whose logic is in `rfm-validate`) and writes a scorecard. |
| `rfm-run` (`crates/run`) | One run from a workbook to a gated, deployed and landed app: the steps and their skip keys, the run scorecard and its HTML page, deploying with the `rayfin` CLI and checking the deployed connector, the fleet template (`crates/run/fleet/`), landing in a fleet checkout (the untouched output on `generated/<slug>`, a three-way merge with hand edits, the rule for the shared library), the gates run again on an app that lands with hand edits, upgrading a fleet's shared files and catalog to the current template, the catalog entry (`rfm_ir::catalog`), the fingerprints and the pattern index, and the batch run over a manifest of workbooks with its portfolio summary (`batch.rs`, `portfolio.rs`). |
| `rfm-geo` (`crates/geo`) | Geography for maps (experimental, `--experimental-maps`): geographic roles, the bundled gazetteer and its matching rule (`data/`, each source with its licence file beside it; see `THIRD-PARTY-NOTICES.md`), the outlines a filled map draws, and the census of map worksheets. |
| `rfm-testkit` (`crates/testkit`) | Test helpers only; always a dev-dependency (`xtask` is the one exception: it reuses the corpus manifest and lock types). |
| `rayfin-migrate` (`crates/cli`) | The command-line tool. Thin: argument parsing, calling library crates, printing JSON. |
| `xtask` | Developer automation (`cargo xtask ...`), such as fetching the corpus. |

- A new crate goes in `crates/<name>` with package name `rfm-<name>`. It inherits the workspace
  package fields (`version.workspace = true` and so on), declares `[lints] workspace = true`, and
  is added to `[workspace.dependencies]` as a path dependency.
- A *source* is a kind of file or artifact the tool reads and migrates (Tableau workbooks are the
  first, and the only one that works). A source's reader is a crate of its own, named after the
  source, as `crates/tableau` is, and a source is declared once, in `rfm_ir::source`.
  [docs/sources/README.md](docs/sources/README.md) says what a new source brings and where its
  code goes.
- Types that more than one crate needs, or whose JSON another program reads as a contract,
  belong in `rfm-ir`. A type that only its own crate reads stays in that crate, also when a
  command prints it as JSON; it moves when a second reader appears.
  Each IR module is owned by one area; edit another area's module only in coordination with its
  owner.
- `corpus/` holds the manifest and the lock of the test corpus, never the sample files
  themselves, and the samples' capture lock (`captures.lock.toml`) and batch manifest
  (`fixture-eight.toml`), never the captures themselves. A second source's samples have a
  manifest and a lock of their own under `corpus/<source>/`, and are fetched into
  `corpus/<source>/files/`, which Git ignores ([corpus/README.md](corpus/README.md)).
- `docs/` holds the documentation: `docs/user/` is for people using the tool, the design
  documentation starts at `docs/architecture.md`, and `docs/sources/` has one page per source and
  the guide to adding one; `docs/README.md` is the index.
- `packages/` holds the TypeScript packages, as an npm workspace rooted at the repository's
  `package.json`. `@rayfin-migrate/kit` (`packages/kit`) is the component library that generated
  apps compose; its `bench/` directory holds measurement harnesses that are not part of the build.
  `@rayfin-migrate/assembler` (`packages/assembler`) turns an assembly input into an app's source
  tree.
- `examples/` holds reference apps in the shape the assembler emits. `examples/skeleton-app` is
  hand-written and synthetic. `examples/generated-app` is the assembler's output for a synthetic
  workbook (`crates/assemble/tests/golden/`); never edit it by hand: a test fails unless
  regenerating it is byte-identical. Their packages are members of the root npm workspace
  (`examples/*/packages/*`), which is the layout a fleet repo uses for its apps.

## 2. Commands

| Task | Command |
|---|---|
| Build | `cargo build --workspace` |
| Test | `cargo test --workspace` (corpus tests skip when the corpus is absent). **A change to what the fingerprints say about the fixtures must bump `fingerprint::VOCABULARY`** (`crates/run/src/fingerprint.rs`): a test digests the fingerprint texts of `corpus/conformance/` and the golden workbook, fails when they change under the recorded vocabulary, and prints the digest to record with the bumped number; entries of different vocabularies are never compared. A drawing or planning change usually moves them: say so in the pull request |
| Test with the corpus | `cargo xtask corpus fetch`, then `RFM_REQUIRE_CORPUS=1 cargo test --workspace` (PowerShell: `$env:RFM_REQUIRE_CORPUS = "1"`) |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Format | `cargo fmt --all` (CI runs `cargo fmt --all --check`) |
| Corpus status | `cargo xtask corpus list` (the Tableau samples); `cargo xtask corpus list --source <id>` and `cargo xtask corpus fetch --source <id> [--id <id>] [--force]` for the samples of another source, by its short name (`rayfin-migrate sources`); `cargo xtask corpus fetch --other-sources` for those of every source but Tableau workbooks, which is what CI runs after the Tableau corpus. A source with no manifest has none, and each of these commands says so and succeeds |
| Corpus live run | `cargo xtask corpus run --model-prefix <prefix> [--id <id>] [--jobs <n>]`: `migrate data` on every sample on its shared staged copy (never stages), and a summary of the worksheets passing G1 per sample and in total. Needs Fabric and the captures |
| Corpus statistics | `cargo xtask corpus stats [--id <id>] [--staging-prefix <p>]`: computes the statistics of the samples' shared staged copies where they are not current, one Spark job at a time. `--read-only` computes nothing and starts no job: it reads each copy's staging result and statistics from the lakehouse into `<out>/<id>/staged-copy.json`, which `fleet run --fixture-only --statistics <out>` plans on. Needs Fabric |
| Conformance workbooks | `cargo xtask conformance write` regenerates the synthetic workbooks in `corpus/conformance/` (a test fails when they are stale); `cargo xtask conformance options` lists the format guesses, and `write --out <dir> --option <name>[=<value>]` builds a variant with one guess changed. `python corpus/conformance/build_twbx.py [<dir>]` packages them with Hyper extracts (needs `tableauhyperapi`; the `.twbx` files are gitignored) |
| Census of a folder of workbooks | `cargo xtask census run --from <folder> --dir <dir>` builds the list from the `.twb` and `.twbx` files in the folder you supply and its subfolders, read where they are, with no network (ids from file names made safe and unique, content digests; a workbook whose content changed is run again; an empty folder, or a list that names no workbook or a missing file, is refused by name); `cargo xtask census run [--dir <dir>] [--from <folder>] [--cli <exe>] [--jobs <n>] [--timeout <s>] [--force] [--no-data-plan] [--experimental-maps] [--as-of <RFC 3339>[<IANA zone>]]` runs every stage that needs no service on each, each stage in its own process with a time limit (default 180 s; one public workbook's plan needs more), planning under `--as-of` (default `2026-01-15T12:00:00Z[UTC]`) so that a worksheet that reads the clock is not counted as blocked; the assemble stage draws on the offline data plan the plan stage wrote (`assemble --data-plan`, as `run` does, so controls are wired as in a run; `--no-data-plan` draws without it; `--experimental-maps` plans and assembles behind the maps switch, to count what the map component draws and omits, never for a census compared with main's), and needs a supported Node first on PATH and current TypeScript builds; `cargo xtask census report [--dir <dir>]` writes `report.json` and `report.md`, which count saved dashboards that open with a query behind every worksheet (in `report.json` for each workbook too), and count wholly migrated workbooks by the same two definitions a batch prints (the app's worksheets, resolving each workbook again in process; every worksheet of the plan) with the causes that hold workbooks back and the one cause alone (it reads the assemble stage's placeholders and omissions: a census made before visual coverage has no omissions to read). The default directory is `.rayfin-migrate/census` in the home directory: it is shared, so use `--dir` for an output directory of your own and `--from` for the input folder. The report's Sample section says how the list was made. The list and the files name other people's work and never go into the repository: counts only |
| Oracle captures of the corpus | `cargo xtask corpus capture [--id <id>]` writes `corpus/captures/<id>.json` (gitignored; needs a browser and the network). Tests that compare with Tableau read them through `rfm_testkit::corpus::capture(id)`, which looks in `RFM_CAPTURE_DIR` first; they skip when a capture is absent and panic instead with `RFM_REQUIRE_CAPTURES=1`. A capture whose SHA-256 is not the one `corpus/captures.lock.toml` pins fails the test; `RFM_CAPTURE_OVERRIDE=1` lets an experiment go on (`CAPTURE NOT PINNED` on stderr), and a comparison made so is not the project's. Changing a sample's capture is a commit of its lock line: `cargo xtask corpus pin --id <id> --capture <file> --reason <why>`, or `corpus capture --id <id> --pin --reason <why>` (corpus/README.md, "The captures"). CI does not run captures. `cargo xtask corpus evidence [--id <id>] [--out-dir <dir>] [--pin --reason <why>]` captures the rendered evidence the same way, pinned the same way; keep it outside the repository. `fleet run corpus/fixture-eight.toml` runs the eight samples on the captures in `RFM_CAPTURE_DIR` and the rendered views in `RFM_EVIDENCE_DIR` (default: the capture directory), and refuses any sample whose files are not the pinned ones unless given `--capture-override` |
| Run the CLI | `cargo run -p rayfin-migrate -- inspect <workbook>`, `... extract <workbook> [--coverage]`, `... resolve <workbook> [--summary]`, `... layout <workbook> [--capture <capture>] [--summary]`, `... visual <workbook> [--capture <capture>] [--summary]`, `... calc parse <formula>`, `... oracle capture <view-url>`, `... oracle evidence <view-url> [--total-cells <n>] --out <file>` (what Tableau renders, read from the page: styled titles and text, legends, controls, axes and headers, mark colours, tooltips by hovering, a screenshot per sheet; with `--total-cells` the tooltips of up to n total cells per zone, which the totals gate reads; a document of its own beside the data capture; both stop at `--time-limit <seconds>`, 1200 by default, with exit code 4; `--whole-workbook` (Tableau Public) also opens, at its own listed address, every sheet the workbook lists, hidden ones included, that holds a worksheet no view has read yet, and merges them into one document, recording which view each sheet came from; `--time-limit` is then per view and `--workbook-time-limit` bounds them all, 3600 by default), `... oracle recount <evidence.json>` (recount mark and guide colours from the stored marks screenshots with the current rules, in place), `... gate g1 --oracle <capture> --scenario <id> --worksheet <name> --candidate <table> --map <mapping>`, `... gate rules` (the rules this program judges with: per gate whose verdict a truth row carries (G1, the tooltips, the filter domains) a digest of the gate's own source files, made at build time, and their print; a census writes them beside each workbook so that `fleet truth --stale` tells a row judged by another version of a gate), `... fabric stage <workbook.twbx>`, `... fabric model from-staging --staging-id <id> --name <model> --out <dir>`, `... fabric dax <model> --query <text>`, `... fabric items [--prefix <p>] [--manifest <toml>]... [--runs <dir>]...` (what the tool has put in the workspace: every item whose name its naming scheme produces, with what it belongs to, its age where the service gives one, a Spark session in progress, and whether a given manifest or run still names it; and the workspace's total against its 1,000 items, soft-deleted items still in the recycle bin counted, by type and listed with their expiry), `... fabric clean --prefix <p> [--older-than <n>d|h|m|s] [--dry-run] [--manifest <toml>]... [--runs <dir>]...` (deletes the tool's items under a prefix, never a lakehouse, an item a given manifest or run names, or one with a Spark session in progress; with `--older-than` an item of unknown age is kept; a model is deleted (models are never soft-deleted), any other live item deleted for good, which needs the Admin role, and the tool's soft-deleted items are purged from the recycle bin; run `--dry-run` first), `... migrate plan <workbook> [--out <dir>] [--as-of <RFC 3339>[<IANA zone>]]` (offline: what plans and what blocks, and each worksheet's query module, complete or partial; with `--out` also the plans, the queries and `conformance.json`, the states each module is checked under with the planner's query for each; `--as-of` is the reading of Tableau's clock, an instant and the Tableau site's time zone in brackets (`2026-01-15T12:00:00Z[UTC]`; an instant alone is refused), without which a worksheet that reads `TODAY()` or `NOW()` blocks), `... migrate data <workbook.twbx> --view-url <url> [--capture <capture>] [--evidence <file>] [--out <dir>] [--staging-id <id>] [--model-id <id>] [--no-stage] [--worksheet <name>] [--scenario <id>] [--deviation <rule>] [--templates render|renderOtherState|renderOtherVariant] [--domains] [--time-zone <IANA zone>]... [--keep-failed-notebooks] [--grouping-warn <n>] [--grouping-refuse <n>]` (the data path end to end against Tableau; needs Fabric. Each job notebook (stage, statistics, derive) is deleted for good when its job ends (`hardDelete`, which needs the workspace Admin role: a plain delete only moves a notebook to the recycle bin, where it keeps its slot for the retention period, so an identity without Admin fails the job by name instead), its source kept under `notebooks/`; `--keep-failed-notebooks` (also on `run` and `fleet run`) leaves a failed job's notebook in the workspace to debug it there, and the scorecard lists the items the run created, deleted and left. `--time-zone` is the Tableau site's zone the capture's instant is read in for `TODAY()` and `NOW()` (also on `run`, and `time_zones` in a fleet manifest's `[defaults]` or one workbook's entry); without one a worksheet that reads the clock blocks, and given several (a zone not yet decided) a worksheet whose plan differs between them is not evaluable, `clockZoneUndecided`; and one that fails at the capture's time while its plan differs a day before it (Tableau may serve a view computed that long before) is judged again on the plan of a day before: a pass there is a pass (the scorecard's `clockMatchedEarlier` names that reading, and the live checks hold the worksheet as `clockStale`, since the app reads the clock at the capture's time), a fail at both is a fail naming both times, and only when the earlier query cannot be judged is it not evaluable, `clockStale` (a pass at the capture's time is a pass). The zone must be the source server's: UTC for Tableau Public, the server's own zone for a Tableau Server. `--grouping-warn` and `--grouping-refuse` are the capacity's limits on the groups a query forms, counted from staging's statistics (`groupingMembers`: a warning above the first, by default 100,000, a refusal at the second, by default 10,000,000; see `docs/performance.md`, "Grouping members"). With `--evidence` (`oracle evidence --total-cells`, same scenarios as the capture) each planned total is gated against the tooltips of its total cells, beside G1 and never in it (`--deviation total-sums-marks` is its violation). With `--templates` each worksheet is planned once, in the saved state, and every scenario is queried with its module rendered for that scenario, or deliberately for another. With `--domains` each filter control's list is queried and compared with the one the capture holds (`oracle capture --domains`); a list that differs fails the command. Share a staging id, use your own model id, and rerun one worksheet while working on a rule: see `crates/plan/README.md`), `... assemble <workbook> --capture <capture> [--evidence <file>] --out <dir> [--data-plan <plan.json>] [--conformance <file>] [--live-model <model>] [--keep-app]` (emit the app, build it, render it with Tableau's data as fixtures, and run gates G6, G4b, G4a and G2 (formats, against the capture's formatted cells), and with Tableau's evidence capture (`--evidence`, default beside the capture) G4c; with a data plan also the `modules` gate, which runs the app's query modules in every conformance state, and G3 in fixture mode for each captured scenario, and with `--live-model` G3 on the deployed model; `--keep-app` gates the app as it is, after an edit; needs Node and a browser), `... run <workbook.twbx> --view-url <url> --out <dir> [--capture <capture>] [--deploy] [--fleet <checkout>] [--no-land] [--update-library] [--baseline <commit>] [--g5-runs <n>] [--g5-sign-in] [--g5-without-deploy] [--deps <dir>] [--cache <dir> | --no-cache] [--query-lane <file>] [--quiet-lane <file>] [--spark-lane <file>] [--time-zone <IANA zone>]... [--keep-failed-notebooks] [--fixture-only [--statistics <dir>]]` (everything: the data path, the app with generated queries, every gate in fixture and live mode, deploy, landing in a fleet checkout merged three ways with any hand edits, the scorecard and its page; needs Fabric, Node and a browser. `--time-zone` is as for `migrate data`: a live run of a workbook that reads `TODAY()` or `NOW()` needs it. Only with `--deploy` does it time the app (through the deployed connector) and Tableau's own series, which is reused from the cache for a week; without it G5 is not run, since nothing measured without a deployment binds (`--g5-without-deploy` times anyway). `--deps` links the app to an install shared between runs, made once; `--query-lane` is a lock file that runs sharing one identity hold while they query the model, so that only one of them sends queries at a time; `--quiet-lane` is a lock file that a timed series (Tableau's, G5's) holds alone and the steps that load the machine (installs, builds, browsers, the deploy) hold shared, so that no run is timed beside another's build; a provisional scorecard is written after every step; `--g5-sign-in` opens a browser window for a person to sign in to the deployed site once, which is what makes G5 evaluable. With `--fleet` it reads the app's accepted deviations from the fleet's `main`, also with `--no-land`, which then lands nothing. `--fixture-only` (needs `--capture`) runs only what needs no Fabric: the data planned on this machine from the capture, the app generated, built and gated on fixtures (G6, G2, the modules gate, G4a, G4b, G4c, G3); no workspace is read and no token fetched, G0, G1, the domains and every live gate are not run, and the run never passes; the data is planned on synthetic names without statistics, or with `--statistics <dir>` on the staged copy an earlier run of the data path on Fabric left (`<dir>/data/staged-copy.json`, written by every run that stages or computes statistics), its names and statistics with the rules that read statistics on, so that the same worksheets are planned as on Fabric; a copy this build would not plan on (other extracts, another staging program, statistics of another staging run or by another statistics program) fails the data step with the reason, and the scorecard records the basis (`fixturePlan`). Exit 0: passed; 3: passed with accepted deviations; 1: failed), `... fleet run <manifest.toml> --out <dir> [--jobs <n>] [--only <ids>] [--force] [--rerun-failed] [--summary-only] [--g5-without-deploy | --deploy] [--compare <portfolio.json>] [--no-capture] [--deps <dir>] [--spark-lane <file>] [--keep-failed-notebooks] [--no-room-check] [--capture-lanes <1|2>] [--packages <dir>] [--fixture-only [--statistics <dir>] [--base <dir>] [--json <file>]]` (the batch run: first it counts the models and apps it would create against the workspace's 1,000 items, soft-deleted ones included, and refuses to start without room (`--no-room-check` skips that); `run --no-land` for each workbook of a manifest, at most 4 at once, sharing one install of dependencies (`<out>/deps`, or `--deps` for one store shared by every batch on the machine), one query lane (`<out>/state/query.lock`: held alone only by a timed series through the validation endpoint; every other query step holds it shared, and the request quota per identity keeps the limit), one quiet lane (`<out>/state/quiet.lock`: a timed series runs alone on the machine) and one Spark lane (`<out>/state/spark.lock`, or `--spark-lane` for one file shared by every batch on the capacity: one workbook stages, derives or computes statistics at a time), resuming where it stopped. A capture or evidence file the manifest names and that is missing is taken by the batch itself, paced, on two lanes of its own (`--capture-lanes`: never more than two calls to Tableau Public at once; the first takes every data capture, then rendered views), reused when its stamp matches the workbook and view, and a refusal stops the captures and says so; a run starts on its data capture and waits for its rendered view only at the gates that read it; `--no-capture` takes none. `--packages` names the built checkout every run generates with (a wave should not read a checkout that is rebuilt while it runs); each scorecard records the commit the binary was built from and the packages it used. Then one portfolio summary as JSON on stdout and `portfolio.html`, **whose first output is the truth table**: of the worksheets the tool calls ready, how many pass G1, fail, were refused by Fabric, were not judged and were blocked at run, per workbook and in total, with causes (it judges the saved state), the worksheets blocked at plan counted apart, and `truth.json` beside it, one row per worksheet with its reason and detail, how its query failed (`refused` by a guard, `queryTimedOut`, `queryMemoryLimit` for Fabric's memory limit, with the query's size and aggregate calls, `queryError`, `wrongValues`), whether it reads the clock and when it was captured, with a fused query's failure deciding the verdict of a worksheet it serves when its own G1 passed, without changing its G1; then wholly migrated, in three named lines (the app's worksheets, defined once in `rfm_ir::reach`; every worksheet of the plan; and proven, every app worksheet also passing G1) with the one cause that holds a workbook back when there is one; then the worksheets in classes: passing, passing with states unserved by name (by cause), not evaluated (by cause), passing with accepted deviations, failing; the clock's zone is the manifest's `time_zones` (`[defaults]`, or one workbook's entry), passed to each run as `--time-zone`; an entry with `control = true` (a sample run beside the portfolio to check the tool) is run and listed as `(control)` but counted apart, in a truth table of the controls under the portfolio's and not in wholly migrated; `--deploy` deploys each app and checks its connector, so that G5 judges; `--compare` lists every outcome and failed check that differs from an earlier batch's portfolio and counts the worksheets that moved between classes (with `--only`, of those workbooks only); `--summary-only` starts nothing and rebuilds the summary from the last runs; exit 0, 3 or 1 as for `run`, over the portfolio. `--fixture-only` runs each workbook as `run --fixture-only` with the captures the manifest names (none is taken; no room check, no token; `--statistics` names an earlier batch's `--out` or a directory with one `<id>` directory per workbook, whose staged copies each run plans on), writes the portfolio as usual, then tallies the fixture gates and what each workbook's data was planned on, and says that G1 and the live gates were not run; with `--base <an earlier fixture-only --out>` it lists per workbook each fixture gate whose outcome changed and each failed check gained and lost (also `fixture-comparison.md` in `--out`, and JSON with `--json`), and exits 1 when a fixture gate got worse, else 5 when a run did not finish or a workbook could not be compared, else 0: the check for a change to how marks are drawn, CONTRIBUTING.md), `... fleet organize <dir> --out <dir> [--inventory <file>] [--jobs <n>] [--timeout <s>] [--as-of <RFC 3339>[<IANA zone>]] [--wave-workbooks <n>] [--wave-worksheets <n>] [--lakehouse <name>] [--staging-prefix <p>] [--model-prefix <p>] [--captures <dir>] [--share-models] [--force] [--resample <n> --from <dir>]` (offline, no Fabric or Tableau: profile every workbook of a directory, each in a process of its own with a time limit, cached by content; then one report (`organize.json`, `organize.html`) of exact copies, near-duplicate families, data clusters and what sharing saves, the pattern index with its coverage curve, and a wave plan whose waves are manifests for `fleet run` (`waves/wave-NN.toml`), complete when the inventory gives each workbook its published `view` and the options give the lakehouse, prefixes and captures; workbooks of a wave that share data are named as sharing one staged copy and one model, given those ids and a `[[model]]` listing every workbook of the data cluster with `--share-models` (which `fleet run` refuses until it builds a shared model). The page says first which clock (`--as-of`) the plans were made under, or that none was and what that blocks. The inventory (`<dir>/inventory.json`, made from the files when absent) is the format a site crawl will also write; its files are relative to `<dir>`. `--resample` fabricates entries from an earlier output to measure scale; its counts mean nothing. Never put a report on real workbooks in the repository: counts, shapes and rules only), `... fleet profile <workbook>` (a workbook's fingerprints, without generating), `... fleet index <checkout> [--workbooks <dir>]` (the pattern index over a fleet's catalog and the ranked clusters; an entry whose fingerprints were written under another scheme or vocabulary is set aside and said so, or profiled again from its workbook when `--workbooks` holds it, matched by content digest), `... fleet truth <truth.json> --fill <root> --out <file> [--census <tool>=<census runs>]... | --stale <census runs> [--captures <dir>]...` (what each truth row was judged on: its query and model as a census of its tool plans them, its drawn layer, its capture and the rules of the gates that judged it; then the rows a census of main would judge on something else or cannot tell, by workbook, largest ready count first: the rerun list after a merge; see `docs/spikes/waves.md`, "Stale rows"), `... fleet decide` (record a decision on a cluster), `... fleet propose <checkout> ...` (write a promotion proposal for a cluster into the fleet: its instances, what varies, two instances' code side by side), `... fleet library <checkout> --to registry --package @<owner>/<name> | --to copy` (convert a fleet between a copy of the component library and a pinned version of the published package, on the branch `upgrade/library`; generated code is the same text in both modes; registry mode is not yet available, because the package is not published), `... fleet affected <checkout> --library <from>..<to> [--manifest <file> --out <file>]` (the apps a change to the library affects, and the subset of a batch manifest that re-gates exactly them), `... fleet upgrade <checkout> [--base <rev>] [--keep-library] [--no-checks] [--out <dir>]` (bring a fleet created by an earlier version of the tool to the current template: its shared files merged three ways on the branch `upgrade/fleet`, its catalog entries rewritten in the current format, its library copy updated in a commit of its own; a second run changes nothing; exit 1 when a conflict is left), `... repair list <run dir | app dir>` (every residual item of a run or an assembled app, grouped by cause: its gate and check, its subjects by chart shape, the files and emitted tests the source map names for them, the gates that re-check it and whether the blocker page says it can be fixed in the app; `docs/repair-and-learning.md`), `... repair brief <run dir | app dir> --item <id> [--redact] [--workbook <file>] [--capture <capture>] [--evidence <file>]` (one item's bounded brief, in Markdown: what differs, at most 20 rows, the files and tests, the library's rule for that kind of difference, the blocker page's row, what not to edit and the command that re-checks it; `--redact` replaces the workbook's values; with `--workbook` a query item's brief shows the worksheet's definition; `--capture` and `--evidence`, checked by their SHA-256 against the run's, are named in the check command; `docs/user/finishing-with-an-agent.md`), `... repair check <run dir | app dir> --item <id> [--capture <capture>] [--evidence <file>] [--model <name or id>] [--workspace <id>]` (judge one item again after the app was edited: generates the app afresh beside it to tell the edits apart, refuses an edit the brief forbids, runs G6, G2 and G4a, G4b and G4c in fixture mode on the pages the edited files reach (by the source map; a shared or unlisted file reaches every page), and for a query item runs the module's DAX once on the model for G1, holding a query written by hand to the columns its fields carry; prints JSON, also `repair/<item>/check.json`, with each subject's outcome, tallies per chart shape, what passes now and any regression; exit 0 when the item passes and nothing that passed before fails, 1 when not, 5 when it could not be judged, for example with no sign-in to the model), `... licences [--full]` (the bundled third-party data, its licence, whether a credit is required and where it is shown, read from the licence files beside the data; `--full` adds the files themselves), `... sources` (the sources the tool knows: for each, its status, the extensions and the leading bytes its files are recognised by, its diagnostic areas and its page. A command that reads a workbook, given a file of another of these sources, refuses it by name before it does anything else and points at that page; given a file no source claims, it adds one line to its own error saying which sources there are), `... access inventory <package.accdt> [--summary]` (the objects, coverage and diagnostics of Microsoft Access template packages as JSON; `--summary` prints counts and codes without object names or SQL; an `.accdb` or `.mdb` file is refused with what to do), `... access data <bundle> --out <dir> [--summary]` (write a SQL database project offline and check its rows against the export; no Fabric deployment) |
| Power BI inventory | `cargo run -p rayfin-migrate -- power-bi inventory <path> [--summary]` prints the enhanced PBIR inventory as JSON; `--summary` prints counts and codes without names, paths or report text. See [Power BI reports](docs/sources/power-bi.md#current-offline-reader). |
| Power BI assembly input | `cargo run -p rayfin-migrate -- power-bi app-input <path> --out <new-file> [--summary]` writes assembly input for supported pages offline. No query is run and nothing is compared with Power BI. `--summary` prints counts and codes; the output file remains as sensitive as the report. |
| Power BI report card | `cargo run -p rayfin-migrate -- power-bi run <project> --out <dir> [--capture <file>]` writes the declared scope and evidence coverage offline. A finished offline card exits 5 (`notFullyCompared`). The [guide](docs/sources/power-bi.md#report-scorecard) describes the opt-in, Windows-only comparison and its limits. |
| Live oracle tests | `cargo test -p rfm-validate -p rayfin-migrate -- --ignored --test-threads=1` (needs Edge, Chrome or Chromium and network access to the published samples; not run in CI) |
| Live Fabric tests | Set `RFM_FABRIC_WORKSPACE_ID`, then `cargo test -p rfm-fabric --test live -- --ignored --test-threads=1` (needs a signed-in Azure CLI or `RFM_FABRIC_TOKEN` and `RFM_ONELAKE_TOKEN`, and a workspace on a running capacity; not run in CI) |
| Review snapshots | `cargo insta review` (with `cargo-insta` installed), or `INSTA_UPDATE=always cargo test` and review the diff |
| TypeScript packages | `npm ci`, then `npm run typecheck`, `npm run lint`, `npm test`, `npm run build` (from the repository root). **A change to what `packages/kit` exports must be recorded**: `npm run surface -w @rayfin-migrate/kit` rewrites `packages/kit/surface.json`, and a kit test fails until it is run; a removal needs a major version. `run` and `assemble` refuse a build of `packages/kit` or `packages/assembler` that does not match its source, and say which file changed: rebuild with `npm run build -w @rayfin-migrate/<package>` after changing either, and after any rebase or pull that changes them |

CI (`.github/workflows/ci.yml`) runs format, lint, corpus fetch and tests with the corpus
required, and the TypeScript checks in a second job. Run the same locally before opening a pull
request.

After `cargo fmt --all --check`, run the two CI checks for files it does not reach:

```powershell
rustfmt --check --edition 2024 crates/cli/src/power_bi/report.rs crates/cli/src/power_bi/tests.rs
rustfmt --check --edition 2024 crates/cli/src/power_bi/report/tests/bracket.rs
```

TypeScript dependencies are pinned to exact versions. The lockfile must not name a registry
(`.npmrc` sets `omit-lockfile-registry-resolved`), so that it installs from the public registry in
CI and from any mirror elsewhere.

Node 22.22.2 or later in the 22 line, or 24.15.0 or later in the 24 line (`.node-version` says 24).
Node 23, 25 and 26 are refused under `engine-strict`, because the Rayfin CLI does not accept them.
The example apps' `rayfin.yml` files read environment variables for their semantic model
(`SKELETON_MODEL_WORKSPACE_ID` and `SKELETON_MODEL_ID`; `GOLDEN_ORDERS_MODEL_WORKSPACE_ID` and
`GOLDEN_ORDERS_MODEL_ID`); set them (placeholders are enough for a build, as CI does) or every
`rayfin` step fails.

Debug builds keep line tables only (`[profile.dev]` in the workspace's `Cargo.toml`): a panic's
backtrace has file and line, a debugger has no variables. A test build of the workspace is about
7 GB of `target` that way and 16 GB with full debug information. `target` still grows with every
rebase, because cargo keeps the superseded binaries: run `cargo clean` when it passes 40 GB.

## 3. Determinism

The same input and the same tool version must produce byte-identical output, on every platform.

- Never let `HashMap` or `HashSet` iteration order reach output. Use `BTreeMap`/`BTreeSet`, an
  insertion-ordered map such as `IndexMap`, or sort explicitly before emitting.
- No timestamps, random values, process ids, absolute paths, user names or host names in
  generated artifacts. Paths in output are relative to a stated root and use `/`.
- Sort with a total, documented order (see `Diagnostics`, which keeps itself sorted).
- Write text with `\n` line endings and UTF-8, regardless of the platform.
- Identify inputs by content where possible: `rfm_tableau::content_sha256` ignores archive
  metadata that changes between downloads of the same workbook.
- Snapshot tests catch accidental changes; treat any unexpected snapshot diff as a bug.

## 4. Nothing is dropped silently

Every construct in an input is handled, or explicitly ignored with a recorded reason, or
reported as a `Diagnostic`. Never guess.

- A diagnostic has a stable code (`DiagnosticCode`, for example `TWB0001`: 3-4 uppercase letters
  for the area, then 4 digits), a severity, an optional `SupportLevel`, the `NodeId` and
  `SourceLocation` it concerns, and a message. Codes are never reused for a different meaning.
- An area belongs to one source, which declares it in its entry in `rfm_ir::source`. A test
  fails when a code's area is declared by no source, or by two.
- Report what achieved `approximate` or `unsupported` support, so that the gap is visible.
- Unknown elements and attributes are diagnostics too, not just the known-unsupported ones.

## 5. Errors and panics

- Library crates return typed errors defined with `thiserror`. Mark public error enums
  `#[non_exhaustive]`. `anyhow` is only for the binary and `xtask`.
- Malformed input must never panic: it produces an error or a diagnostic. Inputs are untrusted;
  bound sizes and counts (see `rfm_tableau::Limits`).
- No `unwrap` or `expect` outside tests (the `clippy::unwrap_used` and `clippy::expect_used`
  lints enforce this; `clippy.toml` exempts tests). The exception is a documented invariant:
  add a local `#[allow(clippy::expect_used, reason = "...")]` and say why it cannot fail.
- No `unsafe` code; the workspace forbids it (`unsafe_code = "forbid"`).

## 6. Tests

- Every behaviour has a unit test. Bug fixes come with a test that fails without the fix.
- Snapshot tests use `insta`. Snapshots are committed, reviewed like code and stored with LF line
  endings. In CI, a mismatched snapshot fails the build.
- The JSON Schemas of `rfm-ir` types are contracts with the TypeScript packages and are
  snapshot-tested. Changing one is an interface change: say so in the pull request.
- Corpus tests (the tests on the Tableau samples) use `rfm_testkit::corpus::workbook(id)` or
  `corpus::all()`. These return nothing when a workbook is missing, so the test must skip
  cleanly; they write a `SKIPPED corpus test` line to stderr past the harness's capture, so the
  skip shows even in a passing run, and do not print a note of their own. With
  `RFM_REQUIRE_CORPUS=1` they panic instead, so CI can never skip. A test on another source's
  sample uses `rfm_testkit::samples::sample(source, id)` or `samples::all(source)`, which skip
  with the same line and fail under the same variable.
- Fixtures committed to the repository are synthetic. Build them in code (a Tableau workbook with
  `rfm_testkit::TwbxBuilder` and `workbook_xml`), or write minimal hand-made files. Another source
  builds its fixtures the same way
  ([docs/sources/README.md](docs/sources/README.md#fixtures-and-samples)).
- A change to how marks are drawn (the kit's drawing code, the probe, the assembler's sheet
  output) is shown on the samples without Fabric before and after it:
  `rayfin-migrate fleet run <manifest> --fixture-only --out <after> --base <before>`, its summary
  line quoted in the pull request (CONTRIBUTING.md, "The rule"). Unit tests of a drawing do not see
  what the probe reads from the page; this does, with no workspace, in about 20 minutes for the
  eight samples at `--jobs 2`.
- Integration tests and test helpers that need `unwrap`/`expect` outside `#[test]` functions
  start with `#![allow(clippy::unwrap_used, clippy::expect_used, reason = "...")]`.

## 7. Data boundaries

Never commit:

- third-party files of a source (workbooks, reports, databases), or anything extracted from them:
  formulas, query or code text, field, sheet, table or other object names, data, images,
  screenshots (one exception, for the paths and digests of an admitted Power BI sample, is at the
  end of this section);
- names or data of any organisation whose files are migrated;
- secrets, tokens, credentials or connection strings;
- anything not public about Microsoft, Tableau or Salesforce products, or about any other product
  the tool reads: internal hosts, feeds, source code, people or plans.

An invented connection string or path is not one of these, in one place: a synthetic fixture
whose test shows that such a value never leaves the reader (it reaches no inventory, diagnostic,
log or error). The value is made up for the fixture: it names no real host, account, share or
file, carries no credential, and resolves to nothing. The README beside the fixture lists each
such value and says that it is invented. A value from a real file with parts of it changed is
not invented, and a fixture whose test is about anything else holds none.

The corpus is fetched by URL from public pages and gitignored (`corpus/workbooks/`).
`corpus/manifest.toml` carries the attribution of the 8 public samples of the Tableau source
(title, author's public handle, source and download URLs); it is the one tracked file allowed to
name them, and everywhere else a sample is referred to by its corpus id (`lod`, `window`,
`crunch`, `drill`, `hr`, `kpi`, `seattle`, `twoeras`). When a test needs a construct seen in a
corpus workbook, reproduce it synthetically rather than copying it. Another source's samples
follow the same rule, in a manifest of their own that also carries each sample's licence or terms
([docs/sources/README.md](docs/sources/README.md#fixtures-and-samples)). Besides its manifest, a
source's own page (`docs/sources/<source>.md`) may name a sample that the source's vendor
publishes as a template or an example, with its terms and the page it is fetched from. There is
one exception, for a sample that the live Power BI comparison admits. The vendor itself must
publish the sample as a template or an example; the files that the manifest fetches may be a
conversion of it that someone else publishes. The manifest entry must name the licence and
link its text, and that licence must allow changed copies to be published, as MIT does. The code
that admits the sample, its pin table and their tests may then name its project file, its project
folders and the files they pin, and hold the digests of those files. The same holds for the one
Power BI base theme that the project refers to and the service returns with it. The code, the
table and the tests hold no byte of a file, no data, no field, measure or table name, no formula
or query text, and no picture. The identifiers that Power BI gave to pages and visuals may stand
in a path. A path that shows a name its author gave to something inside the sample may not: a
table's TMDL file, for one, has the table's name. The exception covers one project, Revenue
Opportunities, from the sample `ripbi`; another is added to this sentence before it is admitted.
Nothing else in the tree names a sample, and nothing anywhere states any other name or a value
from inside one.

## 8. CLI contract

- stdout carries machine-readable JSON only (pretty-printed, one document, trailing newline).
- stderr carries everything for humans: progress, warnings, errors (`error: ...`).
- The exit code is non-zero on failure: 1 for a failed command, 2 for invalid usage. `run` and `fleet run` also exit 3 when they passed only with accepted deviations, and 5 when there is no unaccepted failure but a gate on how the app looks or behaves was left unevaluated. This can be for lack of an input, or because the live checks omit generated coordinate numbers on an eligible outline-only fill by rule; there is no input to supply for that hold. The offline `power-bi run` produces `notFullyCompared` (exit 5) without querying. A single report comparison exits 1 on failure. With nonempty scope, a substantive match for every in-scope visual, and no missing page, it exits 5 (`passedNotFullyEvaluated`, because other gates did not run). Without a failure, empty scope, missing pages and missing or non-substantive matches also exit 5 (`notFullyCompared`). Neither result passes. The oracle's timeout remains exit 4.
  The three published IDs opt into the Windows-only Power BI comparison for one of the two pinned projects named in the Power BI guide; they do not enable comparison of other reports.
- JSON field names are `camelCase`. Absent optional fields are omitted, not `null`.

## 9. Serialization conventions

- Types that cross the process boundary derive `Serialize`, `Deserialize` and
  `schemars::JsonSchema`, and use `#[serde(rename_all = "camelCase")]`.
- Optional fields use `#[serde(default, skip_serializing_if = "Option::is_none")]`.
- Enums serialize as camelCase strings. Identifiers (`NodeId`, `DiagnosticCode`) serialize as
  plain strings and validate on deserialization.

## 10. Workflow

- Work happens on a branch (in its own git worktree when several agents work at once) and lands
  through a pull request. Anyone but the maintainer opens it from a fork, or, as a collaborator
  with write access, from a branch under `contrib/` in the repository (`contrib/<topic>`). `main`
  and every other branch are the maintainer's.
- The maintainer lands a pull request's own commit after an agent that did not write it has read
  it. No one else writes to `main`.
- An agent commits only where the person directing it says to, never pushes to `main` and never
  rewrites published history.
- Stay within the area you were given.
- Commits an agent wrote carry a `Co-authored-by` trailer, for example
  `Co-authored-by: Copilot <223556219+Copilot@users.noreply.github.com>`.
- Text files use LF line endings in the repository and in checkouts (`.gitattributes`).

## 11. Style

- Every public item is documented (the `missing_docs` lint enforces it). Document errors under
  `# Errors` and panics under `# Panics`.
- Comments explain why, not what.
- Keep dependencies few and well known. Declare each once in `[workspace.dependencies]` with a
  full version and minimal features, and use `{ workspace = true }` in crates. No async runtime
  without a design discussion.
- Formatting is `rustfmt` with `max_width = 100`; clippy warnings are errors in CI.
