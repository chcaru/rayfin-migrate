use crate::decode::{Decoder, Parsed, Use, number};
use crate::error::Reason;
use crate::inventory::{
    Action, ActionKind, AssetRef, Content, Formatting, Rectangle, Scalar, UndecidedValue, Visual,
};
use crate::json::Json;
use crate::{List, Text, budget::Index, query, slicer};

pub(crate) const ROOT_MEMBERS: &[&str] = &[
    "$schema",
    "name",
    "position",
    "parentGroupName",
    "isHidden",
    "visual",
    "visualGroup",
    "filterConfig",
];
pub(crate) const POSITION_MEMBERS: &[&str] =
    &["x", "y", "width", "height", "z", "tabOrder", "angle"];

pub(crate) fn decode(
    d: &mut Decoder<'_>,
    root: &Json,
    out: &mut Visual,
    custom: &Index<()>,
) -> Parsed<()> {
    d.classify(root, "", ROOT_MEMBERS, &[], &[])?;
    let visual = d.get(root, "visual")?;
    let group = d.get(root, "visualGroup")?;
    out.is_group = visual.is_none() && group.is_some();
    // Keep the type and sync reach if a later visual field cannot be read.
    let leaf = visual.filter(|_| group.is_none()).map(|node| {
        let kind = d.text(node, "visualType");
        let header = if let Ok(kind) = &kind {
            out.visual_type = Some(kind.clone());
            let before = (d.s.coverage.json, d.s.coverage.ignored_by_rule);
            let header = slicer::header(d, root, node, kind, out);
            if header.is_err() && kind.as_str() == "slicer" {
                (d.s.coverage.json, d.s.coverage.ignored_by_rule) = before;
            }
            header
        } else {
            Ok(())
        };
        (node, kind, header)
    });
    out.name = Some(d.text(root, "name")?);
    out.parent = d.opt_text(root, "parentGroupName")?;
    out.hidden = d.opt_bool(root, "isHidden")?;
    let pos = d.req(root, "position")?;
    d.classify(pos, "/position", POSITION_MEMBERS, &[], &[])?;
    let (width, height) = (
        dimension(d, pos, "width", "/position/width")?,
        dimension(d, pos, "height", "/position/height")?,
    );
    let (x, y) = (
        number(d.b, d.req(pos, "x")?)?,
        number(d.b, d.req(pos, "y")?)?,
    );
    let z = d.opt_num(pos, "z")?;
    let tab_order = d.opt_num(pos, "tabOrder")?;
    let angle = d.opt_num(pos, "angle")?;
    out.rectangle = width.zip(height).map(|(width, height)| Rectangle {
        width,
        height,
        x,
        y,
        z,
        tab_order,
        angle,
    });
    (out.filters, out.filter_blocker) = query::filters(d, root)?;

    match (leaf, group) {
        (Some((node, kind, header)), None) => {
            let kind = kind?;
            if kind.as_str() != "slicer" {
                return read_leaf(d, node, out, custom, &kind, header);
            }
            let shell = (d.s.coverage.json, d.s.coverage.ignored_by_rule);
            let failure = match read_leaf(d, node, out, custom, &kind, header) {
                Ok(()) => return Ok(()),
                Err(f) if matches!(f.reason, Reason::Limit(_) | Reason::CoverageInvariant) => {
                    return Err(f);
                }
                Err(f) => f,
            };
            // A refused slicer body still has a readable container, type and possibly sync header.
            (d.s.coverage.json, d.s.coverage.ignored_by_rule) = shell;
            for member in d.b.visits(node.members()?.iter()) {
                let (key, value) = d.next(member, node)?;
                if key.as_str() == "visualType"
                    || (key.as_str() == "syncGroup" && out.sync.is_some())
                {
                    d.s.json(Use::Read, 1);
                } else {
                    d.note(value, "/visual", Use::Unhandled)
                        .map_err(|limit| value.fail(limit.into()))?;
                }
            }
            d.find(failure.reason, failure.at, failure.path)
                .map_err(|limit| node.fail(limit.into()))
        }
        (None, Some(node)) if out.is_group => {
            d.classify(
                node,
                "/visualGroup",
                &["displayName", "groupMode", "objects"],
                &[],
                &[],
            )?;
            out.group_label = Some(d.text(node, "displayName")?);
            out.group_mode = Some(
                d.choice(node, "groupMode", &["ScaleMode", "ScrollMode"])?
                    .ok_or_else(|| node.invalid().at_path("/visualGroup/groupMode"))?,
            );
            if let Some(objects) = d.get(node, "objects")? {
                formatting(
                    d,
                    objects,
                    &mut out.formatting,
                    "/visualGroup/objects",
                    FormatScope::Part,
                )?;
            }
            Ok(())
        }
        _ => Err(root.invalid()),
    }
}

