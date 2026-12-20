# Alternatives considered and rejected

Design alternatives that were assumed or proposed at some point and did not survive testing, closer analysis or the requirements, with what the design does instead. The settled decisions (D1 to D15) are in [architecture.md](architecture.md#2-design-decisions); the experiments cited (E1, E2, …) are summarized in [evidence.md](evidence.md).

Terms:

- The **oracle** is Tableau itself, driven by a script with no LLM, used as the reference for what a report shows.
- A **gate** is a pass/fail check with a numeric diff ([validation.md](validation.md#gates)).
- A **level-of-detail expression** (`FIXED`, `INCLUDE`, `EXCLUDE`) computes an aggregate at a grain other than the worksheet's. A **table calc** is computed over the rows of a worksheet's result.
- A **generated baseline** is the commit that holds the transpiler's latest output for an app.

## Reference data and validation

| Alternative | Why rejected | Chosen instead |
|---|---|---|
| Tableau REST export (`allData`) as the only reference for data parity | It does not work on Tableau Public (where all 8 samples live) and returns rounded display values (E1) | The Embedding API in a scripted browser is the primary oracle; REST `allData` is the planned (not built) secondary route for sheets the Embedding API cannot reach (D2, [the oracle](validation.md#the-oracle)) |
| Inferring mark types from the workbook XML, on the assumption that Tableau does not expose what it drew | It does: resolved mark types and field bindings for 104 of 107 worksheets (E8) | Chart bindings are a gate (G4a) with Tableau's own description as an independent reference. An inference rule is kept only as an offline fallback |
| Render checks in a hidden webview or with `vl-convert-rs` | The system browser over the DevTools protocol already works headless (E1); it is portable and lighter | The DevTools protocol to the system browser, with a probe in the component library (D9) |
| A narrower gate set, without staging, formatted values, chart bindings, layout, speed against Tableau or code health | The oracle provides formatted values, zone rectangles and Tableau's own chart description (E8), and the output is now code | Gates G0 to G6 ([validation.md](validation.md#gates)) |

## Data and calculations

| Alternative | Why rejected | Chosen instead |
|---|---|---|
| Materialize every row-level calc as a Delta column | 49 of 110 reachable row-level calcs depend on a parameter, so they cannot be precomputed | Anything that does not depend on a parameter or the clock is a physical column; parameter-dependent logic runs at query time (D5, [Where each calc class runs](architecture.md#where-each-calc-class-runs)) |
| Compute every expression-defined dimension at query time and keep staging a plain copy, so there is a single dialect | Speed: computing a day from a timestamp at query time cost about 2.9 s more than a physical column on 1.6M rows (E9) | Precompute whatever the data alone determines. The cost is a second, small emitter (Spark SQL for row-level expressions) (D5) |
| Calcs as semantic-model measures, with parameters as disconnected parameter tables | A level-of-detail calc compiles differently per worksheet, because it depends on that sheet's filters. Model measures would need a model redeploy for every fix. Where a measure is defined has no effect on speed | Query-scoped measures over a physically designed model: the model carries tables, columns and relationships; calcs are defined inside each query (D3) |
| Table calcs as client-side Vega-Lite transforms | That would put numbers outside the layer the data gate checks | DAX window functions over the query's result table: one checked data layer, and the only form that scales (D4, E2, E9) |
| No Rust reader for Hyper extracts | `hyperdb-api` exists, but it needs the proprietary `hyperd` binary on the operator's machine | The notebook copy stays the default; `hyperdb-api` is an optional transport where the notebook cannot install packages |

## The generated app

| Alternative | Why rejected | Chosen instead |
|---|---|---|
| Bespoke code hand-written per report by an agent | Per-report authoring multiplies agent turns, and every report re-applies the same semantics from prose. The result has no shared component layer between the helpers and the report (E11) | Deterministic transpilation to source assembled from a shared component library (D1, D7) |
| One generic runtime that interprets a per-report manifest, with no per-report code | A migrated app takes on a life of its own. If everything is baked into a config and an engine, later changes are hard to impossible | Full source code for a normal Rayfin app that composes library components. Shared logic lives in the library, which grows as patterns emerge (D7, [The generated app](architecture.md#8-the-generated-app)) |
| Rust only, with TypeScript just for a prebuilt runtime | Follows from rejecting the generic runtime: the components and the code that emits them belong together | Rust for analysis, DAX, validation and orchestration; TypeScript for the component library and the assembler; Node required at migration time (D12) |
| Charts through `VegaVisual` | `VegaVisual` refuses to run under a content security policy without `unsafe-eval`, the strictest case the design assumes for the hosting | Vega driven directly with its expression interpreter ([Visuals](architecture.md#7-visuals)) |
| Charts through `EmbeddableVegaVisual` with every transform off | CSP-safe, but four behaviours have no off switch, the matching configuration mirrors an unexported base theme, and in this project's measurements (version 5.4.0, 35 charts) it was 28% slower with a bundle 2.6 times larger ([spike record](spikes/csp-safe-visual.md)) | Vega driven directly; the library owns sizing, tooltips, selection and accessibility |
| Deploy through the item definition REST API as the main route | The output is an ordinary Rayfin project, so the supported tool applies | `rayfin up`; the definition API or git sync only for pipelines where the CLI cannot run (D8, [Deployment](architecture.md#9-deployment)) |

## Change, source control and reuse

| Alternative | Why rejected | Chosen instead |
|---|---|---|
| Fixes as patches applied to the generated output, in a custom patch format | Fixes must survive recompiles during migration, and the app must stay freely editable afterwards | Commits on a generated baseline; regeneration is a three-way merge against the last baseline; regeneration stops by default once a report is accepted (D10) |
| No defined system for managing and tracking generated app source | Thousands of apps over months, with several operators, need one auditable place that says what exists and where | Fleet repos on GitHub, every app through a pull request, a catalog file per source workbook (D14, [Source control](architecture.md#10-source-control-fleet-repos-and-the-catalog)) |
| An unspecified "learn" step for reuse | Repeated implementations must be found and deduplicated as the migration proceeds, after the fact | A pattern index of IR fingerprints, incremental, with recorded decisions; three package tiers on a central registry; codemod adoption (D15, E12, [Reuse](architecture.md#11-reuse)) |

## Performance and sequencing

| Alternative | Why rejected | Chosen instead |
|---|---|---|
| Performance as hypotheses, with a 5 s budget checked at the end | The app must be as fast as the original or faster, and a check at the end is too late: the choice of query form changes a query from 1 s to 9 s (E9) | Speed as a design input: physical model rules, an approved list of query forms, query fusion, speed gated against Tableau's measured times (D13, [performance.md](performance.md)) |
| Build layer by layer, with the UI last | Integration risk | A walking skeleton first, through every stage; command line first; the HTML report before the desktop UI ([Phases](roadmap.md#phases)) |
| Scope set from 2 workbooks | The census of all 8 found maps, Automatic marks, parameter and set actions, legend and control zones, and stories | Scope set from all 8 samples ([v1 scope](roadmap.md#v1-scope), [census](evidence.md#corpus-census)) |
