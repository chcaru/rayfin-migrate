//! The maps fixture (`corpus/maps`, `docs/spikes/maps.md`): a synthetic workbook with a symbol
//! map by country and a filled map by first-level region, and a synthetic capture of it.
//!
//! Every sales and order figure is invented; the places are real so that the bundled gazetteer
//! resolves them, apart from one invented country (`Atlantis`) that no gazetteer knows, which
//! Tableau would mark as unknown. The capture's generated latitudes and longitudes are the
//! bundled gazetteer's own (rounded to four decimals), standing in for Tableau's: the fixture
//! checks the path, not the distance to Tableau's coordinates (the samples measure that).
//!
//! Written by `cargo xtask maps fixture`; `crates/assemble/tests/maps.rs` checks the committed
//! files are current.

use std::fmt::Write as _;

/// The data source's name.
pub const SOURCE: &str = "federated.places";

/// The symbol map's worksheet.
pub const SYMBOL_SHEET: &str = "Sales by Country";

/// The filled map's worksheet.
pub const FILLED_SHEET: &str = "Sales by Region";

/// A map at two levels: a layer of countries under a layer of regions.
pub const LAYERED_SHEET: &str = "Sales by Country and Region";

/// A map at two levels whose coarser layer is filled: country areas under region circles.
pub const LAYERED_FILLED_SHEET: &str = "Countries Filled under Regions";

/// A map of two layers at one level: regions within their country, and regions alone.
pub const LAYERED_ONE_LEVEL_SHEET: &str = "Regions Twice";

/// The dashboard showing the map at two levels (not captured).
pub const LAYERED_DASHBOARD: &str = "Layers";

/// The dashboard showing both.
pub const DASHBOARD: &str = "Maps";

/// The view the symbol map saves (west, south, east, north, in degrees): the Americas, so that
/// the countries outside it are drawn outside the initial view.
pub const SYMBOL_EXTENT: [f64; 4] = [-130.0, -40.0, -30.0, 65.0];

const MERCATOR_RADIUS: f64 = 6_378_137.0;

fn mercator_x(longitude: f64) -> f64 {
    longitude.to_radians() * MERCATOR_RADIUS
}

fn mercator_y(latitude: f64) -> f64 {
    (std::f64::consts::FRAC_PI_4 + latitude.to_radians() / 2.0)
        .tan()
        .ln()
        * MERCATOR_RADIUS
}

