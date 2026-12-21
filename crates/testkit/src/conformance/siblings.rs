//! Sibling workbooks of the conformance workbook: written by the same code, packaged by the same
//! `build_twbx.py` and published and captured the same way, for questions the other lanes'
//! records say only Tableau can answer.
//!
//! - [`RELATIONSHIPS`]: the data model's relationship questions (`docs/spikes/data-model.md`,
//!   "What a published workbook would have to show"): two logical tables related on a text key,
//!   unmatched, null, duplicated and case- or space-differing keys.
//! - [`LAYERS`]: the view's layer-copies trigger, L1 to L8, and the text order T1
//!   (`docs/spikes/view-shape.md`, "A workbook to settle the layer-copies trigger").
//! - [`FILTERS`]: a top N ranked by a plain aggregate with ties at the cut, with and without a
//!   context filter, and relative-date filters (`docs/spikes/filters.md`, "Top N").
//!
//! Every value is invented. Each worksheet states what its capture settles and how our planner
//! is expected to treat it today.

use std::fmt::Write as _;

use super::{
    Data, Format, PackageExtract, Xml, capability_record, csv_of, default_aggregation, escape,
    extract_connection, metadata_record, package_json, pane_tag, table_calc,
};

/// A column of a [`Table`]: name, Tableau type, and whether it is a measure.
#[derive(Debug, Clone, Copy)]
pub struct Col {
    /// The column's name in the CSV and the extract.
    pub name: &'static str,
    /// Tableau's type: `string`, `integer`, `real`, `date`, `datetime` or `boolean`.
    pub datatype: &'static str,
    /// Whether the column is a measure.
    pub measure: bool,
}

const fn dim(name: &'static str, datatype: &'static str) -> Col {
    Col {
        name,
        datatype,
        measure: false,
    }
}

const fn measure(name: &'static str, datatype: &'static str) -> Col {
    Col {
        name,
        datatype,
        measure: true,
    }
}

/// A table of invented rows: a logical table of a data source, one CSV file, one table of an
/// extract.
#[derive(Debug)]
pub struct Table {
    /// The logical table's caption.
    pub caption: &'static str,
    /// The CSV file's name, also the name of its data in the package JSON (without `.csv`).
    pub csv: &'static str,
    /// The columns.
    pub columns: &'static [Col],
    /// The rows, a value per column as text (`None` is null).
    pub rows: &'static [&'static [Option<&'static str>]],
}

impl Table {
    fn data_name(&self) -> &'static str {
        self.csv.trim_end_matches(".csv")
    }

    fn column_types(&self) -> Vec<(&'static str, &'static str)> {
        self.columns.iter().map(|c| (c.name, c.datatype)).collect()
    }
}

/// A calculated field of a data source.
#[derive(Debug)]
pub struct Calc {
    /// The internal name, without brackets.
    pub name: &'static str,
    /// The caption.
    pub caption: &'static str,
    /// The formula.
    pub formula: &'static str,
    /// Tableau's type.
    pub datatype: &'static str,
    /// Whether it is a table calculation (computed down the table).
    pub table_calc: bool,
}

/// A data source: one or two logical tables, related on one key when two, with an optional
/// data source filter that excludes one member.
#[derive(Debug)]
pub struct DataSource {
    /// The data source's name.
    pub name: &'static str,
    /// Its caption.
    pub caption: &'static str,
    /// The extract's path inside the packaged workbook.
    pub extract: &'static str,
    /// The logical tables, the first the fact table.
    pub tables: &'static [&'static Table],
    /// The relationship's key fields (local names), when there are two tables.
    pub relationship: Option<(&'static str, &'static str)>,
    /// The collation declared in text columns' workbook metadata.
    pub text_collation: Option<&'static str>,
    /// A data source filter: the field (local name) and the member it excludes.
    pub exclude: Option<(&'static str, &'static str)>,
    /// The calculated fields.
    pub calcs: &'static [Calc],
}

impl DataSource {
    /// Every column with its local name (a name another table took first gets ` (<caption>)`),
    /// its table's index and its definition.
    fn columns(&self) -> Vec<(String, usize, &'static Col)> {
        let mut out: Vec<(String, usize, &'static Col)> = Vec::new();
        for (index, table) in self.tables.iter().enumerate() {
            for col in table.columns {
                let local = if out.iter().any(|(_, _, c)| c.name == col.name) {
                    format!("{} ({})", col.name, table.caption)
                } else {
                    col.name.to_owned()
                };
                out.push((local, index, col));
            }
        }
        out
    }

    /// The extract table (and, with several tables, the object id) of table `index`.
    fn object_id(&self, f: &Format, index: usize) -> String {
        let Some(table) = self.tables.get(index) else {
            return String::new();
        };
        if self.tables.len() == 1 {
            "Extract".to_owned()
        } else if f.is("object-ids", "plain") {
            table.caption.to_owned()
        } else {
            format!("{}_{:032X}", table.caption, index + 1)
        }
    }
}

/// A worksheet filter.
#[derive(Debug)]
pub enum Filter {
    /// The top `count` members of `field` ranked by `by`, descending.
    Top {
        /// The filtered field's column instance.
        field: &'static str,
        /// N.
        count: u32,
        /// The ranking aggregate.
        by: &'static str,
    },
    /// Keeps one member of `field`; `context` makes it a context filter.
    Member {
        /// The filtered field's column instance.
        field: &'static str,
        /// The member kept.
        member: &'static str,
        /// Whether it is a context filter.
        context: bool,
    },
    /// A relative-date filter on date column `column`: periods `first..=last` of `period`
    /// counted from `anchor` (today when `None`).
    Relative {
        /// The date column.
        column: &'static str,
        /// `day`, `week`, `month`, `quarter` or `year`.
        period: &'static str,
        /// The first period, relative to the anchor's.
        first: i32,
        /// The last period.
        last: i32,
        /// The anchor date, `YYYY-MM-DD`.
        anchor: Option<&'static str>,
        /// Whether dates after the anchor in the last period are kept.
        include_future: bool,
        /// Whether null dates are kept.
        include_null: bool,
    },
}

impl Filter {
    /// The column instance the filter names.
    fn field(&self, f: &Format) -> String {
        match self {
            Self::Top { field, .. } | Self::Member { field, .. } => (*field).to_owned(),
            Self::Relative { column, .. } => match f.get("relative-date-field") {
                "tmn:ok" => format!("tmn:{column}:ok"),
                _ => format!("none:{column}:qk"),
            },
        }
    }
}

/// A pane of a worksheet: the All card (no `id`) or one layer's, with the axis it draws.
#[derive(Debug)]
pub struct Pane {
    /// The pane's id; `None` for the All card.
    pub id: Option<u32>,
    /// The measure's column instance whose axis the pane draws.
    pub axis: Option<&'static str>,
    /// The axis' index on the shelf, for the second of a dual axis.
    pub y_index: Option<u32>,
    /// The mark type.
    pub mark: &'static str,
    /// Encodings: kind (`text`, `color`, `lod`) and column instance.
    pub encodings: &'static [(&'static str, &'static str)],
}

/// One pane on the All card with `mark` and `encodings`.
const fn pane(mark: &'static str, encodings: &'static [(&'static str, &'static str)]) -> [Pane; 1] {
    [Pane {
        id: None,
        axis: None,
        y_index: None,
        mark,
        encodings,
    }]
}

/// A worksheet of a sibling workbook.
#[derive(Debug)]
pub struct Worksheet {
    /// The worksheet's name.
    pub name: &'static str,
    /// The data source it reads.
    pub source: &'static DataSource,
    /// The Rows shelf: column instances joined by ` / ` (nesting) or ` + ` (layers).
    pub rows: &'static str,
    /// The Columns shelf, as `rows`.
    pub cols: &'static str,
    /// The panes.
    pub panes: &'static [Pane],
    /// The filters.
    pub filters: &'static [Filter],
    /// The second axis of a dual axis: the column instance the axis style folds.
    pub fold: Option<&'static str>,
    /// What its capture settles.
    pub verifies: &'static str,
    /// The constructs our planner blocks it by today; empty when it plans.
    pub blocks: &'static [&'static str],
}

