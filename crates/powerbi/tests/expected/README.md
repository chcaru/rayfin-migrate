# Expected Power BI inventories

Each `<id>.json` describes the synthetic fixture with the same builder name in
[`rfm_testkit::powerbi`](../../../testkit/src/powerbi.rs).
These files were written from the fixture files and the published documentation,
without running the reader or reading its output.

`pbi-reference-expected/1` is a closed JSON format. Files are UTF-8 with sorted
keys, two-space indents, LF line endings and one final newline. The top level
contains `format`, `fixture`, `objects`, `diagnostics`, `parts` and `summary`.

- `objects` lists the report and binding, scoped filters, registered resources, refused theme references,
  pages and containers, bookmark groups and bookmarks, and report-local
  measures. Each entry has a kind, identity path, parent identity, sibling
  order, declaring location, read flag, refusal code and diagnostic codes.
  Fields specific to the kind carry decoded values. Missing values are `null`
  except where the kind omits an optional member. A container refused before
  decoding is matched by location, not by a name taken from the input.
- `diagnostics` lists code, severity, project-relative part and JSON Pointer,
  sorted by part, pointer and code. The empty pointer denotes a whole part.
- `parts` lists project files by relative path, with a disposition, optional
  ignore rule, JSON unit count and any ignored or unhandled subtrees. A unit is
  a member value or array item below the root, including containers.
- `summary` counts object dispositions by kind, external bindings, undecided
  values, diagnostics by code, part dispositions and JSON coverage.

Paths use `/`; ranges, content keys, raster digests and connection text are
not included. Raster metadata is limited to byte length and media type.
Comparison uses numeric values rather than numeric spellings.

The comparison keys objects by parent and identity, or by part if the
identity was not decoded. It uses the reader output without reopening the
fixture. Diagnostics use the reported path; reference pointers are reduced
to schema paths by omitting array indices and using the owning object's
path for an unknown member. Object counts come from `counts`; aggregate
JSON coverage includes one more consumed unit per parsed root than the
reference counts. Reference ignore rows supply expected totals by rule.

The comparison leaves out:

- Per-part rows and part totals other than ignored parts: the reader
  does not emit per-part coverage and counts deferred and missing parts
  and refusals within decoded parts differently.
- Locations and diagnostic links of model bindings, resource payloads,
  bookmark groups and measures; statuses not carried by model bindings,
  bookmark groups or measures; a filter's codes other than its refusal code.
  Model scan state is reported separately.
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
  excluded parts, limit refusals and the coverage `complete` flag.
