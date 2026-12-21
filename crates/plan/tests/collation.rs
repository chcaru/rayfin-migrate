#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! The rule for text whose values differ only in case (`caseVariants`), on a variant of
//! `fixtures/view_shape.twb`: `Area` grouped as it is, a text calculation over it grouped, and
//! a `FIXED` distinct count of it grouped (computed by Spark), its `MIN` and `MAX` and the
//! calculation's `MAX` as labels (through the rank column of the declared collation),
//! planned with the statistics program's counts of `Area`'s distinct values and distinct
//! lower-cased values, under the collation the workbook declares for it; and without the counts,
//! on a staged copy (`statistics:missing`) and offline.

use std::io::Cursor;

use rfm_ir::plan::{DataPlan, WorksheetPlan};
use rfm_plan::{NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const SHAPE: &str = include_str!("fixtures/view_shape.twb");

const SHEETS: &str = "
    <worksheet name='By Area'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column datatype='string' name='[Area]' role='dimension' type='nominal' />
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes><pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane></panes>
        <rows>[federated.shop].[none:Area:nk]</rows>
        <cols>[federated.shop].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
    <worksheet name='By Tagged Area'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column caption='Tagged' datatype='string' name='[Calc_Tagged]' role='dimension' type='nominal'>
              <calculation class='tableau' formula='[Area] + &quot;!&quot;' />
            </column>
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Calc_Tagged]' derivation='None' name='[none:Calc_Tagged:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes><pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane></panes>
        <rows>[federated.shop].[none:Calc_Tagged:nk]</rows>
        <cols>[federated.shop].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
    <worksheet name='By Channel'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column datatype='string' name='[Channel]' role='dimension' type='nominal' />
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes><pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane></panes>
        <rows>[federated.shop].[none:Channel:nk]</rows>
        <cols>[federated.shop].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
    <worksheet name='By Areas Per Channel'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column datatype='string' name='[Area]' role='dimension' type='nominal' />
            <column datatype='string' name='[Channel]' role='dimension' type='nominal' />
            <column caption='Areas' datatype='integer' name='[Calc_Areas]' role='dimension' type='ordinal'>
              <calculation class='tableau' formula='{FIXED [Channel] : COUNTD([Area])}' />
            </column>
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Calc_Areas]' derivation='None' name='[none:Calc_Areas:ok]' pivot='key' type='ordinal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes><pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane></panes>
        <rows>[federated.shop].[none:Calc_Areas:ok]</rows>
        <cols>[federated.shop].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
    <worksheet name='Area Range'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column datatype='string' name='[Area]' role='dimension' type='nominal' />
            <column datatype='string' name='[Channel]' role='dimension' type='nominal' />
            <column-instance column='[Area]' derivation='Max' name='[max:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Area]' derivation='Min' name='[min:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' pivot='key' type='nominal' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view><breakdown value='auto' /></view>
            <mark class='Text' />
            <encodings>
              <text column='[federated.shop].[min:Area:nk]' />
              <text column='[federated.shop].[max:Area:nk]' />
            </encodings>
          </pane>
        </panes>
        <rows>[federated.shop].[none:Channel:nk]</rows>
        <cols />
      </table>
    </worksheet>
    <worksheet name='Last Tagged Area'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column caption='Tagged' datatype='string' name='[Calc_Tagged]' role='dimension' type='nominal'>
              <calculation class='tableau' formula='[Area] + &quot;!&quot;' />
            </column>
            <column datatype='string' name='[Channel]' role='dimension' type='nominal' />
            <column-instance column='[Calc_Tagged]' derivation='Max' name='[max:Calc_Tagged:nk]' pivot='key' type='nominal' />
            <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' pivot='key' type='nominal' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view><breakdown value='auto' /></view>
            <mark class='Text' />
            <encodings><text column='[federated.shop].[max:Calc_Tagged:nk]' /></encodings>
          </pane>
        </panes>
        <rows>[federated.shop].[none:Channel:nk]</rows>
        <cols />
      </table>
    </worksheet>
    <worksheet name='Area By Channel'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column datatype='string' name='[Area]' role='dimension' type='nominal' />
            <column datatype='string' name='[Channel]' role='dimension' type='nominal' />
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes><pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane></panes>
        <rows>([federated.shop].[none:Channel:nk] / [federated.shop].[none:Area:nk])</rows>
        <cols>[federated.shop].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
    <worksheet name='Filtered By Area'>
      <table>
        <view>
          <datasources><datasource caption='Shop' name='federated.shop' /></datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column datatype='string' name='[Area]' role='dimension' type='nominal' />
            <column datatype='string' name='[Channel]' role='dimension' type='nominal' />
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <filter class='categorical' column='[federated.shop].[none:Area:nk]'>
            <groupfilter function='member' level='[none:Area:nk]' member='&quot;North&quot;' />
          </filter>
          <aggregation value='true' />
        </view>
        <style />
        <panes><pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane></panes>
        <rows>[federated.shop].[none:Channel:nk]</rows>
        <cols>[federated.shop].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
  ";

