use crate::decode::{Decoder, Parsed, Use};
use crate::error::Reason;
use crate::inventory::{
    BindingParameter, Bookmark, BookmarkOptions, BookmarkOrder, Disposition,
    FieldParameterReportSettings, Ignore, Interaction, Measure, Page, PageBinding, Report,
    Resource, SlowDataSourceSettings, Theme,
};
use crate::json::Json;
use crate::visual::{self, FormatScope};
use crate::{List, Text, query};

pub(crate) fn shortcut(d: &mut Decoder<'_>, root: &Json) -> Parsed<()> {
    d.classify(
        root,
        "",
        &["$schema", "version", "artifacts", "settings"],
        &[],
        &[],
    )?;
    let artifacts = d.req(root, "artifacts")?;
    d.items(artifacts)?;
    let artifact = artifacts.len_is_one()?;
    d.classify(artifact, "/artifacts", &["report"], &[], &[])?;
    d.classify(
        d.req(artifact, "report")?,
        "/artifacts/report",
        &["path"],
        &[],
        &[],
    )?;
    if let Some(settings) = d.get(root, "settings")?
        && settings.present()
    {
        d.classify(
            settings,
            "/settings",
            &[],
            &[("enableAutoRecovery", Ignore::EditorOrPanePresentation)],
            &[],
        )?;
    }
    Ok(())
}

pub(crate) fn pointer(d: &mut Decoder<'_>, root: &Json) -> Parsed<()> {
    d.classify(
        root,
        "",
        &["$schema", "version", "datasetReference"],
        &[],
        &[],
    )?;
    let reference = d.req(root, "datasetReference")?;
    d.data(|d| {
        d.classify(
            reference,
            "/datasetReference",
            &["byPath", "byConnection"],
            &[],
            &[],
        )?;
        if let Some(local) = d.get(reference, "byPath")?.filter(|n| n.present()) {
            d.classify(local, "/datasetReference/byPath", &["path"], &[], &[])?;
        }
        if let Some(remote) = d.get(reference, "byConnection")?.filter(|n| n.present()) {
            const PATH: &str = "/datasetReference/byConnection";
            d.replace_read(remote, PATH, Use::Unhandled)?;
            d.find(Reason::External, remote.at, PATH)
                .map_err(|e| remote.fail(e.into()))?;
        }
        Ok(())
    })
}

pub(crate) fn report(d: &mut Decoder<'_>, node: &Json) -> Parsed<Report> {
    d.classify(
        node,
        "",
        &[
            "$schema",
            "themeCollection",
            "filterConfig",
            "objects",
            "settings",
            "slowDataSourceSettings",
            "resourcePackages",
            "publicCustomVisuals",
            "organizationCustomVisuals",
        ],
        &[],
        &["dataSourceVariables"],
    )?;
    let (filters, filter_blocker) = query::filters(d, node)?;
    let mut report = Report {
        filters,
        filter_blocker,
        ..Report::default()
    };
    if let Some(objects) = d.get(node, "objects")? {
        visual::formatting(
            d,
            objects,
            &mut report.formatting,
            "/objects",
            FormatScope::NonBlocking,
        )?;
    }
    if let Some(settings) = d.get(node, "settings")? {
        d.recover_child(settings, "/settings", |d| {
            report_settings(d, settings, &mut report)
        })?;
    }
    report.slow_data_source_settings = optional_setting(
        d,
        node,
        "slowDataSourceSettings",
        "/slowDataSourceSettings",
        slow_data_source_settings,
    )?;
    if let Some(names) = d.get(node, "publicCustomVisuals")? {
        report.custom_visuals = d.texts(names)?;
    }
    if let Some(org) = d.get(node, "organizationCustomVisuals")? {
        for item in d.b.visits(d.items(org)?.iter()) {
            let item = d.next(item, org)?;
            d.classify(
                item,
                "/organizationCustomVisuals",
                &["name"],
                &[("path", Ignore::UnusedPayload)],
                &["disabled"],
            )?;
            d.push(&mut report.custom_visuals, d.text(item, "name")?, item)?;
        }
    }
    if let Some(packages) = d.get(node, "resourcePackages")? {
        resources(d, packages, &mut report)?;
    }
    let themes = d.req(node, "themeCollection")?;
    const PATH: &str = "/themeCollection";
    d.classify(themes, PATH, &["baseTheme", "customTheme"], &[], &[])?;
    for (key, path, custom) in [
        ("baseTheme", "/themeCollection/baseTheme/name", false),
        ("customTheme", "/themeCollection/customTheme/name", true),
    ] {
        if let Some(theme) = d.get(themes, key)? {
            d.classify(
                theme,
                PATH,
                &["name", "type", "reportVersionAtImport"],
                &[],
                &[],
            )?;
            let versions = d.req(theme, "reportVersionAtImport")?;
            d.classify(versions, PATH, &["visual", "page", "report"], &[], &[])?;
            let name = d.req(theme, "name")?;
            d.push(
                &mut report.themes,
                Theme {
                    status: Disposition {
                        read: true,
                        refused_by: None,
                        position: d.position(name, path)?,
                    },
                    custom,
                    name: name.text()?.clone(),
                    kind: d
                        .choice(theme, "type", &["RegisteredResources", "SharedResources"])?
                        .ok_or_else(|| theme.invalid())?,
                    versions: [
                        d.text(versions, "visual")?,
                        d.text(versions, "page")?,
                        d.text(versions, "report")?,
                    ],
                    palette: None,
                    display_name: None,
                },
                theme,
            )?;
        }
    }
    Ok(report)
}

