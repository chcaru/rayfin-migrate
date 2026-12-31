# Contributing

For people and for coding agents who want to improve the tool. The full rules for changing the
code are in [AGENTS.md](AGENTS.md); this page says how a contribution is judged and how it lands.

## Where to start

- Build the tool and run it on a workbook: the [README](README.md)'s quick start.
- Pick an item from the [backlog](docs/backlog.md). It is ranked by what each item frees; its
  "Good first contributions" are small and provable without a Microsoft Fabric workspace.
- To add a source (another kind of file the tool reads and migrates), read
  [Adding a source](docs/sources/README.md) first. A source starts with a proposal, not with code.
- Before a large change, open an issue (the "A proposal" form; for a source, the "A new source"
  form) so that nobody else starts the same.

## The rule: evidence of what the source does

**A conversion rule is accepted on evidence of what the source does, never on what seems right.**
The *source* is the product whose files the tool reads. Today that is Tableau, the first source;
what is particular to it is [below](#for-the-tableau-source). Evidence is one of: the source's own
output for a case with that shape, read by a script and compared with what the rule computes; a
measurement over many public files of the source (its census); or a file made for the purpose and
published. A statement taken only from the source's documentation is marked as not verified
against the source where it is recorded, so that the gap stays visible.

A pull request that changes what the tool emits shows:

1. **what it frees**, by count, on the source's census or samples;
2. **what it loses**: that nothing that was right before is wrong or refused after, in that
   source and in every other;
3. **a test that fails without the change**, on a synthetic fixture;
4. for a change that makes the tool refuse something it used to produce: the count of what it
   refuses, measured on the census before it is proposed.

A pull request for a source in progress shows the same in that source's terms.
[Adding a source](docs/sources/README.md#how-its-pull-requests-are-judged) says what the first two
mean before a source has a census, and how it is shown that no other source's output changed.

### For the Tableau source

Evidence of what Tableau does is: Tableau's own data for a worksheet with that shape, captured
from a public workbook (`rayfin-migrate oracle capture`) and compared with what the rule computes;
a measurement over many public workbooks (the census); or a workbook made for the purpose and
published. A statement taken only from Tableau's documentation is marked "Not verified against
Tableau." `crates/plan/README.md` ("Proving a rule against Tableau") shows how. What a change
frees is counted in worksheets planned and checks passing, on the census or the samples, and the
test that fails without it is on a synthetic workbook.

Two kinds of change show more:

5. for a change that alters the query text of any worksheet: the table from
   `cargo xtask census changed --base <census before> --new <census after> --captures <dir>`,
   which lists every worksheet whose query text (its own query, and the fused and saved-request
   queries it takes part in) changed or that newly plans, and which captures of Tableau's view
   hold the worksheet, apart from the workbook's other captures (a capture belongs to the
   workbook whose census entry has the `repo` its view URL names, whatever its file is called).
   Each such worksheet is judged against a capture before the change lands, or the change waits.
   A worksheet that the build with the change cannot judge is listed as not judged, with the
   reason and both builds' results, and does not make the change wait, in four cases only, in
   runs of both builds on Fabric made the same way. Both builds refuse to plan it, with the
   same blocker and the same message. Or both refuse it with different blockers or messages:
   each build's refusal is stated. Or both plan it, and every check that compares the rows its
   queries return, or what the app draws from them, with the capture is not evaluable or gives
   it no verdict, on both builds, for the same reasons. Or the build without the change refuses
   it and the build with the change plans it with every such check not evaluable or giving no
   verdict: it is not counted under `Frees:`. In all four its changed text is unproven, and the
   description says so. Any other worksheet that the build with the change cannot judge makes
   the change wait. In particular, one that the build without the change planned and judged
   right, and that the build with the change refuses, is a loss that item 2 does not allow.
   Attach the table to the pull request as a comment, with each workbook and worksheet numbered
   rather than named wherever the table names them, the two capture columns left out (their
   paths can name a workbook and show your machine), and each worksheet's judgement beside it;
   if the table lists no worksheet, attach it empty with its count of zero. Never commit the
   table, and keep the key from numbers to names out of the repository and the pull request.
   The command only reports and always exits 0.
   With `--capture-index <file>` (`{"captures": [{"capture", "viewUrl"}]}`, a
   relative path resolved from the index's directory or its nearest ancestor holding the file)
   it takes each listed capture's view from the index instead of opening the file; under
   `--captures` it never opens a run directory (one holding `scorecard.json`), `node_modules`,
   or a file the tool names as no capture (`*.evidence.json`, `*.stamp.json`, `plan.json`, ...).
   Where a worksheet's fused or request texts changed, the table says how, as statements (each
   definition, and each `EVALUATE` with the variables it reads) compared regardless of order or
   of the request they are in: **gained statements** (every statement of the base is still
   there byte for byte); **a shared statement gained a grain** (the worksheet's other texts are
   unchanged, and each base statement that differs has a counterpart with all its grains and
   more, in which only slot numbers, renumbered consistently, blank filler columns and the
   result's columns and order keys for the gained grains differ); or **changed** (anything
   else, including a statement removed). The class says what to look at first; it does not
   exempt a worksheet from being judged.
6. for a change to how marks are drawn (the component library's drawing code under
   `packages/kit/src/`, the probe that reads what the page drew, or the assembler's sheet output):
   the sample workbooks run without Fabric before and after it, with
   `rayfin-migrate fleet run corpus/fixture-eight.toml --fixture-only --out <after> --base <before>`, where
   `<before>` is the same command's output on the build without the change. It builds and renders
   each app from its capture alone and compares the gates that use Tableau's own rows as fixtures
   (G6, G2, the modules gate, G4a, G4b, G4c and G3): per workbook, each gate whose outcome changed
   and each failed check gained (`+`) or lost (`-`). It compares charts with a query and charts from
   captured rows alone alike; the lines printed before it count the two apart
   ([reading a result](docs/user/reading-results.md)). Quote its summary line in the pull request;
   a gate that got worse makes it exit 1 and is explained or fixed before the change lands. It
   judges no data and nothing live, so a sample never passes on it; it is the check that runs
   first, not instead of a batch on Fabric. It reads the samples' captures and rendered views from
   `RFM_CAPTURE_DIR` and `RFM_EVIDENCE_DIR` and refuses any that is not the one
   `corpus/captures.lock.toml` pins, so that every comparison of the samples is made on the same
   files; a comparison made with `--capture-override` is not the project's and is not quoted
   as one ([corpus/README.md](corpus/README.md), "The captures").
   It plans on synthetic names without statistics unless given `--statistics <dir>`, an earlier
   batch on Fabric whose runs left their staged copies: then each workbook is planned on its
   copy's names and statistics, so the same worksheets are planned as on Fabric, and a copy this
   build would not plan on is refused with the reason. Give both runs the same basis; the
   comparison names a workbook planned on another basis in each. The recipe, with read access
   to the workspace of the samples' staged copies and no Spark job:
   1. `cargo xtask corpus stats --read-only --out <stats>` reads each copy's staging result and
      statistics into `<stats>/<id>/staged-copy.json` (or give `--statistics` an earlier
      batch's `--out` instead);
   2. on the build without the change, then on the build with it:
      `rayfin-migrate fleet run <manifest> --fixture-only --statistics <stats> --out <before>`,
      then the same with `--out <after> --base <before>`;
   3. read `<after>/fixture-comparison.md`: per workbook, the gates that moved and the failed
      checks gained and lost.

The pull request template's checklist has a line for items 5 and 6 because the evidence check
does not ask for the table or the fixture comparison.

## Working with AI agents

This project is built largely by AI coding agents, directed by its maintainer; the commits say so
in their `Co-authored-by` trailer. Before a change lands, an agent that did not write it reads it
for the maintainer, and what it finds is fixed or answered first. A change can land without a
person reading it: the Authorship section of each of the maintainer's pull requests says what a
person checked, and says "nothing" when nobody did. Contributions made with agents are welcome and
encouraged. [AGENTS.md](AGENTS.md) is written to be given to an agent as its rules. The bar is the
same for everyone, and it is evidence, not authorship. In your pull request's Authorship section,
say whether and how an agent was used and what a person checked, and keep the `Co-authored-by`
trailer where your tool writes one.

## What happens to a pull request

- **Checks.** Every pull request runs `.github/workflows/ci.yml`: Rust formatting, Clippy with
  warnings as errors, the CLI check without test features, and the Rust tests with the 8 sample
  workbooks fetched; then, for the TypeScript packages and the example apps, `npm ci`, typecheck,
  lint, tests and build.
- **Evidence check.** `.github/workflows/pr-evidence.yml` reads the description and the list of
  changed files (it never runs the pull request's code). A pull request that changes only Markdown
  files or files under `docs/` passes. Otherwise it fails with one of these messages:
  - `The description has no "## Evidence" section. Keep the section from the pull request template.`
  - `The "## Evidence" section is empty. Say what the change frees and loses, and how that was shown.`
  - `Code under crates/ or packages/ changed: fill in the line "Frees:" in the Evidence section.`
  - `Code under crates/ or packages/ changed: fill in the line "Loses:" in the Evidence section.`
  - `This changes crates/plan, crates/assemble, crates/visual, crates/validate or packages/kit: add an entry to CHANGELOG.md.`

  What the two lines mean for a source in progress, with an example, is in
  [Adding a source](docs/sources/README.md#how-its-pull-requests-are-judged).

  Write links in the pull request description as full URLs (the check does not test this): a
  relative link resolves under the pull request's address, not to the file.
- **What CI cannot run.** CI proves what reads a source's files or its portable export, on
  synthetic fixtures and the fetched samples. What needs a service or the source's own software
  (a capture, a run on Microsoft Fabric, an exporter, an oracle) is run on a machine that has it
  and recorded in the Evidence section: the command, the counts, and the version of the source's
  engine where one was used.
- **Results.** A pull request that changes results without the evidence above is closed with a
  pointer to this section, however well it reads.
- **Before it lands**, both workflows above pass on the commit that lands. A change to code is
  also run on a census of 300 public workbooks before and after, alone or with the pull requests
  that land with it. The one exception is a change confined to another source: its crate
  (`crates/powerbi` or `crates/access`) except the crate's `Cargo.toml`, its source guide, the
  changelog, and its own CLI files. Under `crates/cli`, those are `src/power_bi.rs`,
  `src/power_bi/` and `tests/power_bi.rs` for Power BI, or `src/access.rs`, `tests/access.rs` and
  `tests/snapshots/access__*.snap` for Access. No stage of the Tableau conversion reads those
  files, so the pull request description says where its changed files are and that no census was
  run. The `Cargo.toml` is outside the exception because these crates build into the same program
  as the Tableau conversion, where a dependency's feature turned on by one crate is on for all. A
  change that can move a Tableau result is also run on the 8 samples end to end and, where it
  touches them, on public workbooks against Tableau.
- **Landing.** A pull request comes from a fork. A collaborator with write access works instead
  on a branch under `contrib/` in the repository (`contrib/<topic>`) and opens the pull request
  from it; `main` and every other branch are the maintainer's. In both cases the change is read
  first ([Working with AI agents](#working-with-ai-agents)), the maintainer lands the pull
  request's own commit, and nobody else writes to `main`. When a result can change for someone
  who reruns a workbook or another source's file, add the pull request's own entry at the top
  of the list in [CHANGELOG.md](CHANGELOG.md), under a dated heading (`## YYYY-MM-DD: title`).
  Leave earlier entries as published; the one exception is a known limit that the change
  closes: remove that limit and say so in the new entry.
  A correction of an earlier entry goes in the new entry too, naming the entry it corrects.
- **Credit.** Each merge's results are recorded in `CHANGELOG.md`, and a contributor's work is
  credited there by GitHub handle; the backlog item it closes is marked done with a link to the
  pull request.
- A pull request with no evidence, with failing checks left unanswered, or with changes outside the
  item it names is closed without a long review. Nothing stops you from opening it again with
  those fixed.

## Run the checks locally

Rust (the toolchain in `rust-toolchain.toml`) and Node 22.22.2 or later, or 24.15.0 or later:

```powershell
cargo fmt --all --check
rustfmt --check --edition 2024 crates/cli/src/power_bi/report.rs crates/cli/src/power_bi/tests.rs
rustfmt --check --edition 2024 crates/cli/src/power_bi/report/tests/bracket.rs
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo xtask corpus fetch
$env:RFM_REQUIRE_CORPUS = "1"
cargo test --workspace --locked
$env:SKELETON_MODEL_WORKSPACE_ID = $env:SKELETON_MODEL_ID = "00000000-0000-0000-0000-000000000000"
$env:GOLDEN_ORDERS_MODEL_WORKSPACE_ID = $env:GOLDEN_ORDERS_MODEL_ID = "00000000-0000-0000-0000-000000000000"
npm ci
npm run typecheck
npm run lint
npm test
npm run build
```

The two `rustfmt` commands check files that `cargo fmt` cannot reach.

Without the corpus, `cargo test` still passes, but every test that needs a corpus workbook
skips, and each skip prints a `SKIPPED corpus test` line naming the workbook and
`cargo xtask corpus fetch`. Fetch the corpus and set `RFM_REQUIRE_CORPUS=1`, as above and as CI
does, so that a missing workbook fails instead.
`RFM_PYTHON` selects Python with sqlite3 for derive tests (`python` on Windows, `python3` elsewhere).

The tests that compare with Tableau's own numbers also need the samples' oracle captures, which
are not in the repository. Without them those tests skip the same way, each line naming the
pinned SHA-256. With captures of your own, taken fresh, they fail: a capture is judged by the
SHA-256 `corpus/captures.lock.toml` pins, and yours is another. Set `RFM_CAPTURE_OVERRIDE=1` to
see how the tool reads them, knowing that the result is not the project's; a change to a pinned
capture is a commit of its lock line with the reason ([corpus/README.md](corpus/README.md)).

The fingerprint vocabulary, the component library's surface and the test rules are in
[AGENTS.md](AGENTS.md) (sections 2 and 6).

While working on one crate, a shorter loop is enough between changes:

```powershell
cargo fmt --all --check
rustfmt --check --edition 2024 crates/cli/src/power_bi/report.rs crates/cli/src/power_bi/tests.rs
rustfmt --check --edition 2024 crates/cli/src/power_bi/report/tests/bracket.rs
cargo clippy -p <package> --all-targets --locked -- -D warnings
cargo test -p <package> --locked
```

Run the whole set once before opening the pull request: CI runs it all, and the tests of the whole
workspace are how a change shows that it left everything else as it was.

## Never commit

Files of a source that are not yours to publish (workbooks, reports, databases), or anything
taken from one: data, object names, formulas, query or code text, screenshots (refer to a sample
by its id); secrets, tokens or connection strings; workspace, model or tenant ids.
One exception, for a sample that the live Power BI comparison admits: the code that admits it,
its pin table and their tests may name its project file, its project folders and the files they
pin, and hold their digests. Everything else above stays out, also a path that shows the name of
a table. The conditions and the full list: [AGENTS.md](AGENTS.md), section 7.

A synthetic fixture whose test is about redaction may hold an invented connection string or path
that resolves to nothing, when the README beside the fixture names it and says it is invented.
The same section has the conditions.

## Licence

The project is MIT-licensed ([LICENSE](LICENSE)). By contributing you agree that your contribution
is licensed under the same terms (inbound equals outbound).

## Where to ask

Open an issue with one of the forms. A security problem: [SECURITY.md](SECURITY.md), not an issue.
