//! Tableau's report of a rendered worksheet, from an oracle capture.

use rfm_ir::oracle::{OracleCapture, VisualSpecCapture, VisualSpecification};
use rfm_ir::visual::{Channel, MarkType, ReportStatus};

/// The report of the worksheet with the given name: the first captured specification over
/// all scenarios and sheets, else whether a capture failed or none was attempted.
pub(crate) fn find<'a>(
    capture: Option<&'a OracleCapture>,
    worksheet: &str,
) -> (ReportStatus, Option<&'a VisualSpecification>) {
    let Some(capture) = capture else {
        return (ReportStatus::Absent, None);
    };
    let mut status = ReportStatus::Absent;
    let specs = capture
        .scenarios
        .iter()
        .flat_map(|s| s.sheets.iter())
        .flat_map(|s| s.worksheets.iter())
        .filter(|w| w.name == worksheet)
        .filter_map(|w| w.visual_specification.as_ref());
    for spec in specs {
        match spec {
            VisualSpecCapture::Captured(spec) => return (ReportStatus::Available, Some(spec)),
            VisualSpecCapture::Failed(_) => status = ReportStatus::Failed,
        }
    }
    (status, None)
}

/// The mark type a reported primitive type names.
pub(crate) fn mark_from_report(name: &str) -> Option<MarkType> {
    Some(match name {
        "bar" => MarkType::Bar,
        "line" => MarkType::Line,
        "area" => MarkType::Area,
        "square" => MarkType::Square,
        "circle" => MarkType::Circle,
        "shape" => MarkType::Shape,
        "text" => MarkType::Text,
        "pie" => MarkType::Pie,
        "gantt-bar" => MarkType::Gantt,
        "polygon" => MarkType::Polygon,
        "map" => MarkType::FilledMap,
        "density" | "heatmap" => MarkType::Density,
        _ => return None,
    })
}

/// The name the report uses for a mark type.
pub(crate) const fn report_mark_name(mark: MarkType) -> &'static str {
    match mark {
        MarkType::Bar => "bar",
        MarkType::Line => "line",
        MarkType::Area => "area",
        MarkType::Square => "square",
        MarkType::Circle => "circle",
        MarkType::Shape => "shape",
        MarkType::Text => "text",
        MarkType::Pie => "pie",
        MarkType::Gantt => "gantt-bar",
        MarkType::Polygon => "polygon",
        MarkType::FilledMap => "map",
        MarkType::Density => "density",
    }
}

/// The channel a reported encoding names.
pub(crate) fn channel_from_report(name: &str) -> Option<Channel> {
    Some(match name {
        "color" => Channel::Color,
        "size" => Channel::Size,
        "shape" => Channel::Shape,
        "label" | "text" => Channel::Label,
        "detail" | "lod" => Channel::Detail,
        "tooltip" => Channel::Tooltip,
        "path" => Channel::Path,
        "angle" | "wedge-size" => Channel::Angle,
        "geometry" => Channel::Geometry,
        _ => return None,
    })
}