fn dimension(
    d: &mut Decoder<'_>,
    position: &Json,
    key: &'static str,
    path: &'static str,
) -> Parsed<Option<f64>> {
    let node = d.req(position, key)?;
    let (value, _) = d.blocking_child(node, path, |d| {
        let value = number(d.b, node)?;
        if value < 0.0 {
            return Err(node.invalid());
        }
        Ok(value)
    })?;
    Ok(value)
}

fn read_leaf(
    d: &mut Decoder<'_>,
    node: &Json,
    out: &mut Visual,
    custom: &Index<()>,
    kind: &Text,
    header: Parsed<()>,
) -> Parsed<()> {
    const PATH: &str = "/visual";
    let query_based = matches!(
        kind.as_str(),
        "card"
            | "cardVisual"
            | "clusteredColumnChart"
            | "clusteredBarChart"
            | "barChart"
            | "lineChart"
            | "tableEx"
            | "pivotTable"
            | "slicer"
    );
    let is_content = matches!(kind.as_str(), "textbox" | "shape" | "image" | "slicer");
    let is_action = matches!(
        kind.as_str(),
        "actionButton" | "pageNavigator" | "bookmarkNavigator"
    );
    if !query_based && !is_content && !is_action {
        header?;
        let known = d.next(custom.get(d.b, kind), node)?.is_some()
            || matches!(
                kind.as_str(),
                "columnChart"
                    | "pieChart"
                    | "donutChart"
                    | "scatterChart"
                    | "areaChart"
                    | "map"
                    | "filledMap"
                    | "gauge"
                    | "kpi"
                    | "multiRowCard"
                    | "treemap"
                    | "waterfallChart"
                    | "funnel"
                    | "advancedSlicerVisual"
                    | "aiNarratives"
                    | "azureMap"
                    | "decompositionTreeVisual"
                    | "hundredPercentStackedBarChart"
                    | "hundredPercentStackedColumnChart"
                    | "keyDriversVisual"
                    | "lineClusteredColumnComboChart"
                    | "lineStackedColumnComboChart"
                    | "ribbonChart"
                    | "shapeMap"
                    | "stackedAreaChart"
            );
        let reason = if known {
            Reason::Unsupported
        } else {
            Reason::UnknownVisual
        };
        return d.diagnose_child(node, "/visual/visualType", reason);
    }
    d.classify(
        node,
        PATH,
        &[
            "visualType",
            "query",
            "objects",
            "visualContainerObjects",
            "syncGroup",
            "drillFilterOtherVisuals",
        ],
        &[],
        &["expansionStates", "autoSelectVisualType"],
    )?;
    if let Some(query) = d.get(node, "query")? {
        let (query, reason) = d.retaining_child(query, "/visual/query", |d| {
            if query_based {
                d.data(|d| query::query(d, query))
            } else {
                Err(query.fail(Reason::Unsupported))
            }
        })?;
        out.query = query.filter(|_| reason.is_none());
    }
    header?;
    if kind.as_str() != "slicer"
        && let Some(sync) = d.get(node, "syncGroup")?
    {
        return Err(sync.fail(Reason::Unsupported).at_path("/visual/syncGroup"));
    }
    out.drill_filter_other_visuals = d.opt_bool(node, "drillFilterOtherVisuals")?;
    out.action = match kind.as_str() {
        "pageNavigator" => Some(Action {
            kind: ActionKind::PageNavigator,
            enabled: None,
            target: None,
        }),
        "bookmarkNavigator" => Some(Action {
            kind: ActionKind::BookmarkNavigator,
            enabled: None,
            target: None,
        }),
        _ => None,
    };
    if let Some(objects) = d.get(node, "objects")? {
        if query_based && kind.as_str() != "slicer" {
            query_objects(d, objects, &mut out.formatting)?;
        } else {
            objects_for_visual(d, objects, kind, out)?;
        }
    }
    out.slicer_objects_read = kind.as_str() == "slicer";
    if let Some(objects) = d.get(node, "visualContainerObjects")? {
        container_objects(d, objects, out)?;
    }
    Ok(())
}

