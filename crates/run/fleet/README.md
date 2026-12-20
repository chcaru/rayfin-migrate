# Migrated Fabric Apps

Fabric Apps (Rayfin apps) migrated from Tableau workbooks by rayfin-migrate: one app per workbook
under `apps/<slug>/`, each with a catalog entry under `catalog/<slug>.yaml` and the migration's
scorecard under `apps/<slug>/migration/`.

## Working here

With Node at the version in `.node-version`:

```sh
npm ci && npm run ci:apps
npm run typecheck && npm run lint && npm test && npm run build
```

Each app is an npm project of its own with its own lockfile (`apps/<slug>/package-lock.json`), so
that apps land without conflicting with each other; `npm run ci:apps -- <slug>` installs only the
apps named. CI (`.github/workflows/ci.yml`) runs the same steps on every pull
request for the apps the change touches (`scripts/affected.mjs`), and for every app when a shared
file changes (the kit, the root workspace, the scripts). No step needs access to Fabric: each
app's connector gets placeholder model ids from its `rayfin/.env.example`.

Maintainers and coding agents: read [AGENTS.md](AGENTS.md) first. It explains how an app is laid
out, how to change a chart or a query, and what not to edit.

## How an app arrives

rayfin-migrate migrates a workbook, checks the result against Tableau's own rendering and data
(its gates), deploys it if asked, and lands it here on a branch `migrate/<slug>`: the app, its
catalog entry and its scorecard (and, before them, an update of the component library when the
operator allowed one). The pull request's description is generated from the scorecard. Merging it
is the decision to keep the app. An app that did not pass every gate lands as a draft for repair:
its catalog entry says `state: generated` and `verdict: notPassing`. An app whose every remaining
failure a named person has accepted, in `apps/<slug>/accepted-deviations.yaml` on `main`, is
`validated` with `verdict: passWithAcceptedDeviations`, and its scorecard shows each such check as
failed and accepted, never as passed. Only people write that file; see AGENTS.md, "Accepted
deviations".

A later migration of the same workbook merges its new output with the edits made to the app since
the last one, three ways, from the tool's previous output recorded in the catalog; conflicts are
listed in the pull request and fail the checks until resolved. The tool's untouched output lives
on the branches `generated/<slug>`, which only the tool writes. See AGENTS.md, "When the workbook
is migrated again".

The shared files (root workspace, workflow, scripts, configuration, the kit and the catalog's
schema) follow the tool's template. `rayfin-migrate fleet upgrade` brings them up to date on a
branch `upgrade/fleet`, merging three ways with any change made to them here; see AGENTS.md,
"When the fleet's template is upgraded".

## The component library

`packages/kit` holds `@rayfin-migrate/kit`, the charts, layout and query hooks every app draws
with. Until it is published to a registry it arrives as a built copy, made from rayfin-migrate at
the commit recorded in `packages/kit/SOURCE.json`. The tool changes it only in a commit of its own
and, when other apps use it, only when the operator passes `--update-library`. Do not edit it here.

## The catalog

`catalog/<slug>.yaml` records, per app, its lifecycle state and verdict, the source workbook and
its content digest, the tool and library that generated it and the baseline a new migration
merges from, the semantic model and lakehouse it reads (by name), its gate outcomes, a summary of
what was supported, and the structural fingerprints of its worksheets and calculations. See
[catalog/README.md](catalog/README.md). It holds no secrets and no environment identifiers.
`rayfin-migrate fleet index` reads the fingerprints to find implementations repeated across apps.
