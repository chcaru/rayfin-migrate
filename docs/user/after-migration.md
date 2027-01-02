# After migration: the generated app

What the tool gives you, how to change it, and what happens to your changes when the tool runs
again. The apps live in a **fleet repository**, a git repository the tool creates and lands every
app in. The fleet carries its own `AGENTS.md` for whoever maintains the apps
(source: [crates/run/fleet/AGENTS.md](../../crates/run/fleet/AGENTS.md)); this page is the short
version.

## Look at an example first

[examples/generated-app](../../examples/generated-app/) is an app generated from the synthetic
golden workbook. It is generated output, kept in the repository so that you can read one without
running anything; a test checks that regenerating it changes nothing. Run its tests from the
repository root (after `npm ci` and `npm run build`; see
[getting-started.md](getting-started.md)):

```powershell
npm test -w @golden-orders/frontend
```

Expected, after one to two minutes on a busy machine (the canvas warnings are harmless; on a heavily
loaded machine Vitest can fail to start a worker with `Timeout waiting for worker to respond`,
which is not a test failure: run it again; nor is a test that says `2 of 20 sheets had not drawn
after 60 s`: each test waits for its page to finish drawing, up to that ceiling, and a machine
too busy to draw it in time says so by name; run it again alone):

```
 Test Files  6 passed (6)
      Tests  18 passed (18)
```

## The shape of an app

An app is a Rayfin project (a React front end, plus a Rayfin backend that serves it and connects to
the semantic model). In a fleet it is `apps/<slug>/`; in `examples/generated-app` it is the root.

| Path | What it holds |
|---|---|
| `packages/frontend/src/dashboards/` | One component per Tableau dashboard: a fixed-size page of absolutely placed zones (`Dashboard`, `Zone`). |
| `packages/frontend/src/sheets/` | One component per worksheet: it reads one query with `useQuery` and draws it with the kit's `Chart`, `Layer`, `Axis`, reference lines and bands. |
| `packages/frontend/src/queries/` | One query module per worksheet: `<name>.dax`, the DAX run as it is on the semantic model, and `<name>.ts`, which maps each field to a result column by name. A query that reads a parameter or filter is a module with one DAX text per state (see `sales-by-breakdown.ts`). For a worksheet the tool did not convert, `<name>.remainder.md` says what finishing it needs (see "Finish a worksheet the tool did not convert"). |
| `packages/frontend/src/state/` | The workbook's parameters (`defineParameters`), filters and clock: the inputs a viewer can change. |
| `packages/frontend/fixtures/` | The rows Tableau showed, per query. Tests and fixture mode read them. |
| `packages/frontend/src/__tests__/` | Tests that render each dashboard against the fixtures and check zones, charts and marks. |
| `packages/frontend/src/components/Unsupported.tsx` | The placeholder drawn where something was not migrated; it names what is missing, and scrolls where a worksheet's reasons do not fit. |
| `migration/` | Written by the tool: the source map from Tableau objects to files, and in a fleet the scorecard. |
| `rayfin/rayfin.yml` | The Rayfin project: sign-in, static hosting, the semantic-model connector. Ids come from the environment (`rayfin/.env.example`), never from the code. |

The component library is `@rayfin-migrate/kit` ([packages/kit](../../packages/kit/)): charts
described like Tableau worksheets and drawn with Vega-Lite, dashboards and zones, text, KPI and
image zones, legends, controls (`ParameterControl`, `FilterControl`), `defineQuery` and `useQuery`,
and Tableau-like number and date formats. A fleet holds one built copy of it under `packages/kit`;
do not edit that copy. Registry mode, in which a fleet depends on a published version of the
library instead (`fleet library --to registry`), is not available from this repository: the
library is not published for others to install. To use it, publish the library under your own
scope from a fork (`.github/workflows/kit-publish.yml` names the package after the repository's
owner), then follow "Registry mode" in the fleet's `AGENTS.md`.

## Work on an app

In a fleet, from the fleet's root, with the Node version of `.node-version`:

```powershell
npm ci
npm run ci:apps          # install every app from its own lockfile
npm run typecheck
npm run lint
npm test
npm run build
```

For one app: `cd apps/<slug>`, `npm ci`, then `npm run dev:fixture -w @<slug>/frontend` to see it
in a browser with the fixtures, without signing in or reaching Fabric.

## Make common changes

- **Add a chart on an existing query.** Add a component in `src/sheets/` that calls `useQuery` on
  the existing module and passes `state.rows` to a `Chart` (copy a sibling sheet's shape), give
  the chart a unique `id`, and place it in a dashboard with a new `Zone`. Add a test beside the
  dashboard's test.
- **Change a measure.** The measure is defined in the query's DAX (`DEFINE MEASURE ...` in
  `<name>.dax`, and in each variant of a module's `.ts`). Change it there, keep every field's
  `column` naming a column of the new result, and update `fixtures/<name>.json` to the rows the
  new query returns. A fixture that no longer matches its query hides a broken app.
- **Add a filter control.** Define the filter in `src/state/` with `defineFilters`, make the
  query a module that reads it (`inputs` plus a `query` function that adds the filter's predicate
  with `dax.members` or `dax.range`; see `sales-by-breakdown.ts` for a module and
  `packages/kit/src/state/filters.test.ts` for a module that reads a filter), and place a
  `FilterControl` in a dashboard zone. Every query that reads the filter re-runs when it changes.
- **Give a one-way click its way back.** A click is one-way when it sets a parameter or filter that
  nothing else in the app sets back. Look for one where the scorecard lists `zoneVisibility` or
  `actions`. Until you draw a way back, the app's own Reset button is it ([limits.md](limits.md),
  item 13). To draw one for a parameter, place a `ParameterControl` for it in a dashboard zone. A
  button that calls `set` with the input's own `default` serves a filter, and a parameter too
  unless it opens on a field's value. Reset still shows while the click's mark stays selected. To
  hide Reset, add `[data-rfm-reset] { display: none !important; }` to
  `packages/frontend/src/global.css`.