fn container_objects(d: &mut Decoder<'_>, objects: &Json, out: &mut Visual) -> Parsed<()> {
    const PATH: &str = "/visual/visualContainerObjects";
    if !format_members(
        d,
        objects,
        PATH,
        &[
            "title",
            "subTitle",
            "background",
            "visualLink",
            "visualTooltip",
        ],
        &[
            "divider",
            "border",
            "general",
            "header",
            "dropShadow",
            "padding",
            "stylePreset",
            "lockAspect",
            "spacing",
            "visualHeader",
            "visualHeaderTooltip",
        ],
        FormatScope::NonBlocking,
    )? {
        return Ok(());
    }
    format_objects(
        d,
        objects,
        &mut out.formatting,
        PATH,
        false,
        FormatScope::NonBlocking,
    )?;
    let link = d.get(objects, "visualLink")?;
    if let Some(link) = link {
        out.action = d.recover_child(link, "/visual/visualContainerObjects/visualLink", |d| {
            action(d, link)
        })?;
    }
    if let Some(tooltip) = d.get(objects, "visualTooltip")? {
        let conflict = link.is_some() || out.action.is_some();
        let parsed = d.recover_child(
            tooltip,
            "/visual/visualContainerObjects/visualTooltip",
            |d| {
                if conflict {
                    Err(tooltip.fail(Reason::Unsupported))
                } else {
                    tooltip_action(d, tooltip)
                }
            },
        )?;
        if !conflict {
            out.action = parsed.flatten();
        }
    }
    Ok(())
}

fn query_objects(d: &mut Decoder<'_>, objects: &Json, out: &mut List<Formatting>) -> Parsed<()> {
    const PATH: &str = "/visual/objects";
    let Some(members) = d.recover_child(objects, PATH, |_| objects.members())? else {
        return Ok(());
    };
    for member in d.b.visits(members.iter()) {
        let (key, value) = d.next(member, objects)?;
        if LITERAL_FORMATTING_OBJECTS.contains(&key.as_str()) {
            d.s.json(Use::Read, 1);
            continue;
        }
        let reason = match key.as_str() {
            "general" | "lockAspect" | "referenceLabel" => Reason::Unsupported,
            _ => Reason::Unhandled,
        };
        let path = d.next(d.b.member_pointer(PATH, key), value)?;
        d.independent(|d| {
            d.find(reason, value.at, &path)
                .map_err(|limit| value.fail(limit.into()).at_path(PATH))
        })?;
        d.note(value, PATH, Use::Unhandled)
            .map_err(|limit| value.fail(limit.into()).at_path(PATH))?;
    }
    format_objects(d, objects, out, PATH, true, FormatScope::NonBlocking)
}