/// A sibling workbook.
#[derive(Debug)]
pub struct Sibling {
    /// The workbook's file name.
    pub workbook: &'static str,
    /// The package JSON's file name.
    pub spec: &'static str,
    /// The dashboard showing every worksheet.
    pub dashboard: &'static str,
    /// The record that specifies it.
    pub record: &'static str,
    /// The data sources.
    pub sources: &'static [&'static DataSource],
    /// The worksheets, in order.
    pub sheets: &'static [Worksheet],
}

/// Every sibling workbook.
pub const SIBLINGS: &[&Sibling] = &[&RELATIONSHIPS, &LAYERS, &FILTERS, &DATES];

// ---------------------------------------------------------------------------------------------
// Relationships

const FACT: Table = Table {
    caption: "Fact",
    csv: "relationships-fact.csv",
    columns: &[dim("Key", "string"), measure("Amount", "integer")],
    rows: &[
        &[Some("A"), Some("1")],
        &[Some("A"), Some("2")],
        &[Some("B"), Some("4")],
        &[Some("b"), Some("8")],
        &[Some("C"), Some("16")],
        &[None, Some("32")],
        &[Some("D"), Some("64")],
        &[Some("A "), Some("128")],
    ],
};

const DIM_COLUMNS: &[Col] = &[
    dim("Key", "string"),
    dim("Name", "string"),
    measure("Weight", "integer"),
];

const DIM: Table = Table {
    caption: "Dim",
    csv: "relationships-dim.csv",
    columns: DIM_COLUMNS,
    rows: &[
        &[Some("A"), Some("Alpha"), Some("1")],
        &[Some("B"), Some("Beta"), Some("2")],
        &[Some("D"), Some("Delta"), Some("3")],
        &[Some("D"), Some("Delta2"), Some("4")],
        &[Some("E"), Some("Echo"), Some("5")],
    ],
};

const DIM_EMPTY: Table = Table {
    caption: "Dim",
    csv: "relationships-dim-empty.csv",
    columns: DIM_COLUMNS,
    rows: &[],
};

const RELATED: DataSource = DataSource {
    name: "federated.relationships",
    caption: "Relationships",
    extract: "Data/Extracts/relationships.hyper",
    tables: &[&FACT, &DIM],
    relationship: Some(("Key", "Key (Dim)")),
    text_collation: Some("LEN_RUS"),
    exclude: None,
    calcs: &[],
};

const RELATED_FILTERED: DataSource = DataSource {
    name: "federated.relationships_filtered",
    caption: "Relationships Filtered",
    extract: "Data/Extracts/relationships_filtered.hyper",
    exclude: Some(("Name", "Beta")),
    ..RELATED
};

const RELATED_EMPTY: DataSource = DataSource {
    name: "federated.relationships_empty",
    caption: "Relationships Empty Dim",
    extract: "Data/Extracts/relationships_empty.hyper",
    tables: &[&FACT, &DIM_EMPTY],
    calcs: &[Calc {
        name: "Calc_One",
        caption: "One",
        formula: "MIN(1)",
        datatype: "integer",
        table_calc: false,
    }],
    ..RELATED
};

const NAME_AMOUNT: [Pane; 1] = pane("Text", &[("text", "sum:Amount:qk")]);

const fn related(
    name: &'static str,
    source: &'static DataSource,
    rows: &'static str,
    panes: &'static [Pane],
    verifies: &'static str,
) -> Worksheet {
    Worksheet {
        name,
        source,
        rows,
        cols: "",
        panes,
        filters: &[],
        fold: None,
        verifies,
        blocks: &[],
    }
}

/// A worksheet that reads both tables but still blocks offline: a measure of the dimension
/// table, or a data source filter on it. The others plan across the relationship offline,
/// where missing key counts are assumed to pass. The staged statistics refuse them live:
/// the dimension key `D` is duplicated and `A ` ends in a space.
const fn across(sheet: Worksheet) -> Worksheet {
    Worksheet {
        blocks: &["multipleTables"],
        ..sheet
    }
}

