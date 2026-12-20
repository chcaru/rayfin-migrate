#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! The rule for staged time stamps finer than the model keeps (`timeOffGrid`), on a variant of
//! `fixtures/view_shape.twb` whose `Sold On` is a date-time: worksheets that read it exactly
//! (grouped, aggregated, shifted by `DATEADD`), worksheets whose reads have an exact form on its
//! microseconds (a fixed range filter, a distinct count), and worksheets that read it only
//! through Spark (a minute truncation, an hour part) or not at all (a filter that keeps every
//! value), planned with the statistics program's count of its values off the model's grid; and
//! without the count, on a staged copy (`statistics:missing`) and offline.

use std::io::Cursor;

use rfm_ir::plan::{
    ColumnDefinition, DataPlan, ExprNode, FilterPredicate, Literal, ScalarType, WorksheetPlan,
};
use rfm_plan::{NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const SHAPE: &str = include_str!("fixtures/view_shape.twb");

/// One worksheet of the variant: `deps` its extra dependencies, `rows` and `cols` its shelves,
/// `filter` its filter, if any.
fn sheet(name: &str, deps: &str, filter: &str, rows: &str, cols: &str) -> String {
    format!(
        "
    <worksheet name='{name}'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column datatype='string' name='[Area]' role='dimension' type='nominal' />
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column datatype='datetime' name='[Sold On]' role='dimension' type='ordinal' />
            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
            {deps}
          </datasource-dependencies>
          {filter}
          <aggregation value='true' />
        </view>
        <style />
        <panes><pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane></panes>
        <rows>{rows}</rows>
        <cols>{cols}</cols>
      </table>
    </worksheet>"
    )
}

const AREA: &str = "[federated.shop].[none:Area:nk]";
const AMOUNT: &str = "[federated.shop].[sum:Amount:qk]";

/// The worksheets that read `Sold On` exactly, from the model.
const EXACT: [&str; 3] = ["By Time", "Latest", "Shifted"];
/// The worksheets whose every read of `Sold On` has an exact form on its microseconds.
const LIFTED: [&str; 2] = ["Recent", "Distinct"];
/// The worksheets that read it only through a value Spark computes, or not at all.
const SPARK: [&str; 3] = ["By Minute", "By Hour", "All Times"];

fn sheets() -> String {
    let exact = "<column-instance column='[Sold On]' derivation='None' name='[none:Sold On:qk]' pivot='key' type='quantitative' />";
    let calc = |name: &str, caption: &str, datatype: &str, formula: &str| {
        format!(
            "<column caption='{caption}' datatype='{datatype}' name='[{name}]' role='dimension' type='ordinal'>
              <calculation class='tableau' formula=\"{formula}\" />
            </column>
            <column-instance column='[{name}]' derivation='None' name='[none:{name}:ok]' pivot='key' type='ordinal' />"
        )
    };
    [
        sheet(
            "By Time",
            exact,
            "",
            "[federated.shop].[none:Sold On:qk]",
            AMOUNT,
        ),
        sheet(
            "Latest",
            "<column-instance column='[Sold On]' derivation='Max' name='[max:Sold On:qk]' pivot='key' type='quantitative' />",
            "",
            AREA,
            "[federated.shop].[max:Sold On:qk]",
        ),
        sheet(
            "Recent",
            exact,
            "<filter class='quantitative' column='[federated.shop].[none:Sold On:qk]' included-values='in-range'>
            <min>#2024-03-01 00:01:00#</min>
            <max>#2024-03-31 23:59:59#</max>
          </filter>
          <slices><column>[federated.shop].[none:Sold On:qk]</column></slices>",
            AREA,
            AMOUNT,
        ),
        sheet(
            "Distinct",
            "<column-instance column='[Sold On]' derivation='CountD' name='[ctd:Sold On:qk]' pivot='key' type='quantitative' />",
            "",
            AREA,
            "[federated.shop].[ctd:Sold On:qk]",
        ),
        sheet(
            "Shifted",
            &calc(
                "Calc_Shifted",
                "Shifted",
                "datetime",
                "DATEADD('hour', 1, [Sold On])",
            ),
            "",
            "[federated.shop].[none:Calc_Shifted:ok]",
            AMOUNT,
        ),
        sheet(
            "By Minute",
            &calc(
                "Calc_Minute",
                "Minute",
                "datetime",
                "DATETRUNC('minute', [Sold On])",
            ),
            "",
            "[federated.shop].[none:Calc_Minute:ok]",
            AMOUNT,
        ),
        sheet(
            "By Hour",
            &calc(
                "Calc_Hour",
                "Hour",
                "integer",
                "DATEPART('hour', [Sold On])",
            ),
            "",
            "[federated.shop].[none:Calc_Hour:ok]",
            AMOUNT,
        ),
        sheet(
            "All Times",
            exact,
            "<filter class='categorical' column='[federated.shop].[none:Sold On:qk]'>
            <groupfilter function='level-members' level='[none:Sold On:qk]' user:ui-enumeration='all' user:ui-marker='enumerate' />
          </filter>
          <slices><column>[federated.shop].[none:Sold On:qk]</column></slices>",
            AREA,
            AMOUNT,
        ),
    ]
    .concat()
}

/// The worksheets above with `Sold On`'s count of values off the model's grid, planned offline,
/// or on a staged copy whose statistics `command` computes.
fn planned(off_grid: Option<u64>, command: Option<&str>) -> Vec<WorksheetPlan> {
    data_plan(off_grid, command).worksheets
}

/// The plan of [`planned`]'s worksheets, with its designs.
fn data_plan(off_grid: Option<u64>, command: Option<&str>) -> DataPlan {
    data_plan_without(off_grid, command, &[])
}

/// [`data_plan`] of the workbook without the worksheets `omit`.
fn data_plan_without(off_grid: Option<u64>, command: Option<&str>, omit: &[&str]) -> DataPlan {
    let xml = SHAPE.replace("\r\n", "\n").replace(
        "<column datatype='date' name='[Sold On]'",
        "<column datatype='datetime' name='[Sold On]'",
    );
    let start = xml.find("<worksheets>").unwrap() + "<worksheets>".len();
    let names: Vec<&str> = EXACT
        .iter()
        .chain(&LIFTED)
        .chain(&SPARK)
        .copied()
        .filter(|n| !omit.contains(n))
        .collect();
    let mut worksheets = sheets();
    for name in omit {
        let start = worksheets
            .find(&format!("<worksheet name='{name}'>"))
            .unwrap();
        let end = start + worksheets[start..].find("</worksheet>").unwrap() + "</worksheet>".len();
        worksheets.replace_range(start..end, "");
    }
    let zones: String = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            format!(
                "\n          <zone h='10000' id='{}' name='{n}' w='100000' x='0' y='{}' />",
                i + 2,
                i * 10000
            )
        })
        .collect();
    let windows: String = names
        .iter()
        .map(|n| format!("\n    <window class='worksheet' hidden='true' name='{n}' />"))
        .collect();
    let xml = format!(
        "{}{}</worksheets>
  <dashboards>
    <dashboard name='Board'>
      <style />
      <size maxheight='800' maxwidth='1000' minheight='800' minwidth='1000' />
      <zones>
        <zone h='100000' id='1' type-v2='layout-basic' w='100000' x='0' y='0'>{zones}
        </zone>
      </zones>
    </dashboard>
  </dashboards>
  <windows>{windows}
    <window class='dashboard' name='Board' />
  </windows>
</workbook>
",
        &xml[..start],
        worksheets
    );
    let raw = read(Cursor::new(xml.as_bytes()), "Shape.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    if let Some(command) = command {
        names = names.on_staged_copy(command);
    }
    for source in names.sources.values_mut() {
        for field in source.fields.values_mut() {
            // The text columns' counts, so that `caseVariants` does not block on a staged copy.
            field.distinct_count = Some(4);
            field.case_folded_distinct_count = Some(4);
            if field.column == "Sold On" {
                field.off_grid_count = off_grid;
            }
        }
    }
    plan(&resolution.model, &names, &PlanOptions::default()).plan
}

