# Power BI reports as a source

**Status: in progress.** The offline reader inventories enhanced PBIR report definitions and
local TMDL semantic models. The offline producer writes assembly input for a limited set of
visuals. Its output is **produced, not compared with Power BI**.

On Windows only, `power-bi run` can also compare one of [two pinned projects](#report-scorecard) with its published copy. It refuses every other project, including your own. It trusts the capture and the clock of the machine that took it. A hand-edited capture, another page state, personal filters or cached data can lead to a wrong verdict. This repository has no tool that writes a capture. Leave out `--workspace`, `--report` and `--model` to run offline, without any service call. See the [observed comparison results](#observed-comparison-results).

Where a fact about Power BI's formats or APIs has not yet been checked against what the tool
needs, it says "to be established".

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

## Current offline reader

```text
rayfin-migrate power-bi inventory <path> [--summary]
```

Pass a project folder with one `.pbip` shortcut, a path to a shortcut, or a path to `definition.pbir`.
The command runs offline and writes one JSON document to stdout.
It exits with 1 and a coded error on stderr if the report cannot be opened, or with 2 for invalid usage.
Recoverable refusals keep their codes and positions in the full inventory and do not change the exit code.

The full inventory is as sensitive as the report, and its JSON shape can change while the source is in progress.
Use `--summary` for shareable object counts (`counts`), coverage totals (`coverage`) and counts by diagnostic code (`diagnostics.byCode`).
The summary counts unread objects, external model bindings and undecided values without including names, paths or report text.
`counts.notRead` counts refused inventory objects, including refused filters and model objects.
`counts.external` counts model bindings without a local definition. Excluded model parts are also
recorded in coverage.
`counts.undecided` counts values marked undecided, not diagnostic occurrences.
`counts.unpublishedRevisionFiles` counts visual or group files with `PBI0008`, including
files later refused for another reason. The count survives a diagnostic detail limit and
is omitted at zero.

[`rfm-powerbi`](../../crates/powerbi) takes a local project root and either its only `.pbip`
shortcut, an explicit shortcut, or an explicit `definition.pbir`. It opens only the selected
report and inspects the local TMDL model named by its `byPath` binding. A `byConnection`
pointer leaves the model unavailable; its connection string is not decoded, retained, or
included in the content key. No queries or actions are run.

The reader accepts only the published revisions below from the
[public Power BI schema catalog](https://github.com/microsoft/json-schemas/tree/9466033818aa238128c918ea1082d5421a2d92d8/fabric/item/report/definition),
plus the single `visualContainer` 2.14.0 exception described below.
The reader does not look up schemas at runtime. Other revisions receive `PBI0002`, among them
`visualContainer` 2.15.0 and `report` 3.4.0, which a public sample declares and the catalog above
does not contain.

| Part | Schema revision |
|---|---|
| `.pbip` | `pbipProperties` 1.0.0; payload `1.0` |
| `definition.pbir` | `definitionProperties` 2.0.0; payload `4.0` |
| `definition.pbism` | [semantic model `definitionProperties` 1.0.0]; payload `4.x` or `5.x` in `major.minor` form |
| `definition/version.json` | `versionMetadata` 1.0.0; payload `2.0.0` |
| Report | `report` 3.3.0, 3.0.0 |
| Page index | `pagesMetadata` 1.1.0, 1.0.0 |
| Page | `page` 2.1.0, 2.0.0, 1.4.0 |
| Desktop visual or group | `visualContainer` 2.13.0, 2.12.0, 2.11.0, 2.10.0, 2.9.0, 2.8.0, 2.4.0, 2.3.0, 2.2.0, 2.1.0; exactly 2.14.0 read as 2.13.0 with `PBI0008` |
| Bookmark | `bookmark` 2.1.0, 1.4.0 |
| Bookmark index and report extension | `bookmarksMetadata` 1.0.0 and `reportExtension` 1.0.0 |
| Embedded visual, filter, field and formatting objects | `visualConfiguration` 2.8.0, `filterConfiguration` 1.3.0, `semanticQuery` 1.4.0 and `formattingObjectDefinitions` 1.5.0 |
| Local theme name and palette | [Desktop theme schema 2.149]; no schema declaration is required |

Each predecessor listed here was compared with its pin, including referenced schemas. No
property was removed or renamed. Apart from the schema identifiers, the validation changes
were optional additions and relaxed requirements, with one exception. `page` 1.4.0 reaches an
older `semanticQuery` that does not constrain `QuerySortClause.Direction`; the pin limits it
to 1 or 2. The reader handles subquery sorts only within supported saved Top N conditions
and reads the separate visual sort direction only as `Ascending` or `Descending`.
Acceptance assumes a property whose schema did not change kept its meaning.

As of 2026-12-22 Microsoft had not published the `visualContainer` 2.14.0 schema. The reader accepts
only that exact schema address as a temporary exception and reads those visual and group
files as 2.13.0. It reports `PBI0008` at `/$schema`, once per file, even if a later
check refuses the file. The warning itself blocks no query and changes no JSON coverage.
A file that fails before its label is read has only its original reason. On 189 visual
and group files from three Microsoft sample reports kept outside this repository, changing
only the label to 2.13.0 was enough to validate against the published 2.13.0 schemas.
That checks the shape, not whether a member kept its meaning. The exception assumes that
2.14.0 changes nothing the reader reads; nothing published shows it. An unknown member
gets `PBI0101` and the inventory refuses its owner only where it carries data. Where it would
otherwise draw the visual, the producer names an unknown member at the file root or in
`/position` and shows a placeholder instead.
A known member with a new meaning would be read by the 2.13.0 rule, with `PBI0008` as the
only sign. Thirteen visuals in seven of the
38 public projects declare 2.15.0; that revision stays refused.

### Sources for reader vocabulary

The schemas describe more than the reader handles. A listed but unmapped construct receives
`PBI0103`; a member with no rule receives `PBI0101`. An open formatting object is not
permission to interpret an arbitrary property. The paths below refer to the linked schemas.
An unknown member blocks its owner only in a data-bearing scope, such as a query, filter,
field binding, or model binding. Elsewhere its subtree is unhandled without refusing the owner.
The same rules apply to files declared as 2.14.0: the warning does not relax a refusal
in a data-bearing scope or turn an unhandled presentation member into a refusal.

| Reader vocabulary | Public source and schema paths |
|---|---|
| Shortcut and report pointers, payload version | [pbipProperties 1.0.0], [definitionProperties 2.0.0], and [versionMetadata 1.0.0]: root `properties` and the referenced artifact, settings and dataset reference definitions |
| Report settings, themes, custom visuals and resource declarations | [report 3.3.0]: root `/properties`; `/definitions/ExplorationSettings`, `/definitions/FieldParameterReportSettings`, `/definitions/ExplorationSlowDataSourceSettings`, `/definitions/ThemeCollection`, `/definitions/ThemeMetadata`, `/definitions/ThemeVersion`, `/definitions/OrganizationCustomVisual`, `/definitions/ResourcePackage*` |
| Page order, canvas, visibility, binding and interactions | [pagesMetadata 1.1.0] and [page 2.1.0]: root `/properties`; page `/definitions/PageBinding`, `/definitions/BindingParameter`, `/definitions/VisualInteraction` and referenced types |
| Visual identity, rectangle and group layout | [visualContainer 2.13.0]: root `/properties`; `/definitions/VisualContainerPosition`, `/definitions/VisualGroupConfig`, `/definitions/GroupLayoutMode` and `/definitions/VisualGroupFormattingObjects` |
| Visual kinds, including recognized kinds with no reader | [Desktop theme schema 2.149]: `/properties/visualStyles/properties`; [available built-in visuals] |
| Stacked bar and new Card object names | [Desktop theme schema 2.149]: `/definitions/visual-barChart/allOf/1/properties` and `/definitions/visual-cardVisual/allOf/1/properties`; [Power BI visualizations] and [Card visual] describe the visuals, not the saved role keys |
| Visual-level configuration, sync, projection roles, fields and sort | [visualConfiguration 2.8.0]: root `/properties`; `/definitions/VisualSyncGroup`, `/definitions/Query`, `/definitions/ProjectionState`, `/definitions/RoleProjection`, `/definitions/SortDefinition`, `/definitions/QuerySort`, `/definitions/SortDirection` |
| Format entries, selectors, expressions, asset references and literals | [formattingObjectDefinitions 1.5.0]: `/definitions/DataViewObjectDefinitions`, `/definitions/Selector`; [semanticQuery 1.4.0]: `/definitions/QueryExpressionContainer` and its literal and resource package item definitions |
| Visual formatting and action properties | [visualConfiguration 2.8.0]: `/definitions/VisualContainerFormattingObjects`, `/definitions/Title`, `/definitions/SubTitle`, `/definitions/Background`, `/definitions/VisualLink` and `/definitions/VisualTooltip`; [Desktop theme schema 2.149]: `/definitions/commonCards/properties`, including the `type/oneOf` choice lists for `visualLink` and `visualTooltip` under `items/properties` |
| Shape, image, button, text and slicer objects | [Desktop theme schema 2.149]: `/definitions/visual-{shape,image,actionButton,textbox,slicer}`; `shape.tileShape`, `general.imageUrl`, `icon.shapeType` and text runs within their named objects. `image.sourceFile` in the theme schema is not a PBIR image binding read by this reader. |
| Page and report formatting | [page 2.1.0] and [report 3.3.0]: `/properties/objects` and their referenced formatting definitions; [Desktop theme schema 2.149]: `/properties/visualStyles/properties/page` |
| Field expressions and filter operands | [semanticQuery 1.4.0]: `/definitions/QueryExpressionContainer`, `/definitions/FilterDefinition` and the referenced field, source, literal and condition definitions |
| Filter scope, category and pane members | [filterConfiguration 1.3.0]: `/properties/filters`, `/properties/filterSortOrder` and `/definitions/FilterContainer/properties` |
| Bookmark order, options and saved state | [bookmarksMetadata 1.0.0] and [bookmark 2.1.0]: `/properties/items`, `/properties/options`, `/properties/explorationState` and referenced item and state definitions |
| Report-local measures | [reportExtension 1.0.0]: `/properties/entities` and its measure definitions |
| Authoring metadata | [PBIR folder and metadata] section on annotations; [report 3.3.0] `/properties/reportSource`; [filterConfiguration 1.3.0] `/definitions/FilterContainer/properties/howCreated`; [semanticQuery 1.4.0] `/definitions/QueryExpressionContainer/properties/Annotations` |
| Local theme name, palette and unmapped theme slots | [Desktop theme schema 2.149]: `/properties` |
| Directory layout, mobile files, editor state and payloads | [PBIR folder and metadata]: PBIR folder tree, `mobileState.json` and multiple `.pbir` files; [semantic model folder]: `.pbi`, `diagramLayout.json`, `DAXQueries` and `TMDLScripts` |

[pbipProperties 1.0.0]: https://developer.microsoft.com/json-schemas/fabric/pbip/pbipProperties/1.0.0/schema.json
[definitionProperties 2.0.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definitionProperties/2.0.0/schema.json
[versionMetadata 1.0.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/versionMetadata/1.0.0/schema.json
[report 3.3.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/report/3.3.0/schema.json
[pagesMetadata 1.1.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/pagesMetadata/1.1.0/schema.json
[page 2.1.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/page/2.1.0/schema.json
[visualContainer 2.13.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/visualContainer/2.13.0/schema.json
[visualConfiguration 2.8.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/visualConfiguration/2.8.0/schema.json
[formattingObjectDefinitions 1.5.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/formattingObjectDefinitions/1.5.0/schema.json
[semanticQuery 1.4.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/semanticQuery/1.4.0/schema.json
[filterConfiguration 1.3.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/filterConfiguration/1.3.0/schema.json
[bookmarksMetadata 1.0.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/bookmarksMetadata/1.0.0/schema.json
[bookmark 2.1.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/bookmark/2.1.0/schema.json
[reportExtension 1.0.0]: https://developer.microsoft.com/json-schemas/fabric/item/report/definition/reportExtension/1.0.0/schema.json
[Desktop theme schema 2.149]: https://github.com/microsoft/powerbi-desktop-samples/blob/1130d5bb8e58da13136028e9896d8d5a8ec9d887/Report%20Theme%20JSON%20Schema/reportThemeSchema-2.149.json
[available built-in visuals]: https://learn.microsoft.com/en-us/javascript/api/overview/powerbi/create-add-visual#available-out-of-the-box-visual-types
[Power BI visualizations]: https://learn.microsoft.com/en-us/power-bi/visuals/power-bi-visualizations-overview#bar-and-column-charts
[Card visual]: https://learn.microsoft.com/en-us/power-bi/visuals/power-bi-visualization-card
[PBIR folder and metadata]: https://learn.microsoft.com/en-us/power-bi/developer/projects/projects-report
[semantic model folder]: https://learn.microsoft.com/en-us/power-bi/developer/projects/projects-dataset
[semantic model `definitionProperties` 1.0.0]: https://developer.microsoft.com/json-schemas/fabric/item/semanticModel/definitionProperties/1.0.0/schema.json
[Fabric semantic model definition]: https://learn.microsoft.com/en-us/rest/api/fabric/articles/item-management/definitions/semantic-model-definition
[TMDL syntax and folder structure]: https://learn.microsoft.com/en-us/analysis-services/tmdl/tmdl-overview

### What the inventory retains

The inventory keeps pages, visual positions and group hierarchy, field wells and sort,
supported saved filter conditions (categorical, advanced, `Exclude` and Top N), ordinary
slicers' saved selections, static content, navigation, bookmarks, report-local measures,
resource registrations and a subset of literal formatting and local theme palettes.
Theme palettes keep `#RGB`, `#RRGGBB` and eight-digit hexadecimal colours in their original order and report invalid entries without discarding the theme.
A local theme reference uses the registered item's path. The pinned `ripbi` sample
registers referenced JSON themes as `Image`; the reader accepts those paths only when
they end in `.json`, ignoring ASCII case. A dangling theme receives `PBI0401` at its
reference and remains unresolved without refusing the report. A missing theme file receives
`PBI0001` at the file and refuses both the registration and the theme reference. References
to refused theme or image resources inherit the resource's code, with no extra
dangling-reference finding.
Images refer to registered resources through `general.imageUrl`, the property observed in the
public samples. Other image URLs are refused, not fetched.
Referenced PNG and JPEG files appear as their SHA-256 digest, byte length and media type, not their contents.
The public samples use `shape.tileShape` for a shape visual and `icon.shapeType` for an
action button icon. An icon is formatting, not a separate shape visual.
A `shape.tileShape` value outside the [Desktop theme schema 2.149] choice list is marked
undecided without retaining its spelling.
Action types in `visualLink.type` are matched after decoding the quoted string in their
literal expression. The two quote characters `''` encode one apostrophe; a backslash has
no escape meaning in a PBIR literal. A `visualTooltip` of type `Canvas` names a tooltip page.
A missing tooltip `type` is valid and does not make an action or a missing-member finding.
If `show` or `section` is saved without `type`, the reader names it as unhandled.
These are descriptions of what was saved, not evidence that an app renders or produces the
same results. Mobile files, editor state and unused resource bodies are skipped by named rules.
Known but unmapped cosmetic formatting in report, page, visual and theme files receives a
non-blocking `PBI0103` at its value and is counted as unhandled. Formatting and visual content
findings do not discard sibling properties or a readable query. Three members of page
`objects` in [page 2.1.0] still refuse the page: `pageInformation` can change labels and tooltip
eligibility, `pageRefresh` controls when to refresh data, and `personalizeVisual` controls
whether viewers can change visual fields. Unread page binding parameters also refuse the page.
A query with an unread field well or sort is not emitted as a partial query. Unread saved filters
still refuse their scope; other filters and visual layout remain available. In a refused saved
condition, only the breaking member's subtree counts as unhandled; the rest counts as read.

#### Stacked bars and the new Card

The inventory reads `barChart` (stacked, not `clusteredBarChart`) and `cardVisual`
(new Card, not `card`). A stacked bar with one value and no series can be drawn as a clustered
bar; the new Card is not drawn. The inventory keeps every role name as saved in `/visual/query/queryState`,
including ones not listed here, and uses the same field, sort and filter rules as for
other queries. The keys below are observations from saved files; Microsoft documents
the corresponding concepts, not these wire spellings. The inventory also reads `treemap` by
these rules; the saved files show the roles `Group`, `Details` and `Values`.

| Type | Observed role | What is documented |
|---|---|---|
| `barChart` | `Category`, `Y` | Categories and their values in [Power BI visualizations]. `Y` is the saved value role even for this horizontal chart. |
| `barChart` | `Series` | Legend grouping in [chart wells](https://learn.microsoft.com/en-us/power-bi/visuals/power-bi-visualization-column-charts#create-a-column-chart). |
| `barChart` | `Rows` | Seen in saved files; [Small multiples](https://learn.microsoft.com/en-us/power-bi/visuals/power-bi-visualization-small-multiples#create-small-multiples) documents the chart feature, not a mapping for this role. |
| `barChart` | `Tooltips` | The [Tooltip well](https://learn.microsoft.com/en-us/power-bi/visuals/power-bi-visualization-tooltips-overview#visual-tooltips). |
| `cardVisual` | `Data`, `Rows` | [Card visual] describes Values and categories. Multiple `Data` projections stay separate; this is not the legacy card's `Values` role. |

The following rule covers every query visual other than `slicer`, not just these two types.
In `/visual/objects` the reader reads the usual properties of
`title`, `subTitle`, `background` and `section`. An unsupported selector on one of those
objects gets `PBI0103` at `/visual/objects`, with the selector's own span. Every other
object gets one finding at `/visual/objects/<name>` (with JSON Pointer escaping), and
its whole value is unhandled. The code is `PBI0103` for `general`, `lockAspect` and
`referenceLabel`, or `PBI0101` for any other name. There are no separate findings for
the entries, properties or selectors under such an object.

For stacked bars, `/visual/objects/dataPoint` may hold colour-rule inputs and
`/visual/objects/error` may hold an error bound. For the new Card, measures and
aggregates under `/visual/objects/referenceLabel` are not read and are not `Data`
projections. `/visual/objects/accentBar`, `/visual/objects/fillCustom` and
`/visual/objects/referenceLabelValue` may hold colour-rule inputs. These fields and
any fields in their formatting selectors are covered by the object finding, not bound.
By contrast, `/visual/visualContainerObjects/visualTooltip` is read by property; a
`sentenceTemplate` gets `PBI0103` at
`/visual/visualContainerObjects/visualTooltip/properties/sentenceTemplate` without
preventing a `Canvas` tooltip from yielding its action.

Ready means fields and filters are bound, not that the query can run. The formatting
finding does not block a query by itself. A saved filter in one of these objects still
blocks otherwise-ready queries on its page and synced pages with `PBI0103`,
even if the object's own finding is `PBI0101`. A selector comparison is not a
saved filter. Ordinary visual filters still apply only to their own visual.

The reader refuses saved `expansionStates` but retains the query it can read.
An unreachable producer check for saved expansion was removed; the visual is
already refused before that check.

#### Saved filter conditions and slicer selections

A saved filter's `filter` follows [semanticQuery 1.4.0] and [filterConfiguration 1.3.0].
`Version` is 2 or absent. `From` holds `Type` 0 entity sources with distinct aliases; a
Top N condition also has one linked `Type` 2 subquery source. `Where` holds exactly one
clause with a `Condition`.

- `In` tests one field with one-literal tuples. An `In` with no tuples is read as written;
  the reader does not refuse it. `Not`, `And` and `Or` combine supported conditions.
- `Comparison` takes a field on the left and a literal, possibly `null`, on the right.
  `ComparisonKind` 0 to 4 means equal, greater than, greater than or equal, less than, and
  less than or equal, respectively. `Between` takes a field and two literals. `Contains` and
  `StartsWith` take a field and a text literal. The schema describes `Contains` as case
  insensitive and accent sensitive, and gives no such rule for `StartsWith`.
- Fields can be columns, measures, aggregated columns and hierarchy levels. Literals can be
  text, integers, decimals, booleans, `null` or `datetime'…'`. A date and time is kept as
  written once it parses, without a time-zone conversion.
- Top N is `In` on one column whose `Table` refers to a subquery. The subquery has `Version`
  2 and a `Type` 0 source for the column, and selects that same column. It has one `OrderBy`,
  on a measure or aggregated column, with `Direction` 1 (ascending) or 2 (descending), and a
  positive integer `Top`. Further `Type` 0 sources are accepted only when nothing but the
  `OrderBy` operand refers to them. All seven Top N filters in the public samples have this
  shape; the schema does not explain why the additional source is written.
- The filter's `type` must agree with the shape. `TopN` takes only the Top N shape, and that
  shape is read only under `TopN`. `Exclude` takes `Not(In …)`. `Categorical` and `Advanced`
  take the other supported shapes. `Include`, `Passthrough`, `Range`, `RelativeDate`,
  `RelativeTime`, `Tuple` and `VisualTopN` are refused when they carry a condition.

| Refused | Code |
|---|---|
| `DateSpan`, `DateAdd`, `Now`, `ScopedEval`, `FilteredEval`, `AnyValue`, `DefaultValue`, `Exists` or `Arithmetic` | `PBI0103` at the node |
| A `Subquery` outside the Top N shape; `In` with more than one expression or with a `Table` outside Top N; more than one `Where` clause; `Target`; a literal on the left; fields on both sides; a further subquery source used by anything but the `OrderBy` operand | `PBI0103` at the member that breaks the shape |
| A filter `type` that disagrees with the shape | `PBI0103` at `type` |
| A numeric `Version` other than 2 | `PBI0103` at `Version` |
| A missing required `Version` | `PBI0201` at the query |
| A repeated source alias | `PBI0103` at that source |
| A missing operand, `ComparisonKind` outside 0 to 4, `Direction` outside 1 or 2, `Top` not a positive integer, a tuple of the wrong length, or a `datetime` that does not parse | `PBI0201` |
| An unknown member in a condition | `PBI0101` at the member |
| A field with no unique model target | `PBI0401` at the operand, or once at the slot field when the condition tests the slot's own field |

Relative-date conditions and selections using `DateSpan`, `DateAdd` or `Now` are not read:
the schema does not define the bounds of `DateSpan`.

An ordinary slicer's saved selection is read from `objects.general[].properties.filter.filter`
using the same grammar. This location is observed in the public samples, not documented:
[formattingObjectDefinitions 1.5.0] leaves `DataViewObjectPropertyDefinitions` values open.
Unknown sibling properties in a slicer's `general` entry do not block the selection;
they are counted as unhandled.
A `general` entry with both `filter` and `selector` refuses the selection with `PBI0103`
at its `selector` (for example, `/visual/objects/general/0/selector`). The selector counts
as unhandled, not ignored. `Annotations` in a selection's `Where` clause also refuses the
selection with `PBI0103`; in a filter pane condition it is ignored as authoring metadata.

An unread or unbound selection is applied last and blocks only queries that are still
ready. It blocks its own page and pages holding a slicer in the same sync group whose
`filterChanges` is not `false`. A slicer on the query's own page gives the code; otherwise
the first applicable sync group in reading order does. `visualInteractions` with `NoFilter`
does not exempt a query.

A `slicer` refused before or while its `objects` are read has an unread selection and
blocks the same queries with its own refusal code; a `slicer` refused at another member
after its `objects` were read blocks only if its own selection is refused or does not bind.
An `advancedSlicerVisual` is refused, with `PBI0103` unless another member refuses it first,
and its selection is not read; it blocks the queries on its page and on pages synced to it
only if it holds a saved selection or the reader could not tell whether it holds one. A
refused visual whose type could not be read blocks its own page only, because its sync group
is unknown.

For other visual types, a saved filter under `objects`, or `objects` that cannot be read,
blocks otherwise-ready queries on the page and follows any saved sync group. A visual
whose type name contains `slicer` also blocks those queries if it cannot be read or if
it has a condition in its own `filterConfig`. For other visual types a visual-level
filter is not a slicer selection. These blockers affect readiness in the inventory as
well as the offline producer's `queryBlocked` placeholders.

When a `slicer` is refused, its name, position, type, visibility and the members read before
the refusal are consumed, and the parts of its file the reader did not interpret, including
its query, are counted as unhandled. Any other refused visual keeps its whole `visual` body
unhandled, as before.
Bookmarks are unchanged.

A refused page, visual or bookmark remains listed at its source position.
A bookmark is read only when its saved `explorationState` contains no `filters` or `objects`.
The reader can retain the state version, active page and section names, but not saved group
state, data-source variables or nonempty visual container state. All 26 bookmarks in the public
samples are refused with `PBI0103`: each has `objects` at the state root and `filters` at the
root or in a section. Reading a bookmark's saved filters and formatting is a later slice.
A negative visual width or height refuses the rectangle and the visual, but retains its
identity and type. The finding points to the dimension and only that value is unhandled.
For an unmapped visual type, only the visual body is unhandled. The container identity
and position still count as read.

The reader preserves explicit settings that change displayed data, labels or interactions,
without supplying defaults for omitted values. Keeping a value does not mean the app can
honour it. Known but unmapped host settings receive non-blocking `PBI0103`; unknown
members receive non-blocking `PBI0101`. A wrongly typed setting receives `PBI0201` at
its own key without refusing the report or dropping other settings.
These settings are the `ExplorationSettings`,
`FieldParameterReportSettings` and `ExplorationSlowDataSourceSettings` of [report 3.3.0].

| Setting | Disposition and reason |
|---|---|
| `defaultDrillFilterOtherVisuals` | Read: determines filtering after drilling |
| `defaultDisplayUnitsToNone` | Read: whether display units default to none |
| `defaultFilterActionIsDataFilter` | Read: whether a selection filters rather than highlights other visuals |
| `fieldParameterReportSettings.skipHierarchyLevelPersistence` | Read: controls persistence of hierarchy level and expand/collapse state on parameter changes |
| `isPersistentUserStateDisabled` | Read: whether viewers' slicer and filter changes are saved |
| `locale` | Read: the report-specific locale that takes precedence over the host locale |
| `useDefaultAggregateDisplayName` | Read: whether summarized field labels show the default aggregate |
| `slowDataSourceSettings.isCrossHighlightingDisabled` | Read: whether cross highlighting is disabled |
| `slowDataSourceSettings.isSlicerSelectionsButtonEnabled` | Read: whether slicers have an apply button |
| `slowDataSourceSettings.isFilterSelectionsButtonEnabled` | Read: whether filters have an apply button |
| `slowDataSourceSettings.isFieldWellButtonEnabled` | Read: whether changes to field wells have an apply button |
| `slowDataSourceSettings.isApplyAllButtonEnabled` | Read: whether there is an apply-all button |
| `allowAutomatedInsightsNotification` | Non-blocking: background service notifications |
| `allowChangeFilterTypes` | Non-blocking: filter editor affordance, not a saved filter |
| `allowInlineExploration` | Non-blocking: ad hoc personalization, not the saved definition |
| `customMemoryLimit` | Non-blocking: host query resource limit |
| `customTimeoutLimit` | Non-blocking: host query time limit |
| `defaultDataExplorePerspective` | Non-blocking: exploration UI, not a saved field binding |
| `disableFilterPaneSearch` | Non-blocking: filter pane search interface |
| `enableDeveloperMode` | Non-blocking: custom visual authoring |
| `exportDataMode` | Non-blocking: host data export permission |
| `filterPaneHiddenInEditMode` | Non-blocking: filter pane chrome, not saved filter state |
| `hideVisualContainerHeader` | Non-blocking: host visual toolbar visibility |
| `isReportAnnotationsDisabled` | Non-blocking: host commenting |
| `pagesPosition` | Non-blocking: host page navigation placement, not page order or targets |
| `pauseQueries` | Non-blocking: editing workflow |
| `queryLimitOption` | Non-blocking: host query resource policy |
| `useCrossReportDrillthrough` | Non-blocking: navigation from reports outside the selected project |
| `useEnhancedTooltips` | Non-blocking: host tooltip style and controls, not saved tooltip bindings |
| `useScaledTooltips` | Non-blocking: host tooltip scaling with canvas zoom |
| `useStylableVisualContainerHeader` | Non-blocking: host visual toolbar style |

A refused resource item stays listed with its code and position. This includes a resource
path over the path bounds. It does not refuse the report or other resources. A visual
that depends on an unusable raster still refuses its own reference.

### Semantic models (TMDL)

The local model needs `definition.pbism`, `definition/database.tmdl` and
`definition/model.tmdl`. A missing required file gets `PBI0001` at its path.
The [semantic model folder] documents TMDL support from payload version 4.0, and the
[Fabric semantic model definition] gives a version 5.0 example. The reader keeps the JSON
schema pinned separately and requires the TMDL layout. TMSL (`model.bim`) is not read.
The reader uses the published [TMDL syntax and folder structure]; it does not connect to a
model or load its data.

| Model part | What the inventory retains |
|---|---|
| Database and model | Declared names, compatibility level, culture, default storage mode and authored `ref table` order. |
| Tables and columns | Declared identities and visibility; column type, data category, default aggregation, sort column and static format string. A hidden column can still bind. Calculated-column DAX is retained as opaque text. |
| Measures | Declared identity, type, visibility and static format string. DAX is retained as opaque text, separately from report-local measures. |
| Hierarchies and relationships | Hierarchy identity, visibility and ordered levels with their column references; relationship identity, endpoints, cardinalities, active flag and cross-filter direction. Column references are checked in their declared scope. |
| Partitions and model context | Partition identity and mode; role, culture (`cultureInfo`), perspective, named expression and data source headers. Role table filter declarations are counted, not evaluated. |

A hierarchy level can name a column with a table qualifier, such as `'date.dim'.key`.
The reader retains both names and resolves the column only in the containing table; a
qualifier must match that table after case folding. The TMDL documentation describes
[dot-qualified object references](https://learn.microsoft.com/en-us/analysis-services/tmdl/tmdl-overview#named-object-references)
but does not settle whether a hierarchy level accepts a qualifier.

A fenced measure expression retains the line break just before the closing fence as `\n`.
The TMDL documentation describes [fenced expressions](https://learn.microsoft.com/en-us/analysis-services/tmdl/tmdl-overview#expressions)
as verbatim, but does not explicitly say whether the returned expression includes this
final line break. Neither of these reader behaviors has been verified against TOM.

Omitted values stay absent. Partition sources, expression and data source bodies, role members
and rule bodies, culture translations and perspective membership are ignored as
`modelRemainsInPlace`. The reader does not recreate sources or security policies or establish
effective permissions. Descriptions, display folders and lineage tags count as
`authoringMetadata`; the model cache, diagram layout and editor scripts count as `editorState`.

TMDL coverage counts parsed declarations, properties and references separately from parts and
JSON values. Unknown declarations or properties get `PBI0101`; known unsupported constructs
get `PBI0103`. Unsupported definition files are listed as unscanned. Malformed TMDL gets
`PBI0302` at its line and column and refuses the part without supplying a partial declaration.
Unfenced multiline expressions use the indentation established by structural lines or,
before any such indentation, the
[TMDL default of tabs](https://learn.microsoft.com/en-us/analysis-services/tmdl/tmdl-overview#indentation),
so a part whose first indented line is a space-indented unfenced body is refused with `PBI0302`.
A `column`, `measure` or `table` declaration without a name gets `PBI0201`; a `ref` of one
of these types without a name also refuses its part.
Named `ref column` and `ref measure` [object references](https://learn.microsoft.com/en-us/analysis-services/tmdl/tmdl-overview#object-references)
get `PBI0103` because the reader has no mapping for them.
An unresolved `ref table` gets `PBI0401` if all table identities could be read, or `PBI0405`
naming the refused table files if any identity could not be read. Neither case guesses an
identity from a file name. Both refuse the model part and block dependent report queries.
Supported definition files skipped because the model root was refused carry its refusal code
without a separate diagnostic.
A hierarchy with no levels is refused with `PBI0201`.

The reader checks visual projections, sorts and saved filter fields against declared model and
report-local field identities. Binding status belongs to the decoded query, not the visual,
but a visual filter refused during decoding still refuses the visual.
The first blocker wins: the report's filter-list refusal, then its report refusal, then its
filters in saved order; the page's filter-list refusal and filters; the visual's filter-list
refusal and filters; the model's availability; projections in ordinal role order and saved
order within a role; then sort fields in saved order. An external binding, a refused catalog
or a missing catalog can block the query at the model step. An individual filter blocks only
if it is refused or its saved condition cannot bind; an empty filter slot can report a bad
reference without blocking the query. A missing or ambiguous field target gets `PBI0401`
at the operand, or at the filter's slot field when the condition tests that same field.
A decoded slicer selection stays read when a field has no unique target: binding records
`PBI0401` at the operand, then blocks otherwise-ready queries on its page and synced pages.
A field that depends on a refused model, table, column, measure, hierarchy or level takes
that refusal code without a new diagnostic. This also applies to an unknown table name
when a refused table's identity is unavailable.
A measure field takes the refusal code of a refused `reportExtensions.json` if that file
decoded a measure with a matching name for the same table, whatever the local model declares,
and also if the local model does not declare the measure, whether or not that file decoded it.
A bound field is not evidence that a query executes or returns the same results as Power BI.

### Paths and determinism

Bounds on file reads, syntax, paths, retention and work are configurable in `rfm_powerbi::Limits`.
A path bound hit while locating local model parts refuses the model with `PBI0003`, not the report.
On Unix and Windows the reader checks each selected path without following links before opening
it. On Unix it compares the opened handle's device and inode with the checked path's metadata
before and after the open. On Windows it checks the final component through a handle opened
without following reparse points. It refuses links and reads ordinary files from that same
handle. It reopens non-link reparse files normally so a filesystem filter can supply the contents.
A failed reopen is refused as unavailable (`PBI0001`), like any failed open.

The choice after the first open is tested on every platform. A Windows test holds a selected
file open without sharing and checks that a failed open is refused with `PBI0001`. Both opens
map failures through the same function, so the test covers that mapping, not the reopen itself.
Reading a real non-link reparse file through the reopen is untested: no test creates one. CI
does not run the Windows tests. For pull request 32, a public sample kept in a OneDrive folder
was read on Windows with its files available locally and then online only, and each summary
output was identical to the summary of a local copy; which open path the reader took was not
observed. A test process did not see the reparse attribute on a file in that folder. Both were
measured on 2026-12-21, before the reader checked selected paths before opening them on
Windows, and were not repeated with that check.

That reopen and directory traversal on both platforms assume the input is not changed during
the read.
On other platforms the reader refuses to open files rather than assume a handle check.
Part names and the `.pbip` suffix must match exactly.
Sibling names whose lowercase spellings match, including both forms of Greek sigma, are
both excluded. The selection is refused only if it would use an excluded entry.
This check folds case only. It does not apply Unicode normalization.
An unselected entry with a nonportable or undecodable name is excluded at a diagnostic path marked with `?` and percent escapes.
A nonportable name that would select a part refuses its listing.
Diagnostic spans count bytes from the start of the file, including any UTF-8 byte order mark, which does not occupy a column.
The content key hashes the sorted project-relative paths and recorded bytes of report and
local model parts. It excludes the shortcut and skipped payloads. An external model contributes
a marker, not connection details.

Saved page order comes first; remaining pages sort by display name and internal name.
The reader records the opening page from `pages.json`: `landingPageName` if set, otherwise
`activePageName`, the precedence the
[PBIR `pagesMetadata` schema](https://developer.microsoft.com/json-schemas/fabric/item/report/definition/pagesMetadata/1.1.0/schema.json)
gives. If neither is set, it records the first page in the order above, which is the page
the schema names when `activePageName` is omitted. The schema does not mention hidden
pages, and the reader does not skip them. A name that matches no page gets `PBI0401`,
and when that name governs, no opening page is recorded.
Visuals precede their children, and siblings sort by `z` and internal name, independently
of tab order. A sibling without a `z`, including a visual whose file cannot be read,
sorts before siblings that have one; a visual without an internal name sorts before
named ones, and the file's location breaks any remaining tie.
Report-local measures sort by entity and name. Tables follow authored references,
then unlisted tables in ordinal name order; columns and measures sort by name within a table.
Hierarchy levels keep their declaration order. Inventory JSON, including
diagnostics and the content key, is independent of the host root and directory enumeration
order for the same portable relative paths and file bytes.

| Code | Severity | Meaning |
|---|---|---|
| `PBI0001` | Error | Required part missing or unreadable |
| `PBI0002` | Error | Schema or payload version outside the accepted profile |
| `PBI0003` | Error | A named resource bound was reached |
| `PBI0004` | Error | Legacy single-file report; save as enhanced PBIR |
| `PBI0005` | Error | Unsupported or ambiguous project layout |
| `PBI0006` | Error | Unsafe or nonportable part path |
| `PBI0007` | Error | Internal coverage accounting failure; stops the read rather than diagnosing input |
| `PBI0008` | Warning | `visualContainer` revision was newer than Microsoft's latest published schema; the file was read as 2.13.0 |
| `PBI0101` | Warning | No rule for an element or part |
| `PBI0102` | Warning | Unrecognized visual type |
| `PBI0103` | Warning | Known construct without a reader mapping |
| `PBI0104` | Error | Duplicate identity in a scope |
| `PBI0201` | Error | Required field missing, wrong shape, duplicate JSON member, or a read number outside its supported range, including Top N `Direction` other than `1` or `2` (reported at `Direction`) |
| `PBI0301` | Error | Malformed JSON or invalid text encoding |
| `PBI0302` | Error | Malformed TMDL or invalid TMDL text encoding |
| `PBI0401` | Error | No unique local target for a reference |
| `PBI0402` | Warning | No local model binding |
| `PBI0403` | Error | Visual group cycle |
| `PBI0404` | Warning | Reserved for a present local model left unscanned; not emitted by this reader |
| `PBI0405` | Error | Table reference cannot be checked because one or more table files were refused before their identities were read |

### Reader limits

Bounds were measured on 2026-12-21 on report definitions and their local models, across 38
shortcuts in the six [`corpus samples`](../../corpus/power-bi/manifest.toml), including attempts
that stopped at a refusal. The reader parsed 320 TMDL parts without a syntax refusal, including
parts containing calculated columns and culture declarations.
The observed maxima are measurements of those inputs, not format limits.
The usual margin is at least 20 times the measured maximum, rounded up to a power of two.

| Bound | Default | Measured maximum | Margin and reason |
|---|---:|---:|---|
| Part bytes | 33,554,432 | 1,046,004 | 32.1x for larger embedded literals and registered resources |
| Total bytes | 67,108,864 | 2,598,096 | 25.8x for more pages and resources |
| Charged bytes kept | 1,073,741,824 | 28,483,692 | 37.7x for working and retained allocations, including file buffers |
| Work steps | 134,217,728 | 5,942,082 | 22.6x for added traversal, parsing and lookups |
| Directory entries | 16,384 | 607 | 27.0x for more visual folders and parts |
| Opened parts | 8,192 | 286 | 28.6x for more pages and visuals |
| Relative path bytes | 4,096 | 129 | 31.8x for longer author-chosen names |
| Path components | 16 | 7 | 2.3x over the report layout to allow nested resource folders |
| JSON depth | 128 | 29 | 4.4x for nested expressions; the recursion guard is tested on a 1 MiB stack |
| JSON tokens per part | 1,048,576 | 28,222 | 37.2x for larger expressions and formatting objects |
| TMDL part bytes | 33,554,432 (shared part limit) | 818,014 | 41.0x for larger model definition files |
| TMDL lines per part | 1,048,576 | 31,304 | 33.5x, including blank lines and lines inside expressions |
| TMDL depth | 128 | 6 | 21.3x, counting the root syntax row |
| TMDL tokens per part | 16,384 | 460 | 35.6x for declarations, properties, references, description blocks and attached expressions |
| TMDL expression bytes | 16,777,216 | 817,952 | 20.5x for larger bodies, before de-indenting or normalizing newlines |
| Ordinary diagnostic details | 32,768 | 1,412 | 23.2x for more findings; summary counts and first refusals remain after the cap |

The allocation charge covers decoded values and diagnostics as well as file buffers; it is
separate from the limit on bytes read from files. Library callers can change the limits, but
cannot raise the JSON depth past the recursion guard.
Any shared budget may stop a read before a per-part limit is reached.
The writing test checks that inventory text and lists pass through charged types and that the
fixtures give identical output at the exact retained byte and step budgets. One less in either budget
refuses the read. The field-type allow-list covers values the fixtures do not serialize.
The dependency-version audit pins `serde_json` and its scalar support libraries in `Cargo.lock`.
The reader passes only individually charged string and number tokens to that parser.
Recheck the scalar decoding charges when changing an audited dependency.

### Samples

The public samples and their terms are listed in the
[Power BI corpus manifest](../../corpus/power-bi/manifest.toml).
Each archive is pinned to a commit. The lock pins the unpacked files.
Neither the sample files nor their contents are committed.
For the one sample that the live comparison accepts, twelve file paths and their digests are.

| Corpus ID | Licence |
|---|---|
| `ripbi` | MIT (only the Desktop samples are kept) |
| `deneb` | MIT |
| `pbinextstep` | MIT |
| `fabric-cli-gha` | MIT |
| `agentic-mcp` | MIT |
| `oeai` | Apache-2.0 |

```sh
cargo xtask corpus fetch --source power-bi
cargo test -p rfm-powerbi --test samples
```

The archives total 192 MiB in download size, and the files kept after unpacking
total 215 MiB.

The test opens every `.pbip` shortcut in the fetched samples. It checks the coverage totals
for parts, JSON values and TMDL syntax, or checks that the reader returns a documented refusal
code. It pins the report, page, visual and bookmark counts, plus the counts of model catalogs,
tables, columns, measures, relationships, partitions, roles and cultures read per sample.
Model parts and declarations refused are counted by code and source position, not by diagnostic
occurrence.
Missing samples are skipped locally; CI sets `RFM_REQUIRE_CORPUS=1` to require them.

With these pins, on 2026-12-22 the reader opened 30 reports out of 38 shortcuts and
marked all 30 reports, 87 of 96 pages and 627 visuals read (571 before stacked bars
and the new Card). On 2026-12-28, with treemaps read, it was 630 visuals. Eight projects were refused, seven for revisions. A read report
can still contain recoverable refusals.

On 2026-12-21, the reader opened and read all 29 local model catalogs without a TMDL syntax
refusal. One report had an external model. The test counts 200 tables, 1,729 columns,
376 measures, 141 relationships, 198 partitions, four roles and 24 cultures in the opened
catalogs.

## Current offline producer

```text
rayfin-migrate power-bi app-input <path> --out <new-file> [--summary]
```

The command accepts the same project folder, `.pbip` shortcut, or `definition.pbir` as
`inventory`. It writes format-23 assembly input to a new file and prints one
`power-bi-record/1` JSON record. It reserves a new path, writes the input beside it,
and replaces the reservation with the complete file. It does not replace a file
that was already at the requested path.
Use `--summary` for counts, reason and diagnostic codes, and the outcome. The full record
and the assembly input are as sensitive as the report; `--summary` does not redact the
assembly input.

The Power BI library also returns a binding view beside the assembly input and record.
It uses the exact case-sensitive PBIR page and visual `name` to identify a produced
sheet, its query module, and the model fields or aggregates of its result columns.
It does not use a title, rectangle, ordinal, query hash, or folder name. A duplicate
name is ambiguous at its scope; a placeholder has no query binding. Neither serialized
output of `app-input` changes. No values are compared.

`crates/powerbi/tests/fixtures/invented_comparison` is a readable, wholly invented
PBIP project: enhanced PBIR with a `byPath` model reference, and a TMDL model with
an inline refresh expression. The producer tests read it without needing Fabric.

The producer makes one dashboard descriptor without a layout plan for each readable,
visible, non-tooltip page with desktop dimensions, including empty pages. The record lists
excluded pages with reasons. The app opens the saved opening page when produced, or the
first produced page in report order. Zones follow the report's drawing order. Rectangles
round each edge separately to whole pixels, then subtract; page dimensions round the
same way. A visible visual group gets one placeholder on its own rectangle, not one zone
per member. A hidden visual, a group's member included, has no zone and is named in the
record. A hidden slicer's saved selection may still apply.

### The closed list of translated queries

The producer draws `card`, `clusteredColumnChart`, `clusteredBarChart`, `lineChart`, and the
one-group, one-value form of `treemap`.
A stacked bar (`barChart`) with one value and no series can use the clustered bar path under the
same query and formatting rules. The record names this substitution as `substitutedFrom: "barChart"`.
The page and the scorecard do not. Appearance is not compared.

A treemap with one group and one value is drawn as tiles if no other rule refuses it.
Each tile's area is its value's share of the positive values drawn.
The arrangement and the colours are ours, and the record names
`tileLayout` for every drawn treemap. A group whose value is zero or negative has no tile.
A line below the tiles says how many rows have none. The scorecard does not. A group whose value
is blank is not in the query's result, so the line does not count it.

A stacked or clustered bar can also save two different category columns, the first explicitly shown
and the second explicitly not shown and not hidden, with one value and no other field wells. If the
other rules allow it, it is drawn at the first. The app has no drill, so the record names
`drillInteraction`. A bar that saves several category fields in any other way is still refused.
A supported saved filter on the closed column still applies.

A hidden first level or value still prevents drawing. So do a plain column as the value, showing
items with no data, and a saved sort on the closed column.

Captures of one report show that Power BI groups such a bar by its first field only.
That bar was stacked, had a measure as its value and no filter. Other cases, such as a clustered
bar, an aggregate value or a filter on the closed level, follow the saved settings and have not
been observed.

The new Card (`cardVisual`) is still read for inventory only and
gets a placeholder for a type without a producer mapping.
A card has one value, a chart one shown category and one value, a treemap one group and one value,
and a line may also have a series. Tables are a later slice because the app's component library does not yet
keep a long table's values in line with its row labels. The citations below document
the DAX forms the producer uses, not equivalence to the queries that Power BI sends.

| What the producer translates | DAX form and documented behavior |
|---|---|
| Ungrouped card, including a blank value | `CALCULATETABLE(ROW(...), <filters>)`. [`ROW`](https://learn.microsoft.com/en-us/dax/row-function-dax#return-value) returns one row. [`CALCULATETABLE`](https://learn.microsoft.com/en-us/dax/calculatetable-function-dax#remarks) evaluates that table expression in the modified filter context. |
| Model columns on a chart category or a line series | `SUMMARIZECOLUMNS` groups by those columns, with the filter tables and named value. Its [parameters and remarks](https://learn.microsoft.com/en-us/dax/summarizecolumns-function-dax) describe grouping, where filter tables apply, and the removal of rows with all expressions blank. |
| A bound model measure | The query evaluates it by its qualified name, without rewriting the measure expression. The [DAX syntax reference](https://learn.microsoft.com/en-us/dax/dax-syntax-reference#syntax-requirements) describes qualified names. |
| Supported implicit aggregates, by saved function code and not by projection label | The public [semanticQuery 1.4.0] schema's `QueryAggregateFunction` defines codes 0 to 5: 0 [`SUM`](https://learn.microsoft.com/en-us/dax/sum-function-dax); 1 [`AVERAGE`](https://learn.microsoft.com/en-us/dax/average-function-dax); 2 [`DISTINCTCOUNT`](https://learn.microsoft.com/en-us/dax/distinctcount-function-dax#remarks), which counts a blank as a distinct value; 3 [`MIN`](https://learn.microsoft.com/en-us/dax/min-function-dax); 4 [`MAX`](https://learn.microsoft.com/en-us/dax/max-function-dax); 5 [`COUNTA`](https://learn.microsoft.com/en-us/dax/counta-function-dax#remarks), which counts nonblank values. |
| Saved conditions on one model column | For each column, one `FILTER(ALL('Table'[Column]), ...)`. [`FILTER`](https://learn.microsoft.com/en-us/dax/filter-function-dax#parameters) tests the expression per row; [`ALL(Column)`](https://learn.microsoft.com/en-us/dax/all-function-dax#remarks) removes filters from the named column. Conditions on that column are conjoined in report, page, visual, then slicer order. |
| Membership, equality, and their Boolean composition | Nonempty `In` emits `IN`; Equal emits `==`. `Not`, `And`, and `Or` emit `NOT(...)`, `&&`, and `||` over those forms on the same column. The [operator reference](https://learn.microsoft.com/en-us/dax/dax-operator-reference#comparison-operators) and the [`CONTAINSROW` remarks](https://learn.microsoft.com/en-us/dax/containsrow-function-dax#remarks) describe strict equality and membership. |
| An ordinary slicer's saved selection | An `In` selection on one model column is another filter if the slicer is on the same page and the report saves no interaction from it to the target. Several such slicers apply together. Readable selections in a sync group must agree as sets. A slicer with no selection contributes nothing. The [slicer documentation](https://learn.microsoft.com/en-us/power-bi/visuals/power-bi-visualization-slicers?tabs=powerbi-desktop#sync-and-use-slicers-on-other-pages) describes saved selection, sync and visibility as separate concerns. |
| A grouped column's sort-by column and a saved sort | The [model's sort-by column](https://learn.microsoft.com/en-us/dotnet/api/microsoft.analysisservices.tabular.column.sortbycolumn) is grouped with its column and not displayed. The query's [`ORDER BY`](https://learn.microsoft.com/en-us/dax/dax-queries#order-by-optional) names a grouped column or value with its saved direction. A chart with a series cannot order by its value. Grouped columns not already ordered supply ascending tie-breakers in field order, through their sort-by columns. |

Filter literals must match the column type: text, number, Boolean or supported date-time,
with `null` for blank. Equal with zero, empty text, false, or the zero date is refused,
including inside a Boolean condition. The DAX operator reference documents that ordinary
`=` can let a blank meet those values; the producer does not choose a Power BI reading.

The producer refuses a measure with a declared nonnumeric type, and Minimum or Maximum
on a nonnumeric column. **A measure with no declared type is given to the app as a
number.** If the result is neither a number nor blank, the visual shows an error rather
than displaying a coerced value.

### Refusals, omissions, and what is unchecked

- A placeholder names an unmapped type, a reader visual refusal or query blocker, or
  the first applicable producer refusal. The producer refuses missing queries or values,
  unsupported projection roles and shapes, saved drill state or hierarchy levels (including
  auto date hierarchies),
  calculation groups, field parameters, report-local measures, small multiples, a secondary
  axis, show-items-with-no-data, unsupported aggregates or value types, `keepUniqueRows`,
  a series in a clustered or stacked bar or a column chart, several values in a card or chart,
  a second group, details or tooltips in a treemap, and unsupported ordering. A projection's
  `active` flag is allowed only when it is true and that role contains just one projection.
  The bar with one shown and one closed category field, described above, is the exception.
  The shape refusal for a missing chart category names `query.queryState.Category` or, for a
  treemap, `query.queryState.Group`.
  Native visual calculations that the reader refuses are reported with the reader's code.
  A chart that repeats a grouped column is also refused. A missing parent, a cycle in
  the parent chain, or a visual the reader could not open gets `visualRefused` with the
  reader's code. A missing rectangle also has its own diagnostic.
- Filters on measures and aggregates, cross-column predicates, Top N, comparisons other
  than Equal, and unsupported literals are refused. A saved selection that another
  visual type may hold blocks the page's otherwise-ready queries and follows saved
  sync groups. A list slicer without a saved selection no longer blocks its page if
  its objects can be read and no linked slicer blocks the group. The list slicer itself
  is still a placeholder with `PBI0102`. An otherwise-unplaced member, including
  the `Tooltips` role, zoom, and anomaly detection, is named rather than ignored.
  Formatting is the exception: an unknown property of a known formatting object, other than
  `general` and the second axis, or an unknown member of the container's formatting does not refuse
  the visual, and the record does not name it.
  An unknown field at the visual file root or in `/position` makes an otherwise
  drawable visual a `member` placeholder, with the member's path in the record.
- Drawn visuals list the filter pane, conditional formatting, analytics lines, and drill
  interaction as applicable omissions. A formatting value that is not a literal or a theme
  colour counts as conditional formatting, including in the visual container. A saved
  `isDrillDisabled` or `drillFilterOtherVisuals` setting, or a closed category level, gives
  `drillInteraction`. A line
  with a series is drawn without a legend, so its colours are not named on the page. A treemap
  names `tileLayout`.
- A saved logarithmic category, value, or second axis names `logarithmicAxis`:
  the app draws a linear scale.
  A card names `displayUnits` when it saves decimal precision or when its units are not
  set to None. A card with no unit setting inherits the report's default to None if set.
  The app does not apply the card's unit or precision settings.
  Power BI may shorten a large number to `12.3K` where the app writes all its whole
  digits; whether a saved format changes that was not observed. Chart label and axis
  display units and decimal settings are also not applied.
- Colours, labels, titles, data reduction, and the report's interactive behavior are not
  compared. With an applicable row limit, the app draws the first rows in the query's
  order. **Where the report saves no order, the order drawn is the tool's order and is
  not checked against Power BI.** Added tie-breakers are unchecked too.
- Three limits of the app's component library can show with real data. A card draws its
  number at a size set by the card's height, and cuts a number wider than the card at its
  edge, without a sign. A column or line chart writes each category name on one line, so
  long or many names overlap. A treemap writes each group's name on one line, cuts it at the tile's
  right edge, and leaves it out of a tile too small for a letter; the tile's tooltip still gives it.

### Saved number formats

A nonempty projection format wins over the model's format. For a measure, a numeric
column, or a supported numeric aggregate, a format on the list below goes unchanged
into the app input. A Count or Count (distinct) on a column with a declared type also
takes its own numeric projection format. The record's `groupBy` and `values` entries
name formats that are applied; `order.by` does not repeat them.

Without an applied format, the app chooses decimal places from the result values.
For example, a card with the single value `0.0012` writes `0.001200`.

The list has one to three sections: positive, negative, and zero. Each section has
`0`, `#,0`, or `#,##0`; it may then have one to three scaling commas and a decimal
point followed by one to five required zeroes. A single `%` can appear in the suffix
and multiplies by 100. Sections must agree on decimal places, scaling commas, and
whether there is a percent sign; grouping may differ. Text before and after the
number may be spaces, currency signs (`$`, `€`, `£`, `¥`), signs, parentheses,
double-quoted text, or escaped characters. Exponents, fractions, digit spacing,
optional decimal placeholders, named formats such as `General`, and text between digit
places are not on the list. `/`, `?`, and exponent markers with a sign are excluded
even in quoted text, as are escaped quotes.

- A readable, unscaled format outside this list, such as `#,0.##`, is named
  `numberFormat` without being applied. An unlisted format that scales or cannot
  be read, or a dynamic measure format, gives the refusal `formatNotApplied`.
- The app does not apply a visual's general element format (`general.formatString`).
  If the code scales (percent, per mille, or a scaling comma) or cannot be read, the
  visual is refused with `formatNotApplied`. It is also refused if ignoring a readable
  unscaled element code would leave a scaling projection or model format in use.
  Otherwise the visual follows the other drawing rules and names `numberFormat`.
- A chart has no data labels in the app. A saved data-label code is named as
  `numberFormat` without refusing the chart, even if the code scales or cannot be read.
- The app names `numberFormat` without applying an unscaled, supported model format
  on a counted numeric column. A scaled format on that column is refused. A column
  without a declared type follows the same rule, also for Sum and Average. A text
  or Boolean column's own format follows that rule except when the visual shows an
  explicitly formatted count.
- A text or Boolean column's model format, and a counted date's model format,
  are ignored. A date's model format is named as `numberFormat`. A date's projection
  format is named if it has no `0`, `#`, `%`, or `‰` outside quotes or escapes, or
  if it is a readable numeric format that only adorns the value without scaling it.
  Otherwise it is refused.

On 2026-12-22, 742 patterns of this list were compared with en-US DAX
[`FORMAT`](https://learn.microsoft.com/en-us/dax/format-function-dax) on 69 synthetic
inputs, through Power BI Execute Queries v1.0; the service did not report its engine
build. Using the producer's rule, all 7,911 strings matched: whole numbers 370/370,
doubles 6,745/6,745, and fixed decimals 796/796. On 80 more typed pairs, whole
numbers matched 32/32 as exact integers (25/32 as JavaScript Numbers), doubles
40/40, and fixed decimals 7/8. The fixed decimal
`12345678901234.5678` differs under `0.00%`: the JavaScript Number loses digits
before the pattern sees it. These samples do not establish how `FORMAT` handles
an exact tie when rounding to 15 significant digits, doubles just below a
rounding half, or doubles above the largest tested value (about `9.007e15`).
With no declared type, all 7,911 pattern answers still matched. On the typed
pairs, treating the same values as unknown matched 32/32 whole numbers as exact
integers (25/32 as JavaScript Numbers), 19/40 doubles, and 4/8 fixed decimals.

The earlier app's automatic format matched 222 of the 7,991 answers on a
single-value card and 1,245 in a chart tooltip for at least one tested range,
using exact integers for whole-number inputs and fractional companions for
doubles. Declared types kept every match. Without a declared type, five pairs
of a large double and a format no longer match in tooltips. Treating the
whole-number inputs as JavaScript Numbers raised the tooltip count to 1,277
and did not change the five losses.

The applied pattern uses one of three precision levels:

| Result type | Level | Number written |
|---|---|---|
| Declared `double`, directly or in Sum, Average, Minimum or Maximum, and Average of `int64` | `double` | Round to 15 significant digits, then scale and format that decimal exactly. |
| Count, Count (distinct), other declared whole-number results, and unknown types (including a measure without a declared type) | `whole` | Keep exactly supplied whole digits and use the default pattern rounding for fractions. |
| Declared fixed decimals | `fixed` | Format the received value without a 15-digit round or a four-place pre-round. |

Some 16-digit fixed decimals from measures without a declared type still lose
digits, as they do without an applied format. Converting to a JavaScript Number
can also lose digits before a pattern sees them. Declared doubles and fixed decimals
are written in digits, not exponent notation, even at `1e21`.
Without a declared type, a whole value of more than 15 digits can differ from
`FORMAT`, even where the app without formats drew it right beside a fractional
row. From `1e21` it can be written with an exponent.

Optional fractional forms `.#` and `.##` are not on the list: at `1`, `FORMAT`
kept the decimal point and the kit did not.

The published package `powerbi-visuals-utils-formattingutils` 7.0.0 differed from
`FORMAT` on 9,675 synthetic pairs on those patterns:

| Difference | Pairs | Pattern and value | `FORMAT` | npm formatter |
|---|---:|---|---|---|
| Zero sign or section | 6,108 | `0;-0` at `-0.05` | `0` | `-0` |
| Rounding | 1,536 | `0%` at `1.005` | `101%` | `100%` |
| Scaling or digit placement | 2,031 | `0,;(0,);0,` at `-1.5` | `0` | `(2)` |

These are observations of en-US `FORMAT` and of the two libraries, not of a
Power BI visual. Which formatter a visual follows is not known, so a visual may
round a half or sign a zero otherwise than `FORMAT` and the app. What a visual
writes, including the effects of locale, display units, or axis labels, was not
observed.

On the public samples on 2026-12-22, 30 of 38 project shortcuts opened. The producer
emitted 76 pages and 377 zones: 32 drawn zones (25 cards, three clustered column charts,
two clustered bar charts, and two line charts) on 14 pages, and 345 placeholders.
Every non-empty page had a placeholder. Twelve visuals that were refused for their
formats are now drawn. In all, 25 of the 32 apply a saved format, two name `numberFormat`
without applying one, and five have no format. Twenty-four cards name `displayUnits`.
Both lines name `legend`; the one already drawn before also names `logarithmicAxis`.

On 2026-12-25, with stacked bars of one value and no series drawn as clustered bars, the same 377 zones gave
40 drawn zones on 16 pages and 337 placeholders. Eight of the ten clustered bars are saved as `barChart`.

On 2026-12-28, with bars drawn at their first category level, the same 377 zones gave 42 drawn zones
on 16 pages and 335 placeholders. Ten of the twelve clustered bars are saved as `barChart`.
On the offline scorecard a newly drawn bar moves from `notProduced` to `producedNotCompared`.
A bar with a closed second level that another rule still refuses stays `notProduced`, with that
rule's reason. Both rule prints change; the offline scorecard of a report with no bar that has a
closed second level gets only a new `rulesPrint` and build commit.

On 2026-12-28, with one-group, one-value treemaps drawn as tiles, the same 377 zones gave
44 drawn zones on 16 pages and 333 placeholders. No page or report became complete.
On the offline scorecard a newly drawn treemap moves from `notProduced` to `producedNotCompared`.
A treemap that a rule still refuses stays `notProduced`, with that rule's reason. Both rule prints
change; the offline scorecard of a report without a treemap gets only a new `rulesPrint` and build
commit.

The usual page outcome is `producedNotCompared`: **produced, not compared with Power BI**.
If any visual or group file in the report received `PBI0008`, every produced page of that
report instead has `producedFromUnpublishedRevision`: **produced, not compared with Power BI;
visual files of this report declare a schema revision Microsoft had not published and were read
as 2.13.0**. A slicer or sync group on one page can affect another, so the outcome is
report-wide. It is also printed on stderr and appears in `app-input --summary`. When
`unpublishedRevisionFiles` is nonzero, both the full record and summary include the count
and report-wide outcome, even if no page is produced. The full record omits the two
top-level fields at zero. The app-input file does not carry them. Record and app-input
format versions are unchanged. This command runs no query and compares nothing with Power BI.

## Report scorecard

Run `rayfin-migrate power-bi run <project> --out <dir> [--capture <file>] [--workspace <id> --report <id> --model <id>]` with a new, empty output folder. Give all three IDs once each, or none. On other systems a command with the three IDs prints `live comparison needs Windows` and exits 1. If the folder has a `run.unfinished` file, the run did not finish. Ignore any card in it.

The live command accepts two projects. One is the invented project in `crates/powerbi/tests/fixtures/invented_comparison`. The other is Microsoft's Revenue Opportunities sample (MIT licence), converted to PBIP by another publisher, as pinned by the `ripbi` entry of the [sample manifest](../../corpus/power-bi/manifest.toml), which gives the page it is fetched from. After `cargo xtask corpus fetch --source power-bi` it is `corpus/power-bi/files/ripbi/Revenue Opportunities.pbip`. Giving the three IDs does not admit any other project. A different local project is refused before any requests.

Before you use the three IDs, publish the chosen project, unchanged, to a workspace of your own and refresh its model once. The command does not set up a workspace, publish, refresh, or write a capture. If the publishing tool changes a file, the command can stop with `local project differs from the published copy`.

A match needs a capture of that published report. The `capture.json` beside the invented project is a test file. With the three IDs, the command answers it with `capture cannot be used`.

Use the same project forms as `inventory`. Offline, a bound visual holds as `queryNotRun`;
earlier local holds and original conversion refusal codes are preserved.

### Reading the result

Read the scorecard and the cause on stderr, not the exit code alone. `notFullyCompared` (exit 5) means that at least one visual has no full comparison. The invented project always ends this way when nothing fails, because one of its tables cannot be converted. `passedNotFullyEvaluated` (exit 5) means that every visual in scope matched, not that the report passed. A failure exits 1 and still writes both cards. Without a capture nothing can match, but a query that Power BI refuses is still a failure. An input error exits 1 without a finished card, and invalid usage exits 2.

| Cause on stderr | What it means | What to do |
|---|---|---|
| `Azure CLI not available` | No Azure CLI from the Windows installer was found on `PATH`, or it could not be started. | Install it and open a new terminal. |
| `not signed in` | The CLI gave no usable token, or the service refused it. | Run `az login`, then try again. |
| `not permitted` | The service refused the account (403). | Get the permissions listed below. |
| `project not supported` | The local project did not match either pin for the parts the tool reads, or it could not be opened. | Check the path. Use the invented project or the pinned Revenue Opportunities sample unchanged. Changed line endings in the local copy count as a change. |
| `local project differs from the published copy` | The report or model behind the IDs is not this project, or Power BI has changed a file that this version expects exactly, such as its base theme. | Check the three IDs. If the IDs are right, this version cannot compare that copy. |
| `capture cannot be used` | The file is not a valid capture, or does not say which report it shows and when. Nothing was sent. | Use another capture. |
| `capture is older than the published data` | It was taken before the last refresh ended, or within ten seconds after. | Take a new capture. |
| `changed during the run` | The report, model or data changed during the comparison. | Run again when nothing is changing. |
| `query quota is paused` | An earlier query was throttled, or its reply is not accounted for. | Wait up to six minutes. If that does not help, check the shared quota folder (see below). |
| `time limit` | The comparison or one query ran out of time. | Try again when the capacity is less busy. |
| `service evidence unavailable` | A request was sent and gave no usable evidence. Examples: a lost reply, an ID the account cannot see, a paused capacity, a changed binding or dataset setting, a refresh still running, or a returned model layout. | Check the capacity and the refresh, then try again. A returned model layout is refused, not compared. |

Only the first cause is printed. It can come from one chart while the others are still compared, so read the card for the others. A comparison that writes its cards and prints no cause reached its end. A visual can still be held without a cause. For example, the invented project's single number can never match, because the comparison sends no group count for it. At best it is held. A chart can also be held without a cause when Power BI returns a group count the comparison cannot use.

The card gives a reason for each visual, also with exit 5. If every visual that is not refused says `revisionMismatch`, look at stderr. If there is a cause, go by the cause: the card uses this word when the whole comparison stopped. If there is no cause, the capture shows another report or model, another version of them, or it names another data epoch.

### Account, requests and limits

The command uses the account already signed in to Azure CLI. Azure CLI must be the Windows installer version and on `PATH`. The command does not sign in, switch accounts, refresh, rebind, publish or change anything in the service. The capacity must be running. A trial capacity has not been tried, and this guide gives no price. Reading definitions requires read and write permission on both items. Refresh history and full model metadata need Write on the dataset. One DAX query reads the model's own state with `INFO` functions, which may need more.

Without repeats, a comparison of the invented project with a capture is expected to send 47 requests, 13 of them DAX queries. Without a capture it is 36, with 8 DAX queries. For the Revenue Opportunities sample it is 48 with 14 if the capture shows all three charts, and 36 with 8 without a capture. With an older capture, it is 44 with 12 if it shows both bars and recorded the treemap as an unknown shape, or 40 with 10 if it recorded both the second bar and the treemap as unknown shapes. Reading the definitions can add at most 16 status and result requests. One comparison repeats at most two metadata reads (after 429, 502, 503 or 504) and at most two reads of the model's own state (after 429 or a server error). It waits as long as `Retry-After` says. Without that header it waits one second, then two if the same request fails again. It repeats only if the wait fits the time left. If the header of a metadata read cannot be read, that read is not repeated. A chart query, a count of groups and a request for a definition are never repeated. The limit is 240 seconds before the cards are written, and 30 seconds for each query. These are limits and estimates, not measured times.

Only an opt-in live comparison sends requests; an offline `rayfin-migrate power-bi run` sends none.
The request counts are estimates from the code, not counts from a run.

If no earlier check holds the new bar or treemap, it is held as follows: offline with `queryNotRun`;
in a live comparison with `unknownShape` if an older capture recorded it as an unknown shape, or with
`noRecord` if there is no capture.

The command reads facts about the workspace, report and model, their definitions, the refresh history, the grouped rows of each supported chart, and counts of those groups. It reads the capture once and does not upload it. If the IDs belong to another report or model, up to 11 requests, any repeats and the status requests are sent, and its definition is read into memory, before the comparison stops. No DAX query is sent in that case. Cards can contain names from the local project and digests of the evidence, so treat them as sensitive. No raw reply is kept. Azure CLI may renew its token cache, and your tenant may log the reads.

The last refresh must be completed and have usable times. No two refreshes in the history may have the same start time. An older refresh without an end must be cancelled, and one that ended after the last refresh stops the comparison. The checks before and after can miss a late or unlisted refresh, a write through XMLA, and a change that was made and undone between reads. Any change they do see stops the comparison. The command does not check the browser's state, the engine's locale, the roles in effect, sorting, graphics or other reports.

DAX queries share a quota with other runs of this tool under the same account. After a throttled query, or a run that was killed, the next comparison can stop with `query quota is paused` for up to six minutes. The comparison needs the shared quota folder. With `RFM_QUOTA_DIR=off`, or a folder that cannot be written, it also stops with this cause. A paused capacity gives `service evidence unavailable`, and so does a changed binding, a changed dataset setting or a refresh that is still running. A killed run can leave an unfinished output folder, and requests the service already accepted can keep running.

### Observed comparison results

#### 2026-12-27: Published sample

On 27 December 2026 we compared one Power BI report once with rayfin-migrate (commit `998c8233`). The report is "Revenue Opportunities", a Microsoft sample under the MIT licence, in the project files that the public repository [bgarcevic/ripbi](https://github.com/bgarcevic/ripbi) made from it. We had published a copy in our own workspace. For this comparison we opened its opening page once in a browser. For one bar chart, the tool wrote its own query from the report's files and sent it to the same published model. **The five values of one bar chart agree:** for each of the five groups, our query returned the number that Power BI had sent to the page. A tool outside this repository recorded what Power BI sent.

**1 of 7, not fully compared.** Of the seven visuals we count, the tool cannot produce the other six yet, and one of the two pages was not captured. Two buttons, a slicer and a hidden tooltip page are not counted. This is not a pass of the report. We did not check the order of the bars, the look of the chart, the page as a whole or a migrated app.

In the same session we changed one of the five captured numbers by 1. The tool reported that this chart did not agree.

2026-12-28 update: The tool now also draws a second bar of this report from its files.
Its values have not been compared. The tool now also draws a treemap of this report from its files,
and its values have not been compared either. The published result remains **1 of 7 visuals, not fully compared**.

#### 2026-12-25: Invented project

On 2026-12-25, with one account and one paid capacity, the program as published in #114
(`c5fff86`) compared the invented project three times. With its capture, two charts matched
(one distinct result), one single-number visual stayed undecided and one table was refused
(exit 5). Without a capture nothing matched (exit 5). With one value changed in a copy of the
capture, that chart failed and the other still matched (exit 1). The three comparisons took
126, 109 and 126 seconds respectively, before writing the cards.

That program was built from the same tree as #114, under a private commit id. A tool outside this
repository wrote the capture from the rendered page, in the same session. The capture took its
empty drill state from the report definition. The comparison now requires an observed one, so
with that capture the current program would hold both charts. The copy with one changed value
would end with exit 5 instead of 1. We have not repeated the run. A new capture needs observed
drill state; the tool that writes one is not in this repository.

We did not observe a running definition operation, a failed definition operation, a throttle
reply, a server error, a nonblank version marker, or these optional Arrow layouts: decimal
values, dictionary updates, more than one record batch, a table without rows, a wide table,
or more than 128 different values in one column. We looked at the Arrow layout only in the
five query replies that our test harness saved. We did not read the model's query-caching
setting. The tool does not set it, and the service documents the default as off.

This covers one report, one page, one capacity, one account and one day. It shows nothing about
another report, a slicer, a report filter, a drill or a second page. No result is a pass.

### Card and evidence details

The version 9 JSON and HTML cards declare scope from the project, even without capture.
Native page names are case-sensitive; the card identifies visuals as `<page name>/<visual name>`,
including exclusions. Empty names, names containing `/`, and ambiguous or unrepresentable
declarations are input errors. An unreadable page or visual definition is named by its
project-relative path. Hidden and tooltip-only pages are out of scope. On visible pages,
group containers, hidden visuals and non-data visuals are named exclusions; visible group
children, unsupported data visuals and visible pages with no visuals stay in scope.
Name and duplicate validation also checks children of hidden and tooltip pages. Those children
never appear on the card, but unrepresentable declarations still make the project an input error.
Extra captured visuals or wrong kinds make their page's coverage unusable; an unknown capture
page makes the report's coverage unusable. Captures cannot extend or hide the declared scope.

The source digest uses the selected definition bytes actually opened by the reader: the
binding (`definition.pbir`), report parts (including referenced resources the reader opens),
and local model parts it opens (including its descriptor and TMDL). It excludes the selecting
shortcut, ignored editor or cache files, capture and output. Relative paths use `/`; bytes
are unchanged. A change between definition reads is an input error. This digest identifies
local input; it is not an attestation of the capture's report, model or refresh.

The runner reads and hashes the optional capture once and gives those same bytes to the strict
reader. Omission gives `missing` and `missing/noRecord` pages; strict rejection gives `invalid`
and `missing/noUsableEvidence` pages with the exact capture digest and no timestamp. A parsed
record gives `available` and its `capturedAt`, not a claim that every page is usable.
When a chart matches, a known independent nonblank-group count is omitted if it differs from the capture's detail row count.
An unreadable capture or other input error exits 1 without a finished card; invalid usage exits
2. A finished offline card exits 5 (`notFullyCompared`), never a pass. Neither card contains
cell data, queries or the capture's published identities.

The opt-in comparison can stop its contained Azure CLI lookup; it holds if that lookup is
unavailable. The Arrow reader does not attest the model on its own. It caps received bytes
across attempts at 16 MiB and combined decoder
inflation and allocation at 64 MiB. It allows up to
10,000 rows per result or entries per dictionary, 128 columns per stream, 500,000 cells,
and 256 record and dictionary batches combined. It reads at most one data stream plus one
terminal error stream. Only the complete recorded refusal shape and code establish a
refusal; local limits, incomplete replies and unverified trailers hold the comparison.

The comparison also counts distinct displayed groups with at least one nonblank measure
under the selected project's certified text filters, not from app rows. Scalar visuals and unsupported
plans send no count. The tests use invented replies.

The comparison checks the published IDs and metadata and matches the parts the tool reads, with the
published reference checked and restored for comparison. For Revenue Opportunities it also requires
all twelve returned pins at their exact bytes. Eleven are digests of files in the sample. The
twelfth is the base theme, which the sample names but does not hold: its digest was taken from a
reply of the service. The revision label covers the parts the tool reads, not the twelve returned
pins. The live rules print tells different versions of those pins apart.
A local edit to a phone layout stays unseen; if the service returns different phone-layout bytes,
the check stops. A service theme update breaks its pin and safely stops the comparison. The invented
project keeps its existing optional base-theme check. The platform metadata type is checked if present.
Missing evidence or a 403 does not prove a definition is unpublished. A returned diagram-layout file
is refused, not compared or proved deleted. Model Copilot parts and report images are outside this closed match.
The revision recipe does not accept binary parts such as registered pictures, or paths with
punctuation such as `(`, `)`, `&` and `%`.

The comparison checks definitions and refresh evidence around the exact app and count
requests for the selected pinned project. The Fabric crate's `test-read-session` feature exposes
`ReadSession::stand_in` to supply a test clock and invented token. Only a development dependency
enables it. A date paired with a date-time, or a filter that is not text, sends no count and stays
undecided. Equal epochs are a tripwire: a model edit undone between reads or a report edit undone
before the run can escape detection. Model time's behavior on edits has not been proved.
A capture writer must read history and the change row
before opening the page. An older entry needs an end time no later than the selected refresh's
end, or `Cancelled` status if its end time is missing. A newer non-completed entry also holds.
The first observation must be more than 10 seconds after the selected refresh completed.
Record the epoch as `<lowercase refresh ID>/<r>/<m>/<s>/<v>`,
using `YYYY-MM-DDTHH:MM:SS.fff` without zone conversion for the three times and `-` for a blank marker.
Dataset replica and identity settings must still agree at the close.
Times, filters and values remain writer claims. Confirm query cache is
off, use no bookmark or binding override, and set `persistentFiltersEnabled: false`.
We did not confirm the query cache in either [observed comparison](#observed-comparison-results):
we did not read the model's query-caching setting. The tool does not set it, and the service
documents the default as off. Do not take either run as an example of this paragraph.
SDK filters belong to report, page or visual; ordered sort, drill and sync exposure remain unverified.

## Version 1 capture records

The `rfm-powerbi` comparison crate can compare one visual with a caller-supplied native
table. The page's results are read by tooling outside this repository; the comparison
crate does not execute queries.

- A UTF-8 JSON record has `version: 1`, `source: "powerBi"`, `report` (`id`, `revision`),
  `model` (`id`, `revision`, `dataEpoch`), `idForm` (`live` or `fixtureAlias`),
  `capturedAt`, `adapter` (`version: "1"`, `decoder: "v1"`), `pages`, and `completed: true`.
  A page has `pageId`, `stateKey`, `state`, `sdkVisualCount`, and `visuals`, including
  an entry for each visual with no readable result. Both revisions and the state key
  have 64 lowercase hexadecimal digits. `capturedAt` and non-null `observedAt` are UTC
  strings ending in `Z`. IDs are case-sensitive.
- Each state value (`mode`, `filters`, `slicers`, `viewport`, `locale`, `sort`, `drill`,
  `securityContext`) has a `basis` and `value`. The state key hashes canonical JSON of
  the values, with conjoined predicates and their member sets sorted, visual sorts
  ordered by visual ID, and sort-key precedence unchanged. The reader recomputes
  it. Predicate clauses and members sort lexicographically by their canonical JSON
  bytes, and visual sorts by the UTF-8 bytes of the technical visual ID. Canonical
  object property names sort by UTF-16 code units; the order of keys inside a
  visual's sort is significant. `basis` is `observed` or `fromDefinition`; `filters`,
  `slicers`, `sort`, `drill` and `securityContext` must be `observed`. `mode` is `savedOpen`,
  `viewport` is `[width, height]` in CSS pixels (1–16,384 each), `locale` is a language
  tag, and `slicers` and `drill` are empty arrays. `securityContext` is a nonempty
  opaque tag for the effective filters and roles; use the same tag for the same
  context in the independently built state. Unsupported state holds all comparisons
  on that page as `unsupportedState`. Callers can read the
  certified state and hash an independently built expected `State` with the same rule.
- Visuals have `sdkVisualId`, `kind`, `status`, `reason`, `columns`, `grainKeys`, `rows`,
  `window`, and `provenance`. The reader checks the status and reason, exact-owner
  binding and observation time, column and key inventory, row width, total bands,
  and window arithmetic. Duplicate or unknown fields, incomplete inventories,
  nested filter members, ambiguous sort entries and invalid window metadata
  refuse the whole record, not just one visual. Limits include 16 MiB per file,
  1,500,000 JSON values, 128 pages, 512 visuals per page, 64 columns per visual,
  20,000 rows per record, and 64 KiB per JSON string. These limits apply before
  the reader constructs native tables.
- Column types are `bool`, `text`, `i64`, `decimal4`, `f64`, `date`, and `dateTime`.
  Signed integers and scale-four decimal units use canonical integer strings;
  finite reals are strings in Rust's shortest round-trip decimal `Display` form,
  such as `"1.25"`, `"1.1000000000000005"` or `"0.0000000005"`. Both signs of zero
  use `"0"`. Alternate spellings such as `"1.0"`, `"1.10"`, `"1E5"` and `"1e5"`
  are unreadable. A writer in JavaScript must convert its defaults: `String(x)`
  gives an exponent for reals smaller than 1e-6 in size and from 1e21 up, and
  `toISOString()` always gives milliseconds and a zone.
  A bare JSON number in an `f64` cell, `NaN` and infinities are unreadable. A JSON
  number outside the parser's range instead refuses the JSON record itself.
  Dates use `YYYY-MM-DD`; date-times use `YYYY-MM-DDTHH:MM:SS` with `.sss` only
  for nonzero milliseconds, without a zone or offset. The same canonical real and
  date-time spellings are required for typed filter members before the state key is
  computed; invalid spellings there refuse the record as `ambiguousState`.
  A missing, null or unknown
  column type or an unreadable atom holds the visual as `unsupportedType`. Each row has an explicit
  `detail`, `subtotal`, or `grandTotal` band; subtotals name retained keys in `level`.
  A key and its aggregation are different projections; column position is not identity.
  The `projection_id` helper writes compact JSON text of `[kind, table, field, function]`.
  `kind` is `group`, `measure`, or `aggregate`; `function` is the canonical aggregate
  name (`SUM`, `AVERAGE`, `MIN`, `MAX`, `COUNTA`, `DISTINCTCOUNT`) and JSON null otherwise.
  The same form is used in `columns[].id`, `grainKeys`, subtotal levels and sort keys.
  Filter `fieldId` always uses `["group", table, field, null]` encoded as compact JSON text.
  IDs are 1 to 512 UTF-8 bytes with no control characters. The reader checks the
  owner ID against the record; it does not resolve the field against a deployed model.

| Member | Required contents |
|---|---|
| `state.filters.value[]` | `scope` (`report`, `page` or `visual`), corresponding `ownerId`, `fieldId`, `type`, `op: "in"`, and a nonempty `values` array of distinct native members. |
| `state.sort.value[]` | `visualId`, `keys`; each key has `columnId` and `direction` (`asc` or `desc`) in engine precedence order. A non-null `window.sort` must agree with the state's entry; no entry means no keys. The unsorted sampled charts use a null window sort and no state entry. |
| `columns[]`, `rows[]` | Each projection has `id`, `type` and `role` (`key` or `measure`). `grainKeys` lists the key IDs. A row has `role`, `level` (a proper nonempty subset of retained key IDs on subtotal rows, null otherwise), and `cells` in column order. Non-retained key cells in totals must be null. Duplicate totals and several detail rows with no keys are refused. |
| `window` | Null, or `mode` (`complete`, `prefix`, `unknown`), `offset`, `shownDetailRows`, `totalDetailRows`, `sort` (keys or null), `requested` (null or `{kind,count}` with a positive count or null), and `basis` (null or `noReduction`). Counts and offset are nonnegative integers or null; the count metadata describes detail rows, not total bands. A usable `complete` window has zero offset, `noReduction`, and equal shown and total counts if the total is known. `prefix` and `unknown` require a null basis. An explicit prefix starts at zero and shows fewer rows than its total if known. |
| `provenance` | `channel: "pageResult"`, `binding` (`exactOwner` or `none`), `observedAt` (UTC or null). Exact owner requires a time at or before capture; `none` requires null. `comparable`, `windowed` and `noData` need exact owner. |
| `status`, `reason` | `comparable` with null; `windowed` with `windowed`; `noData` with `bothTablesEmpty` and a complete empty window (`columns` may be `[]`); `unknownShape` with `unknownShape`; `failed` with `captureFailed`, `unbound`, `ambiguousResult`, `unsupportedType`, `unsupportedState`, or `unknownShape`. `unbound` and `ambiguousResult` require binding `none`. `failed` and `unknownShape` carry no rows or window. |

Inconsistent visual shapes, duplicate totals, invalid binding or observation time,
invalid status/reason pairs, and repeated filter members refuse the whole record.

The library reads the reported roles, types, ownership, observations and revision
labels as claims. It compares `sdkVisualCount` with the record's visual list, not
with a live inventory. It does not prove which deployed project, principal, or refresh
produced the record. The `report.revision` and `model.revision` strings in the invented
fixture are invented placeholders, not digests computed from its project files.
The caller must attest that binding and the app's query, confirm
the state against its own settings, and run any separate count for this visual's
observed filters and full grain. A capture alone cannot produce a match.

A known hidden window is `windowed`, even if its mode is unknown. Completeness
is a capture claim, not a row count proved by the reader. A complete unreduced
capture can declare `noReduction`; a request for reduction contradicts that basis.
With no independent count, the single-visual comparison accepts a complete claim
as evidence, and a differing candidate fails.
An independent nonblank group count above or below the captured count holds a
claim of completeness as `completenessUndecided`. For a produced chart eligible
to compare with a saved default sort, the project join requires the capture to report
fewer detail rows than its retained request limit. Both numbers are required, and a
separately read count must agree with the captured and produced detail-group counts.
The record has no member for a reply that restarted, came in parts or lacked its
completion mark. For such a chart the capture writer must record that reply, or one
at its limit, as `windowed` or `unknownShape`, never as `comparable`.

An empty sampled chart is `comparable` with zero rows, not `noData`, until
independent evidence establishes whether any groups were withheld. `engineMark` and
`belowCount` refuse the whole record. Without a completeness basis, the independent
count can establish that no group was withheld. With a complete candidate that agrees
with the count, a smaller result
can be `reductionPossible` or `differsUnderReduction` on row evidence. A column
mapping mismatch fails; a candidate whose group count disagrees with the independent
count cannot establish reduction. The first-N check requires a complete candidate in the
same engine order with a unique cut and explicitly classified totals. It is a
diagnostic, not a way to turn `windowed` into a match. The library checks numeric
ordering where it can. At the cut, the first unequal sort key must separate the
rows: a real or decimal/real sort measure within tolerance is still tied, even if
a later key differs. The caller attests actual collation and null ordering.

The shared matcher compares tables as multisets at exact displayed keys, including duplicates and
explicit total bands. Null is not zero, empty text, or an omitted row or cell.
Integers and reals pair only at exact integral values within ±2^53; decimals are
rescaled without loss; dates pair with wall-clock times only at midnight.
Decimal/real and real/real keys use exact tagged identities: widening a fixed
decimal to a binary real could merge distinct keys. Real measures use an absolute
or relative bound of `1e-9`. The shared matcher does not accept a decimal/real
measure pair: the library checks the whole table, including keys, bands and other
measures, without rounding the decimal to a real first. The library also checks
one-way inclusion for uncertified reduction; an inclusion is never a full match.
Exhausting the matching budget holds a full or first-N check as `matchingUndecided`
only if no decisive mismatch was proved. A proved difference still fails a full
or first-N check; in an uncertified subset it is `differsUnderReduction`, not a full
verdict. Budget exhaustion while collecting native statistics does not change
a verdict reached by the shared matcher. In that case the shared reason classes
stand: a wrong exact measure can be reported as missing and extra groups.
`matcher_disagrees` flags a difference in verdict or the all-null result when both
matchers finish. The shared verdict still stands. The
result includes compared and identical cell counts, largest numeric differences,
and non-null mixed-pair counts per measure. Coverage counts all paired and
omitted rows on each side and names omissions due to the local budget separately.
Unmatched rows within a group can be paired in sorted order for statistics.
Those are deterministic pairs, not the closest possible pairs.
Two read empty tables, no compared measure, and an all-null match are distinct
from an ordinary match. A known app refusal, timeout or memory limit takes
precedence over capture holds. Otherwise the library checks missing or unreadable
capture evidence before a query-not-run hold. The complete example is `capture.json`
beside the invented PBIP. It uses `fixtureAlias`; its values describe the
invented model's generated rows after its invented page filter. Its values and
revision labels are not evidence from a live report.

### Join a project to typed results

The project comparison library joins technical page and visual names to the
producer's bindings and follows the emitted zone, sheet and static query. It
reports exclusions and retains the producer's refusal code for a placeholder.
It derives the expected saved-open key from the local definition and independently
verified run settings. A capture supplies observed state, not the expected state.
The saved-open proof does not cover bookmarks, hierarchies, synced or restricted
slicers, or filters other than literal `in` and `And`. It leaves a default sort
out of the expected state if the visual has no produced query, but keeps any
explicit sort. It also leaves a default sort out for a produced chart with one
group and one value. A default sort on any other produced visual, such as a
card, or on a visual with an ambiguous binding still holds the page.
With observed empty drill, a readable bar can have one active category followed by
one explicitly inactive category and one value, with no other field wells. That closed
level does not hold its neighbours. The bar itself is drawn at its first level if the
producer's other rules allow it. Any other
bar with more than one category field holds the page, including two active categories,
a level with no saved active state, a hierarchy, another field well or saved expansion.
The comparison does not check every other visual this way. A matrix with a saved
expansion, a column or line chart with several active levels, or a visual whose query
the reader did not keep may not hold the page. The capture writer must check the saved
query of every visual on the page before recording an observed empty drill list. That
check does not read the SDK's drill state.
A treemap's saved query, if the reader kept it, is checked whether or not the treemap is drawn. An
explicit sort that the capture does not list, a hierarchy level, or a field saved as not active then
holds the page.

An ordinary slicer can be in any display mode if its only data setting is the mode,
it has no saved selection or sync, its filter list has no condition or refused entry,
and the capture observes an empty list. An empty filter entry does not hold. A slicer
with no saved mode still holds the page.
`clockDependent` means query-time clock dependence could not be excluded, not
that a clock was observed. A readable culture whose only body is Q&A linguistic
metadata does not hold a page. Other culture entries hold it, and so does any refused
file other than a page, visual or bookmark; ignored editor parts do not. A role,
perspective, named expression or data-source declaration, report extension,
calculation group, or non-import storage holds the whole page. A calculated column,
field parameter, or non-plain measure expression can hold the owning visual; an unsafe
report or page filter holds the whole page. A clock read only at refresh supplies the
same stored values to both queries while the attested data epoch is unchanged.

The caller must establish that the opened project is the definition at the
attested report and model revisions. The join compares report ID and revision,
model ID and revision, and data epoch with the capture; it cannot see the
published definition. Report ID also owns the report filters. The caller
supplies verified locale, CSS-pixel viewport, and a tag for effective filters
and roles; runs both queries against the attested model, principal, and locale;
and rechecks revisions and refresh after each query, even on failure. A caller
seeking live evidence must reject captures marked `fixtureAlias`.

The join decides in this order:

1. Keep the producer's refusal code for a placeholder. Visible group members
   are refused as `visualGroup`; visuals on a named page without a readable
   size are `notProduced`.
2. Before sending a query, hold an absent page or zone, duplicate names,
   unpublished local schema, unverified revision, or unbound or dynamic module.
3. Send the app query, recheck revision, then report a verified engine
   refusal, timeout, or memory failure.
4. Hold a record for the wrong report, model, revision, or refresh.
5. Hold absent record, page, or visual evidence, or a failed capture.
6. Hold unprovable expected state or clock independence.
7. Check the record's binding, shape, state, types and window. With those
   prerequisites verified, a proved column mismatch fails before unread
   types, row bands, window or completeness can hold the verdict.
   One exception: a default-sorted chart whose record is otherwise usable, but
   does not show fewer rows than its request limit, holds as
   `completenessUndecided` before its columns are checked.
   Without a record nothing is compared, and a state the join cannot derive
   (a drill level, bookmark, or field parameter) can change the displayed
   columns. Checking the clock with the state can over-hold, never falsely match.
8. Apply the single-visual value rules. The join requires an independently
   certified unreduced, uncapped result or a separate nonblank detail-group
   count to establish completeness; the capture claim alone is insufficient.
   For an eligible default sort only the separate count will do.
   If a count is requested, a failed post-count revision check holds the verdict.
   Two complete empty tables whose column IDs and roles agree hold as
   `bothTablesEmpty` even if their declared types cannot be paired; the result
   still needs the exact emitted aliases.
   A complete `noData` record against nonempty app rows fails only at verified
   count zero, or, without a count, if the caller has independently certified
   that nothing was reduced.
   A contradictory positive count leaves completeness undecided.

The caller supplies complete, typed results with exact aliases. No saved sort
means no expected order: the value comparison does not depend on order. The
same applies to an eligible default sort: a match says that the groups and their
values agree, not that either side shows them in the saved order. Don't put
diagnostic order for that default in `state.sort` or `window.sort`. A first-N
diagnostic requires explicit engine order (including null and collation
semantics), a verified count, and a unique cut. An equal leading real sort
measure cannot certify a cut merely because a later key differs. The diagnostic
cannot turn a window into a match. The join has no service client and does not
change the offline producer.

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
  The [offline reader](#current-offline-reader) lists the accepted schema revisions and reads
  into a typed inventory in Power BI's own terms, as `rfm_ir::workbook` holds a Tableau
  workbook in Tableau's terms.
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

The offline producer targets the **assembly input**, not the semantic IR or the data plan:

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

### What the full migration path still needs

The assembly input can describe pages without a layout plan, as the offline producer does.
The full migration path retains source-specific assumptions beyond that descriptor:

| Today (Tableau's terms) | Needed |
|---|---|
| A page is a dashboard or a worksheet tab; its parts are zones | A page and its visual containers, of which a dashboard and its zones are one case |
| A sheet module is a worksheet | A visual, of which a worksheet is one case |
| The chart description ([packages/kit/src/grammar/types.ts](../../packages/kit/src/grammar/types.ts)) mirrors Tableau's worksheet: rows and columns shelves, one marks card per measure | A description a field-well visual can also fill. The common Power BI charts (column, bar, line, area, scatter, pie, combination) map onto shelves and layers; a card maps to the library's value card; a table to its text table. A treemap with one group and one value maps onto tiles. A matrix, waterfall, funnel, gauge or KPI needs a new component or a grammar extension |
| Actions are Tableau's filter and parameter actions; controls are Tableau's filter and parameter controls | Also cross-filtering and cross-highlighting, slicers, drill down and drill through, bookmarks |
| Formats and defaults are Tableau's (`tableauFormat`, Tableau's fonts and colours, the workbook's locale) | A formatter for Power BI's format strings, and a theme taken from the report |
| Names (components, files, DOM ids) are derived from Tableau's names | Derived from the source's names, by the same deterministic rule |
| Fixtures and the gates' references are Tableau captures (`rfm_ir::oracle`) | A reference the gates can read whatever the source: a source-neutral capture, or a second capture type the gates accept |

The offline producer goes straight to the chart description. Whether the visual plan
(`rfm_ir::visual`) generalises for the end-to-end migration is still open.

## How proof would work

### The oracle

Power BI itself, read by a script, as Tableau is read today. The capture would record, per page
and state, each visual's data with native and formatted values, each visual's position and size,
and what it drew. It fails closed: what could not be read is a recorded failure, never an empty
table.

How to read a visual's data for that full capture is to be established. Candidates:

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

## The first end-to-end slice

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
5. Does the visual plan (`rfm_ir::visual`) generalise for the end-to-end migration?
   The offline producer does not use it.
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