/// Two logical tables related on a text key (`docs/spikes/data-model.md`, items 1 to 8). The
/// `Amount` values are powers of two, so each sum names the fact rows in it.
pub const RELATIONSHIPS: Sibling = Sibling {
    workbook: "Relationships.twb",
    spec: "relationships.json",
    dashboard: "Relationships",
    record: "docs/spikes/data-model.md, \"What a published workbook would have to show\"",
    sources: &[&RELATED, &RELATED_FILTERED, &RELATED_EMPTY],
    sheets: &[
        related(
            "Name and Amount",
            &RELATED,
            "none:Name:nk",
            &NAME_AMOUNT,
            "items 1, 2, 4 and 6: unmatched (`C`) and null fact keys, the duplicated `D`, keys \
             differing in case (`b`) or by a trailing space (`A `)",
        ),
        related(
            "Name alone",
            &RELATED,
            "none:Name:nk",
            &pane("Automatic", &[]),
            "item 3: whether `Echo`, which has no fact rows, shows",
        ),
        across(related(
            "Weight and Amount",
            &RELATED,
            "none:Name:nk",
            &pane(
                "Text",
                &[("text", "sum:Weight:qk"), ("text", "sum:Amount:qk")],
            ),
            "item 5: a measure of the dimension table beside a fact measure",
        )),
        related(
            "Amount total",
            &RELATED,
            "",
            &NAME_AMOUNT,
            "item 4: the total against the duplicated `D` (255 when each fact row counts once)",
        ),
        across(related(
            "Name and Amount filtered",
            &RELATED_FILTERED,
            "none:Name:nk",
            &NAME_AMOUNT,
            "item 7: a data source filter on the dimension table (`Name` is not `Beta`)",
        )),
        related(
            "Constant over an empty Dim",
            &RELATED_EMPTY,
            "",
            &pane("Text", &[("text", "usr:Calc_One:qk")]),
            "item 8: whether a worksheet of constants has a row when the dimension table is \
             empty",
        ),
        related(
            "Fact keys",
            &RELATED,
            "none:Key:nk",
            &NAME_AMOUNT,
            "item 6, the fact table alone: whether the extract keeps `A`, `A ` and `b` apart",
        ),
        related(
            "Dim keys",
            &RELATED,
            "none:Key (Dim):nk",
            &NAME_AMOUNT,
            "item 6 through the relationship: which fact rows each dimension key matches",
        ),
        related(
            "Fact key and Name",
            &RELATED,
            "none:Key:nk / none:Name:nk",
            &NAME_AMOUNT,
            "item 6 per fact key: the `Name` each fact key matches, if any",
        ),
    ],
};

// ---------------------------------------------------------------------------------------------
// Layers

const LAYER_TABLE: Table = Table {
    caption: "Layers",
    csv: "layers.csv",
    columns: &[
        dim("D", "date"),
        dim("C", "string"),
        measure("M", "real"),
        measure("N", "real"),
    ],
    rows: &[
        &[Some("2023-01-15"), Some("Red"), Some("1"), Some("10")],
        &[Some("2023-01-20"), Some("Blue"), Some("2"), Some("20")],
        &[Some("2023-03-10"), Some("Green"), Some("4"), Some("30")],
        &[Some("2023-07-04"), Some("Red"), Some("8"), Some("40")],
        &[Some("2023-11-30"), Some("Blue"), Some("16"), Some("50")],
        &[Some("2024-02-01"), Some("Red"), Some("32"), Some("60")],
        &[Some("2024-02-29"), Some("Green"), Some("64"), Some("70")],
        &[Some("2024-05-05"), Some("Blue"), Some("128"), Some("80")],
        &[Some("2024-05-06"), Some("Blue"), Some("256"), Some("90")],
        &[Some("2024-06-01"), None, Some("512"), Some("100")],
        &[Some("2024-12-31"), Some("Green"), Some("1024"), Some("110")],
        &[None, Some("Red"), Some("2048"), Some("120")],
    ],
};

const TEXT_ORDER_TABLE: Table = Table {
    caption: "Text Order",
    csv: "text-order.csv",
    columns: &[dim("Text", "string"), measure("Number", "integer")],
    rows: &[
        &[Some("coop"), Some("1")],
        &[Some("co-op"), Some("2")],
        &[Some("cop"), Some("3")],
        &[Some("Coop"), Some("4")],
        &[Some("a.b"), Some("5")],
        &[Some("a_b"), Some("6")],
        &[Some("-z"), Some("7")],
        &[Some("z"), Some("8")],
    ],
};

const LAYERS_SOURCE: DataSource = DataSource {
    name: "federated.layers",
    caption: "Layers",
    extract: "Data/Extracts/layers.hyper",
    tables: &[&LAYER_TABLE],
    relationship: None,
    text_collation: None,
    exclude: None,
    calcs: &[],
};

const TEXT_ORDER: DataSource = DataSource {
    name: "federated.text_order",
    caption: "Text Order",
    extract: "Data/Extracts/text_order.hyper",
    tables: &[&TEXT_ORDER_TABLE],
    calcs: &[Calc {
        name: "Calc_Index",
        caption: "Index",
        formula: "INDEX()",
        datatype: "integer",
        table_calc: true,
    }],
    ..LAYERS_SOURCE
};

/// The panes of `SUM(M)` twice on Rows: the All card and one per layer, each with
/// `encodings`; `first` replaces the first layer's.
const fn layer_panes(
    second: &'static str,
    all: &'static [(&'static str, &'static str)],
    first: &'static [(&'static str, &'static str)],
) -> [Pane; 3] {
    [
        Pane {
            id: None,
            axis: None,
            y_index: None,
            mark: "Automatic",
            encodings: all,
        },
        Pane {
            id: Some(1),
            axis: Some("sum:M:qk"),
            y_index: None,
            mark: "Automatic",
            encodings: first,
        },
        Pane {
            id: Some(2),
            axis: Some(second),
            y_index: Some(1),
            mark: "Automatic",
            encodings: all,
        },
    ]
}

const COLOR_C: &[(&str, &str)] = &[("color", "none:C:nk")];
const PLAIN: [Pane; 3] = layer_panes("sum:M:qk", &[], &[]);
const COLORED: [Pane; 3] = layer_panes("sum:M:qk", COLOR_C, COLOR_C);
const DETAIL_FIRST: [Pane; 3] = layer_panes("sum:M:qk", &[], &[("lod", "none:C:nk")]);
const M_AND_N: [Pane; 3] = layer_panes("sum:N:qk", &[], &[]);

const fn layer(
    name: &'static str,
    cols: &'static str,
    panes: &'static [Pane],
    fold: bool,
    verifies: &'static str,
) -> Worksheet {
    Worksheet {
        name,
        source: &LAYERS_SOURCE,
        rows: "sum:M:qk + sum:M:qk",
        cols,
        panes,
        filters: &[],
        fold: if fold { Some("sum:M:qk") } else { None },
        verifies,
        blocks: &[],
    }
}

