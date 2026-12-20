#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! What a filter control lists, and the query that lists it (`planner/controls.rs`): the
//! synthetic workbook of `filters.rs` with its control worksheet given a second dimension
//! filter, a measure filter and a control on each, so that every domain rule and every way a
//! domain blocks is exercised. Each deliberate violation of a domain rule is checked to change
//! only the domains it governs, never a worksheet's own query.

use std::io::Cursor;

use rfm_ir::plan::{
    ControlListing, ControlPlan, DataPlan, DomainForm, DomainQuery, FilterPredicate, ResultSource,
    WorksheetPlan,
};
use rfm_ir::semantic::ControlDomain;
use rfm_plan::{Deviation, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/filters_variants.twb");

const CHANNEL: &str = "[federated.shop].[none:Channel:nk]";
const AREA: &str = "[federated.shop].[none:Area:nk]";
const AMOUNT: &str = "[federated.shop].[sum:Amount:qk]";
const UNITS: &str = "[federated.shop].[sum:Units:qk]";

/// The fixture with `Control All` filtered on Area (its zone lists the relevant values), on Channel (as `channel` says)
/// and, when `measure` is set, on SUM(Amount); with a control for each, and one for the
/// hidden measure of `Measure Hidden`.
fn workbook(channel: Option<&str>, measure: bool) -> String {
    let area = "<filter class='categorical' column='[federated.shop].[none:Area:nk]'>\n            \
        <groupfilter function='union' user:ui-domain='relevant' user:ui-enumeration='inclusive' user:ui-marker='enumerate'>\n              \
        <groupfilter function='member' level='[none:Area:nk]' member='&quot;North&quot;' />\n              \
        <groupfilter function='member' level='[none:Area:nk]' member='&quot;South&quot;' />\n            \
        </groupfilter>\n          </filter>\n          ";
    let amount = if measure {
        "<filter class='quantitative' column='[federated.shop].[sum:Amount:qk]' included-values='in-range'>\n            \
         <min>10</min>\n            <max>90</max>\n          </filter>\n          "
    } else {
        ""
    };
    let start = FIXTURE.find("<worksheet name='Control All'>").unwrap();
    let end = start + FIXTURE[start..].find("</worksheet>").unwrap();
    let sheet = FIXTURE[start..end].replacen(
        "<filter class='categorical' column='[federated.shop].[none:Channel:nk]'>",
        &format!(
            "{area}{amount}<filter class='categorical' column='[federated.shop].[none:Channel:nk]'>"
        ),
        1,
    );
    let values = channel
        .map(|v| format!(" values='{v}'"))
        .unwrap_or_default();
    let zone = "<zone h='3125' id='33' mode='checkdropdown' name='Control All' param='[federated.shop].[none:Channel:nk]' type-v2='filter' w='100000' x='0' y='96875' />";
    let zones = format!(
        "<zone h='3125' id='33' mode='checkdropdown' name='Control All' param='[federated.shop].[none:Channel:nk]' type-v2='filter'{values} w='100000' x='0' y='96875' />\n          \
         <zone h='3125' id='34' mode='checkdropdown' name='Control All' param='[federated.shop].[none:Area:nk]' type-v2='filter' values='relevant' w='100000' x='0' y='96875' />\n          \
         <zone h='3125' id='35' mode='slider' name='Control All' param='[federated.shop].[sum:Amount:qk]' type-v2='filter' w='100000' x='0' y='96875' />\n          \
         <zone h='3125' id='36' mode='slider' name='Measure Hidden' param='[federated.shop].[sum:Units:qk]' type-v2='filter' w='100000' x='0' y='96875' />"
    );
    let xml = format!("{}{}{}", &FIXTURE[..start], sheet, &FIXTURE[end..]);
    assert!(xml.contains(zone));
    xml.replacen(zone, &zones, 1)
}

fn plan_of(xml: &str, deviation: Option<Deviation>) -> DataPlan {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Controls.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(
        &resolution.model,
        &names,
        &PlanOptions {
            deviation,
            ..PlanOptions::default()
        },
    )
    .plan
}

fn sheet<'p>(plan: &'p DataPlan, name: &str) -> &'p WorksheetPlan {
    let w = plan.worksheets.iter().find(|w| w.name == name).unwrap();
    assert!(w.query.is_some(), "{name} is not planned: {:?}", w.blockers);
    w
}

fn control<'p>(plan: &'p DataPlan, name: &str, field: &str) -> &'p ControlPlan {
    let w = sheet(plan, name);
    w.controls
        .iter()
        .find(|c| c.oracle_field == field)
        .unwrap_or_else(|| panic!("{name} has no control on {field}: {:?}", w.controls))
}