/// The worksheets above, with `Area` under `collation` (none when `None`) and the counts of it:
/// `distinct` values, `folded` after lower-casing; planned offline.
fn planned(
    collation: Option<&str>,
    distinct: Option<u64>,
    folded: Option<u64>,
) -> Vec<WorksheetPlan> {
    planned_on(collation, distinct, folded, None)
}

/// As [`planned`], on a staged copy whose statistics `command` computes, when given.
fn planned_on(
    collation: Option<&str>,
    distinct: Option<u64>,
    folded: Option<u64>,
    command: Option<&str>,
) -> Vec<WorksheetPlan> {
    planned_plan(collation, distinct, folded, command).worksheets
}

/// The plan [`planned_on`] gives the worksheets of.
fn planned_plan(
    collation: Option<&str>,
    distinct: Option<u64>,
    folded: Option<u64>,
    command: Option<&str>,
) -> DataPlan {
    planned_counted(collation, distinct, folded, None, command)
}

/// As [`planned_plan`], with `Area`'s count of distinct values outside printable ASCII.
fn planned_counted(
    collation: Option<&str>,
    distinct: Option<u64>,
    folded: Option<u64>,
    non_ascii: Option<u64>,
    command: Option<&str>,
) -> DataPlan {
    let xml = SHAPE.replace("\r\n", "\n");
    let start = xml.find("<worksheets>").unwrap() + "<worksheets>".len();
    let mut xml = format!(
        "{}{SHEETS}</worksheets>
  <dashboards>
    <dashboard name='Board'>
      <style />
      <size maxheight='800' maxwidth='1000' minheight='800' minwidth='1000' />
      <zones>
        <zone h='100000' id='1' type-v2='layout-basic' w='100000' x='0' y='0'>
          <zone h='30000' id='2' name='By Area' w='100000' x='0' y='0' />
          <zone h='30000' id='3' name='By Tagged Area' w='100000' x='0' y='30000' />
          <zone h='30000' id='4' name='By Channel' w='100000' x='0' y='60000' />
          <zone h='10000' id='5' name='By Areas Per Channel' w='100000' x='0' y='90000' />
          <zone h='5000' id='6' name='Area Range' w='50000' x='0' y='95000' />
          <zone h='5000' id='7' name='Last Tagged Area' w='50000' x='50000' y='95000' />
          <zone h='2500' id='8' name='Area By Channel' w='50000' x='0' y='97500' />
          <zone h='2500' id='9' name='Filtered By Area' w='50000' x='50000' y='97500' />
        </zone>
      </zones>
    </dashboard>
  </dashboards>
  <windows>
    <window class='worksheet' hidden='true' name='By Area' />
    <window class='worksheet' hidden='true' name='By Tagged Area' />
    <window class='worksheet' hidden='true' name='By Channel' />
    <window class='worksheet' hidden='true' name='By Areas Per Channel' />
    <window class='worksheet' hidden='true' name='Area Range' />
    <window class='worksheet' hidden='true' name='Last Tagged Area' />
    <window class='worksheet' hidden='true' name='Area By Channel' />
    <window class='worksheet' hidden='true' name='Filtered By Area' />
    <window class='dashboard' name='Board' />
  </windows>
</workbook>
",
        &xml[..start]
    );
    if let Some(name) = collation {
        xml = xml.replacen(
            "<remote-name>Area</remote-name>",
            &format!("<remote-name>Area</remote-name>\n              <collation flag='0' name='{name}' />"),
            1,
        );
    }
    let raw = read(Cursor::new(xml.as_bytes()), "Shape.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    if let Some(command) = command {
        names = names.on_staged_copy(command);
    }
    for source in names.sources.values_mut() {
        for field in source.fields.values_mut() {
            if field.column == "Area" {
                field.distinct_count = distinct;
                field.case_folded_distinct_count = folded;
                field.non_ascii_count = non_ascii;
            } else if field.column == "Channel" {
                field.distinct_count = Some(4);
                field.case_folded_distinct_count = Some(4);
            }
        }
    }
    plan(&resolution.model, &names, &PlanOptions::default()).plan
}

