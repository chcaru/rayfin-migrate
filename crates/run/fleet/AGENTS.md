# AGENTS.md: maintaining the migrated apps

This repository holds Fabric Apps (Rayfin apps) migrated from Tableau workbooks by
rayfin-migrate. This file is for the people and
coding agents who maintain them. Read it before changing anything.

## Layout

```
package.json          npm workspace of the shared packages (packages/*) and the fleet's scripts
package-lock.json     the shared lockfile (no registry URLs in it; versions are pinned exactly)
.node-version         the Node major version CI uses
scripts/each.mjs      installs the apps, or runs typecheck, lint, test or build in them (named, or all)
scripts/affected.mjs  the apps a change touches (CI checks only those, or every app when shared files change)
scripts/conflicts.mjs fails while a migration's or an upgrade's conflicts are unresolved
.rayfin-migrate/       written by the tool: template.json, the fleet template these shared files came from
packages/kit/         @rayfin-migrate/kit: the component library, a built copy (see below)
apps/<slug>/          one app per migrated workbook
  package.json        the app's own workspace root: each app is an npm project of its own
  package-lock.json   the app's own lockfile, written by npm (a landing never touches another app's)
  .npmrc              written by the tool: installs the library copy into the app (install-links)
  rayfin/rayfin.yml   the Rayfin project: auth, static hosting, the semantic-model connector
  rayfin/.env.example the variables rayfin.yml reads (the model's workspace and item id)
  packages/frontend/  the React app
    src/dashboards/   one component per Tableau dashboard: absolutely placed zones
    src/sheets/       one component per worksheet: reads one query, draws it with the kit
    src/queries/      one query module per worksheet: <name>.dax (the DAX) and <name>.ts (its fields)
    fixtures/         the rows Tableau showed, per query: the tests and fixture mode read them
    src/__tests__/    tests that render each dashboard against the fixtures
  migration/          written by the tool: source map, scorecard (JSON and a page to read)
  accepted-deviations.yaml  written by a person only: gate failures a named person accepted (see below)
catalog/<slug>.yaml   written by the tool: where the app came from, how it fared at the gates, and
                      the baseline a new migration merges from (see "When the workbook is migrated again")
patterns/decisions/   decisions on repeated implementations across apps (`rayfin-migrate fleet decide`)
```

## Commands

Run from the repository root, with the Node version of `.node-version`:

```sh
npm ci                # the shared workspace: the fleet's scripts and the kit
npm run ci:apps       # every app, each from its own lockfile (or: npm run ci:apps -- <slug>...)
npm run typecheck     # the fleet's scripts, then every app (installing an app not installed yet)
npm run lint
npm test
npm run build
npm run build -- <slug> [<slug>...]   # the same, for the apps named only
node scripts/conflicts.mjs --shared <slug>   # fails while the shared files or the app hold conflicts
```

`scripts/each.mjs` gives every app the placeholder model ids of its `rayfin/.env.example`, so that
nothing here needs Fabric access. To work on one app, work in its directory: `cd apps/<slug>`,
`npm ci`, then `npm run build -w @<slug>/frontend`, or `npm run dev:fixture -w @<slug>/frontend` to
see it with the fixtures in a browser, without sign-in. An app installs the library from
`packages/kit` as a copy (its `.npmrc` says `install-links=true`): after the library changes,
`npm ci` in the app again.

## The component library

`packages/kit` is `@rayfin-migrate/kit`, built from the rayfin-migrate repository at the commit
recorded in `packages/kit/SOURCE.json`. It is a copy of the package as `npm pack` would publish it:
the build (`dist/`, with source maps), the TypeScript it was built from (`src/`, without tests, so
that a debugger and "go to definition" land on readable code) and `package.json`. Neither is to be
edited: **do not edit it**. Fix kit defects in rayfin-migrate.

Until the kit is published to a registry, one copy serves every app, so changing it changes every
app. The tool therefore does not change it silently: when an app was built against a different kit
and the fleet holds other apps, landing that app is refused unless the operator passes
`--update-library`. The kit update is then a commit of its own on the pull request branch, before
the app's; the pull request lists the other apps it affects and says that they were **not
re-gated** against it, and the fleet's checks (and CI) cover every app. Review it as a change to
every app. A fleet upgrade (below) updates the kit the same way: in a commit of its own, first,
listing every app.

