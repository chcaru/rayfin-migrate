//! Dashboards, stories, zones and device layouts.

use rfm_ir::NodeId;
use rfm_ir::workbook::dashboard::{
    Button, ButtonState, Dashboard, DeviceLayout, Flipboard, Sizing, Story, StoryPoint, Zone,
};
use rfm_ir::workbook::reference::SheetRef;
use rfm_ir::workbook::{LayoutDirection, SizingMode, ZoneType, kind};
use roxmltree::Node;

use super::cx::{self, Cx};
use super::worksheet::{layout_options, simple_id};
use super::{fields, style, text};

/// Zone attributes kept verbatim in [`Zone::options`].
const ZONE_OPTIONS: &[&str] = &[
    "custom-title",
    "forceUpdate",
    "hide-readout",
    "is-centered",
    "is-scaled",
    "layout-strategy-id",
    "leg-item-layout",
    "paired-zone-id",
    "pane-specification-id",
    "removable",
    "show-apply",
    "show-caption",
    "show-domain",
    "show-null-ctrls",
    "show-search",
    "single-line",
];

/// A dashboard or a story, as `<dashboard>` elements are either.
pub(crate) enum Sheet {
    /// A dashboard.
    Dashboard(Dashboard),
    /// A story (`type='storyboard'`).
    Story(Story),
}

/// Reads a `dashboard` element.
pub(crate) fn dashboard<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
) -> Option<Sheet> {
    cx.take(node);
    let Some(name) = cx.string(node, "name") else {
        cx.missing(node, "name");
        return None;
    };
    let is_story = match cx.attr(node, "type") {
        None => false,
        Some("storyboard") => true,
        Some(other) => {
            cx.warn(
                super::codes::UNKNOWN_VALUE,
                format!("dashboard type {other:?} is not known; read as a dashboard"),
                node,
            );
            false
        }
    };
    let id = cx.unique(
        NodeId::root(
            if is_story {
                kind::STORY
            } else {
                kind::DASHBOARD
            },
            &name,
        ),
        node,
    );
    let uuid = simple_id(cx, node);
    let (title, caption) = layout_options(cx, node);
    if caption.is_some() {
        cx.warn(
            super::codes::INFORMATION_LOST,
            "a dashboard caption is not kept".to_owned(),
            node,
        );
    }
    let dashboard_sizing = sizing(cx, node);
    let mut zones = Vec::new();
    if let Some(container) = cx.child(node, "zones") {
        zones = zone_list(cx, container, &id);
    }
    let mut device_layouts = Vec::new();
    for container in cx.children(node, "devicelayouts") {
        for layout in cx.children(container, "devicelayout") {
            cx.take(layout);
            let layout_name = cx.string(layout, "name").unwrap_or_default();
            let layout_id = cx.unique(id.child(kind::DEVICE_LAYOUT, &layout_name), layout);
            let layout_sizing = sizing(cx, layout);
            let zones = match cx.child(layout, "zones") {
                Some(container) => zone_list(cx, container, &layout_id),
                None => Vec::new(),
            };
            device_layouts.push(DeviceLayout {
                location: cx.location(layout),
                id: layout_id,
                name: layout_name,
                auto_generated: cx.bool(layout, "auto-generated"),
                sizing: layout_sizing,
                zones,
            });
        }
    }
    let datasources = fields::datasource_uses(cx, node);
    let dependencies = fields::dependencies(cx, node, &id);
    let style = style::style_child(cx, node);
    let enable_sort_zone_taborder = cx.bool(node, "enable-sort-zone-taborder");
    let location = cx.location(node);
    if is_story {
        if enable_sort_zone_taborder.is_some() {
            cx.warn(
                super::codes::INFORMATION_LOST,
                "enable-sort-zone-taborder is not kept for a story".to_owned(),
                node,
            );
        }
        let mut points = Vec::new();
        collect_points(cx, node, &id, &mut points);
        Some(Sheet::Story(Story {
            id,
            location,
            name,
            uuid,
            sizing: dashboard_sizing,
            zones,
            points,
            title,
            device_layouts,
            datasources,
            dependencies,
            style,
        }))
    } else {
        Some(Sheet::Dashboard(Dashboard {
            id,
            location,
            name,
            uuid,
            title,
            sizing: dashboard_sizing,
            enable_sort_zone_taborder,
            zones,
            device_layouts,
            datasources,
            dependencies,
            style,
        }))
    }
}

