# The plan, and what is needed from you

This page covers what the project intends to do next and what a user of the tool can provide to
steer it. It is a plan, not a commitment: rayfin-migrate is a personal project of its author, and
nothing here is a support promise or a date.

## Start with the census

The offline stages work today and nothing leaves your machine. Run the census over your folder of
workbooks first: one command reads them where they are, with no network, and a second writes the
report ([getting-started.md](getting-started.md#3-the-census-over-a-folder)):

```powershell
cargo xtask census run --from <folder of .twb/.twbx> --dir <output dir> --cli <path to rayfin-migrate.exe>
cargo xtask census report --dir <output dir>
```

Its report says which causes hold your workbooks back and how many workbooks each one holds back.
That order is the order in which coverage is worth raising for you.

## What happens next

1. **You run the census on your portfolio and share the report**: the "Held back, by cause" and
   "Blocking constructs" tables, counts and cause names, never workbook content
   ([reporting.md](reporting.md)).
2. **You provide a Tableau Server or Tableau Cloud site** with a few representative workbooks and
   a token, so that signed-in capture can be built and tested against it. It is estimated, not
   promised, at days rather than weeks of engineering once a site and a token exist.
3. **You say how your data should arrive** (published data sources, live connections, data
   already in OneLake) and whether user filters must migrate. How long this part takes depends on
   the answer.
4. **Coverage is raised in the order your census gives.** Every change is gated against Tableau on
   public workbooks, and the file of right and wrong worksheets (`truth.json`) is published with
   the tool.
5. **A pilot wave of your workbooks.** The tool converts what it can; your agents or people finish
   the named remainder in the generated code; both sides measure tokens and time per workbook.

## The path to "wholly migrated"

For every workbook, the census records each cause that keeps it from being wholly migrated. A
workbook in the census is held back by several causes at once, so the share of wholly migrated
workbooks stays low while the share of planned worksheets climbs, and rises slowly at first. At the
merge of 2026-12-19 the census reads 27 of 300 workbooks wholly migrated.

The census tool can order the causes by how many workbooks solving each would free
(`cargo xtask census closure`, after `census report`). That order has not been computed on the
census of this merge: the command stops on a fault in how it counts Measure Names controls. Any
such order is **an upper bound, not a forecast, and no dates follow from it**:

- It counts planning and a complete app, not passing every gate.
- A worksheet that plans for the first time then meets the gates for the first time; so far
  about 4% have been wrong on first contact.
- It is measured on the public sample, not on your portfolio.

The tail is long: of the 83 causes the census report of this merge lists, 11 each hold back
exactly one workbook, and 12 more hold back two or three. At this merge, as at the merge of
2026-12-15, 25 workbooks have a data source the tool cannot stage (`unstagedSource`), and 7 use a
forecast. Of the 25, 22 hold an extract in the older `.tde` format, which the workbook's owner can
upgrade by refreshing the extract in a current version of Tableau; no work on the converter alone
converts the forecasts.

What this supports: a deterministic tool can plausibly carry most of a portfolio, and a long tail
of rare causes remains. The design is therefore the tool for the bulk, plus a
bounded agent step for the tail, working on generated code with a named list. That agent step is
designed, not built ([limits.md](limits.md)).

**The census on your own portfolio gives you the same analysis.** Its "Held back, by cause"
and "Held back by one cause alone" sections are the input for this analysis on your workbooks
([reading-results.md](reading-results.md#the-census-report)).