fn blockers<'a>(sheets: &'a [WorksheetPlan], name: &str) -> Vec<&'a str> {
    sheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("{name} not planned"))
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect()
}

#[test]
fn a_time_stamp_on_the_grid_plans_every_worksheet() {
    for command in [None, Some("rayfin-migrate migrate statistics")] {
        let sheets = planned(Some(0), command);
        for name in EXACT.iter().chain(&LIFTED).chain(&SPARK) {
            assert!(
                blockers(&sheets, name).is_empty(),
                "{name}: {:?}",
                sheets.iter().find(|w| w.name == *name).unwrap().blockers
            );
        }
    }
    // The filter that keeps every value adds nothing to the query.
    let plan = data_plan(Some(0), None);
    let all = plan
        .worksheets
        .iter()
        .find(|w| w.name == "All Times")
        .unwrap();
    assert!(all.query.as_ref().unwrap().filters.is_empty());
    // Values on the grid are read on the copy: no microseconds column.
    assert!(!microseconds_in(&plan));
}

fn microseconds_in(plan: &DataPlan) -> bool {
    plan.designs
        .iter()
        .flat_map(|d| d.tables.iter().flat_map(|t| &t.columns))
        .any(|c| matches!(c.definition, ColumnDefinition::Microseconds { .. }))
}