fn report_settings(d: &mut Decoder<'_>, settings: &Json, report: &mut Report) -> Parsed<()> {
    const PATH: &str = "/settings";
    const DRILL: &str = "defaultDrillFilterOtherVisuals";
    const UNITS: &str = "defaultDisplayUnitsToNone";
    const DATA_FILTER: &str = "defaultFilterActionIsDataFilter";
    const AGGREGATE: &str = "useDefaultAggregateDisplayName";
    const PERSISTENCE: &str = "isPersistentUserStateDisabled";
    const PARAMETER: &str = "fieldParameterReportSettings";
    d.classify_by(
        settings,
        PATH,
        &[
            DRILL,
            UNITS,
            DATA_FILTER,
            AGGREGATE,
            "locale",
            PERSISTENCE,
            PARAMETER,
        ],
        &[],
        unsupported_setting,
    )?;
    let mut boolean = |key, path| setting_bool(d, settings, key, path);
    report.default_drill_filter_other_visuals =
        boolean(DRILL, "/settings/defaultDrillFilterOtherVisuals")?;
    report.default_display_units_to_none = boolean(UNITS, "/settings/defaultDisplayUnitsToNone")?;
    report.default_filter_action_is_data_filter =
        boolean(DATA_FILTER, "/settings/defaultFilterActionIsDataFilter")?;
    report.use_default_aggregate_display_name =
        boolean(AGGREGATE, "/settings/useDefaultAggregateDisplayName")?;
    report.is_persistent_user_state_disabled =
        boolean(PERSISTENCE, "/settings/isPersistentUserStateDisabled")?;
    report.locale = optional_setting(d, settings, "locale", "/settings/locale", |_, value| {
        value.text().cloned()
    })?;
    const FIELD_PATH: &str = "/settings/fieldParameterReportSettings";
    report.field_parameter_report_settings =
        optional_setting(d, settings, PARAMETER, FIELD_PATH, |d, parameters| {
            const SKIP: &str = "skipHierarchyLevelPersistence";
            d.classify(parameters, FIELD_PATH, &[SKIP], &[], &[])?;
            Ok(FieldParameterReportSettings {
                skip_hierarchy_level_persistence: setting_bool(
                    d,
                    parameters,
                    SKIP,
                    "/settings/fieldParameterReportSettings/skipHierarchyLevelPersistence",
                )?,
            })
        })?;
    Ok(())
}

fn slow_data_source_settings(
    d: &mut Decoder<'_>,
    settings: &Json,
) -> Parsed<SlowDataSourceSettings> {
    const PATH: &str = "/slowDataSourceSettings";
    const HIGHLIGHT: &str = "isCrossHighlightingDisabled";
    const SLICERS: &str = "isSlicerSelectionsButtonEnabled";
    const FILTERS: &str = "isFilterSelectionsButtonEnabled";
    const FIELDS: &str = "isFieldWellButtonEnabled";
    const APPLY_ALL: &str = "isApplyAllButtonEnabled";
    d.classify(
        settings,
        PATH,
        &[HIGHLIGHT, SLICERS, FILTERS, FIELDS, APPLY_ALL],
        &[],
        &[],
    )?;
    let mut boolean = |key, path| setting_bool(d, settings, key, path);
    Ok(SlowDataSourceSettings {
        is_cross_highlighting_disabled: boolean(
            HIGHLIGHT,
            "/slowDataSourceSettings/isCrossHighlightingDisabled",
        )?,
        is_slicer_selections_button_enabled: boolean(
            SLICERS,
            "/slowDataSourceSettings/isSlicerSelectionsButtonEnabled",
        )?,
        is_filter_selections_button_enabled: boolean(
            FILTERS,
            "/slowDataSourceSettings/isFilterSelectionsButtonEnabled",
        )?,
        is_field_well_button_enabled: boolean(
            FIELDS,
            "/slowDataSourceSettings/isFieldWellButtonEnabled",
        )?,
        is_apply_all_button_enabled: boolean(
            APPLY_ALL,
            "/slowDataSourceSettings/isApplyAllButtonEnabled",
        )?,
    })
}

