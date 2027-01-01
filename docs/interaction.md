# Interaction: from a plan under one state to an app a viewer can change

Status: **built for parameters, the clock and filter controls, on both sides.** The data plan
carries a query module per worksheet (Decisions 1 and 2), the generated app renders it and
answers a change of state with the planner's query (Decision 3), and gate G3 drives the app and
checks what it sent (Decision 4), in fixture and live mode
([record](spikes/parameters.md)). A filter a viewer can change is an input, its state a
predicate, written through one slot form per shape, and a module's variant can be chosen by
whether a filter keeps every row ([record](spikes/filters.md)); the app gets the planner's
modules as they are, filter inputs included, and holds each filter's state in its store
(`state/filters.ts`). The controls are built: a parameter control sets its input and a filter
control its filter in the store, so the queries reading them re-run, and G3 checks the result
through the store ([record](spikes/visual-coverage.md#controls)); a filter control is wired only
where the plan made its filter an input, and otherwise counts as a placeholder. **Built in the
plan, not yet in the app:** a filter action is an input of its targets, and a control's domain is
a module over the other filters' inputs ([record](spikes/filters.md)). Until the app reads them,
a selection does not set an action input and a control lists only the members the saved state
names. This is the contract between the data path and the app.

Read first: [Parameters](architecture.md#parameters), [the generated app](architecture.md#8-the-generated-app),
[gates](validation.md#gates) (G3) and [performance](performance.md).

## The problem

Phase 2 plans a worksheet for one state of the dashboard: the saved state, or the state after a
scenario's steps. The parameter's value and each filter's members are written into the query, and
the plan records what a viewer could change:

- per parameter and per place it is read, whether another value changes a `literal`, a `column`
  or the query's `shape` (`WorksheetPlan.parameters`);
- per filter, whether a control or an action can change it (`QueryFilter.interactive`,
  `QueryFilter.origin`);
- per set, the actions that change its members (`QueryPlan.sets`).

A viewer of the app changes those things. Each change must issue the query the planner would have
made for the new state, at once, without the planner. The app cannot carry the planner, and it
must not compose DAX from strings.

## What the samples say

From a count over the 8 samples ([record](spikes/parameters.md)), planning each worksheet under
every value of each finite parameter domain and comparing the query texts with literals replaced
by a slot:

| Worksheets that read a parameter | 68 of 113 |
|---|---|
| One query text for every value | 61 |
| 2 to 4 texts | 7 |
| More | 0 |

Texts multiply only over parameters whose effect is `shape`. No worksheet has two of them. The
worst case is one `shape` parameter beside three `literal` ones: 1,344 states, 4 texts. On 2
worksheets an open string parameter is compared with constants, so which text applies is a
condition on the value. For blocked worksheets the counts are lower bounds.

The same count for filter controls and actions ([record](spikes/filters.md)):

| Worksheets a filter control or an action can change | 75 of 113 |
|---|---|
| One query shape in every state | 61 |
| Two shapes | 15 |
| More | 0 |

- All 15 are in one sample, and for one reason: a context filter that removes rows changes how a
  FIXED value must be computed (a physical column becomes a query measure). The test that
  selects the shape is "this filter keeps every row".
- With parameters and filters together the worst worksheet has 6 query texts in that count. (A parameter that selects a column gives a variant per value instead: up to 12 in one module.)
- One filter group's state changes up to 16 worksheets at once, and one parameter is read by
  many. Inputs are therefore the workbook's, not a worksheet's.
- A selection of several marks filters by **tuples** of the action's fields, not by each
  field's members separately.
- Many action targets have no filter in the saved state: the place for the action's filter must
  exist in the query even though the saved state writes nothing there.
- Range filters occur on dimensions (dates and numbers, each bound optional, with a rule for
  nulls) and on measures (after grouping), and member filters also sit on derived levels (a date
  part, a bin).

So the common case is one text with typed holes, and the design optimizes for it without
excluding the rest.

## Decision 1: the planner emits a module of templates, by construction

**Inputs.** The data plan lists the workbook's inputs once (`DataPlan.inputs`), each with a
stable id. There are two kinds today: a parameter (its type, domain and saved value) and the
clock. Later kinds are a filter a control sets, an action's target and a set's members. A
worksheet's module refers to inputs by id.

**The clock** (`PlanInput::Clock`) is `clock:TODAY`, a date, and `clock:NOW`, a date-time to the
second. It has no domain and no control. Each carries the reading the plan was made under, a
time zone (the IANA name of the Tableau site's zone the plan was made under: configuration of the
portfolio, never the viewer's, and never guessed) and an expiry: a
result that reads `clock:TODAY` expires at the next midnight of that zone, and one that reads
`clock:NOW` on every query. Whoever supplies a state supplies one reading, so `clock:TODAY` is
always the date of `clock:NOW`.

- Each place a query reads the clock is a `literal` slot.
- A date part that only rises with the date (the year; a truncation to year, quarter, month or
  day) compared with a constant is a variant with a `compare` test. A part that does not rise
  (month, day, weekday) leaves the module partial.
- A filter member or bound computed from the clock (`QueryFilter.computed`: the year of today,
  today less 30 days) is written as that expression around the slot.
- **The app writes the reading as a literal**, taken once per page load or refresh. It never
  calls the engine's clock inside a query. Every sheet of a dashboard then agrees on today, a
  cached result is keyed by the reading, and conformance can check the text. A gate sets the
  reading to the capture's time.
- Not verified against Tableau: no sample reads the clock on a visible worksheet
  ([record](spikes/functions.md#the-clock)).

**A module.** Beside its query for the saved state, a worksheet has a **query module**
(`WorksheetPlan.module`): the inputs it reads and a list of **variants**. The first variant whose
condition holds is the one that applies, and the saved state's variant is first.

- A **served** variant has a **template**: the planner's own DAX, emitted with holes where the
  state's values went. A template is a sequence of segments: text or a **slot**, and later an
  **optional** group. It has its own result columns, because a variant can return other columns
  than the saved state's.
- An **unserved** variant has the constructs the planner raised when it planned the worksheet in
  those states, and nothing else: the input, its values or the comparison's outcome, and the
  construct names. No DAX.
- A condition is a boolean test over the states of inputs, never a key of values:

  | Test | Holds when | For |
  |---|---|---|
  | `oneOf` | The input's value is one of the listed values | A list parameter whose value changes the query's shape |
  | `compare` | A comparison of the input with a constant has the stated outcome | An open parameter the planner folded a comparison on |
  | `keepsAll` | The input's state keeps every row, or does not: the test carries its outcome, because a condition has no negation. It reads the state alone | A filter that changes the shape, which in the samples is always this test |
  | `hasNull` | A selection holds a null, or does not | A selected mark with a null, which is unserved |

**A module is complete or partial. A worksheet is never blocked because of its module.**

- The plan for the saved state is what Phase 2 proves against Tableau. Planning the variants
  never changes it: the saved-state plan of every worksheet in the samples is byte-identical
  with and without modules, and a test asserts it.
- A module whose variants are all served is `complete`. One with an unserved variant is
  `partial`: the sheet works in its saved state and in every served state, and says plainly, for
  an unserved state, which option is not available and why. That is closer to the original than
  a placeholder, and a better start for whoever finishes it.
- A partial module is not a pass of anything. `migrate plan` reports modules complete and
  partial per workbook, and each unserved condition with its constructs and a stable name
  (the worksheet, and `module:<condition>`). Decided, not built: a run counts each unserved
  condition as a failure that a named person may accept ([validation](validation.md)).
- Above 16 served variants, or where the states cannot be enumerated, the module serves the
  saved state's variant and every other condition is unserved (`parameter:variants`). That is
  the module's own limit: no blocker is raised, and the planner could plan those states.
  `--experimental-partial-bound` (off by default) instead keeps the first 16 texts when there
  are more: the saved one, then by fewest changed selecting inputs in a text's nearest state,
  breaking ties by input order and value order within each input.
  Fused groups use the flag-off modules; a member sends its own query in a newly served state.
- Over the samples: 98 modules are complete and 3 partial. Two partial modules have states the
  planner cannot plan (8 conditions). One is above the bound (a matrix whose two parameters
  give 29 further conditions). The largest served module has 12 variants, one per value of a
  12-value parameter that selects a column.

**The template is produced by the emitter, not recovered from finished text.** Where the emitter
would write the value of a parameter, it writes the slot instead: there is one emitter, with a
switch between writing the value and writing the slot. A parameter's value reaches the text by
four routes, and each has the switch: an expression node (measures, every grain of a union of
grains, layer copies, Measure Values and Measure Names, table calculations, the filter on a
table calculation, a FIXED value computed in the query, the code of a true-or-false value), the
result column of a parameter shown on the view, a list of values in a filter, and the count of
a top N. A template rendered with the planned state's values is byte-identical to the query
Phase 2 emits. That is a test, and it holds for all 101 planned worksheets of the samples and
for every fixture.

**Slot forms.** A slot names an input and a form. Built: `literal`, `members`, `range` and
`measureRange` (filter controls), and `members` and `tuples` for filter actions. Each is a form the emitter already writes for a fixed state. The canonical text,
normalisation and size rule are in [the filters record](spikes/filters.md#slot-forms-canonical-text-decided):

| Form | Written as | For | Built |
|---|---|---|---|
| `literal` | One typed literal | A parameter's value; the count of a top N | Yes |
| `members` | `TREATAS({…}, column)`; for an exclusion the emitter's `NOT IN` form. The column may be a derived level (a date part, a bin) | A filter on listed members | Yes |
| `tuples` | `TREATAS({(…), (…)}, columns)` | A filter action on several fields: one tuple per selected mark | Yes |
| `range` | `FILTER(ALL(column), bounds)`, each bound optional, with the filter's rule for nulls | A range filter on a dimension | Yes |
| `measureRange` | A condition in the `FILTER` over the grouped result | A range filter on a measure, applied after grouping | Yes |

- A filter that keeps every row is written as nothing at all, never as a filter that matches
  everything. So a filter's slot sits in an optional group, which the renderer writes exactly
  when all the group's tests hold. One text then serves the filter in every state, at no cost
  when it is not applied.
- An action's target has a slot even where the saved state has no filter.
- **A filter input's state is a predicate** (`all`, `in`, `notIn`, `empty`, `range`, `tuples`),
  and the renderer normalises it, in both languages: values sorted in the plan's literal order
  (text by UTF-8 bytes, reals by their decimal text, dates by ISO text), duplicates removed, an
  inclusion of nothing as `empty`, an exclusion of nothing as `all`. Whoever sets the state
  does not normalise. The conformance artifact holds the cases where two languages could
  disagree (a character outside the Basic Multilingual Plane, upper and lower case, `10`
  against `9.5`).
- **More than 1,000 values in a state is unserved** (`module:<input> size`, construct
  `filterSize`), until the cost of a long list is measured. The renderer cannot turn a long
  inclusion into an exclusion, because it does not know the domain; the control keeps Tableau's
  own form.
- **A module can be specialised**: given states for some of its inputs it becomes a module over
  the rest, and rendering the specialised module equals rendering the original for the
  combined state (asserted over 1,734 conformance cases). The app does not use it: it gets
  every module as the planner wrote it, filter inputs included.
- **The conformance states do not multiply.** Per module: the saved state, each input alone at
  its awkward states with the others saved, the separator states, and the variant-selecting
  combinations when there are at most 64; at most 256 states per module and, past 2,048 in a
  workbook, an equal share per module. What is left out is counted in the artifact (`excess`).
- The members a filter control lists come from a query of their own (the domain, under the
  filters Tableau applies to it), planned and gated like a worksheet's. The planner's side is
  built (`WorksheetPlan.controls`) and proven in 99 of 99 captured control-states. It is a
  module over the other filters' inputs, never its own (`ControlPlan.module`); 78 of the 99 are
  rendered from it.

**Literals have one form per type**, because the app's encoder must produce the same bytes as the
planner:

| Type | Form |
|---|---|
| Null | `BLANK()` |
| Boolean | `TRUE()`, `FALSE()` |
| Integer | Digits; a negative one in parentheses; the smallest as `(-9223372036854775807 - 1)` |
| Real | The shortest text that reads back as the same value, written out without an exponent, in parentheses when negative. `0` and `1.50` are not this form and are refused |
| Text | In double quotes, a double quote doubled, everything else as it is |
| Date | `DATE(y, m, d)`; a year before 1900 is refused |
| Date and time | `DATE(y, m, d) + TIME(h, m, s)` |

**Design columns are the union over the variants**: an app that can read a column for each of
four values needs all four staged. A consequence to know: a variant's query can name a result
column after another value's, because derived columns are shared by definition. The data is
right and the name is not meaningful. The app binds result columns by column instance, never by
name ([queries](architecture.md#assembly)).

## Decision 2: the module is checked against the planner, state by state

The module must give, for every state, the text the planner gives, or say that the state is not
served exactly where the planner blocks. That is checked, not assumed:

- **Conformance.** For a set of states, the module's rendered text is compared byte for byte
  with the planner's query for that state. For a state under an unserved condition the module
  must say unserved, and the planner must block, except above the bound, where the module is
  unserved by its own limit. The set: the saved state; every captured scenario; every value of
  every finite domain that changes the shape; for an open domain, a value on each side of each
  folded comparison; for each slot, the awkward values of its type. A difference names the
  worksheet, the state and the first differing position.
- The artifact (`conformance.json`, written by `migrate plan --out`) holds the literals (38
  values, each with its text or its refusal) and the cases (a state, the planner's query and
  the module's rendering). It is what the app's renderer will be held to: the TypeScript side
  has no query logic of its own beyond writing the slot forms.
- Conformance needs no Fabric and no Tableau, so it runs on every worksheet, including those
  whose data Tableau did not return. Over the samples it holds in all 654 states: 610 where the
  rendering equals the planner's query, 15 where both refuse, and 29 above the bound.

**Why G1 alone is not proof of a module.** Each worksheet is planned once, in the saved state,
and its module is rendered for each captured state without planning again. Rendering a template
with **another** state's values, or through the variant another state selects, must fail the
gate wherever the text differs.

| Sample | States | Rendered for the right state | With another state's values | Through another state's variant |
|---|---|---|---|---|
| 34 modules, parameters that change literals, columns and one shape | 6 | 194 of 194 pass | 187 of 194 fail | 15 of 15 fail |
| 27 modules, 17 with 3 variants over a 3-value switch | 3 | 81 of 81 pass | 45 of 51 fail | 45 of 51 fail |

The wrong renderings that pass are the point. On the first sample 3 have identical text (not a
deviation) and 4 are coincidences of the data. On the second all 6 are worksheets that show
only whether a change is positive or negative, which both states agree on. A pass of the gate
can be a coincidence of the data; equality with the planner's text cannot. Both are required:
conformance proves the module is the planner, and G1 proves the planner is right.

These runs are also the first proof against Tableau of two rules: the fold (what a parameter's
value decides is decided when the worksheet is planned: a group-by and a measure's branch, in
three states) and a parameter that selects a column (12 variants; 5 of its values exercised).

## Decision 3: inputs are the app's state, typed, and the code reads like it

Built for parameters, the clock and filter controls. The assembly input carries the workbook's
**inputs** (id, kind, type, domain, default; for a filter its shape, value types, what sets it
and its saved predicate) and, per query module as the planner wrote it, its **variants**
(condition and template, or the unserved condition) and the fields each variant returns. The
filtered column is in the module's slot, not in the input. Which actions set a filter is not
built (action inputs).

What the assembler emits is what a developer would write. A sketch, synthetic (the committed
example app has a module with two variants: `examples/generated-app`, `queries/`):

```ts
// queries/revenue-by-region.ts
export const revenueByRegion = defineQuery({
  name: 'revenue-by-region',
  inputs: { year: parameters.year, segment: filters.segment },
  dax: ({ year, segment }) => dax`
    EVALUATE
    SUMMARIZECOLUMNS(
      'Orders'[Region],
      ${members("'Orders'[Segment]", segment)}
      "Revenue", CALCULATE(SUM('Orders'[Amount]), 'Orders'[Year] = ${year})
    )`,
  fields: { region: { column: "Orders[Region]", type: 'string' }, revenue: { column: '[Revenue]', type: 'number' } },
});
```

- `dax` is a tagged template whose holes accept only typed fragments (`DaxLiteral`, a filter
  fragment or nothing). A string cannot be interpolated; the type system refuses it. Literals are
  encoded by type, as today.
- `members`, `tuples` and `range` are the library's slot forms. Each returns its fragment, or
  nothing when the input keeps every row, together with the separator the text needs.
- Several variants are a `switch` on the input in the same function, one template per case. A
  reader sees every query the worksheet can issue.
- An unserved case returns no query but a typed reason. The sheet then shows, in place of the
  chart, which option is not available and the constructs that block it; the control still lists
  the value, as the workbook does. A developer who implements the case replaces that return with
  a query.
- The renderer of slots and literals is the library's (`packages/kit/src/dax/`), written once,
  and is held to the planner byte for byte in three places: a committed artifact of synthetic
  workbooks in CI (377 states and 88 rows of the filter forms), each workbook's own
  `conformance.json` in the app gates (the `modules` gate, every state the planner wrote,
  filter states included), and the 8 samples (2,048 of 2,048 states, 1,394 of them changing a
  filter: 1,989 identical texts, 15 unserved by both, 44 unserved by the module's bounds).
- **A module a person has changed is theirs.** The `modules` gate and G3 still check it, report
  it as changed by hand, and fail where its text is no longer the planner's; on an app that has
  landed, that is information for its owner, as a redrawn chart is.
- A sheet calls `useQuery(revenueByRegion)`. The module names its inputs, so the hook subscribes
  to exactly those and a change to any other input neither re-renders nor re-queries the sheet.

State lives in `state/`:

- `parameters.ts`: one typed entry per parameter with its domain and default
  (`defineParameters`). Built. A control reads and sets one with `useInput`; `set` refuses a
  value outside the type or the domain.
- The clock is two inputs the store sets itself: it reads once at page load, and again only at
  the viewer's first change of an input after midnight in the plan's time zone (which the
  generated `state/clock.ts` sets before any module reads the clock), or on an explicit refresh. Nothing
  redraws by itself at midnight. "Every query" as an expiry means at each reading of the
  clock, so that every sheet of a dashboard agrees on the time.
- `filters.ts`: one entry per filter a viewer can change. A filter shared through a filter group
  is one entry, read by every worksheet in the group. Built: the store holds a predicate as the
  control set it (selection order kept); the renderer normalises, and a change is a change of
  the normalised predicate. A state above the size bound shows the unserved notice and issues
  nothing.
- `actions.ts`, generated (action inputs): each action as a function from a selection on its
  source to a change of state: a filter action sets its target filter (to the selection's
  tuples, or on clear to what the workbook says: every value, no value, or the last selection);
  a parameter action sets a parameter from a field of the selected mark; a set action replaces,
  adds to or removes from a set's members (not built). The file declares each action with the
  library's `defineFilterAction` or `defineParameterAction` (its sources with the result columns
  each pane's marks carry, its targets and its clearing), and one `selectOn` or `selectOnce`
  registration per source chart. Each source sheet imports its registration by name and passes it to `useSelectOn`,
  which returns its controlled selection and commit callback. Commits apply the selection, inputs
  and highlights together. A developer changes an
  action by editing its declaration or the registration's list. It is built from the data plan's
  action record (`DataPlan.actions`: planned sources only, a mark's columns by pane number) and
  the semantic model's parameter actions. A target the plan does not serve is set to a state
  that keeps no row, so its module shows the unserved notice by name. A parameter that nothing but
  zones reads has an input only where a dashboard follows it, which needs something that sets it.
  A parameter action writes its parameter's input and adds no module or variant
  (`state/parameterActions.ts`: the selected marks' values combined by the action's
  aggregation, `attr`, `sum`, `min`, `max` or `count`, then checked against the parameter's
  domain). The planner applies the same rule to a scenario's selection and checks the value it
  sets against the one Tableau reports. An action whose source sheet's marks do not carry its
  field sets nothing in Tableau, and is not declared on that source. The app refuses a
  selection by name (`Construct::Actions`, ASM0406) on a source whose action it cannot answer:
  a pane it cannot place, a clearing it does not know, a map source, an aggregation it does not
  have, or two actions writing one input differently; a selection on a mark whose pane lacks an
  action's field is refused with no change of state. On-select filter and parameter actions are
  wired, as are on-select highlights on named fields: these dim non-matching marks on drawn
  targets without filtering. A source that is also a target highlights its own matching marks
  and matching marks on any other source that is also a target. A select from another source
  replaces that action's highlight; adding marks on the same source extends it. A filter
  selection clears its co-sources in the current dashboard. When two different filter actions
  write a common field on a target, the last selection releases the older filter on that target.
  The older selection is cleared if all of its filter actions are fully released. A selection that
  sets a parameter also clears the selection of another sheet of the dashboard that had set it, when
  each action of that sheet either sets a parameter that keeps its value on clearing or starts a
  highlight the selected sheet starts too. A selection is not held when each action of its sheet sets a
  parameter that keeps its value on clearing, and the page's test of when the sheet is shown (`shown` of
  `SelectionScope`) says after the click that it is not; any earlier selection of that sheet then goes too.
  The generated page writes such a test, from the parameter values that show the sheet's zones, only for a
  sheet with such actions whose every zone on the dashboard follows a parameter, one of which the sheet sets.
  A sheet that also stands in a zone that is always drawn, or in a panel with its own button,
  gets none, and its selection is held as before. A deselect does not restore released filters; selecting
  on their sources again reapplies them. A chart uses `selectOnce` when a filter action on select
  targets the chart itself and not a whole dashboard, sends only literals to fields that hold
  unlike ones (TRUE to FALSE, say) and shows every value on clearing, and the chart's marks carry
  the sent field. Unless an action refuses it, its click runs every action and then clears each
  one, in one change, so no mark stays selected. Each source the
  app draws lists unwired actions or parts as omissions (ASM0406) named for why: on hover
  (`activationHover`), from the tooltip menu (`activationMenu`, which the workbook writes with
  no activation type) or one the tool does not know (`activationUnknown`); a URL,
  navigation or set action (`urlAction`, `navigationAction`, `setAction`), or a kind the tool does
  not know (`actionTypeUnknown`). A navigation action written as a `nav-action` element is not
  read: the extract stage reports the element (`TWB0101`) and no source names it. A highlight
  without a plan record uses `highlightAction`.
  A drawn source missing from a record uses `highlightSourceUnplanned`, unless the plan refuses
  the whole action. All-field or date-time highlights use `highlightAllFields`, unresolved fields
  use `highlightField`,
  source panes or fields the app cannot join use `actionPane` or `actionField`, and targets left
  out use `highlightTarget`. A filter action the data plan cannot serve uses
  `filterTargetUnplanned` (no worksheet it filters is planned with its filter),
  `filterSourceUnplanned` (the drawn source has no planned query) or `filterTargetNotDrawn` (no
  worksheet it filters is drawn from a planned query). The app leaves a filter action out as
  `selectionFieldAbsent` on a source whose click also sets a parameter, when no mark there carries
  all its fields. On a drawn source whose marks carry its field, an on-select parameter action uses
  `parameterUnread` when the app has no input for its target parameter. The app has one only where
  it can read the parameter's type and saved value, and where one of these reads it: a query, a
  text zone, the title of a zone or worksheet, a parameter control, a reference line or band (also
  on a worksheet that the app shows as a notice), or a dashboard that follows it for its zones. A
  tooltip or mark label alone makes no input; it can show a saved alias, string or integer when
  the parameter opens with that value. A parameter action that sets its parameter the same way from
  the same marks as another is not left out: the other is wired for it on that source, lists it
  in `standsFor`, and an info diagnostic names the pair (`parameterDuplicate`), since a selection
  applies the two once. A source the app draws as a placeholder has no marks to
  select: each action naming it is listed there as `sourceNotDrawn` (with the source's blockers),
  as a whole when it has no drawn source left. None is a refusal: the
  selection still applies the source's actions on select, as the click does in Tableau. An
  action whose workbook writes no activation type is Tableau's tooltip-menu action: a click does
  not fire it (none of the six such actions that could be clicked fired, while the typed actions
  on the same click did), and its caption is a link in the tooltip that runs it ([record](spikes/filters.md#eighteenth-pass-an-action-with-no-activation-type-runs-from-the-tooltip-menu)).
  One exception: a pane with no dimension at all (`noDimension`, the hole of a donut). Tableau
  filters nothing when its mark is selected. In the app, the filter action does not refuse a
  selection of only such marks: it sets nothing and logs a diagnostic. On a chart whose layers
  draw the same rows, Enter and Space do not say which layer, so which pane, drew the mark; the
  same rule applies then when the source lists panes and none has a dimension. The Tableau
  evidence is two clicks on the hole, on one workbook's saved state: each selected the hole's
  one mark, and no worksheet differed from the saved state.
  A selection mixing it with marks from a pane with a dimension is still refused by name.
  G3 cannot click the hole (its selection carries no field the app could click by), so the
  filter no-op is proven by the kit's unit test, not by a gate.
- A set's members are state when an action can change them. The saved members stay a physical
  column; changed members are a `members` filter on the set's field in the query, which is one
  more input and no new column. This needs its own proof.

Controls are library components bound to a state entry (`ParameterControl` and `FilterControl`,
built on `SelectControl`, `SliderControl`, `RangeControl` and `TypeInControl`), placed in their
zones by the layout plan like any other zone. The
members a filter control lists come from a query of their own (the domain, under the filters
Tableau applies to it: all values, or only relevant values), planned and gated like a worksheet's;
until that query is built, a control lists the members its saved state names.

## Decision 4: G3 drives the app, not the planner

G3 is G1 after an interaction, on what the app actually sent.

- The gate loads the app, sets changed inputs through the app's own state functions and clicks
  the marks selected in the scenario's end state. It takes the query each worksheet issued and
  its result. It drives those final selections in the order of their last selection steps, not
  the history of the selections. In particular, a cleared selection is read undimmed at the end
  when the capture read highlights; the earlier click and clear are not replayed.
- The state probe (`globalThis.__rfmState`, version 2) also exposes `highlights()`. It reports
  drawn charts in chart-id order, with whether dimming is active and which real rows stay
  undimmed when it is. With no dimming, the chart reports no rows. A date in a row is reported as
  its ISO text: the harness reads the probe by value, which would turn a `Date` into an empty
  object and fail every date-keyed highlight.
- **Affected worksheets** (those whose module reads a changed input) must issue a query, and its
  result must equal Tableau's for that scenario by G1's rules. The text it issued must equal the
  planner's for that state: conformance, on what the app actually sent.
- A worksheet whose state is unserved must show that it is, and issue nothing.
- **Unaffected worksheets** must issue nothing, and what they show must be unchanged.
- It runs in fixture mode against Tableau's rows for the scenario, and in live mode against the
  deployed model, as G4 does.
- A scenario Tableau's capture cannot support (a story-only sheet) is not evaluable for that
  worksheet, by G1's existing rule. A view Tableau draws with no marks is evidence, not a gap:
  the app must draw none either.
- **A scenario is a user action Tableau accepted and whose resulting state was read.** A step
  the Embedding API refused (`apiError`) or that matched no mark (`noMatch`) is recorded by the
  capture as the scenario's failure, with the step. Such a scenario is never judged. The report
  lists it apart (`notScenarios`, with the cause and the step) and the run's coverage counts it
  as `notAScenario:<cause>`, so it never silently leaves the totals. Other failures of a
  capture (a timeout, say) are the capture's, not Tableau's refusal, and do not make a scenario
  "not a scenario". The case that settled it, on the `hr` sample: six steps that select a
  field's Null member by value. Tableau refuses `null` and matches nothing for `%null%` or
  `"Null"`. Clicking every mark drawn never selects that member either. No user action reaches
  that state, so there is no click whose effect the app must match.
- **A selection a parameter action took is judged by what it changed.** Tableau can drop a
  selection once a parameter action has taken it. When the capture records that a step selected
  no mark and changed parameters (`stepEffects`), and the state it reads holds no mark on the
  worksheet, the planner sets each changed parameter to the value Tableau reports (refusing a
  parameter no on-select parameter action of the worksheet sets) and applies no filter action.
  The app does not click: the store sets the parameters, and G3 judges the parameter values and
  the changed data. On the `drill` sample a selection by value changed one of the map's two
  parameters and a click changed both, so the two are not interchangeable and each is judged
  on its own capture. The evidence for this rule is three scenarios on one workbook, all on the
  same map. A capture without `stepEffects` keeps the old refusal ("reports no mark selected")
  until it is retaken.
- An affected worksheet whose query is refused by its guard fails, with the guard's message.

On the dashboard where Tableau's capture read highlights, G3 also checks each chart of the
grammar (including composites that draw one). A target reached by an active action must be
dimmed and keep exactly Tableau's distinct tuples undimmed, projected on each pane's dimensions.
For one action, the last clicked source wins. A clicked chart's own selection is ignored unless
it highlights itself; then its selected and highlighted rows are checked together. A chart
nothing highlights must be undimmed. An active Tableau highlight without a corresponding app
action fails unless a clicked source declares a left-out action. Checks are not evaluable for
an active highlight on a map or non-chart layer, two reaching actions, own selection beside
another source's highlight, nothing matched, an omitted action on a clicked source, a capture
failure, a missing or unmapped pane column, a non-finite value, a click not based on Tableau's
selection, a version-1 probe, or a chart absent from the probe. Whole-chart dimming when the
chart lacks the action's fields (P2(i)) is also not judged. A not-evaluable highlight does not
change the sheet's outcome; a differing highlight fails it. A click on a mark covered by another
layer's marks fails before any highlight is read: `every mark that has {"<field>":"<value>"} is
covered (at its centre: path of <layer>)`.

As built (`rayfin-migrate assemble`, fixture mode always, live mode with `--live-model`):

| Sample | Mode | Affected worksheets passing | Unaffected worksheets silent |
|---|---|---|---|
| three captured states | fixture and live | 26 of 26 | 20 of 20 |
| six captured states | fixture and live | 169 of 169 | 11 of 11 |
| filter controls: context filters, six states | fixture and live | 48 of 48 | 44 of 44 |
| filter controls and a parameter, three states | fixture and live | 26 of 26 | 20 of 20 |
| range and member controls, five states | fixture | 16 of 16 | 11 of 11 |
| | live | 14 of 16: 2 refused by the planner's full-range guard | 11 of 11 |
| a map's controls, four states | fixture and live | 7 of 7 | 2 of 2 |

Eight deliberate edits to generated modules each fail and are named:

- Queries: a variant that reads another variant's column (the text differs at a stated byte),
  a module that ignores its input (it issued nothing), and a module that reads an input it
  should not (it issued queries where it must be silent).
- Filters: a control wired to another filter's input (the text differs at a stated byte, or
  nothing is issued where the other input did not change), a sheet of a filter group that
  ignores the shared input (it issued nothing), and a member form that drops the null member
  (the `modules` gate fails, naming the state with a null alone; no captured state holds
  a null).
- Highlights: using another dimension in a target's action fails with
  ``the chart `<worksheet>` in scenario `<scenario>`: [<key>]: 0 app, 55 Tableau; missing [{"<key>":"<value1>"},{"<key>":"<value2>"},{"<key>":"<value3>"}]; extra []``.
  Dropping the target produces the same counts, with `the chart is not dimmed;` before them.
  No captured case could move it to an unaffected chart already subscribed to another
  highlight, so the unexpectedly dimmed chart is proven synthetically:
  ``the chart `<worksheet>` in scenario `<scenario>` is dimmed, but Tableau leaves it undimmed``.

The self-highlight on `<worksheet>` agrees with the capture, but its captured highlight
equals its own selection. Removing the self-target is not observable in that case. The
missing-tuple check for a self-target is proven synthetically with a brush that includes
more than the selected tuples:
``the chart `<worksheet>` in scenario `<scenario>`: [<key>]: 1 app, 2 Tableau; missing [{"<key>":"<value>"}]; extra []``.

Scenarios at the saved state with no recorded highlights drive nothing and are listed
(`atSavedState`). The earlier query and filter examples above did not reach an unserved
state; unit tests exercise that check. On its first live run the gate found a defect no
other gate had: an empty result from the validation endpoint carries no column names, and the
library's decoder rejected it.

Speed after an interaction is G5's: state change to all affected visuals redrawn, against
Tableau's time for the same step.

## What an interaction costs, and the rules that keep it low

- Only modules that read a changed input re-query. This follows from Decision 3 and is checked by
  G3.
- The connector's floor is about 0.4 s and three calls in flight cost about one
  ([performance](performance.md#where-the-time-goes)). The data layer bounds calls in flight; on
  an interaction, the worksheets in view go first.
- Results are cached by rendered text for the session, so returning to a state costs nothing.
- A superseded request is abandoned: a result for a state the viewer has left is never drawn.
- A control that changes continuously (a slider, a typed value) settles before it queries.
- Worksheets that share inputs, grain and filters are candidates for one fused query; fusion is
  designed in [performance](performance.md#levers) and is not part of this document.

## Order of work

1. **A count for filters and actions.** Done ([record](spikes/filters.md)).
2. **Templates and variants in the plan** for parameters, with render equal to emit and the
   conformance set. Done, on two samples ([record](spikes/parameters.md#query-modules)).
3. **The module and the state in the app**: the renderer held to the conformance artifact, `dax`
   and the `literal` slot form, `defineQuery` with inputs, `state/parameters.ts`, a sheet's
   unserved state, conformance in the app gates. Done. `ParameterSelect` in its zone is next,
   on the store.
4. **G3 for parameters** on the samples with three and six captured states: the states replayed
   through the app. Done, in fixture and live mode.
5. **Filter controls**, then **filter actions**, then parameter and set actions, each in the same
   steps: the slot forms and `keepsAll` in the planner, the app, G3. **Filter controls in the
   planner: done.** Rendered from one plan per capture, every gated worksheet passes in nine
   captured states (171 worksheet-states), among them all 15 worksheets whose FIXED value
   becomes a query measure when a context filter removes rows; the wrong variant fails 65 of
   68. The app's half: the forms, normalisation and both tests in the library, held to the
   planner on 88 form rows and 2,048 sample states; `state/filters.ts`; every module as the
   planner wrote it, no specialisation; G3 for filter controls on two samples. Done.
   **Filter actions in the planner: done**: every captured selection passes rendered from the
   action inputs' modules, fused queries and requests included. The app's half and G3 for
   actions are next.
6. **The clock.** Built in the planner as an input of its own kind (Decision 1), with
   conformance at the saved reading, on each side of each folded comparison, at midnight, at
   the last second of a day, on a leap day and at a year's end. In the app the store sets the
   two clock inputs itself (Decision 3). Done.

## Open

- An action filter that is not in context: stage 4 is assumed, not shown, because no captured
  target has a FIXED value. A null in a selected mark is unserved: the model's side is measured,
  Tableau's cannot be captured. What a control
  lists, and that a selection over several fields is a set of tuples, are settled
  ([filter controls and filter actions](architecture.md#filter-controls-and-filter-actions)).
- What a selection across panes at different grains selects.
- Whether an action's "keep filtered values" on clear needs anything beyond the last selection.
- A set changed by an action as a `members` filter: unproven.
- A parameter's effect on sheet visibility is layout state, not a query input. The app follows
  it in two cases ([limits](user/limits.md), item 8); what the other cases need is open.
- How many variants real workbooks need. In the samples the largest served module has 12 and
  one worksheet is above the bound of 16; a portfolio census should say more before the bound
  is fixed.
- Variants over an open domain and variants that differ by a column are not proven against
  Tableau: the one sample with them is partly unserved, and the other cannot be gated.
- A top N's count, a filter on a table calculation and a FIXED value computed in the query
  have slots that are proven on synthetic worksheets only: no sample reads a parameter there.
- The committed conformance artifact has one synthetic module with a filter input (11 states)
  beside the 88 form rows; the samples' 1,394 filter states are checked outside CI.
- A fused query (one request for several worksheets of a dashboard) has a module of its own. With
  action inputs it fuses in the saved state and under each action's selection alone; a state with
  two actions' selections at once is unfused
  ([filters record](spikes/filters.md#fused-queries-and-requests-with-action-inputs)). Whether
  fusing those states is worth enumerating their combinations is open.
- An action input whose filter cannot be planned on a target (its field brings a nested
  level-of-detail value or another table) leaves the target planned at its saved state, with the
  input read only where it keeps fewer rows: there it is unserved by the construct that blocks
  it, so the app refuses that selection by name and keeps the worksheet drawn
  ([filters record](spikes/filters.md#eighth-pass-an-action-filter-that-cannot-be-planned)).
- How a run and its scorecard show a partial module, and what a person accepts when they accept
  one.
