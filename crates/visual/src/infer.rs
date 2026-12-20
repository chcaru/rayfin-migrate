//! Tableau's rule for an "Automatic" mark type, for runs without a report.
//!
//! In order, the first that applies:
//!
//! 1. Generated latitude and longitude on the shelves make a map: filled when a geometry is on
//!    a channel, else circles.
//! 2. No continuous field on either shelf: squares when a continuous field is on Size (a heat
//!    map, or a treemap when the level of detail goes beyond the headers), else text (a text
//!    table).
//! 3. A continuous date axis crosses the layer's pane (the layer's own axis or any axis on the
//!    other shelf) and the shelf opposite that date holds a continuous measure: a line.
//! 4. Continuous fields on both shelves (a scatter plot): circles.
//! 5. The innermost header on the shelf without axes is a date: a line.
//! 6. Otherwise: bars.

use rfm_ir::semantic::{FieldKind, ViewRole};
use rfm_ir::visual::{Channel, ChannelBinding, LayerAxis, MarkType, ShelfKind};

use crate::context::Cx;
use crate::table::Table;

fn other(shelf: ShelfKind) -> ShelfKind {
    match shelf {
        ShelfKind::Rows => ShelfKind::Columns,
        ShelfKind::Columns => ShelfKind::Rows,
    }
}

pub(crate) fn infer(
    cx: &Cx<'_>,
    table: &Table,
    axis: Option<&LayerAxis>,
    channels: &[ChannelBinding],
) -> MarkType {
    let generated = table.all().any(|e| {
        matches!(
            cx.kind(&e.field),
            Some(FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude)
        )
    });
    if generated {
        let geometry = channels.iter().any(|c| c.channel == Channel::Geometry);
        return if geometry {
            MarkType::FilledMap
        } else {
            MarkType::Circle
        };
    }
    let continuous = |shelf| table.entries(shelf).iter().any(|e| e.field.continuous);
    let (rows, columns) = (continuous(ShelfKind::Rows), continuous(ShelfKind::Columns));
    if !rows && !columns {
        let sized = channels
            .iter()
            .any(|c| c.channel == Channel::Size && c.field.continuous);
        return if sized {
            MarkType::Square
        } else {
            MarkType::Text
        };
    }
    // The layer's own axes and every axis on the other shelf: a pane crosses both.
    let own_axes: Vec<(ShelfKind, &crate::table::ShelfEntry)> = match axis {
        Some(axis) => table
            .entries(axis.shelf)
            .iter()
            .filter(|e| e.axis == Some((axis.slot, axis.axis)))
            .map(|e| (axis.shelf, e))
            .chain(
                table
                    .entries(other(axis.shelf))
                    .iter()
                    .filter(|e| e.axis.is_some())
                    .map(|e| (other(axis.shelf), e)),
            )
            .collect(),
        None => [ShelfKind::Rows, ShelfKind::Columns]
            .into_iter()
            .flat_map(|shelf| {
                table
                    .entries(shelf)
                    .iter()
                    .filter(|e| e.axis.is_some())
                    .map(move |e| (shelf, e))
            })
            .collect(),
    };
    let date_axis = own_axes.iter().any(|(shelf, e)| {
        cx.is_date_axis(&e.field)
            && table
                .entries(other(*shelf))
                .iter()
                .any(|o| o.field.continuous && o.field.role == ViewRole::Measure)
    });
    if date_axis {
        return MarkType::Line;
    }
    if rows && columns {
        return MarkType::Circle;
    }
    let header_shelf = if rows {
        ShelfKind::Columns
    } else {
        ShelfKind::Rows
    };
    let innermost = table.shelf(header_shelf).headers.last();
    if innermost.is_some_and(|h| cx.is_date(&h.field)) {
        return MarkType::Line;
    }
    MarkType::Bar
}
