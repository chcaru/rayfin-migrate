# The catalog

One file per source workbook, `<slug>.yaml`, written by rayfin-migrate each time it lands the
app. Its JSON Schema is published by rayfin-migrate (`rfm_ir::catalog::CatalogEntry`). Do not
edit these files by hand, except `state` past `validated`, which people set and the tool keeps.

| Key | What it holds |
|---|---|
| `version` | The format of the entry: `4`. Entries of versions `1` (fleet v0), `2` and `3` are still read, and `rayfin-migrate fleet upgrade` rewrites them in the current version |
| `upgraded` | Present on an entry an upgrade rewrote: the version it was (`fromVersion`) and the keys the older tool did not record (`missing`, for example `generation.baseline`); the next migration of the app fills them in and drops this key |
| `slug`, `title` | The app's directory and package name, and its title |
| `state` | Where the app is in its lifecycle: `discovered`, `profiled`, `generated`, `validated`, `accepted`, `published`, `owned`, `retired`. The tool writes `generated` (it did not pass every gate, or hand edits were merged, or conflicts remain) or `validated` (it passed, or passed with accepted deviations, evaluated every gate it must, and landed as generated); the later states are set by people |
| `verdict` | The run's overall result: `pass`, `passWithAcceptedDeviations` (every remaining failure is a check a named person accepted in `apps/<slug>/accepted-deviations.yaml` on `main`; nothing else failed), `notPassing` (a gate or a step failed, or a worksheet has no query or is drawn as a placeholder: the app is a draft for repair; a gate that could not be evaluated is reported, not counted as a failure), `notFullyEvaluated` (nothing failed, but a gate was not evaluated that a validated entry needs: `G0`, `G1`, `G6`, `G4b (fixture)` and `G4a (fixture)` always, and every gate the app's previous entry on `main` evaluated, such as `G5` on the deployed path once the app has been deployed; `notEvaluated` lists them) or `notRun`. An entry an upgrade rewrote is checked against the first set only: one entry does not say what the runs before it evaluated |
| `source` | The workbook's file name, its content digest (`contentSha256`: the same for the same workbook downloaded twice) and the published view it was checked against |
| `generation` | The rayfin-migrate version and commit that generated the app; the component library's package, version and commit; the `baseline`, the git tree id of the tool's untouched output (on `generated/<slug>`), which the next migration merges from; and `merge`, how this output was combined with `main` (`first`, `threeWay` or `twoWay`) and from which previous baseline |
| `data` | The semantic model and the lakehouse the app reads, by name |
| `gates` | Each gate by its identifier and, for data gates, its mode, with its outcome: `pass`, `fail`, `notEvaluable` (with the reason in the scorecard) or `notRun` |
| `support` | Worksheets and dashboards, how many are planned, have a generated query and are drawn; sheets by library layer; placeholders by construct |
| `fingerprints` | Fingerprints of each worksheet's visual plan (with `component`, the library composite that draws it, when one does) and each calculation, and in `patterns` those of the other levels: the workbook, its data sources, dashboards, zone groups and style |

Names only: no workspace, item, tenant or capacity id, no user name and no URL of a deployment.

## Repeated implementations

`rayfin-migrate fleet index <fleet>` reads every entry's fingerprints and lists the clusters of
items at every level that share one, ranked by instances × distinct apps × the size of the
shared structure: the candidates for promotion into the kit. Its cache lives in `.git/`, never in
the fleet's history, and is rebuilt from these files whenever asked.

A decision on a cluster is kept in `patterns/decisions/<kind>-<fingerprint>.yaml`, written by
`rayfin-migrate fleet decide`: `promoted` (with the component and the kit version that has it) and
`rejected` (with the reason) clusters are not proposed again; a `deferred` one is proposed again
when it reaches `until` instances. For a promoted cluster the index counts the instances its
component already draws (`adopted`) and lists those still drawn otherwise (`toAdopt`: apps generated
before the component existed, until they are migrated again). A new instance of a promoted
cluster needs no decision: the tool draws it with the component when it generates the app.
`rayfin-migrate fleet propose` writes a cluster's promotion proposal (its instances, what is
constant, what varies, a name and two instances' generated code) under `patterns/proposals/`.

## Fingerprints

Fingerprints find the same implementation across apps. `scheme` versions the way they are
computed; compare only fingerprints of the same scheme.

- A worksheet's `structural` fingerprint lists the kind of each field on its rows and columns
  (role, continuous or discrete, data type and derivation, without names) and, per layer, its
  mark type and the kind of field on each channel. `coarse` keeps only the counts of dimensions
  and measures on rows and columns, the mark types and the channels used other than detail.
- A calculation's `template` fingerprint hashes its formula with comments removed, every field
  and parameter reference replaced by a numbered placeholder, string and number literals
  replaced, whitespace collapsed and letters upper-cased.

The `...Text` keys hold the text each hash is computed from, so that an entry can be read without
the tool.
