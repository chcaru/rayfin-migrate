# Third-party notices

The MIT licence in [LICENSE](LICENSE) covers this project's own code and documentation. The
third-party data, fonts and code listed below are bundled in the repository, and some of them are
copied into the apps the tool generates. Each keeps its own licence. The full licence text of
each item is in the file named in its row.

## Data

| What | Where | Source | Licence | Attribution required |
|---|---|---|---|---|
| Countries and first-level regions (names and centroids) | `crates/geo/data/gazetteer.tsv`, compiled into the CLI | Natural Earth 1:10m cultural vectors (naturalearthdata.com) | Public domain: `crates/geo/data/LICENSE-natural-earth.md` | None. The source suggests "Made with Natural Earth." |
| Country and region outlines, and the border lines between them | `packages/kit/geo/` (`countries.json`, `regions/`, `borders.json`, `borders/`), copied into a generated app only when it draws a map (experimental maps): the outlines its areas and its basemap's land need, and its basemap's border lines | Natural Earth 1:10m cultural vectors (admin 0 countries, admin 1 states and provinces), simplified | Public domain: `packages/kit/geo/LICENSE-natural-earth.md`, also copied into the app | None |
| US places and ZIP Code Tabulation Areas | `crates/geo/data/us-places.tsv`, `us-postal.tsv`, compiled into the CLI | US Census Bureau gazetteer files, 2023 | Public domain (17 U.S.C. § 105): `crates/geo/data/LICENSE-us-census.md` | None. Derived products must not imply the Census Bureau's endorsement. "ZIP Code" is a trademark of the United States Postal Service. |
| US counties and core-based statistical areas (names and internal points) | `crates/geo/data/us-counties.tsv`, `us-cbsa.tsv`, compiled into the CLI | US Census Bureau gazetteer files, 2023 (core-based statistical areas also 2018) | Public domain (17 U.S.C. § 105): `crates/geo/data/LICENSE-us-census.md` | None. Derived products must not imply the Census Bureau's endorsement. |
| US county and metro area outlines | `packages/kit/geo/counties/840.json`, `packages/kit/geo/metros/840.json`, copied into a generated app only when its map draws US counties or metro areas (experimental maps) | US Census Bureau cartographic boundary files, 1:20,000,000 (counties 2023; core-based statistical areas 2023 and 2018), simplified | Public domain (17 U.S.C. § 105): `packages/kit/geo/LICENSE-us-census.md`, also copied into the app | None. Derived products must not imply the Census Bureau's endorsement. |
| US populated places (second tier) | `crates/geo/data/us-gnis.tsv.gz`, compiled into the CLI | USGS Geographic Names Information System, Domestic Names | Public domain (17 U.S.C. § 105): `crates/geo/data/LICENSE-usgs-gnis.md` | None. The USGS asks for acknowledgment, which is given in that file. |
| Cities of 15,000 people or more outside the US | `crates/geo/data/cities.tsv`, compiled into the CLI | GeoNames `cities15000` (geonames.org) | CC BY 4.0: `crates/geo/data/LICENSE-geonames.md` | **Yes**: "City locations: GeoNames (geonames.org), CC BY 4.0. Modified." The modifications are described in the licence file. |
| Alternative spellings of country and region names | `crates/geo/data/aliases.tsv` | Written by the project; each row names the source of its spelling (ISO 3166-1 names, common English names) | MIT (this project) | None |

The gazetteer places the members of maps. Maps are experimental (`--experimental-maps`).

## Fonts

| What | Where | Source | Licence |
|---|---|---|---|
| Public Sans (weights 300 to 700, Latin and Latin Extended) | `packages/kit/fonts/public-sans-*.woff2`, copied into every generated app (`packages/frontend/src/theme/fonts/`) | github.com/uswds/public-sans, files from `@fontsource/public-sans` 5.3.0 | SIL Open Font License 1.1: `packages/kit/fonts/OFL-public-sans.txt`, also copied into the app |
| Montserrat (weights 300 and 600) | `packages/kit/fonts/montserrat-*.woff2`, copied into a generated app only when the workbook names the family | github.com/JulietaUla/Montserrat, files from `@fontsource/montserrat` 5.3.0 | SIL Open Font License 1.1: `packages/kit/fonts/OFL-montserrat.txt`, also copied into the app |

