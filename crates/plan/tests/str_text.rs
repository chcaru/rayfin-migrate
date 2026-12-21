#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! `STR` of a real and of a date, on a variant of `fixtures/view_shape.twb`: each worksheet
//! groups one text calculation. A real column is planned by the staged copy's count of values
//! off each number of decimal places (`offScaleCounts`): whole, a few places, or refused; a
//! real whole by its form is planned offline. A date column is planned in a workbook of the
//! locale en_US and refused in another, and refused on a data source Tableau reads through a
//! live connection rather than a Hyper file, as a real is; a constant date, a date Tableau
//! computes and a date-time are refused. The other mappings that follow or assume Hyper's
//! results, or assume ICU's regular expressions (`DATEPARSE`, `INT` and `FLOAT` of text,
//! `DATENAME`, `PERCENTILE` and the `REGEXP_` functions) are refused on such a data source too.

use std::collections::BTreeSet;
use std::io::Cursor;

use rfm_ir::plan::DataPlan;
use rfm_ir::workbook::Workbook;
use rfm_plan::names::bound_asset;
use rfm_plan::{Clock, NameMap, PlanOptions, StagedTable, plan};
use rfm_tableau::{Limits, extract, read};

const SHAPE: &str = include_str!("fixtures/view_shape.twb");

/// The data source of the shape.
const SOURCE: &str = "federated.shop";

const HYPER_OBSERVED: &str =
    "the mapping follows Hyper's results, which were not observed on such a data source";
const HYPER_ASSUMED: &str =
    "the mapping assumes Hyper's results, which were not observed on any data source";
const ICU_DOCUMENTED: &str = "the mapping assumes ICU's regular expressions, as Tableau documents \
     for its extracts; Tableau's results were not observed on any data source";

/// The worksheets: a name and the formula of its one calculation, grouped, or shown as text
/// where it aggregates.
const SHEETS: [(&str, &str); 18] = [
    ("Amount Text", "STR([Amount])"),
    ("Amount Plus Text", "STR([Amount] + 1)"),
    (
        "Whole Choice Text",
        "STR(IF [Amount] > 0 THEN 2.0 ELSE NULL END)",
    ),
    ("Rounded Text", "STR(ROUND([Amount], 1))"),
    ("Sold Text", "STR([Sold On])"),
    ("Today Text", "STR(TODAY())"),
    ("Next Day Text", "STR(DATEADD('day', 1, [Sold On]))"),
    ("Now Text", "STR(NOW())"),
    ("Total Text", "STR(SUM([Amount]))"),
    (
        "Parsed Year Text",
        "STR(YEAR(DATEPARSE('yyyy-MM-dd', [Area])))",
    ),
    ("Area Number Text", "STR(INT([Area]))"),
    ("Area Real Number Text", "STR(INT(FLOAT([Area])))"),
    ("Area Match", "IIF(REGEXP_MATCH([Area], '[a-z]'), 'y', 'n')"),
    ("Area Extract", "REGEXP_EXTRACT([Area], '([a-z]+)')"),
    (
        "Area Extract Nth",
        "REGEXP_EXTRACT_NTH([Area], '([a-z])([a-z])?', 2)",
    ),
    ("Area Replace", "REGEXP_REPLACE([Area], '[0-9]', 'x')"),
    ("Month Name", "DATENAME('month', [Sold On])"),
    ("Amount Percentile", "PERCENTILE([Amount], 0.9)"),
];