fn optional_setting<T>(
    d: &mut Decoder<'_>,
    settings: &Json,
    key: &str,
    path: &'static str,
    parse: impl FnOnce(&mut Decoder<'_>, &Json) -> Parsed<T>,
) -> Parsed<Option<T>> {
    let Some(value) = d.get(settings, key)? else {
        return Ok(None);
    };
    d.recover_child(value, path, |d| parse(d, value))
}

fn setting_bool(
    d: &mut Decoder<'_>,
    settings: &Json,
    key: &str,
    path: &'static str,
) -> Parsed<Option<bool>> {
    optional_setting(d, settings, key, path, |_, value| value.bool())
}

fn unsupported_setting(key: &str) -> Option<(bool, &'static str)> {
    // report 3.3.0, ExplorationSettings. These settings control the Power BI host.
    macro_rules! setting_paths {
        ($($key:literal),+ $(,)?) => {
            match key {
                $($key => Some((false, concat!("/settings/", $key))),)+
                _ => None,
            }
        };
    }
    setting_paths! {
        "allowAutomatedInsightsNotification",
        "allowChangeFilterTypes",
        "allowInlineExploration",
        "customMemoryLimit",
        "customTimeoutLimit",
        "defaultDataExplorePerspective",
        "disableFilterPaneSearch",
        "enableDeveloperMode",
        "exportDataMode",
        "filterPaneHiddenInEditMode",
        "hideVisualContainerHeader",
        "isReportAnnotationsDisabled",
        "pagesPosition",
        "pauseQueries",
        "queryLimitOption",
        "useCrossReportDrillthrough",
        "useEnhancedTooltips",
        "useScaledTooltips",
        "useStylableVisualContainerHeader",
    }
}

fn resources(d: &mut Decoder<'_>, node: &Json, report: &mut Report) -> Parsed<()> {
    const PATH: &str = "/resourcePackages";
    for package in d.b.visits(d.items(node)?.iter()) {
        let package = d.next(package, node)?;
        d.classify(
            package,
            PATH,
            &["name", "type", "items", "disabled"],
            &[("id", Ignore::AuthoringMetadata)],
            &[],
        )?;
        let name = d.text(package, "name")?;
        let kind = d
            .choice(
                package,
                "type",
                &[
                    "RegisteredResources",
                    "SharedResources",
                    "CustomVisual",
                    "OrganizationalStoreCustomVisual",
                ],
            )?
            .ok_or_else(|| package.invalid())?;
        if matches!(
            kind.as_str(),
            "CustomVisual" | "OrganizationalStoreCustomVisual"
        ) {
            d.push(&mut report.custom_visuals, name.clone(), package)?;
        }
        let disabled = d.opt_bool(package, "disabled")?;
        let items = d.req(package, "items")?;
        for item in d.b.visits(d.items(items)?.iter()) {
            let item = d.next(item, items)?;
            const ITEM: &str = "/resourcePackages/items";
            let (mut item_name, mut item_kind, mut item_path) = (None, None, None);
            let status = d.item(item, ITEM, |d| {
                d.classify(
                    item,
                    ITEM,
                    &["name", "type", "path"],
                    &[("id", Ignore::AuthoringMetadata)],
                    &[],
                )?;
                item_name = resource_text(d, item, "name", "/resourcePackages/items/name")?
                    .map(|(_, name)| name.clone());
                item_path = resource_text(d, item, "path", "/resourcePackages/items/path")?
                    .map(|(_, path)| path.clone());
                const TYPE: &str = "/resourcePackages/items/type";
                let Some((item_type, kind)) = resource_text(d, item, "type", TYPE)? else {
                    return Ok(());
                };
                item_kind = Some(kind.clone());
                let reason = match kind.as_str() {
                    "Image" | "BaseTheme" | "CustomTheme" => None,
                    "CustomVisualJavascript"
                    | "CustomVisualsCss"
                    | "CustomVisualScreenshot"
                    | "CustomVisualIcon"
                    | "CustomVisualWatermark"
                    | "CustomVisualMetadata"
                    | "ShapeMap"
                    | "DashboardTheme"
                    | "DashboardBaseTheme"
                    | "HighContrastTheme"
                    | "AppNavigation"
                    | "AppTheme"
                    | "AppBaseTheme" => Some(Reason::Unsupported),
                    _ => Some(Reason::Unhandled),
                };
                if let Some(reason) = reason {
                    d.diagnose_child(item_type, TYPE, reason)?;
                }
                Ok(())
            })?;
            d.push(
                &mut report.resources,
                Resource {
                    status,
                    package: name.clone(),
                    package_type: kind.clone(),
                    name: item_name,
                    kind: item_kind,
                    path: item_path,
                    disabled,
                    payload: None,
                },
                item,
            )?;
        }
    }
    Ok(())
}

fn resource_text<'a>(
    d: &mut Decoder<'_>,
    item: &'a Json,
    key: &'static str,
    path: &'static str,
) -> Parsed<Option<(&'a Json, &'a Text)>> {
    if let Some(value) = d.get(item, key)? {
        if let Ok(text) = value.text() {
            return Ok(Some((value, text)));
        }
        d.diagnose_child(value, path, Reason::Invalid)?;
    } else {
        d.find(Reason::Invalid, item.at, path)
            .map_err(|limit| item.fail(limit.into()).at_path(path))?;
    }
    Ok(None)
}