fn query(control: &ControlPlan) -> &DomainQuery {
    control.query.as_ref().unwrap_or_else(|| {
        panic!(
            "{} is blocked: {:?}",
            control.oracle_field, control.blockers
        )
    })
}

fn blockers(control: &ControlPlan) -> Vec<&str> {
    control
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect()
}

/// The columns a domain query's filters are on.
/// The columns a domain query filters, besides the action inputs the dashboard's actions add
/// with nothing selected (other filters of the worksheet, which a domain keeps).
fn filtered(query: &DomainQuery) -> Vec<String> {
    query
        .plan
        .filters
        .iter()
        .filter(|f| f.filter.kind() != rfm_ir::semantic::ACTION_FILTER.as_str())
        .map(|f| f.column.column.clone())
        .collect()
}

#[test]
fn a_database_domain_groups_the_column_alone_under_no_worksheet_filter() {
    let plan = plan_of(&workbook(Some("database"), true), None);
    let c = control(&plan, "Control All", CHANNEL);
    assert_eq!(c.listing, ControlListing::Members);
    assert_eq!(c.domain, Some(ControlDomain::Database));
    let q = query(c);
    assert_eq!(q.form, DomainForm::Database);
    assert!(q.plan.filters.is_empty());
    assert!(q.plan.measure_filters.is_empty());
    assert!(q.plan.measures.is_empty());
    assert_eq!(q.plan.group_by.len(), 1);
    assert_eq!(q.plan.result.len(), 1);
    assert_eq!(q.plan.result[0].name, q.column);
    let dax = rfm_plan::dax::query(&q.plan).unwrap();
    assert!(dax.contains("SUMMARIZECOLUMNS"), "{dax}");
}

/// Null second, after "(All)": Tableau lists a drop-down's members ascending with null first
/// (a drop-down of one sample, oracle control evidence `controls[].opened`), and the app
/// lists "(All)" and then the members in the domain query's order. The query sorts on its
/// member column alone, ascending, which puts blank first in DAX.
#[test]
fn a_members_domain_is_ordered_ascending_on_its_column_alone() {
    for domain in ["database", "relevant"] {
        let plan = plan_of(&workbook(Some(domain), false), None);
        let c = control(&plan, "Control All", CHANNEL);
        assert_eq!(c.listing, ControlListing::Members);
        let q = query(c);
        let dax = rfm_plan::dax::query(&q.plan).unwrap();
        let order = dax.lines().last().unwrap();
        let column = q.plan.result.iter().find(|r| r.name == q.column).unwrap();
        assert_eq!(
            order,
            format!("ORDER BY {}", rfm_plan::dax::result_name(column)),
            "{dax}"
        );
    }
}

#[test]
fn a_relevant_domain_keeps_every_filter_but_its_own() {
    // No measure filter: the column grouped alone under the other filters.
    let plan = plan_of(&workbook(Some("relevant"), false), None);
    let c = control(&plan, "Control All", CHANNEL);
    let q = query(c);
    assert_eq!(q.form, DomainForm::Rows);
    let own = &sheet(&plan, "Control All").query.as_ref().unwrap().filters;
    let channel = own
        .iter()
        .find(|f| f.interactive && f.column.column.contains("Channel"))
        .unwrap();
    let area = own
        .iter()
        .find(|f| f.column.column.contains("Area"))
        .unwrap();
    assert!(!q.plan.filters.iter().any(|f| f.filter == channel.filter));
    assert!(q.plan.filters.iter().any(|f| f.filter == area.filter));
    assert_eq!(q.plan.group_by.len(), 1);
}

/// `xml` with the filters of `Control All` on each of `fields` marked as context filters.
fn in_context(xml: &str, fields: &[&str]) -> String {
    let start = xml.find("<worksheet name='Control All'>").unwrap();
    let end = start + xml[start..].find("</worksheet>").unwrap();
    let mut sheet = xml[start..end].to_owned();
    for field in fields {
        let tag =
            format!("<filter class='categorical' column='[federated.shop].[none:{field}:nk]'>");
        assert!(sheet.contains(&tag), "{field}");
        sheet = sheet.replacen(&tag, &tag.replace("'>", "' context='true'>"), 1);
    }
    format!("{}{}{}", &xml[..start], sheet, &xml[end..])
}