fn worksheet(index: usize, name: &str, formula: &str) -> String {
    let formula = formula.replace('\'', "&apos;");
    let percentile = formula.contains("PERCENTILE(");
    let (role, derivation, prefix) = if formula.contains("SUM(") || percentile {
        ("measure", "User", "usr")
    } else {
        ("dimension", "None", "none")
    };
    // A percentile is a real; every other calculation here is text.
    let (datatype, kind, suffix) = if percentile {
        ("real", "quantitative", "qk")
    } else {
        ("string", "nominal", "nk")
    };
    let pill = format!("[federated.shop].[{prefix}:Calc_Text{index}:{suffix}]");
    let (rows, encodings) = if role == "measure" {
        (
            String::new(),
            format!("<encodings><text column='{pill}' /></encodings>"),
        )
    } else {
        (pill, String::new())
    };
    format!(
        "
    <worksheet name='{name}'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column caption='Text {index}' datatype='{datatype}' name='[Calc_Text{index}]' role='{role}' type='{kind}'>
              <calculation class='tableau' formula='{formula}' />
            </column>
            <column datatype='string' name='[Area]' role='dimension' semantic-role='[State].[Name]' type='nominal' />
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column datatype='date' name='[Sold On]' role='dimension' type='ordinal' />
            <column-instance column='[Calc_Text{index}]' derivation='{derivation}' name='[{prefix}:Calc_Text{index}:{suffix}]' pivot='key' type='{kind}' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes><pane><view><breakdown value='auto' /></view><mark class='Text' />{encodings}</pane></panes>
        <rows>{rows}</rows>
        <cols />
      </table>
    </worksheet>"
    )
}

/// The worksheets planned in a workbook of `locale` (none when `None`), with `Amount`'s
/// off-scale counts (`None`: not counted) on a staged copy when `command` is given.
fn planned(locale: Option<&str>, counts: Option<Vec<u64>>, command: Option<&str>) -> DataPlan {
    planned_typed(locale, counts, command, None)
}

/// As [`planned`], with `Amount` staged as `delta_type` when given.
fn planned_typed(
    locale: Option<&str>,
    counts: Option<Vec<u64>>,
    command: Option<&str>,
    delta_type: Option<&str>,
) -> DataPlan {
    plan_of(&shape(locale), |workbook| {
        let mut names = NameMap::synthetic(workbook);
        if let Some(command) = command {
            names = names.on_staged_copy(command);
        }
        for source in names.sources.values_mut() {
            for field in source.fields.values_mut() {
                if field.column == "Amount" {
                    field.off_scale_counts.clone_from(&counts);
                    if let Some(t) = delta_type {
                        t.clone_into(&mut field.delta_type);
                    }
                }
            }
        }
        names
    })
}

/// The text of the workbook: the shape with the worksheets, of `locale` when given.
fn shape(locale: Option<&str>) -> String {
    let xml = SHAPE
        .replace("\r\n", "\n")
        // `Sold On` staged as a date, as an extract of a date column stages it.
        .replace(
            "<local-type>datetime</local-type>",
            "<local-type>date</local-type>",
        );
    let start = xml.find("<worksheets>").unwrap() + "<worksheets>".len();
    let sheets: String = SHEETS
        .iter()
        .enumerate()
        .map(|(i, (name, formula))| worksheet(i, name, formula))
        .collect();
    let zones: String = SHEETS
        .iter()
        .enumerate()
        .map(|(i, (name, _))| {
            format!(
                "<zone h='10000' id='{}' name='{name}' w='100000' x='0' y='{}' />",
                i + 2,
                i * 10000
            )
        })
        .collect();
    let windows: String = SHEETS
        .iter()
        .map(|(name, _)| format!("<window class='worksheet' hidden='true' name='{name}' />"))
        .collect();
    let mut xml = format!(
        "{}{sheets}</worksheets>
  <dashboards>
    <dashboard name='Board'>
      <style />
      <size maxheight='800' maxwidth='1000' minheight='800' minwidth='1000' />
      <zones>
        <zone h='100000' id='1' type-v2='layout-basic' w='100000' x='0' y='0'>{zones}</zone>
      </zones>
    </dashboard>
  </dashboards>
  <windows>{windows}<window class='dashboard' name='Board' /></windows>
</workbook>
",
        &xml[..start]
    );
    if let Some(locale) = locale {
        xml = xml.replacen("<workbook ", &format!("<workbook locale='{locale}' "), 1);
    }
    xml
}

