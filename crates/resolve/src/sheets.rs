//! Worksheets: column instances, usages, grain, filters, visibility, actions and reachability.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::semantic::{
    ActionClearing, ActionInfo, ActionMapping, ActionType, CalcLevel, CalcStage, ColumnInstance,
    ControlDomain, DATASOURCE_INSTANCE, DomainRefusal, ExprLevel, FieldKind, FilterDrivers,
    FilterInfo, FilterKind, FilterScope, Grain, GrandTotals, HighlightField, HighlighterInfo,
    INSTANCE, InstanceDerivation, MeasureDomain, MeasureDomainEntry, MeasureNamesDomain,
    MemberMode, MemberSpan, PaneGrain, ParameterClearing, Place, ResolvedField, SemanticModel,
    Stage, TableCalcSetting, TopEnd, UnlistedDomain, Usage, ViewRole, ViewSort, ViewSortKind,
    Visibility, WorksheetSemantics,
};
use rfm_ir::workbook::action::{Action, ActionKind as SourceActionKind};
use rfm_ir::workbook::dashboard::Zone;
use rfm_ir::workbook::datasource::ColumnInstance as SourceInstance;
use rfm_ir::workbook::reference::{PARAMETERS_DATASOURCE, unbracket, unescape_member};
use rfm_ir::workbook::text::TextReferenceTarget;
use rfm_ir::workbook::worksheet::{Filter, GroupFilter, ShelfExpr, Sort, SortKind};
use rfm_ir::workbook::{
    CardType, FieldRef, FieldType, FilterClass, FormattedText, GroupFilterFunction, Role, SheetRef,
    WindowClass, Workbook, Worksheet, ZoneType,
};
use rfm_ir::{Diagnostic, Diagnostics, NodeId};

use crate::calcs::{self, Info};
use crate::catalog::Catalog;
use crate::codes;
use crate::names::{self, parse_instance_name, prefix_derivation};

/// Everything the worksheet pass produces.
pub(crate) struct Output {
    pub(crate) instances: Vec<ColumnInstance>,
    pub(crate) filters: Vec<FilterInfo>,
    pub(crate) worksheets: Vec<WorksheetSemantics>,
    pub(crate) actions: Vec<ActionInfo>,
}

/// Where a reference is read: a worksheet, or a data source (for its own filters).
#[derive(Clone)]
enum Scope {
    Worksheet {
        id: NodeId,
        /// The data source a reference without one belongs to.
        primary: Option<String>,
    },
    DataSource(String),
}

impl Scope {
    fn default_datasource(&self) -> Option<&str> {
        match self {
            Self::Worksheet { primary, .. } => primary.as_deref(),
            Self::DataSource(name) => Some(name),
        }
    }
}

struct Pass<'a> {
    workbook: &'a Workbook,
    catalog: &'a mut Catalog,
    infos: &'a BTreeMap<NodeId, Info>,
    diagnostics: &'a mut Diagnostics,
    instances: BTreeMap<NodeId, ColumnInstance>,
    /// Instances declared by worksheets, by worksheet id, data source and instance name.
    declared: BTreeMap<(NodeId, String, String), &'a SourceInstance>,
    /// Instances declared by data sources, by data source and instance name.
    datasource_declared: BTreeMap<(String, String), &'a SourceInstance>,
}

/// Runs the worksheet pass. `catalog` may gain generated fields.
pub(crate) fn build(
    workbook: &Workbook,
    catalog: &mut Catalog,
    infos: &BTreeMap<NodeId, Info>,
    diagnostics: &mut Diagnostics,
) -> Output {
    let mut declared = BTreeMap::new();
    for worksheet in &workbook.worksheets {
        for block in &worksheet.dependencies {
            for instance in &block.column_instances {
                declared
                    .entry((
                        worksheet.id.clone(),
                        block.datasource.clone(),
                        instance.name.clone(),
                    ))
                    .or_insert(instance);
            }
        }
    }
    let mut datasource_declared = BTreeMap::new();
    for datasource in &workbook.datasources {
        for instance in &datasource.column_instances {
            datasource_declared
                .entry((datasource.name.clone(), instance.name.clone()))
                .or_insert(instance);
        }
    }
    let mut pass = Pass {
        workbook,
        catalog,
        infos,
        diagnostics,
        instances: BTreeMap::new(),
        declared,
        datasource_declared,
    };
    pass.run()
}

/// Records each worksheet's Measure Names domains without adding usages for their implied
/// instances.
pub(crate) fn add_measure_domains(workbook: &Workbook, model: &mut SemanticModel) {
    let mut entries = Vec::new();
    let mut implied = BTreeMap::new();
    for sheet in &workbook.worksheets {
        let Some(ws) = model.worksheet(&sheet.id) else {
            continue;
        };
        for filter in ws.filters.iter().filter_map(|id| model.filter(id)) {
            let FilterKind::Members { members, .. } = &filter.kind else {
                continue;
            };
            if !matches!(&filter.scope, FilterScope::Worksheet { worksheet } if *worksheet == ws.id)
                || !filter
                    .field
                    .field
                    .as_ref()
                    .and_then(|id| model.field(id))
                    .is_some_and(|f| f.kind == FieldKind::MeasureNames)
            {
                continue;
            }
            let (domain, order) = match model
                .measure_names_domain(ws, &filter.id, workbook)
                .and_then(|domain| {
                    let instances = domain_instances(model, ws, &domain, members)?;
                    Ok((domain, instances))
                }) {
                Ok((domain, instances)) => {
                    let order = workbook
                        .datasources
                        .iter()
                        .find(|ds| ds.name == domain.datasource)
                        .map(|ds| model.measure_drawing_order(ws, &domain, ds, &sheet.sorts));
                    implied.extend(instances.into_iter().map(|i| (i.id.clone(), i)));
                    (MeasureDomain::Listed(domain), order)
                }
                Err(error) => (MeasureDomain::Unlisted(error), None),
            };
            entries.push(MeasureDomainEntry {
                worksheet: ws.id.clone(),
                filter: filter.id.clone(),
                domain,
                order,
            });
        }
    }
    if !implied.is_empty() {
        model.instances.extend(implied.into_values());
        model.instances.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    }
    entries.sort_unstable_by(|a, b| a.filter.cmp(&b.filter));
    model.measure_domains = entries;
}

/// Checks the saved instances before keeping any implied instance of a listed domain.
fn domain_instances(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
    domain: &MeasureNamesDomain,
    members: &[String],
) -> Result<Vec<ColumnInstance>, UnlistedDomain> {
    let scope = Scope::Worksheet {
        id: ws.id.clone(),
        primary: Some(domain.datasource.clone()),
    };
    let prefix = format!("[{}].", domain.datasource);
    let saved: BTreeSet<String> = members.iter().map(|m| unescape_member(m)).collect();
    let used: BTreeMap<&str, Option<&NodeId>> = ws
        .usages
        .iter()
        .filter(|u| matches!(&u.place, Place::Filter { filter } if *filter == domain.filter))
        .filter(|u| u.field.reference.datasource.as_deref() == Some(domain.datasource.as_str()))
        .map(|u| (u.field.reference.name.as_str(), u.field.instance.as_ref()))
        .collect();
    let mut instances = Vec::new();
    for member in &domain.members {
        let mismatch = || UnlistedDomain {
            refusal: DomainRefusal::InstanceMismatch,
            subject: member.id.clone(),
        };
        let name = member.id.strip_prefix(&prefix).ok_or_else(mismatch)?;
        let id = Pass::instance_id(&scope, &domain.datasource, name);
        if saved.contains(&member.id) && used.get(name).copied().flatten() != Some(&id) {
            return Err(mismatch());
        }
        let Some(field) = &member.field else {
            continue;
        };
        let derivation = InstanceDerivation::Aggregate {
            function: member.aggregation,
        };
        if let Some(existing) = model.instance(&id) {
            if existing.field.as_ref() != Some(field) || existing.derivation != derivation {
                return Err(mismatch());
            }
            continue;
        }
        instances.push(ColumnInstance {
            id,
            worksheet: Some(ws.id.clone()),
            datasource: domain.datasource.clone(),
            name: name.to_owned(),
            declared: false,
            source: None,
            field: Some(field.clone()),
            derivation,
            continuous: parse_instance_name(name)
                .as_ref()
                .and_then(names::InstanceName::continuous),
            role: ViewRole::Measure,
            table_calcs: Vec::new(),
            forecast: None,
            total_using: None,
        });
    }
    Ok(instances)
}

/// What one worksheet yields before reachability.
struct SheetDraft {
    id: NodeId,
    name: String,
    datasources: Vec<String>,
    usages: Vec<Usage>,
    grain: Grain,
    measures: Vec<NodeId>,
    filters: Vec<NodeId>,
    grand_totals: GrandTotals,
    sorts: Vec<ViewSort>,
    disaggregated: bool,
    show_empty: bool,
    crossed_headers: bool,
}