/// Rule D2c: a context filter's relevant values are listed over the rows of its context, under
/// the other context filters and no filter of a later stage (five context controls
/// in one census workbook list every member while the worksheet's dimension filter keeps no row).
#[test]
fn a_context_filters_relevant_domain_keeps_only_the_other_context_filters() {
    let filters_of = |plan: &DataPlan| {
        let q = query(control(plan, "Control All", CHANNEL));
        assert_eq!(q.form, DomainForm::Rows);
        assert!(q.plan.measure_filters.is_empty());
        filtered(q)
    };
    // Area is a dimension filter: the context control's list does not see it, with or without
    // a measure filter (which, under rule D2, blocks Channel's list: Channel is not on the view).
    for measure in [false, true] {
        let plan = plan_of(
            &in_context(&workbook(Some("relevant"), measure), &["Channel"]),
            None,
        );
        assert!(
            filters_of(&plan).iter().all(|c| !c.contains("Area")),
            "measure {measure}"
        );
        // Area's own list is a dimension filter's: it sees the context filter (rule D2).
        if !measure {
            let area = query(control(&plan, "Control All", AREA));
            assert!(filtered(area).iter().any(|c| c.contains("Channel")));
        }
    }
    // Area in context too: Channel's list sees it.
    let plan = plan_of(
        &in_context(&workbook(Some("relevant"), false), &["Channel", "Area"]),
        None,
    );
    assert!(filters_of(&plan).iter().any(|c| c.contains("Area")));
    // The deliberate violation lists the context control under the dimension filter too, and
    // changes nothing else.
    let xml = in_context(&workbook(Some("relevant"), false), &["Channel"]);
    let right = plan_of(&xml, None);
    let wrong = plan_of(&xml, Some(Deviation::ContextDomainSeesDimensionFilters));
    assert!(filters_of(&wrong).iter().any(|c| c.contains("Area")));
    let mut changed = Vec::new();
    for (a, b) in right.worksheets.iter().zip(&wrong.worksheets) {
        assert_eq!(
            a.query, b.query,
            "the violation changed the query of {}",
            a.name
        );
        for (x, y) in a.controls.iter().zip(&b.controls) {
            if x != y {
                changed.push(x.oracle_field.as_str());
            }
        }
    }
    assert_eq!(changed, [CHANNEL]);
}

#[test]
fn a_relevant_domain_under_a_measure_filter_is_read_from_the_marks() {
    let plan = plan_of(&workbook(Some("relevant"), true), None);
    let worksheet = sheet(&plan, "Control All").query.as_ref().unwrap();
    // Area is grouped by the view: its domain is the worksheet's query without its own filter.
    let area = control(&plan, "Control All", AREA);
    let q = query(area);
    assert_eq!(q.form, DomainForm::Marks);
    assert_eq!(q.plan.measure_filters, worksheet.measure_filters);
    assert_eq!(q.plan.filters.len(), worksheet.filters.len() - 1);
    assert!(filtered(q).iter().all(|c| !c.contains("Area")));
    assert!(q.plan.result.iter().any(|r| r.name == q.column
        && matches!(&r.source, ResultSource::GroupBy { column } if column.column.contains("Area"))));
    // Channel is not on the view: whether Tableau reads it from the marks is not established.
    let channel = control(&plan, "Control All", CHANNEL);
    assert!(channel.query.is_none());
    assert_eq!(blockers(channel), ["filterControl:marks"]);
    // A blocked domain never blocks the worksheet.
    assert!(sheet(&plan, "Control All").blockers.is_empty());
}

#[test]
fn a_range_domain_is_the_measure_over_the_marks_under_no_measure_filter() {
    let plan = plan_of(&workbook(Some("database"), true), None);
    let worksheet = sheet(&plan, "Control All").query.as_ref().unwrap();
    let amount = control(&plan, "Control All", AMOUNT);
    assert_eq!(amount.listing, ControlListing::Range);
    let q = query(amount);
    assert_eq!(q.form, DomainForm::Marks);
    assert!(q.plan.measure_filters.is_empty());
    assert_eq!(q.plan.filters, worksheet.filters);
    assert_eq!(q.plan.result, worksheet.result);
    // A measure the view does not show is added to the result for its range.
    let hidden = sheet(&plan, "Measure Hidden").query.as_ref().unwrap();
    let units = control(&plan, "Measure Hidden", UNITS);
    let q = query(units);
    assert_eq!(q.plan.result.len(), hidden.result.len() + 1);
    assert_eq!(q.plan.result.last().unwrap().name, q.column);
    assert!(rfm_plan::dax::query(&q.plan).is_ok());
}