/// The workbook `xml` planned on the names `names` gives it.
fn plan_of(xml: &str, names: impl FnOnce(&Workbook) -> NameMap) -> DataPlan {
    let raw = read(Cursor::new(xml.as_bytes()), "Shape.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = names(&workbook);
    let options = PlanOptions {
        clock: Clock::parse_rfc3339("2024-03-15T10:20:30Z"),
        ..PlanOptions::default()
    };
    plan(&resolution.model, &names, &options).plan
}

/// The workbook `xml` with metadata records on its data source's own connection, naming the
/// columns a binding reads: a bound data source is read through that connection, never its
/// extract.
fn with_live_records(xml: &str) -> String {
    let relation = "table='[dbo].[Orders]' type='table' />";
    assert!(xml.contains(relation));
    let records: String = [
        ("Area", "string"),
        ("Channel", "string"),
        ("Amount", "real"),
        ("Sold On", "date"),
    ]
    .iter()
    .map(|(name, local_type)| {
        format!(
            "<metadata-record class='column'><remote-name>{name}</remote-name>\
             <local-name>[{name}]</local-name><parent-name>[Orders]</parent-name>\
             <local-type>{local_type}</local-type></metadata-record>"
        )
    })
    .collect();
    xml.replacen(
        relation,
        &format!("{relation}<metadata-records>{records}</metadata-records>"),
        1,
    )
}

/// The workbook `xml` without its extract.
fn without_extract(xml: &str) -> String {
    let start = xml.find("<extract ").unwrap();
    let end = xml.find("</extract>").unwrap() + "</extract>".len();
    format!("{}{}", &xml[..start], &xml[end..])
}

/// The worksheets planned in a bound run: the data source bound through its own connection to
/// a table of the Lakehouse that holds its columns, on a staged copy, in the workbook `edit`
/// makes of the shape (which has an enabled Hyper extract).
fn planned_bound(edit: impl FnOnce(&str) -> String) -> DataPlan {
    planned_bound_counted(edit, None)
}

/// As [`planned_bound`], with `Amount`'s off-scale counts (`None`: not counted).
fn planned_bound_counted(edit: impl FnOnce(&str) -> String, counts: Option<Vec<u64>>) -> DataPlan {
    let xml = edit(&with_live_records(&shape(None)));
    let table: StagedTable = serde_json::from_value(serde_json::json!({
        "asset": bound_asset(SOURCE), "schema": "dbo", "table": "Orders", "deltaTable": "orders",
        "columns": [
            // Counted without case variants, so a text computed from it is planned.
            {"name": "Area", "deltaName": "area", "deltaType": "string", "nullable": true,
             "distinctCount": 3, "caseFoldedDistinctCount": 3},
            {"name": "Channel", "deltaName": "channel", "deltaType": "string", "nullable": true},
            {"name": "Amount", "deltaName": "amount", "deltaType": "double", "nullable": true},
            {"name": "Sold On", "deltaName": "sold_on", "deltaType": "date", "nullable": true},
        ],
    }))
    .unwrap();
    plan_of(&xml, |workbook| {
        let bound = BTreeSet::from([SOURCE.to_owned()]);
        let mut names = NameMap::from_tables(workbook, &[table], &bound).on_staged_copy(COMMAND);
        let binding = names.sources.get_mut(SOURCE).unwrap();
        assert!(binding.problems.is_empty(), "{:?}", binding.problems);
        assert_eq!(binding.fields["[Sold On]"].delta_name, "sold_on");
        binding.fields.get_mut("[Amount]").unwrap().off_scale_counts = counts;
        names
    })
}

/// The workbook `xml` with its data source connected to its Hyper file directly: the extract's
/// connection in place of its own, and no extract.
fn connected_to_hyper_file(xml: &str) -> String {
    let own = xml.find("<connection class='federated'>").unwrap();
    let own_end = own + xml[own..].find("</connection>").unwrap() + "</connection>".len();
    let hyper = xml.find("<connection class='hyper'").unwrap();
    let hyper_end = hyper + xml[hyper..].find("</connection>").unwrap() + "</connection>".len();
    let hyper = xml[hyper..hyper_end].to_owned();
    without_extract(&format!("{}{hyper}{}", &xml[..own], &xml[own_end..]))
}

/// The workbook `xml` with its extract disabled.
fn disabled_extract(xml: &str) -> String {
    let enabled = "<extract count='-1' enabled='true'";
    assert!(xml.contains(enabled));
    xml.replacen(enabled, "<extract count='-1' enabled='false'", 1)
}

fn blockers<'a>(plan: &'a DataPlan, name: &str) -> Vec<&'a str> {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect()
}