fn objects_for_visual(
    d: &mut Decoder<'_>,
    objects: &Json,
    kind: &str,
    out: &mut Visual,
) -> Parsed<()> {
    const PATH: &str = "/visual/objects";
    let (object, property) = match kind {
        "textbox" => ("general", "paragraphs"),
        "shape" => ("shape", "tileShape"),
        "image" => ("general", "imageUrl"),
        "slicer" => ("data", "mode"),
        "actionButton" => return button_objects(d, objects, &mut out.formatting, PATH),
        _ => {
            scoped_formatting(
                d,
                objects,
                &mut out.formatting,
                PATH,
                &["title", "subTitle", "background", "section"],
                FormatScope::NonBlocking,
            )?;
            return Ok(());
        }
    };
    let is_slicer = kind == "slicer";
    if is_slicer {
        objects.members().map_err(|failure| failure.at_path(PATH))?;
    }
    let ordinary = [object, "title", "subTitle", "background", "general"];
    let unsupported = ["selection", "shape", "image", "data", "general"];
    if !format_members(
        d,
        objects,
        PATH,
        &ordinary[..if is_slicer { 5 } else { 4 }],
        &unsupported[..if is_slicer { 4 } else { 5 }],
        FormatScope::NonBlocking,
    )? {
        return Ok(());
    }
    format_objects(
        d,
        objects,
        &mut out.formatting,
        PATH,
        false,
        FormatScope::NonBlocking,
    )?;
    if is_slicer && let Some(general) = d.get(objects, "general")? {
        out.selection = slicer::selection(d, general)?;
    }
    if let Some(value) = d.get(objects, object)? {
        out.content = d.recover_child(value, PATH, |d| {
            let props = single_properties(d, value, PATH)?;
            d.independent(|d| {
                d.classify(
                    props,
                    PATH,
                    &[property],
                    &[],
                    &["orientation", "imageFit", "altText"],
                )
            })?;
            let value = d.req(props, property)?;
            match kind {
                "textbox" => paragraphs(d, value).map(Content::Text),
                "image" => asset_reference(d, value, "/visual/objects/general/imageUrl")
                    .map(Content::Image),
                "shape" => tile_shape(d, value),
                "slicer" => text_literal(d, value, PATH).map(Content::Slicer),
                _ => Err(value.fail(Reason::Unsupported).at_path(PATH)),
            }
        })?;
    }
    Ok(())
}

fn tile_shape(d: &mut Decoder<'_>, value: &Json) -> Parsed<Content> {
    let shape = text_literal(d, value, "/visual/objects/shape/tileShape")?;
    // Desktop theme schema 2.149, visual-shape's tileShape.oneOf.
    if matches!(
        shape.as_str(),
        "arrow"
            | "arrowChevron"
            | "arrowPentagon"
            | "heart"
            | "hexagon"
            | "line"
            | "octagon"
            | "oval"
            | "parallelogram"
            | "pentagon"
            | "pill"
            | "rectangle"
            | "rectangleRounded"
            | "rectangleRoundedByPixel"
            | "speechbubbleRectangle"
            | "tabCutCorner"
            | "tabCutTopCorners"
            | "tabCutTopCornersByPixel"
            | "tabRoundCorner"
            | "tabRoundTopCorners"
            | "trapezoid"
            | "triangleIsoc"
            | "triangleRight"
    ) {
        Ok(Content::Shape(shape))
    } else {
        Ok(Content::Undecided(UndecidedValue::TileShape))
    }
}

fn button_objects(
    d: &mut Decoder<'_>,
    node: &Json,
    out: &mut List<Formatting>,
    path: &'static str,
) -> Parsed<()> {
    if !scoped_formatting(
        d,
        node,
        out,
        path,
        &["title", "subTitle", "background", "section", "icon"],
        FormatScope::NonBlocking,
    )? {
        return Ok(());
    }
    if let Some(icon) = d.get(node, "icon")? {
        const ICON: &str = "/visual/objects/icon";
        let props =
            format_properties(d, icon, ICON, &["shapeType"], &[], FormatScope::NonBlocking)?;
        if let Some(props) = props
            && let Some(value) = d.get(props, "shapeType")?
            && let Some(shape) = d.recover_child(value, "/visual/objects/icon/shapeType", |d| {
                text_literal(d, value, "/visual/objects/icon/shapeType")
            })?
        {
            d.push(
                out,
                Formatting {
                    object: "icon",
                    property: "shapeType",
                    value: Scalar::Text(shape),
                },
                value,
            )?;
        }
    }
    Ok(())
}

fn paragraphs(d: &mut Decoder<'_>, node: &Json) -> Parsed<List<List<Text>>> {
    const PATH: &str = "/visual/objects/general/paragraphs";
    let mut text = List::default();
    for paragraph in d.b.visits(d.items(node)?.iter()) {
        let paragraph = d.next(paragraph, node)?;
        d.independent(|d| {
            d.classify(
                paragraph,
                PATH,
                &["textRuns"],
                &[],
                &["horizontalTextAlignment"],
            )
        })?;
        let runs = d.req(paragraph, "textRuns")?;
        let mut lines = List::default();
        for run in d.b.visits(d.items(runs)?.iter()) {
            let run = d.next(run, runs)?;
            d.independent(|d| d.classify(run, PATH, &["value"], &[], &["textStyle", "url"]))?;
            d.push(&mut lines, d.text(run, "value")?, run)?;
        }
        d.push(&mut text, lines, paragraph)?;
    }
    Ok(text)
}

