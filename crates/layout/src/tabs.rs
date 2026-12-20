//! Worksheet tabs: the page of each worksheet a workbook publishes as a tab of its own.
//!
//! The workbook stores no zones for a lone worksheet: its window lists the cards docked to each
//! edge (`cards/edge/strip/card`) and Tableau lays them out itself. The rules, read off Tableau's
//! rendering of published worksheet tabs:
//!
//! - The page is the view's room: the tiled root spans it, and the view (one worksheet zone)
//!   spans its full height.
//! - The legends and controls docked to the left edge form one column at the page's left edge,
//!   those docked to the right edge one at its right edge; each column spans the page's height,
//!   and the view takes the width between them. A column is 5 pixels wider than the size the
//!   workbook stores for its strip (`strip@size`; 160 by default, so [`CARD_WIDTH`]): the
//!   published tab keeps the width the author gave the column. Only cards a viewer sees take
//!   room: the shelves (pages, filters, marks, rows, columns, measures) are authoring UI and
//!   are not drawn.
//! - Cards stack from the column's top, in document order, each at the height of its content
//!   ([`card_height`]: estimates from Tableau's rendering at default fonts, which depend on the
//!   number of members a legend or list shows). A legend or control docked to the top or bottom
//!   edge (Tableau draws it in a row across the view; none of the captured tabs has one) is
//!   drawn after the right column's own cards, with a warning.
//! - A `title` card shows the sheet's title and a `caption` card its caption, both inside the
//!   view's zone, as on a dashboard.
//!
//! Page-local zone ids follow the order of [`rfm_ir::layout::PageKind::Worksheet`]: 1 the root,
//! 2 the view, then each column followed by its cards.

use std::collections::BTreeMap;

use rfm_ir::layout::{
    CaptionPlan, DashboardPlan, Decoration, GeometrySource, PageKind, Rect, SizeBasis, TitlePlan,
    ZoneContent, ZoneKind, ZonePlan, ZoneVisibility,
};
use rfm_ir::semantic::SemanticModel;
use rfm_ir::workbook::dashboard::Sizing;
use rfm_ir::workbook::kind::{WORKSHEET, ZONE};
use rfm_ir::workbook::reference::unbracket;
use rfm_ir::workbook::window::{Card, Window};
use rfm_ir::workbook::{CardType, FieldRef, SizingMode, WindowClass, Workbook, Worksheet};
use rfm_ir::{Diagnostic, Diagnostics, NodeId};

use crate::{DEFAULT_SIZE, Options, codes, field, parameter, title_height};

/// The width of a column of cards whose strip has the default size, in pixels (the workbook
/// stores 160 as the strip's size; Tableau draws the column 165 wide).
pub const CARD_WIDTH: i64 = 165;

/// How much wider Tableau draws a column of cards than the size its strip stores.
const STRIP_MARGIN: i64 = 5;

/// The number of members assumed for a legend or list whose count is not known.
const DEFAULT_MEMBERS: usize = 5;

/// The edge of the page a column of cards is drawn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// The pages of every worksheet published as a tab of its own, in tab order.
pub(crate) fn plan(
    workbook: &Workbook,
    model: &SemanticModel,
    options: &Options,
    diagnostics: &mut Diagnostics,
) -> Vec<DashboardPlan> {
    workbook
        .windows
        .iter()
        .filter(|window| {
            !window.hidden
                && window
                    .class
                    .as_ref()
                    .is_none_or(|class| *class == WindowClass::Worksheet)
        })
        .filter_map(|window| {
            let worksheet = workbook
                .worksheets
                .iter()
                .find(|ws| ws.name == window.sheet.as_str())?;
            Some(
                Tab {
                    workbook,
                    model,
                    window,
                    worksheet,
                    members: options.members.get(&worksheet.id),
                    diagnostics: &mut *diagnostics,
                }
                .plan(options),
            )
        })
        .collect()
}

struct Tab<'a> {
    workbook: &'a Workbook,
    model: &'a SemanticModel,
    window: &'a Window,
    worksheet: &'a Worksheet,
    /// The member counts of the worksheet's fields ([`Options::members`]).
    members: Option<&'a BTreeMap<String, usize>>,
    diagnostics: &'a mut Diagnostics,
}

/// A card that takes room on the page.
struct Placed<'a> {
    card: &'a Card,
    kind: ZoneKind,
    side: Side,
    /// Docked to the top or bottom edge, drawn on the right.
    moved: bool,
}

