//! Reference checks: every reference the IR holds must name something the workbook declares.
//! Unresolvable references are diagnostics; navigation button targets are filled in here.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::workbook::action::ActionKind;
use rfm_ir::workbook::dashboard::Zone;
use rfm_ir::workbook::datasource::{DataSource, Dependency};
use rfm_ir::workbook::reference::PARAMETERS_DATASOURCE;
use rfm_ir::workbook::worksheet::{Filter, ShelfExpr, Sort, SortKind};
use rfm_ir::workbook::{FieldRef, SheetRef, VirtualField, WindowClass, Workbook, ZoneType};
use rfm_ir::{Diagnostic, DiagnosticCode, NodeId, SourceLocation};

use super::codes;
use super::dashboard::window_id;

/// Names declared in one data source.
#[derive(Default)]
struct Names {
    fields: BTreeSet<String>,
    groups: BTreeSet<String>,
}

impl Names {
    fn add_datasource(&mut self, datasource: &DataSource) {
        self.fields
            .extend(datasource.columns.iter().map(|column| column.name.clone()));
        self.fields.extend(
            datasource
                .column_instances
                .iter()
                .map(|instance| instance.name.clone()),
        );
        self.add_groups(&datasource.groups);
    }

    fn add_groups(&mut self, groups: &[rfm_ir::workbook::datasource::Group]) {
        for group in groups {
            self.fields.insert(group.name.clone());
            self.groups.insert(group.name.clone());
        }
    }
}

/// Where a reference sits, for diagnostics.
struct At<'w> {
    node: &'w NodeId,
    location: &'w SourceLocation,
}

struct Resolver<'w> {
    workbook: &'w Workbook,
    datasources: BTreeMap<&'w str, Names>,
    parameters: BTreeSet<&'w str>,
    worksheets: BTreeSet<&'w str>,
    dashboards: BTreeSet<&'w str>,
    stories: BTreeSet<&'w str>,
    diagnostics: Vec<Diagnostic>,
}

impl<'w> Resolver<'w> {
    fn new(workbook: &'w Workbook) -> Self {
        let mut datasources: BTreeMap<&str, Names> = BTreeMap::new();
        for datasource in &workbook.datasources {
            datasources
                .entry(datasource.name.as_str())
                .or_default()
                .add_datasource(datasource);
        }
        Self {
            workbook,
            datasources,
            parameters: workbook
                .parameters
                .iter()
                .map(|parameter| parameter.name.as_str())
                .collect(),
            worksheets: workbook
                .worksheets
                .iter()
                .map(|sheet| sheet.name.as_str())
                .collect(),
            dashboards: workbook
                .dashboards
                .iter()
                .map(|sheet| sheet.name.as_str())
                .collect(),
            stories: workbook
                .stories
                .iter()
                .map(|sheet| sheet.name.as_str())
                .collect(),
            diagnostics: Vec::new(),
        }
    }

    fn report(&mut self, code: DiagnosticCode, message: String, at: &At<'_>) {
        self.diagnostics.push(
            Diagnostic::warning(code, message)
                .with_node(at.node.clone())
                .with_location(at.location.clone()),
        );
    }

    /// Checks a field reference against the workbook's data sources and the dependency blocks
    /// in scope.
    fn field(&mut self, field: &FieldRef, scope: &[&Dependency], at: &At<'_>) {
        if VirtualField::from_name(&field.name).is_some() {
            return;
        }
        let Some(datasource) = field.datasource.as_deref() else {
            self.report(
                codes::UNRESOLVED_FIELD,
                format!("field {} names no data source", field.to_xml()),
                at,
            );
            return;
        };
        if datasource == PARAMETERS_DATASOURCE {
            if !self.parameters.contains(field.name.as_str()) {
                self.report(
                    codes::UNRESOLVED_PARAMETER,
                    format!("parameter {} is not declared", field.name),
                    at,
                );
            }
            return;
        }
        let in_scope = scope.iter().any(|dependency| {
            dependency.datasource == datasource
                && (dependency.columns.iter().any(|c| c.name == field.name)
                    || dependency
                        .column_instances
                        .iter()
                        .any(|c| c.name == field.name)
                    || dependency.groups.iter().any(|g| g.name == field.name))
        });
        if in_scope {
            return;
        }
        match self.datasources.get(datasource) {
            None => self.report(
                codes::UNRESOLVED_DATASOURCE,
                format!(
                    "field {} refers to data source {datasource}, which is not declared",
                    field.to_xml()
                ),
                at,
            ),
            Some(names) if !names.fields.contains(&field.name) => self.report(
                codes::UNRESOLVED_FIELD,
                format!("field {} is not declared", field.to_xml()),
                at,
            ),
            Some(_) => {}
        }
    }