### Registry mode

A fleet can instead depend on the published package: `.rayfin-migrate/library.json` names it and
its registry, `.npmrc` maps the package's scope to that registry, and there is no `packages/kit`.
Each app pins its own version, `"@rayfin-migrate/kit": "npm:<package>@<version>"`, so the code
still imports `@rayfin-migrate/kit` and an app changes library only when it is migrated again (its
gates rerun with the new version). The pin is the tool's line: a landing sets it, and refuses to
take an app back to an older version than the one it pins on `main`. Reading the package needs a
token that can read it: a person's `~/.npmrc`
(`//npm.pkg.github.com/:_authToken=<token with read:packages>` for GitHub Packages), and in CI the
workflow's own token, which the package must grant this repository (its "Manage Actions access"
setting). `rayfin-migrate fleet library <checkout> --to registry|copy` converts the fleet, on a
branch for a pull request; converting back restores the copy.

What the apps use from it:

- `Chart` with `Layer`, `Axis`, `Header`, `ReferenceLine` and `ReferenceBand`: a chart described
  like a Tableau worksheet (shelves of fields, a mark type per layer, channels for color, size,
  shape, label, detail and tooltip), compiled to Vega-Lite and drawn with Vega.
- `Dashboard` and `Zone`: a fixed-size page of absolutely placed zones.
- `TextBlock`, `KpiCard`, `ImageZone` and the legends: text, single-number and image zones.
- `defineQuery` and `useQuery`: a query module's DAX and fields, and the hook that runs it through
  the app's executor (the connector in the app, the fixtures in tests).
- `formats`: number and date formats that read like Tableau's.

## How to change a chart

Edit the sheet's component in `src/sheets/`. Each one reads its query with `useQuery` and passes
the rows to `Chart`; shelves take the query's fields (`field.continuous`, `field.discrete`), and
each `Layer` sets the mark and the channels. Keep the `id` of the chart: the tests and the
migration's render checks find charts by it. Then run `npm run typecheck`, `npm run lint` and
`npm test`; if the change alters what the chart shows on purpose, update the test's expectation in
the same commit and say why in the pull request.

## How to change a query

A query module is two files in `src/queries/`:

- `<name>.dax`: the DAX query, run as it is on the semantic model. Its result columns are named.
- `<name>.ts`: `defineQuery` with the module's fields; each field's `column` names the result
  column that carries it, in brackets (`'[SUM(Sales)]'`), with its type and format.

When you change the DAX, keep every field's `column` naming a column of the new result, and
update `fixtures/<name>.json` to the rows the new query returns (its `columns` are the result
column names). The fixture is what the tests and fixture mode read: a fixture that no longer
matches the query hides a broken app. A field mapped to the wrong column is the defect the
migration's live-data check exists to catch; review such changes against the model.

Fields are matched to result columns by name only through these mappings; never by position.

## What not to edit

- `packages/kit/`: a built copy; change the kit in rayfin-migrate.
- `catalog/*.yaml` and `apps/<slug>/migration/`: written by the tool on every migration. The one
  exception is the catalog's `state` past `validated` (`accepted`, `published`, `owned`, `retired`),
  which people set and the tool keeps. Do not change `generation.baseline`: it is how a
  new migration finds your edits.
- `.rayfin-migrate/template.json`: the template the shared files came from; the next upgrade merges
  from it. Change the shared files themselves instead: an upgrade keeps your changes.
- The `generated/<slug>` and `generated/_fleet` branches: written only by the tool. They hold its untouched output; do not
  delete them, and fetch them in any clone a migration runs from.
- A `package-lock.json` by hand, the root's or an app's: run `npm install` where it is instead
  (at the root, or in `apps/<slug>`). Each app's lockfile is its own, so that landing one app never
  conflicts with landing another.
- `apps/<slug>/.npmrc` and the app's `@rayfin-migrate/kit` dependency: the tool writes them on
  every migration.