/// Reads the `<size>` child of a dashboard or device layout.
fn sizing<'a, 'input>(cx: &mut Cx<'a, 'input>, node: Node<'a, 'input>) -> Sizing {
    let Some(size) = cx.child(node, "size") else {
        return Sizing {
            mode: SizingMode::Automatic,
            explicit: false,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            preset_index: None,
        };
    };
    let min_width = cx.int(size, "minwidth");
    let min_height = cx.int(size, "minheight");
    let max_width = cx.int(size, "maxwidth");
    let max_height = cx.int(size, "maxheight");
    let written = cx.vocab(
        size,
        "sizing-mode",
        SizingMode::from_xml,
        SizingMode::is_unknown,
    );
    let explicit = written.is_some();
    let mode = written.unwrap_or(if min_width == max_width && min_height == max_height {
        SizingMode::Fixed
    } else {
        SizingMode::Range
    });
    Sizing {
        mode,
        explicit,
        min_width,
        min_height,
        max_width,
        max_height,
        preset_index: cx.string(size, "preset-index"),
    }
}

/// Reads the top-level zones of a `zones` element: the first is the tiled root, the others
/// float.
fn zone_list<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    container: Node<'a, 'input>,
    owner: &NodeId,
) -> Vec<Zone> {
    cx.children(container, "zone")
        .into_iter()
        .enumerate()
        .map(|(index, node)| zone(cx, node, owner, index > 0, 0))
        .collect()
}

fn zone<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    owner: &NodeId,
    floating: bool,
    depth: usize,
) -> Zone {
    cx.take(node);
    let zone_id = cx.int(node, "id");
    let segment = match zone_id {
        Some(zone_id) => zone_id.to_string(),
        None => format!("@{}", cx.location(node).line),
    };
    let id = cx.unique(owner.child(kind::ZONE, &segment), node);
    let name = cx.string(node, "name");
    let zone_type = match cx.attr(node, "type-v2").or_else(|| cx.attr(node, "type")) {
        Some(value) => {
            let zone_type = ZoneType::from_xml(value);
            if zone_type.is_unknown() {
                cx.warn(
                    super::codes::UNKNOWN_VALUE,
                    format!("zone type {value:?} is not known"),
                    node,
                );
            }
            zone_type
        }
        None if name.is_some() => ZoneType::Worksheet,
        None => {
            cx.missing(node, "type");
            ZoneType::Unknown(String::new())
        }
    };
    let worksheet = (zone_type == ZoneType::Worksheet)
        .then(|| name.clone().map(SheetRef))
        .flatten();
    let mut direction = None;
    let mut field = None;
    let mut param = None;
    if let Some(value) = cx.attr(node, "param") {
        match zone_type {
            ZoneType::LayoutFlow => {
                direction = cx.vocab(
                    node,
                    "param",
                    LayoutDirection::from_xml,
                    LayoutDirection::is_unknown,
                );
            }
            // The legend of a color by several fields lists them one per line; it is the
            // legend of the combination, which names its first field.
            ZoneType::Color if value.trim().lines().nth(1).is_some() => {
                let first = value.trim().lines().next().unwrap_or_default();
                field = fields::parse_field(cx, node, first);
                if field.is_none() {
                    param = Some(value.to_owned());
                }
            }
            ZoneType::Filter
            | ZoneType::ParamCtrl
            | ZoneType::Color
            | ZoneType::Size
            | ZoneType::Shape
            | ZoneType::Map
            | ZoneType::Highlighter => {
                field = fields::parse_field(cx, node, value);
                if field.is_none() {
                    param = Some(value.to_owned());
                }
            }
            _ => param = Some(value.to_owned()),
        }
    }
    let options = cx.attrs_named(node, ZONE_OPTIONS);
    let text = text::child(cx, node);
    let style = cx
        .child(node, "zone-style")
        .map(|zone_style| style::formats(cx, zone_style))
        .unwrap_or_default();
    let button = cx
        .child(node, "button")
        .map(|button| self::button(cx, button));
    let flipboard = cx.child(node, "flipboard").map(|flipboard| Flipboard {
        active_id: cx.string(flipboard, "active-id"),
        nav_type: cx.string(flipboard, "nav-type"),
        show_nav_arrows: cx.bool(flipboard, "show-nav-arrows"),
    });
    let children = if depth >= cx.max_depth {
        if cx::elements(node).any(|child| cx::local(child) == "zone") {
            cx.too_deep(node);
        }
        Vec::new()
    } else {
        cx.children(node, "zone")
            .into_iter()
            .map(|child| zone(cx, child, &id, false, depth + 1))
            .collect()
    };
    Zone {
        location: cx.location(node),
        id,
        zone_id,
        zone_type,
        name,
        worksheet,
        x: cx.int(node, "x"),
        y: cx.int(node, "y"),
        w: cx.int(node, "w"),
        h: cx.int(node, "h"),
        floating,
        direction,
        field,
        param,
        mode: cx.string(node, "mode"),
        values: cx.string(node, "values"),
        url: cx.string(node, "url"),
        alt_text: cx.string(node, "alt-text"),
        hidden: cx.bool(node, "hidden-by-user").unwrap_or(false),
        show_title: cx.bool(node, "show-title"),
        fixed_size: cx.int(node, "fixed-size"),
        is_fixed: cx.bool(node, "is-fixed"),
        options,
        text,
        style,
        button,
        flipboard,
        children,
    }
}