/// The layer-copies trigger, L1 to L8, and the text order T1 (`docs/spikes/view-shape.md`).
/// `M` is powers of two, so each sum names its rows.
pub const LAYERS: Sibling = Sibling {
    workbook: "Layers.twb",
    spec: "layers.json",
    dashboard: "Layers",
    record: "docs/spikes/view-shape.md, \"A workbook to settle the layer-copies trigger\"",
    sources: &[&LAYERS_SOURCE, &TEXT_ORDER],
    sheets: &[
        Worksheet {
            rows: "sum:M:qk",
            ..layer(
                "L1",
                "yr:D:ok",
                &pane("Automatic", &[]),
                false,
                "the control: one layer, `YEAR(D)` discrete; each mark once",
            )
        },
        layer(
            "L2",
            "yr:D:ok",
            &PLAIN,
            true,
            "a dual axis, discrete header, nothing on the cards (as in the sample that shows \
             copies, without its continuous dimension)",
        ),
        layer(
            "L3",
            "tmn:D:qk",
            &COLORED,
            true,
            "a dual axis, continuous month, `C` on Color of the All card (as in the sample that \
             shows none)",
        ),
        layer(
            "L4",
            "tmn:D:qk",
            &PLAIN,
            true,
            "continuous header, nothing on the cards: with L5, which hypothesis holds",
        ),
        layer(
            "L5",
            "yr:D:ok",
            &COLORED,
            true,
            "discrete header, `C` on Color of the All card: with L4, which hypothesis holds",
        ),
        layer(
            "L6",
            "yr:D:ok",
            &PLAIN,
            false,
            "as L2 without the dual axis (two axes): whether a layer is a dual-axis layer or \
             any pane with its own card",
        ),
        layer(
            "L7",
            "yr:D:ok",
            &DETAIL_FIRST,
            true,
            "as L2 with `C` on Detail of the first layer only: a union over layers or over \
             distinct grains",
        ),
        Worksheet {
            rows: "sum:M:qk + sum:N:qk",
            fold: Some("sum:N:qk"),
            ..layer(
                "L8",
                "yr:D:ok",
                &M_AND_N,
                true,
                "as L2 with `SUM(N)` on the second axis: a dual axis of two measures under a \
                 discrete header alone",
            )
        },
        Worksheet {
            name: "T1",
            source: &TEXT_ORDER,
            rows: "none:Text:nk",
            cols: "",
            panes: &pane("Text", &[("text", "usr:Calc_Index:qk")]),
            filters: &[],
            fold: None,
            verifies: "Tableau's text order (punctuation, case) and whether `coop` and `Coop` \
                       stay apart, by `INDEX()` down the sorted text",
            blocks: &["tableCalcTextOrder:undeclared"],
        },
    ],
};

// ---------------------------------------------------------------------------------------------
// Filters

const FILTER_TABLE: Table = Table {
    caption: "Filters",
    csv: "filters.csv",
    columns: &[
        dim("Client", "string"),
        dim("Region", "string"),
        measure("Amount", "integer"),
        dim("D", "date"),
    ],
    rows: &[
        &[Some("Alpha"), Some("North"), Some("50"), Some("2024-03-15")],
        &[Some("Bravo"), Some("North"), Some("45"), Some("2024-03-14")],
        &[
            Some("Charlie"),
            Some("South"),
            Some("30"),
            Some("2024-03-01"),
        ],
        &[Some("Delta"), Some("North"), Some("30"), Some("2024-03-16")],
        &[Some("Echo"), Some("North"), Some("30"), Some("2024-01-31")],
        &[None, Some("South"), Some("25"), Some("2024-02-29")],
        &[
            Some("Foxtrot"),
            Some("South"),
            Some("20"),
            Some("2023-12-31"),
        ],
        &[Some("Golf"), Some("North"), Some("10"), Some("1990-06-30")],
        &[Some("Hotel"), Some("South"), Some("5"), Some("2999-01-01")],
        &[Some("Lima"), Some("South"), Some("4"), Some("2023-03-15")],
        &[Some("Kilo"), Some("North"), Some("3"), Some("2024-03-09")],
        &[Some("Juliet"), Some("South"), Some("2"), Some("2024-04-01")],
        &[Some("India"), Some("North"), Some("1"), None],
    ],
};

const FILTER_SOURCE: DataSource = DataSource {
    name: "federated.filters",
    caption: "Filters",
    extract: "Data/Extracts/filters.hyper",
    tables: &[&FILTER_TABLE],
    relationship: None,
    text_collation: None,
    exclude: None,
    calcs: &[],
};

const AUTOMATIC: [Pane; 1] = pane("Automatic", &[]);
const AMOUNT_TEXT: [Pane; 1] = pane("Text", &[("text", "sum:Amount:qk")]);

const TOP3: Filter = Filter::Top {
    field: "none:Client:nk",
    count: 3,
    by: "SUM([Amount])",
};

const fn top(name: &'static str, filters: &'static [Filter], verifies: &'static str) -> Worksheet {
    Worksheet {
        name,
        source: &FILTER_SOURCE,
        rows: "none:Client:nk",
        cols: "sum:Amount:qk",
        panes: &AUTOMATIC,
        filters,
        fold: None,
        verifies,
        blocks: &[],
    }
}

const fn relative(
    name: &'static str,
    filter: &'static [Filter],
    verifies: &'static str,
) -> Worksheet {
    Worksheet {
        name,
        source: &FILTER_SOURCE,
        rows: "none:D:ok",
        cols: "",
        panes: &AMOUNT_TEXT,
        filters: filter,
        fold: None,
        verifies,
        blocks: &[],
    }
}