fn asset_reference(d: &mut Decoder<'_>, node: &Json, path: &'static str) -> Parsed<AssetRef> {
    d.classify(node, path, &["expr"], &[], &[])?;
    let expr = d.req(node, "expr")?;
    let Some(resource) = d.get(expr, "ResourcePackageItem")? else {
        return Err(expr.fail(Reason::Unsupported).at_path(path));
    };
    d.classify(expr, path, &["ResourcePackageItem"], &[], &[])?;
    d.classify(
        resource,
        path,
        &["PackageName", "PackageType", "ItemName"],
        &[],
        &[],
    )?;
    if let Some(kind) = d.get(resource, "PackageType")?
        && kind.number(d.b)?.as_u64() != Some(1)
    {
        return Err(kind.fail(Reason::Unsupported).at_path(path));
    }
    Ok(AssetRef {
        package: d.text(resource, "PackageName")?,
        item: d.text(resource, "ItemName")?,
    })
}

const LITERAL_FORMATTING_OBJECTS: &[&str] = &["title", "subTitle", "background", "section"];
const UNMAPPED_FORMATTING_OBJECTS: &[&str] = &[
    "outspacePane",
    "pageInformation",
    "pageSize",
    "displayArea",
    "general",
    "lockAspect",
    "outspace",
    "filterCard",
    "pageRefresh",
    "personalizeVisual",
];

pub(crate) fn formatting(
    d: &mut Decoder<'_>,
    node: &Json,
    out: &mut List<Formatting>,
    path: &'static str,
    scope: FormatScope,
) -> Parsed<()> {
    scoped_formatting(d, node, out, path, LITERAL_FORMATTING_OBJECTS, scope)?;
    Ok(())
}

pub(crate) fn page_formatting(
    d: &mut Decoder<'_>,
    node: &Json,
    out: &mut List<Formatting>,
) -> Parsed<()> {
    const PATH: &str = "/objects";
    if d.recover_child(node, PATH, |_| node.members())?.is_none() {
        return Ok(());
    }
    d.classify_by(node, PATH, LITERAL_FORMATTING_OBJECTS, &[], |key| {
        // These page objects can change labels, data or viewer interactions.
        match key {
            "pageInformation" => Some((true, "/objects/pageInformation")),
            "pageRefresh" => Some((true, "/objects/pageRefresh")),
            "personalizeVisual" => Some((true, "/objects/personalizeVisual")),
            key if UNMAPPED_FORMATTING_OBJECTS.contains(&key) => Some((false, PATH)),
            _ => None,
        }
    })?;
    format_objects(d, node, out, PATH, true, FormatScope::NonBlocking)
}

#[derive(Clone, Copy)]
pub(crate) enum FormatScope {
    Part,
    NonBlocking,
}

