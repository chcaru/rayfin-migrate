# Reading a result

This guide explains what the tool's outputs say and how to read them: the offline plan, the census
report, a run's scorecard and a batch's portfolio. The blocker and omission names are listed in
[blockers.md](blockers.md).

## Read these first

- **The result and the exit code.** `passed` (exit 0) is the only pass. `failed` is exit 1,
  `passed with accepted deviations` exit 3, and `passed, not fully evaluated` exit 5: no unaccepted
  failure, but a gate on how the app looks or behaves was not fully evaluated. The scorecard, its
  page, stderr and the portfolio name the gate and what you can do. Most often the missing input is
  Tableau's rendered view for G4c (`oracle evidence`, passed to `run` with `--evidence`). With
  experimental maps, `generatedCoordinateNotCompared` means the live data and mark checks left out
  generated coordinates on an eligible outline-only fill. There is no missing input to supply.
  Read the separate G4a painted-outline result (`paintedOutlines` in the gate report): it checks
  the bundled country or state outline and containment, not equality with Tableau's boundary.
  A wrong fixture outline can still fail the run. See
  [Why a workbook reads "failed"](#why-a-workbook-reads-failed-while-its-numbers-are-right).
- **A single report comparison.** By default `power-bi run` is offline and a finished card is
  `notFullyCompared` (exit 5). On Windows only, one of [two pinned projects](../sources/power-bi.md#report-scorecard) can be compared with its published copy.
  In the report card contract, a comparison failure is exit 1.
  Substantive matches for every in-scope visual, with at least one visual and no missing page,
  give `passedNotFullyEvaluated` (exit 5):
  other gates were not run. Otherwise a report with no failure gives `notFullyCompared`
  (also exit 5). An all-null match counts as compared, not as substantive. The scorecard and
  its page name coverage and exclusions; an unreadable card is not a finished result.
- **Are the numbers right?** That is gate G1 (the value gate) alone. Per worksheet, read the G1
  column of the scorecard's worksheet table (`worksheets[].g1` in `scorecard.json`, `g1` in a
  batch's `truth.json`). Over a batch, see [The value gate's own count](#the-value-gates-own-count).
- **A worksheet with the right numbers can read `fail`.** Tooltips are compared with Tableau's,
  and a tooltip that differs fails the worksheet, by design. See
  [Tooltips](#tooltips-why-a-worksheet-with-the-right-numbers-can-fail).

## The terms

Each term has one definition in the code. The scorecard, the portfolio and the census all count by
that definition.

| Term | Meaning | Defined in |
|---|---|---|
| **planned** (a worksheet "plans") | The tool emits the worksheet's query and refuses nothing in it. A worksheet that does not plan has one or more **blockers**: named planner constructs such as `measureNames`. | the blocker registry, `crates/plan/src/blockers.rs` |
| **drawn** | The app's dashboard draws the worksheet with a component, not a **placeholder**. A drawn worksheet can still lack a query; the finished app then shows a notice in its place. An **omission** names a recognized gap in what the app draws or does, such as `legend` on a sheet or `zoneVisibility` on a dashboard. | `Construct` in `crates/ir/src/app.rs` |
| **ready** | Drawn with a component and planned with a generated query, or blocked only by something the run finds in the staged data. Ready is the tool's own claim, from the workbook, that it can migrate the worksheet. | `Truth` in `crates/run/src/portfolio.rs` |
| **right** | Ready, and gate G1 passes: the query returns Tableau's numbers for that worksheet, row by row, on at least one row. | same |
| **pass** (truth table) | Right, and its tooltips pass: compared and agreeing with Tableau's, or switched off on both sides. A right worksheet whose tooltips differ is `fail`; one whose tooltips were not compared is `tooltipsNotJudged`. | `verdict` in the same file |
| **wrong** | Ready, and G1 fails. | same |
| **not judged** | Ready, and G1 could not judge it: Tableau's data for it was not captured, or Tableau's data for it has no rows (see below). | same |
| **tooltips not judged** | Right, but its tooltips were not compared (for example `hoverMissed` or `noEvidence`). Never counted as a pass. | same |
| **blocked at run** | Ready from the workbook, but held back by what the run found in the staged data (for example `caseVariants`), or because the data path stopped after planning its query and before running it (`dataStopped`, with the data path's message as the detail, for example a model it could not build). | same |
| **complete app** | Every sheet on every dashboard is drawn, with no placeholder and no named omission on a sheet or dashboard. A drawn sheet can still lack its query. | `crates/ir/src/reach.rs` |
| **wholly migrated** | Every worksheet a viewer can reach plans: on a dashboard, as a tab of its own, or inside a tooltip. The app is also complete and shows each of these worksheets the way the workbook does. In a run, the tooltips of every one of them must also be compared and agree (or be switched off on both sides). This is a measure of completeness, not of visual identity: a wholly migrated workbook can still fail visual checks. | `rfm_ir::reach::migrated` in the same file |

The app has a page for each dashboard and for each worksheet the published workbook shows as a
tab, and its tooltips draw no worksheet. So a worksheet shown inside a tooltip (`vizInTooltip`)
keeps its workbook from being wholly migrated, even when everything else is migrated. A worksheet
reached only as a tab is judged like any other when the app draws it on a page of its own; an app
emitted before the app had such pages holds it back (`standaloneSheet`). In a run, such a
worksheet is also held back by its tooltips (`tooltips:noEvidence`): Tableau's evidence capture
hovers marks on dashboards only, so its tooltips are never compared (3 such worksheets on the 8
samples).

### A worksheet whose Tableau data is empty is not judged

When Tableau's own data for a worksheet has no rows (the view shows no marks in the captured
state), an app query that also returns no rows "matches" without proving anything: an empty
query matches whether it is right or wrong. So "right" requires equal numbers on at least one
row, and such a worksheet counts as **not judged**. On the 73 public workbooks, 11 worksheets
are not judged for this reason.

The tool says so itself: G1 is `notEvaluable` for that worksheet with the reason
`emptyInTableau` (`crates/validate/src/gates/g1/mod.rs`), so the scorecard does not count it as
passing, the portfolio's truth table lists it as not judged with that cause, and a workbook in
which every worksheet is empty is not judged anywhere (`noneJudged`, a failure). An app query that
returns rows where Tableau's data has none still fails G1 (`rowCount`).

### How much a pass shows

A G1 pass says the app's rows equal Tableau's. How much that proves depends on the rows. A share
that is 100 on every row matches whether the calculation is right or wrong, and so does any
measure with a single row. The pass stays a pass, but the tool records its **strength**: the
scorecard's `g1Evidence` for each worksheet, the `strength` column of `truth.json`, and a line
under the truth table's totals.

| Strength | The rows compared |
|---|---|
| `varying` | Two or more rows, and at least one numeric measure takes more than one value. |
| `constant` | Two or more rows, and every numeric measure takes a single value in Tableau's data. When each of those values is 0, 1, 100 or missing, `truth.json` also sets `strengthTrivial`. |
| `single` | One row. |
| `keysOnly` | No numeric measure was compared, only keys and texts. |

When a filter scenario was judged in live mode, the strongest state counts: a measure that is
constant in the saved state but varies under a filter makes the pass `varying`. A worksheet
whose G1 report was written before the tool recorded this, for example by a data path skipped
because nothing changed, has its strength **not recorded**.

## The gates

| Gate | What it checks |
|---|---|
| G0 | The staged data equals the workbook's extract. |
| G1 | Each worksheet's query returns Tableau's rows. |
| Domains | Each filter control's domain query lists the values Tableau's control lists, counted in filter controls (not worksheets). It compares what the control's worksheet page shows in Tableau's rendered view (rule a). Where no page shows the control, it compares the domain Tableau's API returns (rule c), except for a slider over relevant values, which is not evaluable (rule b). A failing control fails the workbook and changes no G1 outcome. The gate judges the values the query returns; what the app's control draws is G4c's. |
| G2 | The app formats values the way Tableau formats its summary data. |
| G3 | After a captured interaction, the app sends the query the planner made for the new state and draws Tableau's rows. |
| G4a | Chart bindings and the data bound to marks: shelves, mark types, channels, reference lines, tooltip and label text. A bar, a Gantt mark or a heat-map cell with zero thickness, or zero length for a nonzero value, is counted as hidden, not rendered. A zero value or duration may correctly have zero length; a card authored transparent is not failed for its extent. Marks that a chart draws with one fully transparent custom shape image count as rendered. A chart whose measured panes run more than 2 px past the left or right edge of the room inside its zone fails as `chartOutsideZone`. On live data, where G1 leaves the worksheet unjudged for a reason in Tableau's own reference, the data bound to marks is not judged either (`referenceUndecided`); a binding that differs and a chart outside its zone still fail. |
| G4b | Render and layout: each zone renders, its rectangle is within 2 px of Tableau's, and its legends, text, titles, headers, buttons and controls match. |
| G4c | Rendered fidelity: what each zone shows, compared with Tableau's rendered page. |
| G5 | Load speed against Tableau, on a deployed app. G5 is not part of a batch run. |
| G6 | The app's code health: it type-checks, lints, passes its own generated tests and builds. |
| Live data | Each query module's fields read Tableau's values from the live result on the deployed model. Where G1 leaves the worksheet unjudged for a reason in Tableau's own reference (for instance `clockZoneUndecided`, or `clockStale`: the worksheet reads the clock, fails at the capture's time and plans differently a day before it, and Tableau Public may serve a view that old; G1 then judges the plan of a day before too, a pass there is a pass recorded as `clockMatchedEarlier` and a fail at both a fail, so this check holds a worksheet whose G1 passed only a day before, or whose earlier query could not be judged), this check is not evaluable too (`referenceUndecided`) and says what it found. |
| Modules | Every query module is complete and answers as the plan's module does. A partial module fails one check for each interaction state it does not serve. |
| Deployed connector | The deployed app's connector returns the same rows as the validation endpoint. |

A G4a pass does not prove that every bound mark is visible: a fixed axis can clip a mark's paint
without removing its scene item. G4c separately compares what the pictures show.

Definitions: `GateId` in `crates/ir/src/gates/run.rs`. G3, G4a, G4b and G4c each run in two modes:

- `fixture`: the app draws from Tableau's captured rows.
- `live`: the app queries the deployed model.

A run on fixtures can also draw a worksheet that the tool wrote no query for. The scorecard page
therefore names two kinds of chart, in the **Drawn as** column and under the **Gates** table:

- **with a query**: the finished app asks the deployed model for the chart's rows. The query can
  still fail there or be refused, and then the app shows a message instead of the chart, as it does
  when the rows arrive and the chart cannot be drawn ([limits](limits.md), item 14).
- **from captured rows alone**: the tool wrote no query. A run on fixtures draws the chart from the
  rows captured from Tableau, if the capture holds them, and judges it like any other. The finished
  app shows a notice in its place, so a pass says how the chart would look, not that a viewer gets
  it. Someone can
  [write the query](after-migration.md#finish-a-worksheet-the-tool-did-not-convert). A later run
  still counts the chart here, because these counts are of the app as the tool wrote it.

For the second kind the page also counts the failed G4a, G4b and G4c checks in the charts' places. A
legend has a place of its own and is not counted there. **Of a kind not said** means that the
scorecard does not hold what tells the two apart, for example because G6 did not read the app.
`fleet run --fixture-only` prints the same counts over its workbooks.

A worksheet's own tab has no size in the workbook. In a run, its page takes the size at which the
rendered view read the worksheet by itself: as a tab of the published view or, in a view taken with
`oracle evidence --whole-workbook`, at its own address or at that of a dashboard that shows it. A
worksheet read only inside a dashboard or as a story point supplies no size. That size takes
precedence over the capture's viewport less the toolbar. If neither supplies a size, the tab is
1000 by 800 px. A batch that is still taking the view when it plans the app cannot use the view's
size; the tab then has the size it would have without a view.

Where the page takes its size from the view it is compared with, the layout check (G4b) cannot
find a wrong page size. When the worksheet is the only thing on the tab, its rectangle agrees by
construction, and that agreement says nothing about what is drawn inside it. The check still
judges cards, legends, headers and text. Rerunning with a rendered view that supplies a different
size can change G4a, G4b and G4c without changing a query.

`VIS0703` concerns which marks carry labels; its message says which of two things happened
(`rayfin-migrate visual <workbook>` prints it):

- "the card draws no labels": the workbook shows the labels of that marks card only on selected or
  highlighted marks. The app draws none there and keeps the label fields bound. G4a expects no
  label text; a pass does not show that a selection or highlight can reveal those labels.
- "every mark is labelled": the workbook labels some marks by a rule the app does not reproduce,
  and the app draws the card's labels, if it has any, on every mark.

Where the app narrows repeated columns to fit a zone, a column header can be cut short, down to a
single "…". The checks read the header's full text and do not report the cut, so a chart whose
headers cannot be read can still pass.

## Why a workbook reads "failed" while its numbers are right

A scorecard's `result` has one of five values (`RunResult` in `crates/ir/src/gates/run.rs`).
The `run` command accepts Tableau workbooks and uses the first four:

- `passed`: no check failed, no step failed, and every gate on how the app looks and behaves was
  evaluated. Exit code 0.
- `passed with accepted deviations`: every failure is a single check that a named person accepted,
  with a reason. This is not a pass. Exit code 3.
- `passed, not fully evaluated`: no unaccepted failure, but a gate on how the app looks or behaves
  was not fully evaluated. Sometimes an input you can supply is missing: G4c without Tableau's
  rendered view (`oracle evidence`, passed with `--evidence`), or G3 when the app has a filter or parameter and
  the capture records no scenario that changes one, or the domain gate when the capture holds no
  domains (taken with `oracle capture --no-domains`, or before a capture read them by default:
  `domainsNotCaptured`) and a control's page does not show it either.
  A batch takes its data captures with domains, but it reuses a capture
  an earlier batch took without them: delete `captures/<id>.json` under the batch's `--out` (or
  the manifest's `capture`) and run the batch again, which takes that capture again and reuses
  the rendered view. The domain gate is also left so when a control's worksheet sits on a sheet
  that no scenario of the capture shows (`filtersNotCaptured`): Tableau's API reads only the
  filters of the sheet it shows, so what to supply names those worksheets and asks for a capture
  whose scenarios open each one's dashboard (an `activateSheet` step). A batch on captures taken
  before this rule reads 5 for such a workbook where it read 0; the portfolio counts these
  controls apart from those compared (`filter controls 30 judged / 26 not captured`), so that
  the 5 is not read as a regression. With experimental maps, the live data and mark checks omit
  generated coordinate numbers on eligible outline-only fills by rule; there is no missing input
  to supply. The scorecard lists the gates under `unevaluated` with what to supply or verify
  separately, and the first line of the page, stderr and the portfolio name them. This is not a
  pass either. Exit code 5.
- `failed`: anything else. Exit code 1.

The fifth, `notFullyCompared`, is for the shared report branch only. It means nothing failed but
a page is missing, an in-scope visual has no substantive match, or no visual is in scope. It
is not a pass and exits 5. A report with at least one visual in scope, a substantive match for
every in-scope visual, and no missing page still exits 5 as `passedNotFullyEvaluated` because
the other gates were not run. The offline Power BI command cannot reach that second result;
read the [Power BI guide](../sources/power-bi.md#report-scorecard) for the opt-in verdicts.

When nothing failed, `passed, not fully evaluated` wins over `passed with accepted deviations`.

**One failed check anywhere makes the workbook `failed`**, even a single text style in a title.

On the 8 sample workbooks, in the live run of 2026-12-23:

- No number is wrong where it could be compared: 97 of 106 ready worksheets right, 0 wrong, 8 not
  judged, 1 blocked at run. Per workbook, G1 passes on 5, is not evaluable on 2 (each has one ready
  worksheet that was not judged or was blocked at run), and fails on 1 with `noneJudged` (see
  below): a failure to judge, not a wrong number.
- Formatted values (G2) match on the 7 samples where they could be compared. The build check (G6)
  passes on 8 of 8.
- The strict visual comparison (G4c) passes on 1 of the 7 samples it could compare. It found 94
  failing checks on the other 6, 4 of them in the places of charts from captured rows alone.
- Layout (G4b) passes on 4 of the 8.

No sample passes every gate. No number that could be compared is wrong; the look is not yet
identical, and the scorecard names every failed check.

To see which checks failed:

1. Open `scorecard.html` in the run's output directory. Its **Gates** section gives each gate's
   outcome per mode and, under the table, how many charts have a query and how many are from
   captured rows alone. Its **Failed checks** section lists every check that failed.
2. Or read `scorecard.json`. Its `result` and `failures` fields (one line per failing gate) give
   the summary, and `failedChecks` lists the checks. Each failed check names its gate, mode,
   subject and check, and carries a message:

   ```json
   {
     "gate": "g4c",
     "mode": "fixture",
     "subject": "<dashboard>/<zone>",
     "check": "guideColours",
     "message": "guideColour zone 156: guide colour missing from the app: \"#595959 (100.0 %)\" in Tableau, \"(absent; nearest ΔE 37.1)\" in the app"
   }
   ```

3. Each entry of `gates[]` has a `report` field naming the gate's own report, for example
   `reports/g4c.fixture.json`. The report holds every comparison, passing or failing.

### Worked example: "G1 fails: workbook noneJudged"

A line in `failures` reading `G1 fails: workbook noneJudged` means that G1 compared **none** of
the workbook's visible worksheets with Tableau. Its message says how many there were and how many
planned: "G1 compared none of the N visible worksheets with Tableau (M planned): the run shows no
number equal to Tableau's". No number was found wrong; nothing could be compared, and a run that
proves no number does not pass. (Code: `NONE_JUDGED` and the G1 card in `crates/run/src/score.rs`.)

How G1 reads at the level of a workbook:

- `pass`: every visible worksheet passed G1.
- `fail`: a worksheet returned rows that differ from Tableau's, or no worksheet was compared at all
  (`noneJudged`). The failed checks tell the two apart: a wrong number is a failed check whose
  subject is the worksheet; `noneJudged` has the subject `workbook`.
- `notEvaluable`: none failed, at least one was compared, and some could not be.

What causes `noneJudged`, and what to do:

1. **Tableau's data could not be captured**, as for one of the 8 samples. Look at the `data`
   step's detail in the scorecard and at `data/capture.json` in the run's output directory. Check that the view URL is
   the workbook's published view and that it opens signed out (only Tableau Public capture is
   built). Then run again; `--force` runs every step even when its inputs have not changed.
2. **No worksheet planned.** Then every worksheet is blocked; read the blockers in the scorecard's
   worksheet table and in [Blocker and omission names](blockers.md).
3. **No worksheet's query could be run** (every query refused or blocked at run). The worksheet
   table names the cause for each.

Do not record an accepted deviation for `noneJudged` yourself; only a named person accepts a
deviation, with a reason.
### What the G4c checks mean

`EvidenceCheckKind` in `crates/ir/src/gates/g4.rs`:

| Check | What it compares |
|---|---|
| `text` | The lines, runs and styles of a title, text object or legend title. A title leaves out a field value the app does not have; the run's findings name the omission. |
| `legend` | A legend's kind, its entries in order, and its swatch colours or ramp stops. |
| `control` | A filter or parameter control, as displayed. |
| `axes` | Tick labels, axis titles, header labels and field labels. |
| `tooltips` | Tooltip text and styles, for the marks that Tableau's capture hovered over. A difference also fails the worksheet the zone draws ([Tooltips](#tooltips-why-a-worksheet-with-the-right-numbers-can-fail)). |
| `markColours` | Each significant colour the marks paint on one side is on the other side too. |
| `guideColours` | The colours of gridlines, zero lines, dividers, reference lines and bands, and mark labels. |
| `markGeometry` | A bar's thickness, a line's width, and whether point markers are drawn. |
| `customShapes` | Whether Tableau draws the zone's marks with custom shape images (icons). The app draws none yet (for one fully transparent image on all marks of a chart's card it paints nothing, as Tableau does, but this check does not tell such an image apart), so where Tableau does the check is not evaluable (`customShapesNotDrawn`) and names the images, and the zone's `markColours` and `markGeometry` are set aside with the same reason. |
| `memberOrder` | The order of a chart's discrete header members, one check per level of each side (`rows level 1`), compared per parent and counting members outside the view. Only members with the same text on both sides are compared; the `axes` check compares the texts. Made only with an evidence capture that reads the display order, and only for a level whose order Tableau shows: none for a hidden level (Tableau sends no text for it) or one with fewer than two members. Not evaluable when the sides' header fields differ, or when fewer than half the members have the same text on both sides. |
| `mapMarks` | On a drawn map, as many marks on each layer as Tableau draws (marks outside the view count). Not evaluable when the counts agree only in another order of the layers. |
| `mapExtent` | On a drawn map, the view: how much of it the box of Tableau's marks fills (the zoom) and where its centre is. Measured, not yet judged: not evaluable with the reason `calibrating`, and the measure in the note. |
| `mapPositions` | On a drawn map, each point against where Tableau's coordinates for it fall in the app's view; the note states the app's geocoding (km from Tableau's coordinates) apart. Measured, not yet judged (`calibrating`). |

A check whose reason is `calibrating` was measured, but its tolerance has not been set from
enough real workbooks yet. It never passes or fails a run. A map's scale (in `axes`) is
measured the same way.

A drawn map is therefore not fully evaluated yet. Its zone, and so G4c, reads not evaluable
when its only checks left are `calibrating`. It reads the same when Tableau's capture holds no
record of the map's marks; that capture was taken before marks were read, or without tooltips.
The note then gives the command to recapture it,
`rayfin-migrate oracle evidence <view URL> --tooltips 12 --out <file>`. This applies only with
the experimental maps switch on; with it off, maps are placeholders.

A G4b check names the zone and the issue: `rectangle`, `text`, `title`, `legendEntries`,
`headers`, `control`, `placeholder`, and so on. The full list is `G4bIssueKind` in the same file.

What to do about a failed visual check:

- Change the sheet's component in the generated app (see
  [after-migration.md](after-migration.md)), or