fn message<'a>(plan: &'a DataPlan, name: &str) -> &'a str {
    &plan
        .worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap()
        .blockers[0]
        .message
}

fn derive_sql(plan: &DataPlan) -> String {
    plan.designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).unwrap())
        .map(|t| t.sql)
        .collect::<Vec<_>>()
        .join("\n")
}

const COMMAND: &str = "compute the statistics";

#[test]
fn a_real_column_is_planned_by_its_decimal_places() {
    // Whole: the integer form, which raises on a value that is not.
    let whole = planned(None, Some(vec![0, 0, 0, 0, 0]), Some(COMMAND));
    assert!(blockers(&whole, "Amount Text").is_empty());
    let sql = derive_sql(&whole);
    assert!(sql.contains("raise_error("), "{sql}");
    assert!(!sql.contains("`amount` AS DECIMAL(38, "), "{sql}");
    // Two places: the decimal of two places with its trailing zeros removed, which raises on a
    // value it does not hold exactly.
    let two = planned(None, Some(vec![7, 3, 0, 0, 0]), Some(COMMAND));
    assert!(blockers(&two, "Amount Text").is_empty());
    let sql = derive_sql(&two);
    for part in [
        "abs(`amount`) < 1e13",
        "try_cast(try_cast(`amount` AS DECIMAL(38, 2)) AS DOUBLE) = `amount`",
        "regexp_replace(CAST(try_cast(`amount` AS DECIMAL(38, 2)) AS STRING), '[.]?0+$', '')",
        "raise_error('STR of a real with more decimal places than its statistics counted')",
    ] {
        assert!(sql.contains(part), "{part} not in {sql}");
    }
    // Four places: the most counted.
    let four = planned(None, Some(vec![9, 9, 9, 9, 0]), Some(COMMAND));
    assert!(derive_sql(&four).contains("DECIMAL(38, 4)"));
    // More than four places, or too many digits: refused by name with the count.
    let many = planned(None, Some(vec![9, 9, 9, 9, 3]), Some(COMMAND));
    assert_eq!(blockers(&many, "Amount Text"), vec!["function:STR(real)"]);
    assert!(message(&many, "Amount Text").contains("holds 3 values"));
}

#[test]
fn a_real_column_without_counts_is_refused_by_why() {
    // On a staged copy without the counts: the statistics are missing, and named.
    let missing = planned(None, None, Some(COMMAND));
    assert_eq!(
        blockers(&missing, "Amount Text"),
        vec!["statistics:missing"]
    );
    assert!(message(&missing, "Amount Text").contains(COMMAND));
    // Offline nothing counts them.
    let offline = planned(None, None, None);
    assert_eq!(
        blockers(&offline, "Amount Text"),
        vec!["function:STR(real)"]
    );
    // Counted for doubles alone: a 32-bit float or a decimal is refused whatever the counts.
    for t in ["float", "decimal(18,2)"] {
        let other = planned_typed(None, Some(vec![0, 0, 0, 0, 0]), Some(COMMAND), Some(t));
        assert_eq!(
            blockers(&other, "Amount Text"),
            vec!["function:STR(real)"],
            "{t}"
        );
        assert!(message(&other, "Amount Text").contains(t), "{t}");
    }
}

#[test]
fn a_real_that_is_not_a_column_is_planned_only_when_whole_by_its_form() {
    for plan in [
        planned(None, None, None),
        planned(None, Some(vec![0, 0, 0, 0, 0]), Some(COMMAND)),
    ] {
        // A sum of a column and a literal is not a column the statistics count.
        assert_eq!(
            blockers(&plan, "Amount Plus Text"),
            vec!["function:STR(real)"]
        );
        assert_eq!(blockers(&plan, "Total Text"), vec!["function:STR(real)"]);
        // Every result whole or null: planned without statistics.
        assert!(blockers(&plan, "Whole Choice Text").is_empty());
    }
}