/// Top N with ties at the cut, and relative-date filters (`docs/spikes/filters.md`).
pub const FILTERS: Sibling = Sibling {
    workbook: "Filters.twb",
    spec: "filters.json",
    dashboard: "Filters",
    record: "docs/spikes/filters.md, \"Top N (stage 3)\" and the ledger's `relativeDateFilter`",
    sources: &[&FILTER_SOURCE],
    sheets: &[
        top(
            "Top 3",
            &[TOP3],
            "the tie rule: `Charlie`, `Delta` and `Echo` tie at ranks 3 to 5 (the rule keeps \
             `Charlie` alone)",
        ),
        top(
            "Top 3 in a context",
            &[
                Filter::Member {
                    field: "none:Region:nk",
                    member: "North",
                    context: true,
                },
                TOP3,
            ],
            "ranking under a context filter: in `North`, `Delta` and `Echo` tie at rank 3 (the \
             rule keeps `Alpha`, `Bravo`, `Delta`)",
        ),
        top(
            "Top 3 then a dimension filter",
            &[
                Filter::Member {
                    field: "none:Region:nk",
                    member: "North",
                    context: false,
                },
                TOP3,
            ],
            "the stage rule: the top N ranks before a dimension filter (the rule keeps `Alpha` \
             and `Bravo`; ranking after it would keep `Delta` too)",
        ),
        relative(
            "Last 3 months to an anchor",
            &[Filter::Relative {
                column: "D",
                period: "month",
                first: -2,
                last: 0,
                anchor: Some("2024-03-15"),
                include_future: true,
                include_null: false,
            }],
            "months -2 to 0 of 15 March 2024, with the rest of March: 1 January to 31 March",
        ),
        relative(
            "This year to an anchor, no future",
            &[Filter::Relative {
                column: "D",
                period: "year",
                first: 0,
                last: 0,
                anchor: Some("2024-03-15"),
                include_future: false,
                include_null: false,
            }],
            "the anchor's year up to the anchor: whether 16 March is cut",
        ),
        relative(
            "Last 7 days to an anchor",
            &[Filter::Relative {
                column: "D",
                period: "day",
                first: -6,
                last: 0,
                anchor: Some("2024-03-15"),
                include_future: true,
                include_null: false,
            }],
            "days -6 to 0: 9 to 15 March 2024",
        ),
        relative(
            "Last 30 years to today, with nulls",
            &[Filter::Relative {
                column: "D",
                period: "year",
                first: -30,
                last: 0,
                anchor: None,
                include_future: false,
                include_null: true,
            }],
            "the anchor is the capture's today; `include-null` keeps the null date; 1990 and \
             2999 are cut",
        ),
        relative(
            "This week to an anchor",
            &[Filter::Relative {
                column: "D",
                period: "week",
                first: 0,
                last: 0,
                anchor: Some("2024-03-15"),
                include_future: true,
                include_null: false,
            }],
            "the week of Friday 15 March 2024 from the data source's first day of the week \
             (Sunday): 10 to 16 March, so 9 March is cut and 16 March kept",
        ),
        relative(
            "Last 2 quarters to an anchor",
            &[Filter::Relative {
                column: "D",
                period: "quarter",
                first: -1,
                last: 0,
                anchor: Some("2024-03-15"),
                include_future: true,
                include_null: false,
            }],
            "quarters -1 to 0 whole: 1 October 2023 to 31 March 2024, so 31 December 2023 is \
             kept and 1 April 2024 cut",
        ),
        relative(
            "Next month to an anchor",
            &[Filter::Relative {
                column: "D",
                period: "month",
                first: 1,
                last: 1,
                anchor: Some("2024-03-15"),
                include_future: true,
                include_null: false,
            }],
            "a period after the anchor's: April 2024 alone (1 April)",
        ),
    ],
};

// ---------------------------------------------------------------------------------------------
// Dates the semantic model cannot hold

/// Sentinel dates ("unknown" stored as a date) and the model's bounds, as a date and as a
/// date-time. The model holds 1899-12-30 to 9999-12-31; the derive step writes null for a value
/// before that (`docs/spikes/functions.md`, "Dates the engine refuses").
const SENTINEL_TABLE: Table = Table {
    caption: "Sentinels",
    csv: "sentinels.csv",
    columns: &[
        dim("Id", "integer"),
        dim("D", "date"),
        dim("T", "datetime"),
        measure("N", "integer"),
    ],
    rows: &[
        &[
            Some("1"),
            Some("0001-01-01"),
            Some("0001-01-01 00:00:00"),
            Some("1"),
        ],
        &[
            Some("2"),
            Some("1753-01-01"),
            Some("1753-01-01 00:00:00"),
            Some("2"),
        ],
        &[
            Some("3"),
            Some("1899-12-29"),
            Some("1899-12-29 23:59:59"),
            Some("4"),
        ],
        &[
            Some("4"),
            Some("1899-12-30"),
            Some("1899-12-30 00:00:00"),
            Some("8"),
        ],
        &[
            Some("5"),
            Some("1900-01-01"),
            Some("1900-01-01 12:00:00"),
            Some("16"),
        ],
        &[
            Some("6"),
            Some("2024-02-29"),
            Some("2024-02-29 08:30:00"),
            Some("32"),
        ],
        &[Some("7"), None, None, Some("64")],
        &[
            Some("8"),
            Some("9999-12-31"),
            Some("9999-12-31 23:59:59"),
            Some("128"),
        ],
    ],
};

const SENTINEL_SOURCE: DataSource = DataSource {
    name: "federated.sentinels",
    caption: "Sentinels",
    extract: "Data/Extracts/sentinels.hyper",
    tables: &[&SENTINEL_TABLE],
    relationship: None,
    text_collation: None,
    exclude: None,
    calcs: &[],
};

const N_TEXT: [Pane; 1] = pane("Text", &[("text", "sum:N:qk")]);

const fn sentinel(name: &'static str, rows: &'static str, verifies: &'static str) -> Worksheet {
    Worksheet {
        name,
        source: &SENTINEL_SOURCE,
        rows,
        cols: "",
        panes: &N_TEXT,
        filters: &[],
        fold: None,
        verifies,
        blocks: &[],
    }
}

/// Dates before 1899-12-30, which the semantic model refuses: what Tableau shows for them.
pub const DATES: Sibling = Sibling {
    workbook: "Dates.twb",
    spec: "dates.json",
    dashboard: "Dates",
    record: "docs/spikes/functions.md, \"Dates the engine refuses\"",
    sources: &[&SENTINEL_SOURCE],
    sheets: &[
        sentinel(
            "Sentinel values",
            "none:Id:ok / none:D:ok / none:T:ok",
            "that Tableau shows 0001-01-01, 1753-01-01 and 1899-12-29 as dates (the migrated \
             model holds null for them: G1 fails on rows 1 to 3 by design)",
        ),
        sentinel(
            "Sentinel years",
            "yr:D:ok",
            "the year of each: 1, 1753, 1899 (twice: 29 and 30 December), 1900, 2024, null, \
             9999",
        ),
    ],
};

// ---------------------------------------------------------------------------------------------
// Writing

/// An instance's derivation and type from its name, `<prefix>:<column>:<suffix>`.
fn instance_parts(instance: &str) -> (&'static str, &str, &'static str) {
    let (prefix, rest) = instance.split_once(':').unwrap_or(("none", instance));
    let (column, suffix) = rest.rsplit_once(':').unwrap_or((rest, "nk"));
    let derivation = match prefix {
        "sum" => "Sum",
        "yr" => "Year",
        "tmn" => "Month-Trunc",
        "usr" => "User",
        "min" => "Min",
        _ => "None",
    };
    let kind = match suffix {
        "qk" => "quantitative",
        "ok" => "ordinal",
        _ => "nominal",
    };
    (derivation, column, kind)
}

