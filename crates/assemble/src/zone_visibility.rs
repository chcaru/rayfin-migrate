//! Zones whose visibility follows a value (Tableau's dynamic zone visibility): the app keeps them
//! as they open, and says so.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::app::{Blocker, Construct};
use rfm_ir::layout::{DashboardPlan, ZoneContent};
use rfm_ir::semantic::FieldKind;
use rfm_ir::workbook::{FieldRef, GenericElement};
use rfm_ir::{Diagnostic, NodeId, SupportLevel};

use crate::{Builder, actions::field_caption, codes};

impl Builder<'_> {
    /// One warning and one omission per field that shows or hides zones of `plan` by a parameter;
    /// `drawable` holds the zones that draw something, hidden or not.
    pub(crate) fn zone_visibility(
        &mut self,
        plan: &DashboardPlan,
        drawable: &BTreeSet<NodeId>,
    ) -> Vec<Blocker> {
        let drivers = self.zone_drivers(plan);
        let mut found: BTreeMap<_, BTreeMap<(bool, i64), BTreeSet<String>>> = BTreeMap::new();
        for leaf in plan.zones.iter().filter(|z| drawable.contains(&z.id)) {
            let mut next = Some(leaf);
            while let Some(zone) = next {
                let driver = zone.zone_id.and_then(|id| Some((id, drivers.get(&id)?)));
                if let Some((id, field)) = driver {
                    let shown = zone.visibility.initially_visible;
                    let zones = found.entry(field).or_default();
                    let sheets = zones.entry((shown, id)).or_default();
                    if let Some(ZoneContent::Worksheet { worksheet }) = &leaf.content
                        && leaf.visibility.initially_visible == shown
                    {
                        sheets.insert(worksheet.segments().map(|s| format!("`{s}`")).collect());
                    }
                }
                let parent = zone.parent.as_ref();
                next = parent.and_then(|p| plan.zones.iter().find(|z| z.id == *p));
            }
        }
        let mut out = Vec::new();
        for (field, zones) in found {
            let mut detail = format!(
                "Tableau shows or hides zones of `{}` by `{}`, which the app does not follow",
                plan.name,
                field_caption(self.inputs.model, field)
            );
            for ((shown, zone), sheets) in zones {
                detail += &format!("; zone {zone}");
                if !sheets.is_empty() {
                    let sheets: Vec<_> = sheets.into_iter().collect();
                    detail += &format!(" ({})", sheets.join(", "));
                }
                detail += if shown {
                    " is always shown and may cover what Tableau would show in its place"
                } else {
                    " is never shown there"
                };
            }
            self.warn(
                Diagnostic::warning(codes::ZONE_VISIBILITY, detail.clone())
                    .with_support(SupportLevel::Unsupported)
                    .with_node(plan.id.clone()),
            );
            out.push(Blocker {
                construct: Construct::ZoneVisibility,
                detail,
            });
        }
        out
    }

    /// The parameter, or the calculation that reads one, that drives each zone of the dashboard in
    /// the workbook's data graph.
    fn zone_drivers(&self, plan: &DashboardPlan) -> BTreeMap<i64, NodeId> {
        let workbook = self.inputs.workbook;
        let dashboard = workbook.dashboards.iter().find(|d| d.id == plan.id);
        let Some(uuid) = dashboard.and_then(|d| d.uuid.as_ref()) else {
            return BTreeMap::new();
        };
        let graphs = workbook.datagraph.iter().flat_map(|d| &d.children);
        let nodes: Vec<&GenericElement> = graphs
            .flat_map(|g| &g.children)
            .flat_map(|list| &list.children)
            .collect();
        let at =
            |key: &str, value: &String| nodes.iter().find(|n| n.attributes.get(key) == Some(value));
        let driver = |zone: &GenericElement| {
            let edge = at("to", zone.attributes.get("visibility-input-guid")?)?;
            let source = at("value-output-guid", edge.attributes.get("from")?)?;
            let name = FieldRef::parse(source.attributes.get("fieldname")?)?;
            let field = self.inputs.model.fields.iter().find(|f| {
                name.datasource.as_deref() == Some(f.datasource.as_str()) && f.name == name.name
            })?;
            let calc = field.calc.as_ref();
            (field.kind == FieldKind::Parameter
                || calc.is_some_and(|c| !c.dependencies.transitive.parameters.is_empty()))
            .then(|| field.id.clone())
        };
        nodes
            .iter()
            .filter(|n| n.attributes.get("dashboard-identifier") == Some(uuid))
            .filter_map(|n| Some((n.attributes.get("zone-id")?.parse().ok()?, driver(n)?)))
            .collect()
    }
}