fn blockers<'a>(sheets: &'a [WorksheetPlan], name: &str) -> Vec<&'a str> {
    sheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| {
            panic!(
                "{name} not in {:?}",
                sheets.iter().map(|w| &w.name).collect::<Vec<_>>()
            )
        })
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect()
}

#[test]
fn variants_under_a_case_sensitive_collation_block_a_copy_and_a_derived_text_column() {
    for collation in [Some("LROOT"), Some("LEN_RUS"), None, Some("unknown")] {
        let sheets = planned(collation, Some(310), Some(309));
        assert_eq!(
            blockers(&sheets, "By Area"),
            vec!["caseVariants"],
            "{collation:?}"
        );
        assert_eq!(
            blockers(&sheets, "By Tagged Area"),
            vec!["caseVariants"],
            "{collation:?}"
        );
        // A column without variants is not touched by another column's.
        assert!(blockers(&sheets, "By Channel").is_empty(), "{collation:?}");
        let message = &sheets
            .iter()
            .find(|w| w.name == "By Area")
            .unwrap()
            .blockers[0]
            .message;
        assert!(
            message.contains("Area") && message.contains("merges"),
            "{message}"
        );
    }
}

#[test]
fn variants_under_a_case_insensitive_collation_block_where_the_text_is_shown() {
    let sheets = planned(Some("LEN_RUS_S2"), Some(310), Some(309));
    // The model groups as Tableau does, one member per case-folded value, but shows one
    // spelling of it where Tableau shows each mark's own.
    for sheet in ["By Area", "Area By Channel", "Area Range"] {
        assert_eq!(blockers(&sheets, sheet), vec!["caseVariants"], "{sheet}");
    }
    let message = &sheets
        .iter()
        .find(|w| w.name == "Area By Channel")
        .unwrap()
        .blockers[0]
        .message;
    assert!(
        message.contains("Area") && message.contains("spelling") && message.contains("LEN_RUS_S2"),
        "{message}"
    );
    // The derive step would keep `abc!` and `ABC!` apart.
    assert_eq!(blockers(&sheets, "By Tagged Area"), vec!["caseVariants"]);
    // A filter of literals matches every spelling of a member in the model, as in Tableau.
    assert!(blockers(&sheets, "Filtered By Area").is_empty());
    let filtered = sheets
        .iter()
        .find(|w| w.name == "Filtered By Area")
        .and_then(|w| w.query.as_ref())
        .unwrap();
    assert!(
        filtered.filters.iter().any(|f| f.column.column == "Area")
            && filtered.result.iter().all(|r| r.name != "Area"),
        "{filtered:?}"
    );
    // Without variants, nothing differs.
    let none = planned(Some("LEN_RUS_S2"), Some(309), Some(309));
    for sheet in [
        "By Area",
        "Area By Channel",
        "Area Range",
        "Filtered By Area",
    ] {
        assert!(blockers(&none, sheet).is_empty(), "{sheet}");
    }
}

#[test]
fn no_variants_or_no_counts_block_nothing() {
    for collation in [Some("LROOT"), Some("LEN_RUS_S2"), None] {
        for (distinct, folded) in [(Some(309), Some(309)), (None, None), (Some(310), None)] {
            let sheets = planned(collation, distinct, folded);
            for sheet in ["By Area", "By Tagged Area", "By Channel"] {
                assert!(
                    blockers(&sheets, sheet).is_empty(),
                    "{collation:?} {distinct:?} {folded:?} {sheet}"
                );
            }
        }
    }
}

