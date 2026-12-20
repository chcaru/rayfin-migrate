//! Zone geometry: from Tableau's stored layout units to CSS pixels.
//!
//! See the crate documentation for the rules and where they come from.

use rfm_ir::NodeId;
use rfm_ir::layout::{Border, Decoration, Edges, GeometrySource, PixelSize, Rect};
use rfm_ir::workbook::dashboard::Zone;
use rfm_ir::workbook::style::Format;
use rfm_ir::workbook::{LayoutDirection, ZoneType};

/// The extent of the root zone on each axis, in layout units.
pub(crate) const UNITS: i64 = 100_000;

/// A zone with its rectangle, in drawing order.
#[derive(Debug)]
pub(crate) struct Placed<'a> {
    pub(crate) zone: &'a Zone,
    /// Index of the container in the placed list.
    pub(crate) parent: Option<usize>,
    pub(crate) outer: Rect,
    pub(crate) source: GeometrySource,
}

/// What the geometry pass had to estimate, for diagnostics.
#[derive(Debug, Default)]
pub(crate) struct Notes {
    pub(crate) missing: Vec<NodeId>,
    pub(crate) overflow: Vec<NodeId>,
    pub(crate) partial: Vec<NodeId>,
    pub(crate) floating_scaled: usize,
}

/// Places every zone of a zone tree (top-level zones in document order: the tiled root, then
/// the floating zones).
///
/// `stored` places every zone from its stored coordinates, which is exact at the size the
/// coordinates were authored for. Otherwise the tiled tree is solved by rule for `size`.
pub(crate) fn place(zones: &[Zone], size: PixelSize, stored: bool) -> (Vec<Placed<'_>>, Notes) {
    let mut pass = Pass {
        size,
        out: Vec::new(),
        notes: Notes::default(),
    };
    let dashboard = FRect {
        x: 0.0,
        y: 0.0,
        w: to_f64(size.width),
        h: to_f64(size.height),
    };
    for zone in zones {
        if stored {
            pass.stored(zone, None, dashboard.round());
        } else if zone.floating {
            pass.notes.floating_scaled += 1;
            let rect = pass.scaled(zone).unwrap_or(dashboard);
            pass.solve(zone, None, rect, GeometrySource::Estimated);
        } else {
            pass.solve(zone, None, dashboard, GeometrySource::Solved);
        }
    }
    (pass.out, pass.notes)
}

struct Pass<'a> {
    size: PixelSize,
    out: Vec<Placed<'a>>,
    notes: Notes,
}

impl<'a> Pass<'a> {
    /// The zone's stored rectangle scaled to the dashboard size, unrounded.
    fn scaled(&self, zone: &Zone) -> Option<FRect> {
        let (x, y, w, h) = units(zone)?;
        let sx = to_f64(self.size.width) / to_f64(UNITS);
        let sy = to_f64(self.size.height) / to_f64(UNITS);
        Some(FRect {
            x: to_f64(x) * sx,
            y: to_f64(y) * sy,
            w: to_f64(w) * sx,
            h: to_f64(h) * sy,
        })
    }

    fn push(
        &mut self,
        zone: &'a Zone,
        parent: Option<usize>,
        outer: Rect,
        source: GeometrySource,
    ) -> usize {
        self.out.push(Placed {
            zone,
            parent,
            outer,
            source,
        });
        self.out.len() - 1
    }

    /// Stored mode: every edge is its stored coordinate scaled and rounded half up.
    fn stored(&mut self, zone: &'a Zone, parent: Option<usize>, fallback: Rect) {
        let (outer, source) = match units(zone) {
            Some((x, y, w, h)) => {
                let left = edge(x, self.size.width);
                let top = edge(y, self.size.height);
                let rect = Rect {
                    x: left,
                    y: top,
                    width: edge(x + w, self.size.width) - left,
                    height: edge(y + h, self.size.height) - top,
                };
                (rect, GeometrySource::Stored)
            }
            None => {
                self.notes.missing.push(zone.id.clone());
                (fallback, GeometrySource::Estimated)
            }
        };
        let index = self.push(zone, parent, outer, source);
        let inner = inner_rect(outer, &decoration(zone));
        let mut starts = Vec::with_capacity(zone.children.len());
        for child in &zone.children {
            starts.push(self.out.len());
            self.stored(child, Some(index), inner);
        }
        if zone.zone_type == ZoneType::LayoutFlow
            && zone.direction == Some(LayoutDirection::Vertical)
        {
            self.grow(&starts, inner);
        }
    }