#[test]
fn a_date_column_is_planned_in_the_locale_en_us() {
    for locale in [None, Some("en_US")] {
        let plan = planned(locale, None, None);
        assert!(
            blockers(&plan, "Sold Text").is_empty(),
            "{locale:?} {:?}",
            plan.worksheets
                .iter()
                .find(|w| w.name == "Sold Text")
                .unwrap()
                .blockers
        );
        let sql = derive_sql(&plan);
        assert!(sql.contains("CAST(`sold_on` AS STRING)"), "{sql}");
        // Tableau computes TODAY() before the query and writes it in a format of its own.
        assert_eq!(
            blockers(&plan, "Today Text"),
            vec!["function:STR(constant date)"]
        );
        // Tableau's DATEADD gives a date-time; a date-time's text is not observed.
        assert_eq!(
            blockers(&plan, "Next Day Text"),
            vec!["function:STR(computed date)"]
        );
        assert_eq!(blockers(&plan, "Now Text"), vec!["function:STR(datetime)"]);
    }
    for locale in ["en_GB", "de_DE"] {
        let plan = planned(Some(locale), None, None);
        assert_eq!(
            blockers(&plan, "Sold Text"),
            vec!["function:STR(date, locale)"],
            "{locale}"
        );
        assert!(message(&plan, "Sold Text").contains(locale));
    }
}

/// The date column's text refused as following Hyper's results on a data source not read from
/// a Hyper file, and the other dates refused as on an extract.
fn assert_refused_as_live(plan: &DataPlan) {
    assert_eq!(
        blockers(plan, "Sold Text"),
        vec!["function:STR(date, live)"]
    );
    let text = message(plan, "Sold Text");
    assert!(text.contains(HYPER_OBSERVED), "{text}");
    assert_eq!(
        blockers(plan, "Today Text"),
        vec!["function:STR(constant date)"]
    );
}

/// A bound run binds a data source through its own connection, whether it has an extract or
/// not. Tableau's text of a date was observed only on data sources read from a Hyper file.
#[test]
fn a_bound_date_column_without_an_extract_is_refused() {
    assert_refused_as_live(&planned_bound(without_extract));
}

/// A disabled extract is not read: Tableau reads the data source through its connection.
#[test]
fn a_bound_date_column_with_a_disabled_extract_is_refused() {
    assert_refused_as_live(&planned_bound(disabled_extract));
}

#[test]
fn a_bound_date_column_with_an_enabled_hyper_extract_is_planned() {
    let plan = planned_bound(str::to_owned);
    assert_eq!(blockers(&plan, "Sold Text"), Vec::<&str>::new());
    let sql = derive_sql(&plan);
    assert!(sql.contains("CAST(`sold_on` AS STRING)"), "{sql}");
}

/// The worksheets whose text of a real is planned on a Hyper file: a real column whole or of
/// a few places by its counts, a real whole by its form, and a real rounded to 1 digit.
const REAL_TEXTS: [&str; 3] = ["Amount Text", "Whole Choice Text", "Rounded Text"];

/// Tableau's text of a real was observed only on data sources read from a Hyper file.
#[test]
fn a_bound_real_without_an_extract_is_refused() {
    for counts in [vec![0, 0, 0, 0, 0], vec![7, 3, 0, 0, 0]] {
        let live = planned_bound_counted(without_extract, Some(counts.clone()));
        let extract = planned_bound_counted(str::to_owned, Some(counts.clone()));
        for sheet in REAL_TEXTS {
            assert_eq!(
                blockers(&live, sheet),
                vec!["function:STR(real, live)"],
                "{sheet} {counts:?}"
            );
            let text = message(&live, sheet);
            assert!(text.contains(HYPER_OBSERVED), "{text}");
            assert_eq!(
                blockers(&extract, sheet),
                Vec::<&str>::new(),
                "{sheet} {counts:?}"
            );
        }
    }
}

/// `sheet` planned on the bound data source with its enabled Hyper extract, and refused as
/// `member` without it.
fn assert_refused_off_hyper(sheet: &str, member: &str, evidence: &str) {
    let live = planned_bound(without_extract);
    assert_eq!(blockers(&live, sheet), vec![member]);
    let text = message(&live, sheet);
    assert!(text.contains(evidence), "{text}");
    let extract = planned_bound(str::to_owned);
    assert_eq!(blockers(&extract, sheet), Vec::<&str>::new(), "{sheet}");
}

