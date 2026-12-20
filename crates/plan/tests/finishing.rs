#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! The finishing columns (`--finishing-columns`): the model also holds, hidden, the staged
//! columns blocked worksheets read, so that a person or an agent can write a blocked worksheet's
//! query against the deployed model from its hand-off.
//!
//! The fixture is the data-model variants workbook (`fixtures/model_variants.twb`): a blocked
//! worksheet reads the inputs of a join, two staged tables no planned worksheet reads, and other
//! blocked worksheets read a column of a model table that no planned query reads. The tests
//! check that the model holds those at the default and not at `none`, that nothing else in the
//! plan changes (every query, name, filter and table of `none` is the default's), and the
//! remainder documents written from the hand-off.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Cursor;

use rfm_ir::plan::{ColumnDefinition, DataPlan, ModelTable, PhysicalDesign, WorksheetPlan};
use rfm_plan::{Experiments, FinishingColumns, NameMap, PlanOptions, plan_with};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/model_variants.twb");

fn plan(finishing: FinishingColumns) -> DataPlan {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "Model.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let options = PlanOptions {
        finishing,
        ..PlanOptions::default()
    };
    plan_with(&resolution.model, &names, &options, &Experiments::default()).plan
}

fn sheet<'p>(plan: &'p DataPlan, name: &str) -> &'p WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn tables(plan: &DataPlan) -> impl Iterator<Item = &ModelTable> {
    plan.designs.iter().flat_map(|d| d.tables.iter())
}

/// `plan` without what the finishing columns add: the hand-offs, the finishing columns, and the
/// tables and data sources' designs that hold nothing else.
fn without_finishing(plan: &DataPlan) -> DataPlan {
    let mut plan = plan.clone();
    for w in &mut plan.worksheets {
        w.finishing = None;
    }
    for design in &mut plan.designs {
        for table in &mut design.tables {
            table.columns.retain(|c| !c.finishing);
        }
        design.tables.retain(|t| !t.columns.is_empty());
    }
    plan.designs.retain(|d| !d.tables.is_empty());
    plan
}

/// Every finishing column, as `table.column`.
fn finishing_columns(plan: &DataPlan) -> Vec<String> {
    tables(plan)
        .flat_map(|t| {
            t.columns
                .iter()
                .filter(|c| c.finishing)
                .map(|c| format!("{}.{}", t.name, c.name))
        })
        .collect()
}

#[test]
fn at_none_the_plan_is_the_default_without_its_finishing_columns() {
    let none = plan(FinishingColumns::None);
    let blocked = plan(FinishingColumns::Blocked);
    assert!(finishing_columns(&none).is_empty());
    assert!(none.worksheets.iter().all(|w| w.finishing.is_none()));
    assert!(!finishing_columns(&blocked).is_empty());
    // Every query, filter, name and staged row is the same: only hidden columns are added.
    assert_eq!(without_finishing(&blocked), none);
    assert_eq!(without_finishing(&plan(FinishingColumns::All)), none);
}

