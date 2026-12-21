# Expected Power BI inventories

Each `<id>.json` describes the synthetic fixture with the same builder name in
[`rfm_testkit::powerbi`](../../../testkit/src/powerbi.rs).
These files were written by another agent, from the fixture files and the
published documentation. That agent did not run the reader or read its code,
tests or output; it had the reader's word lists and diagnostic codes. Each
difference the comparison then found was ruled on from the documentation and
the reader's stated rules, and only what each ruling named changed: some
rulings changed the reader, others these files.

`pbi-reference-expected/3` is a closed JSON format. Files are UTF-8 with sorted
keys, two-space indents, LF line endings and one final newline. The top level
contains `format`, `fixture`, `objects`, `diagnostics`, `parts` and `summary`.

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
  coverage. `tmdlUnits.generic` is included in `tmdlUnits.consumed`.

Paths use `/`; ranges, content keys, raster digests and connection text are
not included. Raster metadata is limited to byte length and media type.
Comparison uses numeric values rather than numeric spellings.

The comparison keys objects by parent and identity, or by part if the
identity was not decoded. It uses the reader output without reopening the
fixture. Diagnostics use the reported path; reference pointers are reduced
to schema paths by omitting array indices and using the owning object's
path for an unknown JSON member. TMDL diagnostic paths are compared as
reported, without removing declaration names from the reference paths.
Report counts come from `counts`; model kind counts come from the projected
inventory entries and their statuses. Aggregate JSON coverage includes one
more consumed unit per parsed root than the reference counts. Reference
ignore rows supply expected totals by rule.

For a read visual with a decoded query, `queryBinding` records readiness and
the first refusal code, or `null` for a ready query. A binding refusal does
not change the visual's read status. A filter refused during decoding can
still refuse the visual; a refused visual has no `queryBinding`.

The model projection preserves catalog order and authored reference names
after unquoting, including their case. Calculated columns have an opaque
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
  `showAll`, `nativeQueryRef` and `format`. A refused visual's query and
  content; its identity, type, visibility and layout are still compared.
- Bookmark state version and sections. Empty versus absent interactions,
  sort keys and bookmark options that the reader represents alike.
- Diagnostic spans, lines, columns and ordering across codes; content keys,
  report part exclusions, limit refusals and the coverage `complete` flag.
