# Expected Power BI inventories

The files in `p4a/` are the producer's expected `power-bi-record/1` records.
An agent that had not written the producer wrote the first records from the
synthetic fixtures and the rules, without running it. Later changes were made
by hand from the rules, some by the producer's author before the producer ran
on them. For the saved-format change, an agent that did not see the producer
wrote the new and changed entries in `p4a_page.json`, `p4a_pages.json`, and
`p4a_refusals.json`. The producer's author wrote `p4a_formats.json` from the
fixtures and the rules before running it on the element-format and logarithmic
axis cases. The producer's author also wrote `p4a_axes.json` from the saved-axis
and Count format rules before running the producer on those cases.
The producer's author also wrote the unlisted adornment and scale cases in
`p4a_axes.json` and updated its secondary-axis case, and separately updated four
entries in `p4a_refusals.json` to restore previously drawn visuals, before running
the producer on the changes.
The restored cards also name `displayUnits` when no saved setting disables it.
Four of these entries first lacked `displayUnits`; they were corrected by the rule after a run failed.
An element's unscaled readable general code is named, but applying a scaling field
format in its place refuses the visual. A chart's data-label code is only named:
the chart has no data labels.

The record does not contain a `fixture` key. A `groupBy` or `values` entry has
a `format` key only if the app applies that pattern. `order.by` does not repeat
it. `formatNotApplied` is the format refusal. `numberFormat`, `logarithmicAxis`,
and `displayUnits` are omissions on drawn visuals, in that order when present.
The tests compare each complete file byte for byte.