#[test]
fn on_a_staged_copy_unknown_is_not_no_variants() {
    let command = "compute the statistics";
    for collation in [Some("LROOT"), None] {
        let sheets = planned_on(collation, Some(310), None, Some(command));
        assert_eq!(blockers(&sheets, "By Area"), vec!["statistics:missing"]);
        assert_eq!(
            blockers(&sheets, "By Tagged Area"),
            vec!["statistics:missing"]
        );
        // `Channel` is counted: it needs nothing.
        assert!(blockers(&sheets, "By Channel").is_empty());
        let message = &sheets
            .iter()
            .find(|w| w.name == "By Area")
            .unwrap()
            .blockers[0]
            .message;
        assert!(
            message.contains("Area") && message.contains(command),
            "{message}"
        );
    }
    // A copy the rule would leave alone whatever the counts needs no statistics: under a
    // collation that ignores case, one the worksheet only filters on; one it shows does.
    let sheets = planned_on(Some("LEN_RUS_S2"), Some(310), None, Some(command));
    assert!(blockers(&sheets, "Filtered By Area").is_empty());
    assert_eq!(blockers(&sheets, "By Area"), vec!["statistics:missing"]);
    assert_eq!(
        blockers(&sheets, "By Tagged Area"),
        vec!["statistics:missing"]
    );
    // Counted, the rule decides as offline.
    let counted = planned_on(Some("LROOT"), Some(310), Some(310), Some(command));
    assert!(blockers(&counted, "By Area").is_empty());
    let counted = planned_on(Some("LROOT"), Some(310), Some(309), Some(command));
    assert_eq!(blockers(&counted, "By Area"), vec!["caseVariants"]);
}

/// The derive step's queries, planned as [`planned`] does.
fn derive_sql(collation: Option<&str>, distinct: Option<u64>, folded: Option<u64>) -> Vec<String> {
    planned_plan(collation, distinct, folded, None)
        .designs
        .iter()
        .flat_map(|d| rfm_plan::sql::derive_sql(d).unwrap())
        .map(|t| t.sql)
        .collect()
}

#[test]
fn a_distinct_count_of_text_is_computed_by_spark_where_its_collation_keeps_case_apart() {
    // Spark's set of values compares exactly, as these collations do, variants or not.
    for collation in [Some("LROOT"), Some("LEN_RUS"), Some("binary"), None] {
        for (distinct, folded) in [(Some(310), Some(309)), (Some(309), Some(309)), (None, None)] {
            let sheets = planned(collation, distinct, folded);
            assert!(
                blockers(&sheets, "By Areas Per Channel").is_empty(),
                "{collation:?} {distinct:?} {folded:?}: {:?}",
                blockers(&sheets, "By Areas Per Channel")
            );
        }
    }
    let sql = derive_sql(Some("LEN_RUS"), Some(310), Some(309));
    assert!(
        sql.iter().any(|s| s
            .contains("CAST(size(collect_set(`area`) OVER (PARTITION BY `channel`)) AS BIGINT)")),
        "{sql:#?}"
    );
}

#[test]
fn a_distinct_count_of_text_under_a_collation_that_ignores_case_needs_no_variants() {
    // `abc` and `ABC` are one value to Tableau and two to Spark.
    for collation in ["LEN_RUS_S2", "unknown"] {
        let sheets = planned(Some(collation), Some(310), Some(309));
        assert_eq!(
            blockers(&sheets, "By Areas Per Channel"),
            vec!["caseVariants"],
            "{collation}"
        );
        let sheets = planned(Some(collation), Some(309), Some(309));
        assert!(
            blockers(&sheets, "By Areas Per Channel").is_empty(),
            "{collation}"
        );
        let sheets = planned_on(Some(collation), Some(310), None, Some("count them"));
        assert_eq!(
            blockers(&sheets, "By Areas Per Channel"),
            vec!["statistics:missing"],
            "{collation}"
        );
    }
}