/// `xml` with a filter card for Channel in `Control All`'s window, writing `values` when set.
fn with_card(xml: &str, values: Option<&str>) -> String {
    let window = "<window class='worksheet' hidden='true' name='Control All' />";
    let values = values.map(|v| format!(" values='{v}'")).unwrap_or_default();
    let card = format!(
        "<window class='worksheet' hidden='true' name='Control All'>\n      <cards>\n        \
         <edge name='right'>\n          <strip size='160'>\n            \
         <card mode='checkdropdown' param='[federated.shop].[none:Channel:nk]' type='filter'{values} />\n          \
         </strip>\n        </edge>\n      </cards>\n    </window>"
    );
    assert!(xml.contains(window));
    xml.replacen(window, &card, 1)
}

#[test]
fn a_control_whose_domain_the_workbook_does_not_name_lists_all_values_in_the_database() {
    let plan = plan_of(&workbook(None, false), None);
    let channel = control(&plan, "Control All", CHANNEL);
    assert_eq!(channel.domain, Some(ControlDomain::Database));
    assert!(channel.defaulted);
    let q = query(channel);
    assert_eq!(q.form, DomainForm::Database);
    assert!(q.plan.filters.is_empty());
    // A card that writes no `values` names nothing either.
    let plan = plan_of(&with_card(&workbook(None, false), None), None);
    assert!(control(&plan, "Control All", CHANNEL).defaulted);
    // A domain the workbook names is not a default.
    let plan = plan_of(&workbook(Some("database"), false), None);
    let named = control(&plan, "Control All", CHANNEL);
    assert_eq!(named.domain, Some(ControlDomain::Database));
    assert!(!named.defaulted);
    assert_eq!(query(named), q);
    // The filter's `ui-domain='relevant'` alone names nothing: what its zone says is the
    // control's listing (seattle's sliders, `docs/spikes/filters.md`).
    let xml = workbook(None, false).replacen(
        " type-v2='filter' values='relevant'",
        " type-v2='filter'",
        1,
    );
    assert!(xml.contains("user:ui-domain='relevant'"));
    let plan = plan_of(&xml, None);
    let area = control(&plan, "Control All", AREA);
    assert_eq!(area.domain, Some(ControlDomain::Database));
    assert!(area.defaulted);
    assert_eq!(query(area).form, DomainForm::Database);
}

#[test]
fn a_filter_card_names_the_domain_where_no_zone_does() {
    let plan = plan_of(&with_card(&workbook(None, false), Some("relevant")), None);
    let channel = control(&plan, "Control All", CHANNEL);
    assert_eq!(channel.domain, Some(ControlDomain::Relevant));
    assert!(!channel.defaulted);
    assert_eq!(query(channel).form, DomainForm::Rows);
    // The zone's `values` comes first.
    let plan = plan_of(
        &with_card(&workbook(Some("database"), false), Some("relevant")),
        None,
    );
    assert_eq!(
        control(&plan, "Control All", CHANNEL).domain,
        Some(ControlDomain::Database)
    );
}

#[test]
fn a_control_whose_workbook_names_a_listing_not_modelled_blocks_by_name() {
    // On the zone, whatever the card says; and on the card alone.
    for xml in [
        workbook(Some("cascading"), false),
        with_card(&workbook(Some("cascading"), false), Some("relevant")),
        with_card(&workbook(None, false), Some("cascading")),
    ] {
        let plan = plan_of(&xml, None);
        let channel = control(&plan, "Control All", CHANNEL);
        assert_eq!(channel.domain, None);
        assert!(!channel.defaulted);
        assert_eq!(blockers(channel), ["filterControl:values"]);
        assert!(channel.blockers[0].message.contains("`cascading`"));
    }
    // All values in context is not established either.
    let plan = plan_of(&workbook(Some("context"), false), None);
    assert_eq!(
        blockers(control(&plan, "Control All", CHANNEL)),
        ["filterControl:context"]
    );
}

#[test]
fn the_controls_list_the_worksheets_interactive_filters_and_no_other() {
    let plan = plan_of(&workbook(Some("database"), true), None);
    let w = sheet(&plan, "Control All");
    let q = w.query.as_ref().unwrap();
    let interactive = q.filters.iter().filter(|f| f.interactive).count()
        + q.measure_filters.iter().filter(|m| m.interactive).count();
    assert_eq!(w.controls.len(), interactive);
    assert_eq!(w.controls.len(), 3);
    // The view's own control filter is planned as the filter it is in this state.
    assert!(
        q.filters
            .iter()
            .any(|f| f.interactive && f.predicate == FilterPredicate::All)
    );
}