impl<'a> Tab<'a> {
    fn plan(mut self, options: &Options) -> DashboardPlan {
        let id = self.worksheet.id.clone();
        let (size, basis) = match options.targets.get(&id).or(options.target.as_ref()) {
            Some(size) => (*size, SizeBasis::Target),
            None => {
                self.diagnostics.push(
                    Diagnostic::info(
                        codes::DEFAULT_SIZE,
                        format!(
                            "worksheet tab has no target size: planned at the default size {}x{}",
                            DEFAULT_SIZE.width, DEFAULT_SIZE.height
                        ),
                    )
                    .with_node(id.clone()),
                );
                (DEFAULT_SIZE, SizeBasis::Default)
            }
        };
        let placed = self.placed();
        let column = |side| column_width(&placed, side, size.width);
        let left = column(Side::Left);
        let right = column(Side::Right);
        let page = Rect {
            x: 0,
            y: 0,
            width: size.width,
            height: size.height,
        };
        let view = Rect {
            x: left.min(size.width),
            y: 0,
            width: (size.width - left - right).max(0),
            height: size.height,
        };
        let mut zones = Vec::new();
        let root = self.zone(&mut zones, None, ZoneKind::TiledContainer, page);
        let root = zones[root].id.clone();
        let viz = self.zone(&mut zones, Some(&root), ZoneKind::Worksheet, view);
        let sheet = &mut zones[viz];
        sheet.content = Some(ZoneContent::Worksheet {
            worksheet: id.clone(),
        });
        let (title, caption) = self.title_and_caption();
        sheet.title = Some(title);
        sheet.caption = Some(caption);
        let mut estimated = 0;
        let mut unknown = 0;
        for (side, width) in [(Side::Left, left), (Side::Right, right)] {
            if width == 0 {
                continue;
            }
            let x = match side {
                Side::Left => 0,
                Side::Right => (size.width - width).max(0),
            };
            let flow = Rect {
                x,
                y: 0,
                width: width.min(size.width),
                height: size.height,
            };
            let parent = self.zone(&mut zones, Some(&root), ZoneKind::VerticalContainer, flow);
            let parent = zones[parent].id.clone();
            let mut y = 0;
            for placed in placed.iter().filter(|p| p.side == side) {
                let (height, known) = self.card_height(placed);
                unknown += usize::from(!known);
                estimated += 1;
                let rect = Rect {
                    x,
                    y: y.min(size.height),
                    width: flow.width,
                    height: height.min((size.height - y).max(0)),
                };
                y += height;
                let card = self.zone(&mut zones, Some(&parent), placed.kind.clone(), rect);
                let zone = &mut zones[card];
                zone.geometry = GeometrySource::Estimated;
                zone.content = self.content(placed);
            }
        }
        if estimated > 0 {
            let members = if unknown > 0 {
                format!(
                    "; {unknown} with a member count the capture does not give, assumed {DEFAULT_MEMBERS}"
                )
            } else {
                String::new()
            };
            self.diagnostics.push(
                Diagnostic::info(
                    codes::TAB_CARDS_ESTIMATED,
                    format!(
                        "{estimated} legend(s) or control(s) of the worksheet tab are stacked at \
                         estimated heights{members}"
                    ),
                )
                .with_node(id.clone()),
            );
        }
        DashboardPlan {
            id,
            page: PageKind::Worksheet,
            name: self.worksheet.name.clone(),
            sizing: Sizing {
                mode: SizingMode::Automatic,
                explicit: false,
                min_width: None,
                min_height: None,
                max_width: None,
                max_height: None,
                preset_index: None,
            },
            size,
            size_basis: basis,
            device_layouts: Vec::new(),
            zones,
        }
    }