#[test]
fn a_collation_that_ignores_accents_blocks_whatever_the_counts() {
    // `é` and `e` are one value to Tableau, two to Spark and to the model, and without a count
    // of values outside printable ASCII nothing says the column has none.
    for (distinct, folded) in [(Some(309), Some(309)), (None, None)] {
        let sheets = planned(Some("LES_RES_S1"), distinct, folded);
        for sheet in ["By Area", "By Tagged Area", "By Areas Per Channel"] {
            assert_eq!(
                blockers(&sheets, sheet),
                vec!["collation:accentInsensitive"],
                "{sheet} {distinct:?}"
            );
        }
        assert!(blockers(&sheets, "By Channel").is_empty());
        let message = &sheets
            .iter()
            .find(|w| w.name == "By Areas Per Channel")
            .unwrap()
            .blockers[0]
            .message;
        assert!(
            message.contains("LES_RES_S1") && message.contains("accents"),
            "{message}"
        );
    }
}

fn unread_primary_collation_blocks_a_copy(collation: &str, expected_message: Option<&str>) {
    let offline = planned(Some(collation), None, None);
    let staged = planned_counted(
        Some(collation),
        Some(309),
        Some(309),
        Some(3),
        Some("compute the statistics"),
    );
    assert_eq!(
        [
            blockers(&offline, "By Area"),
            blockers(&staged.worksheets, "By Area"),
        ],
        [
            vec!["collation:accentInsensitive"],
            vec!["collation:accentInsensitive"],
        ],
        "{collation}: offline and staged copy"
    );
    if let Some(expected_message) = expected_message {
        let sheet = offline.iter().find(|w| w.name == "By Area").unwrap();
        assert_eq!(sheet.blockers[0].message, expected_message);
    }
}

#[test]
fn unread_collation_with_s1_and_an_alternate_option_blocks_a_copy() {
    unread_primary_collation_blocks_a_copy(
        "LEN_S1_AS",
        Some(
            "Area is compared by the collation LEN_S1_AS, which may count letters that \
             differ only in accents as one (the planner read only its S1 token, ICU's \
             primary strength), and the model's engine keeps them apart",
        ),
    );
}

#[test]
fn unread_collation_with_s1_and_an_unknown_option_blocks_a_copy() {
    unread_primary_collation_blocks_a_copy("LEN_S1_WO", None);
}

#[test]
fn unread_collation_without_an_s1_token_still_plans_a_copy() {
    for collation in ["HO_LJA", "LEN_S12_WO"] {
        let staged = planned_counted(
            Some(collation),
            Some(309),
            Some(309),
            Some(3),
            Some("compute the statistics"),
        );
        let sheet = staged
            .worksheets
            .iter()
            .find(|w| w.name == "By Area")
            .unwrap();
        assert!(sheet.query.is_some(), "{collation}: {:?}", sheet.blockers);
    }
}

#[test]
fn a_collation_that_ignores_accents_over_plain_ascii_is_its_case_rule() {
    let sheets = |collation, distinct, folded, non_ascii, command| {
        planned_counted(Some(collation), distinct, folded, non_ascii, command).worksheets
    };
    let checked = ["By Area", "By Tagged Area", "By Areas Per Channel"];
    // No value outside printable ASCII and no case variants: every engine agrees.
    let plain = sheets("LES_RES_S1", Some(309), Some(309), Some(0), None);
    for sheet in checked {
        assert!(blockers(&plain, sheet).is_empty(), "{sheet}");
    }
    // Case variants: as under `S2`, a copy the worksheet shows blocks, as does what Spark computes.
    let variants = sheets("LES_RES_S1", Some(310), Some(309), Some(0), None);
    for sheet in checked {
        assert_eq!(blockers(&variants, sheet), vec!["caseVariants"], "{sheet}");
    }
    // With the case level on, case is kept apart, and the model would merge the copy's variants.
    let level = sheets("LES_RES_S1_EO", Some(310), Some(309), Some(0), None);
    assert_eq!(blockers(&level, "By Area"), vec!["caseVariants"]);
    // Values outside printable ASCII block, counted.
    let accented = sheets("LES_RES_S1", Some(309), Some(309), Some(3), None);
    for sheet in checked {
        assert_eq!(
            blockers(&accented, sheet),
            vec!["collation:accentInsensitive"],
            "{sheet}"
        );
    }
    let message = &accented
        .iter()
        .find(|w| w.name == "By Area")
        .unwrap()
        .blockers[0]
        .message;
    assert!(message.contains("holds 3 distinct values"), "{message}");
    // On a staged copy whose statistics do not count them, unknown is not plain ASCII.
    let command = "compute the statistics";
    let unknown = sheets("LES_RES_S1", Some(309), Some(309), None, Some(command));
    for sheet in checked {
        assert_eq!(
            blockers(&unknown, sheet),
            vec!["statistics:missing"],
            "{sheet}"
        );
    }
    let message = &unknown
        .iter()
        .find(|w| w.name == "By Area")
        .unwrap()
        .blockers[0]
        .message;
    assert!(
        message.contains("printable ASCII") && message.contains(command),
        "{message}"
    );
    assert!(blockers(&unknown, "By Channel").is_empty());
    let counted = sheets("LES_RES_S1", Some(309), Some(309), Some(0), Some(command));
    for sheet in checked {
        assert!(blockers(&counted, sheet).is_empty(), "{sheet}");
    }
}

