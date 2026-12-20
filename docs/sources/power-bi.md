# Power BI reports as a source

**Status: planned; this page is its proposal, and nothing is built.** No part of the tool reads a
Power BI report today, and nothing here has been run. This document says what reading one would
take, so that someone can start. Where a fact about Power BI's formats or APIs has not yet been
checked against what the tool needs, it says "to be established".

Terms used here:

- A **source** is a kind of file or artifact the tool reads and migrates to a Fabric app
  ([adding a source](README.md)). A Power BI report, like a Tableau workbook, is a report format.
  Tableau workbooks are the first source and the only one that works
  ([README](../../README.md#sources)).
- A **front end** is the part of the tool that reads one source and produces what the rest of the
  tool works from.
- The **assembly input** is the document from which the assembler writes an app's source code
  (`rfm_ir::app`, in [crates/ir/src/app.rs](../../crates/ir/src/app.rs)).
- The **oracle** is the source's own output, read by a script, used as the reference for what a
  report shows. A **gate** is a pass/fail check against it; gates G0 to G6 are defined in
  [validation.md](../validation.md#gates).
- A **census** is an offline run over a set of reports that counts, per report and per visual,
  what converts and what blocks, by name.
- **PBIR** is Power BI's enhanced report format, in which a report's definition is a folder of
  JSON files. **TMDL** is the text format of a semantic model's definition. A **field well** is a
  role of a Power BI visual (axis, values, legend and so on) into which fields are placed.

## Goal

A Power BI report goes in; a full-code Fabric app built on Rayfin comes out, drawn with the same
component library as a migrated Tableau workbook, querying a semantic model with one query per
visual, with a scorecard that proves it against Power BI. "Proves" means what it means for
Tableau: the numbers are compared with what Power BI shows, and the visual gates compare formats,
interactions, bindings, layout, rendering and speed. Nothing is dropped silently: every element
of the report is migrated, refused by name, or reported.

Supporting the source means the three conditions in the
[roadmap](../roadmap.md#what-supporting-a-source-means): a census over public reports, a value gate
against Power BI, and the same visual gates.

## What is different in kind

Facts are marked as such; the rest is inference from the formats and from how the Tableau source
works today.

| | Tableau source (built) | Power BI source (proposed) |
|---|---|---|
| What is read | One workbook file: XML, with the data in an extract | A report definition (PBIR files) and the definition of its semantic model (TMDL). Fact: a report saved as a Power BI Project is a folder of text files, with its model beside it |
| Calculations | A calculation language the tool parses, resolves and translates to DAX, under Tableau's order of operations | Measures already exist in the model, in DAX (fact). There is nothing to translate for them. Report-level measures and visual calculations are DAX too; how often they occur is to be established |
| Data and model | The tool stages the extract, derives columns and writes a Direct Lake model | The model exists. Staging, deriving and writing a model largely fall away if the app can query the source's model or a copy of it (to be established: [open question 1](#open-questions)) |
| Query per visual | Planned from the worksheet's shelves, filters and calculations | Written from the visual's field wells and filters and the page's and report's filters, over fields and measures the model already has |
| Layout | Derived from Tableau's zone tree, by rules read from captures | Each visual's file holds its position and size (fact), so the layout is read rather than derived |
| Interactions | Filter, parameter and set actions; filter and parameter controls | Cross-filtering and cross-highlighting between visuals on a page, slicers, drill down and drill through, bookmarks, tooltip pages, page navigation (fact: these are Power BI features; how each is stored in the files is to be established) |
| Formatting | Tableau's format strings and defaults | Format strings on the model's measures and columns (fact), report themes as JSON (fact), per-visual formatting, conditional formatting |
| Oracle | Tableau through its Embedding API in a scripted browser | Power BI itself. If the app queries the same model, the reference and the app run on one engine, so a difference in values is a difference of query, not of engine (inference) |
| Where the work is | The data path: semantics, the planner, DAX | The visuals, their queries, their formatting and the interactions between them; the visual gates carry most of the weight (inference) |

Power BI already appears in the tool, on the output side: the semantic models the tool deploys are
refreshed and queried through the public Power BI REST API
([crates/fabric/src/powerbi.rs](../../crates/fabric/src/powerbi.rs),
[crates/fabric/src/dax.rs](../../crates/fabric/src/dax.rs)), and the component library decodes the
engine's Arrow answers. That is part of the output, not a Power BI source.

## The proposed front end

### What it reads

- **The report as files.** The PBIR folder: the report, its pages and, per page, its visuals, each
  visual in a file of its own with its type, position, size, field wells, filters and formatting.
  Microsoft documents the format publicly and publishes JSON schemas for its files; which schema
  versions to accept is to be established. The front end reads these files into a typed source IR
  for Power BI, in Power BI's own terms, as `rfm_ir::workbook` holds a Tableau workbook in
  Tableau's terms.
- **The model as TMDL.** Tables, columns, measures with their DAX and format strings,
  relationships, hierarchies. The front end needs the names and types the visuals refer to, the
  format strings, and enough of the model to write each visual's query. It does not need to
  evaluate the model's DAX.
- **Not at first:** the older single-document layout and the `.pbix` file, whose model is binary.
  Power BI Desktop can save a report in the PBIR form; whether to read the older forms directly is
  [open question 9](#open-questions). The public Fabric REST API can return the definitions of
  report and semantic model items as files; whether that is a practical route for reports already
  in a workspace is to be established.

As with Tableau, every element and attribute of the input is read, explicitly ignored with a
recorded reason, or reported as a diagnostic.

### Which IR it targets, and why

The front end should target the **assembly input**, not the semantic IR or the data plan:

- The **source IR** (`rfm_ir::workbook`) is a Tableau workbook in Tableau's terms, by design.
- The **semantic IR** (`rfm_ir::semantic`) exists to resolve a calculation language: column
  instances, Tableau's order-of-operations stages, level-of-detail expressions, calculation
  classes. A Power BI report has no calculation language to resolve; its measures are already
  defined in the model.
- The **data plan** (`rfm_ir::plan`) designs a model's physical tables and plans queries against
  them. Here the model already exists. The plan's engine-neutral expression tree may still serve
  the few expressions a front end must write itself, but the plan as a whole does not fit.
- The **assembly input** is the only document the TypeScript assembler reads
  ([packages/assembler](../../packages/assembler)): pages with absolute layout, a chart
  description per sheet in the component library's grammar, the DAX text of each query module,
  the inputs and actions that change a query, request batching, fixtures for tests. That is what
  a Power BI front end has to produce, and the absolute layout fits Power BI's positioned visuals.

So everything below the assembly input stays: the component library, the assembler, the build,
the gates' comparisons, deployment with the `rayfin` CLI, fleet landing and the catalog.

### What must generalise first

The assembly input is neutral in purpose but still shaped by Tableau, and today only the Tableau
front end builds it (`rfm-assemble`, from the workbook, its semantic IR, the layout and visual
plans and the oracle capture). Before a second front end can target it:

| Today (Tableau's terms) | Needed |
|---|---|
| A page is a dashboard or a worksheet tab; its parts are zones | A page and its visual containers, of which a dashboard and its zones are one case |
| A sheet module is a worksheet | A visual, of which a worksheet is one case |
| The chart description ([packages/kit/src/grammar/types.ts](../../packages/kit/src/grammar/types.ts)) mirrors Tableau's worksheet: rows and columns shelves, one marks card per measure | A description a field-well visual can also fill. The common Power BI charts (column, bar, line, area, scatter, pie, combination) map onto shelves and layers; a card maps to the library's value card; a table to its text table. A matrix, treemap, waterfall, funnel, gauge or KPI needs a new component or a grammar extension |
| Actions are Tableau's filter and parameter actions; controls are Tableau's filter and parameter controls | Also cross-filtering and cross-highlighting, slicers, drill down and drill through, bookmarks |
| Formats and defaults are Tableau's (`tableauFormat`, Tableau's fonts and colours, the workbook's locale) | A formatter for Power BI's format strings, and a theme taken from the report |
| Names (components, files, DOM ids) are derived from Tableau's names | Derived from the source's names, by the same deterministic rule |
| Fixtures and the gates' references are Tableau captures (`rfm_ir::oracle`) | A reference the gates can read whatever the source: a source-neutral capture, or a second capture type the gates accept |

The order matters. Generalising the assembly input with the Tableau front end as its only producer,
and showing the Tableau results unchanged, comes before any Power BI code
([roadmap, stage 1](../roadmap.md#power-bi-reports-stages)). Whether the visual plan
(`rfm_ir::visual`) generalises too, or a Power BI front end goes straight to the chart
description, is [open question 5](#open-questions).

## How proof would work

### The oracle

Power BI itself, read by a script, as Tableau is read today. The capture would record, per page
and state, each visual's data with native and formatted values, each visual's position and size,
and what it drew. It fails closed: what could not be read is a recorded failure, never an empty
table.

How to read a visual's data from Power BI is to be established. Candidates:

- **The Power BI JavaScript embedding client** (`powerbi-client`, public): embed the report in a
  scripted browser, list pages and visuals with their layout, set filters and slicer states, and
  export a visual's summarised data. Which embedding modes a contributor can use without a paid
  capacity, whether the export is complete (row limits, totals, formatted values), and whether it
  works on a report published to the web are to be established.
- **The rendered page**, read from the browser as the Tableau evidence capture reads Tableau's
  page (text, legends, axes, mark colours, tooltips, screenshots). Power BI's page structure is
  not a public contract, so this would be fragile; to be established.
- **Not an oracle:** a query the tool writes from the visual's definition and runs itself through
  the REST API. That checks the app against the tool's own reading of the visual, not against
  Power BI. It is useful as a check of the app's query modules (the "Modules" check in
  [validation.md](../validation.md#gates)), not as G1's reference.

### The gates

| Gate | For the Power BI source |
|---|---|
| G0 Staging | Not needed when the app queries the source's model. Needed, unchanged, if data is ever copied |
| G1 Values | Each visual's query result against the oracle's data for that visual, as a multiset of rows, with the same tolerances and rules. Expected to be cheaper than for Tableau, because both sides run on one engine (inference). Power BI's data reduction (a visual that shows a sample or the first rows of its data) has to be reproduced or named; which visuals do it is to be established |
| G2 Formats | The app's formatted strings against the oracle's formatted values, with a formatter for Power BI's format strings |
| G3 Interactions | After each slicer change, cross-filter selection and drill step, affected visuals issue the right query and pass G1, and unaffected visuals issue nothing. Needs scenarios the oracle can drive |
| G4a Bindings | Each visual's type and the field in each role. The report file states these explicitly, so a comparison with the file alone is only self-consistency; an independent reference needs the oracle's view of what was drawn (to be established) |
| G4b Render and layout | Every visual renders without error, and its rectangle matches the position the report gives and what the oracle reports |
| G4c Rendered fidelity | The comparisons (text runs, legends, axes, tooltips, mark colours and geometry, the similarity score) are general; the reader of Power BI's rendered page is new |
| G5 Speed | The same rule: the app's medians for load and interactions no slower than Power BI's, timed by the same harness. When to stop Power BI's clock (for example, at the embedding client's rendered event) is to be established |
| G6 Code health | Unchanged |

### A census of public Power BI reports

The census needs report *files* (the report definition and its model), not only reports one can
view. Lawful sources are to be established; candidates, each to be checked for its terms before
use:

- sample reports that Microsoft publishes for learning Power BI;
- public repositories that hold Power BI Projects under an open licence;
- community galleries where authors share reports for download.

A report published to the web can be viewed but provides no file, so it could serve oracle
experiments at most, under its terms. As with the Tableau census, you supply the folder. Keep the list and the
files outside the repository; publish counts and blocker names only. Whether a public set of useful size exists is
[open question 8](#open-questions).

## The first slice

One report page of common visuals, end to end, on a semantic model the contributor owns:

- **The input.** A small model the contributor builds from public data in their own Fabric
  workspace, and one report page on it, saved as a Power BI Project: a card, a clustered column
  or bar chart, a line chart and a table, with a page-level filter. No slicers, and no
  interactions beyond what the page shows when it opens.
- **The path.** Read the PBIR and TMDL files into a source IR; produce the assembly input; let
  the assembler write the app; build it; have it query the contributor's model.
- **What it leaves out.** Slicers and cross-filtering are the next slice. The census needs only
  the reader and can be built beside it.

It is worth building first because it crosses every boundary (reading, the generalised assembly
input, the oracle, G1) on the smallest input that means anything, as the Tableau source's walking
skeleton did with one small workbook ([roadmap](../roadmap.md#phases)).

### What a contribution to it must show

The bar is evidence that the page converted correctly, not how the code was written. A pull request
for the first slice would show:

1. **Nothing dropped.** A coverage report over the page's files: every element read, ignored with
   a recorded reason, or reported as a diagnostic.
2. **The right numbers, by an independent reference.** For each of the four visuals, the oracle's
   capture of what Power BI shows (taken by script from the published report, not written by hand
   and not computed by a query the tool wrote) and G1 passing against it, with the same rules as
   for Tableau. A visual that could not be judged is reported as not judged, never as a pass.
3. **A gate that can fail.** The same run with one query deliberately changed (a filter removed,
   an aggregation swapped) fails G1 on that visual, by name.
4. **The right layout.** G4b: every visual renders without error, and its rectangle matches the
   position the report gives.
5. **A healthy app.** G6 passes: the generated project type-checks, lints, builds and passes its
   generated tests.
6. **Determinism.** Two runs on the same input give byte-identical output.
7. **The Tableau source unchanged.** The golden workbook and the 8 samples generate the same apps,
   or each change is explained, and the Tableau census and value gate give the same counts.
8. **Nothing private in the repository.** Fixtures are synthetic, built in code; the contributor's
   model and report stay outside the repository; the scorecard is attached with counts and names
   of checks only.

This proves the page's numbers, structure and layout. It does not prove the page looks like Power
BI's (formats, colours, fonts, the rendered comparison) or behaves like it under interaction; those
are G2, G3 and G4c, in later slices, and the pull request should say that they were not run.

## Open questions

1. Can the generated app query the source's own model, or does the tool deploy a copy? Which
   storage modes can the app's connector query (Import, DirectQuery, Direct Lake)? The tool's
   queries have been measured on Direct Lake and Import models only.
2. Does design decision D3 (the model carries the physical design; measures are defined inside
   each query) apply? For a Power BI source the measures are already in a model the tool did not
   write. The proposal is that queries refer to them by name and move nothing.
3. How close must the app's query be to the query Power BI sends for G1 to compare row by row:
   totals and subtotals, row order, data reduction, blank rows?
4. Which oracle route works without a paid capacity, and how complete is a visual's exported
   data?
5. Does the visual plan generalise, or does the Power BI front end go straight to the chart
   description?
6. Power BI's default theme uses fonts that cannot be bundled, as Tableau's do. Which open
   substitutes, measured how?
7. What does "wholly migrated" mean for a report: every page, tooltip pages, drill-through
   targets, bookmarks? (For Tableau it is defined once, in `rfm_ir::reach`.)
8. Is there a public set of report files large enough, and lawful to use, for a census?
9. Read the older single-document layout and `.pbix` files, or require the PBIR form?
10. How do the fleet catalog and the pattern index tell sources apart: one catalog entry per
    report, a fingerprint vocabulary per source?
11. What does the speed design become when the tool did not design the model and cannot change
    its physical design?

## Out of scope at first

- Custom visuals (from AppSource or a `.pbiviz` file), and R and Python visuals.
- AI visuals: Q&A, key influencers, decomposition tree, smart narrative.
- Paginated reports.
- Row-level and object-level security.
- Power BI dashboards (tiles pinned in the service), which are a different item from reports.
- Models in DirectQuery or composite mode, and live connections to Analysis Services, until open
  question 1 is answered.
- Calculation groups, field parameters and visual calculations.
- Map visuals.
- Mobile layouts.
- `.pbix` files and the older single-document layout (open question 9).

## Where to start in the code

| To work on | Read |
|---|---|
| The assembly input and its JSON Schema | [crates/ir/src/app.rs](../../crates/ir/src/app.rs), [crates/ir/src/layout.rs](../../crates/ir/src/layout.rs) |
| What builds it today, from Tableau | [crates/assemble](../../crates/assemble) |
| The assembler that reads it | [packages/assembler](../../packages/assembler) |
| The component library and its chart grammar | [packages/kit](../../packages/kit), [packages/kit/src/grammar/types.ts](../../packages/kit/src/grammar/types.ts) |
| The oracle capture the gates read | [crates/ir/src/oracle.rs](../../crates/ir/src/oracle.rs) |
| The gates | [crates/validate/src/gates](../../crates/validate/src/gates), [validation.md](../validation.md#gates) |
| How the Tableau front end is laid out, as a pattern | [architecture.md](../architecture.md#3-pipeline-overview), [crates/tableau](../../crates/tableau) |

The rules for every change are in [AGENTS.md](../../AGENTS.md), among them determinism, nothing
dropped silently, synthetic fixtures only, and nothing taken from a report in the repository.