- `rayfin/.env`, `.deployments.json`, `*.local` and `rayfin.config.json`: deployment state,
  specific to a workspace; they are gitignored and must never be committed. So must no workspace,
  item or tenant id, token, or the URL of a deployment: the apps read their ids from the
  environment at deploy time.
- `AGENTS.md` and `.agents/` inside an app: the Rayfin CLI writes them into any project it
  touches; the fleet keeps this one copy at its root.
- `apps/<slug>/accepted-deviations.yaml`, **if you are a coding agent**: never create, edit or
  propose an entry. Only a person accepts a failure, under their own name (see below).

## Accepted deviations

An app passes when every gate passes, or when each remaining failure has been accepted by a named
person, with a reason, as a recorded deviation. The record is `apps/<slug>/accepted-deviations.yaml`:

```yaml
version: 1
accepted:
  - gate: g5                # g1, g4a, g4b, g5, g6, liveData or connector (never g0)
    mode: live              # g4a and g4b only: fixture or live
    subject: Dashboard 1    # the dashboard, worksheet, zone, query or step, as the scorecard names it
    check: idleLoad         # the check that failed, as the scorecard names it
    reason: Why this failure is acceptable, and what would remove it
    acceptedBy: The name of the person who accepts it
```

Copy `gate`, `mode`, `subject` and `check` from the scorecard's list of failed checks
(`migration/scorecard.json`, `failedChecks`, or the page). The rules:

- An entry accepts exactly one failed check. It never accepts a gate as a whole, nor a check that
  did not fail. An entry that matches no failed check is listed as **stale** and accepts nothing:
  remove it. An entry with a key missing or empty (the name included) is **invalid** and accepts
  nothing.
- A failed step, a G0 failure, a placeholder, an unplanned worksheet, a fleet check or a gate that
  fails without a check to name can never be accepted.
- An accepted check is shown as **failed, accepted**, with the reason and the name, never as a pass.
  The run's result is then `passed with accepted deviations` (catalog verdict
  `passWithAcceptedDeviations`, exit code 3), not `passed`.

The tool reads the file from `main` only, never from a working tree or a branch, so an entry counts
once its pull request has been reviewed and merged. The tool never writes it: a new migration
keeps `main`'s copy untouched, whatever its output holds.

## When the workbook is migrated again

The apps are yours to edit: change charts, queries, tests and components directly. The tool is
also run again on the same workbooks as it improves. A new migration **merges** its output with
your edits; it does not overwrite them. What it does:

1. It records its untouched output for the app as a commit on `generated/<slug>`, a branch only it
   writes, and the git tree id of that output in the catalog entry as `generation.baseline`.