    /// Grows the content-sized children of a vertical layout container (placed at `starts`, each
    /// followed by its descendants) to their natural height, moving the children below down.
    /// Nothing changes when the grown children would no longer fit in the container.
    fn grow(&mut self, starts: &[usize], inner: Rect) {
        let growth: Vec<i64> = starts
            .iter()
            .map(|&start| {
                let placed = &self.out[start];
                natural_height(placed.zone)
                    .map_or(0, |natural| (natural - placed.outer.height).max(0))
            })
            .collect();
        let total: i64 = growth.iter().sum();
        let bottom = starts
            .iter()
            .map(|&start| self.out[start].outer.bottom())
            .max()
            .unwrap_or(inner.y);
        if total == 0 || bottom + total > inner.bottom() {
            return;
        }
        let end = self.out.len();
        let mut shift = 0;
        for (position, (&start, grow)) in starts.iter().zip(&growth).enumerate() {
            let next = starts.get(position + 1).copied().unwrap_or(end);
            for placed in &mut self.out[start..next] {
                placed.outer.y += shift;
            }
            self.out[start].outer.height += grow;
            shift += grow;
        }
    }

    /// Solved mode: the zone gets `rect`; its children are laid out by its container rule.
    fn solve(
        &mut self,
        zone: &'a Zone,
        parent: Option<usize>,
        rect: FRect,
        source: GeometrySource,
    ) {
        let index = self.push(zone, parent, rect.round(), source);
        if zone.children.is_empty() {
            return;
        }
        let insets = box_insets(&decoration(zone));
        let content = rect.inset(insets);
        let rects = match (&zone.zone_type, zone.direction.as_ref()) {
            (ZoneType::LayoutFlow, Some(direction)) => self.flow(zone, content, direction),
            _ => self.proportional(zone, content, insets),
        };
        for (child, (child_rect, child_source)) in zone.children.iter().zip(rects) {
            self.solve(child, Some(index), child_rect, child_source);
        }
    }

    /// A tiled container (`layout-basic`): children keep their stored position and size as a
    /// proportion of the container's content box.
    fn proportional(
        &mut self,
        zone: &Zone,
        content: FRect,
        insets: Edges,
    ) -> Vec<(FRect, GeometrySource)> {
        let (px, py, pw, ph) = units(zone).unwrap_or((0, 0, UNITS, UNITS));
        // Children's coordinates either include the container's insets (they start inside
        // them) or describe the content box alone (a child touches the container's edge on a
        // side that has an inset). The first is what fixed-size dashboards store.
        let touches = zone.children.iter().filter_map(units).any(|(x, y, w, h)| {
            (insets.left > 0 && x <= px)
                || (insets.top > 0 && y <= py)
                || (insets.right > 0 && x + w >= px + pw)
                || (insets.bottom > 0 && y + h >= py + ph)
        });
        let (fx, fy, fw, fh) = if touches {
            (to_f64(px), to_f64(py), to_f64(pw), to_f64(ph))
        } else {
            let ux = to_f64(UNITS) / to_f64(self.size.width.max(1));
            let uy = to_f64(UNITS) / to_f64(self.size.height.max(1));
            (
                to_f64(px) + to_f64(insets.left) * ux,
                to_f64(py) + to_f64(insets.top) * uy,
                to_f64(pw) - to_f64(insets.left + insets.right) * ux,
                to_f64(ph) - to_f64(insets.top + insets.bottom) * uy,
            )
        };
        zone.children
            .iter()
            .map(|child| match units(child) {
                Some((x, y, w, h)) if fw > 0.0 && fh > 0.0 => (
                    FRect {
                        x: content.x + (to_f64(x) - fx) / fw * content.w,
                        y: content.y + (to_f64(y) - fy) / fh * content.h,
                        w: to_f64(w) / fw * content.w,
                        h: to_f64(h) / fh * content.h,
                    },
                    GeometrySource::Solved,
                ),
                _ => {
                    self.notes.missing.push(child.id.clone());
                    (content, GeometrySource::Estimated)
                }
            })
            .collect()
    }

