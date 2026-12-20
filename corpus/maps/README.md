# Maps fixture

A synthetic workbook for the maps spike (`docs/spikes/maps.md`): `Sales by Country`, a symbol map by country with a size, a colour and a saved view of the Americas, and `Sales by Region`, a filled map by first-level region with a colour and a tooltip, on the dashboard `Maps`. Every figure is invented; the places are real so that the bundled gazetteer resolves them, except `Atlantis`, which nothing resolves (Tableau would mark it unknown). `Sales by Country and Region` and `Countries Filled under Regions`, on the dashboard `Layers`, are maps at two levels (a layer of countries, circles or filled areas, under a layer of regions), and `Regions Twice` a map of two layers at one level (regions within their country, and regions alone); the capture does not hold them.

| File | What it is |
|---|---|
| `Maps.twb` | The workbook (never opened in Tableau). |
| `capture.json` | A synthetic capture in the oracle's format. Its generated latitudes and longitudes are the bundled gazetteer's (`crates/geo/data`), standing in for Tableau's, so the fixture checks the path, not the distance to Tableau. |

Both are written by `cargo xtask maps fixture` from `crates/testkit/src/maps.rs`; do not edit them. `crates/assemble/tests/maps.rs` checks they are current and that both worksheets plan and draw behind the maps switch.
