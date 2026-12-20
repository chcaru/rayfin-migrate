//! Windows (`windows/window`): sheet tabs, window ids and the cards around each view.

use rfm_ir::NodeId;
use rfm_ir::workbook::window::{Card, Viewpoint, Window};
use rfm_ir::workbook::{CardType, FieldRef, SheetRef, ViewZoom, WindowClass, kind};
use roxmltree::Node;

use super::cx::Cx;
use super::fields;
use super::worksheet::simple_id;

/// Reads the windows of a `<windows>` element.
pub(crate) fn windows<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    container: Node<'a, 'input>,
) -> Vec<Window> {
    cx.children(container, "window")
        .into_iter()
        .filter_map(|node| window(cx, node))
        .collect()
}

fn window<'a, 'input>(cx: &mut Cx<'a, 'input>, node: Node<'a, 'input>) -> Option<Window> {
    let Some(name) = cx.string(node, "name") else {
        cx.missing(node, "name");
        return None;
    };
    let id = cx.unique(NodeId::root(kind::WINDOW, &name), node);
    let class = cx.vocab(
        node,
        "class",
        WindowClass::from_xml,
        WindowClass::is_unknown,
    );
    let mut cards = Vec::new();
    for container in cx.children(node, "cards") {
        for edge in cx.children(container, "edge") {
            let edge_name = cx.string(edge, "name").unwrap_or_default();
            for strip in cx.children(edge, "strip") {
                let strip_size = cx.int(strip, "size");
                for card in cx.children(strip, "card") {
                    cards.push(Card {
                        edge: edge_name.clone(),
                        strip_size,
                        card_type: cx.vocab(card, "type", CardType::from_xml, CardType::is_unknown),
                        fields: card_fields(cx, card),
                        mode: cx.string(card, "mode"),
                        pane_specification_id: cx.string(card, "pane-specification-id"),
                        show_all: cx.bool(card, "show-all"),
                        show_domain: cx.bool(card, "show-domain"),
                        show_null_controls: cx.bool(card, "show-null-ctrls"),
                        show_title: cx.bool(card, "show-title"),
                        values: cx.string(card, "values"),
                    });
                }
            }
        }
    }
    Some(Window {
        location: cx.location(node),
        id,
        sheet: SheetRef(name),
        class,
        uuid: simple_id(cx, node),
        hidden: cx.bool(node, "hidden").unwrap_or(false),
        maximized: cx.bool(node, "maximized"),
        tab_color: cx.string(node, "tab-color"),
        cards,
        zoom: cx
            .children(node, "viewpoint")
            .into_iter()
            .find_map(|viewpoint| zoom(cx, viewpoint)),
        viewpoints: viewpoints(cx, node),
    })
}

fn zoom<'a, 'input>(cx: &mut Cx<'a, 'input>, viewpoint: Node<'a, 'input>) -> Option<ViewZoom> {
    cx.children(viewpoint, "zoom")
        .into_iter()
        .find_map(|zoom| cx.vocab(zoom, "type", ViewZoom::from_xml, ViewZoom::is_unknown))
}

/// Reads how a dashboard window sizes each sheet it shows: `viewpoints/viewpoint` and its zoom,
/// or, in older workbooks, `zones/zone` named for the sheet and its `viewpoint`'s zoom.
fn viewpoints<'a, 'input>(cx: &mut Cx<'a, 'input>, window: Node<'a, 'input>) -> Vec<Viewpoint> {
    let mut out = Vec::new();
    for container in cx.children(window, "viewpoints") {
        for viewpoint in cx.children(container, "viewpoint") {
            let Some(name) = cx.string(viewpoint, "name") else {
                continue;
            };
            let zoom = zoom(cx, viewpoint);
            out.push(Viewpoint {
                sheet: SheetRef(name),
                zoom,
            });
        }
    }
    for container in cx.children(window, "zones") {
        for zone in cx.children(container, "zone") {
            let Some(viewpoint) = cx.children(zone, "viewpoint").into_iter().next() else {
                continue;
            };
            let Some(name) = cx.string(zone, "name") else {
                continue;
            };
            if out.iter().any(|seen: &Viewpoint| seen.sheet.0 == name) {
                continue;
            }
            let zoom = zoom(cx, viewpoint);
            out.push(Viewpoint {
                sheet: SheetRef(name),
                zoom,
            });
        }
    }
    out
}

/// Reads a card's `param`: one or more field references separated by newlines.
fn card_fields<'a, 'input>(cx: &mut Cx<'a, 'input>, card: Node<'a, 'input>) -> Vec<FieldRef> {
    let Some(param) = cx.attr(card, "param") else {
        return Vec::new();
    };
    param
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter_map(|line| fields::parse_field(cx, card, line))
        .collect()
}
