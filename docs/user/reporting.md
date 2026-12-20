# Reporting a finding

A finding is useful when someone else can reproduce it without seeing your workbook. Report it
as an issue on the repository's GitHub page, or wherever the repository's owner has asked you to.

## The confidentiality rule

**Never paste workbook content into an issue, a chat or a pull request.** That means no workbook
file, no dashboard, worksheet or field name, no calculation text, no value, no title, no author
and no screenshot of a workbook or its app.

These are fine to share: counts, blocker and omission names (`measureNames`,
`function:REGEXP_EXTRACT`), diagnostic codes (`PLN0207`), gate and check names (`g4c`,
`guideColours`), exit codes, timings, and the tool's commit.

If a finding cannot be shown without content, reproduce it in a small workbook you build from
invented data, and share that.

## What to include

1. **The tool's commit**: `git rev-parse --short HEAD` in your clone, and the output of
   `rayfin-migrate --version`.
2. **The command** you ran, with paths replaced by placeholders, and its exit code.
3. **What you expected and what happened**: for a failure, the last lines of stderr, with names
   replaced by placeholders.
4. **For a run**, from `scorecard.json`:
   - the `result`;
   - each relevant entry of `failedChecks`, with `gate`, `mode` and `check` kept, and `subject`
     and `message` rewritten without names (for example `<dashboard>/<zone>`);
   - the worksheet's class (passing, failing, not evaluated) and its blockers or omissions by
     name.
5. **For a gate**, the gate's report named in the scorecard's `gates[].report` (for example
   `reports/g4c.fixture.json`): describe the comparison that failed (kind, expected, actual)
   without names or values from the workbook.
6. **For the census**, the counts and cause names of the "Held back, by cause" and "Blocking
   constructs" tables. Leave out the workbook ids, because they come from your file names.

## Kinds of finding

- **The tool is wrong**: a worksheet is ready and G1 fails, or a gate passes something that is
  visibly different. These matter most; say which gate and which check.
- **The tool refuses something you think it could migrate**: name the blocker or omission and how
  many worksheets and workbooks it affects in your census.
- **A step fails or a command's help is wrong**: the command, the exit code, the stderr.
- **A name in [blockers.md](blockers.md) is marked "ask"**: give the name and its counts.