2. It cuts `migrate/<slug>` from the current `main` and merges `apps/<slug>/` three ways: the base
   is the baseline recorded in `catalog/<slug>.yaml` on `main` (the tool's previous output), one
   side is the app as it stands on `main` (with your edits), the other is the new output.
   - Lines nobody changed since the last migration take the new output.
   - Your edits to lines the tool did not change are kept. So are files you added.
   - A file the tool no longer generates is deleted, unless you edited it.
   - Where you and the tool changed the same lines, or you edited a file the tool deletes, or
     you deleted a file the tool changed, or you added a file the tool now also generates with
     different content: a **conflict**. The file is left with conflict markers
     (`<<<<<<< rayfin-migrate/main`, `||||||| rayfin-migrate/baseline`,
     `>>>>>>> rayfin-migrate/generated`), it is listed in `apps/<slug>/migration/conflicts.json`
     and in the pull request, and `scripts/conflicts.mjs` (run by the fleet's checks and by CI)
     fails until it is resolved. Nothing is guessed.
   - `apps/<slug>/migration/` is the tool's and always takes the new output.
3. The pull request says how the app was merged, whether hand edits were kept, and lists every
   conflict by file. Its catalog entry records the new baseline.

To resolve conflicts on the pull request branch: edit each listed file to what it should be
(keeping your change, the tool's, or both), remove the markers, delete
`migration/conflicts.json`, run the checks and push. A merged app with hand edits or conflicts
lands with `state: generated`, not `validated`: the tool's gates checked its own output, not the
merge. So when hand edits were kept, the tool runs G6 (build, lint, test, format) and the fixture
gates (G4b and G4a against Tableau's capture) again on the merged app, and the pull request and
scorecard show both results side by side, with the files changed by hand. A gate whose outcome
differs was changed by hand: if you changed a chart on purpose, G4a fails against Tableau and that
is a deviation to accept, not a defect; anything else is to repair on the branch. G6 failing on
the merged app fails the run and cannot be accepted: it is the fleet's own check of the app as it
lands, which must build. A G4 difference on the merged app never fails the run; the
merged-app table marks a G4 failure that `accepted-deviations.yaml` covers as **fail, accepted**
too, the same entry, so the two tables never disagree about an accepted check.

`accepted-deviations.yaml` is never part of the merge: the tool refuses to generate it, a new
migration and a fleet upgrade keep `main`'s copy exactly, and it never counts as a hand edit.

It does not matter how the pull request is merged (squash, merge commit or rebase) or whether its
branch is deleted afterwards: the baseline is read from the catalog on `main`. Commits you add to
`migrate/<slug>` before it merges are hand edits like any other; while unmerged commits that are
not the tool's sit on that branch, the tool refuses to land the app again rather than discard
them.

The tool refuses, with a message saying why, when: the app's directory was deleted on `main` but
its catalog entry remains (delete the entry too to migrate it afresh, or mark it `retired` to stop
migrating it); the entry says `retired`; or the baseline tree is not in the clone (fetch
`generated/<slug>`: `git fetch origin generated/<slug>:generated/<slug>`). An app
landed before baselines were recorded (catalog `version: 1`) is merged two ways, from an empty
base, so every line where `main` and the new output differ is a conflict, unless the operator
names the commit whose `apps/<slug>/` was the tool's untouched output (`--baseline <commit>`).

Prefer fixing the cause in rayfin-migrate when an edit would help every app.

## When the fleet's template is upgraded

The shared files (the root `package.json` and lockfile, `.github/workflows/`, `scripts/`, the root
configuration and dotfiles, this file, the READMEs, `catalog/schema.json` and `packages/kit`) come from the tool's fleet
template. `rayfin-migrate fleet upgrade <checkout>` brings them to what the current tool would
create, on a branch `upgrade/fleet` cut from `main`, for a pull request:

1. It merges the shared files three ways: the base is the template they came from (recorded in
   `.rayfin-migrate/template.json`; for a fleet created before the record, the shared files of
   the fleet's first commit), one side is `main`, the other the new template. Your changes to
   lines the template did not change are kept, and so are files you added; `package.json` is
   merged key by key. Where you and the template changed the same lines, the file keeps conflict
   markers, it is listed in `.rayfin-migrate/conflicts.json` and the pull request, and the
   checks fail until it is resolved (then delete that file).
2. It upgrades every catalog entry to the current version. What an older tool did not record is
   listed in the entry's `upgraded.missing` (an entry of `version: 1` has no baseline: its next
   migration merges two ways unless the operator names one with `--baseline`).
3. It updates `packages/kit` in a commit of its own, before the rest, when the template's kit
   differs; the pull request lists every app, and the fleet's checks and CI cover them all. The
   migration gates are not re-run on them: migrate an app again to re-gate it.

It records the new template on `generated/_fleet`, a branch only the tool writes (fetch it in
any clone an upgrade runs from), and its tree in `.rayfin-migrate/template.json`. Running it again
with nothing new changes nothing. Merge the upgrade before migrating apps onto the new template.

## Deploying an app

From `apps/<slug>/`, with the model's ids set (`<PREFIX>_MODEL_WORKSPACE_ID` and
`<PREFIX>_MODEL_ID`, see `rayfin/.env.example`): `npx rayfin up --workspace-id <id> --item-name
<name>`. The Rayfin CLI rewrites `rayfin/rayfin.yml` (it adds the deployment's redirect URI) and
writes deployment state next to it: restore `rayfin.yml` and do not commit the state.
