# Adding a source

**Status: one source works end to end.** Tableau workbooks are that source.
Power BI is in progress: offline commands inventory enhanced PBIR reports and local TMDL
models and write assembly input for supported pages. An opt-in comparison works on Windows only
and compares only the two pinned projects named in the [Power BI guide](power-bi.md#report-scorecard).
Access databases are in progress: offline commands read a database's parts and forms from its
template and write its tables and rows as a SQL database project from an export. These commands deploy nothing,
and no generated page reads that project's tables yet. This page says what
adding a source takes, in the order the work goes. Several shared parts of the tool were
built for the first source and are not yet general; [What is not general
yet](#what-is-not-general-yet) names each one, so that nobody plans on something that is not there.

Read [AGENTS.md](../../AGENTS.md) first (the rules for every change), then
[CONTRIBUTING.md](../../CONTRIBUTING.md) (how a contribution is judged and how it lands). This page
adds what is particular to a source.

## What a source is

A *source* is a kind of file or artifact the tool reads and migrates to a Fabric app. It is either
a report format, such as a Tableau workbook or a Power BI report, or a *data application*: an
application that owns its data, such as a desktop database with its tables, relationships, saved
queries, forms, reports, macros and code.

A source says what its *target* is. The target of a report is a read-only app over a semantic
model that the tool builds from the report's data. The natural target of a data application is an
app that owns its data. The target is stated in the source's proposal, because the gates follow
from it.

What every source shares is the method:

1. **Every object is accounted for.** Each object in the input is converted, refused by name, or
   reported as a diagnostic. Nothing is dropped silently and nothing is guessed
   ([AGENTS.md](../../AGENTS.md), section 4).
2. **The conversion is deterministic.** The same input and the same tool version give
   byte-identical output, and no language model takes part in it (section 3).
3. **The result is proved against the source itself.** The reference is the source's own output,
   read by a script. It is never the tool's own reading of the file, and never documentation
   alone.
4. **The exact residue is handed on.** What was not converted, and what does not match, is listed
   by name, object by object, for a person or an agent to finish.

Terms used on this page:

- A **front end** is the part of the tool that reads one source and produces what the rest of the
  tool works from. Its first part is the **reader**.
- An **inventory** is the list of every object a file holds, by kind, with what became of each.
- The **oracle** is the source's own output, read by a script, used as the reference. A **gate**
  is a pass/fail check against it; the gates of the Tableau source, G0 to G6, are defined in
  [validation.md](../validation.md#gates).
- A **census** is an offline run over a set of the source's files that counts, per file and per
  object, what converts and what blocks, by name.
- A **slice** is one narrow path through the whole tool, from a file to a gated app.

## Status words

A source has one of four states. The maintainer sets it when the change that earns it lands.

| State | Means | Its numbers |
|---|---|---|
| Proposed | Someone has put it forward, in an issue or in a proposal page under review. Nothing is built, and the proposal has not been accepted | None |
| Planned | Its proposal page is in the tree, with its stages. Nothing is built | None |
| In progress | Code for it has landed. It does not yet meet the three conditions below | On its own page, slice by slice, with what each was measured on, and in [CHANGELOG.md](../../CHANGELOG.md) under a heading of its own. Never in the README's Status |
| Supported | It meets the three conditions | In the README's [Status](../../README.md#status) |

The state is shown in four places, which must agree: the README's
[Sources](../../README.md#sources) table, the roadmap's [Sources](../roadmap.md#sources) table,
the first line of the source's page, and the list of sources in the code, which
`rayfin-migrate sources` prints ([below](#the-list-of-sources)). A test fails when they do not.

A source is **supported** when it has all three of these
([roadmap](../roadmap.md#what-supporting-a-source-means)):

1. a census over a public set of its files whose terms allow it;
2. a value gate against the source's own output;
3. the gates on what the app shows and does.

For a report, the third condition is the gates every report source has: G2 to G6. A source of
another kind states in its proposal, gate by gate, which of them apply as they are, what each of
the others becomes for its objects, and which gates it adds. The mapping is never weaker than the
gates it stands for:

- a gate that applies, applies in full;
- a gate that does not apply is named, with the reason;
- a gate that replaces another has a reference that does not depend on the tool's reading of the
  file, counts what it could not judge as not judged, never as a pass, and names every failure.

## What the tool gives a source

"Ready" means a second source can use the part as it is.

| Part | Where | For a second source today |
|---|---|---|
| The list of sources | `rfm_ir::source` ([crates/ir/src/source.rs](../../crates/ir/src/source.rs)); `rayfin-migrate sources` | Ready. A source is declared there once; a command that does not read its files then refuses them by name ([below](#the-list-of-sources)) |
| Node identifiers | `rfm_ir::NodeId`, `NodeKind` ([crates/ir/src/id.rs](../../crates/ir/src/id.rs)) | Ready. A source declares its own kinds as constants |
| Diagnostics and their codes | `rfm_ir::Diagnostic`, `DiagnosticCode`, `Diagnostics`, `Severity`, `SupportLevel` ([crates/ir/src/diagnostic.rs](../../crates/ir/src/diagnostic.rs)) | Ready. A source takes an area of its own for its codes ([below](#where-the-code-goes)) |
| Source locations | `rfm_ir::SourceLocation` ([crates/ir/src/location.rs](../../crates/ir/src/location.rs)) | Ready. A place in a document (a byte range, a line, a column and a path in the document's own structure) and, for a source of many documents, which one ([below](#what-a-diagnostic-points-at)) |
| Coverage accounting | The rule: [AGENTS.md](../../AGENTS.md), section 4. The types: `rfm_ir::coverage` ([crates/ir/src/coverage.rs](../../crates/ir/src/coverage.rs)) | The rule applies as it is. The types count the elements and attributes of XML by path, and serve the XML parts of any source as they are. They do not describe a part that is not XML: there only `Counts` (total, consumed, generic, ignored, unhandled) carries over, and a source writes its own report with the same accounting ([stage 2](#2-a-reader-an-inventory-with-coverage-and-an-offline-census)) |
| JSON Schema of a contract | `rfm_ir::json_schema`, with a snapshot test per contract ([crates/ir/tests](../../crates/ir/tests)) | Ready |
| The command-line contract | [AGENTS.md](../../AGENTS.md), section 8: JSON on stdout, everything for people on stderr, exit codes | Ready. It binds every command of every source |
| Reading an untrusted file within bounds | The Tableau reader's own: `rfm_tableau::Limits` for a file and an archive, and a limit on the nodes of its XML ([crates/tableau/src/lib.rs](../../crates/tableau/src/lib.rs)). The shared bounded reading, `rfm-bounded` ([crates/bounded](../../crates/bounded)): the budget and kept text, the XML guard and parse, the archive preflight and entry reading. The Access reader uses it | Shared for the budget, XML and archives; the Tableau reader does not use it yet. A new reader uses `rfm-bounded`, with the Access reader as the reference named in [Bounded by construction](#bounded-by-construction), and a maintainer pairs with its contributor on the budget |
| Test helpers | `rfm-testkit` ([crates/testkit](../../crates/testkit)) | `Fixture` (a file in a temporary directory), `workspace_root` and `samples` (a source's fetched samples) are ready. `bounded` (the charged-output walk and the source scan of a budgeted reader) is shared. The builders and the `corpus` helpers are for Tableau workbooks |
| The app generator and the component library | [packages/assembler](../../packages/assembler), [packages/kit](../../packages/kit); they read the assembly input, `rfm_ir::app` ([crates/ir/src/app.rs](../../crates/ir/src/app.rs)) | Built for one target: pages of visuals over a semantic model, each visual with a DAX query, in terms that still follow Tableau's. The Tableau front end produces the assembly input; the offline Power BI producer writes it for supported pages. What the full Power BI path still needs is in the [Power BI page](power-bi.md#what-the-full-migration-path-still-needs). For a target that this input cannot describe, see [below](#a-target-the-report-input-cannot-describe) |
| The gates' comparisons | [crates/validate/src/gates](../../crates/validate/src/gates), report types in `rfm_ir::gates` | Tableau's value gate reads its capture (`rfm_ir::oracle`). The shared `ReferenceTable` accepts typed tables from another source and reuses the value matcher; the Power BI comparison for two pinned projects uses it. The code-health gate (G6) judges a generated project in the shape the assembler writes |
| The run, the scorecard and the batch | `rfm-run` ([crates/run](../../crates/run)), report types in `rfm_ir::gates` | `power-bi run` defaults to an offline card; three IDs select Windows-only comparison for one of two pinned projects. Top-level `run` and batch still take Tableau workbooks |
| The census | `cargo xtask census` ([xtask/src/census.rs](../../xtask/src/census.rs)) | It runs the Tableau commands on `.twb` and `.twbx` files. Its method carries over: each stage in a process of its own with a time limit, so that a crash or a hang is a counted outcome; the list and the files outside the repository; counts only. The runner does not take another source's stages |
| The repair briefs | `rayfin-migrate repair` ([repair-and-learning.md](../repair-and-learning.md)) | They read a run's scorecard and its app, so they follow any run whose scorecard names a Tableau workbook. A report's scorecard has the same format, but `repair` refuses it: repair of a report comparison is not supported |
| Deployment, fleet landing, the catalog | `rfm-run`, `rfm_ir::catalog` | They deploy and land a generated Rayfin app. A catalog entry identifies its source by a Tableau workbook's content digest and fingerprints worksheets and calculations |

### What is not general yet

A source arrives at the shared parts; it does not rebuild them, and it does not bend them in its
own pull requests. Where a source needs a shared part changed (the assembly input, the reference
the gates read, a contract in `rfm-ir`), the proposal says which, and that change is a pull
request of its own, before any of the source's code depends on it. It shows the output of every
existing source unchanged. Stage 1 of the
[Power BI plan](../roadmap.md#power-bi-reports-stages) is such a change.

Known today, from the table above: the coverage types for a part that is not XML, the bounds on
reading a file, the assembly input and the component library, the full run and batch for a
non-Tableau source, the census runner and the catalog entry. None of them stops
the first stages: a reader, its inventory and its census need only the parts marked ready, and
bounds of the reader's own.

### A target the report input cannot describe

The assembly input describes a report: pages of visuals, each over a query. An app that owns its
data needs other things described: entities, forms with bound controls, lists, navigation,
actions. The [Access forms reader](access.md#forms-what-is-read) writes a separate data app input.
The assembler can use it to generate read-only form pages with fixture data.

A source whose target the report input cannot describe proposes its own typed input in its
proposal: what it describes, and which parts of an app it asks the generator for. These parts are
shared by every input, and a proposal builds on them rather than beside them: the app shell
(authentication, theme, build configuration, copied from
[examples/skeleton-app](../../examples/skeleton-app)), the layout rectangles, the source map from
generated files back to the objects they came from, the tests emitted with the app, and the repair
briefs.

## What the source brings

- **A proposal**: its page, `docs/sources/<source>.md`.
- **A reader** in a crate of its own, with an inventory, coverage and an offline census.
- **An oracle**: a script that reads the source's own output.
- **Its gates**: the value gate against the oracle, and the gates of its mapping.
- **Synthetic fixtures** for its tests, and public samples named in a manifest.
- **Evidence** with every pull request ([below](#how-its-pull-requests-are-judged)).

The first source is the worked example: [tableau.md](tableau.md) says where each of these lives
for Tableau workbooks.

## The stages

Each stage has the evidence that shows it is done. There are no dates. A stage can be several pull
requests; a pull request that does one thing is easier to judge.

| Stage | Work | What proves it | State when it lands |
|---|---|---|---|
| 1. Proposal | The source's page | The maintainer lands it | Planned |
| 2. Reader | Read a file into a typed form in the source's own terms, within a budget; an inventory with coverage; a census over a folder, offline | On synthetic fixtures every object is accounted for, and each path that leaves one unread changes a count; the budget and its lint gate hold; two runs give the same bytes, on every platform; malformed input gives an error or a diagnostic, never a panic; the census's counts on a public set, or each sample's coverage until one exists | In progress |
| 3. Oracle | Read, by script, what the source itself shows or returns for each object the value gate will judge | Two captures of the same file agree; what cannot be read is a recorded failure, never an empty result | In progress |
| 4. First slice | The smallest input that crosses every boundary: read, generate, build, run, gate | The value gate passes against the oracle for every object of the slice, and fails by name when one is deliberately changed | In progress |
| 5. The remaining gates | Each gate of the source's mapping | Each gate is evaluated on the slice's input and on others, with every failure named | In progress |
| 6. Supported | The three conditions | The census and the gate results are in the README's Status | Supported |

The Power BI stages in the [roadmap](../roadmap.md#power-bi-reports-stages) are these, with one
shared part to generalise first.

### 1. Proposal

Open an issue with the "A new source" form, so that nobody else starts the same and the
maintainer can say early whether it fits. Then write the page, `docs/sources/<source>.md`, in a
pull request of its own. [power-bi.md](power-bi.md) is the model. The page says:

- its first line: the state, written `**Status: <state>` as on the pages that exist (a test
  reads it there), and that nothing is built;
- what the source is and which kinds of object a file holds;
- the target: what kind of app comes out, and, where the report input cannot describe it, the
  typed input the source proposes ([above](#a-target-the-report-input-cannot-describe));
- what is different in kind from the sources that exist, as a table;
- what the reader reads: the original file, or a [portable text form](#a-portable-text-form) of
  it, and which software, if any, is needed to produce that;
- the oracle: what counts as the source's own output, how a script reads it, and where that
  script can run;
- the gate mapping: one row per gate, as in [Status words](#status-words);
- the census: which public set of files, and under which terms;
- the samples: each with where it is published and its licence or terms, checked before use;
- which shared parts must change first ([above](#what-is-not-general-yet));
- the first slice, and what a contribution to it must show;
- open questions, and what is out of scope at first.

A fact about the source's formats or interfaces that has not been checked against what the tool
needs is marked "to be established". The same pull request adds the source's row to the two
Sources tables, or updates it.

### 2. A reader, an inventory with coverage, and an offline census

This stage is the reader's contract. It was written from what the Access inventory had to do
to land, the second reader after Tableau's. Each rule says what to do; the paragraph after it
says what happened when it was not done from the start.

A reader turns a file into an inventory in the source's own terms and decides nothing about the
target. It is **bounded by construction**: what a file can make it keep or do is limited by a
budget that every loop pays before it runs, not by a list of the inputs someone thought of. It
**refuses by name**: whatever it does not read is in its output, with a code, where it was, and a
count, and is never counted as read. It **never guesses**: where it cannot tell, the answer is
`undecided`, with the reason; a rule taken from the source's own software is applied only where
that software was asked. Its output has **one shape** for every source (below). Its fixtures are
**the same bytes on every platform**. And it comes with **a count of what it cannot read** on
real files: a census.

#### Whom these rules bind

These rules came from landing the second source. The first, the Tableau reader, is brought
under them as the shared bounded reading lands; until then a reviewer does not accept "the
Tableau reader does not do it either" as a reason. A new source is held to all eight rows of this
table from its first pull request. The Tableau reader today:

| Rule | The Tableau reader today | Gap |
|---|---|---|
| [Bounded by construction](#bounded-by-construction) | Measured limits on what it reads: 512 MiB for the workbook XML, 100,000 archive entries, 8 GiB of content, 50 million XML nodes, a nesting depth of 64 (`rfm_tableau::Limits`, the extractor's options) | No budget, no lint gate; the entry limit is checked after the ZIP library has read the directory; nothing guards the XML parser's reservation before its node limit, nor its namespace and attribute work |
| [Refuses by name](#refuses-by-name) | Yes: blockers and diagnostics by code, coverage accounting by path, the gates | Its output has no not-read entries in lists of this shape |
| [Never guesses](#never-guesses) | Yes: the project's core; what it cannot decide blocks with a reason | None |
| [The inventory's shape](#the-inventorys-shape) | `inspect` prints JSON in its own shape | No `--summary` with a closed set of keys |
| [Fixtures: the same bytes on every platform](#fixtures-the-same-bytes-on-every-platform) | Synthetic, built by the test kit; CI passes on Linux | None |
| [A census of what it cannot read](#a-census-of-what-it-cannot-read) | Yes: `cargo xtask census` over a public set | None |
| [How a reader is read before it lands](#how-a-reader-is-read-before-it-lands) | Applies to each change to it from now on | None |
| [CI](#ci-is-the-only-check-on-linux) | The same CI | None |

The gaps are one row of the backlog,
[the Tableau reader on the shared bounded reading](../backlog.md#the-tool-itself), whose starting
evidence is the measurement of the reader's bounds.

#### Bounded by construction

- **Put the budget in the first commit.** One `Budget` with two counters, bytes kept and steps
  of work, passed to everything that reads the file. Every item from the file that is kept is
  charged before it is stored (a fixed charge per record, plus its text); every loop over items
  from the file charges a step per item before it does the work; a lookup charges what it scans.
  The output's types hold text only through a kept-text type that can be made only by charging.
- **Make the compiler hold the rule.** The crate's `clippy.toml` disallows the standard
  containers and the shared constructors (`String`, `Vec`, maps, `Box`, `NodeId::new`, generic
  conversions) outside the few files that charge; CI runs Clippy with warnings denied. An
  exemption is one named helper or one module, with a reason, never a crate-wide allow. The crate's
  `clippy.toml` starts as a copy of [the template](clippy.toml.template) and keeps every line of it:
  Clippy reads only the nearest `clippy.toml` and has no include, so
  `every_budgeted_source_holds_the_lint_template` checks it. A test scans the sources for what the
  lint cannot see (a type declared outside the model's files, a value built by struct literal).
- **Every limit is a value with its measurement beside it.** State the largest measured file and
  the margin (Access: 80 MiB kept and 586 million steps, at least 20 and 100 times what the
  largest database measured needs). A program that calls the library can raise them.
- **Read each library you use for work that is not linear in the bytes read**, before you rely on
  it. The ZIP library decodes the whole directory before you can count its entries; the XML
  parser reserves memory per `<` and per `=` before its node limit applies, compares every pair
  of attributes of a tag, and copies namespaces into every element that declares one. Guard in
  front of each: a pass over the raw bytes that counts and refuses before the library starts, a
  plain archive layout or none, and the library's work charged before it runs.
- **You do not write these guards from nothing.** Use the shared bounded reading, `rfm-bounded`
  (`crates/bounded`): `src/budget.rs` (the budget, the kept text, the charged list and map);
  `src/xml.rs` with `src/xml/guard.rs` (the raw pass, the parser's work charged, then the parse);
  `src/archive.rs` with `src/archive/end.rs` (the end record, the directory walked and charged,
  then the library, the local headers and their consistency). The Access reader is the reference
  for using it: `crates/access/clippy.toml` (the lint gate), `open_archive` in
  `crates/access/src/lib.rs`, and in `crates/access/tests/budget.rs` the call of
  `rfm_testkit::bounded::assert_charged` that checks every written value was charged and the
  allow-list of output field types. The audit of the library versions is in
  `crates/bounded/tests/library.rs`. Your limits are your own, measured on your source's files.
  Before the first reading, a maintainer pairs with you on the budget: where it is charged, and
  what each limit was measured on.
- **A bound's test fails cheaply.** Test the limit at its value and at one over. For the shape
  that made the bound necessary, build it scaled down until a reader without the guard would need
  seconds, not hours or gigabytes; assert the refusal and its code first, a time bound after. Run
  the full-size input once by hand against the built command when the bound is added, and record
  the time and the peak memory in the pull request. A test that takes the runner down when the
  fix regresses protects nothing.

What happened: the Access reader bounded sizes and counts from the start, and the first three
independent readings each found inputs that were still super-linear (a schema nested deep enough
to exhaust the stack, a name copied into every child, a prefix copied into every path, an
embedded macro copied per event, two lookups of one part per row of another). Each was fixed by
instance, and the next reading found the next instance. The budget and its lint gate came after
the third reading; the fourth found the reader's own code bounded and only the edges of the two
libraries left. Retrofitting the budget took a round of fixes of its own, and code written
before it (the exporter) failed the gate on the next rebase. Starting with the budget costs a
day; arriving at it took four readings.

#### Refuses by name

- **Nothing read is dropped silently, and nothing unread is counted as read.** Coverage puts
  every element, attribute and property in one of four classes (interpreted, kept as written,
  ignored by a named rule with its reason, not handled), and the totals add up; whatever is not
  handled raises a diagnostic at its part and is listed by where it is. An object or a part of
  a kind the reader does not know is a diagnostic too, and a fixture holds one
  ([AGENTS.md](../../AGENTS.md), section 4).
- **An object the reader does not read stays in its list**, as `{read: false, refusedBy,
  position}` with its name when the file gives one; `counts.<kind>` counts the objects read and
  `counts.notRead` the others. A program that gates on what blocks migration reads those counts
  and the `undecided` count, and nothing else.
- **Every code is on the source's page** with its severity and meaning; codes are in the source's
  own areas (`ACC` for Access), claimed in `rfm_ir::source`.
- **Caps never hide a refusal.** Past a cap on findings, the rest are counted, not listed; the
  first finding that leaves a part or an object unread is always listed.
- **A refusal for a limit names the limit.** Every limit has a default measured on the source's
  files, stated where the limit is defined with what it was measured on. With the shared bounded
  reading, the refusal also gives the value, the file's count and how to raise the limit, and one
  option raises a limit for every reader; today no reader can raise one from the command line, and a
  refusal a user cannot act on is a blocked migration.
- **Errors and diagnostics carry no text from the file** beyond what the page says they carry,
  and never a panic: a panic's message can print the file's bytes ([AGENTS.md](../../AGENTS.md),
  sections 5 and 7).
- **Test each path that can leave an object out with the count that would show it**: an object
  that cannot be read must change a count a gate reads. Ask of every count: what could make it
  non-zero? A count that no test raises proves nothing.

What happened: the first Access inventory counted a refused object and listed its finding but
left it out of its lists, so a program walking the lists saw a smaller database. Keeping it in its
list, marked, came in the following change, and its reading found that an object without
metadata was listed zero, one or two times depending on whether its body parsed: the zero passed
a gate on `notRead`. Its confirmation found one more such path, older than the change: a data
macro whose root was not the expected one was in no list, only in coverage.

#### Never guesses

- **Every word list the reader holds says where each word was seen.** Where it has not been seen
  in a file the source's software wrote, have the software write one: one object of every kind it
  can create, every section, every awkward name. Public samples are written by the vendor's own
  templates and rarely hold the unusual.
- **Apply a measured rule only where it was measured.** A rule learned on two kinds of object is
  stated for those two; any other kind is `undecided` until asked.
- **`undecided` is an answer, with a reason.** Each cause raises one diagnostic at the object.
  A property spelled in a case the software never writes makes the object undecided, not read as
  the canonical one.

What happened: Access, asked to write one control of every kind, showed two kinds known to the
reader under the wrong word, a form's page header accepted only on reports, and a quoted property
name read as a word, which lost a whole query. The public sample showed none of it. Later, a rule
for lists measured on list boxes was found applied to charts; Access was asked about charts, and
the reader now reads a list only where it was measured.

#### The inventory's shape

- One command, `rayfin-migrate <source> inventory <path>`, with JSON on stdout and errors on stderr.
  Examples are `rayfin-migrate access inventory` and `rayfin-migrate power-bi inventory`.
  The separate `rayfin-migrate power-bi app-input` command writes assembly input for supported
  pages offline; it does not compare a result with its source.
- `counts` (objects read per kind, `notRead`, the external and undecided counts); one list per
  kind of object, sorted by name, then the unread entries by position; `coverage` with its
  totals and lists; `diagnostics` and `diagnosticCounts`.
- `--summary`: counts and codes only, from a closed set of keys, safe to paste anywhere. A test
  walks the summary of every fixture: every key is a known one and no string is a name from the
  fixture. The complete output is as sensitive as the file and the page says so.
- The shape is not a contract until a second reader needs it; a change to it is stated in the
  changelog in plain words (what an element can now be, what a count no longer equals).
- Two runs give the same bytes, whatever the order of entries in the file.

#### Fixtures: the same bytes on every platform

- **A fixture and an expected file are the same bytes on every platform.** Nothing in either
  comes from the machine that wrote it: [Fixtures and samples](#fixtures-and-samples) says how
  (synthetic data, archives built by the test kit's builder, Git told which bytes are the
  format).
- **Expected outputs are written by an independent reference**, a script written before the
  reader that shares no code with it, not by the reader itself. Compare object by object.

What happened: the Access inventory's first CI run failed on Linux. A test built a fixture archive
with the ZIP library's defaults, which record the host system in every entry, so the fixture's
digest in a snapshot differed on Linux. Every check had passed on Windows.

#### A census of what it cannot read

- **On fixtures**, coverage shows that nothing is dropped. **On real files**, the census shows
  what the reader cannot yet read: a command over a folder, each file in a process of its own
  with a time limit, offline, writing counts only: files read, objects by kind, and what blocks,
  by code, with how many files each code blocks. Its list of files and the files stay outside the
  repository; the pull request gives the counts.
- **Until a public set exists**, the public samples stand in: the pull request gives the
  coverage of each, with every unhandled class counted by where it is, and a second count by the
  reference script. Say plainly that it is not a census (the Access source has one public sample
  today and no census).
- **Each number is one a later change can move**: a slice that reads more shows the census or
  the sample's unhandled count going down, by kind.

#### How a reader is read before it lands

- **Land in slices of one finding a commit**, each with a test that fails without it. A reader of
  the range can then judge each alone, and a fix can be reverted alone.
- **Expect readings until one finds nothing new in the reader's own code.** The Access inventory
  had four readings by two agents, neither of them its writer, and two confirmations of the fixes;
  each of the second to fourth readings found faults the earlier ones had missed. The third and
  fourth were led by stated questions and record what they did not read. Fix the kind a finding
  belongs to, not the input named.
- **Give the reader of the range two questions, and a list of where to look.** What the reader
  produces on the fixtures answers neither; a test does.
  - **Which loop, depth or index does the input set?** Wherever the file decides how many times
    something runs, how deep something nests, or where a slice of its text begins and ends (a
    range that a library hands back is the file's too), there is a stated limit and a test with
    an input past it that ends in a diagnostic or an error, never in a panic or an abort.
  - **What could make this count non-zero?** A coverage count or a count of gaps that the tests
    assert to be zero is evidence only when a test shows an input for which it is not; a count
    that nothing can raise proves nothing.

### 3. An oracle

The oracle reads what the source itself shows or returns, by script, for each object the value
gate will judge: for a report, the data behind each visual; for a database application, for
example, the rows its own engine returns for a saved query. Its capture is a document in a stated
format. It fails closed: what could not be read is a recorded failure. A result computed by the
tool from its own reading of the file is not an oracle, however it is obtained.

A script that drives the source's engine writes a completion marker into its output as its last
step, and its success is judged by that output, never by the process's exit code alone: an engine
can fail while it unloads, after everything was written, and can exit cleanly having written half.

### 4. The first slice

One narrow path from a file to a gated app, on the smallest input that means anything. A pull
request for it shows:

1. **Nothing dropped**: the coverage report of the slice's input.
2. **The right values, by an independent reference**: the value gate passing against the oracle's
   capture for every object of the slice. An object that could not be judged is reported as not
   judged.
3. **A gate that can fail**: the same run with one thing deliberately changed fails the value
   gate on that object, by name.
4. **A healthy app**: the generated project type-checks, lints, builds and passes its tests.
5. **Determinism**: two runs on the same input give byte-identical output.
6. **Every other source unchanged** ([below](#how-its-pull-requests-are-judged)).
7. **Nothing private in the repository**: fixtures are synthetic; the input and the capture stay
   outside it except for the invented capture fixture described below; the scorecard is
   attached with counts and names of checks only.

It also says which gates were not run.

### 5 and 6. The remaining gates, then supported

Each gate of the mapping is built and evaluated, on the slice's input and on others, with every
failure named. When the census, the value gate and the gates all exist and their results are
published in the README's Status, the source is supported.

## Where the code goes

The source has one short name, `<source>`: lowercase letters, digits and hyphens. It is the name
of its page, its crate, its commands and the folder of its samples. So it is not the name of a
command the tool already has (`rayfin-migrate --help` lists them), nor of a folder `corpus/`
already has for something else (`captures`, `conformance`, `maps`, `workbooks`).

- **The crate**: `crates/<source>`, package `rfm-<source>`, as [AGENTS.md](../../AGENTS.md),
  section 1, says for any new crate. A source does not change another source's crates.
- **Its typed form** stays in its crate while only that crate reads it. When a second crate reads
  it, or another program reads its JSON as a contract, it moves to a module of `rfm-ir` named
  after the source, with a schema snapshot test, in a pull request of its own.
- **Its diagnostic codes** take an area of their own: 3 or 4 uppercase letters that no other area
  uses, then 4 digits. The areas in use are in what `rayfin-migrate sources` prints, under
  `diagnosticAreas`. The area is declared in the source's entry in the list of sources,
  in the commit that first uses it ([below](#the-list-of-sources)); a test fails when a code
  uses an area that no source declares, when two sources declare one, or when no code uses a
  declared one. The codes are declared in one file with the meaning of each, as in
  [crates/tableau/src/extract/codes.rs](../../crates/tableau/src/extract/codes.rs). A code is
  never reused for another meaning.
- **Its commands**, while it is in progress, are under its own name: `rayfin-migrate <source>
  <verb>`, for example `rayfin-migrate <source> inventory <file>`. They follow the command-line
  contract. The commands at the top level (`inspect`, `extract`, `migrate plan`, `run` and the
  rest) are the Tableau source's and stay as they are. The command-line crate stays thin: argument
  parsing, calling the source's crate, printing JSON. No argument of a source's command is
  called `workbook` or `workbooks`: an argument of either name, of any command, is taken for a
  Tableau workbook and checked before the command runs, which would refuse the source's own
  file. A test of the command-line crate fails on such an argument and says so.
- **An exporter**, when the source needs one ([below](#a-portable-text-form)), lives in the
  source's crate directory, `crates/<source>/export/`.
- **Its page**: `docs/sources/<source>.md`. Measured results of a source in progress go there.

### The list of sources

A source declares itself once, as one entry of the list in
[crates/ir/src/source.rs](../../crates/ir/src/source.rs) (`rfm_ir::source`). `rayfin-migrate
sources` prints the list as JSON. An entry has these keys:

| Key | What it is |
|---|---|
| `id` | The source's short name, `<source>` above |
| `name` | What its files are called, in the plural, as the two Sources tables have it |
| `status` | Proposed, planned, in progress or supported |
| `extensions` | The extensions of its files |
| `leadingBytes` | Bytes that only its files start with, when there are such. A format whose container is shared with others (a zip archive, XML, JSON) has none and is recognised by its extension |
| `diagnosticAreas` | The areas of its diagnostic codes; empty until it has code |
| `page` | Its page; the guide, until it has one of its own |

The entry's `status` and `page` change with the stages. The pull request that earns a change may
carry it; otherwise the maintainer makes it when he lands that pull request:

- the proposal: `page` becomes the source's page, `status` becomes planned, and the two Sources
  tables say the same;
- the first code: `status` becomes in progress;
- the three conditions met: `status` becomes supported.

The area does not wait for a stage. The commit that first puts a diagnostic code of a new area
into the code adds that area to its own source's entry, in that same commit (`diagnostic_areas`
in [crates/ir/src/source.rs](../../crates/ir/src/source.rs)): the test below fails on a code
whose area no source declares and on a declared area that no code uses, so the area can come
neither before the code nor after it.

`cargo test -p rfm-ir` holds the list to the rest: every page exists and states its source's
status, the two tables show every source with its status, every diagnostic area in the code is
declared by one source, and every declared area is used.

The list is also what makes a command answer for a file it does not read. A command at the top
level given a file of another source it knows refuses it before doing anything else, names the
source and its state, and points at its page; given a file that no source claims, it adds to its
own error which sources there are. A file is recognised by its first bytes, then by its
extension; no more than its first 64 bytes are read for that.

### What a diagnostic points at

A diagnostic says what it concerns in two fields, and a source fills both the same way for every
finding: the node says what the construct is, the location says where it is.

**The node** (`Diagnostic::node`) is a `NodeId`, written `kind:segment/segment`.

- The kind is the source's word for a kind of object. A source declares its kinds as constants
  in one file, as [crates/ir/src/workbook/kind.rs](../../crates/ir/src/workbook/kind.rs) does
  for a workbook. Two sources may use the same word: an id is read together with the source it
  came from, which a diagnostic carries in the area of its code.
- The segments are the names that lead to the object, outermost first, as the file's author
  wrote them: `col:Orders/Amount` is the column Amount of the data source Orders. A field is
  identified this way, by its table and its own name; a diagnostic has no other field for it.
  `NodeId` escapes what a name may hold, so a source does not build the string itself.
- The same object has the same id on every run and from every command. Where the format gives an
  object no name, the segment is something the file fixes (an identifier it stores, or the
  object's position among its siblings), never a counter that depends on the order of reading.
- An id holds names from the file, so output over a real file stays outside the repository
  ([AGENTS.md](../../AGENTS.md), section 7).

**The location** (`Diagnostic::location`) is a `SourceLocation`.

- `document` says which document, for a source of many. A source that is one document leaves it
  unset, and its JSON has no such key. A source that is a package or a folder of parts sets it on
  every location: the part's path within the source, as a `DocumentPath`. The type holds the
  path to one rule, when it is made and when it is read from JSON: relative, with `/` between
  its components, no component empty, `.` or `..`, and no `:` or `\` anywhere. So it is never
  a path on the machine that read the file, and it cannot point out of the source. Beyond the
  rule it is an opaque name that nothing parses. A reader makes the `DocumentPath` of a part
  once, as it admits the part, and refuses a part whose name fails the rule before it reports
  anything located in it. Before it applies the rule, a reader either normalises the name as
  its container writes it (the Tableau reader of a packaged workbook turns `\` into `/`, then
  refuses a name that is absolute or climbs out) or takes the name as written and refuses what
  fails; the source's page says which its reader does, and what was measured of the names its
  files hold. The error names the rule broken and never repeats the name.
- `span`, `line` and `column` refer to the document's text as the reader decodes it: UTF-8,
  without a byte-order mark, whatever the file's encoding.
- `path` is the construct's place in the document's own structure, in the format's words only:
  the names of its elements or blocks, with 1-based positions among siblings of the same name,
  as in `/workbook/worksheets/worksheet[3]`. A name the file's author gave (an object, a
  control, a field) never goes there; it is in the node.
- A finding about a part as a whole (a part of no known kind, a part that cannot be read) uses
  `SourceLocation::whole_document`: the part's `DocumentPath`, an empty span at its start and
  an empty path.

## What each step touches

Every file a change of each kind edits. A step that needed another edit would be a fault in this
page or in the code: say so in the pull request.

| Step | Files |
|---|---|
| Declare the source | [crates/ir/src/source.rs](../../crates/ir/src/source.rs): one entry. [README.md](../../README.md) and [docs/roadmap.md](../roadmap.md): one row in each Sources table, in the order of the list. From the proposal on, `docs/sources/<source>.md`, with its `**Status:` line, and its line in the index of documents, [docs/README.md](../README.md) |
| Move it to its next state | The entry's `status` (and `page`) in `crates/ir/src/source.rs`; the two rows; the page's `**Status:` line |
| Claim a diagnostic area | `crates/ir/src/source.rs`: the area in the source's entry, in the commit that first uses a code of it. Nothing else |
| Add the crate, with a command | `crates/<source>/` (`Cargo.toml`, `src/`). `Cargo.toml` at the root: the crate under `[workspace.dependencies]`. `Cargo.lock`: one build without `--locked` (`cargo check -p rfm-<source> --offline`) adds the crate to it; CI builds with `--locked` and refuses a lock that lacks it. `crates/cli/Cargo.toml`: the dependency. `crates/cli/src/main.rs`: the command under the source's name; `crates/cli/src/<source>.rs`: its arguments and the call; `crates/cli/tests/<source>.rs`: its tests. The crate's row in [AGENTS.md](../../AGENTS.md), section 1, and in the README's "Repository layout"; the command in AGENTS.md, section 2 |
| Add a synthetic fixture | The fixture, under `crates/<source>/tests/`; or, for a builder that another crate's tests need, `crates/testkit/src/<source>.rs` and its line in `crates/testkit/src/lib.rs`. [.gitattributes](../../.gitattributes), when the fixture's bytes are what the test reads ([below](#fixtures-and-samples)). A `README.md` beside the fixture, when it holds an invented connection string or path |
| List a sample | `corpus/<source>/manifest.toml`: the entry. `corpus/<source>/manifest.lock.toml`: written by `cargo xtask corpus fetch --source <source>`. Nothing else: CI fetches the samples of every source that has a manifest |

No test and no snapshot changes for any of these. A test that states what a source's entry holds
states it of a made-up source, and what the tests say of the real list is true of any list that
follows the rules; `cargo test -p rfm-ir` and `cargo test -p rayfin-migrate` show it.

The first code of a source is two of these steps at once: it adds the crate, and it moves the
source to "in progress". When that pull request lands, the maintainer adds its contributor to
[.github/CODEOWNERS](../../.github/CODEOWNERS) ([Ownership](#ownership)) and writes the entry in
[CHANGELOG.md](../../CHANGELOG.md).

## Fixtures and samples

- **Fixtures committed to the repository are synthetic**: built in code, or minimal files written
  by hand, from invented data. When a test needs a construct seen in a real file, reproduce it
  synthetically. A builder that only the source's own tests use lives with them; one that another
  crate's tests need goes into `rfm-testkit` as a module named after the source. A fixture whose
  test shows that a structured connection string or path never leaves the reader may hold an invented one
  that resolves to nothing, named as invented in the README beside it
  ([AGENTS.md](../../AGENTS.md), section 7).
  A capture record from a report made wholly from invented definitions and data may be a
  fixture: replace all live IDs with invented IDs, state that replacement in the record, and omit live paths,
  hosts, principals, query text and raw payloads.
- **A fixture built in code holds nothing from the machine.** An archive built in a test states
  every field its writer would otherwise take from the machine: build it with the test kit's
  builder, `rfm_testkit::TwbxBuilder`, which states a fixed system and a fixed time; a test that
  needs what it lacks adds it there, and `archives_are_built_only_by_the_test_kit` fails on any
  other Rust source that writes an archive ([CI](#ci-is-the-only-check-on-linux)).
  Expected text holds no path but one relative to a stated root, with `/`; no temporary
  directory; no message of the operating system. A list read from a directory is sorted before
  use. A file is named in one case everywhere.
- **A fixture's bytes are kept as written only when Git is told so.** The repository stores and
  checks out text files with LF line endings ([.gitattributes](../../.gitattributes)), so a
  committed text file that had CRLF endings comes back with LF, on every platform, while the
  copy it was committed from keeps them: a test that reads its bytes then passes where it was
  written and fails in CI. A fixture whose bytes are what the test reads (an archive, a text
  part whose line endings or encoding are part of the format) is marked there, by its path or
  its extension, as `binary` or `-text`. A file with NUL bytes, such as an archive or UTF-16
  text, is left alone by Git without that; mark it all the same, so that the rule is in one
  place.
- **A sample is referenced, never committed.** A real file belongs to its author. A source's
  samples have a manifest and a lock of their own under `corpus/<source>/`. The manifest lists
  each sample with an id, its title, its author or publisher, the page where it is published,
  the URL it is fetched from, and its licence or the terms that allow the use, with their URL
  when there is one; the lock pins the content of each as last fetched. `cargo xtask corpus
  fetch --source <source>` fetches them into `corpus/<source>/files/`, which Git ignores.
- **Two places may name a sample.** Its manifest; and the source's own page, for a sample that
  the source's vendor publishes as a template or an example, with its terms and the page it is
  fetched from. Everywhere else a sample is referred to by its id. One exception, for a sample
  that the live Power BI comparison admits: the code that admits it, its pin table and their
  tests may name its project file, its project folders and the files they pin, and hold their
  digests, on the conditions in [AGENTS.md](../../AGENTS.md), section 7. No other source has
  this exception. Nothing anywhere states any other name or a value from inside a sample: no
  object name, no formula, query or code text, no row of data, no screenshot.
- **Check the terms first.** "Public" and "free to download" are not a licence. The proposal lists
  each sample with its terms, and a sample is used only when they allow fetching it and running
  the tool on it. Where a page states no licence, the manifest says so in plain words.

The manifest, the lock and the commands are described in
[corpus/README.md](../../corpus/README.md#samples-of-another-source). A test asks for a sample
with `rfm_testkit::samples::sample("<source>", "<id>")`; when the sample has not been fetched the
test skips, visibly, as a test on a Tableau sample does, and with `RFM_REQUIRE_CORPUS=1` it fails
instead. A source with no manifest has no samples, and its tests on synthetic fixtures need none.
The Tableau samples keep their own manifest, lock and commands, unchanged.

CI fetches the Tableau samples, then those of every other source that has a manifest (`cargo
xtask corpus fetch --other-sources`), and requires every sample a test asks for. So a source's
first sample needs no change to [ci.yml](../../.github/workflows/ci.yml): its manifest and its
lock are all that is committed.

## A portable text form

Where reading the original file needs proprietary software, the recommended shape is two parts: an
*exporter*, run where that software is installed, writes the file's content as text parts in a
documented format (an *export*: a folder of files, or an archive of them); the reader, in Rust,
reads only that form. Where the source's own software can write such a form, that form is
preferred to one invented here. The reasons:

- **The checks run on any platform.** CI runs on Linux with none of the source's software. A
  reader of text files runs there; a reader that calls the source's own software does not.
- **Fixtures can be synthetic.** An export can be written by hand or built in code from invented
  data, and reviewed line by line. A binary file can only be made with the software, and cannot
  be reviewed.
- **Determinism.** With a stated order for every list and no timestamps, the same content gives
  the same bytes, and the reader is a pure function of them.

The Power BI plan has this shape already: it reads a report saved as a folder of files, not the
binary file ([power-bi.md](power-bi.md#what-it-reads)).

The exporter:

- lives in the source's crate directory, under `crates/<source>/export/`;
- is a plain script with no build step, so that anyone with the source's software can read it
  and run it;
- writes only inside the output folder it is given, and changes nothing in the file it reads;
- comes with a synthetic export, committed, which CI reads.

An export is an output of the tool, so section 3 of [AGENTS.md](../../AGENTS.md) binds it:

- two runs over the same input give the same bytes. Where the source's software writes something
  differently each time, the exporter leaves it out and lists what it left out;
- it carries nothing about the machine or the person that made it: no path, user name, host name
  or device setting.

The form then belongs to the source's contract:

- the format is described on the source's page; the reader checks its version, where it has
  one, and refuses a form it does not know;
- the exporter is the first place an object can be dropped, so it lists every object the source
  reports, including those it cannot write out, and the inventory counts them;
- a test reads the committed synthetic export, in each version of the format the reader accepts.

## What CI proves and what a machine proves

CI ([ci.yml](../../.github/workflows/ci.yml)) runs on Linux: formatting, Clippy, the CLI check
without test features, and the tests of the whole workspace with the Tableau samples fetched.
For a source, **CI proves everything that reads its portable export, on synthetic fixtures**:
the reader, the inventory and its coverage, and whatever is generated from them.

**What needs the source's own engine is proved on a machine that has it**: an exporter run on a
real file, and the oracle. The result is recorded in the pull request's evidence as counts, with
the command that produced it and the engine's version, so that the same command can be run again
before the change lands. The Tableau source does the same: its captures and its runs on Microsoft
Fabric are not part of CI.

### CI is the only check on Linux

Most contributors run the checks on one platform, so a first push can fail there for a reason
their machine cannot show. When it does, read the failing test's output before changing
anything. In a snapshot diff, look first for a digest, a size or a path that differs while the
structure around it is the same; then line endings, an order, the case of a file name. Fix the
cause in the fixture or its builder so that the bytes are the same everywhere; never accept the
snapshot as Linux writes it, which moves the failure to every other platform. Where Linux is at
hand (a machine, WSL, a container), run the source's tests there before the first push.

The platform rule for [fixtures](#fixtures-the-same-bytes-on-every-platform) is held by one
function: a test builds an archive with the test kit's builder (`rfm_testkit::TwbxBuilder`,
`crates/testkit/src/fixture.rs`), which states the host system and the time of every entry. The test
`records_the_same_system_on_every_platform` in the same file reads the host-system byte from the
built archive's central directory, so a change to the builder that lets the machine back in fails on
every platform, not only on Linux. Links, streamed entries with a data descriptor, and a chosen
time and compression are options of the builder; a link is recorded as Unix on every platform,
as the ZIP library records links. A new test uses the builder, and adds to it what it lacks.

## Ownership

When a source's first pull request lands, its contributor is added to
[.github/CODEOWNERS](../../.github/CODEOWNERS) for its crate and its page:

```
/crates/<source>/           @<handle>
/docs/sources/<source>.md   @<handle>
```

A later change to either path, by anyone, asks for their review. It does not change who lands a
change: the maintainer does, and nobody else writes to `main`. How a pull request is opened, from
a fork or from a branch under `contrib/`, is in
[CONTRIBUTING.md](../../CONTRIBUTING.md#what-happens-to-a-pull-request).

The merge step compares the tree it puts on `main` with the tree the checks ran on, and refuses if
they differ; the output of every publishing step is read whole, not by its last lines.

## How its pull requests are judged

By the same rule as every other: evidence of what the source does, never what seems right
([CONTRIBUTING.md](../../CONTRIBUTING.md)). The evidence check reads the description of a pull
request that changes code under `crates/` and fails unless the lines `Frees:` and `Loses:` of its
"Evidence" section are filled in. For a pull request that adds to a source in progress:

- **`Frees:`** is what the source accounts for or proves after the change that it did not before,
  by count, on its fixtures, its samples or its census, as before → after. For the first pull
  request the count before is 0.
- **`Loses:`** is what was right before and is wrong or refused after: in this source, and in
  every other. For every other source the answer must be "nothing", with how it was shown.

A figure that needs the source's own engine names the engine's version and the command that
produced it ([above](#what-ci-proves-and-what-a-machine-proves)). A pull request that adds a
reader might say (the figures are invented):

```
- Frees: 0 → 12 synthetic exports read, in CI. 0 → 214 objects of the sample accounted for
  (9 kinds: 187 consumed, 21 ignored under 4 rules, 6 unhandled under 2 codes), exported with
  the source's engine, version `<n>`, by `<the command>`.
- Loses: nothing. A new crate and a new command; no file of another crate changes except the
  command-line crate's command list and the source's entry in the list of sources.
  `cargo test --workspace` passes with no snapshot changed.
```

**A source never changes another source's output.** The proof is that the existing tests and
snapshots stay as they are: the pull request changes no snapshot file and no test of another
crate, and the tests of the whole workspace pass. Say which you ran. A change that has to touch a
shared part is not part of the source's pull request ([above](#what-is-not-general-yet)).

**The changelog.** The evidence check demands an entry in [CHANGELOG.md](../../CHANGELOG.md) only
for the paths it lists, and a new source's crate is not among them. Add one all the same when
someone who runs the source's commands would see a result change, under a heading of the source's
own within the merge's entry. A source in progress never adds to the figures of another source.

## Working on one crate

The checks before a pull request are the whole workspace's
([CONTRIBUTING.md](../../CONTRIBUTING.md#run-the-checks-locally)), and CI runs them all. While
working on one crate this loop is enough, and needs neither Node nor the Tableau samples:

```powershell
cargo fmt --all --check
cargo clippy -p rfm-<source> --all-targets --locked -- -D warnings
cargo test -p rfm-<source> --locked
```

Run the workspace's tests once before opening the pull request: they are the evidence that no
other source changed.