/// The column instances a shelf names, in order.
fn shelf_instances(shelf: &str) -> Vec<&str> {
    if shelf.is_empty() {
        return Vec::new();
    }
    shelf
        .split(" / ")
        .flat_map(|part| part.split(" + "))
        .collect()
}

/// A shelf with each instance qualified by the data source: one field bare, several in
/// parentheses.
fn shelf_text(ds: &str, shelf: &str) -> String {
    if shelf.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut fields = 0;
    for (i, nest) in shelf.split(" / ").enumerate() {
        if i > 0 {
            out.push_str(" / ");
        }
        for (j, layer) in nest.split(" + ").enumerate() {
            if j > 0 {
                out.push_str(" + ");
            }
            let _ = write!(out, "[{ds}].[{layer}]");
            fields += 1;
        }
    }
    if fields > 1 { format!("({out})") } else { out }
}

/// The column fields of formula text: each `[name]`.
fn formula_fields(formula: &str) -> Vec<&str> {
    formula
        .split('[')
        .skip(1)
        .filter_map(|s| s.split_once(']').map(|(name, _)| name))
        .collect()
}

fn column_tag(local: &str, col: &Col) -> String {
    let (role, kind) = if col.measure {
        ("measure", "quantitative")
    } else {
        let kind = match col.datatype {
            "string" | "boolean" => "nominal",
            _ => "ordinal",
        };
        ("dimension", kind)
    };
    let aggregation = if col.measure {
        format!("aggregation='{}' ", default_aggregation(col.datatype))
    } else {
        String::new()
    };
    format!(
        "column {aggregation}datatype='{}' name='[{}]' role='{role}' type='{kind}'",
        col.datatype,
        escape(local)
    )
}

fn calc_tag(x: &mut Xml, f: &Format, calc: &Calc) {
    x.open(&format!(
        "column caption='{}' datatype='{}' name='[{}]' role='measure' type='quantitative'",
        escape(calc.caption),
        calc.datatype,
        calc.name
    ));
    let calculation = format!(
        "calculation class='tableau' formula='{}'",
        escape(calc.formula)
    );
    if calc.table_calc && f.is("table-calc-placement", "both") {
        x.open(&calculation);
        table_calc(x, f);
        x.close("calculation");
    } else {
        x.empty(&calculation);
    }
    x.close("column");
}

/// A logical table's relation in the live connection.
fn live_relation(f: &Format, ds: &DataSource, index: usize, connection: &str) -> String {
    let Some(table) = ds.tables.get(index) else {
        return String::new();
    };
    if f.is("connection", "hyper") {
        let id = ds.object_id(f, index);
        format!(
            "relation connection='{connection}' name='{id}' table='[Extract].[{id}]' type='table'"
        )
    } else {
        format!(
            "relation connection='{connection}' name='{}' table='[{}#csv]' type='table'",
            table.csv,
            table.data_name()
        )
    }
}

/// The name a table's live relation has, which its live metadata records name as parent.
fn live_parent(f: &Format, ds: &DataSource, index: usize) -> String {
    if f.is("connection", "hyper") {
        ds.object_id(f, index)
    } else {
        ds.tables
            .get(index)
            .map_or_else(String::new, |t| t.csv.to_owned())
    }
}

fn metadata(x: &mut Xml, f: &Format, ds: &DataSource, extract: bool) {
    let columns = ds.columns();
    for (index, _) in ds.tables.iter().enumerate() {
        let parent = if extract {
            ds.object_id(f, index)
        } else {
            live_parent(f, ds, index)
        };
        for (ordinal, (local, _, col)) in columns.iter().filter(|c| c.1 == index).enumerate() {
            metadata_record(
                x,
                f,
                (col.name, local, &parent),
                ordinal,
                col.datatype,
                ds.text_collation,
            );
        }
    }
}

fn datasource(x: &mut Xml, f: &Format, ds: &DataSource) {
    let hyper = f.is("connection", "hyper");
    let short = ds.name.trim_start_matches("federated.");
    let connection = if hyper {
        format!("hyper.{short}")
    } else {
        format!("textscan.{short}")
    };
    x.open(&format!(
        "datasource caption='{}' inline='true' name='{}' version='{}'",
        escape(ds.caption),
        ds.name,
        f.get("version")
    ));
    x.open("connection class='federated'");
    if hyper {
        super::hyper_connection(x, &connection, ds.extract);
    } else {
        super::textscan_connection(x, &connection);
    }
    let several = ds.tables.len() > 1;
    if several {
        x.open("relation type='collection'");
    }
    for (index, table) in ds.tables.iter().enumerate() {
        let relation = live_relation(f, ds, index, &connection);
        if hyper {
            x.empty(&relation);
            continue;
        }
        x.open(&relation);
        x.open("columns character-set='UTF-8' header='yes' locale='en_US' separator=','");
        for (ordinal, col) in table.columns.iter().enumerate() {
            x.empty(&format!(
                "column datatype='{}' name='{}' ordinal='{ordinal}'",
                col.datatype, col.name
            ));
        }
        x.close("columns");
        x.close("relation");
    }
    if several {
        x.close("relation");
    }
    x.open("metadata-records");
    if !hyper {
        for table in ds.tables {
            capability_record(x, f, table.csv);
        }
    }
    metadata(x, f, ds, false);
    x.close("metadata-records");
    x.close("connection");
    x.empty("aliases enabled='yes'");
    let mut columns: Vec<(String, Option<&Calc>, Option<&Col>)> = ds
        .columns()
        .into_iter()
        .map(|(local, _, col)| (local, None, Some(col)))
        .chain(ds.calcs.iter().map(|c| (c.name.to_owned(), Some(c), None)))
        .collect();
    columns.sort_by(|a, b| a.0.cmp(&b.0));
    for (local, calc, col) in &columns {
        match (calc, col) {
            (Some(calc), _) => calc_tag(x, f, calc),
            (None, Some(col)) => x.empty(&column_tag(local, col)),
            (None, None) => {}
        }
    }
    if !hyper {
        x.open("extract count='-1' enabled='true' units='records'");
        x.open(&extract_connection(f, ds.extract));
        if several {
            x.open("relation type='collection'");
        }
        for index in 0..ds.tables.len() {
            let id = ds.object_id(f, index);
            x.empty(&format!(
                "relation name='{id}' table='[Extract].[{id}]' type='table'"
            ));
        }
        if several {
            x.close("relation");
        }
        x.open("metadata-records");
        metadata(x, f, ds, true);
        x.close("metadata-records");
        x.close("connection");
        x.close("extract");
    }
    if let Some((field, member)) = ds.exclude {
        x.open(&format!(
            "filter class='categorical' column='[{}]'",
            escape(field)
        ));
        x.open(
            "groupfilter function='except' user:ui-domain='database' \
             user:ui-enumeration='exclusive' user:ui-marker='enumerate'",
        );
        x.empty(&format!(
            "groupfilter function='level-members' level='[{}]'",
            escape(field)
        ));
        x.empty(&format!(
            "groupfilter function='member' level='[{}]' member='{}'",
            escape(field),
            escape(&format!("\"{member}\""))
        ));
        x.close("groupfilter");
        x.close("filter");
    }
    x.empty("layout dim-ordering='alphabetic' measure-ordering='alphabetic' show-structure='true'");
    if let Some((left, right)) = ds.relationship {
        object_graph(x, f, ds, &connection, (left, right));
    }
    x.close("datasource");
}