    fn group(&mut self, field: &FieldRef, at: &At<'_>) {
        let found = field
            .datasource
            .as_deref()
            .and_then(|datasource| self.datasources.get(datasource))
            .is_some_and(|names| names.groups.contains(&field.name))
            || self.workbook.worksheets.iter().any(|sheet| {
                sheet.dependencies.iter().any(|dependency| {
                    Some(dependency.datasource.as_str()) == field.datasource.as_deref()
                        && dependency
                            .groups
                            .iter()
                            .any(|group| group.name == field.name)
                })
            });
        if !found {
            self.report(
                codes::UNRESOLVED_GROUP,
                format!("set {} is not declared", field.to_xml()),
                at,
            );
        }
    }

    fn sheet(&mut self, sheet: &SheetRef, what: &str, allowed: &[Kind], at: &At<'_>) {
        let name = sheet.as_str();
        let found = allowed.iter().any(|kind| match kind {
            Kind::Worksheet => self.worksheets.contains(name),
            Kind::Dashboard => self.dashboards.contains(name),
            Kind::Story => self.stories.contains(name),
        });
        if !found {
            self.report(
                codes::UNRESOLVED_SHEET,
                format!("{what} {name:?} is not a sheet of this workbook"),
                at,
            );
        }
    }

    /// Checks filter fields. On a data source or an extract (`owner`), fields name no data
    /// source and are relative to the owner.
    fn filters(&mut self, filters: &[Filter], scope: &[&Dependency], owner: Option<&str>) {
        for filter in filters {
            let at = At {
                node: &filter.id,
                location: &filter.location,
            };
            match (owner, &filter.field.datasource) {
                (Some(owner), None) => {
                    let field = FieldRef::new(Some(owner), &filter.field.name);
                    self.field(&field, scope, &at);
                }
                _ => self.field(&filter.field, scope, &at),
            }
        }
    }

    fn windows(&mut self) {
        let workbook = self.workbook;
        for window in &workbook.windows {
            let at = At {
                node: &window.id,
                location: &window.location,
            };
            let kinds: &[Kind] = match window.class {
                Some(WindowClass::Worksheet) => &[Kind::Worksheet],
                Some(WindowClass::Dashboard) => &[Kind::Dashboard, Kind::Story],
                Some(WindowClass::Storyboard) => &[Kind::Story],
                _ => &[Kind::Worksheet, Kind::Dashboard, Kind::Story],
            };
            self.sheet(&window.sheet, "window", kinds, &at);
            let scope: Vec<&Dependency> = workbook
                .worksheets
                .iter()
                .filter(|sheet| sheet.name == window.sheet.as_str())
                .flat_map(|sheet| &sheet.dependencies)
                .collect();
            for card in &window.cards {
                for field in &card.fields {
                    self.field(field, &scope, &at);
                }
            }
        }
    }

    fn sorts(&mut self, sorts: &[Sort], scope: &[&Dependency]) {
        for sort in sorts {
            let at = At {
                node: &sort.id,
                location: &sort.location,
            };
            let (field, using) = match &sort.kind {
                SortKind::Computed { field, using, .. } | SortKind::Shelf { field, using, .. } => {
                    (field, using.as_ref())
                }
                SortKind::Manual { field, .. }
                | SortKind::Alphabetic { field, .. }
                | SortKind::Natural { field, .. } => (field, None),
            };
            self.field(field, scope, &at);
            if let Some(using) = using {
                self.field(using, scope, &at);
            }
        }
    }