    /// The cards a viewer sees, with the column each is drawn in.
    fn placed(&mut self) -> Vec<Placed<'a>> {
        let window = self.window;
        let mut placed = Vec::new();
        for card in &window.cards {
            let Some(kind) = card.card_type.as_ref().and_then(|card_type| {
                Some(match card_type {
                    CardType::Color => ZoneKind::ColorLegend,
                    CardType::Size => ZoneKind::SizeLegend,
                    CardType::Shape => ZoneKind::ShapeLegend,
                    CardType::Map => ZoneKind::MapLegend,
                    CardType::Filter => ZoneKind::FilterControl,
                    CardType::Parameter => ZoneKind::ParameterControl,
                    CardType::Highlighter => ZoneKind::HighlightControl,
                    // Tableau draws the page player; the plan keeps its room, uninterpreted.
                    CardType::CurrentPage => {
                        self.diagnostics.push(
                            Diagnostic::warning(
                                codes::UNKNOWN_KIND,
                                "the worksheet tab's page player (`currpage` card) is \
                                 positioned, not interpreted",
                            )
                            .with_node(self.worksheet.id.clone())
                            .with_location(window.location.clone()),
                        );
                        ZoneKind::Unknown(card_type.as_xml().to_owned())
                    }
                    CardType::Summary | CardType::SetMembership => {
                        self.diagnostics.push(
                            Diagnostic::info(
                                codes::TAB_CARD_NOT_PLANNED,
                                format!(
                                    "the worksheet tab's {} card is recorded, not planned",
                                    card_type.as_xml()
                                ),
                            )
                            .with_node(self.worksheet.id.clone())
                            .with_location(window.location.clone()),
                        );
                        return None;
                    }
                    _ => return None,
                })
            }) else {
                continue;
            };
            let (side, moved) = match card.edge.as_str() {
                "left" => (Side::Left, false),
                "right" => (Side::Right, false),
                edge => {
                    self.diagnostics.push(
                        Diagnostic::warning(
                            codes::TAB_CARD_MOVED,
                            format!(
                                "a legend or control docked to the {edge} edge of the worksheet \
                                 tab is drawn in the right column"
                            ),
                        )
                        .with_node(self.worksheet.id.clone())
                        .with_location(window.location.clone()),
                    );
                    (Side::Right, true)
                }
            };
            placed.push(Placed {
                card,
                kind,
                side,
                moved,
            });
        }
        // A card moved from the top or bottom edge goes after the right column's own cards.
        placed.sort_by_key(|p| p.moved);
        placed
    }

    /// Appends a zone with the next page-local id and returns its index.
    fn zone(
        &self,
        zones: &mut Vec<ZonePlan>,
        parent: Option<&NodeId>,
        kind: ZoneKind,
        outer: Rect,
    ) -> usize {
        let index = zones.len();
        let zone_id = i64::try_from(index + 1).unwrap_or(i64::MAX);
        zones.push(ZonePlan {
            id: self.worksheet.id.child(ZONE, &zone_id.to_string()),
            zone_id: Some(zone_id),
            parent: parent.cloned(),
            kind,
            content: None,
            outer,
            inner: outer,
            decoration: Decoration::default(),
            floating: false,
            z: u32::try_from(index).unwrap_or(u32::MAX),
            visibility: ZoneVisibility {
                initially_visible: true,
                toggled_by: Vec::new(),
                hidden: false,
            },
            geometry: GeometrySource::Solved,
            title: None,
            caption: None,
        });
        index
    }

    fn title_and_caption(&self) -> (TitlePlan, CaptionPlan) {
        let has = |card_type: CardType| {
            self.window
                .cards
                .iter()
                .any(|card| card.card_type.as_ref() == Some(&card_type))
        };
        let shown = has(CardType::Title);
        let text = self.worksheet.title.clone();
        let title = TitlePlan {
            shown,
            estimated_height: if shown {
                title_height(text.as_ref())
            } else {
                0
            },
            text,
        };
        let caption = CaptionPlan {
            shown: has(CardType::Caption),
            text: self.worksheet.caption.clone(),
        };
        (title, caption)
    }

    fn content(&mut self, placed: &Placed<'_>) -> Option<ZoneContent> {
        let card = placed.card;
        let reference = card.fields.first()?.clone();
        if placed.kind == ZoneKind::ParameterControl {
            let found = parameter(self.workbook, &reference);
            if found.is_none() {
                self.unresolved("parameter");
            }
            return Some(ZoneContent::Parameter {
                parameter: found,
                reference,
                mode: card.mode.clone(),
            });
        }
        let found = field(self.model, &reference);
        if found.is_none() {
            self.unresolved("field");
        }
        Some(ZoneContent::Field {
            reference,
            field: found,
            worksheet: Some(NodeId::root(WORKSHEET, &self.worksheet.name)),
            mode: card.mode.clone(),
        })
    }

    fn unresolved(&mut self, what: &str) {
        self.diagnostics.push(
            Diagnostic::warning(
                codes::UNRESOLVED_FIELD,
                format!("the worksheet tab's control or legend {what} does not resolve"),
            )
            .with_node(self.worksheet.id.clone())
            .with_location(self.window.location.clone()),
        );
    }

    /// A card's estimated height, and whether the member count it depends on is known.
    fn card_height(&self, placed: &Placed<'_>) -> (i64, bool) {
        let card = placed.card;
        let reference = card.fields.first();
        let members = || {
            let known = match (&placed.kind, reference) {
                (ZoneKind::ParameterControl, Some(reference)) => self
                    .workbook
                    .parameters
                    .iter()
                    .find(|p| p.name == reference.name)
                    .map(|p| p.members.len())
                    .filter(|n| *n > 0),
                // A continuous size legend shows a few sizes Tableau chooses, not the members.
                (ZoneKind::SizeLegend, Some(reference)) if continuous(reference) => None,
                // A legend over several fields shows their combinations: at most the product.
                (ZoneKind::ColorLegend | ZoneKind::ShapeLegend, Some(_)) => card
                    .fields
                    .iter()
                    .map(|field| self.members(field))
                    .product(),
                (_, Some(reference)) => self.members(reference),
                (_, None) => None,
            };
            (known.unwrap_or(DEFAULT_MEMBERS), known.is_some())
        };
        card_height(
            &placed.kind,
            card.mode.as_deref(),
            reference.is_some_and(continuous),
            card.show_all != Some(false),
            members,
        )
    }

    fn members(&self, reference: &FieldRef) -> Option<usize> {
        self.members?.get(&reference.to_xml()).copied()
    }
}