- Report it ([reporting.md](reporting.md)) if it looks like a defect in the tool.

Only a person can accept a failed check as a deviation, under their own name, in the fleet
repository. A coding agent must never create, edit or propose an accepted deviation.

## Tooltips: why a worksheet with the right numbers can fail

The run compares each worksheet's tooltips with the tooltips Tableau showed on the marks its
evidence capture hovered over (G4c's `tooltips` check, in each zone that draws the worksheet).
**A worksheet can have numbers equal to Tableau's and still read `fail`, because one of its
tooltips differs or the mark is outside the visible window.** Read the cause beside the verdict.

A worksheet's tooltips have one status (`tooltips.status` in `scorecard.json`, the Tooltips
column of the scorecard's worksheet table):

| Status | Meaning | Effect |
|---|---|---|
| `agreeing` | At least one tooltip compared, and every one agrees. | passes |
| `switchedOff` | The workbook shows no tooltip, and the app shows none on the marks hovered. | passes |
| `differing` | A compared tooltip differs, or the app shows a tooltip the workbook hides. | fails the worksheet |
| `appShowsNone` | Tableau showed a tooltip on a hovered mark, and the app shows none for the worksheet. | fails the worksheet |
| `notEvaluated` | Nothing compared, with a reason (below). | never counted as a pass |

The reasons for `notEvaluated` that you will meet most:

- `noEvidence`: there is no rendered evidence to compare with. Most often the run was given no
  `--evidence`; or G4c made no check on the zone.
- `hoverMissed`: the capture hovered marks of the worksheet but Tableau showed no tooltip on them,
  though the workbook shows tooltips. Taking the evidence again may hover other marks.
- `notDrawn`: the app draws no chart of the grammar for the worksheet, so there is nothing to
  hover.
- `notSettled`, `queryFailed`: the page was read before it settled, or the worksheet's query
  failed on live data. The message says how long the page was waited for, how many reads it
  took, and how busy the machine was. Not a verdict on the app: the run reads the page again.
- `unpaired`: no shown tooltip sample could be paired with the app by mark or text.

Others are `noRender`, `dataNotCaptured`, `throttled`, `unanswered`, `notPlanned`, `notRun`,
`notOnDashboard` and `noLayoutPlan` (the worksheet or its page has no plan, so its tooltips are
not compared; never `switchedOff`, and no Tableau input has it) (`TooltipsLine` in
`crates/ir/src/gates/run.rs`). The portfolio uses `queryNotRun`
when the worksheet had no query result to judge, even if it has a fixture tooltip line.

How this reads in the truth table (`verdict` in `crates/run/src/portfolio.rs`), for a worksheet
whose G1 passes:

- `pass`: its tooltips pass and there is no `markWindow` finding.
- `fail tooltips`: a tooltip differs. The numbers are right.
- `fail tooltips:appShowsNone`: Tableau shows tooltips and the app shows none. The numbers are
  right.
- `fail markWindow`: Tableau hovered a mark that is in the app's query rows but outside its
  visible window. The numbers are right; the finding names the row and the window.
- `tooltipsNotJudged hoverMissed`, `tooltipsNotJudged noEvidence`, and so on: the tooltips were
  not compared, for that reason. The numbers are right; the worksheet is not counted as a pass.

To see which tooltip differed:

1. In `scorecard.json`, the worksheet's `tooltips` field gives `status`, `compared`, `agreeing`,
   `differing`, `hovered`, `reason` and `detail` (the first difference: where, Tableau's text and
   the app's), for the worse mode, with `fixture` and `live` apart and `zones` naming the zones
   compared. The same `detail` is the `detail` of the worksheet's row in `truth.json`.
2. `failedChecks` holds one entry per zone, with gate `g4c`, check `tooltips` and the zone as
   subject.
3. The full comparison is in `reports/g4c.fixture.json` and `reports/g4c.live.json`: under
   `dashboards[].zones[].checks[]`, the entry whose `check` is `tooltips` lists every difference
   in `differences[]`, each with `at` (the zone, the tooltip sample and the line), `expected`
   (Tableau's) and `actual` (the app's).

### The value gate's own count

The truth table's `pass` now includes tooltips, so it is not the answer to "are the numbers
right?". Over a batch, the worksheets whose numbers are right are `pass` + `fail tooltips` +
`fail tooltips:appShowsNone` + `tooltips not judged`; the worksheets whose numbers are wrong are
the rest of `fail` (each `cause fail …` line names G1's cause). In `truth.json`, count the rows
with `ready: true` by their `g1` field (`pass`, `fail`, `notEvaluable`); a wrong number has
`failure: wrongValues`. On the 8 samples as of the merge of 2026-12-15: 81 pass, 3 fail (each on
a tooltip), 12 tooltips not judged and 8 not judged, of 104 ready; so the value gate finds 96
right, none wrong and 8 not judged.

A wrong row's `reason` is G1's cause, and its `detail` gives the row counts and what differed
first. When the cause is `textNormalization`, the values are those of Tableau but a key's spelling
is not: the detail names the column and the first pair, for example `16 keys differ only in
spelling (letter case or surrounding spaces); first in Customer Name: Tableau "Acme Ltd", app
"Acme LTD"`. That is a difference a viewer sees, and it is counted as wrong. The model keeps one
spelling of a text value for the whole column where Tableau shows each mark its own rows'
spelling. Every pair is under `diagnosis.nearMisses` in the worksheet's G1 report
(`data/scenarios/default/g1/`).

## The worksheet classes (scorecard and portfolio)

Each visible worksheet is in one of these classes (`Worksheets` in `crates/run/src/portfolio.rs`):

| Class | Meaning |
|---|---|
| **passing** | Planned, with a query, drawn whole, and passing G1, G4a in both modes and the live-data check, with a complete query module, and its tooltips pass. That is, it passes every check that could be run. |
| **passing with states unserved by name** | Passes in every state its query module serves. The module refuses the other interaction states by name, and each refused state is a failed check of the modules gate. That is, it is right in what it answers, and the rest is refused by name. |
| **passing with tooltips not evaluated** | Passes every other check, but its tooltips were not compared (`passingTooltipsUnjudged` in `truth.json`; "Passing, tooltips not evaluated" on the page). Never counted as passing. A scorecard written before tooltips were recorded puts its worksheets here too ("passing (tooltips unrecorded)" when batches are compared). |
| **accepted** | Fails only checks that a named person accepted. |
| **failing** | Not planned, has no query, is a placeholder, is drawn without part of it, or fails a check, a tooltip that differs included. |
| **not evaluated** | Nothing fails, but a check could not be evaluated (for example, there is no Tableau data). |

The [README's Status](../../README.md#status) gives the latest sample counts by worksheet
class, with tooltips included.

The batch log gives the tooltips in one line, then the reasons:

```text
tooltips, worksheets: 33 agreeing, 13 switched off, 33 differing, 1 app shows none, 36 not evaluated; 244 of 524 tooltips compared agree
tooltips not evaluated by cause: noEvidence 16, hoverMissed 11, notDrawn 9
```

(the 8 samples on the tree of 2026-12-15).

The worksheet classes do not include G4b and G4c, because those gates judge dashboards and zones.
A worksheet can be passing while its dashboard fails G4c.

## The offline plan (`migrate plan`)

The output has these parts:

- `planned` and `blocked` counts.
- `constructs`: blocker counts.
- `unservedActions`: the number of filter actions whose state the plan does not serve.
- Per worksheet: `planned`, then either `module` (`complete` or `partial`) or `blockers`.

Each blocker has three fields:

- `code`: a diagnostic code such as `PLN0207`.
- `construct`: the name to look up in [blockers.md](blockers.md).
- A message.

With `--out`, each workbook's `plan.json`, `queries/*.dax` and `derive/*.sql` files are written.

## The census report

`cargo xtask census report --dir <dir>` writes `report.md` and `report.json`. Read these sections
first:

- **Stages**: how each offline stage went per workbook (ok, failed or timed out).
- **Saved dashboards at opening**: of the saved dashboards that show a worksheet when they open,
  how many have a query behind every worksheet shown then. The tool wrote that query for a chart of
  the app; the app was not built, no query ran, and no number was compared with Tableau. A worksheet
  behind a closed show/hide button does not count; one in a zone of a pixel or two does. "Nothing
  marked unfinished" also asks that nothing shown is a placeholder or an unfinished control, and
  that the app names nothing it leaves out of the page or of a worksheet shown. A workbook is not
  counted when there is no app the report can read, or when another workbook has the same app name
  (it comes from the file name). For each workbook, in PowerShell:
  `(Get-Content report.json -Raw | ConvertFrom-Json).dashboardsAtOpening.workbooks | Format-Table id, withWorksheets, queryBehindEvery, queryNotBehindEvery`.
- **Worksheets** and **Wholly migrated**: the counts behind "planned", "complete app" and "wholly
  migrated" for your folder.
- **Held back, by cause**: for each cause family, how many workbooks and worksheets it keeps from
  being wholly migrated. Most workbooks are held back by more than one cause.
- **Held back by one cause alone**: the workbooks that one fix would complete.
- **Closure (finest causes)**: complete apps and, of them, those whose every query module plans
  ("complete and planned"; the others' unplanned modules fail by design); how many workbooks are
  1, 2, … 6+ finest causes from wholly migrated; the greedy order of causes that completes most
  workbooks first; and how far each workbook is converted, by the share of its app worksheets
  that plan and by the finest causes left. A finest cause is a plan blocker's code, construct and
  message with names and numbers replaced, or the assembler's placeholder, omission or unwired
  filter control with its reason. If the closure cannot reproduce the report's own counts, the
  section says why instead.
- **Blocking constructs**: for each planner construct, its lane (the area of the tool it belongs
  to), its workbook and worksheet counts, and the worksheets for which it is the only blocker.

`cargo xtask census closure --dir <dir>` writes the whole closure as `closure.md` and
`closure.json` (every workbook's causes at both grains, and where each occurs): the orders for
apps and workbooks at both grains, the commonest pairs of two last causes, and each cause's
count as the only, one of two or one of three causes. `--captures <index.json>` counts the
workbooks with a capture of Tableau's view; `--set-aside <prefix>` removes finest causes that
would not occur in your portfolio (for instance `"PLN0001 unstagedSource:tde"`, an old packaged
extract format of public downloads) before ranking. Run `census report` first: the closure checks
itself against `report.json` and writes nothing if it differs.

`report.json` holds the id of every workbook that ran, taken from your file names; `report.md`
holds none. Share counts and cause names only; do not share workbook ids or content
([reporting.md](reporting.md)).

## The portfolio (`fleet run`)

`fleet run` writes `portfolio.html`, `portfolio.json` and `truth.json` to the batch's output
directory. The page has these sections:

- **Truth table**: of the worksheets the tool calls ready, how many pass, fail, are refused by
  Fabric, are not judged, have their tooltips not judged and are blocked at run; then the
  worksheets blocked at plan, with their causes. Workbooks marked `control = true` in the manifest
  are counted separately. The batch log prints it as
  `truth: ready 104: 81 pass, 3 fail, 0 refused, 8 not judged, 12 tooltips not judged, 0 blocked at run`
  (the 8 samples as of the merge of 2026-12-15; `; N blocked at plan` follows when some are),
  then one line per workbook and one `cause …` line per cause (`cause fail tooltips: …`,
  `cause tooltipsNotJudged hoverMissed: …`). A `fail` is a wrong number only when its cause is
  not a tooltip one; see [The value gate's own count](#the-value-gates-own-count). Under the
  totals, a line counts the right worksheets (G1 passes, whatever their tooltips) by the
  [strength of their pass](#how-much-a-pass-shows):
  `right by strength: N varying, N constant (N of them only 0, 1, 100 or missing), N single row, N keys only`.
- **Wholly migrated**: three lines, then the causes that hold the rest back:
  - `wholly migrated (the app's worksheets, tooltips agreeing): N of M workbooks`: the app is
    complete, every worksheet a viewer can reach plans and is shown, and the tooltips of each one
    agree with Tableau's or are switched off on both sides. A worksheet whose
    tooltips differ or were not compared holds its workbook back, by the cause
    `tooltips:differing`, `tooltips:hoverMissed`, `tooltips:noEvidence`, and so on.
  - `every worksheet of the plan also plans (and a complete app): N of M`: every worksheet the data
    plan holds, reachable or not, plans; tooltips are not part of it.
  - `wholly migrated and proven (every app worksheet passes G1): N of M`: wholly migrated, every
    app worksheet's numbers are right (G1 passes), and the run left no gate unevaluated for want
    of an input you can give (a run that reads `passed, not fully evaluated` is never proven).

  The census cannot hover, so its report reads
  `wholly migrated as planned (tooltips not evaluated): N of M workbooks`: at least a run's
  number, never less.
- **Worksheets**: the classes above, with the causes for worksheets not evaluated, and the
  tooltips in one line with their reasons.
- **Work plan**: the constructs that keep the most worksheets from being planned or drawn.
- **Placeholders by construct** and **Omissions by construct**.
- **Failed checks by gate**, and **Gates over the workbooks**: which gates judged which workbooks,
  and why not. A failed check is one subject and one kind of failure, as the scorecard lists it:
  the layout gate (G4b) counts a zone's issues of one kind once and a dashboard's console errors
  once, so its count can differ from the number of zone issues in `reports/g4b.<mode>.json`. The
  modules gate counts each state a partial module refuses by name as a failed
  check (in brackets, `unserved` in `portfolio.json`); a workbook's modules report
  (`reports/modules.json`) judges only the states its modules serve, so it can read pass where
  the gate fails.
- **Workbooks**: one row per workbook, with its result and a link to its scorecard. A workbook
  whose run did not finish (it was cut off, or left no scorecard that can be read) reads
  `did not finish`: it is counted on its own line, apart from `failed`, its worksheets are not
  counted or judged, and nothing is read from its directory. The batch does not pass while one
  remains; run it again.

`truth.json` has one row per worksheet, with its verdict and cause. The verdicts are `pass`,
`fail`, `refused`, `notJudged`, `tooltipsNotJudged`, `blockedAtRun`, `blockedAtPlan` and
`notReady`. Each row also carries `g1` (the value gate alone), `tooltips`, `tooltipsCause` and
`tooltipsCompared` (`[compared, agreeing]`). When there are unpaired samples, `tooltipsUnpaired`
holds `[unpaired, outside_window]`, separately from the comparison counts. A row whose G1 passed
has its `strength`.