    fn dependencies(&mut self, dependencies: &[Dependency]) {
        for dependency in dependencies {
            if dependency.datasource != PARAMETERS_DATASOURCE
                && !self
                    .datasources
                    .contains_key(dependency.datasource.as_str())
            {
                let at = At {
                    node: &dependency.id,
                    location: &dependency.location,
                };
                self.report(
                    codes::UNRESOLVED_DATASOURCE,
                    format!(
                        "dependencies on data source {}, which is not declared",
                        dependency.datasource
                    ),
                    &at,
                );
            }
        }
    }

    fn worksheets(&mut self) {
        let workbook = self.workbook;
        for sheet in &workbook.worksheets {
            let scope: Vec<&Dependency> = sheet.dependencies.iter().collect();
            self.dependencies(&sheet.dependencies);
            let at = At {
                node: &sheet.id,
                location: &sheet.location,
            };
            for shelf in [&sheet.rows, &sheet.cols] {
                if let Some(expr) = &shelf.expr {
                    for field in ShelfExpr::fields(expr) {
                        self.field(field, &scope, &at);
                    }
                }
            }
            for field in sheet.slices.iter().chain(&sheet.show_full_range) {
                self.field(field, &scope, &at);
            }
            self.filters(&sheet.filters, &scope, None);
            self.sorts(&sheet.sorts, &scope);
            for dependency in &sheet.dependencies {
                for instance in &dependency.column_instances {
                    let at = At {
                        node: &instance.id,
                        location: &instance.location,
                    };
                    for calc in &instance.table_calcs {
                        let fields = calc
                            .field
                            .iter()
                            .chain(&calc.ordering_field)
                            .chain(&calc.addressing)
                            .chain(calc.sort.iter().flat_map(|sort| &sort.using));
                        for field in fields {
                            self.field(field, &scope, &at);
                        }
                    }
                }
            }
            for pane in &sheet.panes {
                let at = At {
                    node: &pane.id,
                    location: &pane.location,
                };
                for field in pane
                    .x_axis
                    .iter()
                    .chain(&pane.y_axis)
                    .chain(&pane.label_data)
                {
                    self.field(field, &scope, &at);
                }
                for encoding in &pane.encodings {
                    let at = At {
                        node: &encoding.id,
                        location: &encoding.location,
                    };
                    self.field(&encoding.field, &scope, &at);
                }
                for line in &pane.reference_lines {
                    let at = At {
                        node: &line.id,
                        location: &line.location,
                    };
                    for field in line.axis.iter().chain(&line.value_field) {
                        self.field(field, &scope, &at);
                    }
                }
            }
        }
    }

    fn zones(&mut self, zones: &[Zone], scope: &[&Dependency]) {
        for zone in zones {
            let at = At {
                node: &zone.id,
                location: &zone.location,
            };
            if let Some(worksheet) = &zone.worksheet {
                self.sheet(worksheet, "zone worksheet", &[Kind::Worksheet], &at);
            } else if let (Some(name), true) = (
                &zone.name,
                matches!(
                    zone.zone_type,
                    ZoneType::Filter
                        | ZoneType::ParamCtrl
                        | ZoneType::Color
                        | ZoneType::Size
                        | ZoneType::Shape
                        | ZoneType::Map
                        | ZoneType::Highlighter
                ),
            ) {
                self.sheet(
                    &SheetRef(name.clone()),
                    "control worksheet",
                    &[Kind::Worksheet],
                    &at,
                );
            }
            if let Some(field) = &zone.field {
                let mut zone_scope = scope.to_vec();
                if let Some(name) = &zone.name
                    && let Some(sheet) = self.workbook.worksheets.iter().find(|s| &s.name == name)
                {
                    zone_scope.extend(sheet.dependencies.iter());
                }
                self.field(field, &zone_scope, &at);
            }
            self.zones(&zone.children, scope);
        }
    }

