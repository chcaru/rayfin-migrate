# Tableau workbooks as a source

**Status: supported.** Tableau workbooks are the first source and the only one that works. The
measured state, with definitions, date and commit, is in the README's
[Status](../../README.md#status); what the tool does not do yet is in
[user/limits.md](../user/limits.md).

This page is an index. It says where each part of the source lives, in the order of the stages in
[Adding a source](README.md), so that the first source can be read as the worked example. The
design itself is in [architecture.md](../architecture.md), and how the result is checked is in
[validation.md](../validation.md).

## What it reads, and its target

- **The file**: a workbook (`.twb`, XML) or a packaged workbook (`.twbx`, a zip archive holding
  one `.twb` with its extracts and images). The format is detected from the content, not from the
  file's name.
- **The data**: the Hyper extracts packaged in the workbook. Published data sources and live
  connections are not read ([user/limits.md](../user/limits.md)).
- **The target**: a read-only app over a Direct Lake semantic model that the tool builds from the
  workbook's extracts, with one query per worksheet.

## Where each part lives

| Part | Where | Command |
|---|---|---|
| The reader: the file layer (detection, limits, the content digest) and the extraction into the source IR | [crates/tableau](../../crates/tableau); the source IR is `rfm_ir::workbook` | `rayfin-migrate inspect`, `extract` |
| Inventory and coverage: every element and attribute of the workbook's XML consumed, ignored with a reason, or unhandled with a diagnostic | [crates/tableau/src/extract/coverage.rs](../../crates/tableau/src/extract/coverage.rs), `rfm_ir::coverage::Coverage` | `rayfin-migrate extract --coverage` |
| The rest of the front end: the calculation language, the resolver, the data plan, the visual and layout plans, the assembly input | [crates/calc](../../crates/calc), [crates/resolve](../../crates/resolve), [crates/plan](../../crates/plan), [crates/visual](../../crates/visual), [crates/layout](../../crates/layout), [crates/assemble](../../crates/assemble) | `resolve`, `migrate plan`, `visual`, `layout`, `assemble` |
| The census: a folder of workbooks you supply (300 public workbooks in the README's figures), every stage that needs no service, each in a process of its own | [xtask/src/census.rs](../../xtask/src/census.rs) | `cargo xtask census run --from <folder>`, `cargo xtask census report` |
| The oracle: a headless browser reads what a published view shows (values, formatted strings, what was drawn, the layout) and, in a second capture, what its page renders | [crates/validate/src/oracle.rs](../../crates/validate/src/oracle.rs); the capture format is `rfm_ir::oracle` | `rayfin-migrate oracle capture`, `oracle evidence` |
| The value gate, G1, and gates G0 and G2 to G6 | [crates/validate/src/gates](../../crates/validate/src/gates); defined in [validation.md](../validation.md#gates) | `migrate data`, `assemble`, `run` |
| The first slice: one small workbook through every stage | [spikes/walking-skeleton.md](../spikes/walking-skeleton.md) | |
| Synthetic fixtures | `rfm_testkit::TwbxBuilder` and `workbook_xml` ([crates/testkit](../../crates/testkit)); the conformance workbooks in [corpus/conformance](../../corpus/conformance); the golden workbook in [crates/assemble/tests/golden](../../crates/assemble/tests/golden) | `cargo xtask conformance write` |
| Samples: 8 public workbooks, named in a manifest, pinned by a lock, fetched and never committed | [corpus/README.md](../../corpus/README.md) | `cargo xtask corpus fetch` |

Its diagnostic codes are reported under these areas: `TWB` (the reader), `CALC`, `RES`, `PLN`,
`VIS`, `LAY`, `ASM` and `ORC`.

Its commands are the ones at the top level of `rayfin-migrate`: it was the first source, so they
carry no source name ([user/getting-started.md](../user/getting-started.md)).

## What is particular to it

- The calculation language is translated, under Tableau's order of operations
  ([architecture.md](../architecture.md#6-calculations-and-queries)).
- The oracle works signed-out on Tableau Public only; capture from Tableau Server or Tableau Cloud
  with a sign-in is not built.
- What a contribution to it must show, beyond what every source shows, is in
  [CONTRIBUTING.md](../../CONTRIBUTING.md); the guide to adding support for a construct is
  [crates/plan/README.md](../../crates/plan/README.md).