fn object_graph(x: &mut Xml, f: &Format, ds: &DataSource, connection: &str, keys: (&str, &str)) {
    x.open("object-graph");
    x.open("objects");
    for (index, table) in ds.tables.iter().enumerate() {
        let id = ds.object_id(f, index);
        x.open(&format!(
            "object caption='{}' id='{id}'",
            escape(table.caption)
        ));
        x.open("properties context=''");
        x.empty(&live_relation(f, ds, index, connection));
        x.close("properties");
        if !f.is("connection", "hyper") {
            x.open("properties context='extract'");
            x.empty(&format!(
                "relation name='{id}' table='[Extract].[{id}]' type='table'"
            ));
            x.close("properties");
        }
        x.close("object");
    }
    x.close("objects");
    x.open("relationships");
    x.open("relationship");
    x.open("expression op='='");
    x.empty(&format!("expression op='[{}]'", escape(keys.0)));
    x.empty(&format!("expression op='[{}]'", escape(keys.1)));
    x.close("expression");
    x.empty(&format!(
        "first-end-point object-id='{}'",
        ds.object_id(f, 0)
    ));
    x.empty(&format!(
        "second-end-point object-id='{}'",
        ds.object_id(f, 1)
    ));
    x.close("relationship");
    x.close("relationships");
    x.close("object-graph");
}

fn filter(x: &mut Xml, f: &Format, ds: &str, filter: &Filter) {
    let field = filter.field(f);
    match filter {
        Filter::Top { count, by, .. } => {
            x.open(&format!(
                "filter class='categorical' column='[{ds}].[{}]'",
                escape(&field)
            ));
            x.open(&format!(
                "groupfilter count='{count}' end='top' function='end' units='records' \
                 user:ui-marker='end' user:ui-top-by-field='true'"
            ));
            x.open(&format!(
                "groupfilter direction='DESC' expression='{}' function='order' \
                 user:ui-marker='order'",
                escape(by)
            ));
            x.empty(&format!(
                "groupfilter function='level-members' level='[{}]' \
                 user:ui-enumeration='all' user:ui-marker='enumerate'",
                escape(&field)
            ));
            x.close("groupfilter");
            x.close("groupfilter");
            x.close("filter");
        }
        Filter::Member {
            member, context, ..
        } => {
            let context = if *context { " context='true'" } else { "" };
            x.open(&format!(
                "filter class='categorical' column='[{ds}].[{}]'{context}",
                escape(&field)
            ));
            x.empty(&format!(
                "groupfilter function='member' level='[{}]' member='{}' \
                 user:ui-domain='database' user:ui-enumeration='inclusive' \
                 user:ui-marker='enumerate'",
                escape(&field),
                escape(&format!("\"{member}\""))
            ));
            x.close("filter");
        }
        Filter::Relative {
            period,
            first,
            last,
            anchor,
            include_future,
            include_null,
            ..
        } => {
            let anchor = anchor.map_or_else(String::new, |a| match f.get("relative-date-anchor") {
                "hash" => format!("anchor='#{a}#' "),
                "iso" => format!("anchor='{a}' "),
                _ => format!("period-anchor='#{a} 00:00:00#' "),
            });
            let period = match f.get("relative-date-period") {
                "v1" => format!("period-type='{period}'"),
                "both" => format!("period-type='{period}' period-type-v2='{period}'"),
                _ => format!("period-type-v2='{period}'"),
            };
            x.empty(&format!(
                "filter {anchor}class='relative-date' column='[{ds}].[{}]' \
                 first-period='{first}' include-future='{include_future}' \
                 include-null='{include_null}' last-period='{last}' {period}",
                escape(&field)
            ));
        }
    }
}