    fn dashboards(&mut self) {
        let workbook = self.workbook;
        for dashboard in &workbook.dashboards {
            let scope: Vec<&Dependency> = dashboard.dependencies.iter().collect();
            self.dependencies(&dashboard.dependencies);
            self.zones(&dashboard.zones, &scope);
            for layout in &dashboard.device_layouts {
                self.zones(&layout.zones, &scope);
            }
        }
        for story in &workbook.stories {
            let scope: Vec<&Dependency> = story.dependencies.iter().collect();
            self.dependencies(&story.dependencies);
            self.zones(&story.zones, &scope);
            for point in &story.points {
                if let Some(sheet) = &point.sheet {
                    let at = At {
                        node: &point.id,
                        location: &point.location,
                    };
                    self.sheet(
                        sheet,
                        "story point sheet",
                        &[Kind::Worksheet, Kind::Dashboard],
                        &at,
                    );
                }
            }
        }
    }

    fn actions(&mut self) {
        let workbook = self.workbook;
        let scope: Vec<&Dependency> = workbook
            .action_dependencies
            .iter()
            .chain(workbook.worksheets.iter().flat_map(|s| &s.dependencies))
            .collect();
        self.dependencies(&workbook.action_dependencies);
        for action in &workbook.actions {
            let at = At {
                node: &action.id,
                location: &action.location,
            };
            let any_sheet = [Kind::Worksheet, Kind::Dashboard, Kind::Story];
            if let Some(dashboard) = &action.source.dashboard {
                self.sheet(
                    dashboard,
                    "action source dashboard",
                    &[Kind::Dashboard, Kind::Story],
                    &at,
                );
            }
            if let Some(worksheet) = &action.source.worksheet {
                self.sheet(worksheet, "action source sheet", &any_sheet, &at);
            }
            for sheet in &action.source.exclude_sheets {
                self.sheet(sheet, "action excluded source sheet", &any_sheet, &at);
            }
            if let Some(datasource) = &action.source.datasource
                && !self.datasources.contains_key(datasource.as_str())
            {
                self.report(
                    codes::UNRESOLVED_DATASOURCE,
                    format!("action source data source {datasource} is not declared"),
                    &at,
                );
            }
            match &action.kind {
                ActionKind::Filter {
                    target,
                    exclude,
                    mappings,
                    ..
                } => {
                    for sheet in target.iter().chain(exclude) {
                        self.sheet(sheet, "action target", &any_sheet, &at);
                    }
                    for mapping in mappings {
                        self.field(&mapping.target, &scope, &at);
                        if let Some(source) = &mapping.source {
                            self.field(source, &scope, &at);
                        }
                    }
                }
                ActionKind::Highlight { target, .. } | ActionKind::Navigation { target } => {
                    if let Some(target) = target {
                        self.sheet(target, "action target", &any_sheet, &at);
                    }
                }
                ActionKind::Parameter {
                    source_field,
                    target_parameter,
                    ..
                } => {
                    if let Some(field) = source_field {
                        self.field(field, &scope, &at);
                    }
                    match target_parameter {
                        Some(parameter) if parameter.is_parameter() => {
                            self.field(parameter, &scope, &at);
                        }
                        Some(parameter) => self.report(
                            codes::UNRESOLVED_PARAMETER,
                            format!("action target {} is not a parameter", parameter.to_xml()),
                            &at,
                        ),
                        None => {}
                    }
                }
                ActionKind::Set { target_set, .. } => {
                    if let Some(set) = target_set {
                        self.group(set, &at);
                    }
                }
                ActionKind::Url { .. } | ActionKind::Other { .. } => {}
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Worksheet,
    Dashboard,
    Story,
}

/// Fills navigation button targets from window ids, and reports buttons whose window is not a
/// sheet. Buttons refer to the window id (`window/simple-id`); a sheet's own id is accepted as
/// a fallback.
fn buttons(workbook: &mut Workbook, diagnostics: &mut Vec<Diagnostic>) {
    let mut windows: BTreeMap<String, String> = BTreeMap::new();
    let sheets = workbook
        .worksheets
        .iter()
        .map(|s| (&s.uuid, &s.name))
        .chain(workbook.dashboards.iter().map(|s| (&s.uuid, &s.name)))
        .chain(workbook.stories.iter().map(|s| (&s.uuid, &s.name)));
    for (uuid, name) in sheets {
        if let Some(uuid) = uuid {
            windows.insert(uuid.to_ascii_uppercase(), name.clone());
        }
    }
    for window in &workbook.windows {
        if let Some(uuid) = &window.uuid {
            windows.insert(uuid.to_ascii_uppercase(), window.sheet.as_str().to_owned());
        }
    }
    let mut visit = |zones: &mut Vec<Zone>| visit_buttons(zones, &windows, diagnostics);
    for dashboard in &mut workbook.dashboards {
        visit(&mut dashboard.zones);
        for layout in &mut dashboard.device_layouts {
            visit(&mut layout.zones);
        }
    }
    for story in &mut workbook.stories {
        visit(&mut story.zones);
        for layout in &mut story.device_layouts {
            visit(&mut layout.zones);
        }
    }
}

fn visit_buttons(
    zones: &mut [Zone],
    windows: &BTreeMap<String, String>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for zone in zones {
        if let Some(button) = &mut zone.button
            && let Some(window) = button.action.as_deref().and_then(window_id)
        {
            match windows.get(&window.to_ascii_uppercase()) {
                Some(name) => button.target = Some(SheetRef(name.clone())),
                None => diagnostics.push(
                    Diagnostic::warning(
                        codes::UNRESOLVED_WINDOW,
                        format!("button goes to window {window}, which is not a sheet"),
                    )
                    .with_node(zone.id.clone())
                    .with_location(zone.location.clone()),
                ),
            }
        }
        visit_buttons(&mut zone.children, windows, diagnostics);
    }
}

/// Image paths of zones and buttons that must be packaged assets.
fn assets(workbook: &Workbook, diagnostics: &mut Vec<Diagnostic>) {
    if !workbook.source.packaged {
        return;
    }
    let names: BTreeSet<&str> = workbook
        .assets
        .iter()
        .map(|asset| asset.name.as_str())
        .collect();
    let mut check = |zones: &[Zone]| check_assets(zones, &names, diagnostics);
    for dashboard in &workbook.dashboards {
        check(&dashboard.zones);
        for layout in &dashboard.device_layouts {
            check(&layout.zones);
        }
    }
    for story in &workbook.stories {
        check(&story.zones);
    }
}

fn check_assets(zones: &[Zone], names: &BTreeSet<&str>, diagnostics: &mut Vec<Diagnostic>) {
    for zone in zones {
        let mut paths: Vec<&str> = Vec::new();
        if zone.zone_type == ZoneType::Bitmap {
            paths.extend(zone.param.as_deref());
        }
        if let Some(button) = &zone.button {
            paths.extend(
                button
                    .states
                    .iter()
                    .filter_map(|state| state.image.as_deref()),
            );
        }
        for path in paths {
            let normalized = path.replace('\\', "/");
            if !names.contains(normalized.as_str()) {
                diagnostics.push(
                    Diagnostic::warning(
                        codes::UNRESOLVED_ASSET,
                        format!("image {path:?} is not packaged with the workbook"),
                    )
                    .with_node(zone.id.clone())
                    .with_location(zone.location.clone()),
                );
            }
        }
        check_assets(&zone.children, names, diagnostics);
    }
}

/// Resolves the workbook's references; returns the diagnostics.
pub(crate) fn resolve(workbook: &mut Workbook) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    buttons(workbook, &mut diagnostics);
    assets(workbook, &mut diagnostics);
    let mut resolver = Resolver::new(workbook);
    resolver.worksheets();
    resolver.dashboards();
    resolver.actions();
    resolver.windows();
    for datasource in &workbook.datasources {
        let scope: Vec<&Dependency> = datasource.dependencies.iter().collect();
        let owner = Some(datasource.name.as_str());
        resolver.filters(&datasource.filters, &scope, owner);
        if let Some(extract) = &datasource.extract {
            resolver.filters(&extract.filters, &scope, owner);
        }
    }
    diagnostics.append(&mut resolver.diagnostics);
    diagnostics
}