Each `<id>.json` describes the synthetic fixture with the same builder name in
[`rfm_testkit::powerbi`](../../../testkit/src/powerbi.rs) or
[`crates/powerbi/tests/support/b4.rs`](../support/b4.rs), which builds the saved-condition
and slicer fixtures, or the checked-in project with the same name in [`../fixtures/`](../fixtures/).
These files were written by another agent, from the fixture files and the
published documentation. That agent did not run the reader or read its code,
tests or output; it had the reader's word lists and diagnostic codes. Each
difference the comparison then found was ruled on from the documentation and
the reader's stated rules, and only what each ruling named changed: some
rulings changed the reader, others these files. The format 4 files were
written the same way, from the fixture files, the saved query schemas and the rules that
[saved filter conditions and slicer selections](../../../../docs/sources/power-bi.md#saved-filter-conditions-and-slicer-selections)
now states.

Another agent generated the `unpublished_revision` and
`unpublished_revision_ready` fixture projects and expected files with separate
scripts from the schema, reader rules and revision exception, without running
the reader.

An independent reference author also wrote `stacked_bar` and `new_card` and their
expected inventories from the synthetic projects, the published schemas and the
rules for formatting findings, without running the reader. They were copied unchanged.
The inactive hierarchy and saved expansion case in `report/stacked_bar_expansion.json`
was written with its test, not by the independent author.

`pbi-reference-expected/4` is a closed JSON format. Files are UTF-8 with sorted
keys, two-space indents, LF line endings and one final newline. The top level
contains `format`, `fixture`, `objects`, `diagnostics`, `parts` and `summary`.
Format 4 differs from format 3 in two places: a scoped filter's `predicate`
is a tree, and a `slicer` container's content carries its saved selection.

- `objects` lists the report and binding, the local model and its catalog,
  scoped filters, registered resources, refused theme references, pages and
  containers, bookmark groups and bookmarks, and report-local measures.
  Model entries follow the binding: each table and its columns, measures,
  hierarchies and partitions, then relationships and model context headers.
  Each entry has a kind, identity path, parent identity, sibling
  order, declaring location, read flag, refusal code and diagnostic codes.
  Fields specific to the kind carry decoded values. Missing values are `null`
  except where the kind omits an optional member. A container refused before
  decoding is matched by location, not by a name taken from the input.
- `diagnostics` lists code, severity, project-relative part and JSON or TMDL
  declaration pointer, sorted by part, pointer and code. The empty pointer
  denotes a whole part.
- `parts` lists project files by relative path, with a disposition, optional
  ignore rule, unit count and any ignored or unhandled subtrees. A unit is
  a JSON member value or array item below the root, including containers,
  or a TMDL declaration, reference, property, attached default or description.
- `summary` counts object dispositions by kind, external bindings, undecided
  values, diagnostics by code, part dispositions, JSON coverage and TMDL
  coverage. `summary.counts.unpublishedRevisionFiles` counts `PBI0008` files
  and is omitted at zero. `tmdlUnits.generic` is included in `tmdlUnits.consumed`.

Paths use `/`; ranges, content keys, raster digests and connection text are
not included. Raster metadata is limited to byte length and media type.
Comparison uses numeric values rather than numeric spellings.

The comparison keys objects by parent and identity, or by part if the
identity was not decoded. It uses the reader output without reopening the
fixture. Diagnostics use the reported path; reference pointers are reduced
to schema paths by omitting array indices and using the owning object's
path for an unknown JSON member, except that an unhandled formatting object
of a non-slicer query visual keeps its exact object pointer. TMDL diagnostic paths
are compared as reported, without removing declaration names from the reference paths.
Report counts come from `counts`; model kind counts come from the projected
inventory entries and their statuses. Aggregate JSON coverage includes one
more consumed unit per parsed root than the reference counts. Reference
ignore rows supply expected totals by rule.

A filter's `field` is its declared `field` member, or `null`. Its
`predicate` is `null` when the filter has no definition or is refused, and
otherwise one node with a `kind`:

- `in`: `field` and `values`, the literals of the one-literal tuples.
- `not`: `operand`, a node. `and` and `or`: `left` and `right`, nodes.
- `comparison`: `field`, `comparison` and `value`, a literal. `comparison`
  is `equal`, `greaterThan`, `greaterThanOrEqual`, `lessThan` or
  `lessThanOrEqual`, for `ComparisonKind` 0 to 4.
- `between`: `field`, then `lower` and `upper`, literals.
- `contains` and `startsWith`: `field` and `value`, a text literal.
- `topN`: `field` (the outer column), `top`, `direction` (`ascending` for
  `Direction` 1, `descending` for 2) and `orderBy`, the order-by operand.

A field is a column `{entity, kind: "column", name}`, a measure (kind
`measure`), a hierarchy level `{entity, hierarchy, kind: "hierarchyLevel",
level}` or an aggregation `{function, kind: "aggregation", of}`, where
`function` is the schema's number and `of` is a column. Entities are
resolved through the definition's `From` aliases. A literal has a `type`:
`string` (unquoted, `''` read as `'`), `integer` (`L`), `double` (`D`),
`boolean`, `null` (no `value`) or `datetime`, whose `value` is the text
inside `datetime'…'` as written.

A `slicer` container's `content.slicer` has `mode`, `sync` and `selection`.
`sync` is `null` without a `syncGroup`, and an absent flag is `null`.
`selection` is `null` when no `objects.general` entry holds
`properties.filter.filter`; otherwise it has `predicate`, a node or `null`
when refused, and `refusedBy`. A refused or unbound selection's code is also
in the container's `codes`. An `advancedSlicerVisual` is refused with its
selection. A projection without an `active` member has `active: null`.

A refused condition's diagnostic and unhandled subtree point at the member
that breaks the grammar: the expression kind for a refused or misplaced
operand, the extra member or entry for a structural refusal, the filter's
`type` when type and shape disagree, the `From` entry of a further top N
source, and the value for a bad number, direction, top or `datetime`. A
missing operand points at the expression that lacks it. A field inside a
decoded condition or order-by that does not bind points at the operand that
names it, the object holding `Column`, `Measure`, `Aggregation` or
`HierarchyLevel`, as a projection's or filter's `field` does.

For a read visual with a decoded query, `queryBinding` records readiness and
the first refusal code, or `null` for a ready query. A binding refusal does
not change the visual's read status. A filter refused during decoding can
still refuse the visual; a refused visual has no `queryBinding`. A filter
refused during decoding refuses its page or report in the same way: `read`
is `false`, and `refusedBy` and `codes` carry the filter's code. Each query
in that scope records the filter's code; a filter field that does not bind
gives those queries `PBI0401`. A refused or unbound slicer selection gives its code to
otherwise-ready queries on its page and on each page holding a slicer of its sync group whose
`filterChanges` is not `false`.
A `slicer` refused before or while its `objects` are read has an unread selection
and blocks the same queries with its own refusal code; a `slicer` refused at another
member after its `objects` were read blocks only if its own selection is refused or
does not bind. An `advancedSlicerVisual` is refused, with `PBI0103` unless another member
refuses it first, and its selection is not read; it blocks the same queries only if it
holds a saved selection or the reader could not tell whether it holds one. A `listSlicer`
remains refused with `PBI0102`; it blocks only when a saved selection is detected or
cannot be ruled out, including through a linked slicer. A visual whose file cannot be
read far enough to know its type blocks the queries of its own page with its refusal
code and does not propagate, since its sync group is unknown. These blockers
apply last: a query that an earlier blocker holds keeps its first code.

A sibling without a `z`, including a visual whose file cannot be read, sorts
before siblings that have one; a visual without an internal name sorts
before named ones, and the file's location breaks any remaining tie. When a `slicer`
is refused, its name, position, type, visibility and the members read before the refusal
are consumed, and every part the reader did not interpret, including its query, is counted
as unhandled. Any other refused visual keeps its whole `/visual` body unhandled, as
`b4_slicer_selections.json` shows.

The model projection preserves catalog order and authored reference names
after unquoting, including their case. A table's columns are listed by
name in ordinal string order, which is the catalog's order, not declaration
order; their `order` follows it. Calculated columns have an opaque
`expression`, or `null` for a column without DAX. An omitted hierarchy
visibility flag is `false`, as with other model visibility flags. A culture
has object kind `culture` and uses `cultureInfo` in its TMDL declaration
pointer. Roles carry the `filters` count, not the table permission total.
Partition and data source defaults remain in the original model and do not
appear in their projected rows.

The projection represents the reader's model status, even when required
files are unavailable. It reports TMDL part dispositions from declaration
locations and explicit exclusions, including model editor-state exclusions.
An unavailable TMDL part is represented by its finding on the reference
side.

The comparison leaves out:

- Per-part JSON rows, per-part unit counts and subtree ledgers, and
  aggregate part totals other than ignored parts. The reader does not
  emit per-part coverage. The TMDL comparison uses aggregate unit counts
  and separately compares the part dispositions the inventory shows.
- Locations and diagnostic links of model bindings, resource payloads,
  bookmark groups and measures; statuses not carried by model bindings,
  bookmark groups or measures; a filter's codes other than its refusal code.
  The model binding's scan state indicates whether the reader produced a
  local model catalog, including a refused catalog.
- Report custom-visual registrations and formatting; active and landing candidates rather than the
  resolved opening page. Resource disabled flags and digests.
- Theme import versions and the decoded display name and palette of a base theme.
  Read themes appear only as report facts; refused theme references have their own rows.
  Report setting values: `defaultDrillFilterOtherVisuals`, `defaultDisplayUnitsToNone`,
  `defaultFilterActionIsDataFilter`, `useDefaultAggregateDisplayName`,
  `isPersistentUserStateDisabled`, `locale`, `fieldParameterReportSettings` and
  `slowDataSourceSettings`.
- Page node IDs, the visibility value beyond whether it is hidden, extra
  binding flags and page formatting. Visual formatting other than the title.
- Query default sort, drill-disabled flag and the projection fields
  `showAll`, `nativeQueryRef` and `format`. A Top N condition's `selected`
  operand in the subquery, distinct from its outer `field`. A refused visual's query and
  content; its identity, type, visibility and layout are still compared.
- Bookmark state version and sections. Empty versus absent interactions,
  sort keys and bookmark options that the reader represents alike.
- Diagnostic spans, lines, columns and ordering across codes; content keys,
  report part exclusions, limit refusals and the coverage `complete` flag.

## Saved filter conditions and slicer selections

The [source documentation](../../../../docs/sources/power-bi.md#saved-filter-conditions-and-slicer-selections)
states the grammar, refusal codes and schema links for format 4.

- A refused or unbound slicer selection blocks otherwise-ready queries on
  the slicer's page and on each page holding a slicer of the same sync
  group whose `filterChanges` is not `false`. An existing query blocker
  stays. `visualInteractions` with `NoFilter` does not exempt a query.
  A refused slicer supplies its visual's code if the selection was not
  read. A refused visual of unknown type blocks its own page only.
- `Annotations` in the `Where` clause of a slicer's selection refuses
  the selection with `PBI0103`; the schema leaves its content open. In a
  filter pane condition it is ignored as authoring metadata.
- A slicer's selection is read from
  `objects.general[].properties.filter.filter`. A `general` entry with both
  `selector` and `filter` is refused with `PBI0103` at its selector.
- A Top N subquery may have a further `Type` 0 source that only the
  `OrderBy` operand refers to. A further source that the selected column,
  the outer column or any other expression refers to is refused with
  `PBI0103`. The order-by operand binds as usual: a missing measure is
  `PBI0401`.
- Fixtures: `b4_predicates`, `b4_predicate_refusals`, `b4_report_refusal`,
  `b4_top_n` and `b4_slicer_selections` are new. `filter_scopes` and
  `selector_sync` changed shape; the other files changed only `format`.

Additional comparison rules:

- Columns are listed in the catalog's order, which is by name. `KiteBins`
  lists `GaugeCount`, `MarkedAt`, `TagCode`, as `model_calculated` already
  pins for format 3.
- A filter refused during decoding refuses its page or report, under the
  rule that unread saved filters refuse their scope: the page or report is
  not read and carries the filter's code. Its queries stay blocked.
- `PBI0401` for a field inside a decoded condition or order-by points at
  the operand that names the field (`.../OrderBy/0/Expression`,
  `.../Comparison/Left`), except that a condition testing its slot's own
  field reports the code once at the slot field.

Fixture `b4_unread_slicers` covers selections that are never read:

- page `1-missing-sync-name`: a slicer whose `syncGroup` has no `groupName`
  is refused (`PBI0201` at `/visual/syncGroup`) and blocks its own page
  only. A table there whose own field does not bind keeps `PBI0401`.
- page `2-bad-objects`: a slicer of group `G` whose `objects` is not an
  object is refused (`PBI0201` at `/visual/objects`). It blocks its page and
  page `3-sync-default`, whose `G` slicer leaves `filterChanges` absent.
- page `4-sync-disabled`: its `G` slicer has `filterChanges: false`, so its
  queries stay ready.
- page `5-unknown-type`: a visual file that is not valid JSON (`PBI0301`)
  blocks the table on its page and nothing else.