The typefaces and their licences are listed in `packages/kit/fonts/faces.json`. Tableau's own
fonts are not bundled: Public Sans stands in for them.

## Code: the Rayfin app template shell

Twelve source files from the Rayfin project template (`create-rayfin`) are kept in each of the two
example apps (24 files). The generator copies eleven of them into every app it writes unchanged
(the `SHELL_FILES` list in `packages/assembler/src/template.ts`, which also holds configuration
files, the project's icon and the licence file below), and writes `src/lib/connectors.ts` from
the twelfth (`BASE_FILES`), with its header kept. Under `packages/frontend/` of
`examples/skeleton-app/` and `examples/generated-app/`:

`vite.config.ts`, `src/main.tsx`, `src/Root.tsx`, `src/ErrorFallback.tsx`,
`src/components/auth-gate.component.tsx`, `src/hooks/auth.context.ts`,
`src/hooks/theme.context.ts`, `src/hooks/use-auth.tsx`, `src/hooks/use-theme.ts`,
`src/lib/connectors.ts`, `src/lib/rayfin-client.ts`, `src/services/rayfin-auth.service.ts`.

Each carries the header "Copyright (c) Microsoft Corporation. ... Licensed under the MIT license.
See LICENSE file in the project root". The root [LICENSE](LICENSE) of this repository is the
project's own and does **not** cover these files; the licence that covers them is Microsoft's MIT
licence below, which is the `LICENSE` file at the root of each example app and of every app the
generator writes (copied from `examples/skeleton-app/LICENSE`, a `SHELL_FILES` entry). It is
taken from the `LICENSE` file of the public npm package `@microsoft/rayfin-cli`, version 2.1.0
(the version this repository and its generated apps pin):

```text
Copyright (c) Microsoft Corporation.

MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED *AS IS*, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

A generated app's README lists the files this licence covers, the ones whose header names it, and
says that the rest of the generated code is the app owner's.

## Marks

The template's app icon is not kept: it appears to be a product mark, and neither the MIT licence
above nor this project's licence grants any right to a trademark. The icon of both example apps and
of every generated app, `packages/frontend/public/app-icon.svg`, is the project's own (three bars
on a rounded square) and under its MIT licence.

## Run-time downloads that are not redistributed

- `tableauhyperapi`, Tableau's Hyper API, is installed with pip inside your Fabric notebook when
  the tool stages an extract.
- Tableau's Embedding API is loaded from the Tableau server that hosts the view, when the tool
  captures a published view in a browser.

Neither is stored in this repository or in a generated app. They are used under Tableau's own
terms, which whoever runs the tool accepts.

## The GeoNames attribution

`rayfin-migrate licences` prints the credit line of every bundled data source, read from the
licence files above (`--full` prints the files themselves). A generated map that places any of
its members by a GeoNames city shows the GeoNames line in its corner; the kit exports it as
`GEONAMES_CREDIT` (and `MapChart`'s `credit`) for a map written by hand. A map placed only by
public-domain data shows none. If you redistribute the binary, carry the output of
`rayfin-migrate licences` with it.

## Dependencies

Rust crates come from crates.io and npm packages from the public npm registry; every dependency,
including those of the generated apps, resolves there without credentials. They are listed in
`Cargo.lock` and `package-lock.json`, downloaded at build time and not stored in this repository.
Their licences are permissive (MIT, Apache-2.0, BSD, ISC and similar; one build-time CSS compiler,
`lightningcss`, is MPL-2.0 and does not end up in an app's output). A generated app's build
writes `dist/THIRD_PARTY_NOTICES.txt` with the licence of each npm package it bundles (the
`rollup-plugin-license` step in the app's `vite.config.ts`). Open: a binary release of the CLI
will need generated notices for the Rust crates it links (including the CDLA-Permissive-2.0 text
of `webpki-roots` and the Unicode-3.0 text of `unicode-ident`); none are generated yet.

## Generated apps

An app the tool generates belongs to whoever runs the tool. The data, fonts, template code and
icon listed above that are copied into the app keep their own licences and status in the app.