#[derive(Default)]
pub(crate) struct PageOrder {
    pub(crate) names: List<Text>,
    pub(crate) landing: Option<Text>,
    pub(crate) active: Option<Text>,
}

pub(crate) fn page_order(d: &mut Decoder<'_>, node: &Json) -> Parsed<PageOrder> {
    d.classify(
        node,
        "",
        &["$schema", "pageOrder", "activePageName", "landingPageName"],
        &[],
        &[],
    )?;
    Ok(PageOrder {
        names: d
            .get(node, "pageOrder")?
            .map(|v| d.texts(v))
            .transpose()?
            .unwrap_or_default(),
        landing: d.opt_text(node, "landingPageName")?,
        active: d.opt_text(node, "activePageName")?,
    })
}

pub(crate) fn page(d: &mut Decoder<'_>, node: &Json, page: &mut Page) -> Parsed<()> {
    d.classify(
        node,
        "",
        &[
            "$schema",
            "name",
            "displayName",
            "displayOption",
            "width",
            "height",
            "type",
            "visibility",
            "filterConfig",
            "pageBinding",
            "visualInteractions",
            "objects",
        ],
        &[],
        &["autoPageGenerationConfig"],
    )?;
    page.name = Some(d.text(node, "name")?);
    page.display_name = Some(d.text(node, "displayName")?);
    page.display_option = Some(
        d.choice(
            node,
            "displayOption",
            &["FitToPage", "FitToWidth", "ActualSize", "ActualSizeTopLeft"],
        )?
        .ok_or_else(|| node.invalid().at_path("/displayOption"))?,
    );
    page.width = d.opt_num(node, "width")?;
    page.height = d.opt_num(node, "height")?;
    if [page.width, page.height]
        .into_iter()
        .flatten()
        .any(|n| n < 0.0)
    {
        return Err(node.invalid());
    }
    page.kind = d.choice(node, "type", &["Drillthrough", "Tooltip"])?;
    page.visibility = d.choice(node, "visibility", &["AlwaysVisible", "HiddenInViewMode"])?;
    (page.filters, page.filter_blocker) = query::filters(d, node)?;
    page.binding = d
        .get(node, "pageBinding")?
        .map(|value| d.data(|d| binding(d, value)))
        .transpose()?;
    if let Some(objects) = d.get(node, "objects")? {
        visual::page_formatting(d, objects, &mut page.formatting)?;
    }
    if let Some(interactions) = d.get(node, "visualInteractions")? {
        for item in d.b.visits(d.items(interactions)?.iter()) {
            let item = d.next(item, interactions)?;
            d.classify(
                item,
                "/visualInteractions",
                &["source", "target", "type"],
                &[],
                &[],
            )?;
            d.push(
                &mut page.interactions,
                Interaction {
                    source: d.text(item, "source")?,
                    target: d.text(item, "target")?,
                    kind: d
                        .choice(
                            item,
                            "type",
                            &["Default", "DataFilter", "HighlightFilter", "NoFilter"],
                        )?
                        .ok_or_else(|| item.invalid())?,
                    resolved: false,
                },
                item,
            )?;
        }
    }
    Ok(())
}