#[test]
fn a_blocked_worksheet_reading_tables_no_query_reads_gets_them_as_hidden_tables() {
    let none = plan(FinishingColumns::None);
    let blocked = plan(FinishingColumns::Blocked);
    let joined = sheet(&blocked, "Joined Tables");
    assert!(joined.query.is_none());
    let hand_off = joined
        .finishing
        .as_ref()
        .expect("a blocked worksheet has a hand-off");
    assert!(hand_off.complete, "{hand_off:?}");
    assert!(!hand_off.reads.is_empty());
    for read in &hand_off.reads {
        let column = read.column.as_ref().expect("every read is in the model");
        assert!(read.absent.is_none());
        // The table holds finishing columns only, and is in no plan at `none`.
        let table = tables(&blocked)
            .find(|t| t.name == column.table)
            .unwrap_or_else(|| panic!("no table {}", column.table));
        assert!(table.columns.iter().all(|c| c.finishing), "{}", table.name);
        assert!(tables(&none).all(|t| t.name != column.table));
    }
    // Named by the staged relation each is a copy of, not by the data source's caption.
    let mut names: Vec<&str> = hand_off
        .reads
        .iter()
        .filter_map(|r| r.column.as_ref())
        .map(|c| c.table.as_str())
        .collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn a_column_only_a_blocked_worksheet_reads_is_added_hidden_to_its_model_table() {
    let none = plan(FinishingColumns::None);
    let blocked = plan(FinishingColumns::Blocked);
    let none_tables: Vec<&str> = tables(&none).map(|t| t.name.as_str()).collect();
    // A column added to a table the planned queries already read.
    let added: Vec<String> = tables(&blocked)
        .filter(|t| none_tables.contains(&t.name.as_str()))
        .flat_map(|t| {
            t.columns
                .iter()
                .filter(|c| c.finishing)
                .map(|c| format!("{}.{}", t.name, c.name))
        })
        .collect();
    assert!(!added.is_empty());
    // Each is read by a blocked worksheet's hand-off, or is a key of a relationship it names.
    let named = |c: &rfm_ir::plan::ColumnRef| format!("{}.{}", c.table, c.column);
    for name in &added {
        let read_by_blocked = blocked.worksheets.iter().any(|w| {
            w.finishing.as_ref().is_some_and(|f| {
                f.reads
                    .iter()
                    .filter_map(|r| r.column.as_ref())
                    .chain(
                        f.joins
                            .iter()
                            .flat_map(|j| [&j.first.column, &j.second.column])
                            .flatten(),
                    )
                    .any(|c| named(c) == *name)
            })
        });
        assert!(read_by_blocked, "{name} is read by no hand-off");
    }
    // `all` holds at least what `blocked` holds.
    let all = finishing_columns(&plan(FinishingColumns::All));
    for name in finishing_columns(&blocked) {
        assert!(all.contains(&name), "{name} is missing at all");
    }
}

#[test]
fn planned_worksheets_have_no_hand_off() {
    let blocked = plan(FinishingColumns::Blocked);
    for w in &blocked.worksheets {
        assert_eq!(w.query.is_none(), w.finishing.is_some(), "{}", w.name);
    }
}

#[test]
fn remainder_documents_are_stable() {
    let blocked = plan(FinishingColumns::Blocked);
    let mut text = String::new();
    for w in &blocked.worksheets {
        if let Some(doc) = rfm_plan::remainder::render(w) {
            let _ = writeln!(text, "==== {}\n{doc}", w.name);
        }
    }
    insta::assert_snapshot!("finishing_remainders", text);
}

/// A worksheet whose data the model cannot hold says so on the third line of its remainder,
/// naming each missing column and why, so that nobody discovers it by writing the query.
#[test]
fn an_incomplete_remainder_says_so_first_with_the_cause() {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "Model.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let mut names = NameMap::synthetic(&workbook);
    let complete = plan(FinishingColumns::Blocked);
    let read = &sheet(&complete, "Joined Tables")
        .finishing
        .as_ref()
        .unwrap()
        .reads[0];
    // The staged copy of the extract lacks the column of the worksheet's first read.
    let source = resolution
        .model
        .field(&read.field)
        .unwrap()
        .datasource
        .clone();
    let name = resolution.model.field(&read.field).unwrap().name.clone();
    assert!(
        names
            .sources
            .get_mut(&source)
            .unwrap()
            .fields
            .remove(&name)
            .is_some()
    );
    let incomplete = plan_with(
        &resolution.model,
        &names,
        &PlanOptions::default(),
        &Experiments::default(),
    )
    .plan;
    let joined = sheet(&incomplete, "Joined Tables");
    assert!(!joined.finishing.as_ref().unwrap().complete);
    let doc = rfm_plan::remainder::render(joined).unwrap();
    let first: Vec<&str> = doc.lines().take(3).collect();
    insta::assert_snapshot!("finishing_incomplete_first_lines", first.join("\n"));
}

/// A data source of one table whose staged relation and caption are both `Head_1`, the name of
/// a staged relation of the joined data source, with a worksheet "Solo" on it. `blocked` makes
/// Solo read a function the planner refuses, so that only finishing gives its table a name.
fn two_heads(blocked: bool) -> String {
    let measure = if blocked {
        "[federated.single].[sum:Calc_Raw:qk]"
    } else {
        "[federated.single].[sum:Cost:qk]"
    };
    let source = r"    <datasource caption='Head_1' inline='true' name='federated.single' version='18.1'>
      <connection class='federated'>
        <relation connection='db.one' name='Solo' table='[dbo].[Solo]' type='table' />
      </connection>
      <column datatype='string' name='[Area]' role='dimension' type='nominal' />
      <column aggregation='Sum' datatype='real' name='[Cost]' role='measure' type='quantitative' />
      <column aggregation='Sum' caption='Raw' datatype='real' name='[Calc_Raw]' role='measure' type='quantitative'>
        <calculation class='tableau' formula='RAWSQL_REAL(&quot;%1&quot;, [Cost])' />
      </column>
      <extract count='-1' enabled='true' units='records'>
        <connection class='hyper' dbname='Data/Extracts/single.hyper' schema='Extract' tablename='Extract'>
          <relation name='Head_1' table='[Extract].[Head_1]' type='table' />
          <metadata-records>
            <metadata-record class='column'>
              <remote-name>Area</remote-name>
              <local-name>[Area]</local-name>
              <parent-name>[Head_1]</parent-name>
              <local-type>string</local-type>
            </metadata-record>
            <metadata-record class='column'>
              <remote-name>Cost</remote-name>
              <local-name>[Cost]</local-name>
              <parent-name>[Head_1]</parent-name>
              <local-type>real</local-type>
            </metadata-record>
          </metadata-records>
        </connection>
      </extract>
    </datasource>
  </datasources>
  <actions>";
    let worksheet = format!(
        r"    <worksheet name='Solo'>
      <table>
        <view>
          <datasources>
            <datasource caption='Head_1' name='federated.single' />
          </datasources>
          <datasource-dependencies datasource='federated.single'>
            <column datatype='string' name='[Area]' role='dimension' type='nominal' />
            <column aggregation='Sum' datatype='real' name='[Cost]' role='measure' type='quantitative' />
            <column aggregation='Sum' caption='Raw' datatype='real' name='[Calc_Raw]' role='measure' type='quantitative'>
              <calculation class='tableau' formula='RAWSQL_REAL(&quot;%1&quot;, [Cost])' />
            </column>
            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Cost]' derivation='Sum' name='[sum:Cost:qk]' pivot='key' type='quantitative' />
            <column-instance column='[Calc_Raw]' derivation='Sum' name='[sum:Calc_Raw:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Bar' />
          </pane>
        </panes>
        <rows>[federated.single].[none:Area:nk]</rows>
        <cols>{measure}</cols>
      </table>
    </worksheet>
  </worksheets>"
    );
    let xml = FIXTURE.replace("\r\n", "\n");
    let replaced = xml
        .replacen("  </datasources>\n  <actions>", source, 1)
        .replacen("  </worksheets>", &worksheet, 1)
        .replacen(
            "    <window class='dashboard' name='Board' />",
            "    <window class='worksheet' hidden='true' name='Solo' />\n    <window class='dashboard' name='Board' />",
            1,
        )
        .replacen(
            "name='Counted Constant' w='100000' x='0' y='60000' />",
            "name='Counted Constant' w='100000' x='0' y='60000' />\n            <zone h='5000' id='15' name='Solo' w='100000' x='0' y='65000' />",
            1,
        );
    assert_eq!(
        replaced.matches("name='Solo'").count(),
        4,
        "fixture changed"
    );
    replaced
}