/// The value one microsecond before a minute (`2024-03-01 00:00:59.999999`) is off the grid:
/// the model would show it as `00:01:00.000`, in the next minute. One such value refuses every
/// worksheet that reads the column exactly, and none that reads only what Spark computes.
#[test]
fn a_value_off_the_grid_refuses_an_exact_read_by_name() {
    let sheets = planned(Some(1), Some("rayfin-migrate migrate statistics"));
    for name in EXACT {
        assert_eq!(blockers(&sheets, name), vec!["timeOffGrid"], "{name}");
    }
    for name in LIFTED.iter().chain(&SPARK) {
        assert!(blockers(&sheets, name).is_empty(), "{name}");
    }
    let message = &sheets
        .iter()
        .find(|w| w.name == "By Time")
        .unwrap()
        .blockers[0]
        .message;
    assert!(
        message.contains("Sold On") && message.contains("holding 1 values"),
        "{message}"
    );
}

/// A fixed range filter and a distinct count of an off-grid stamp read its exact microseconds:
/// a hidden whole-number column Spark derives with `unix_micros`, the filter's bounds converted
/// at plan time (`2024-03-01 00:01:00` is 1,709,251,260 s after 1970-01-01), so that a value
/// one microsecond before the minute stays out of the range.
#[test]
fn a_fixed_filter_and_a_distinct_count_read_the_exact_microseconds() {
    let plan = data_plan(Some(1), Some("rayfin-migrate migrate statistics"));
    let micros: Vec<_> = plan
        .designs
        .iter()
        .flat_map(|d| d.tables.iter().flat_map(|t| &t.columns))
        .filter(|c| matches!(c.definition, ColumnDefinition::Microseconds { .. }))
        .collect();
    assert_eq!(micros.len(), 1, "{micros:?}");
    assert_eq!(micros[0].name, "Sold On (microseconds)");
    assert_eq!(micros[0].value_type, ScalarType::Integer);
    let query = |name: &str| {
        plan.worksheets
            .iter()
            .find(|w| w.name == name)
            .unwrap()
            .query
            .as_ref()
            .unwrap()
    };

    let recent = query("Recent");
    assert_eq!(recent.filters.len(), 1);
    assert_eq!(recent.filters[0].column.column, "Sold On (microseconds)");
    let FilterPredicate::Range { min, max, .. } = &recent.filters[0].predicate else {
        panic!("{:?}", recent.filters[0].predicate);
    };
    assert_eq!(
        (min.clone(), max.clone()),
        (
            Some(Literal::Integer {
                value: 1_709_251_260_000_000
            }),
            Some(Literal::Integer {
                value: 1_711_929_599_000_000
            })
        )
    );

    let distinct = query("Distinct");
    let mut counted = Vec::new();
    for m in &distinct.measures {
        rfm_plan::functions::visit(&m.expr, &mut |e| {
            if let ExprNode::Column { column } = &e.node {
                counted.push(column.column.clone());
            }
        });
    }
    assert_eq!(counted, vec!["Sold On (microseconds)"]);
    let dax = rfm_plan::dax::query(distinct).unwrap();
    assert!(
        dax.contains("DISTINCTCOUNTNOBLANK('Shop'[Sold On (microseconds)])"),
        "{dax}"
    );

    let sql: String = plan
        .designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).unwrap())
        .map(|t| t.sql)
        .collect();
    assert!(
        sql.contains("CAST(unix_micros(`sold_on`) AS BIGINT) AS `sold_on__us`"),
        "{sql}"
    );
}

