# Repair and learning

What happens to the items the transpiler cannot finish on its own, and how recurring fixes stop recurring. Design decisions D1, D10 and D15 are in [architecture.md](architecture.md#2-design-decisions); the gates are in [validation.md](validation.md#gates).

Terms:

- A **residual** is an item the deterministic pipeline flagged instead of finishing: an unsupported construct or a failing gate.
- A **gate** is a pass/fail check with a numeric diff, run against the **oracle** (Tableau driven by script).
- The **IR** (intermediate representation) is the typed form of the workbook the transpiler works from.
- The **generated baseline** is the commit holding the transpiler's latest output for an app; fixes are commits on top of it.

## What still needs an agent or a person

- Constructs with no rule yet (a new function, an unusual chart, an extension).
- A gate failure the transpiler cannot explain.
- Style polish beyond the rules, if the user wants it.
- Source ambiguity that needs the report owner's intent. This goes to a person.

## The bounded repair agent

**Inputs.** One failing item: its IR slice, the generated file or files involved (a query, a sheet component), the numeric diff (at most 20 rows) and the rule notes for that construct. It never gets the whole workbook or the reference docs.

**Output.** Because the app is ordinary code, the agent's output is an ordinary change: an edit to a `.dax` file, a prop, or an entry in `migration/overrides`. Images are off by default; if enabled, at most one cropped zone pair for a style item. Each attempt is checked by re-running only the affected gates.

**What the tool writes today.** `rayfin-migrate repair list <dir>` reads a run's output directory (or an app assembled with `assemble`) and prints, as JSON, every residual item: a failed check of a gate, a placeholder, a worksheet without a query, an unserved state of a query module, a gate left unevaluated. Findings that share a workbook, gate, check, kind of difference and wording (with colours, quoted text and numbers replaced) are one item, in fixture and live mode alike, so that one kind of difference on twelve zones is fixed once. Each item has an id derived from that key (the same after the app is generated again), its subjects listed by chart shape, the files and emitted tests the app's source map names for them, the gates that re-check it, and whether it can be fixed in the app, from what [the blocker page](user/blockers.md) says can be done about the constructs behind it. Items with errors the page logged, unserved states and unevaluated gates are listed with their reason only. A zone whose query fails only because its worksheet has no query yet `follows` that worksheet's item and closes with it. On eight sample workbooks run against Fabric, 749 failed checks, worksheets without a query, unserved states and unevaluated gates make 126 items; 101 of them can be fixed in the app, of which 93 have a brief and 7 follow a worksheet's item. `rayfin-migrate repair brief <dir> --item <id> [--redact]` writes one item's brief in Markdown: what Tableau shows against what the app shows (at most 20 rows), the files and the emitted tests that pin them, where the component library draws that kind of difference (`crates/run/src/repair/notes.toml`; a kind without an entry reads "no note yet"), the blocker page's row, what must not be edited, and the command that re-checks the item. With `--redact` the workbook's values are replaced by placeholders. `rayfin-migrate repair check <dir> --item <id>` judges the item again after an agent's edits, only with the program that made the run (by its SHA-256, which the run records; the brief's check command names that program by its path): it generates the app afresh to tell the edits apart, refuses an edit the brief forbids, runs G6, G2 and the fixture gates on the pages the edited files reach and, for a query item, the module's DAX on the model for G1, and reports each subject, the tallies per chart shape, what passes now and any regression (exit 0, 1, or 5 when it could not judge). [Finishing with an agent](user/finishing-with-an-agent.md) is the page an agent is given with a brief. The tool calls no model.
**Budgets.**

| Budget (defaults, tunable) | Value |
|---|---|
| Attempts per item | 3 |
| Tokens per attempt | 30K in, 4K out |
| Tokens per workbook | 300K, then the rest goes to the human queue |

### Data sent to a model

By default: schema, formulas and aggregated diffs. Row-level data never leaves. A redaction mode replaces member values with placeholders. Where data is regulated (HIPAA, for example), this policy needs the data owner's sign-off.

## Fixes are commits (D10)

Each fix is a commit on top of the generated baseline, with its author and gate evidence in the message. When the transpiler or the library improves, the app is regenerated and merged. A fix the new output already contains merges away to nothing; a fix that still applies stays; a conflict goes to review.

## Learn: two kinds of promotion

Both are proven on the corpus before they are accepted: a test that failed before and passes after, and a clean regression run.

- A recurring semantic fix becomes a transpiler rule.
- A recurring shape becomes a shared component or query helper, found by the pattern index and promoted through the package tiers ([Reuse](architecture.md#11-reuse)).

Agent help here is a development cost per rule or component, not a cost per report.

## Cost after

Capture, compile and gates use zero tokens and a few minutes of machine time. Tokens are spent only on residual items, under a cap.