struct Scenario {
    model: rfm_ir::semantic::SemanticModel,
    names: NameMap,
}

fn scenario(xml: &str) -> Scenario {
    let raw = read(Cursor::new(xml.as_bytes()), "Model.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let names = NameMap::synthetic(&workbook);
    Scenario {
        model: rfm_resolve::resolve(&workbook).model,
        names,
    }
}

fn plan_scenario(s: &Scenario, finishing: FinishingColumns) -> DataPlan {
    let options = PlanOptions {
        finishing,
        ..PlanOptions::default()
    };
    plan_with(&s.model, &s.names, &options, &Experiments::default()).plan
}

/// Model table name → the data source and staged table it copies.
fn sources(plan: &DataPlan) -> BTreeMap<String, (String, String)> {
    plan.designs
        .iter()
        .flat_map(|d| {
            d.tables.iter().map(|t| {
                (
                    t.name.clone(),
                    (d.datasource.clone(), t.source_table.clone()),
                )
            })
        })
        .collect()
}

/// The designs of several plans of one model, as a run merges them: each table once by name.
fn union(plans: &[&DataPlan]) -> Vec<PhysicalDesign> {
    let mut designs: Vec<PhysicalDesign> = Vec::new();
    for design in plans.iter().flat_map(|p| &p.designs) {
        match designs
            .iter_mut()
            .find(|d| d.datasource == design.datasource)
        {
            Some(merged) => {
                for table in &design.tables {
                    match merged.tables.iter().find(|t| t.name == table.name) {
                        Some(existing) => assert_eq!(existing, table, "{}", table.name),
                        None => merged.tables.push(table.clone()),
                    }
                }
            }
            None => designs.push(design.clone()),
        }
    }
    designs
}

/// Two scenarios of one run: in the first Solo is blocked and only finishing names its table; in
/// the second Solo is planned and its query names its table. Finishing each on its own names a
/// different staged table `Head_1` in each, so their designs cannot deploy as one model; the
/// joint pass names each staged table once, and every hand-off names a column of the right one.
#[test]
fn finishing_several_scenarios_jointly_gives_every_staged_table_one_name() {
    let a = scenario(&two_heads(true));
    let b = scenario(&two_heads(false));
    assert!(
        sheet(&plan_scenario(&a, FinishingColumns::None), "Solo")
            .query
            .is_none()
    );
    assert!(
        sheet(&plan_scenario(&b, FinishingColumns::None), "Solo")
            .query
            .is_some()
    );

    // Each on its own: one name for two staged tables.
    let alone_a = sources(&plan_scenario(&a, FinishingColumns::Blocked));
    let alone_b = sources(&plan_scenario(&b, FinishingColumns::Blocked));
    assert!(
        alone_a
            .iter()
            .any(|(name, source)| alone_b.get(name).is_some_and(|other| other != source)),
        "no collision: {alone_a:?} {alone_b:?}"
    );

    // Jointly, against the union the run deploys.
    let mut plan_a = plan_scenario(&a, FinishingColumns::None);
    let mut plan_b = plan_scenario(&b, FinishingColumns::None);
    let mut designs = union(&[&plan_a, &plan_b]);
    let queried = designs.clone();
    rfm_plan::add_finishing_jointly(
        &a.names,
        FinishingColumns::Blocked,
        &mut [(&a.model, &mut plan_a), (&b.model, &mut plan_b)],
        &[],
        &mut designs,
    );
    let mut seen = BTreeSet::new();
    for table in designs.iter().flat_map(|d| &d.tables) {
        assert!(
            seen.insert(table.name.to_lowercase()),
            "{} twice",
            table.name
        );
    }
    // What the queries read is unchanged: finishing only adds.
    for design in &queried {
        for table in &design.tables {
            let now = designs
                .iter()
                .flat_map(|d| &d.tables)
                .find(|t| t.name == table.name)
                .unwrap();
            assert_eq!(now.source_table, table.source_table);
            assert!(now.columns.starts_with(&table.columns), "{}", table.name);
        }
    }
    // Every hand-off of both scenarios names a column holding the field's staged column.
    let mut reads = 0;
    for (s, plan) in [(&a, &plan_a), (&b, &plan_b)] {
        for read in plan
            .worksheets
            .iter()
            .filter_map(|w| w.finishing.as_ref())
            .flat_map(|f| &f.reads)
        {
            let field = s.model.field(&read.field).unwrap();
            let source = &s.names.sources[&field.datasource];
            let bound = &source.fields[&field.name];
            let staged = source
                .tables
                .iter()
                .find(|t| t.relation == bound.relation)
                .unwrap();
            let at = read.column.as_ref().unwrap();
            let (datasource, table) = designs
                .iter()
                .flat_map(|d| d.tables.iter().map(move |t| (&d.datasource, t)))
                .find(|(_, t)| t.name == at.table)
                .unwrap();
            assert_eq!(datasource, &field.datasource, "{}", read.caption);
            assert_eq!(table.source_table, staged.delta_table, "{}", read.caption);
            let column = table.columns.iter().find(|c| c.name == at.column).unwrap();
            assert_eq!(
                column.definition,
                ColumnDefinition::Copy {
                    column: bound.delta_name.clone()
                },
                "{}",
                read.caption
            );
            reads += 1;
        }
    }
    assert!(reads >= 4, "{reads}");
    // Solo's hand-off in the first scenario names the table the second scenario's query reads.
    let solo = sheet(&plan_a, "Solo").finishing.as_ref().unwrap();
    let solo_table = &solo.reads[0].column.as_ref().unwrap().table;
    assert!(
        queried
            .iter()
            .filter(|d| d.datasource == "federated.single")
            .flat_map(|d| &d.tables)
            .any(|t| &t.name == solo_table)
    );
}

/// With one plan and its own designs, the joint pass is what planning at the mode makes.
#[test]
fn finishing_one_plan_jointly_is_planning_with_finishing() {
    let s = scenario(&FIXTURE.replace("\r\n", "\n"));
    for mode in [FinishingColumns::Blocked, FinishingColumns::All] {
        let mut plan = plan_scenario(&s, FinishingColumns::None);
        let mut designs = plan.designs.clone();
        rfm_plan::add_finishing_jointly(
            &s.names,
            mode,
            &mut [(&s.model, &mut plan)],
            &[],
            &mut designs,
        );
        plan.designs = designs;
        assert_eq!(plan, plan_scenario(&s, mode), "{mode:?}");
    }
}