/// DATEPARSE's forms read the text as Hyper reads it.
#[test]
fn a_bound_date_parse_without_an_extract_is_refused() {
    assert_refused_off_hyper(
        "Parsed Year Text",
        "function:DATEPARSE(live)",
        HYPER_OBSERVED,
    );
}

/// INT of text's form reads the numeral and truncates it as Hyper does.
#[test]
fn a_bound_integer_of_text_without_an_extract_is_refused() {
    assert_refused_off_hyper(
        "Area Number Text",
        "function:INT(text, live)",
        HYPER_OBSERVED,
    );
}

/// FLOAT of text's form is assumed to read the numeral as INT of text's does.
#[test]
fn a_bound_real_of_text_without_an_extract_is_refused() {
    assert_refused_off_hyper(
        "Area Real Number Text",
        "function:FLOAT(text, live)",
        HYPER_ASSUMED,
    );
}

/// The `REGEXP_` forms assume ICU's regular expressions, as Tableau documents for its extracts;
/// on a live connection the database's own dialect decides the result.
#[test]
fn a_bound_regexp_match_without_an_extract_is_refused() {
    assert_refused_off_hyper("Area Match", "function:REGEXP_MATCH(live)", ICU_DOCUMENTED);
}

#[test]
fn a_bound_regexp_match_reports_the_literal_pattern_refusal_first() {
    let plan = planned_bound(|xml| {
        without_extract(xml).replacen(
            "REGEXP_MATCH([Area], &apos;[a-z]&apos;)",
            "REGEXP_MATCH([Area], [Area])",
            1,
        )
    });
    assert_eq!(
        blockers(&plan, "Area Match"),
        vec!["function:REGEXP_MATCH(a literal pattern)"]
    );
}

#[test]
fn a_bound_regexp_extract_without_an_extract_is_refused() {
    assert_refused_off_hyper(
        "Area Extract",
        "function:REGEXP_EXTRACT(live)",
        ICU_DOCUMENTED,
    );
}

#[test]
fn a_bound_regexp_extract_nth_without_an_extract_is_refused() {
    assert_refused_off_hyper(
        "Area Extract Nth",
        "function:REGEXP_EXTRACT_NTH(live)",
        ICU_DOCUMENTED,
    );
}

#[test]
fn a_bound_regexp_replace_without_an_extract_is_refused() {
    assert_refused_off_hyper(
        "Area Replace",
        "function:REGEXP_REPLACE(live)",
        ICU_DOCUMENTED,
    );
}

/// DATENAME's forms write the names Hyper is assumed to write.
#[test]
fn a_bound_date_name_without_an_extract_is_refused() {
    assert_refused_off_hyper("Month Name", "function:DATENAME(live)", HYPER_ASSUMED);
}

/// PERCENTILE's forms interpolate as Hyper is assumed to.
#[test]
fn a_bound_percentile_without_an_extract_is_refused() {
    assert_refused_off_hyper(
        "Amount Percentile",
        "function:PERCENTILE(live)",
        HYPER_ASSUMED,
    );
}

/// A staged or offline run binds only a data source Tableau reads from a Hyper file: through
/// its extract, or through its own connection to one. The date column is planned as before.
#[test]
fn a_staged_date_column_is_planned_as_before() {
    let xmls = [
        ("an extract", shape(None)),
        (
            "a connection to a Hyper file",
            connected_to_hyper_file(&shape(None)),
        ),
    ];
    for (case, xml) in &xmls {
        for command in [None, Some(COMMAND)] {
            let plan = plan_of(xml, |workbook| {
                let names = NameMap::synthetic(workbook);
                match command {
                    Some(command) => names.on_staged_copy(command),
                    None => names,
                }
            });
            assert_eq!(
                blockers(&plan, "Sold Text"),
                Vec::<&str>::new(),
                "{case}, {command:?}"
            );
            let sql = derive_sql(&plan);
            assert!(sql.contains("CAST(`sold_on` AS STRING)"), "{case}: {sql}");
        }
    }
}