/// A country: name, latitude and longitude (`None` when no gazetteer knows it).
type Country = (&'static str, Option<(f64, f64)>);

const COUNTRIES: &[Country] = &[
    ("Atlantis", None),
    ("Australia", Some((-25.5736, 134.3541))),
    ("Brazil", Some((-10.8385, -53.1146))),
    ("Canada", Some((57.9394, -102.3564))),
    ("Germany", Some((51.0871, 10.3708))),
    ("Mexico", Some((23.9424, -102.5105))),
    ("United States", Some((39.5280, -99.1445))),
];

/// A row of the table: country, region, sales, orders, and the region's coordinates.
type Row = (&'static str, &'static str, u32, u32, Option<(f64, f64)>);

/// The rows, sorted by country then region (Tableau's order of the summary data).
const ROWS: &[Row] = &[
    ("Atlantis", "Sunken Shelf", 25, 3, None),
    (
        "Australia",
        "New South Wales",
        160,
        15,
        Some((-32.1790, 147.0177)),
    ),
    ("Australia", "Queensland", 70, 9, Some((-22.5772, 144.5391))),
    ("Australia", "Victoria", 140, 13, Some((-36.8544, 144.3071))),
    ("Brazil", "Bahia", 40, 5, Some((-12.4743, -41.7046))),
    ("Brazil", "São Paulo", 130, 14, Some((-22.2584, -48.7315))),
    (
        "Canada",
        "British Columbia",
        90,
        8,
        Some((54.9758, -124.5887)),
    ),
    ("Canada", "Ontario", 190, 21, Some((50.0663, -85.8324))),
    ("Canada", "Quebec", 120, 12, Some((53.7449, -71.9666))),
    ("Germany", "Bavaria", 110, 12, Some((48.9415, 11.4110))),
    ("Germany", "Hesse", 75, 6, Some((50.6014, 9.0362))),
    ("Mexico", "Jalisco", 60, 7, Some((20.6002, -103.6179))),
    ("Mexico", "Nuevo León", 80, 9, Some((25.5712, -99.9623))),
    (
        "United States",
        "California",
        420,
        42,
        Some((37.2499, -119.6065)),
    ),
    (
        "United States",
        "New York",
        280,
        25,
        Some((43.0515, -75.7601)),
    ),
    ("United States", "Texas", 310, 33, Some((31.5056, -99.3592))),
    (
        "United States",
        "Washington",
        150,
        17,
        Some((47.3751, -120.4205)),
    ),
];

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&apos;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn json(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

const COLUMNS: &[(&str, &str, Option<&str>)] = &[
    ("Country", "string", Some("[Country].[Name]")),
    ("Region", "string", Some("[State].[Name]")),
    ("Sales", "real", None),
    ("Orders", "integer", None),
];

fn column_tag(name: &str, datatype: &str, role: Option<&str>) -> String {
    match role {
        Some(role) => format!(
            "<column datatype='{datatype}' name='[{}]' role='dimension' semantic-role='{role}' \
             type='nominal' />",
            escape(name)
        ),
        None => format!(
            "<column aggregation='Sum' datatype='{datatype}' name='[{}]' role='measure' \
             type='quantitative' />",
            escape(name)
        ),
    }
}

fn instance(name: &str) -> String {
    let (column, derivation, kind) = match name {
        "sum:Sales:qk" => ("Sales", "Sum", "quantitative"),
        "sum:Orders:qk" => ("Orders", "Sum", "quantitative"),
        "none:Country:nk" => ("Country", "None", "nominal"),
        _ => ("Region", "None", "nominal"),
    };
    format!(
        "<column-instance column='[{column}]' derivation='{derivation}' name='[{name}]' \
         pivot='key' type='{kind}' />"
    )
}

fn worksheet(
    out: &mut String,
    name: &str,
    mark: &str,
    encodings: &[(&str, &str)],
    uuid: u32,
    extent: Option<[f64; 4]>,
) {
    let mut columns: Vec<&str> = encodings
        .iter()
        .filter(|(kind, _)| *kind != "geometry")
        .map(|(_, i)| *i)
        .collect();
    columns.sort_unstable();
    columns.dedup();
    let _ = writeln!(out, "    <worksheet name='{}'>", escape(name));
    out.push_str("      <table>\n        <view>\n          <datasources>\n");
    let _ = writeln!(
        out,
        "            <datasource caption='Places' name='{SOURCE}' />"
    );
    out.push_str("          </datasources>\n          <mapsources>\n");
    out.push_str("            <mapsource name='Tableau' />\n          </mapsources>\n");
    let _ = writeln!(
        out,
        "          <datasource-dependencies datasource='{SOURCE}'>"
    );
    for (column, datatype, role) in COLUMNS {
        if columns.iter().any(|i| i.split(':').nth(1) == Some(*column)) {
            let _ = writeln!(out, "            {}", column_tag(column, datatype, *role));
        }
    }
    for i in &columns {
        let _ = writeln!(out, "            {}", instance(i));
    }
    out.push_str("          </datasource-dependencies>\n");
    out.push_str("          <aggregation value='true' />\n        </view>\n");
    match extent {
        // A saved view: both coordinate axes fixed, in Web Mercator metres, as Tableau writes it.
        Some([west, south, east, north]) => {
            out.push_str("        <style>\n          <style-rule element='axis'>\n");
            for (field, scope, min, max) in [
                (
                    "Longitude (generated)",
                    "cols",
                    mercator_x(west),
                    mercator_x(east),
                ),
                (
                    "Latitude (generated)",
                    "rows",
                    mercator_y(south),
                    mercator_y(north),
                ),
            ] {
                let _ = writeln!(
                    out,
                    "            <encoding attr='space' class='0' field='[{SOURCE}].[{field}]' \
                     field-type='quantitative' max='{max:.3}' min='{min:.3}' \
                     projection='EPSG:3857' range-type='fixed' scope='{scope}' type='space' />"
                );
            }
            out.push_str("          </style-rule>\n        </style>\n");
        }
        None => out.push_str("        <style />\n"),
    }
    out.push_str("        <panes>\n          <pane>\n");
    out.push_str("            <view>\n              <breakdown value='auto' />\n");
    out.push_str("            </view>\n");
    let _ = writeln!(out, "            <mark class='{mark}' />");
    out.push_str("            <encodings>\n");
    for (kind, column) in encodings {
        let _ = writeln!(
            out,
            "              <{kind} column='[{SOURCE}].[{column}]' />"
        );
    }
    out.push_str("            </encodings>\n          </pane>\n        </panes>\n");
    let _ = writeln!(
        out,
        "        <rows>[{SOURCE}].[Latitude (generated)]</rows>\n        \
         <cols>[{SOURCE}].[Longitude (generated)]</cols>"
    );
    out.push_str("      </table>\n");
    let _ = writeln!(
        out,
        "      <simple-id uuid='{{00000000-0000-0000-0000-0000000000{uuid:02}}}' />"
    );
    out.push_str("    </worksheet>\n");
}

/// The layers of [`layered_worksheet`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layers {
    /// Circles per country under circles per region.
    Circles,
    /// Areas per country under circles per region.
    Filled,
    /// Circles per region within its country under circles per region: one level, two panes.
    OneLevel,
}

/// A map in layers, as Tableau writes map layers: one latitude and one longitude on the
/// shelves, and panes in document order for the marks card of all layers and for each layer:
/// circles (or areas) per country, or per region within its country, and circles per region
/// over them. On a dashboard of its own, which the capture does not hold: it checks the plan.
fn layered_worksheet(out: &mut String, name: &str, layers: Layers, uuid: u32) {
    let _ = writeln!(out, "    <worksheet name='{}'>", escape(name));
    out.push_str("      <table>\n        <view>\n          <datasources>\n");
    let _ = writeln!(
        out,
        "            <datasource caption='Places' name='{SOURCE}' />"
    );
    out.push_str("          </datasources>\n          <mapsources>\n");
    out.push_str("            <mapsource name='Tableau' />\n          </mapsources>\n");
    let _ = writeln!(
        out,
        "          <datasource-dependencies datasource='{SOURCE}'>"
    );
    for (column, datatype, role) in COLUMNS.iter().filter(|c| c.0 != "Orders") {
        let _ = writeln!(out, "            {}", column_tag(column, datatype, *role));
    }
    for i in ["none:Country:nk", "none:Region:nk", "sum:Sales:qk"] {
        let _ = writeln!(out, "            {}", instance(i));
    }
    out.push_str("          </datasource-dependencies>\n");
    out.push_str("          <aggregation value='true' />\n        </view>\n");
    out.push_str("        <style />\n        <panes>\n");
    let one_level = layers == Layers::OneLevel;
    let both: &[&str] = &["none:Country:nk", "none:Region:nk"];
    let (all, coarse, fine): (&[&str], &[&str], &[&str]) = if one_level {
        (&["none:Region:nk"], both, &["none:Region:nk"])
    } else {
        (&["none:Country:nk"], &["none:Country:nk"], both)
    };
    for (id, lods, sized) in [(1, all, false), (0, coarse, true), (2, fine, true)] {
        let _ = writeln!(
            out,
            "          <pane id='{id}' selection-relaxation-option='selection-relaxation-allow'>"
        );
        out.push_str("            <view>\n              <breakdown value='auto' />\n");
        out.push_str("            </view>\n");
        // The second pane in document order is the coarser layer (the first is the marks card
        // for all layers).
        let area = layers == Layers::Filled && id == 0;
        let mark = if area { "Multipolygon" } else { "Circle" };
        let _ = writeln!(out, "            <mark class='{mark}' />");
        out.push_str("            <encodings>\n");
        for lod in lods {
            let _ = writeln!(out, "              <lod column='[{SOURCE}].[{lod}]' />");
        }
        if area {
            let _ = writeln!(
                out,
                "              <geometry column='[{SOURCE}].[Geometry (generated)]' />"
            );
        }
        if sized && !area {
            let _ = writeln!(
                out,
                "              <size column='[{SOURCE}].[sum:Sales:qk]' />"
            );
        }
        out.push_str("            </encodings>\n          </pane>\n");
    }
    out.push_str("        </panes>\n");
    let _ = writeln!(
        out,
        "        <rows>[{SOURCE}].[Latitude (generated)]</rows>\n        \
         <cols>[{SOURCE}].[Longitude (generated)]</cols>"
    );
    out.push_str("      </table>\n");
    let _ = writeln!(
        out,
        "      <simple-id uuid='{{00000000-0000-0000-0000-0000000000{uuid:02}}}' />"
    );
    out.push_str("    </worksheet>\n");
}

/// The workbook document.
#[must_use]
pub fn workbook_xml() -> String {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='utf-8' ?>\n");
    out.push_str(
        "<!-- Synthetic workbook for the maps spike (docs/spikes/maps.md), written by \
         `cargo xtask maps fixture`. Every figure is invented. -->\n",
    );
    out.push_str(
        "<workbook locale='en_US' original-version='18.1' source-build='0.0.0 (synthetic)' \
         source-platform='win' version='18.1' \
         xmlns:user='http://www.tableausoftware.com/xml/user'>\n",
    );
    out.push_str("  <datasources>\n");
    let _ = writeln!(
        out,
        "    <datasource caption='Places' inline='true' name='{SOURCE}' version='18.1'>"
    );
    out.push_str("      <connection class='federated'>\n");
    out.push_str(
        "        <relation connection='db.places' name='Places' table='[dbo].[Places]' \
         type='table' />\n",
    );
    out.push_str("      </connection>\n");
    for (name, datatype, role) in COLUMNS {
        let _ = writeln!(out, "      {}", column_tag(name, datatype, *role));
    }
    out.push_str("      <extract count='-1' enabled='true' units='records'>\n");
    out.push_str(
        "        <connection class='hyper' dbname='Data/Extracts/places.hyper' \
         schema='Extract' tablename='Extract'>\n",
    );
    out.push_str(
        "          <relation name='Extract' table='[Extract].[Extract]' type='table' />\n",
    );
    out.push_str("          <metadata-records>\n");
    for (name, datatype, _) in COLUMNS {
        out.push_str("            <metadata-record class='column'>\n");
        let _ = writeln!(out, "              <remote-name>{name}</remote-name>");
        let _ = writeln!(out, "              <local-name>[{name}]</local-name>");
        out.push_str("              <parent-name>[Extract]</parent-name>\n");
        let _ = writeln!(out, "              <local-type>{datatype}</local-type>");
        out.push_str("            </metadata-record>\n");
    }
    out.push_str("          </metadata-records>\n        </connection>\n      </extract>\n");
    out.push_str("    </datasource>\n  </datasources>\n  <worksheets>\n");
    worksheet(
        &mut out,
        SYMBOL_SHEET,
        "Circle",
        &[
            ("lod", "none:Country:nk"),
            ("size", "sum:Sales:qk"),
            ("color", "sum:Orders:qk"),
        ],
        11,
        Some(SYMBOL_EXTENT),
    );
    worksheet(
        &mut out,
        FILLED_SHEET,
        "Multipolygon",
        &[
            ("lod", "none:Country:nk"),
            ("lod", "none:Region:nk"),
            ("color", "sum:Sales:qk"),
            ("tooltip", "sum:Orders:qk"),
            ("geometry", "Geometry (generated)"),
        ],
        12,
        None,
    );
    layered_worksheet(&mut out, LAYERED_SHEET, Layers::Circles, 13);
    layered_worksheet(&mut out, LAYERED_FILLED_SHEET, Layers::Filled, 14);
    layered_worksheet(&mut out, LAYERED_ONE_LEVEL_SHEET, Layers::OneLevel, 15);
    out.push_str("  </worksheets>\n  <dashboards>\n");
    let _ = writeln!(out, "    <dashboard name='{DASHBOARD}'>");
    out.push_str("      <style />\n");
    out.push_str(
        "      <size maxheight='600' maxwidth='1200' minheight='600' minwidth='1200' />\n",
    );
    out.push_str("      <zones>\n");
    out.push_str(
        "        <zone h='100000' id='1' type-v2='layout-basic' w='100000' x='0' y='0'>\n",
    );
    out.push_str(
        "          <zone h='100000' id='2' param='horz' type-v2='layout-flow' w='100000' x='0' \
         y='0'>\n",
    );
    let _ = writeln!(
        out,
        "            <zone h='100000' id='3' name='{}' w='50000' x='0' y='0' />",
        escape(SYMBOL_SHEET)
    );
    let _ = writeln!(
        out,
        "            <zone h='100000' id='4' name='{}' w='50000' x='50000' y='0' />",
        escape(FILLED_SHEET)
    );
    out.push_str("          </zone>\n        </zone>\n      </zones>\n");
    out.push_str("      <simple-id uuid='{00000000-0000-0000-0000-000000000021}' />\n");
    out.push_str("    </dashboard>\n");
    let _ = writeln!(out, "    <dashboard name='{LAYERED_DASHBOARD}'>");
    out.push_str("      <style />\n");
    out.push_str("      <size maxheight='600' maxwidth='600' minheight='600' minwidth='600' />\n");
    out.push_str("      <zones>\n");
    let _ = writeln!(
        out,
        "        <zone h='33333' id='1' name='{}' w='100000' x='0' y='0' />",
        escape(LAYERED_SHEET)
    );
    let _ = writeln!(
        out,
        "        <zone h='33333' id='2' name='{}' w='100000' x='0' y='33333' />",
        escape(LAYERED_FILLED_SHEET)
    );
    let _ = writeln!(
        out,
        "        <zone h='33334' id='3' name='{}' w='100000' x='0' y='66666' />",
        escape(LAYERED_ONE_LEVEL_SHEET)
    );
    out.push_str("      </zones>\n");
    out.push_str("      <simple-id uuid='{00000000-0000-0000-0000-000000000022}' />\n");
    out.push_str("    </dashboard>\n  </dashboards>\n  <windows source-height='30'>\n");
    for (uuid, name) in [
        (31, SYMBOL_SHEET),
        (32, FILLED_SHEET),
        (33, LAYERED_SHEET),
        (37, LAYERED_FILLED_SHEET),
        (38, LAYERED_ONE_LEVEL_SHEET),
    ] {
        let _ = writeln!(
            out,
            "    <window class='worksheet' hidden='true' name='{}'>\n      \
             <simple-id uuid='{{00000000-0000-0000-0000-0000000000{uuid:02}}}' />\n    </window>",
            escape(name)
        );
    }
    let _ = writeln!(
        out,
        "    <window class='dashboard' name='{DASHBOARD}'>\n      \
         <simple-id uuid='{{00000000-0000-0000-0000-000000000034}}' />\n    </window>"
    );
    let _ = writeln!(
        out,
        "    <window class='dashboard' name='{LAYERED_DASHBOARD}'>\n      \
         <simple-id uuid='{{00000000-0000-0000-0000-000000000036}}' />\n    </window>"
    );
    out.push_str("  </windows>\n</workbook>\n");
    out
}

fn text_value(text: &str) -> String {
    format!(
        "{{ \"value\": {}, \"formatted\": {} }}",
        json(text),
        json(text)
    )
}

fn number_value(n: u32) -> String {
    let formatted = if n >= 1000 {
        format!("{},{:03}", n / 1000, n % 1000)
    } else {
        n.to_string()
    };
    format!("{{ \"value\": {n}, \"formatted\": \"{formatted}\" }}")
}

fn coordinate_value(c: Option<f64>) -> String {
    c.map_or_else(
        || "{ \"value\": null, \"formatted\": \"Null\" }".to_owned(),
        |c| format!("{{ \"value\": {c:.4}, \"formatted\": \"{c:.4}\" }}"),
    )
}

fn column(name: &str, id: &str, datatype: &str) -> String {
    let id = format!("[{SOURCE}].[{id}]");
    format!(
        "{{ \"fieldName\": {}, \"fieldId\": {}, \"dataType\": \"{datatype}\" }}",
        json(name),
        json(&id)
    )
}

fn field(name: &str, id: &str, aggregation: &str, role: &str, datatype: &str) -> String {
    let id = format!("[{SOURCE}].[{id}]");
    // Tableau describes its generated geometry as a discrete attribute.
    let column_type = if datatype != "spatial" && (role == "measure" || id.contains("generated")) {
        "continuous"
    } else {
        "discrete"
    };
    format!(
        "{{ \"name\": {}, \"fieldId\": {}, \"aggregation\": \"{aggregation}\", \"role\": \
         \"{role}\", \"columnType\": \"{column_type}\", \"dataType\": \"{datatype}\" }}",
        json(name),
        json(&id)
    )
}

fn encoding(channel: &str, field: &str) -> String {
    format!("{{ \"channel\": \"{channel}\", \"field\": {field} }}")
}

fn worksheet_capture(
    name: &str,
    columns: &[String],
    rows: &[Vec<String>],
    primitive: &str,
    encodings: &[String],
) -> String {
    let rows: Vec<String> = rows
        .iter()
        .map(|r| format!("            [{}]", r.join(", ")))
        .collect();
    let latitude = field(
        "Latitude (generated)",
        "Latitude (generated)",
        "none",
        "measure",
        "float",
    );
    let longitude = field(
        "Longitude (generated)",
        "Longitude (generated)",
        "none",
        "measure",
        "float",
    );
    format!(
        "      {{\n        \"name\": {},\n        \"data\": {{\n          \"status\": \
         \"captured\",\n          \"columns\": [\n            {}\n          ],\n          \
         \"rowCount\": {},\n          \"rows\": [\n{}\n          ]\n        }},\n        \
         \"visualSpecification\": {{\n          \"status\": \"captured\",\n          \
         \"rowFields\": [{latitude}],\n          \"columnFields\": [{longitude}],\n          \
         \"activeMarksIndex\": 0,\n          \"marks\": [\n            {{ \"primitiveType\": \
         \"{primitive}\", \"encodings\": [{}] }}\n          ]\n        }},\n        \
         \"timings\": {{ \"readMs\": 0, \"visualSpecMs\": 0 }}\n      }}",
        json(name),
        columns.join(",\n            "),
        rows.len(),
        rows.join(",\n"),
        encodings.join(", ")
    )
}

/// The synthetic capture of the dashboard, in the oracle's capture format.
#[must_use]
pub fn capture_json() -> String {
    let country = column("Country", "none:Country:nk", "string");
    let region = column("Region", "none:Region:nk", "string");
    let orders = column("SUM(Orders)", "sum:Orders:qk", "int");
    let sales = column("SUM(Sales)", "sum:Sales:qk", "float");
    let latitude = column("Latitude (generated)", "Latitude (generated)", "float");
    let longitude = column("Longitude (generated)", "Longitude (generated)", "float");

    let symbol_rows: Vec<Vec<String>> = COUNTRIES
        .iter()
        .map(|(name, at)| {
            let (sales, orders) = ROWS
                .iter()
                .filter(|r| r.0 == *name)
                .fold((0, 0), |(s, o), r| (s + r.2, o + r.3));
            vec![
                text_value(name),
                number_value(orders),
                number_value(sales),
                coordinate_value(at.map(|a| a.0)),
                coordinate_value(at.map(|a| a.1)),
            ]
        })
        .collect();
    let filled_rows: Vec<Vec<String>> = ROWS
        .iter()
        .map(|(country, region, sales, orders, at)| {
            vec![
                text_value(country),
                text_value(region),
                number_value(*orders),
                number_value(*sales),
                coordinate_value(at.map(|a| a.0)),
                coordinate_value(at.map(|a| a.1)),
            ]
        })
        .collect();
    let country_field = field("Country", "none:Country:nk", "none", "dimension", "string");
    let region_field = field("Region", "none:Region:nk", "none", "dimension", "string");
    let sales_field = field("SUM(Sales)", "sum:Sales:qk", "sum", "measure", "float");
    let orders_field = field("SUM(Orders)", "sum:Orders:qk", "sum", "measure", "int");
    let symbol = worksheet_capture(
        SYMBOL_SHEET,
        &[
            country.clone(),
            orders.clone(),
            sales.clone(),
            latitude.clone(),
            longitude.clone(),
        ],
        &symbol_rows,
        "circle",
        &[
            encoding("detail", &country_field),
            encoding("size", &sales_field),
            encoding("color", &orders_field),
        ],
    );
    let filled = worksheet_capture(
        FILLED_SHEET,
        &[country, region, orders, sales, latitude, longitude],
        &filled_rows,
        "map",
        &[
            encoding("detail", &country_field),
            encoding("detail", &region_field),
            encoding("color", &sales_field),
            encoding("tooltip", &orders_field),
            encoding(
                "geometry",
                &field(
                    "Geometry (generated)",
                    "Geometry (generated)",
                    "none",
                    "dimension",
                    "spatial",
                ),
            ),
        ],
    );
    let zone = |id: u32, x: u32, sheet: &str| {
        format!(
            "{{ \"id\": {id}, \"objectType\": \"worksheet\", \"name\": \"\", \"position\": {{ \
             \"x\": {x}, \"y\": 0 }}, \"size\": {{ \"width\": 600, \"height\": 600 }}, \
             \"floating\": false, \"visible\": true, \"worksheet\": {} }}",
            json(sheet)
        )
    };
    let url = "https://example.invalid/views/Maps/Maps";
    format!(
        "{{\n  \"schemaVersion\": 1,\n  \"source\": {{\n    \"viewUrl\": \"{url}\",\n    \
         \"workbook\": \"Maps\",\n    \"initialSheet\": \"{DASHBOARD}\",\n    \
         \"publishedSheets\": [\n      {{ \"name\": \"{DASHBOARD}\", \"sheetType\": \
         \"dashboard\", \"url\": \"{url}\" }}\n    ],\n    \"viewport\": {{ \"width\": 1200, \
         \"height\": 600 }}\n  }},\n  \"provenance\": {{\n    \"capturedAt\": \
         \"2000-01-01T00:00:00Z\",\n    \"browser\": {{ \"name\": \"synthetic\", \"version\": \
         \"0\", \"userAgent\": \"synthetic\" }},\n    \"harnessVersion\": \"0\",\n    \
         \"embeddingApi\": \"0\"\n  }},\n  \"timings\": {{ \"firstInteractiveMs\": 0, \
         \"loadAttempts\": 1, \"totalMs\": 0 }},\n  \"parameters\": [],\n  \"scenarios\": [\n    \
         {{\n      \"id\": \"default\",\n      \"steps\": [],\n      \"state\": {{ \
         \"activeSheet\": \"{DASHBOARD}\", \"parameters\": [], \"selections\": [], \"filters\": \
         [] }},\n      \"sheets\": [\n        {{\n          \"name\": \"{DASHBOARD}\",\n          \
         \"sheetType\": \"dashboard\",\n          \"size\": {{ \"behavior\": \"exactly\", \
         \"minSize\": {{ \"width\": 1200, \"height\": 600 }}, \"maxSize\": {{ \"width\": 1200, \
         \"height\": 600 }} }},\n          \"objects\": [\n            {},\n            {}\n          \
         ],\n          \"worksheets\": [\n{}\n          ],\n          \"timings\": {{}}\n        \
         }}\n      ],\n      \"timings\": {{ \"stepsMs\": [], \"totalMs\": 0 }}\n    }}\n  ]\n}}\n",
        zone(3, 0, SYMBOL_SHEET),
        zone(4, 600, FILLED_SHEET),
        [symbol, filled].join(",\n")
    )
}

/// The README of `corpus/maps`.
#[must_use]
pub fn readme() -> String {
    format!(
        "# Maps fixture\n\n\
         A synthetic workbook for the maps spike (`docs/spikes/maps.md`): `{SYMBOL_SHEET}`, a \
         symbol map by country with a size, a colour and a saved view of the Americas, and \
         `{FILLED_SHEET}`, a filled map by \
         first-level region with a colour and a tooltip, on the dashboard `{DASHBOARD}`. Every \
         figure is invented; the places are real so that the bundled gazetteer resolves them, \
         except `Atlantis`, which nothing resolves (Tableau would mark it unknown). \
         `{LAYERED_SHEET}` and `{LAYERED_FILLED_SHEET}`, on the dashboard \
         `{LAYERED_DASHBOARD}`, are maps at two levels (a layer of countries, circles or filled \
         areas, under a layer of regions), and `{LAYERED_ONE_LEVEL_SHEET}` a map of two layers \
         at one level (regions within their country, and regions alone); the capture does not \
         hold them.\n\n\
         | File | What it is |\n|---|---|\n\
         | `Maps.twb` | The workbook (never opened in Tableau). |\n\
         | `capture.json` | A synthetic capture in the oracle's format. Its generated latitudes \
         and longitudes are the bundled gazetteer's (`crates/geo/data`), standing in for \
         Tableau's, so the fixture checks the path, not the distance to Tableau. |\n\n\
         Both are written by `cargo xtask maps fixture` from `crates/testkit/src/maps.rs`; do not \
         edit them. `crates/assemble/tests/maps.rs` checks they are current and that both \
         worksheets plan and draw behind the maps switch.\n"
    )
}

/// The generated files of `corpus/maps`.
#[must_use]
pub fn files() -> Vec<(&'static str, String)> {
    vec![
        ("Maps.twb", workbook_xml()),
        ("capture.json", capture_json()),
        ("README.md", readme()),
    ]
}
