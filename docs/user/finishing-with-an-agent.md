# Finishing an app with an agent

A run names what it knows it left undone: failed gate checks, placeholders, worksheets without a
query. `rayfin-migrate repair` turns that into small, bounded pieces of work for a coding agent of
your choosing. The tool calls no model and sends nothing anywhere: it writes the inputs and checks
the result.

## For the person handing the work over

```powershell
rfm repair list <run dir>                                   # every item, as JSON
rfm repair brief <run dir> --item <id> --redact `
    --workbook <workbook.twbx> --capture <capture.json> > brief.md   # one item's brief
```

`<run dir>` is a run's `--out` directory, or an app assembled with `assemble`. Give the agent three
things: this page from "For the agent" on, `brief.md`, and the app's directory. For a run, that is
`fleet/apps/<slug>` inside `<run dir>`, the copy `repair check` compares with the app it generates
afresh: edits made to another copy (a fleet repository the app was published to, say) are not
seen. For an app assembled with `assemble` it is `apps/<slug>` of its `--out` directory (which
may be given as `<run dir>` too). The run or `assemble` has installed the app's dependencies
already; the agent installs nothing. Give the agent a shell in which the first `node` on `PATH`
is one the generated apps support (or `RFM_NODE` names one), as for `rayfin-migrate run`. One
brief is one cause, often on several zones or worksheets: the agent fixes the cause once.

When the run read an oracle capture, pass it with `--capture`, and Tableau's rendered view with
`--evidence` when it is not beside the capture, so the brief's check command names both files.
A brief written without them holds a placeholder in its check command, and says at the top that
the item cannot be checked as handed over.

The repair commands read only a run that finished. A run marks its directory (`run.unfinished`)
until its scorecard is written, so a run cut off part way (a crash, a power loss) or still going
leaves the mark, beside the previous run's scorecard and reports it may have half rewritten. On
such a directory, or one whose scorecard or a report the scorecard names cannot be read, `repair
list`, `brief` and `check` print "this run did not finish …" or "… cannot be read …", list
nothing and exit 1: run `rayfin-migrate run` again. A batch starts such a workbook's run again
rather than reusing it. An app assembled with `assemble` carries no such mark.

`repair check` judges a run's item only with the program that made the run, because the run's
reports are what the check compares with, and another build's gates may judge otherwise. A run
records its program's SHA-256 in its directory (`state/evaluator.key`). Write the brief with that
program: the brief's check command then names the program by its path, so the agent runs the same
one. With another build (another commit, a debug build instead of a release build, or the same
program built again), the brief says at the top that the item cannot be checked as handed over,
and `repair check` reads "not finished" and exits 5. So does a run made before runs recorded the
key. Run `rayfin-migrate run` again with the program you will check with, then write the brief.

`--workbook` (the file the run read) gives a query item's brief the worksheet's definition: its
shelves, calculated fields with their formulas, filters, parameters and sort. `--capture` is the
oracle capture the run read, and `--evidence` Tableau's rendered view when it is not beside the
capture (`<capture>.evidence.json`); each is checked by its SHA-256 against the run's, and the
brief's check command names them, so the agent runs it as written.

`repair list` gives each item a stable id (the same after the app is generated again), whether it
can be fixed in the app (`fixable`) and whether it has a brief (`brief`). Items without one carry
a `reason`: a construct the blocker page gives no edit by hand for, errors the page logged, a state
a query module does not serve, a gate left unevaluated for want of something only a person can
supply (for example scenarios in the capture), a check measured whose tolerance is not approved
yet (`calibrating`: it neither passes nor fails), or an item that `follows` another and closes with
it. Hand those to no agent.

The filter-control domain gate (do a control's values match Tableau's?) gives one item per control.
A control whose values differ is fixable when the blocker page gives an edit by hand for its query
([`filterControl`](blockers.md#filterControl)); its brief names the control's query files. A
control the capture holds too little to judge is an item of class `recapture`: its `reason` says
which capture to take again (with the control's domains, or with a scenario that opens the
control's dashboard), and then to run `rayfin-migrate run` again. It is never a repair of the app:
hand it to no agent. A control the gate could not judge for another reason is listed as left
unevaluated.

`--redact` replaces the workbook's values (members in Tableau's rows, words in the gates'
readings) by placeholders, and keeps numbers, colours, dates and the app's own names. Use it
whenever the agent's model runs off the machine; the brief still holds the app's dashboard,
worksheet and field names, which the app's source holds too.

## For the agent

You are given one brief and one generated app. The brief says what differs from Tableau, which
files to look at, the emitted tests that pin them, where the component library draws that kind of
difference, what the blocker page says, and the one command that checks this item. A path in the
brief is relative to the app's directory, the one you were given, unless the brief says it is in
the tool's repository or the fleet; the pictures and the check's directory are given in full.

If the brief says at the top that the item cannot be checked as handed over, or its check command
still holds a placeholder in angle brackets (`<…>`), make no edit: stop and say so in your result.
Do not look for the missing file yourself.

### What finished means

The check command at the top of the brief (`<program> repair check <dir> --item <id> …`) exits 0:
this item passes, and nothing that passed before fails. Run it exactly as the brief writes it,
with the program it names. Nothing else counts as finished: a build that
passes, a chart that looks right, or a query that runs.

The check generates the app afresh beside it and compares the two, so your edits are the files
that differ. An edit to a file under "Do not edit" fails the check at once: undo it and check
again. It then runs G6 on the app as it is, G2 when the run compared formats, and G4a, G4b and G4c
in fixture mode on the pages your edited files reach (a file every page shares reaches them all).
It prints JSON (also written to `repair/<item>/check.json` under `<dir>`): each subject's outcome
and the tallies per chart shape, the checks that pass now, and any regression. Exit 1 means the
item still fails or something that passed fails now; the subjects say which. Exit 5 means "not
finished": the check could not judge the item, and prints why on its first line (`not finished:
<reason>`). That is neither a pass nor a failed repair. A nonzero exit with a line starting
`error:` and no JSON is not a verdict either: the check could not start (for example an
unsupported Node, or a file it was given that is not the run's). Do not work round it: stop and
quote the line in your result. A check takes a few minutes: it builds and renders the app.

For a worksheet's query (an item rechecked by G1), the check runs your query once on the semantic
model in Fabric and compares its rows with Tableau's. Your query must return a column for each
field of the module, named as the module names it; Tableau's columns that no field carries (those
the worksheet reads only to sort, filter or rank) are left out of the comparison, and the rows
Tableau keeps by them are still compared. Where no model can be reached it reads "not finished:
needs a model" and exits 5. Say so in your result, with the query you wrote.

For a filter control's values (an item rechecked by the domain gate), the check does not run the
control's query: only `rayfin-migrate run` judges it again, so the check reads "not finished" and
exits 5. Say so in your result, with the query you changed, and leave the run to a person.

### What you may edit

Everything of the app the brief does not list under "Do not edit". The app's source is its
frontend package, `packages/frontend/`: its dashboards (`packages/frontend/src/dashboards/`),
sheets (`packages/frontend/src/sheets/`), queries (`packages/frontend/src/queries/<name>.dax` and
`<name>.ts`), styles and tests (`packages/frontend/src/__tests__/`). When your fix changes what a
chart shows on purpose, update the expectation of the test that pins it in the same change; never
delete a test to make it pass.

Never edit:

- the fixtures (`packages/frontend/fixtures/`): they are Tableau's rows, which the gates compare
  with;
- `migration/`, the catalog, `.npmrc`, any `package.json` or lockfile, `node_modules/`, or the
  dependencies;
- the component library (`packages/kit/` of the fleet, outside the app's directory, and the
  `@rayfin-migrate/kit` package the app imports); when it cannot draw what Tableau draws, stop and
  report a library gap (below) instead of working round it in the app;
- `accepted-deviations.yaml`: only a person writes it; never create, edit or propose an entry;
- the gates' reports and the scorecard.

Never write a workspace, item or tenant id, or a token, into a file.

### How to work

1. Read the brief whole. Its subjects are listed by chart shape: a fix for a bar chart may not be
   the fix for a line chart of the same item.
2. Read the files it names, then the library entry for the difference ("Where the component
   library draws it"); read the library's source only when that entry says "no note yet".
3. Make the smallest change that closes the cause on every subject.
4. Run the app's own checks in the app's directory (`npm run typecheck`, `npm run lint`,
   `npm test`), then `repair check`. One build or test run at a time. A missing dependency is not
   yours to install: stop and say which.
5. Repeat 3 and 4 until the check exits 0, or until you stop for a reason below.

[After migration](after-migration.md) explains the shape of a generated app and the common
changes; [reading-results.md](reading-results.md) explains each gate and check.

### When to stop without finishing

Stop, make no further edits, and say why in your result, when:

- **the library cannot draw it**: report a library gap with the component, the exported prop or
  option you would need, and what Tableau draws, in words that hold nothing from the workbook;
- **the fix needs a file under "Do not edit"**, or a decision only the report's owner can take (an
  intent, a business rule, a missing input);
- **the check cannot run** (no model for a query, a capture without what the gate needs, or a
  brief that says the item cannot be checked as handed over), or it reads "not finished" (exit 5)
  for a gate only `rayfin-migrate run` judges, or "this run did not finish" (exit 1) because the
  run it reads was cut off.

Never claim a pass that `repair check` did not print.

### Rules

- Work only inside the app's directory, other than what `rayfin-migrate` does itself and the one
  file you write at the end, `RESULT.md`.
- No package installs, downloads or web searches. Do not deploy, change anything in Fabric or
  Azure, or sign in or change the Azure CLI's account.
- Nothing from the workbook leaves the machine by your doing: no names, values, formulas or
  screenshots in an issue, a message or a log you share.

### At the end

Write `RESULT.md` beside `brief.md`, under 40 lines: the item's id; what you changed, per subject
where it differs; the last `repair check` output (its exit code and the gates it ran); any library
gap or reason you stopped; the decisions you took.