/// A blocked worksheet reading an off-grid stamp is handed off with the stamp's microseconds
/// beside its copy: the finishing columns add both, hidden, when no planned worksheet has.
#[test]
fn a_hand_off_of_an_off_grid_stamp_names_its_microseconds() {
    let command = Some("rayfin-migrate migrate statistics");
    for omit in [&[][..], &LIFTED[..]] {
        let plan = data_plan_without(Some(1), command, omit);
        let reads = &plan
            .worksheets
            .iter()
            .find(|w| w.name == "By Time")
            .unwrap()
            .finishing
            .as_ref()
            .unwrap()
            .reads;
        let sold_on = reads.iter().find(|r| r.caption == "Sold On").unwrap();
        assert_eq!(
            sold_on.exact.as_ref().map(|c| c.column.as_str()),
            Some("Sold On (microseconds)"),
            "{omit:?}"
        );
        let micros: Vec<_> = plan
            .designs
            .iter()
            .flat_map(|d| d.tables.iter().flat_map(|t| &t.columns))
            .filter(|c| matches!(c.definition, ColumnDefinition::Microseconds { .. }))
            .map(|c| (c.name.as_str(), c.delta_name.as_str(), c.finishing))
            .collect();
        // Without the worksheets that read it exactly, only finishing adds it.
        let finishing = !omit.is_empty();
        assert_eq!(
            micros,
            vec![("Sold On (microseconds)", "sold_on__us", finishing)],
            "{omit:?}"
        );
    }
    // On the grid, the hand-off names the copy alone.
    let plan = data_plan_without(Some(0), command, &LIFTED);
    let w = plan
        .worksheets
        .iter()
        .find(|w| w.name == "By Time")
        .unwrap();
    assert!(
        w.finishing.is_none()
            || w.finishing
                .as_ref()
                .unwrap()
                .reads
                .iter()
                .all(|r| r.exact.is_none())
    );
    assert!(!microseconds_in(&plan));
}

#[test]
fn an_unknown_count_blocks_an_exact_read_on_a_staged_copy_and_nothing_offline() {
    let sheets = planned(None, Some("rayfin-migrate migrate statistics"));
    for name in EXACT.iter().chain(&LIFTED) {
        assert_eq!(
            blockers(&sheets, name),
            vec!["statistics:missing"],
            "{name}"
        );
    }
    for name in SPARK {
        assert!(blockers(&sheets, name).is_empty(), "{name}");
    }
    let message = &sheets.iter().find(|w| w.name == "Latest").unwrap().blockers[0].message;
    assert!(
        message.contains("Sold On") && message.contains("rayfin-migrate migrate statistics"),
        "{message}"
    );
    let offline = planned(None, None);
    for name in EXACT.iter().chain(&LIFTED).chain(&SPARK) {
        assert!(blockers(&offline, name).is_empty(), "{name}");
    }
}