impl FormatScope {
    fn parse<T>(
        self,
        d: &mut Decoder<'_>,
        node: &Json,
        path: &'static str,
        read: impl FnOnce(&mut Decoder<'_>) -> Parsed<T>,
    ) -> Parsed<Option<T>> {
        match self {
            Self::Part => read(d).map(Some),
            Self::NonBlocking => d.recover_child(node, path, read),
        }
    }

    fn classify(
        self,
        d: &mut Decoder<'_>,
        node: &Json,
        path: &'static str,
        read: &[&str],
        unsupported: &[&str],
    ) -> Parsed<()> {
        let classify = |d: &mut Decoder<'_>| d.classify(node, path, read, &[], unsupported);
        match self {
            Self::Part => classify(d),
            Self::NonBlocking => d.independent(classify),
        }
    }
}

fn format_members(
    d: &mut Decoder<'_>,
    node: &Json,
    path: &'static str,
    read: &[&str],
    unsupported: &[&str],
    scope: FormatScope,
) -> Parsed<bool> {
    scope
        .parse(d, node, path, |d| {
            scope.classify(d, node, path, read, unsupported)
        })
        .map(|result| result.is_some())
}

fn scoped_formatting(
    d: &mut Decoder<'_>,
    node: &Json,
    out: &mut List<Formatting>,
    path: &'static str,
    recognized: &[&str],
    scope: FormatScope,
) -> Parsed<bool> {
    let readable = format_members(
        d,
        node,
        path,
        recognized,
        UNMAPPED_FORMATTING_OBJECTS,
        scope,
    )?;
    if readable {
        format_objects(d, node, out, path, true, scope)?;
    }
    Ok(readable)
}

fn format_properties<'a>(
    d: &mut Decoder<'_>,
    value: &'a Json,
    path: &'static str,
    read: &[&str],
    unsupported: &[&str],
    scope: FormatScope,
) -> Parsed<Option<&'a Json>> {
    scope.parse(d, value, path, |d| {
        let properties = single_properties(d, value, path)?;
        scope.classify(d, properties, path, read, unsupported)?;
        Ok(properties)
    })
}

fn format_objects(
    d: &mut Decoder<'_>,
    node: &Json,
    out: &mut List<Formatting>,
    path: &'static str,
    section: bool,
    scope: FormatScope,
) -> Parsed<()> {
    for (object, props) in [
        (
            "title",
            &["show", "text", "fontSize", "fontFamily", "alignment"][..],
        ),
        (
            "subTitle",
            &["show", "text", "fontSize", "fontFamily", "alignment"][..],
        ),
        ("background", &["show", "transparency", "color"][..]),
        ("section", &["verticalAlignment"][..]),
    ] {
        if object == "section" && !section {
            continue;
        }
        let Some(value) = d.get(node, object)? else {
            continue;
        };
        let Some(properties) = format_properties(
            d,
            value,
            path,
            props,
            &[
                "fontColor",
                "background",
                "titleWrap",
                "bold",
                "italic",
                "underline",
            ],
            scope,
        )?
        else {
            continue;
        };
        for &property in props {
            if let Some(value) = d.get(properties, property)? {
                let Some(scalar) =
                    scope.parse(d, value, path, |d| property_literal(d, value, path))?
                else {
                    continue;
                };
                d.push(
                    out,
                    Formatting {
                        object,
                        property,
                        value: scalar,
                    },
                    value,
                )?;
            }
        }
    }
    Ok(())
}

fn single_properties<'a>(
    d: &mut Decoder<'_>,
    value: &'a Json,
    path: &'static str,
) -> Parsed<&'a Json> {
    d.items(value)?;
    let object = value
        .len_is_one()
        .map_err(|_| value.fail(Reason::Unsupported).at_path(path))?;
    d.classify(object, path, &["properties"], &[], &["selector"])?;
    if d.get(object, "selector")?.is_some() {
        return Err(object.fail(Reason::Unsupported).at_path(path));
    }
    d.req(object, "properties")
}

fn property_literal(d: &mut Decoder<'_>, node: &Json, path: &'static str) -> Parsed<Scalar> {
    if let Some(solid) = d.get(node, "solid")? {
        d.classify(node, path, &["solid"], &[], &[])?;
        d.classify(solid, path, &["color"], &[], &[])?;
        let color = d.req(solid, "color")?;
        d.classify(color, path, &["expr"], &[], &[])?;
        return query::literal(d, d.req(color, "expr")?, path);
    }
    d.classify(node, path, &["expr"], &[], &[])?;
    query::literal(d, d.req(node, "expr")?, path)
}

fn text_literal(d: &mut Decoder<'_>, node: &Json, path: &'static str) -> Parsed<Text> {
    match property_literal(d, node, path)? {
        Scalar::Text(text) => Ok(text),
        _ => Err(node.invalid().at_path(path)),
    }
}

fn bool_literal(d: &mut Decoder<'_>, node: &Json, path: &'static str) -> Parsed<bool> {
    match property_literal(d, node, path)? {
        Scalar::Boolean(value) => Ok(value),
        _ => Err(node.invalid().at_path(path)),
    }
}