#[test]
fn a_text_extreme_is_the_value_at_the_rank_of_the_declared_collation() {
    let plan = planned_plan(Some("LROOT"), Some(309), Some(309), None);
    let sheet = plan
        .worksheets
        .iter()
        .find(|w| w.name == "Area Range")
        .unwrap();
    assert!(sheet.blockers.is_empty(), "{:?}", sheet.blockers);
    let query = sheet.query.as_ref().unwrap();
    assert_eq!(query.text_ranks.len(), 1, "{:?}", query.text_ranks);
    assert_eq!(query.text_ranks[0].column.column, "Area");
    assert_eq!(query.text_ranks[0].rank.column, "Area (rank)");
    let dax = rfm_plan::dax::query(query).unwrap();
    for f in ["MIN", "MAX"] {
        let form = format!(
            "(VAR __r1 = {f}('Shop'[Area (rank)]) RETURN IF(ISBLANK(__r1), BLANK(), \
             CALCULATE(MIN('Shop'[Area]), 'Shop'[Area (rank)] = __r1)))"
        );
        assert!(dax.contains(&form), "{dax}");
    }
    // The rank is Spark's dense rank of the distinct values under the collation's equivalent.
    let sql = derive_sql(Some("LROOT"), Some(309), Some(309));
    assert!(
        sql.iter()
            .any(|s| s.contains("`area` COLLATE UNICODE AS `__rfm_v`")
                && s.contains("dense_rank() OVER (ORDER BY `__rfm_v`)")
                && s.contains("AS `area__rank`")),
        "{sql:#?}"
    );
    // Under a collation that ignores case, variants share a rank, and the value shown would be
    // the model's one spelling where Tableau shows the mark's own: it blocks with variants.
    let sheets = planned(Some("LEN_RUS_S2"), Some(310), Some(309));
    assert_eq!(blockers(&sheets, "Area Range"), vec!["caseVariants"]);
    let sheets = planned(Some("LEN_RUS_S2"), Some(309), Some(309));
    assert!(blockers(&sheets, "Area Range").is_empty());
}

#[test]
fn a_text_extreme_blocks_where_no_rank_orders_it() {
    let sheets = planned(None, Some(309), Some(309));
    assert_eq!(
        blockers(&sheets, "Area Range"),
        vec!["dax:AGG MAX (text)", "dax:AGG MIN (text)"]
    );
    let message = &sheets
        .iter()
        .find(|w| w.name == "Area Range")
        .unwrap()
        .blockers[0]
        .message;
    assert!(message.contains("does not declare"), "{message}");
    for collation in [Some("LROOT"), None] {
        let sheets = planned(collation, Some(309), Some(309));
        assert_eq!(
            blockers(&sheets, "Last Tagged Area"),
            vec!["dax:AGG MAX (text)"],
            "{collation:?}"
        );
        let message = &sheets
            .iter()
            .find(|w| w.name == "Last Tagged Area")
            .unwrap()
            .blockers[0]
            .message;
        assert!(message.contains("computed"), "{message}");
    }
    let sheets = planned(Some("LES_RES_S1"), Some(309), Some(309));
    assert_eq!(
        blockers(&sheets, "Area Range"),
        vec![
            "collation:accentInsensitive",
            "dax:AGG MAX (text)",
            "dax:AGG MIN (text)"
        ]
    );
}