fn binding(d: &mut Decoder<'_>, node: &Json) -> Parsed<PageBinding> {
    const PATH: &str = "/pageBinding";
    d.classify(
        node,
        PATH,
        &[
            "name",
            "type",
            "referenceScope",
            "acceptsFilterContext",
            "parameters",
        ],
        &[],
        &[],
    )?;
    let mut parameters = List::default();
    if let Some(arr) = d.get(node, "parameters")? {
        for item in d.b.visits(d.items(arr)?.iter()) {
            let item = d.next(item, arr)?;
            d.classify(
                item,
                "/pageBinding/parameters",
                &["name", "boundFilter", "asAggregation", "fieldExpr"],
                &[],
                &["qnaSingleSelectRequired"],
            )?;
            let field = d
                .get(item, "fieldExpr")?
                .map(|field| query::field(d, field))
                .transpose()?;
            d.push(
                &mut parameters,
                BindingParameter {
                    field,
                    name: d.text(item, "name")?,
                    bound_filter: d.opt_text(item, "boundFilter")?,
                    as_aggregation: d.opt_bool(item, "asAggregation")?,
                },
                item,
            )?;
        }
    }
    Ok(PageBinding {
        name: d.text(node, "name")?,
        parameters,
        kind: d
            .choice(node, "type", &["Default", "Drillthrough", "Tooltip"])?
            .ok_or_else(|| node.invalid())?,
        reference_scope: d.choice(node, "referenceScope", &["Default", "CrossReport"])?,
        accepts_filter_context: d.choice(node, "acceptsFilterContext", &["Default", "None"])?,
    })
}

pub(crate) fn bookmark(d: &mut Decoder<'_>, node: &Json, out: &mut Bookmark) -> Parsed<()> {
    d.classify(
        node,
        "",
        &[
            "$schema",
            "name",
            "displayName",
            "options",
            "explorationState",
        ],
        &[],
        &[],
    )?;
    out.name = Some(d.text(node, "name")?);
    out.display_name = Some(d.text(node, "displayName")?);
    if let Some(options) = d.get(node, "options")? {
        d.classify(
            options,
            "/options",
            &[
                "applyOnlyToTargetVisuals",
                "targetVisualNames",
                "suppressActiveSection",
                "suppressData",
                "suppressDisplay",
            ],
            &[],
            &[],
        )?;
        out.options = BookmarkOptions {
            apply_only_to_targets: d.opt_bool(options, "applyOnlyToTargetVisuals")?,
            suppress_active_section: d.opt_bool(options, "suppressActiveSection")?,
            suppress_data: d.opt_bool(options, "suppressData")?,
            suppress_display: d.opt_bool(options, "suppressDisplay")?,
            targets: d
                .get(options, "targetVisualNames")?
                .map(|n| d.texts(n))
                .transpose()?
                .unwrap_or_default(),
        };
    }
    let state = d.req(node, "explorationState")?;
    const PATH: &str = "/explorationState";
    d.classify(
        state,
        PATH,
        &["version", "activeSection", "sections"],
        &[],
        &["filters", "objects", "dataSourceVariables"],
    )?;
    out.page = Some(d.text(state, "activeSection")?);
    out.state_version = Some(d.text(state, "version")?);
    let sections = d.req(state, "sections")?;
    for entry in d.b.visits(sections.members()?.iter()) {
        let (name, section) = d.next(entry, sections)?;
        d.s.json(Use::Read, 1);
        d.classify(
            section,
            PATH,
            &["visualContainers"],
            &[],
            &["filters", "visualContainerGroups"],
        )?;
        if d.req(section, "visualContainers")?
            .members()?
            .iter()
            .next()
            .is_some()
        {
            return Err(section.fail(Reason::Unsupported).at_path(PATH));
        }
        d.push(&mut out.sections, name.clone(), section)?;
    }
    Ok(())
}