/// The width of the column of cards on one side of the page: 0 without cards, otherwise 5
/// wider than the widest strip size of the cards docked there (a card moved from the top or
/// bottom edge keeps the column's width; its strip size is a height).
fn column_width(placed: &[Placed<'_>], side: Side, page: i64) -> i64 {
    let mut cards = placed.iter().filter(|p| p.side == side).peekable();
    if cards.peek().is_none() {
        return 0;
    }
    cards
        .filter(|p| !p.moved)
        .filter_map(|p| p.card.strip_size)
        .filter(|size| (1..page).contains(size))
        .max()
        .map_or(CARD_WIDTH, |size| size + STRIP_MARGIN)
}

/// Whether a card's field is continuous: its instance name ends in `:qk` (Tableau's suffix for
/// a quantitative, continuous instance).
fn continuous(reference: &FieldRef) -> bool {
    unbracket(&reference.name).ends_with(":qk")
}

/// The estimated height of a card in pixels, measured on Tableau's rendering of worksheet tabs
/// at default fonts: a drop-down, type-in or highlighter 52; a slider 72; a range of a
/// continuous field 66; a list 16 plus 19 per line (with an "(All)" line unless switched off); a
/// continuous colour legend 59; a categorical colour or shape legend 29 plus 19 per member (per
/// combination of members for several fields); a size legend 43 plus 16 per member, or per size
/// shown for a continuous field (Tableau's choice: 4 or 5 in the captures, 5 assumed); the page
/// player 133. `members` gives the count and whether it is known.
fn card_height(
    kind: &ZoneKind,
    mode: Option<&str>,
    continuous: bool,
    all: bool,
    members: impl FnOnce() -> (usize, bool),
) -> (i64, bool) {
    let lines = |extra: usize| {
        let (n, known) = members();
        (i64::try_from(n + extra).unwrap_or(i64::MAX / 32), known)
    };
    let mode = mode.unwrap_or_default();
    match kind {
        ZoneKind::ColorLegend if continuous => (59, true),
        ZoneKind::ColorLegend | ZoneKind::ShapeLegend => {
            let (n, known) = lines(0);
            (29 + 19 * n, known)
        }
        ZoneKind::SizeLegend => {
            let (n, known) = lines(0);
            (43 + 16 * n, known)
        }
        ZoneKind::MapLegend => (59, true),
        ZoneKind::FilterControl | ZoneKind::ParameterControl if mode == "slider" => (72, true),
        ZoneKind::FilterControl if mode.is_empty() && continuous => (66, true),
        ZoneKind::FilterControl if mode.is_empty() || mode.ends_with("list") => {
            let (n, known) = lines(usize::from(all));
            (16 + 19 * n, known)
        }
        ZoneKind::ParameterControl if mode.ends_with("list") => {
            let (n, known) = lines(0);
            (16 + 19 * n, known)
        }
        ZoneKind::Unknown(_) => (133, true),
        _ => (52, true),
    }
}
