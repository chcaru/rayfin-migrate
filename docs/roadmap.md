# Roadmap

What sources the tool reads and what supporting one means; then, for the Tableau source, what v1 covers, how v1 is judged, the phases that get there, and the risks. The design is in [architecture.md](architecture.md); the gates referred to here (G0 to G6) are defined in [validation.md](validation.md#gates).

Terms:

- The **corpus** is the 8 public sample workbooks described in [evidence.md](evidence.md#the-sample-workbooks).
- A **gate** is a pass/fail check with a numeric diff against the **oracle**: the source's own output, read by a script (for the Tableau source, Tableau driven by script).
- A **scenario** is one fully specified dashboard state.
- A **fleet repo** is a GitHub repository that holds generated apps; the **catalog** is its set of files, one per source workbook, that track state, location, versions, gates and drift.
- A **deviation** is a documented, accepted difference from the original; a **residual** is an item left to the repair agent or a person.
- A **source** is a kind of file or artifact the tool reads and migrates to a Fabric app: a report format, or a data application (an application that owns its data, such as a desktop database). A **front end** is the part of the tool that reads one source and produces what the rest of the tool works from.

## Sources

The tool's purpose is general: a report or a data application goes in, and a full-code Fabric app comes out with proof against the source. Every source shares the method: every object accounted for, a deterministic conversion, the source's own output as the reference, and the exact residue handed on. For a report, the app comes with staged data, a semantic model and one query per visual; each source states its target and its gates in its proposal. The source the tool reads is a replaceable part ([architecture](architecture.md#3-pipeline-overview)). How one is added is in [sources/README.md](sources/README.md).

| Source | Where it stands |
|---|---|
| Tableau workbooks | Supported. The first source, and the only one that works. Its measured state, with definitions, date and commit, is in the [README's Status](../README.md#status); its limits are in [user/limits.md](user/limits.md); where its parts live is in [sources/tableau.md](sources/tableau.md). Everything from [v1 scope](#v1-scope) to the end of this document is about this source |
| Power BI reports | In progress: the tool reads enhanced PBIR reports and local TMDL models, writes assembly input for supported pages, and writes offline report scorecards with `power-bi run`. No value comparison or end-to-end migration ([Power BI source](sources/power-bi.md)). |
| Access databases | In progress. The first data application. Offline commands read a database's parts and forms from its template and write its tables and rows as a SQL database project from an export. The Access commands deploy nothing, and no generated page reads that project's tables yet. The plan, slice by slice, with what was measured for it, is [sources/access.md](sources/access.md) |

### What supporting a source means

A source is supported when all three of these exist for it, and its numbers are in the README's Status. Until then it is proposed, planned or in progress, never supported ([what each state means](sources/README.md#status-words)).

1. **A census** over a public set of that source's files whose terms allow it: per file and per object (for a report, per visual), what converts and what blocks, by name, run offline. Counts only; no file or anything taken from one enters the repository.
2. **A value gate against the source's own output**: the oracle, the source's own output read by a script, is the reference for every value the app shows. An object that could not be judged is counted as such, never as a pass.
3. **The gates on what the app shows and does.** For a report these are the same visual gates as every other report source (G2 to G6 in [validation.md](validation.md#gates)): formats, interactions, bindings, layout and rendering, speed, code health. A source of another kind states in its proposal, gate by gate, which of them apply as they are, what each of the others becomes for its objects, and which gates it adds. A source may need its own capture for them; it does not get weaker gates: a gate that applies, applies in full; one that does not is named with the reason; one that replaces another has a reference that does not depend on the tool's reading of the file.

### Power BI reports: stages

Each stage has the evidence that would show it is done. There are no dates. The stages and their reasoning are in the [proposal](sources/power-bi.md); the stages every source goes through, of which these are one case, are in [sources/README.md](sources/README.md#the-stages).

| Stage | Work | What would prove it |
|---|---|---|
| 1. A general assembly input | The document the assembler reads (`rfm_ir::app`) describes pages, visuals, field roles and interactions without requiring Tableau's terms. The Tableau front end keeps producing it | The generated apps of the golden workbook and the 8 Tableau samples are unchanged, or each change is explained; the Tableau census and value gate give the same counts |
| 2. A reader and an offline census | Read a report saved as files (the report definition and its model as TMDL) into a typed form, accounting for every element: read, ignored with a reason, or a diagnostic | On a public set of reports, nothing is dropped silently; a census report counts visual types, features and blockers |
| 3. An oracle | Read, by script, what Power BI shows for each visual of a published report: values, formatted strings, positions | Two captures of the same report agree; a visual that cannot be read is a recorded failure, never an empty table |
| 4. The first slice | One report page of common visuals, end to end, on a semantic model the contributor owns: read, generate, build, query, gate | G1 against Power BI for every visual on the page, G4b and G6, with the evidence listed in the [proposal](sources/power-bi.md#what-a-contribution-to-it-must-show) |
| 5. Interactions and the visual gates | Slicers and cross-filtering, then G2, G3, G4a, G4c and G5 against Power BI | Each gate is evaluated on the slice's report and others, with every failure named |
| 6. Supported | The three conditions [above](#what-supporting-a-source-means) | The census and gate results are published in the README's Status |

## v1 scope

**v1 = the 8 Tableau samples end to end.** v1, its milestone criteria, the phases and the risks below are all about the Tableau source; a second source has its own stages ([above](#power-bi-reports-stages)).

| Area | In v1 | Documented deviation or residual in v1 |
|---|---|---|
| Data | Hyper extracts, joins, logical relationships, data source filters, groups, bins, hierarchies | Published data sources, live connections, custom SQL, blending, user-based filters (none in the corpus; Phase 5) |
| Calcs | The 33 functions the corpus's reachable calcs use; FIXED, INCLUDE, EXCLUDE and table-scoped level-of-detail expressions, including nested; window, running, index, rank, percent of total; all parameter uses in [Calculations and queries](architecture.md#parameters) | Domain completion; external scripts; any function outside the table goes to Repair |
| Charts | Bar, line, area, circle, square, text, pie, Gantt, shape, Automatic; multi-pane and dual axis; Measure Names and Values; reference lines; legends; tooltips; number and date formats | Viz-in-tooltip (text only); annotations (best effort); label overlap and tick choice; Tableau's own fonts (a measured open substitute is bundled) |
| Maps | Behind `--experimental-maps`: point maps and filled maps placed from bundled open place lists and outlines (countries, first-level regions, US counties and metro areas; points also for cities and US postal codes); `MAKEPOINT` | No tile basemap; custom territories; outlines at other levels (postal codes, congressional districts); spatial files; `MAKELINE` and other spatial calculations |
| Dashboards | Fixed and automatic sizing; worksheet, text, image, legend, filter control, parameter control and button zones; navigation; show and hide | Device-specific layouts (desktop layout only); download buttons; stories as simple step navigation |
| Actions | Filter, parameter, set, URL | Highlight actions (none in the corpus) |

## Accepted report versus milestone

Two different things are measured, and they must not be confused:

- **A report is accepted** when it meets D11: every gate passes, or a named reviewer has accepted each remaining failure as a recorded deviation.
- **The v1 milestone** measures the transpiler across the corpus. A milestone can be met while individual reports still have open items.

## v1 milestone criteria

Proposed in the design; to be confirmed after Phase 1. These are targets, not results: none is claimed as met unless the [README](../README.md#status) says so.

1. The inventory of worksheets and scenarios is frozen before the run. A state that could not be captured counts as a failure, not as absent.
2. Every construct in the 8 workbooks is accounted for: compiled, deviation or residual. No silent drops.
3. G0 passes for all 8.
4. G1 passes with zero tokens for at least 90% of worksheet-scenario cells across the corpus, and at least 98% after bounded Repair. Results are reported per workbook as well, and no workbook may be below 75% with zero tokens. Every failing cell is listed with its cause.
5. G2, G3, G4a and G4b each report a pass rate per workbook with every failure listed.
6. G5: for all 8, load and every captured interaction scenario are no slower than Tableau's measured median, warm, on the capacity used. Cold times are reported. A scenario where the platform's request time alone exceeds Tableau's time is reported separately with the measured time, because the tool cannot change it.
7. Every generated query is within its engine-time budget, or listed.
8. G6 passes for all 8: each generated project type-checks, lints, builds and passes its own tests. The share of sheets on each library layer is reported, with the raw-spec primitive at 15% or less.
9. **Change exercises.** On three of the generated apps, an agent using only the skills in the project makes three scripted changes: add a chart on an existing query, change a measure, add a filter control. Each must build, keep the gates green for everything it did not touch, and be reported with its token cost. This is the test of whether the output can evolve.
10. Tokens per report reported, with median and p95, against a baseline for hand migration of the same workbooks (no baseline has been measured).
11. Human review time at most 30 minutes per workbook, measured.
12. At least 6 of the 8 reports are accepted in the D11 sense.
13. **Source tracking.** Every generated app arrived through a pull request with its gate results attached, and the catalog alone reproduces the state, location and versions of all 8.
14. **Incremental reuse.** Generate four workbooks. Promote at least three patterns the index found (a sheet composite, a zone-group composite, a query helper). Then show that the other four workbooks use them directly, and that the first four adopt them through codemod pull requests with their gates still green.

`twoeras` is the hardest sample: published only as a story, with spatial calculations and a heavily designed layout. Expect it to finish with the most deviations.

## Phases

Sequenced by exit criteria, not dates. No date follows from this document.

**Where the work stands.** The measured status, with its definitions, date and commit, is in the
[README](../README.md#status); what the tool does not do yet is in
[user/limits.md](user/limits.md); what comes next, and what is needed from a user of the tool, is
in [user/plan.md](user/plan.md). In the terms of the phases below:

- One command (`rayfin-migrate run`) takes a public workbook with an extract from the file to a
  gated, optionally deployed app landed in a fleet checkout with a catalog entry and a scorecard,
  with no one in the loop and no language-model tokens; `fleet run` does it for a manifest of
  workbooks and writes one portfolio summary ([record](spikes/batch-run.md)). Landing again merges
  three ways with the edits made since ([record](spikes/fleet-regeneration.md)).
- On the 8 samples, of the 100 worksheets the tool calls ready, 93 return what Tableau shows, 0
  are wrong and 7 are not judged; no sample yet passes every gate: the numbers and the structure
  are right, the look is close and not yet identical, and every remaining difference is named.
- **Speed** (Phase 1's exit). On a deployed sample dashboard of 19 sheets the app loaded in 1.7 s
  cold and 1.3 s warm. The first load after an idle pause can take several seconds (observed),
  so gate G5 fails on it. Speed has not been measured across many apps.
- The fleet checkout is local: pushing it and opening a pull request is a manual step.
- Not built: signed-in capture from Tableau Server or Cloud, data that is not an extract inside
  the workbook, row-level security and user filters, and the bounded repair step of Phase 4
  ([user/limits.md](user/limits.md)).

| Phase | Work | Exit |
|---|---|---|
| **0. Environment and spikes** | A Fabric workspace and capacity. A Tableau Cloud developer site for the story-only workbook and for testing the REST and connected-app routes. Repo scaffold: the tool repo and a fleet repo for the samples. The five spikes below | Each spike is go or switched to its fallback; the connector floor is known |
| **1. Walking skeleton** | The LOD workbook (3 worksheets, 4 calcs) through every stage, each as thin as possible: extract, stage with derived columns, model, queries, visual plans, assembler and the first library components, build, G0, G1, G4a, G4b, G5 against Tableau, G6, deploy, HTML scorecard. The app arrives in the fleet repo as a pull request with a catalog entry and its fingerprints. This also settles the level-of-detail rules in [Calculations and queries](architecture.md#6-calculations-and-queries) and the shape of the generated code, which is reviewed for idiom before it is multiplied | One command, zero tokens, gates green including speed, app live, pull request merged, generated code approved |
| **2. Data semantics** | Full calc grammar for the corpus; the Spark SQL emitter for static row-level calcs and static FIXED; parameters; computed dimensions, including several on one sheet; the filter stages; level-of-detail; table calcs; relationships; scenario plans; G1 and G3 for parameters and controls on all 8; every query form benchmarked, including on a table of 100M rows or more | Milestone criterion 4's zero-token figure; residuals classified; every query within budget or listed |
| **3. Visuals and interactions** | The component library across the corpus: chart grammar, composites and their matchers, text tables, maps, legends, tooltips, formats, layout, controls, actions; query fusion and the data layer; generated tests; the pattern index over all 8 at every level in [Reuse](architecture.md#11-reuse) (worksheet and calculation levels built, with a ranked backlog and persisted decisions); G2, G3 for actions, G4a, G4b, G5, G6 | All 8 build and render from generated source; gate results per workbook; G5 against Tableau for every scenario; a ranked list of promotion candidates |
| **4. Repair, learning, workbench** | Bounded Repair as commits (designed, not built), regeneration by merge and template updates for existing fleets (built), Learn loop for rules and components with promotion proposals and codemod adoption, the registry tiers, change exercises; desktop workbench with Review and Chat; migration reduced to "run the tool, handle what it flags" | **v1.** |
| **5. A first pilot on a real portfolio** | Organize on the portfolio's Tableau site; fleet repos and registry in the portfolio owner's GitHub organization; published data sources, live connections, production source binding, user-based filters; wave plan; batch runs; aggregate tables for very large facts where G5 requires them | Automation rate and speed on the pilot set, measured against that Tableau site; reuse rate reported per wave |
| **6. Sharing** | The code is MIT-licensed ([LICENSE](../LICENSE), [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md)). The repository is public, with the conformance corpus fetched by URL (sample workbooks belong to their authors) and documents for users and contributors | Done |

### Phase 0 spikes

All five are done; each record says what it measured and what was left open.

- **(a)** Hand-write one small app the way the assembler would emit it, build it in a workspace that shares one dependency install, and deploy it with `rayfin up` ([record](spikes/app-build-deploy.md)).
- **(b)** A chart primitive that runs under the app's content security policy: the library drives Vega directly ([record](spikes/csp-safe-visual.md)).
- **(c)** Staging a Hyper extract into Delta in a notebook, with G0, on all 8 samples ([record](spikes/staging.md)).
- **(d)** The oracle script ported to the Rust harness ([record](spikes/oracle-harness.md)).
- **(e)** The deployed connector's query path ([record](spikes/connector-path.md)). What a user meets of it is in [user/limits.md](user/limits.md).

## Risks

| Risk | Mitigation |
|---|---|
| The corpus is unrepresentative: showcase dashboards on file extracts, not enterprise reports on shared governed sources | A metadata-only census of an enterprise portfolio and 5 representative workbooks. The profiler reports construct counts only, no data. Phase 2 priorities are set from it |
| Long tail of Tableau semantics (domain completion, addressing, relationships) | Full-precision oracle per cell; support levels; bounded Repair; documented deviations |
| The semantic model's engine compares and stores text without regard to case, and Tableau's extract engine does not. Two members that differ only by case become one group in a query result. A manual-order rank can match a data value to a listed member that differs only in case, although Tableau treats that value as unlisted | G1 compares text exactly, so merged text surfaces as a failure classed `textNormalization`. The planner refuses manual lists with case-equivalent members. Staging should detect columns whose case-sensitive and case-insensitive distinct counts differ and report them; the remedy (a case-preserving key column) is to be designed when a sample shows it |
| An app that is fast when warm is slower for the first user after a pause: the first load after an idle pause can take several seconds (observed; see [user/limits.md](user/limits.md)) | The tool cannot keep the connector warm for a fleet. Built in the library's data layer: a result of 1,000,000 rows or more is treated as possibly cut and refused, a 429 is retried with backoff, calls in flight are bounded, and a dashboard's queries are sent together ([performance levers](performance.md#levers)) |
| Oracle access in an enterprise: embedding policy, permissions, server version, load | REST route as fallback; establish access early |
| Observed platform gaps: supporting items created per app, single-table queries, the item definition API may not be enabled for the app item in every tenant | `rayfin up` is the default deploy |
| A Direct Lake model cannot always read a table that has just been created, for a few minutes, with no readiness signal (observed; [measurements](spikes/data-path.md)). Every migrated workbook creates tables | The run retries exactly that error and records the wait; it costs time and nothing in correctness. Creating the tables early, so the wait overlaps staging, is untested |
| Measures live in queries, not in the model. That departs from convention and from the existing samples | Stated openly; it has no speed cost; optional measure export (D3) |
| Generated code that is not really idiomatic, or that reads as machine output | The walking skeleton's code is reviewed before it is multiplied. G6. The change exercises in the [milestone criteria](#v1-milestone-criteria). The raw-spec share is tracked |
| Regenerating over edited code causes merge conflicts | Regeneration is for the migration period only and merges against a known baseline; after acceptance it is off |
| A fleet monorepo exposes every app's source to everyone with access to it | Split fleets along confidentiality boundaries; graduate sensitive apps to their own repos; establish the boundaries before fleets are created |
| The pattern index proposes components that are not worth having, or misses ones that are | A person approves every promotion; decisions are recorded so a rejected cluster is not proposed again; two fingerprint strengths; thresholds tuned on the census |
| A codemod cannot safely rewrite an app that has diverged | Adoption is a pull request per app, gated, and can be declined; the app keeps working on the older form |
| Every app needs a build and Node, and deploying is slow; a deployed workbook leaves 3 Fabric items (a semantic model, the app's backend, its connector function) | No authenticated feed is needed and builds are cheap (spike (a)): one shared install per fleet, apps bundled in parallel. Measure parallel deploys and their throttling before a wave of thousands; deploy only apps whose content hash changed |
| Thousands of apps that have each diverged are harder to fix as a fleet | Logic stays in the library; apps hold composition. Library changes ship with codemods. Divergence is reported per app |
| Driving Vega directly means the library owns what the chart wrapper provided: keyboard navigation and accessibility beyond Vega's ARIA output, selection and cross-highlighting, themed tooltips, high contrast | Built in the library as the interactions land in Phase 3; confirm early which accessibility behaviours Fabric app review requires |
| Thousands of Fabric items (apps and their supporting items, models, lakehouses) | Models and lakehouses shared per data source; confirm platform limits; a multi-report app is a later option |
| Expectation of pixel parity | Agree gates G0 to G6 as the definition of done before the pilot |
| Open questions for the project: Tableau's trademark, redistribution of the sample workbooks, the terms of `tableauhyperapi`, fonts | Generic name; fetch samples by URL; install the Hyper API in the user's own notebook; bundle open fonts |
| A second emitter (Spark SQL for static row-level calcs) can drift from the DAX one | Small function set. For every static calc the suite compiles both ways and compares results; the value gate checks the materialized members against Tableau |
| The query forms are measured through the public REST endpoint, and at 100 million rows on one F16 capacity: of 103 forms, 67 within budget, 14 at the edge, 9 over and 13 failing; the planner refuses by name the form that runs out of memory | Speed has not been measured across many apps or at a user's own data sizes |