pub(crate) fn bookmark_order(d: &mut Decoder<'_>, node: &Json) -> Parsed<List<BookmarkOrder>> {
    d.classify(node, "", &["$schema", "items"], &[], &[])?;
    let items = d.req(node, "items")?;
    let mut out = List::default();
    for item in d.b.visits(d.items(items)?.iter()) {
        let item = d.next(item, items)?;
        let mut children = List::default();
        let child_items = d.get(item, "children")?;
        let display_name = if let Some(child_items) = child_items {
            d.classify(
                item,
                "/items",
                &["name", "displayName", "children"],
                &[],
                &[],
            )?;
            for child in d.b.visits(d.items(child_items)?.iter()) {
                let child = d.next(child, child_items)?;
                d.classify(child, "/items/children", &["name"], &[], &[])?;
                d.push(
                    &mut children,
                    BookmarkOrder {
                        name: d.text(child, "name")?,
                        display_name: None,
                        children: List::default(),
                    },
                    child,
                )?;
            }
            Some(d.text(item, "displayName")?)
        } else {
            d.classify(item, "/items", &["name"], &[], &[])?;
            None
        };
        d.push(
            &mut out,
            BookmarkOrder {
                name: d.text(item, "name")?,
                display_name,
                children,
            },
            item,
        )?;
    }
    Ok(out)
}

pub(crate) fn extensions(d: &mut Decoder<'_>, node: &Json) -> Parsed<List<Measure>> {
    d.classify(node, "", &["$schema", "name", "entities"], &[], &[])?;
    let extension = d.text(node, "name")?;
    let mut out = List::default();
    let Some(entities) = d.get(node, "entities")? else {
        return Ok(out);
    };
    for entity in d.b.visits(d.items(entities)?.iter()) {
        let entity = d.next(entity, entities)?;
        d.classify(entity, "/entities", &["name", "measures"], &[], &[])?;
        let entity_name = d.text(entity, "name")?;
        let Some(measures) = d.get(entity, "measures")? else {
            continue;
        };
        for measure in d.b.visits(d.items(measures)?.iter()) {
            let measure = d.next(measure, measures)?;
            const PATH: &str = "/entities/measures";
            d.classify(
                measure,
                PATH,
                &["name", "dataType", "expression", "formatString", "hidden"],
                &[
                    ("description", Ignore::AuthoringMetadata),
                    ("displayFolder", Ignore::AuthoringMetadata),
                ],
                &["dataCategory", "measureTemplate", "references"],
            )?;
            let expression = d.text(measure, "expression")?;
            d.replace_read(d.req(measure, "expression")?, PATH, Use::Generic)?;
            d.push(
                &mut out,
                Measure {
                    extension: extension.clone(),
                    entity: entity_name.clone(),
                    name: d.text(measure, "name")?,
                    data_type: d.text(measure, "dataType")?,
                    expression,
                    format: d.opt_text(measure, "formatString")?,
                    hidden: d.opt_bool(measure, "hidden")?,
                },
                measure,
            )?;
        }
    }
    Ok(out)
}

pub(crate) fn palette(d: &mut Decoder<'_>, node: &Json) -> Parsed<(Text, Option<List<Text>>)> {
    d.classify_by(
        node,
        "",
        &["name", "dataColors"],
        &[("$schema", Ignore::AuthoringMetadata)],
        |key| {
            [
                "visualStyles",
                "textClasses",
                "background",
                "foreground",
                "tableAccent",
                "accent",
                "backgroundDark",
                "backgroundLight",
                "backgroundNeutral",
                "bad",
                "center",
                "disabledText",
                "foregroundNeutralLight",
                "foregroundNeutralSecondary",
                "foregroundNeutralTertiary",
                "good",
                "hyperlink",
                "icons",
                "maximum",
                "minimum",
                "neutral",
                "null",
                "secondaryBackground",
                "shapeStroke",
                "visitedHyperlink",
            ]
            .contains(&key)
            .then_some((false, ""))
        },
    )?;
    let name = d.text(node, "name")?;
    let Some(colors) = d.get(node, "dataColors")? else {
        return Ok((name, None));
    };
    const PATH: &str = "/dataColors";
    let Ok(items) = d.items(colors) else {
        d.refuse_element(colors, PATH)?;
        return Ok((name, None));
    };
    let mut palette = List::default();
    for item in d.b.visits(items.iter()) {
        let item = d.next(item, colors)?;
        if let Ok(color) = item.text()
            && let Some(hex) = color.strip_prefix('#')
            && matches!(hex.len(), 3 | 6 | 8)
            && hex.as_bytes().iter().all(u8::is_ascii_hexdigit)
        {
            d.push(&mut palette, color.clone(), item)?;
        } else {
            d.refuse_element(item, PATH)?;
        }
    }
    Ok((name, Some(palette)))
}