    /// A layout container (`layout-flow`): children are stacked along its direction and fill
    /// it across. Fixed-size children get their fixed size plus their margins along the axis;
    /// the others share what is left in proportion to their stored extents.
    fn flow(
        &mut self,
        zone: &Zone,
        content: FRect,
        direction: &LayoutDirection,
    ) -> Vec<(FRect, GeometrySource)> {
        let horizontal = !matches!(direction, LayoutDirection::Vertical);
        let extent =
            |zone: &Zone| units(zone).map_or(0, |(_, _, w, h)| if horizontal { w } else { h });
        let available = if horizontal { content.w } else { content.h };
        let total = extent(zone).max(1);
        let stored: Vec<i64> = zone.children.iter().map(extent).collect();
        let fixed: Vec<Option<f64>> = zone
            .children
            .iter()
            .map(|child| {
                if child.is_fixed != Some(true) {
                    return None;
                }
                let margin = decoration(child).margin;
                let along = if horizontal {
                    margin.left + margin.right
                } else {
                    margin.top + margin.bottom
                };
                child.fixed_size.map(|size| to_f64(size + along))
            })
            .collect();
        let stored_sum: i64 = stored.iter().sum();
        let partial = total - stored_sum > (total / 200).max(2);
        let fixed_sum: f64 = fixed.iter().flatten().sum();
        let flex_units: i64 = stored
            .iter()
            .zip(&fixed)
            .filter(|(_, fixed)| fixed.is_none())
            .map(|(units, _)| units)
            .sum();
        let mut sizes: Vec<f64> = Vec::with_capacity(stored.len());
        if partial {
            // Children that do not fill their container keep their own size: their stored
            // extent, which is in dashboard units like every coordinate.
            self.notes.partial.push(zone.id.clone());
            let axis = if horizontal {
                self.size.width
            } else {
                self.size.height
            };
            let scale = to_f64(axis) / to_f64(UNITS);
            for ((units, fixed), child) in stored.iter().zip(&fixed).zip(&zone.children) {
                let own = to_f64(*units) * scale;
                let natural = if horizontal {
                    None
                } else {
                    natural_height(child)
                };
                sizes
                    .push(fixed.unwrap_or_else(|| {
                        natural.map_or(own, |natural| own.max(to_f64(natural)))
                    }));
            }
        } else {
            let (fixed_scale, remaining) =
                if fixed_sum > available || (flex_units == 0 && fixed_sum > 0.0) {
                    if fixed_sum > available {
                        self.notes.overflow.push(zone.id.clone());
                    }
                    (available / fixed_sum, 0.0)
                } else {
                    (1.0, available - fixed_sum)
                };
            for (units, fixed) in stored.iter().zip(&fixed) {
                sizes.push(match fixed {
                    Some(size) => size * fixed_scale,
                    None if flex_units > 0 => to_f64(*units) / to_f64(flex_units) * remaining,
                    None => 0.0,
                });
            }
        }
        let mut position = if horizontal { content.x } else { content.y };
        sizes
            .into_iter()
            .map(|size| {
                let rect = if horizontal {
                    FRect {
                        x: position,
                        y: content.y,
                        w: size,
                        h: content.h,
                    }
                } else {
                    FRect {
                        x: content.x,
                        y: position,
                        w: content.w,
                        h: size,
                    }
                };
                position += size;
                (rect, GeometrySource::Solved)
            })
            .collect()
    }
}

/// Estimated natural content height, in pixels, of a drop-down filter control holding several
/// values (`checkdropdown`): its title line and its drop-down. Derived from Tableau's rendering
/// at the default fonts.
const CHECK_DROPDOWN_HEIGHT: i64 = 44;
/// Estimated natural content height, in pixels, of a single-value drop-down filter control.
const DROPDOWN_HEIGHT: i64 = 49;