fn action(d: &mut Decoder<'_>, node: &Json) -> Parsed<Action> {
    const PATH: &str = "/visual/visualContainerObjects/visualLink";
    const TYPE: &str = "/visual/visualContainerObjects/visualLink/type";
    let props = single_properties(d, node, PATH)?;
    d.classify(
        props,
        PATH,
        &[
            "show",
            "type",
            "navigationSection",
            "bookmark",
            "webUrl",
            "drillthroughSection",
        ],
        &[],
        &["tooltip", "showDefaultTooltip"],
    )?;
    let enabled = d
        .get(props, "show")?
        .map(|n| bool_literal(d, n, PATH))
        .transpose()?;
    let value = d.req(props, "type")?;
    let Some(expr) = d.get(value, "expr")? else {
        return Err(value.fail(Reason::Unsupported).at_path(TYPE));
    };
    d.classify(value, TYPE, &["expr"], &[], &[])?;
    let Scalar::Text(kind) = query::literal(d, expr, TYPE)? else {
        return Err(value.invalid().at_path(TYPE));
    };
    let (kind, key) = match kind.as_str() {
        "Back" => (ActionKind::Back, None),
        "PageNavigation" => (ActionKind::Page, Some("navigationSection")),
        "Bookmark" => (ActionKind::Bookmark, Some("bookmark")),
        "WebUrl" => (ActionKind::Url, Some("webUrl")),
        "ClearAllSlicers" => (ActionKind::ClearSlicers, None),
        "Drillthrough" => (ActionKind::Drillthrough, Some("drillthroughSection")),
        "Qna" | "ApplyAllSlicers" | "DataFunction" => {
            return Err(value.fail(Reason::Unsupported).at_path(TYPE));
        }
        _ => return Err(value.fail(Reason::Unhandled).at_path(TYPE)),
    };
    for candidate in [
        "navigationSection",
        "bookmark",
        "webUrl",
        "drillthroughSection",
    ] {
        if Some(candidate) != key && d.get(props, candidate)?.is_some() {
            return Err(props.fail(Reason::Unsupported).at_path(PATH));
        }
    }
    let target = key
        .map(|key| text_literal(d, d.req(props, key)?, PATH))
        .transpose()?;
    Ok(Action {
        kind,
        enabled,
        target,
    })
}

fn tooltip_action(d: &mut Decoder<'_>, node: &Json) -> Parsed<Option<Action>> {
    const PATH: &str = "/visual/visualContainerObjects/visualTooltip";
    const TYPE: &str = "/visual/visualContainerObjects/visualTooltip/type";
    let props = single_properties(d, node, PATH)?;
    d.classify_by(
        props,
        PATH,
        &["show", "type", "section"],
        &[],
        |key| match key {
            "sentenceTemplate" => Some((
                false,
                "/visual/visualContainerObjects/visualTooltip/properties/sentenceTemplate",
            )),
            "background"
            | "showSentenceFormat"
            | "showTooltipFieldsOnly"
            | "titleFontColor"
            | "valueFontColor" => Some((true, PATH)),
            _ => None,
        },
    )?;
    let Some(kind) = d.get(props, "type")? else {
        for (key, path) in [
            (
                "show",
                "/visual/visualContainerObjects/visualTooltip/properties/show",
            ),
            (
                "section",
                "/visual/visualContainerObjects/visualTooltip/properties/section",
            ),
        ] {
            if let Some(value) = d.get(props, key)? {
                d.diagnose_child(value, path, Reason::Unsupported)?;
            }
        }
        return Ok(None);
    };
    let enabled = d
        .get(props, "show")?
        .map(|n| bool_literal(d, n, PATH))
        .transpose()?;
    match text_literal(d, kind, TYPE)?.as_str() {
        "Canvas" => {}
        "Default" => return Err(kind.fail(Reason::Unsupported).at_path(TYPE)),
        _ => return Err(kind.fail(Reason::Unhandled).at_path(TYPE)),
    }
    Ok(Some(Action {
        kind: ActionKind::Tooltip,
        enabled,
        target: Some(text_literal(d, d.req(props, "section")?, PATH)?),
    }))
}