fn button<'a, 'input>(cx: &mut Cx<'a, 'input>, node: Node<'a, 'input>) -> Button {
    let toggle_action = cx.child_text(node, "toggle-action");
    let toggled_zones = toggle_action
        .as_deref()
        .map(|action| toggled_zones(cx, node, action))
        .unwrap_or_default();
    let states = cx
        .children(node, "button-visual-state")
        .into_iter()
        .map(|state| ButtonState {
            image: cx.child_text(state, "image-path"),
            caption: cx.child_text(state, "caption"),
            tooltip: cx.child_text(state, "tooltip-text"),
            font: cx
                .child(state, "button-caption-font-style")
                .map(|font| cx.all_attrs(font))
                .unwrap_or_default(),
        })
        .collect();
    Button {
        action: cx
            .string(node, "action")
            .filter(|action| !action.is_empty()),
        target: None,
        toggle_action,
        toggled_zones,
        button_type: cx.string(node, "button-type"),
        active_state: cx.string(node, "active-visual-state-index"),
        states,
    }
}

/// The zone ids in `zone-ids=[a,b]` of a show/hide command.
fn toggled_zones<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    action: &str,
) -> Vec<i64> {
    let Some(start) = action.find("zone-ids=[") else {
        return Vec::new();
    };
    let rest = &action[start + "zone-ids=[".len()..];
    let Some(end) = rest.find(']') else {
        cx.warn(
            super::codes::INVALID_VALUE,
            format!("toggle action {action:?} has an unterminated zone-ids list"),
            node,
        );
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in rest[..end]
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        match part.parse() {
            Ok(zone_id) => out.push(zone_id),
            Err(_) => cx.warn(
                super::codes::INVALID_VALUE,
                format!("toggle action zone id {part:?} is not an integer"),
                node,
            ),
        }
    }
    out
}

/// The window GUID in `tabdoc:goto-sheet window-id="{GUID}"`.
pub(crate) fn window_id(action: &str) -> Option<&str> {
    let start = action.find("window-id=\"")? + "window-id=\"".len();
    let rest = &action[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

/// Collects the story points of every `flipboard` zone under `node`, in document order.
fn collect_points<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    story: &NodeId,
    out: &mut Vec<StoryPoint>,
) {
    for flipboard in node
        .descendants()
        .filter(|descendant| descendant.is_element() && cx::local(*descendant) == "flipboard")
    {
        for container in cx.children(flipboard, "story-points") {
            for point in cx.children(container, "story-point") {
                let point_id = cx.string(point, "id");
                let segment = point_id
                    .clone()
                    .unwrap_or_else(|| format!("@{}", cx.location(point).line));
                let id = cx.unique(story.child(kind::STORY_POINT, &segment), point);
                let captured_deltas = cx
                    .child(point, "capturedDeltas")
                    .map(|deltas| cx.generic(deltas, 0));
                let current_deltas = cx
                    .child(point, "currentDeltas")
                    .map(|deltas| cx.generic(deltas, 0));
                out.push(StoryPoint {
                    location: cx.location(point),
                    id,
                    point_id,
                    caption: cx.string(point, "caption"),
                    sheet: cx.string(point, "captured-sheet").map(SheetRef),
                    captured_deltas,
                    current_deltas,
                });
            }
        }
    }
}