impl Pass<'_> {
    fn run(&mut self) -> Output {
        let workbook = self.workbook;
        let sheet_ids: BTreeMap<&str, NodeId> = workbook
            .worksheets
            .iter()
            .map(|sheet| (sheet.name.as_str(), sheet.id.clone()))
            .collect();
        let action_ids: BTreeMap<&str, NodeId> = workbook
            .actions
            .iter()
            .map(|action| (action.name.as_str(), action.id.clone()))
            .collect();

        // Filters of data sources and extracts.
        let mut filters: BTreeMap<NodeId, FilterInfo> = BTreeMap::new();
        let mut datasource_filters: BTreeMap<String, Vec<NodeId>> = BTreeMap::new();
        for datasource in &workbook.datasources {
            if datasource.is_parameters || !self.catalog.has_datasource(&datasource.name) {
                continue;
            }
            let scope = Scope::DataSource(datasource.name.clone());
            if !datasource.default_sorts.is_empty() {
                let sorts = datasource
                    .default_sorts
                    .iter()
                    .map(|sort| self.resolve_sort(&scope, sort).0)
                    .collect();
                if let Some(info) = self
                    .catalog
                    .datasources
                    .iter_mut()
                    .find(|info| info.name == datasource.name)
                {
                    info.default_sorts = sorts;
                }
            }
            let extract = datasource
                .extract
                .iter()
                .flat_map(|extract| &extract.filters)
                .map(|filter| (filter, true));
            let own = datasource.filters.iter().map(|filter| (filter, false));
            for (filter, is_extract) in own.chain(extract) {
                let filter_scope = if is_extract {
                    FilterScope::Extract {
                        datasource: datasource.name.clone(),
                    }
                } else {
                    FilterScope::DataSource {
                        datasource: datasource.name.clone(),
                    }
                };
                let info = self.filter(&scope, filter_scope, filter, &action_ids, false);
                datasource_filters
                    .entry(datasource.name.clone())
                    .or_default()
                    .push(info.id.clone());
                filters.insert(info.id.clone(), info);
            }
        }

        // Dashboards: which worksheets each shows, and filter controls.
        let mut dashboard_sheets: BTreeMap<&str, BTreeSet<NodeId>> = BTreeMap::new();
        // Filter controls by (worksheet, field), with the values the first zone that says lists.
        let mut controls: ListedBy = BTreeMap::new();
        for dashboard in &workbook.dashboards {
            let mut zones = Vec::new();
            collect_zones(&dashboard.zones, &mut zones);
            for layout in &dashboard.device_layouts {
                collect_zones(&layout.zones, &mut zones);
            }
            let entry = dashboard_sheets.entry(dashboard.name.as_str()).or_default();
            for zone in zones {
                if let Some(sheet) = &zone.worksheet {
                    match sheet_ids.get(sheet.as_str()) {
                        Some(id) => {
                            entry.insert(id.clone());
                        }
                        None => self.unresolved_sheet(&dashboard.id, sheet),
                    }
                }
                if zone.zone_type == rfm_ir::workbook::ZoneType::Filter
                    && let (Some(name), Some(field)) = (&zone.name, &zone.field)
                {
                    controls
                        .entry((name.clone(), field.name.clone()))
                        .or_default()
                        .add(zone.values.as_deref(), zone.mode.as_deref());
                }
            }
        }

        // Worksheets.
        let one_member = one_member_controls(workbook, &controls);
        let cards = card_values(workbook);
        let mut drafts = Vec::new();
        for worksheet in &workbook.worksheets {
            let draft = self.worksheet(
                worksheet,
                &action_ids,
                (&controls, &cards),
                &one_member,
                &datasource_filters,
                &mut filters,
            );
            drafts.push(draft);
        }

        // Visibility.
        let mut visibility: BTreeMap<NodeId, Visibility> = workbook
            .worksheets
            .iter()
            .map(|sheet| (sheet.id.clone(), Visibility::default()))
            .collect();
        for dashboard in &workbook.dashboards {
            for id in dashboard_sheets
                .get(dashboard.name.as_str())
                .into_iter()
                .flatten()
            {
                if let Some(entry) = visibility.get_mut(id) {
                    entry.visible = true;
                    entry.dashboards.push(dashboard.id.clone());
                }
            }
        }
        for story in &workbook.stories {
            for point in &story.points {
                let Some(sheet) = &point.sheet else {
                    continue;
                };
                let shown: Vec<NodeId> = if let Some(id) = sheet_ids.get(sheet.as_str()) {
                    vec![id.clone()]
                } else if let Some(ids) = dashboard_sheets.get(sheet.as_str()) {
                    ids.iter().cloned().collect()
                } else {
                    self.unresolved_sheet(&story.id, sheet);
                    Vec::new()
                };
                for id in shown {
                    if let Some(entry) = visibility.get_mut(&id) {
                        entry.visible = true;
                        entry.stories.push(story.id.clone());
                    }
                }
            }
        }
        for window in &workbook.windows {
            let worksheet = window
                .class
                .as_ref()
                .is_none_or(|class| *class == WindowClass::Worksheet);
            if worksheet
                && !window.hidden
                && let Some(entry) = sheet_ids
                    .get(window.sheet.as_str())
                    .and_then(|id| visibility.get_mut(id))
            {
                entry.visible = true;
                entry.tab = true;
            }
        }
        // Worksheets shown in the tooltip of a visible worksheet, to a fixed point.
        let tooltip_sheets: BTreeMap<NodeId, BTreeSet<NodeId>> = workbook
            .worksheets
            .iter()
            .map(|sheet| {
                let shown = sheet
                    .panes
                    .iter()
                    .filter_map(|pane| pane.tooltip.as_ref())
                    .flat_map(|text| tooltip_sheet_names(&text.plain_text()))
                    .filter_map(|name| sheet_ids.get(name.as_str()).cloned())
                    .collect();
                (sheet.id.clone(), shown)
            })
            .collect();
        loop {
            let mut changed = false;
            for (host, shown) in &tooltip_sheets {
                if !visibility.get(host).is_some_and(|v| v.visible) {
                    continue;
                }
                for id in shown {
                    if let Some(entry) = visibility.get_mut(id)
                        && !entry.tooltips.contains(host)
                    {
                        entry.tooltips.push(host.clone());
                        entry.visible = true;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for entry in visibility.values_mut() {
            for list in [
                &mut entry.dashboards,
                &mut entry.stories,
                &mut entry.tooltips,
            ] {
                list.sort();
                list.dedup();
            }
        }

        // Actions, without the targets that depend on reachability.
        let mut actions: Vec<ActionInfo> = workbook
            .actions
            .iter()
            .map(|action| self.action(action, &sheet_ids, &dashboard_sheets))
            .collect();
        for action in &mut actions {
            action.filters = filters
                .values()
                .filter(|filter| filter.drivers.actions.contains(&action.id))
                .map(|filter| filter.id.clone())
                .collect();
        }

        // Reachability.
        let mut worksheets = Vec::new();
        let mut reached_by: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
        // What each worksheet reaches through its own content, not through the actions it is
        // the source of: the worksheets a parameter or set action changes.
        let mut computed_by: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
        for draft in drafts {
            let mut direct: BTreeSet<NodeId> = BTreeSet::new();
            direct.extend(draft.usages.iter().filter_map(|u| u.field.field.clone()));
            for id in &draft.filters {
                if let Some(filter) = filters.get(id) {
                    direct.extend(filter.field.field.iter().cloned());
                    direct.extend(filter.references.iter().cloned());
                    direct.extend(filter.drivers.parameters.iter().cloned());
                }
            }
            for id in self.closure_of(&direct) {
                computed_by.entry(id).or_default().insert(draft.id.clone());
            }
            for action in &actions {
                if action.sources.contains(&draft.id) {
                    direct.extend(action_fields(action));
                }
            }
            let reaches = self.closure_of(&direct);
            for id in &reaches {
                reached_by
                    .entry(id.clone())
                    .or_default()
                    .insert(draft.id.clone());
            }
            let calcs = reaches
                .iter()
                .filter(|id| self.catalog.kind(id) == Some(FieldKind::Calculated))
                .map(|id| CalcStage {
                    calc: id.clone(),
                    stage: self.infos.get(id).and_then(|info| info.stage),
                })
                .collect();
            worksheets.push(WorksheetSemantics {
                visibility: visibility.remove(&draft.id).unwrap_or_default(),
                id: draft.id,
                name: draft.name,
                datasources: draft.datasources,
                usages: draft.usages,
                grain: draft.grain,
                measures: draft.measures,
                filters: draft.filters,
                calcs,
                reaches: reaches.into_iter().collect(),
                grand_totals: draft.grand_totals,
                sorts: draft.sorts,
                disaggregated: draft.disaggregated,
                show_empty: draft.show_empty,
                crossed_headers: draft.crossed_headers,
            });
        }
        let visible: BTreeSet<NodeId> = worksheets
            .iter()
            .filter(|sheet| sheet.visibility.visible)
            .map(|sheet| sheet.id.clone())
            .collect();
        for field in self.catalog.fields.values_mut() {
            if let Some(sheets) = reached_by.get(&field.id) {
                field.reached_by = sheets.iter().cloned().collect();
                field.reachable = sheets.iter().any(|id| visible.contains(id));
            }
        }
        // Targets of parameter and set actions: the worksheets whose content reaches what they
        // change.
        for action in &mut actions {
            let changed = action.parameter.as_ref().or(action.set.as_ref());
            if let Some(id) = changed {
                action.targets = computed_by
                    .get(id)
                    .map(|sheets| sheets.iter().cloned().collect())
                    .unwrap_or_default();
            }
        }
        worksheets.sort_by(|a, b| a.id.cmp(&b.id));
        actions.sort_by(|a, b| a.id.cmp(&b.id));
        Output {
            instances: std::mem::take(&mut self.instances).into_values().collect(),
            filters: filters.into_values().collect(),
            worksheets,
            actions,
        }
    }

    /// `direct` with the transitive dependencies of every calculation, group, bin and set in it.
    fn closure_of(&self, direct: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
        let mut out = direct.clone();
        for id in direct {
            if let Some(info) = self.infos.get(id) {
                out.extend(info.closure.iter().cloned());
            }
        }
        out
    }

    fn unresolved_sheet(&mut self, node: &NodeId, sheet: &SheetRef) {
        self.diagnostics.push(
            Diagnostic::warning(
                codes::UNRESOLVED_SHEET,
                format!("sheet {} does not exist", sheet.as_str()),
            )
            .with_node(node.clone()),
        );
    }

    #[allow(clippy::too_many_lines)]
    fn worksheet(
        &mut self,
        worksheet: &Worksheet,
        action_ids: &BTreeMap<&str, NodeId>,
        (controls, cards): (&ListedBy, &ListedBy),
        one_member: &BTreeSet<(String, FieldRef)>,
        datasource_filters: &BTreeMap<String, Vec<NodeId>>,
        filters: &mut BTreeMap<NodeId, FilterInfo>,
    ) -> SheetDraft {
        let datasources: Vec<String> = {
            let set: BTreeSet<String> = worksheet
                .datasources
                .iter()
                .map(|use_| use_.name.clone())
                .filter(|name| name != PARAMETERS_DATASOURCE)
                .collect();
            set.into_iter().collect()
        };
        let primary = worksheet
            .datasources
            .iter()
            .map(|use_| use_.name.clone())
            .find(|name| name != PARAMETERS_DATASOURCE);
        let scope = Scope::Worksheet {
            id: worksheet.id.clone(),
            primary,
        };
        let mut usages = Vec::new();
        let mut complete = true;
        let mut rows = Vec::new();
        let mut cols = Vec::new();
        let mut crossed_headers = false;
        for (shelf, place, out) in [
            (&worksheet.rows, Place::Rows, &mut rows),
            (&worksheet.cols, Place::Columns, &mut cols),
        ] {
            let mut discrete: Vec<&FieldRef> = Vec::new();
            for reference in shelf.expr.iter().flat_map(|expr| expr.fields()) {
                let field = self.resolve(&scope, reference);
                complete &= field.field.is_some();
                if field
                    .instance
                    .as_ref()
                    .and_then(|id| self.instances.get(id))
                    .is_some_and(|i| i.continuous == Some(false))
                {
                    discrete.push(reference);
                }
                out.extend(field.instance.clone());
                usages.push(Usage {
                    place: place.clone(),
                    field,
                });
            }
            crossed_headers |= shelf
                .expr
                .as_ref()
                .is_some_and(|expr| crosses(expr, &discrete));
        }
        let mut panes = Vec::new();
        for (index, pane) in worksheet.panes.iter().enumerate() {
            let mut encodings = Vec::new();
            for encoding in &pane.encodings {
                let field = self.resolve(&scope, &encoding.field);
                complete &= field.field.is_some();
                encodings.extend(field.instance.clone());
                usages.push(Usage {
                    place: Place::Encoding {
                        pane: index,
                        channel: encoding.channel.clone(),
                    },
                    field,
                });
            }
            panes.push(encodings);
            for axis in pane.x_axis.iter().chain(&pane.y_axis) {
                let field = self.resolve(&scope, axis);
                usages.push(Usage {
                    place: Place::Axis { pane: index },
                    field,
                });
            }
            for reference in &pane.label_data {
                let field = self.resolve(&scope, reference);
                usages.push(Usage {
                    place: Place::LabelData { pane: index },
                    field,
                });
            }
            self.text_usages(
                &scope,
                pane.label.as_ref(),
                &Place::Label { pane: index },
                &mut usages,
            );
            self.text_usages(
                &scope,
                pane.tooltip.as_ref(),
                &Place::Tooltip { pane: index },
                &mut usages,
            );
            for line in &pane.reference_lines {
                for reference in line.axis.iter().chain(&line.value_field) {
                    let field = self.resolve(&scope, reference);
                    usages.push(Usage {
                        place: Place::ReferenceLine {
                            pane: index,
                            line: line.id.clone(),
                        },
                        field,
                    });
                }
            }
        }
        self.text_usages(&scope, worksheet.title.as_ref(), &Place::Title, &mut usages);
        self.text_usages(
            &scope,
            worksheet.caption.as_ref(),
            &Place::Caption,
            &mut usages,
        );
        for annotation in &worksheet.annotations {
            self.text_usages(
                &scope,
                annotation.text.as_ref(),
                &Place::Annotation,
                &mut usages,
            );
        }

        let mut sheet_filters = BTreeSet::new();
        let mut measure_name_members = Vec::new();
        for filter in &worksheet.filters {
            let key = (worksheet.name.clone(), filter.field.name.clone());
            let zone = controls.get(&key);
            let control = filter.shown_as_control || zone.is_some();
            let mut info = self.filter(
                &scope,
                FilterScope::Worksheet {
                    worksheet: worksheet.id.clone(),
                },
                filter,
                action_ids,
                control,
            );
            if control {
                info.drivers.one_member =
                    one_member.contains(&(worksheet.name.clone(), filter.field.clone()));
                // A zone's `values` comes first, then a card's `values` where no zone writes one.
                // The filter's own `ui-domain` is not the control's listing: where it alone says
                // `relevant`, Tableau's sliders list every value in the database.
                let card = cards
                    .get(&key)
                    .filter(|_| zone.is_none_or(|z| z.unknown.is_none()));
                info.drivers.domain = zone
                    .and_then(|z| z.domain)
                    .or_else(|| card.and_then(|c| c.domain));
                if info.drivers.domain.is_none() {
                    info.drivers.unknown_domain = zone
                        .and_then(|z| z.unknown.clone())
                        .or_else(|| card.and_then(|c| c.unknown.clone()));
                }
                info.drivers.slider =
                    zone.is_some_and(|z| z.slider) || cards.get(&key).is_some_and(|c| c.slider);
            }
            usages.push(Usage {
                place: Place::Filter {
                    filter: info.id.clone(),
                },
                field: info.field.clone(),
            });
            let is_measure_names = info
                .field
                .field
                .as_ref()
                .is_some_and(|id| self.catalog.kind(id) == Some(FieldKind::MeasureNames));
            if is_measure_names && let FilterKind::Members { members, .. } = &info.kind {
                for member in members.clone() {
                    let unquoted = unescape_member(&member);
                    let Some(reference) = FieldRef::parse(&unquoted) else {
                        self.diagnostics.push(
                            Diagnostic::warning(
                                codes::UNRESOLVED_FIELD,
                                format!(
                                    "the Measure Names member {member} is not a field reference"
                                ),
                            )
                            .with_node(info.id.clone()),
                        );
                        continue;
                    };
                    let field = self.resolve(&scope, &reference);
                    if let Some(id) = &field.field {
                        info.references.push(id.clone());
                    }
                    measure_name_members.extend(field.instance.clone());
                    usages.push(Usage {
                        place: Place::Filter {
                            filter: info.id.clone(),
                        },
                        field,
                    });
                }
                info.references.sort();
                info.references.dedup();
            }
            sheet_filters.insert(info.id.clone());
            filters.insert(info.id.clone(), info);
        }
        for datasource in &datasources {
            sheet_filters.extend(
                datasource_filters
                    .get(datasource)
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
        for reference in &worksheet.slices {
            let field = self.resolve(&scope, reference);
            usages.push(Usage {
                place: Place::FilterShelf,
                field,
            });
        }
        let mut sorts = Vec::new();
        for sort in &worksheet.sorts {
            let (resolved, sorted, by) = self.resolve_sort(&scope, sort);
            let place = Place::Sort {
                sort: sort.id.clone(),
            };
            sorts.push(resolved);
            usages.push(Usage {
                place: place.clone(),
                field: sorted,
            });
            if let Some(field) = by {
                usages.push(Usage { place, field });
            }
        }
        for reference in &worksheet.show_full_range {
            let field = self.resolve(&scope, reference);
            usages.push(Usage {
                place: Place::ShowFullRange,
                field,
            });
        }
        for reference in &worksheet.subtotals {
            let field = self.resolve(&scope, reference);
            usages.push(Usage {
                place: Place::Subtotal,
                field,
            });
        }
        // Fields named by the table-calculation settings of the instances used.
        let used: BTreeSet<NodeId> = usages
            .iter()
            .filter_map(|usage| usage.field.instance.clone())
            .collect();
        for instance in used {
            let settings = self
                .instances
                .get(&instance)
                .map(|i| i.table_calcs.clone())
                .unwrap_or_default();
            for setting in settings {
                let fields = setting
                    .field
                    .into_iter()
                    .chain(setting.ordering_field)
                    .chain(setting.addressing)
                    .chain(setting.sort_using);
                for field in fields {
                    usages.push(Usage {
                        place: Place::TableCalc {
                            instance: instance.clone(),
                        },
                        field,
                    });
                }
            }
        }

        // Grain and measures.
        let dimensions = |ids: &mut dyn Iterator<Item = &NodeId>| -> Vec<NodeId> {
            let set: BTreeSet<NodeId> = ids
                .filter(|id| self.is_grain_dimension(id))
                .cloned()
                .collect();
            set.into_iter().collect()
        };
        let shelves: Vec<&NodeId> = rows.iter().chain(&cols).collect();
        let all: Vec<&NodeId> = shelves
            .iter()
            .copied()
            .chain(panes.iter().flatten())
            .collect();
        let grain = Grain {
            dimensions: dimensions(&mut all.iter().copied()),
            panes: panes
                .iter()
                .enumerate()
                .map(|(pane, encodings)| PaneGrain {
                    pane,
                    dimensions: dimensions(&mut shelves.iter().copied().chain(encodings)),
                    mark: worksheet.panes.get(pane).map(|p| p.mark.clone()),
                    unstacked: worksheet
                        .panes
                        .get(pane)
                        .is_some_and(|p| p.breakdown.as_deref() == Some("off")),
                })
                .collect(),
            complete,
            folded: worksheet
                .style
                .iter()
                .filter(|rule| rule.element == "axis")
                .flat_map(|rule| &rule.encodings)
                .any(|e| e.attributes.get("fold").is_some_and(|v| v == "true")),
        };
        let mut measures: BTreeSet<NodeId> = all
            .iter()
            .filter(|id| {
                self.instances
                    .get(**id)
                    .is_some_and(|i| i.role == ViewRole::Measure && !self.is_measure_values(i))
            })
            .map(|id| (*id).clone())
            .collect();
        let has_measure_values = all.iter().any(|id| {
            self.instances
                .get(*id)
                .is_some_and(|instance| self.is_measure_values(instance))
        });
        if has_measure_values {
            measures.extend(measure_name_members);
        }
        SheetDraft {
            id: worksheet.id.clone(),
            name: worksheet.name.clone(),
            datasources,
            usages,
            grain,
            measures: measures.into_iter().collect(),
            filters: sheet_filters.into_iter().collect(),
            grand_totals: GrandTotals {
                rows: worksheet.rows.total == Some(true),
                columns: worksheet.cols.total == Some(true),
            },
            sorts,
            disaggregated: worksheet.aggregate_measures == Some(false),
            show_empty: worksheet.rows.include_empty == Some(true)
                || worksheet.cols.include_empty == Some(true),
            crossed_headers,
        }
    }

    fn resolve_sort(
        &mut self,
        scope: &Scope,
        sort: &Sort,
    ) -> (ViewSort, ResolvedField, Option<ResolvedField>) {
        let (mut kind, field, using, direction, mut innermost) = match &sort.kind {
            SortKind::Computed {
                field,
                using,
                direction,
            } => (
                ViewSortKind::Computed,
                field,
                using.as_ref(),
                direction,
                None,
            ),
            SortKind::Shelf {
                field,
                using,
                direction,
                innermost,
                ..
            } => (
                ViewSortKind::Shelf,
                field,
                using.as_ref(),
                direction,
                *innermost,
            ),
            SortKind::Manual {
                field, direction, ..
            } => (ViewSortKind::Manual, field, None, direction, None),
            SortKind::Alphabetic { field, direction } => {
                (ViewSortKind::Alphabetic, field, None, direction, None)
            }
            SortKind::Natural { field, direction } => {
                (ViewSortKind::Natural, field, None, direction, None)
            }
        };
        let sorted = self.resolve(scope, field);
        let by = using.map(|reference| self.resolve(scope, reference));
        let mut using = by.as_ref().and_then(|field| field.instance.clone());
        if matches!(scope, Scope::DataSource(_)) {
            innermost = None;
            if using.is_some() && using == sorted.instance {
                kind = ViewSortKind::Natural;
                using = None;
            }
        }
        let members = match &sort.kind {
            SortKind::Manual { members, .. } => members.clone(),
            _ => Vec::new(),
        };
        (
            ViewSort {
                id: sort.id.clone(),
                kind,
                field: sorted.instance.clone(),
                using,
                direction: direction.clone(),
                innermost,
                members,
            },
            sorted,
            by,
        )
    }

    fn is_measure_values(&self, instance: &ColumnInstance) -> bool {
        instance
            .field
            .as_ref()
            .is_some_and(|id| self.catalog.kind(id) == Some(FieldKind::MeasureValues))
    }

    /// Whether an instance on a shelf or the marks card adds to the level of detail.
    fn is_grain_dimension(&self, id: &NodeId) -> bool {
        self.instances.get(id).is_some_and(|instance| {
            instance.role == ViewRole::Dimension
                && !instance
                    .field
                    .as_ref()
                    .is_some_and(|field| self.catalog.kind(field) == Some(FieldKind::MeasureNames))
        })
    }

    fn text_usages(
        &mut self,
        scope: &Scope,
        text: Option<&FormattedText>,
        place: &Place,
        usages: &mut Vec<Usage>,
    ) {
        for reference in text.iter().flat_map(|text| &text.references) {
            if let TextReferenceTarget::Field { field } = &reference.target {
                let field = self.resolve(scope, field);
                usages.push(Usage {
                    place: place.clone(),
                    field,
                });
            }
        }
    }

    /// Resolves a reference to a column instance and its base field.
    fn resolve(&mut self, scope: &Scope, reference: &FieldRef) -> ResolvedField {
        let instance = self.instance_for(scope, reference);
        let field = instance
            .as_ref()
            .and_then(|id| self.instances.get(id))
            .and_then(|instance| instance.field.clone());
        if instance.is_none() {
            let node = match scope {
                Scope::Worksheet { id, .. } => id.clone(),
                Scope::DataSource(name) => NodeId::root(rfm_ir::workbook::kind::DATASOURCE, name),
            };
            self.diagnostics.push(
                Diagnostic::warning(
                    codes::UNRESOLVED_FIELD,
                    format!("{} does not resolve", reference.to_xml()),
                )
                .with_node(node),
            );
        }
        ResolvedField {
            reference: reference.clone(),
            instance,
            field,
        }
    }

    fn instance_id(scope: &Scope, datasource: &str, name: &str) -> NodeId {
        let segment = rfm_ir::workbook::reference::unbracket(name);
        match scope {
            Scope::Worksheet { id, .. } => id.child(INSTANCE, datasource).child(INSTANCE, &segment),
            Scope::DataSource(_) => {
                NodeId::root(DATASOURCE_INSTANCE, datasource).child(DATASOURCE_INSTANCE, &segment)
            }
        }
    }

    fn instance_for(&mut self, scope: &Scope, reference: &FieldRef) -> Option<NodeId> {
        let datasource = match &reference.datasource {
            Some(name) => name.clone(),
            None => scope.default_datasource()?.to_owned(),
        };
        let name = reference.name.as_str();
        if datasource == PARAMETERS_DATASOURCE {
            let field = self.catalog.parameter(name)?;
            let id = Self::instance_id(scope, &datasource, name);
            self.implied(
                scope,
                &id,
                &datasource,
                name,
                Some(field),
                InstanceDerivation::None,
            );
            return Some(id);
        }
        if !self.catalog.has_datasource(&datasource) {
            return None;
        }
        if let Scope::Worksheet { id: sheet, .. } = scope
            && let Some(declared) = self
                .declared
                .get(&(sheet.clone(), datasource.clone(), name.to_owned()))
                .copied()
        {
            let id = Self::instance_id(scope, &datasource, name);
            self.declare(scope, &id, &datasource, declared);
            return Some(id);
        }
        if let Some(declared) = self
            .datasource_declared
            .get(&(datasource.clone(), name.to_owned()))
            .copied()
        {
            let owner = Scope::DataSource(datasource.clone());
            let id = Self::instance_id(&owner, &datasource, name);
            self.declare(&owner, &id, &datasource, declared);
            return Some(id);
        }
        if let Some(field) = self.catalog.lookup(&datasource, name) {
            let id = Self::instance_id(scope, &datasource, name);
            self.implied(
                scope,
                &id,
                &datasource,
                name,
                Some(field),
                InstanceDerivation::None,
            );
            return Some(id);
        }
        let parsed = parse_instance_name(name)?;
        let field = self.catalog.resolve_name(&datasource, &parsed.base)?;
        let derivation = prefix_derivation(&parsed.prefix)?;
        let id = Self::instance_id(scope, &datasource, name);
        self.implied(scope, &id, &datasource, name, Some(field), derivation);
        Some(id)
    }

    fn implied(
        &mut self,
        scope: &Scope,
        id: &NodeId,
        datasource: &str,
        name: &str,
        field: Option<NodeId>,
        derivation: InstanceDerivation,
    ) {
        if self.instances.contains_key(id) {
            return;
        }
        let parsed = parse_instance_name(name);
        let quick = parsed.as_ref().is_some_and(|p| p.quick.is_some());
        let continuous = parsed.as_ref().and_then(names::InstanceName::continuous);
        let role = self.role(field.as_ref(), &derivation, quick, true, None);
        self.instances.insert(
            id.clone(),
            ColumnInstance {
                id: id.clone(),
                worksheet: worksheet_of(scope),
                datasource: datasource.to_owned(),
                name: name.to_owned(),
                declared: false,
                source: None,
                field,
                derivation,
                continuous,
                role,
                table_calcs: Vec::new(),
                forecast: None,
                total_using: None,
            },
        );
    }

    fn declare(&mut self, scope: &Scope, id: &NodeId, datasource: &str, source: &SourceInstance) {
        if self.instances.contains_key(id) {
            return;
        }
        let field = self.catalog.resolve_qualified(datasource, &source.column);
        if field.is_none() {
            self.diagnostics.push(
                Diagnostic::warning(
                    codes::UNRESOLVED_INSTANCE_BASE,
                    format!("the base column {} does not resolve", source.column),
                )
                .with_node(source.id.clone()),
            );
        }
        let parsed = parse_instance_name(&source.name);
        let derivation = match &source.derivation {
            Some(derivation) => names::derivation(derivation),
            None => parsed
                .as_ref()
                .and_then(|p| prefix_derivation(&p.prefix))
                .unwrap_or(InstanceDerivation::None),
        };
        if let InstanceDerivation::Unknown { value } = &derivation {
            self.diagnostics.push(
                Diagnostic::warning(
                    codes::UNKNOWN_DERIVATION,
                    format!("derivation {value} is not known; kept verbatim"),
                )
                .with_node(source.id.clone()),
            );
        }
        let quick = source
            .table_calcs
            .iter()
            .any(|calc| calc.calc_type.is_some())
            || parsed.as_ref().is_some_and(|p| p.quick.is_some());
        let continuous = match &source.field_type {
            Some(FieldType::Quantitative) => Some(true),
            Some(FieldType::Nominal | FieldType::Ordinal) => Some(false),
            _ => parsed.as_ref().and_then(names::InstanceName::continuous),
        };
        let role = self.role(field.as_ref(), &derivation, quick, false, continuous);
        self.instances.insert(
            id.clone(),
            ColumnInstance {
                id: id.clone(),
                worksheet: worksheet_of(scope),
                datasource: datasource.to_owned(),
                name: source.name.clone(),
                declared: true,
                source: Some(source.id.clone()),
                field,
                derivation,
                continuous,
                role,
                table_calcs: Vec::new(),
                forecast: source.forecast_column_type.clone(),
                total_using: source.visual_totals.clone(),
            },
        );
        // Settings may name other instances of the same scope; resolve them once this one exists.
        let inner = match scope {
            Scope::Worksheet { id: sheet, .. } => Scope::Worksheet {
                id: sheet.clone(),
                primary: Some(datasource.to_owned()),
            },
            Scope::DataSource(name) => Scope::DataSource(name.clone()),
        };
        let mut settings = Vec::new();
        for calc in &source.table_calcs {
            settings.push(TableCalcSetting {
                quick: calc.calc_type.clone(),
                field: calc.field.as_ref().map(|r| self.resolve(&inner, r)),
                ordering: calc.ordering_type.clone(),
                ordering_field: calc
                    .ordering_field
                    .as_ref()
                    .map(|r| self.resolve(&inner, r)),
                addressing: calc
                    .addressing
                    .iter()
                    .map(|r| self.resolve(&inner, r))
                    .collect(),
                sort_direction: calc.sort.as_ref().and_then(|sort| sort.direction.clone()),
                sort_using: calc
                    .sort
                    .as_ref()
                    .and_then(|sort| sort.using.as_ref())
                    .map(|r| self.resolve(&inner, r)),
                aggregation: calc.aggregation.clone(),
                options: calc.options.clone(),
            });
        }
        if let Some(instance) = self.instances.get_mut(id) {
            instance.table_calcs = settings;
        }
    }

    /// How an instance acts in the view.
    fn role(
        &self,
        field: Option<&NodeId>,
        derivation: &InstanceDerivation,
        quick: bool,
        implied: bool,
        continuous: Option<bool>,
    ) -> ViewRole {
        let kind = field.and_then(|id| self.catalog.kind(id));
        match kind {
            Some(FieldKind::Parameter) => return ViewRole::Parameter,
            Some(FieldKind::MeasureValues) => return ViewRole::Measure,
            Some(FieldKind::MeasureNames) => return ViewRole::Dimension,
            _ => {}
        }
        if quick {
            return ViewRole::Measure;
        }
        match derivation {
            InstanceDerivation::Aggregate { .. } | InstanceDerivation::UserAggregate => {
                ViewRole::Measure
            }
            InstanceDerivation::DatePart { .. }
            | InstanceDerivation::DateTrunc { .. }
            | InstanceDerivation::SetMembership => ViewRole::Dimension,
            InstanceDerivation::None | InstanceDerivation::Unknown { .. } => {
                let level = field
                    .and_then(|id| self.infos.get(id))
                    .and_then(|info| info.calc_level);
                let aggregate_calc = matches!(
                    level,
                    Some(CalcLevel::Aggregate | CalcLevel::AggregateWithLod | CalcLevel::TableCalc)
                );
                let generated_measure = matches!(
                    kind,
                    Some(FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude)
                );
                let declared_measure = field
                    .and_then(|id| self.catalog.fields.get(id))
                    .is_some_and(|f| f.role == Some(Role::Measure));
                if aggregate_calc
                    || generated_measure
                    || (implied && declared_measure && continuous != Some(false))
                {
                    ViewRole::Measure
                } else {
                    ViewRole::Dimension
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn filter(
        &mut self,
        scope: &Scope,
        filter_scope: FilterScope,
        filter: &Filter,
        action_ids: &BTreeMap<&str, NodeId>,
        control: bool,
    ) -> FilterInfo {
        let field = self.resolve(scope, &filter.field);
        let datasource = filter
            .field
            .datasource
            .clone()
            .or_else(|| scope.default_datasource().map(str::to_owned));
        let (mut kind, mut interpreted) = filter_kind(filter);
        if let (FilterKind::Other { .. }, Some(selection)) = (&kind, &filter.selection)
            && let Some((levels, tuples, exclude)) = marks_selection(selection)
        {
            let fields = levels
                .iter()
                .map(|level| {
                    let reference = FieldRef::parse(level)
                        .map(|r| match r.datasource {
                            Some(_) => r,
                            None => FieldRef::new(datasource.as_deref(), &r.name),
                        })
                        .unwrap_or_else(|| FieldRef::new(datasource.as_deref(), level));
                    self.resolve(scope, &reference)
                })
                .collect();
            kind = FilterKind::Tuples {
                fields,
                tuples,
                exclude,
            };
            interpreted = true;
        }
        if !interpreted {
            self.diagnostics.push(
                Diagnostic::warning(
                    codes::FILTER_SELECTION_UNINTERPRETED,
                    "the filter's selection is not interpreted; its root function is kept",
                )
                .with_node(filter.id.clone()),
            );
        }
        // Fields and parameters named by the condition, the top-N expression and the count.
        let mut references = BTreeSet::new();
        let mut parameters = BTreeSet::new();
        let mut count_parameter = None;
        let mut expressions = Vec::new();
        if let Some(selection) = &filter.selection {
            collect_expressions(selection, &mut expressions);
            if let Some(count) = find_count(selection)
                && let Some(reference) = FieldRef::parse(&count).filter(FieldRef::is_parameter)
            {
                count_parameter = self.catalog.parameter(&reference.name);
                if count_parameter.is_none() {
                    self.diagnostics.push(
                        Diagnostic::warning(
                            codes::UNRESOLVED_FIELD,
                            format!("the top-N count {count} does not resolve"),
                        )
                        .with_node(filter.id.clone()),
                    );
                }
            }
        }
        parameters.extend(count_parameter.clone());
        for expression in &expressions {
            let parsed = rfm_calc::parse(expression);
            let Some(expr) = parsed.expr else {
                continue;
            };
            let mut nodes = Vec::new();
            reference_nodes(&expr, &mut nodes);
            for node in nodes {
                let target = datasource.as_deref().and_then(|ds| {
                    calcs::resolve_reference(self.catalog, ds, node).and_then(|r| r.target)
                });
                match target {
                    Some(id) => {
                        references.insert(id);
                    }
                    None => self.diagnostics.push(
                        Diagnostic::warning(
                            codes::UNRESOLVED_FIELD,
                            "a reference in the filter's expression does not resolve",
                        )
                        .with_node(filter.id.clone()),
                    ),
                }
            }
        }
        let kind = match kind {
            FilterKind::TopN {
                end,
                count,
                by,
                direction,
                units,
                ranked,
                ..
            } => FilterKind::TopN {
                end,
                count,
                count_parameter: count_parameter.clone(),
                by,
                direction,
                units,
                ranked,
            },
            other => other,
        };
        let condition = match (&kind, datasource.as_deref()) {
            (FilterKind::Condition { expression, .. }, Some(ds)) => Some(Box::new(
                calcs::condition_calc(self.catalog, self.infos, &filter.id, ds, expression),
            )),
            _ => None,
        };
        // The measure a top-N filter ranks by has an instance of the worksheet even when the
        // view does not show it, which is when Tableau declares none.
        if let FilterKind::TopN { by: Some(by), .. } = &kind
            && matches!(scope, Scope::Worksheet { .. })
            && let Some(name) = ranking_instance_name(by)
        {
            self.instance_for(scope, &FieldRef::new(datasource.as_deref(), &name));
        }
        for id in field.field.iter().chain(&references) {
            if self.catalog.kind(id) == Some(FieldKind::Parameter) {
                parameters.insert(id.clone());
            }
            if let Some(info) = self.infos.get(id) {
                parameters.extend(
                    info.closure
                        .iter()
                        .filter(|dep| self.catalog.kind(dep) == Some(FieldKind::Parameter))
                        .cloned(),
                );
            }
        }
        if let Some(own) = &field.field {
            references.remove(own);
        }

        // Actions.
        let mut actions = BTreeSet::new();
        if filter.from_action {
            let names = filter
                .selection
                .as_ref()
                .map(action_names)
                .unwrap_or_default();
            let found: Vec<NodeId> = names
                .iter()
                .filter_map(|name| action_ids.get(name.as_str()).cloned())
                .collect();
            if found.is_empty() {
                self.diagnostics.push(
                    Diagnostic::warning(
                        codes::FILTER_ACTION_UNRESOLVED,
                        format!(
                            "the filter comes from an action, but no action named {} exists",
                            if names.is_empty() {
                                "in the filter".to_owned()
                            } else {
                                names.join(", ")
                            }
                        ),
                    )
                    .with_node(filter.id.clone()),
                );
            }
            actions.extend(found);
        }
        if let Some(own) = &field.field {
            for action in &self.workbook.actions {
                if let SourceActionKind::Set {
                    target_set: Some(target),
                    ..
                } = &action.kind
                {
                    let owner = target
                        .datasource
                        .clone()
                        .or_else(|| datasource.clone())
                        .unwrap_or_default();
                    if self.catalog.resolve_name(&owner, &target.name).as_ref() == Some(own) {
                        actions.insert(action.id.clone());
                    }
                }
            }
        }

        let stage = self.filter_stage(&filter_scope, filter, &field, &kind);
        if stage.is_none() {
            self.diagnostics.push(
                Diagnostic::warning(
                    codes::FILTER_STAGE_UNDECIDED,
                    "the filter's field does not resolve, so its stage cannot be decided",
                )
                .with_node(filter.id.clone()),
            );
        }
        let group = match filter_scope {
            FilterScope::Worksheet { .. } => filter.filter_group.clone(),
            _ => None,
        };
        let hidden = filter.hidden && matches!(filter_scope, FilterScope::Worksheet { .. });
        let group_form = match (&kind, &filter.selection, &field.field) {
            (FilterKind::Other { .. }, None, Some(own)) => {
                self.catalog.group_forms.get(own).cloned()
            }
            _ => None,
        };
        FilterInfo {
            id: filter.id.clone(),
            scope: filter_scope,
            field,
            kind,
            stage,
            context: filter.context,
            hidden,
            drivers: FilterDrivers {
                parameters: parameters.into_iter().collect(),
                actions: actions.into_iter().collect(),
                control,
                domain: None,
                unknown_domain: None,
                one_member: false,
                slider: false,
            },
            references: references.into_iter().collect(),
            group,
            saved: None,
            group_form,
            condition,
        }
    }

    fn filter_stage(
        &self,
        scope: &FilterScope,
        filter: &Filter,
        field: &ResolvedField,
        kind: &FilterKind,
    ) -> Option<Stage> {
        if matches!(
            scope,
            FilterScope::Extract { .. } | FilterScope::DataSource { .. }
        ) {
            return Some(Stage::DataSourceFilter);
        }
        if filter.context {
            return Some(Stage::ContextFilter);
        }
        // Hidden members keep their rows in every calculation: only their marks go, after the
        // table calculations.
        if filter.hidden {
            return Some(Stage::TableCalcFilter);
        }
        let base = field.field.as_ref()?;
        let instance = field
            .instance
            .as_ref()
            .and_then(|id| self.instances.get(id))?;
        if matches!(kind, FilterKind::TopN { .. } | FilterKind::Condition { .. })
            || self.catalog.kind(base) == Some(FieldKind::Set)
        {
            return Some(Stage::FixedAndTopN);
        }
        let table_calc = self
            .infos
            .get(base)
            .is_some_and(|info| info.level == Some(ExprLevel::TableCalc));
        if table_calc || instance.has_quick_table_calc() {
            return Some(Stage::TableCalcFilter);
        }
        if instance.role == ViewRole::Measure {
            return Some(Stage::MeasureFilter);
        }
        Some(Stage::DimensionFilter)
    }

    fn action(
        &mut self,
        action: &Action,
        sheet_ids: &BTreeMap<&str, NodeId>,
        dashboard_sheets: &BTreeMap<&str, BTreeSet<NodeId>>,
    ) -> ActionInfo {
        let source = &action.source;
        let mut excluded = BTreeSet::new();
        for sheet in &source.exclude_sheets {
            match sheet_ids.get(sheet.as_str()) {
                Some(id) => {
                    excluded.insert(id.clone());
                }
                None => self.unresolved_sheet(&action.id, sheet),
            }
        }
        let dashboard = source.dashboard.as_ref().and_then(|sheet| {
            let found = dashboard_sheets.get(sheet.as_str());
            if found.is_none() {
                self.unresolved_sheet(&action.id, sheet);
            }
            found
        });
        let mut sources: BTreeSet<NodeId> = BTreeSet::new();
        if let Some(sheet) = &source.worksheet
            && source.exclude_sheets.is_empty()
        {
            match sheet_ids.get(sheet.as_str()) {
                Some(id) => {
                    sources.insert(id.clone());
                }
                None => self.unresolved_sheet(&action.id, sheet),
            }
        } else if let Some(ids) = dashboard {
            sources.extend(ids.iter().filter(|id| !excluded.contains(*id)).cloned());
        } else if let Some(datasource) = &source.datasource {
            sources.extend(
                self.workbook
                    .worksheets
                    .iter()
                    .filter(|sheet| sheet.datasources.iter().any(|d| &d.name == datasource))
                    .map(|sheet| sheet.id.clone()),
            );
        } else if source.kind.as_deref() == Some("all")
            && source.worksheet.is_none()
            && source.dashboard.is_none()
        {
            let ids = sheet_ids.values();
            sources.extend(ids.filter(|id| !excluded.contains(*id)).cloned());
        }
        let default_datasource = source.datasource.clone();
        let mut info = ActionInfo {
            id: action.id.clone(),
            name: action.name.clone(),
            caption: action.caption.clone(),
            action_type: ActionType::Other,
            activation: action.activation.clone(),
            sources: sources.into_iter().collect(),
            targets: Vec::new(),
            mappings: Vec::new(),
            all_fields: false,
            highlight_date_time: false,
            highlight_fields: Vec::new(),
            dashboard_target: false,
            filters: Vec::new(),
            source_field: None,
            parameter: None,
            aggregation: None,
            parameter_clearing: None,
            set: None,
            navigates_to: None,
            clearing: None,
        };
        let targets = |this: &mut Self, target: Option<&SheetRef>, exclude: &[SheetRef]| {
            let Some(target) = target else {
                return Vec::new();
            };
            let excluded: BTreeSet<&NodeId> = exclude
                .iter()
                .filter_map(|sheet| sheet_ids.get(sheet.as_str()))
                .collect();
            if let Some(id) = sheet_ids.get(target.as_str()) {
                vec![id.clone()]
            } else if let Some(ids) = dashboard_sheets.get(target.as_str()) {
                ids.iter()
                    .filter(|id| !excluded.contains(id))
                    .cloned()
                    .collect()
            } else {
                this.unresolved_sheet(&action.id, target);
                Vec::new()
            }
        };
        let is_dashboard = |target: Option<&SheetRef>| {
            target.is_some_and(|t| {
                !sheet_ids.contains_key(t.as_str()) && dashboard_sheets.contains_key(t.as_str())
            })
        };
        match &action.kind {
            SourceActionKind::Filter {
                target,
                exclude,
                special_fields,
                mappings,
                ..
            } => {
                info.action_type = ActionType::Filter;
                info.targets = targets(self, target.as_ref(), exclude);
                info.dashboard_target = is_dashboard(target.as_ref());
                info.all_fields = special_fields.as_deref() == Some("all");
                info.clearing = action_clearing(action);
                for mapping in mappings {
                    let target = self.action_field(
                        &action.id,
                        &mapping.target,
                        default_datasource.as_deref(),
                    );
                    let source = mapping
                        .source
                        .as_ref()
                        .map(|r| self.action_field(&action.id, r, default_datasource.as_deref()));
                    info.mappings.push(ActionMapping { source, target });
                }
            }
            SourceActionKind::Highlight {
                target,
                exclude,
                special_fields,
                field_captions,
                ..
            } => {
                info.action_type = ActionType::Highlight;
                info.targets = targets(self, target.as_ref(), exclude);
                info.dashboard_target = is_dashboard(target.as_ref());
                info.all_fields = special_fields.as_deref() == Some("all");
                info.highlight_date_time = special_fields.as_deref() == Some("date-time");
                let datasources = self
                    .workbook
                    .worksheets
                    .iter()
                    .filter(|sheet| info.sources.binary_search(&sheet.id).is_ok())
                    .flat_map(|sheet| sheet.datasources.iter().map(|use_| use_.name.as_str()))
                    .filter(|name| *name != PARAMETERS_DATASOURCE)
                    .collect();
                info.highlight_fields = field_captions
                    .iter()
                    .map(|caption| self.highlight_field(caption, &datasources))
                    .collect();
            }
            SourceActionKind::Url { .. } => info.action_type = ActionType::Url,
            SourceActionKind::Navigation { target } => {
                info.action_type = ActionType::Navigation;
                if let Some(target) = target {
                    let id = sheet_ids.get(target.as_str()).cloned().or_else(|| {
                        let dashboards = self.workbook.dashboards.iter().map(|d| (&d.name, &d.id));
                        let stories = self.workbook.stories.iter().map(|s| (&s.name, &s.id));
                        dashboards
                            .chain(stories)
                            .find(|(name, _)| name.as_str() == target.as_str())
                            .map(|(_, id)| id.clone())
                    });
                    if id.is_none() {
                        self.unresolved_sheet(&action.id, target);
                    }
                    info.navigates_to = id;
                }
            }
            SourceActionKind::Parameter {
                source_field,
                target_parameter,
                aggregation,
                clear_option,
                clear_value,
            } => {
                info.action_type = ActionType::Parameter;
                info.aggregation = aggregation.clone();
                info.parameter_clearing = Some(match (clear_option.as_deref(), clear_value) {
                    (None | Some("do-nothing"), _) => ParameterClearing::Keep,
                    (Some("assign-fixed-value"), Some(value)) => ParameterClearing::Assign {
                        value: value.clone(),
                    },
                    (Some(option), _) => ParameterClearing::Other {
                        option: option.to_owned(),
                    },
                });
                info.source_field = source_field
                    .as_ref()
                    .map(|r| self.action_field(&action.id, r, default_datasource.as_deref()));
                if let Some(target) = target_parameter {
                    info.parameter = self.catalog.parameter(&target.name);
                    if info.parameter.is_none() {
                        self.unresolved_action_field(&action.id, target);
                    }
                }
            }
            SourceActionKind::Set { target_set, .. } => {
                info.action_type = ActionType::Set;
                if let Some(target) = target_set {
                    info.set = self
                        .action_field(&action.id, target, default_datasource.as_deref())
                        .field;
                }
            }
            SourceActionKind::Other { .. } => {}
        }
        info
    }

    fn highlight_field(&self, caption: &str, datasources: &BTreeSet<&str>) -> HighlightField {
        let (field, refusal) = if matches!(caption, "Measure Names" | "Measure Values") {
            (None, Some("it is Measure Names or Measure Values"))
        } else if derived_highlight_caption(caption) {
            (None, Some("it is a derivation or aggregation"))
        } else {
            let ids = datasources
                .iter()
                .filter_map(|datasource| {
                    let mut matches = self.catalog.fields.values().filter(|field| {
                        field.datasource == *datasource
                            && match &field.caption {
                                Some(shown) => shown == caption,
                                None => unbracket(&field.name) == caption,
                            }
                    });
                    let field = matches.next()?;
                    Some(if matches.next().is_some() {
                        Err("several fields have that caption")
                    } else {
                        Ok(&field.id)
                    })
                })
                .collect::<Result<Vec<_>, _>>();
            match ids.as_deref() {
                Err(reason) => (None, Some(*reason)),
                Ok([]) => (None, Some("no field has that caption")),
                Ok([id, rest @ ..]) if rest.iter().all(|other| other == id) => {
                    (Some((**id).clone()), None)
                }
                Ok(_) => (None, Some("the sources' data sources name it differently")),
            }
        };
        HighlightField {
            caption: caption.to_owned(),
            field,
            refusal: refusal.map(str::to_owned),
        }
    }

    fn action_field(
        &mut self,
        action: &NodeId,
        reference: &FieldRef,
        default: Option<&str>,
    ) -> ResolvedField {
        let field = if reference.is_parameter() {
            self.catalog.parameter(&reference.name)
        } else {
            reference
                .datasource
                .as_deref()
                .or(default)
                .and_then(|ds| self.catalog.resolve_name(ds, &reference.name))
        };
        if field.is_none() {
            self.unresolved_action_field(action, reference);
        }
        ResolvedField {
            reference: reference.clone(),
            instance: None,
            field,
        }
    }

    fn unresolved_action_field(&mut self, action: &NodeId, reference: &FieldRef) {
        self.diagnostics.push(
            Diagnostic::warning(
                codes::UNRESOLVED_FIELD,
                format!("{} does not resolve", reference.to_xml()),
            )
            .with_node(action.clone()),
        );
    }
}

fn worksheet_of(scope: &Scope) -> Option<NodeId> {
    match scope {
        Scope::Worksheet { id, .. } => Some(id.clone()),
        Scope::DataSource(_) => None,
    }
}

/// Whether the shelf expression crosses (`a * b`) two or more operands that each hold one of
/// the `discrete` fields; a nest (`a / b`) of them does not cross.
fn crosses(expr: &ShelfExpr, discrete: &[&FieldRef]) -> bool {
    match expr {
        ShelfExpr::Field { .. } => false,
        ShelfExpr::Cross { operands } => {
            let holding = operands
                .iter()
                .filter(|o| o.fields().iter().any(|f| discrete.contains(f)))
                .count();
            holding > 1 || operands.iter().any(|o| crosses(o, discrete))
        }
        ShelfExpr::Concat { operands } | ShelfExpr::Nest { operands } => {
            operands.iter().any(|o| crosses(o, discrete))
        }
    }
}

/// What a filter action's targets show when its selection is cleared: `auto-clear` off (or
/// absent) keeps the last filter; on, it shows every value unless an `on-empty` parameter says
/// to exclude every value. An `on-empty` value that is not recognized leaves it unknown.
fn action_clearing(action: &Action) -> Option<ActionClearing> {
    if action.auto_clear != Some(true) {
        return Some(ActionClearing::KeepFiltered);
    }
    let on_empty = action
        .params
        .iter()
        .find(|param| param.key == "on-empty")
        .map(|param| param.value.as_str());
    match on_empty {
        None | Some("all" | "show-all") => Some(ActionClearing::ShowAll),
        Some("none" | "exclude" | "exclude-all") => Some(ActionClearing::ExcludeAll),
        Some(_) => None,
    }
}

fn action_fields(action: &ActionInfo) -> Vec<NodeId> {
    let mut out = Vec::new();
    for mapping in &action.mappings {
        if let Some(source) = &mapping.source {
            out.extend(source.field.clone());
        }
    }
    if let Some(source) = &action.source_field {
        out.extend(source.field.clone());
    }
    out.extend(action.parameter.clone());
    out.extend(action.set.clone());
    out
}

fn collect_zones<'z>(zones: &'z [Zone], out: &mut Vec<&'z Zone>) {
    for zone in zones {
        out.push(zone);
        collect_zones(&zone.children, out);
    }
}

fn derived_highlight_caption(caption: &str) -> bool {
    caption.split_once('(').is_some_and(|(name, rest)| {
        rest.ends_with(')')
            && matches!(
                name.to_ascii_uppercase().as_str(),
                "AGG"
                    | "ATTR"
                    | "ATTRIBUTE"
                    | "AVG"
                    | "CNT"
                    | "CNTD"
                    | "COLLECT"
                    | "COUNT"
                    | "COUNTD"
                    | "MAX"
                    | "MEDIAN"
                    | "MIN"
                    | "STDEV"
                    | "STDEVP"
                    | "SUM"
                    | "VAR"
                    | "VARP"
                    | "YEAR"
                    | "QUARTER"
                    | "MONTH"
                    | "WEEK"
                    | "WEEKDAY"
                    | "DAY"
                    | "HOUR"
                    | "MINUTE"
                    | "SECOND"
                    | "MY"
                    | "MDY"
                    | "YEAR-TRUNC"
                    | "QUARTER-TRUNC"
                    | "MONTH-TRUNC"
                    | "WEEK-TRUNC"
                    | "DAY-TRUNC"
                    | "HOUR-TRUNC"
                    | "MINUTE-TRUNC"
                    | "SECOND-TRUNC"
                    | "IN/OUT"
                    | "INOUT"
            )
    })
}

/// Highlighters in the main dashboard zone trees and workbook windows, not device copies.
pub(crate) fn highlighters(workbook: &Workbook) -> Vec<HighlighterInfo> {
    let worksheets: BTreeMap<_, _> = workbook
        .worksheets
        .iter()
        .map(|sheet| (sheet.name.as_str(), &sheet.id))
        .collect();
    let mut zones = Vec::new();
    for dashboard in &workbook.dashboards {
        collect_zones(&dashboard.zones, &mut zones);
    }
    let mut out: Vec<_> = zones
        .into_iter()
        .filter(|zone| zone.zone_type == ZoneType::Highlighter)
        .map(|zone| HighlighterInfo {
            at: zone.id.clone(),
            card: None,
            worksheet: zone
                .name
                .as_deref()
                .and_then(|name| worksheets.get(name).copied())
                .cloned(),
        })
        .collect();
    for window in &workbook.windows {
        let worksheet = if window.class == Some(WindowClass::Dashboard) {
            None
        } else {
            worksheets.get(window.sheet.as_str()).copied().cloned()
        };
        out.extend(
            (0..=u32::MAX)
                .zip(&window.cards)
                .filter(|(_, card)| card.card_type == Some(CardType::Highlighter))
                .map(|(index, _)| HighlighterInfo {
                    at: window.id.clone(),
                    card: Some(index),
                    worksheet: worksheet.clone(),
                }),
        );
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// What the controls of each (worksheet, field name) say they list.
type ListedBy = BTreeMap<(String, String), Listed>;

/// What the zones (or cards) showing one filter say the control lists: the first that names a
/// [`ControlDomain`], and the first value written that names none (`cascading`, `all`, ...);
/// and whether one of them is a slider.
#[derive(Debug, Default)]
struct Listed {
    domain: Option<ControlDomain>,
    unknown: Option<String>,
    slider: bool,
}

impl Listed {
    fn add(&mut self, values: Option<&str>, mode: Option<&str>) {
        self.slider |= mode == Some("slider");
        let Some(values) = values else {
            return;
        };
        match ControlDomain::parse(values) {
            Some(domain) => {
                self.domain.get_or_insert(domain);
            }
            None => {
                self.unknown.get_or_insert_with(|| values.to_owned());
            }
        }
    }
}

/// What the filter cards in each worksheet's window say their control lists (`values`), by
/// (worksheet, field name).
fn card_values(workbook: &Workbook) -> ListedBy {
    let mut out: ListedBy = BTreeMap::new();
    for window in &workbook.windows {
        for card in &window.cards {
            if card.card_type != Some(rfm_ir::workbook::CardType::Filter) {
                continue;
            }
            for field in &card.fields {
                out.entry((window.sheet.as_str().to_owned(), field.name.clone()))
                    .or_default()
                    .add(card.values.as_deref(), card.mode.as_deref());
            }
        }
    }
    out
}

/// The (worksheet, field) filters every control of which keeps exactly one member
/// ([`FilterDrivers::one_member`](rfm_ir::semantic::FilterDrivers::one_member)): shown by a
/// filter card in the worksheet's window, every such card a single-value list
/// (`mode='radiolist'`) with `show-all='false'`, and by no dashboard or story zone (`controls`
/// holds the dashboards').
fn one_member_controls(workbook: &Workbook, controls: &ListedBy) -> BTreeSet<(String, FieldRef)> {
    let mut cards: BTreeMap<(String, FieldRef), bool> = BTreeMap::new();
    for window in &workbook.windows {
        for card in &window.cards {
            if card.card_type != Some(rfm_ir::workbook::CardType::Filter) {
                continue;
            }
            let one = card.mode.as_deref() == Some("radiolist") && card.show_all == Some(false);
            for field in &card.fields {
                *cards
                    .entry((window.sheet.as_str().to_owned(), field.clone()))
                    .or_insert(true) &= one;
            }
        }
    }
    let mut zoned = BTreeSet::new();
    let mut stack = Vec::new();
    for story in &workbook.stories {
        collect_zones(&story.zones, &mut stack);
    }
    for zone in stack {
        if zone.zone_type == rfm_ir::workbook::ZoneType::Filter
            && let (Some(name), Some(field)) = (&zone.name, &zone.field)
        {
            zoned.insert((name.clone(), field.name.clone()));
        }
    }
    cards
        .into_iter()
        .filter(|((sheet, field), one)| {
            let key = (sheet.clone(), field.name.clone());
            *one && !controls.contains_key(&key) && !zoned.contains(&key)
        })
        .map(|(key, _)| key)
        .collect()
}

/// The worksheets a tooltip shows (`<Sheet name="…" …>` markup), in order.
fn tooltip_sheet_names(text: &str) -> Vec<String> {
    const OPEN: &str = "<Sheet name=\"";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        let after = &rest[start + OPEN.len()..];
        let Some(end) = after.find('"') else {
            break;
        };
        out.push(after[..end].to_owned());
        rest = &after[end..];
    }
    out
}

fn reference_nodes<'e>(expr: &'e rfm_ir::calc::Expr, out: &mut Vec<&'e rfm_ir::calc::Expr>) {
    use rfm_ir::calc::Expr;
    match expr {
        Expr::Field(_) | Expr::Qualified(_) | Expr::Parameter(_) => out.push(expr),
        _ => {
            for child in expr.children() {
                reference_nodes(child, out);
            }
        }
    }
}

fn collect_expressions(filter: &GroupFilter, out: &mut Vec<String>) {
    out.extend(filter.expression.clone());
    for child in &filter.children {
        collect_expressions(child, out);
    }
}

fn find_count(filter: &GroupFilter) -> Option<String> {
    if filter.function == GroupFilterFunction::End {
        return filter.count.clone();
    }
    filter.children.iter().find_map(find_count)
}

/// The action names a filter's selection records (`ui-action-filter`).
fn action_names(filter: &GroupFilter) -> Vec<String> {
    let mut out: Vec<String> = filter
        .user
        .get("ui-action-filter")
        .cloned()
        .into_iter()
        .collect();
    for child in &filter.children {
        out.extend(action_names(child));
    }
    out.sort();
    out.dedup();
    out
}

/// What a filter keeps; `false` when the selection is not interpreted.
fn filter_kind(filter: &Filter) -> (FilterKind, bool) {
    match &filter.class {
        FilterClass::Quantitative => {
            return (
                FilterKind::Range {
                    min: filter.min.clone(),
                    max: filter.max.clone(),
                    included_values: filter.included_values.clone(),
                },
                true,
            );
        }
        FilterClass::RelativeDate => {
            let relative = filter.relative_date.as_ref();
            return (
                FilterKind::RelativeDate {
                    period: relative.and_then(|r| r.period_type.clone()),
                    first: relative.and_then(|r| r.first_period),
                    last: relative.and_then(|r| r.last_period),
                    anchor: relative.and_then(|r| r.anchor.clone()),
                    include_future: relative.and_then(|r| r.include_future),
                    include_null: filter.include_null,
                },
                true,
            );
        }
        FilterClass::Categorical | FilterClass::Unknown(_) => {}
    }
    match &filter.selection {
        Some(selection) => selection_kind(selection),
        None => (
            FilterKind::Other {
                function: String::new(),
            },
            false,
        ),
    }
}

/// Members and runs of members of a member list (`member`, `range` and `union` of them at any
/// depth), `None` when the selection is not one; a run needs both ends.
fn members_of(filter: &GroupFilter) -> Option<(Vec<String>, Vec<MemberSpan>)> {
    fn collect(
        filter: &GroupFilter,
        members: &mut Vec<String>,
        ranges: &mut Vec<MemberSpan>,
    ) -> bool {
        match filter.function {
            GroupFilterFunction::Member => {
                members.extend(filter.member.iter().cloned());
                true
            }
            GroupFilterFunction::Range => match (&filter.from, &filter.to) {
                (Some(from), Some(to)) => {
                    ranges.push(MemberSpan {
                        from: from.clone(),
                        to: to.clone(),
                    });
                    true
                }
                _ => false,
            },
            GroupFilterFunction::Union => filter
                .children
                .iter()
                .all(|child| collect(child, members, ranges)),
            _ => false,
        }
    }
    let (mut members, mut ranges) = (Vec::new(), Vec::new());
    collect(filter, &mut members, &mut ranges).then_some((members, ranges))
}

fn selection_kind(selection: &GroupFilter) -> (FilterKind, bool) {
    let members = |mode, members, ranges| {
        (
            FilterKind::Members {
                mode,
                members,
                ranges,
            },
            true,
        )
    };
    match &selection.function {
        GroupFilterFunction::Member | GroupFilterFunction::Union => {
            if let Some((list, ranges)) = members_of(selection) {
                let mode = if list.is_empty() && ranges.is_empty() {
                    MemberMode::None
                } else {
                    MemberMode::Include
                };
                return members(mode, list, ranges);
            }
        }
        GroupFilterFunction::LevelMembers => {
            return members(MemberMode::All, Vec::new(), Vec::new());
        }
        GroupFilterFunction::EmptyLevel => {
            return members(MemberMode::None, Vec::new(), Vec::new());
        }
        // The filter of a field built from several (a filter action's or a combined field):
        // every member of every level is every tuple, and no member of any level is none.
        GroupFilterFunction::Crossjoin if !selection.children.is_empty() => {
            let all = |function| selection.children.iter().all(|c| c.function == function);
            if all(GroupFilterFunction::LevelMembers) {
                return members(MemberMode::All, Vec::new(), Vec::new());
            }
            if all(GroupFilterFunction::EmptyLevel) {
                return members(MemberMode::None, Vec::new(), Vec::new());
            }
        }
        // Every member except some: the members and runs listed, nothing for an empty level,
        // and what an inner `except` of the whole level keeps, included.
        GroupFilterFunction::Except => {
            let mut children = selection.children.iter();
            if children
                .next()
                .is_some_and(|first| first.function == GroupFilterFunction::LevelMembers)
            {
                let rest: Vec<&GroupFilter> = children.collect();
                if let [inner] = rest.as_slice()
                    && inner.function == GroupFilterFunction::Except
                {
                    return match selection_kind(inner) {
                        (
                            FilterKind::Members {
                                mode: MemberMode::Exclude,
                                members: list,
                                ranges,
                            },
                            true,
                        ) => members(MemberMode::Include, list, ranges),
                        (
                            FilterKind::Members {
                                mode: MemberMode::All,
                                ..
                            },
                            true,
                        ) => members(MemberMode::None, Vec::new(), Vec::new()),
                        _ => other(selection),
                    };
                }
                let mut list = Vec::new();
                let mut ranges = Vec::new();
                let mut ok = true;
                let mut emptied = false;
                for child in rest {
                    if child.function == GroupFilterFunction::EmptyLevel {
                        emptied = true;
                        continue;
                    }
                    match members_of(child) {
                        Some((found, spans)) => {
                            list.extend(found);
                            ranges.extend(spans);
                        }
                        None => ok = false,
                    }
                }
                if ok {
                    if emptied && list.is_empty() && ranges.is_empty() {
                        return members(MemberMode::All, Vec::new(), Vec::new());
                    }
                    return members(MemberMode::Exclude, list, ranges);
                }
            }
        }
        GroupFilterFunction::Range => {
            return (
                FilterKind::MemberRange {
                    from: selection.from.clone(),
                    to: selection.to.clone(),
                },
                true,
            );
        }
        GroupFilterFunction::End => {
            let end = if selection.end.as_deref() == Some("bottom") {
                TopEnd::Bottom
            } else {
                TopEnd::Top
            };
            let order = selection
                .children
                .iter()
                .find(|child| child.function == GroupFilterFunction::Order);
            let ranked = match order.map(|o| o.children.as_slice()) {
                Some([one]) => Some(one.function.as_xml().to_owned()),
                _ => None,
            };
            return (
                FilterKind::TopN {
                    end,
                    count: selection.count.clone(),
                    count_parameter: None,
                    by: order.and_then(|o| o.expression.clone()),
                    direction: order.and_then(|o| o.direction.clone()),
                    units: selection.units.clone(),
                    ranked,
                },
                true,
            );
        }
        GroupFilterFunction::Filter => {
            if let Some(expression) = &selection.expression {
                let tested = match selection.children.as_slice() {
                    [one] => Some(one.function.as_xml().to_owned()),
                    _ => None,
                };
                return (
                    FilterKind::Condition {
                        expression: expression.clone(),
                        tested,
                    },
                    true,
                );
            }
        }
        _ => {}
    }
    other(selection)
}

/// The most tuples a saved selection of marks is read into.
const MARKS_LIMIT: usize = 10_000;

/// A saved selection of marks over several levels: "Exclude" on marks,
/// `except(crossjoin(level-members…), X)`, or "Keep Only", a `union`/`crossjoin` tree of members
/// of several levels. `X` is such a tree, possibly under `reorder-dimensionality`. Returns the
/// levels (an exclusion's in the order of its `crossjoin`, a kept selection's in the order they
/// first appear), one tuple per selected mark with one member per level (sorted, distinct), and
/// whether the marks are excluded; `None` for any other selection, a tree whose leaves do not
/// give every level exactly one member, or one of more than [`MARKS_LIMIT`] tuples.
fn marks_selection(selection: &GroupFilter) -> Option<(Vec<String>, Vec<Vec<String>>, bool)> {
    fn first_levels(g: &GroupFilter, out: &mut Vec<String>) {
        if g.function == GroupFilterFunction::Member
            && let Some(level) = &g.level
            && !out.contains(level)
        {
            out.push(level.clone());
        }
        for child in &g.children {
            first_levels(child, out);
        }
    }
    /// Partial tuples: one member per level index.
    fn expand(g: &GroupFilter, levels: &[String]) -> Option<Vec<BTreeMap<usize, String>>> {
        match &g.function {
            GroupFilterFunction::Member => {
                let index = levels.iter().position(|l| Some(l) == g.level.as_ref())?;
                Some(vec![BTreeMap::from([(index, g.member.clone()?)])])
            }
            GroupFilterFunction::Union => {
                let mut out = Vec::new();
                for child in &g.children {
                    out.extend(expand(child, levels)?);
                    if out.len() > MARKS_LIMIT {
                        return None;
                    }
                }
                Some(out)
            }
            GroupFilterFunction::Crossjoin => {
                let mut out = vec![BTreeMap::new()];
                for child in &g.children {
                    let part = expand(child, levels)?;
                    let mut next = Vec::new();
                    for left in &out {
                        for right in &part {
                            if right.keys().any(|k| left.contains_key(k)) {
                                return None;
                            }
                            let mut joined = left.clone();
                            joined.extend(right.iter().map(|(k, v)| (*k, v.clone())));
                            next.push(joined);
                            if next.len() > MARKS_LIMIT {
                                return None;
                            }
                        }
                    }
                    out = next;
                }
                Some(out)
            }
            GroupFilterFunction::Unknown(f) if f == "reorder-dimensionality" => {
                match g.children.as_slice() {
                    [one] => expand(one, levels),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    let (levels, tree, exclude) = match &selection.function {
        GroupFilterFunction::Except => {
            let [whole, tree] = selection.children.as_slice() else {
                return None;
            };
            if whole.function != GroupFilterFunction::Crossjoin
                || !whole
                    .children
                    .iter()
                    .all(|c| c.function == GroupFilterFunction::LevelMembers)
            {
                return None;
            }
            let levels: Vec<String> = whole
                .children
                .iter()
                .map(|c| c.level.clone())
                .collect::<Option<_>>()?;
            (levels, tree, true)
        }
        GroupFilterFunction::Union | GroupFilterFunction::Crossjoin => {
            let mut levels = Vec::new();
            first_levels(selection, &mut levels);
            (levels, selection, false)
        }
        _ => return None,
    };
    let distinct: BTreeSet<&String> = levels.iter().collect();
    if levels.len() < 2 || distinct.len() != levels.len() {
        return None;
    }
    let mut tuples = Vec::new();
    for partial in expand(tree, &levels)? {
        if partial.len() != levels.len() {
            return None;
        }
        tuples.push(partial.into_values().collect::<Vec<_>>());
    }
    tuples.sort();
    tuples.dedup();
    Some((levels, tuples, exclude))
}

/// A selection [`selection_kind`] does not interpret: its root function.
fn other(selection: &GroupFilter) -> (FilterKind, bool) {
    (
        FilterKind::Other {
            function: selection.function.as_xml().to_owned(),
        },
        false,
    )
}

/// The name Tableau gives the measure instance a top-N filter ranks by: `[sum:Sales:qk]` for
/// `SUM([Sales])`, `[usr:Calc:qk]` for an aggregate calculation `[Calc]`; `None` for any other
/// ranking expression.
fn ranking_instance_name(by: &str) -> Option<String> {
    let by = by.trim();
    let (prefix, inner) = if by.starts_with('[') {
        ("usr", by)
    } else {
        let (function, rest) = by.split_once('(')?;
        let prefix = match function.trim().to_ascii_uppercase().as_str() {
            "SUM" => "sum",
            "AVG" => "avg",
            "MIN" => "min",
            "MAX" => "max",
            "COUNT" => "cnt",
            "COUNTD" => "ctd",
            "MEDIAN" => "med",
            "ATTR" => "attr",
            "STDEV" => "stdev",
            "STDEVP" => "stdevp",
            "VAR" => "var",
            "VARP" => "varp",
            _ => return None,
        };
        (prefix, rest.strip_suffix(')')?.trim())
    };
    let name = inner.strip_prefix('[')?.strip_suffix(']')?;
    if name.is_empty() || name.contains(['[', ']']) {
        return None;
    }
    Some(format!("[{prefix}:{name}:qk]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_sheets_in_tooltip_markup() {
        let text = "Sales: <Sheet name=\"Detail\" maxwidth=\"300\" filter=\"<All Fields>\">\n<Sheet name=\"Other\">";
        assert_eq!(tooltip_sheet_names(text), ["Detail", "Other"]);
        assert!(tooltip_sheet_names("no markup").is_empty());
    }

    fn group(function: GroupFilterFunction, children: Vec<GroupFilter>) -> GroupFilter {
        GroupFilter {
            function,
            level: None,
            member: None,
            from: None,
            to: None,
            count: None,
            end: None,
            direction: None,
            expression: None,
            units: None,
            user: BTreeMap::new(),
            children,
        }
    }

    /// The filter of a field built from several is a `crossjoin` of each field's selection:
    /// every member of each is every tuple, no member of each is none, and a mix is not read.
    #[test]
    fn a_crossjoin_of_whole_levels_is_every_member_and_of_empty_levels_none() {
        let level = || group(GroupFilterFunction::LevelMembers, Vec::new());
        let empty = || group(GroupFilterFunction::EmptyLevel, Vec::new());
        let crossjoin = |children| group(GroupFilterFunction::Crossjoin, children);
        let kind = |g: &GroupFilter| selection_kind(g).0;
        assert_eq!(
            kind(&crossjoin(vec![level(), level(), level()])),
            FilterKind::Members {
                mode: MemberMode::All,
                members: Vec::new(),
                ranges: Vec::new(),
            }
        );
        assert_eq!(
            kind(&crossjoin(vec![empty(), empty()])),
            FilterKind::Members {
                mode: MemberMode::None,
                members: Vec::new(),
                ranges: Vec::new(),
            }
        );
        for unread in [crossjoin(vec![level(), empty()]), crossjoin(Vec::new())] {
            assert_eq!(
                selection_kind(&unread),
                (
                    FilterKind::Other {
                        function: "crossjoin".to_owned()
                    },
                    false
                )
            );
        }
    }

    fn member(level: &str, member: &str) -> GroupFilter {
        GroupFilter {
            level: Some(level.to_owned()),
            member: Some(member.to_owned()),
            ..group(GroupFilterFunction::Member, Vec::new())
        }
    }

    fn run(from: &str, to: &str) -> GroupFilter {
        GroupFilter {
            from: Some(from.to_owned()),
            to: Some(to.to_owned()),
            ..group(GroupFilterFunction::Range, Vec::new())
        }
    }

    fn span(from: &str, to: &str) -> MemberSpan {
        MemberSpan {
            from: from.to_owned(),
            to: to.to_owned(),
        }
    }

    /// A member list holds members and runs of members at any depth of its unions; "except"
    /// removes them from the whole level, an empty level removes nothing, and an `except` of an
    /// `except` keeps what the inner one removes.
    #[test]
    fn unions_and_exceptions_carry_runs_of_members() {
        let level = || group(GroupFilterFunction::LevelMembers, Vec::new());
        let union = |children| group(GroupFilterFunction::Union, children);
        let except = |children| group(GroupFilterFunction::Except, children);
        let kind = |g: &GroupFilter| selection_kind(g);
        let members = |mode, members: &[&str], ranges| {
            (
                FilterKind::Members {
                    mode,
                    members: members.iter().map(|m| (*m).to_owned()).collect(),
                    ranges,
                },
                true,
            )
        };
        let listed = union(vec![
            member("[L]", "\"a\""),
            union(vec![run("\"b\"", "\"d\""), member("[L]", "\"x\"")]),
        ]);
        assert_eq!(
            kind(&listed),
            members(
                MemberMode::Include,
                &["\"a\"", "\"x\""],
                vec![span("\"b\"", "\"d\"")]
            )
        );
        assert_eq!(
            kind(&except(vec![level(), run("1", "3"), member("[L]", "7")])),
            members(MemberMode::Exclude, &["7"], vec![span("1", "3")])
        );
        assert_eq!(
            kind(&except(vec![
                level(),
                group(GroupFilterFunction::EmptyLevel, Vec::new())
            ])),
            members(MemberMode::All, &[], Vec::new())
        );
        assert_eq!(
            kind(&except(vec![level(), except(vec![level(), run("1", "3")])])),
            members(MemberMode::Include, &[], vec![span("1", "3")])
        );
        let open = GroupFilter {
            from: Some("1".to_owned()),
            ..group(GroupFilterFunction::Range, Vec::new())
        };
        assert!(!kind(&union(vec![member("[L]", "1"), open])).1);
    }

    /// "Exclude" and "Keep Only" on marks of several dimensions save a tree of members; each
    /// leaf of the tree is one mark, a member of every level.
    #[test]
    fn a_saved_selection_of_marks_is_one_tuple_per_mark() {
        let at = |level: &str| GroupFilter {
            level: Some(level.to_owned()),
            ..group(GroupFilterFunction::LevelMembers, Vec::new())
        };
        let crossjoin = |children| group(GroupFilterFunction::Crossjoin, children);
        let union = |children| group(GroupFilterFunction::Union, children);
        let reorder = |child| {
            group(
                GroupFilterFunction::Unknown("reorder-dimensionality".to_owned()),
                vec![child],
            )
        };
        let marks = union(vec![
            crossjoin(vec![
                member("[B]", "\"q\""),
                union(vec![member("[A]", "\"y\""), member("[A]", "\"x\"")]),
            ]),
            crossjoin(vec![member("[A]", "\"x\""), member("[B]", "\"q\"")]),
        ]);
        let excluded = group(
            GroupFilterFunction::Except,
            vec![
                crossjoin(vec![at("[A]"), at("[B]")]),
                reorder(marks.clone()),
            ],
        );
        let tuples = |rows: &[[&str; 2]]| -> Vec<Vec<String>> {
            rows.iter()
                .map(|r| r.iter().map(|v| (*v).to_owned()).collect())
                .collect()
        };
        assert_eq!(
            marks_selection(&excluded),
            Some((
                vec!["[A]".to_owned(), "[B]".to_owned()],
                tuples(&[["\"x\"", "\"q\""], ["\"y\"", "\"q\""]]),
                true
            ))
        );
        assert_eq!(
            marks_selection(&marks),
            Some((
                vec!["[B]".to_owned(), "[A]".to_owned()],
                tuples(&[["\"q\"", "\"x\""], ["\"q\"", "\"y\""]]),
                false
            ))
        );
        // A leaf without a member of every level is not one mark.
        let partial = union(vec![
            crossjoin(vec![member("[A]", "\"x\""), member("[B]", "\"q\"")]),
            member("[A]", "\"y\""),
        ]);
        assert_eq!(marks_selection(&partial), None);
        // One level is a member list, not marks.
        assert_eq!(marks_selection(&union(vec![member("[A]", "\"x\"")])), None);
    }
}