fn worksheet(x: &mut Xml, f: &Format, sheet: &Worksheet) {
    let ds = sheet.source;
    let name = ds.name;
    let mut instances: Vec<String> = Vec::new();
    let mut add = |instance: &str| {
        if !instance.is_empty() && !instances.iter().any(|i| i == instance) {
            instances.push(instance.to_owned());
        }
    };
    for instance in shelf_instances(sheet.rows)
        .into_iter()
        .chain(shelf_instances(sheet.cols))
    {
        add(instance);
    }
    for pane in sheet.panes {
        for (_, instance) in pane.encodings {
            add(instance);
        }
    }
    for flt in sheet.filters {
        add(&flt.field(f));
    }
    instances.sort();
    let mut columns: Vec<String> = instances
        .iter()
        .map(|i| instance_parts(i).1.to_owned())
        .collect();
    for flt in sheet.filters {
        if let Filter::Top { by, .. } = flt {
            columns.extend(formula_fields(by).into_iter().map(str::to_owned));
        }
    }
    columns.sort();
    columns.dedup();
    let all = ds.columns();

    x.open(&format!("worksheet name='{}'", escape(sheet.name)));
    x.open("table");
    x.open("view");
    x.open("datasources");
    x.empty(&format!(
        "datasource caption='{}' name='{name}'",
        escape(ds.caption)
    ));
    x.close("datasources");
    x.open(&format!("datasource-dependencies datasource='{name}'"));
    for column in &columns {
        if let Some(calc) = ds.calcs.iter().find(|c| c.name == column) {
            calc_tag(x, f, calc);
        } else if let Some((local, _, col)) = all.iter().find(|(l, _, _)| l == column) {
            x.empty(&column_tag(local, col));
        }
    }
    for instance in &instances {
        let (derivation, column, kind) = instance_parts(instance);
        let tag = format!(
            "column-instance column='[{}]' derivation='{derivation}' name='[{}]' pivot='key' \
             type='{kind}'",
            escape(column),
            escape(instance)
        );
        let table_calc_instance =
            derivation == "User" && ds.calcs.iter().any(|c| c.name == column && c.table_calc);
        if table_calc_instance {
            x.open(&tag);
            table_calc(x, f);
            x.close("column-instance");
        } else {
            x.empty(&tag);
        }
    }
    x.close("datasource-dependencies");
    for flt in sheet.filters {
        filter(x, f, name, flt);
    }
    if !sheet.filters.is_empty() {
        x.open("slices");
        for flt in sheet.filters {
            x.text("column", &format!("[{name}].[{}]", flt.field(f)));
        }
        x.close("slices");
    }
    x.empty("aggregation value='true'");
    x.close("view");
    match sheet.fold {
        Some(second) if f.is("dual-axis", "fold") => {
            x.open("style");
            x.open("style-rule element='axis'");
            x.empty(&format!(
                "encoding attr='space' class='0' field='[{name}].[{}]' \
                 field-type='quantitative' fold='true' scope='rows' type='space'",
                escape(second)
            ));
            x.close("style-rule");
            x.close("style");
        }
        _ => x.empty("style"),
    }
    x.open("panes");
    for pane in sheet.panes {
        let id = pane.id.map_or_else(String::new, |id| format!(" id='{id}'"));
        let axis = pane.axis.map_or_else(String::new, |a| {
            format!(" y-axis-name='[{name}].[{}]'", escape(a))
        });
        let index = pane
            .y_index
            .map_or_else(String::new, |i| format!(" y-index='{i}'"));
        x.open(&pane_tag(f, &format!("{id}{axis}{index}")));
        x.open("view");
        x.empty("breakdown value='auto'");
        x.close("view");
        x.empty(&format!("mark class='{}'", pane.mark));
        if !pane.encodings.is_empty() {
            x.open("encodings");
            for (kind, instance) in pane.encodings {
                x.empty(&format!("{kind} column='[{name}].[{}]'", escape(instance)));
            }
            x.close("encodings");
        }
        x.close("pane");
    }
    x.close("panes");
    x.text("rows", &shelf_text(name, sheet.rows));
    x.text("cols", &shelf_text(name, sheet.cols));
    x.close("table");
    x.close("worksheet");
}

/// The workbook document of `sibling`, with the format's guesses.
#[must_use]
pub fn workbook_xml(sibling: &Sibling, f: &Format) -> String {
    let mut x = super::workbook_open(f);
    x.open("datasources");
    for ds in sibling.sources {
        datasource(&mut x, f, ds);
    }
    x.close("datasources");
    x.open("worksheets");
    for sheet in sibling.sheets {
        worksheet(&mut x, f, sheet);
    }
    x.close("worksheets");
    let names: Vec<&str> = sibling.sheets.iter().map(|s| s.name).collect();
    super::dashboard_and_windows(&mut x, f, sibling.dashboard, &names);
    x.close("workbook");
    x.out
}

/// The distinct tables of `sibling`, in order of first use.
fn tables(sibling: &Sibling) -> Vec<&'static Table> {
    let mut out: Vec<&'static Table> = Vec::new();
    for ds in sibling.sources {
        for table in ds.tables {
            if !out.iter().any(|t| t.csv == table.csv) {
                out.push(table);
            }
        }
    }
    out
}

/// The package JSON of `sibling`, for `build_twbx.py`.
#[must_use]
pub fn spec_json(sibling: &Sibling, f: &Format) -> String {
    let tables = tables(sibling);
    let types: Vec<Vec<(&str, &str)>> = tables.iter().map(|t| t.column_types()).collect();
    let data: Vec<Data<'_>> = tables
        .iter()
        .zip(&types)
        .map(|(t, columns)| Data {
            name: t.data_name(),
            columns,
            rows: t.rows.to_vec(),
        })
        .collect();
    let extracts: Vec<PackageExtract<'_>> = sibling
        .sources
        .iter()
        .map(|ds| PackageExtract {
            datasource: ds.name,
            file: ds.extract,
            tables: ds
                .tables
                .iter()
                .enumerate()
                .map(|(i, t)| (ds.object_id(f, i), t.data_name()))
                .collect(),
        })
        .collect();
    let csvs: Vec<&str> = tables.iter().map(|t| t.csv).collect();
    package_json(sibling.workbook, f, &data, &extracts, &csvs)
}

/// The generated files of `sibling`: the workbook, each table's CSV and the package JSON.
#[must_use]
pub fn files(sibling: &Sibling, f: &Format) -> Vec<(&'static str, String)> {
    let mut out = vec![(sibling.workbook, workbook_xml(sibling, f))];
    for table in tables(sibling) {
        let types = table.column_types();
        out.push((table.csv, csv_of(&types, table.rows)));
    }
    out.push((sibling.spec, spec_json(sibling, f)));
    out
}

/// What each worksheet of `sibling` settles once captured, as a Markdown section.
#[must_use]
pub fn coverage_markdown(sibling: &Sibling) -> String {
    let mut out = format!(
        "## {}\n\nSpecified in {}.\n\n| Worksheet | Data source | Settles | Expected |\n\
         |---|---|---|---|\n",
        sibling.workbook, sibling.record
    );
    for sheet in sibling.sheets {
        let expected = if sheet.blocks.is_empty() {
            "plans".to_owned()
        } else {
            format!("blocks: `{}`", sheet.blocks.join("`, `"))
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} |",
            sheet.name, sheet.source.caption, sheet.verifies, expected
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_has_a_value_per_column() {
        for sibling in SIBLINGS {
            for table in tables(sibling) {
                for row in table.rows {
                    assert_eq!(row.len(), table.columns.len(), "{}", table.csv);
                }
            }
        }
    }

    #[test]
    fn a_column_another_table_named_first_takes_its_tables_caption() {
        let names: Vec<String> = RELATED.columns().into_iter().map(|c| c.0).collect();
        assert_eq!(names, ["Key", "Amount", "Key (Dim)", "Name", "Weight"]);
    }

    #[test]
    fn shelves_qualify_each_field() {
        assert_eq!(shelf_text("ds", "a:B:nk"), "[ds].[a:B:nk]");
        assert_eq!(
            shelf_text("ds", "a:B:nk / c:D:qk + c:D:qk"),
            "([ds].[a:B:nk] / [ds].[c:D:qk] + [ds].[c:D:qk])"
        );
    }
}