- **Fill a placeholder.** Each `Unsupported` zone and each omission in the scorecard names what
  is missing; [blockers.md](blockers.md) says what each name means and where to do it by hand.

## Finish a worksheet the tool did not convert

A worksheet whose query the tool could not plan gets a query module with no text, which sends
nothing (the sheet says it is not migrated yet), and beside it
`src/queries/<name>.remainder.md`: everything the query needs, taken from the workbook as written.

- **Whether the data is there**, on its third line: "Data: complete" when the semantic model holds
  every column the worksheet reads, or "Data: incomplete" with each missing column and why (for
  example a data source that is not staged). An incomplete worksheet cannot be finished against
  the generated model alone.
- **Why** the tool did not convert it: each blocker by name ([blockers.md](blockers.md)).
- **Data**: each column of data the worksheet reads (through its shelves, filters, actions and the
  calculations they depend on), with the semantic-model column that holds it, as
  `'Table'[Column]`, and its type.
- **Calculations**: each calculation, group, bin and set it reads, with its formula or saved
  definition and the fields it reads. None is a model column unless one is named: compute it in
  the query. A definition the tool does not read (a condition set, for example) is said to be
  missing; take it from the workbook.
- **Parameters** with their saved values, **relationships** between the tables it reads (the key
  columns, and whether the model holds the relationship; one it does not hold has to be written
  in the query), **filters** with what they keep and which model tables already apply
  them, and the **shelves** with each field's aggregation as Tableau writes it.
- **Result**: the file the query goes in (`<name>.dax`) and the columns the sheet reads, by name.

So that the query can be written against the deployed model, the model holds every column of data
a blocked worksheet reads, even when no converted worksheet reads it: such columns are hidden, in
the display folder `Finishing`, and a staged table no converted worksheet reads gets a hidden
table of its own. The scorecard's **Notes** column says for each blocked worksheet whether its
data is complete in the model. On Direct Lake a column is loaded only when a query reads it
([Direct Lake overview](https://learn.microsoft.com/fabric/fundamentals/direct-lake-overview)), so
the hidden columns cost storage in the lakehouse, not memory. `--finishing-columns none` leaves
them out; `all` adds every staged column of every table.

Write the query in `<name>.dax`, pass it to `defineQuery` in `<name>.ts` as `text` and map its
columns there as a sibling query does, replace the placeholder sheet, and record the rows Tableau shows in `fixtures/<name>.json`. A run then
checks it against Tableau like a generated one.

After any change run `npm run typecheck`, `npm run lint` and `npm test`. If the change alters what
a chart shows on purpose, update the test's expectation in the same commit.

## What not to edit

Written by the tool on every migration: `packages/kit/` in the fleet, `catalog/*.yaml` (except
`state` past `validated`, which people set), `apps/<slug>/migration/`, `apps/<slug>/.npmrc`, the
`generated/<slug>` branches and every `package-lock.json` by hand (run `npm install` instead).
Never commit `rayfin/.env`, deployment state, or any workspace, item or tenant id or token.

`apps/<slug>/accepted-deviations.yaml` is written by a person only. **A coding agent never
creates, edits or proposes an entry**; see [reading-results.md](reading-results.md).

## The catalog

`catalog/<slug>.yaml`, one per app, records where the app came from, how it fared at the gates, its
state and the baseline the next migration merges from (`generation.baseline`). The tool sets the
state up to `validated` (an app merged with hand edits lands as `generated`, because the gates
checked the tool's output, not the merge); people set `accepted`, `published`, `owned` and
`retired`, and the tool keeps them. Its schema is the fleet's `catalog/schema.json`.

## When the tool runs again

Your edits are merged, not overwritten. The tool commits its untouched output to
`generated/<slug>`, then merges three ways on a new branch `migrate/<slug>`: the base is its
previous output (`generation.baseline` on `main`), one side is the app on `main` with your edits,
the other is the new output.

- Lines nobody changed take the new output; your edits to lines the tool did not change are kept;
  files you added are kept.
- Where you and the tool changed the same lines, the file is left with conflict markers, listed
  in `apps/<slug>/migration/conflicts.json` and in the pull request, and
  `node scripts/conflicts.mjs --shared <slug>` fails until they are resolved. Nothing is guessed.
- When hand edits were kept, the tool reruns the build checks (G6) and the fixture gates on the
  merged app and shows both results side by side. If you changed a chart on purpose, the
  comparison with Tableau fails for it: a person may accept that as a deviation.
- `rayfin-migrate fleet upgrade <fleet>` brings the fleet's shared files, catalog and library
  copy to the current tool's, on a branch, the same way.

The full rules are in the fleet's `AGENTS.md`, section "When the workbook is migrated again".

## Deploy

`rayfin-migrate run ... --deploy` deploys the app with the Rayfin CLI and checks the deployed
connector. By hand, from `apps/<slug>/`, with the model's ids set as `rayfin/.env.example` names
them: `npx rayfin up --workspace-id <id> --item-name <name>`. The Rayfin CLI adds the deployment's
redirect address to `rayfin/rayfin.yml` and writes deployment state beside it: restore
`rayfin.yml` and do not commit the state.