/// The estimated natural height (margins included) of a zone Tableau sizes to its content, when
/// it is known: drop-down filter controls that are not fixed-size. Tableau draws such a control
/// at least this tall, whatever its stored height.
pub(crate) fn natural_height(zone: &Zone) -> Option<i64> {
    if zone.zone_type != ZoneType::Filter || zone.is_fixed == Some(true) {
        return None;
    }
    let content = match zone.mode.as_deref()? {
        "checkdropdown" => CHECK_DROPDOWN_HEIGHT,
        "dropdown" => DROPDOWN_HEIGHT,
        _ => return None,
    };
    let margin = decoration(zone).margin;
    Some(content + margin.top + margin.bottom)
}

/// A stored coordinate (in layout units) scaled to `size` pixels, rounded half up.
fn edge(units: i64, size: i64) -> i64 {
    (units * size + UNITS / 2).div_euclid(UNITS)
}

/// The stored rectangle of a zone, when complete.
fn units(zone: &Zone) -> Option<(i64, i64, i64, i64)> {
    Some((zone.x?, zone.y?, zone.w?, zone.h?))
}

#[expect(
    clippy::cast_precision_loss,
    reason = "pixel and unit values are far below 2^52"
)]
const fn to_f64(value: i64) -> f64 {
    value as f64
}

/// A rectangle with fractional edges.
#[derive(Debug, Clone, Copy)]
struct FRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl FRect {
    fn inset(self, edges: Edges) -> Self {
        Self {
            x: self.x + to_f64(edges.left),
            y: self.y + to_f64(edges.top),
            w: (self.w - to_f64(edges.left + edges.right)).max(0.0),
            h: (self.h - to_f64(edges.top + edges.bottom)).max(0.0),
        }
    }

    /// Rounds each edge half up; the size is the difference of the rounded edges, so adjacent
    /// rectangles stay adjacent.
    fn round(self) -> Rect {
        let left = round_half_up(self.x);
        let top = round_half_up(self.y);
        Rect {
            x: left,
            y: top,
            width: round_half_up(self.x + self.w) - left,
            height: round_half_up(self.y + self.h) - top,
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel values are far below i64::MAX"
)]
fn round_half_up(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}

/// The content box of a zone: its rectangle less margin, border and padding.
pub(crate) fn inner_rect(outer: Rect, decoration: &Decoration) -> Rect {
    let insets = box_insets(decoration);
    Rect {
        x: outer.x + insets.left,
        y: outer.y + insets.top,
        width: (outer.width - insets.left - insets.right).max(0),
        height: (outer.height - insets.top - insets.bottom).max(0),
    }
}

/// Margin, border and padding added up, per side.
fn box_insets(decoration: &Decoration) -> Edges {
    let border = decoration.border.as_ref().map_or(0, |border| border.width);
    let side = |margin: i64, padding: i64| margin + border + padding;
    Edges {
        top: side(decoration.margin.top, decoration.padding.top),
        right: side(decoration.margin.right, decoration.padding.right),
        bottom: side(decoration.margin.bottom, decoration.padding.bottom),
        left: side(decoration.margin.left, decoration.padding.left),
    }
}

/// Margin, border, padding and background from the zone's style (`zone-style/format`).
///
/// `margin` and `padding` set every side; `margin-top` and the like override one side,
/// whatever their order. A border counts when its style is set and not `none`.
pub(crate) fn decoration(zone: &Zone) -> Decoration {
    let value = |attr: &str| -> Option<&str> {
        zone.style
            .iter()
            .filter(|format: &&Format| format.attr == attr)
            .find_map(|format| format.value.as_deref())
    };
    let pixels = |attr: &str| value(attr).and_then(|text| text.trim().parse::<i64>().ok());
    let edges = |name: &str| {
        let all = pixels(name).unwrap_or(0);
        Edges {
            top: pixels(&format!("{name}-top")).unwrap_or(all),
            right: pixels(&format!("{name}-right")).unwrap_or(all),
            bottom: pixels(&format!("{name}-bottom")).unwrap_or(all),
            left: pixels(&format!("{name}-left")).unwrap_or(all),
        }
    };
    let border = match (value("border-style"), pixels("border-width")) {
        (Some(style), Some(width)) if style != "none" && width > 0 => Some(Border {
            style: style.to_owned(),
            width,
            color: value("border-color").map(str::to_owned),
        }),
        _ => None,
    };
    Decoration {
        margin: edges("margin"),
        border,
        padding: edges("padding"),
        background: value("background-color").map(str::to_owned),
    }
}