#[test]
fn each_deliberate_violation_changes_only_the_domains_it_governs() {
    for (channel, measure, deviation, changes) in [
        // Both relevant domains then keep their own filter.
        (
            Some("relevant"),
            false,
            Deviation::DomainOwnFilterApplied,
            vec![AREA, CHANNEL],
        ),
        // The database Channel domain then reads the worksheet's filters.
        (
            Some("database"),
            true,
            Deviation::DatabaseDomainFiltered,
            vec![CHANNEL],
        ),
        // The defaulted Channel domain then lists the relevant values; a named one is unchanged.
        (None, false, Deviation::DefaultDomainRelevant, vec![CHANNEL]),
        (
            Some("database"),
            false,
            Deviation::DefaultDomainRelevant,
            vec![],
        ),
        // Both ranges then keep their measure filters.
        (
            Some("database"),
            true,
            Deviation::RangeDomainMeasureFiltered,
            vec![AMOUNT, UNITS],
        ),
    ] {
        let xml = workbook(channel, measure);
        let right = plan_of(&xml, None);
        let wrong = plan_of(&xml, Some(deviation));
        let mut changed = Vec::new();
        for (a, b) in right.worksheets.iter().zip(&wrong.worksheets) {
            assert_eq!(
                a.query, b.query,
                "{deviation:?} changed the query of {}",
                a.name
            );
            for (x, y) in a.controls.iter().zip(&b.controls) {
                if x != y {
                    changed.push(x.oracle_field.as_str());
                }
            }
        }
        assert_eq!(changed, changes, "{deviation:?}");
    }
}

/// The fixture's plan with its model and names, for checking domain modules state by state.
fn planned(
    xml: &str,
    deviation: Option<Deviation>,
) -> (
    rfm_ir::semantic::SemanticModel,
    NameMap,
    PlanOptions,
    DataPlan,
) {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Controls.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let options = PlanOptions {
        deviation,
        ..PlanOptions::default()
    };
    let plan = plan(&resolution.model, &names, &options).plan;
    (resolution.model, names, options, plan)
}

#[test]
fn a_domain_module_reads_the_other_filters_inputs_and_never_its_own() {
    for (channel, measure) in [("relevant", false), ("relevant", true), ("database", true)] {
        let (model, names, options, plan) = planned(&workbook(Some(channel), measure), None);
        let w = sheet(&plan, "Control All");
        let with_query: Vec<&ControlPlan> =
            w.controls.iter().filter(|c| c.query.is_some()).collect();
        assert!(!with_query.is_empty());
        for c in &with_query {
            let module = c.module.as_ref().expect("a domain query has a module");
            let own = c.input.as_ref().expect("the control sets an input");
            assert!(
                module.inputs.iter().all(|i| &i.input != own),
                "{channel} {measure}: {} reads its own input",
                c.oracle_field
            );
            if query(c).form == DomainForm::Database {
                assert!(module.inputs.is_empty() && module.variants.len() == 1);
            }
        }
        // A relevant domain over rows reads the other control's input.
        if (channel, measure) == ("relevant", false) {
            let module = control(&plan, "Control All", CHANNEL)
                .module
                .as_ref()
                .unwrap();
            let area = control(&plan, "Control All", AREA).input.as_ref().unwrap();
            assert!(module.inputs.iter().any(|i| &i.input == area));
        }
        let cases = rfm_plan::domains::conformance(
            &model,
            &names,
            (&options, &rfm_plan::Experiments::default()),
            &plan,
        );
        let disagree: Vec<_> = cases.iter().filter(|c| !c.agrees()).collect();
        assert!(disagree.is_empty(), "{channel} {measure}: {disagree:#?}");
        // The own input's states are among those checked, with the text unchanged.
        let own = control(&plan, "Control All", AREA).input.clone().unwrap();
        let saved = &plan
            .inputs
            .iter()
            .find(|i| i.id() == own)
            .map(|_| ())
            .and(cases.first())
            .unwrap()
            .state[&own];
        assert!(
            cases
                .iter()
                .any(|c| c.state[&own] != *saved && c.rendered.is_some())
        );
    }
}

#[test]
fn a_domain_module_that_applies_its_own_filter_reads_its_own_input() {
    // The deliberate violation the live domain gate must catch: the module reads the input
    // the control sets, so selecting in the control changes its own list.
    let (_, _, _, plan) = planned(
        &workbook(Some("relevant"), false),
        Some(Deviation::DomainOwnFilterApplied),
    );
    let c = control(&plan, "Control All", CHANNEL);
    let own = c.input.as_ref().unwrap();
    let module = c.module.as_ref().unwrap();
    assert!(module.inputs.iter().any(|i| &i.input == own));
}
