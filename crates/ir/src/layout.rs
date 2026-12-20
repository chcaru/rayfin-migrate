//! The layout plan: where each dashboard object is drawn.
//!
//! A generated app renders each dashboard as a fixed-size surface with one absolutely positioned
//! element per zone. The plan gives, per dashboard, the size it was computed for and its zones in
//! drawing order, each with its rectangle in CSS pixels relative to the dashboard's top-left
//! corner.
//!
//! Zones are flattened rather than nested: [`DashboardPlan::zones`] lists every zone of the
//! dashboard (layout containers included) in drawing order, and each zone names its container in
//! [`ZonePlan::parent`]. Rectangles are absolute, so an assembler that only positions elements
//! can ignore containers entirely; one that wants a DOM tree can rebuild it from the parent
//! references, since a container always precedes its children.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::NodeId;
use crate::workbook::dashboard::Sizing;
use crate::workbook::{FieldRef, FormattedText};

/// The layout plan of a workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayoutPlan {
    /// The id of the source workbook.
    pub workbook: NodeId,
    /// One plan per page: each dashboard, in document order, then each worksheet published as
    /// a tab of its own ([`PageKind::Worksheet`]), in tab order. Stories and device layouts are
    /// not planned.
    pub dashboards: Vec<DashboardPlan>,
}

/// What a page of the plan is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PageKind {
    /// A dashboard.
    #[default]
    Dashboard,
    /// A worksheet published as a tab of its own, laid out as Tableau lays out a lone worksheet:
    /// the view, with its legends and controls in a column on the edge of the window each card is
    /// docked to. The page's zones and their ids are the plan's own (Tableau's are not in the
    /// workbook): the root is 1, the view 2, then each card column followed by its cards.
    Worksheet,
}

impl PageKind {
    /// Whether this is [`PageKind::Dashboard`] (the default, left out when serialized).
    #[must_use]
    pub const fn is_dashboard(&self) -> bool {
        matches!(self, Self::Dashboard)
    }
}

/// The plan of one page: a dashboard, or a worksheet's own tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardPlan {
    /// The dashboard (`db:<name>`), or the worksheet a worksheet's tab shows (`ws:<name>`).
    pub id: NodeId,
    /// What the page is.
    #[serde(default, skip_serializing_if = "PageKind::is_dashboard")]
    pub page: PageKind,
    /// Its name.
    pub name: String,
    /// The sizing behaviour as authored.
    pub sizing: Sizing,
    /// The size the plan was computed for, in CSS pixels.
    pub size: PixelSize,
    /// Where [`DashboardPlan::size`] comes from.
    pub size_basis: SizeBasis,
    /// Device layouts (phone, tablet) the dashboard has; recorded, not planned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub device_layouts: Vec<NodeId>,
    /// Every zone, in drawing order: the tiled tree depth first, then each floating zone with its
    /// descendants, in document order. A container precedes its children.
    pub zones: Vec<ZonePlan>,
}

/// A size in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PixelSize {
    /// Width.
    pub width: i64,
    /// Height.
    pub height: i64,
}

/// Where the planned size of a dashboard comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SizeBasis {
    /// The fixed size written in the workbook: the plan reproduces Tableau's rectangles.
    Authored,
    /// The target size given to the planner (clamped to the authored range, if any).
    Target,
    /// No size was given for a dashboard that is not fixed-size: the planner's default.
    Default,
}

/// A rectangle in CSS pixels, relative to the dashboard's top-left corner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    /// Left edge.
    pub x: i64,
    /// Top edge.
    pub y: i64,
    /// Width.
    pub width: i64,
    /// Height.
    pub height: i64,
}

impl Rect {
    /// Right edge (exclusive).
    #[must_use]
    pub const fn right(&self) -> i64 {
        self.x + self.width
    }

    /// Bottom edge (exclusive).
    #[must_use]
    pub const fn bottom(&self) -> i64 {
        self.y + self.height
    }

    /// Whether `other` lies within this rectangle.
    #[must_use]
    pub const fn contains(&self, other: &Self) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }
}

/// A zone of a dashboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZonePlan {
    /// The source zone (`zone:<dashboard>/<zone id>`).
    pub id: NodeId,
    /// Tableau's zone id (`id`), which is also the id Tableau's API reports for the object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_id: Option<i64>,
    /// The container this zone is laid out in; absent for the tiled root and top-level floating
    /// zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeId>,
    /// What kind of object the zone is.
    pub kind: ZoneKind,
    /// What the zone shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<ZoneContent>,
    /// The zone's rectangle, margins included (Tableau reports this rectangle for the object).
    pub outer: Rect,
    /// The content rectangle: [`ZonePlan::outer`] less margin, border and padding.
    pub inner: Rect,
    /// Margin, border, padding and background, as authored.
    pub decoration: Decoration,
    /// Whether the zone floats (positioned freely rather than tiled in a container).
    pub floating: bool,
    /// Drawing order: 0 is drawn first (furthest back). Equals the zone's index in
    /// [`DashboardPlan::zones`].
    pub z: u32,
    /// Whether the zone is shown initially, and what can change that.
    pub visibility: ZoneVisibility,
    /// How [`ZonePlan::outer`] was obtained.
    pub geometry: GeometrySource,
    /// The worksheet title, for worksheet zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TitlePlan>,
    /// The worksheet caption, for worksheet zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<CaptionPlan>,
}

/// The kind of a dashboard object.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ZoneKind {
    /// A worksheet, with its title and caption when shown (Tableau draws them inside the zone).
    Worksheet,
    /// A text object.
    Text,
    /// The dashboard title (`title` zone).
    DashboardTitle,
    /// An image.
    Image,
    /// A web page.
    WebPage,
    /// A blank spacer.
    Blank,
    /// A filter control.
    FilterControl,
    /// A parameter control.
    ParameterControl,
    /// A color legend.
    ColorLegend,
    /// A size legend.
    SizeLegend,
    /// A shape legend.
    ShapeLegend,
    /// A map legend.
    MapLegend,
    /// A highlight control.
    HighlightControl,
    /// A button that goes to a sheet.
    NavigationButton,
    /// A button that shows or hides other zones.
    ShowHideButton,
    /// A download button (image, PDF, PowerPoint, crosstab).
    DownloadButton,
    /// Any other button (`dashboard-object`).
    Button,
    /// A dashboard extension.
    Extension,
    /// A story's point navigator.
    StoryNavigator,
    /// The tiled root container (`layout-basic`): children are positioned freely within it.
    TiledContainer,
    /// A horizontal layout container.
    HorizontalContainer,
    /// A vertical layout container.
    VerticalContainer,
    /// A zone type outside the known vocabulary, verbatim.
    Unknown(String),
}

/// What a zone shows. References are resolved ids where the workbook defines the target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ZoneContent {
    /// A worksheet.
    #[serde(rename_all = "camelCase")]
    Worksheet {
        /// The worksheet (`ws:<name>`).
        worksheet: NodeId,
    },
    /// Formatted text.
    #[serde(rename_all = "camelCase")]
    Text {
        /// The text.
        text: FormattedText,
    },
    /// An image.
    #[serde(rename_all = "camelCase")]
    Image {
        /// The image path as written.
        path: String,
        /// The packaged file, when the workbook contains it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset: Option<String>,
        /// Fit to the zone (`is-scaled`).
        scaled: bool,
        /// Centered in the zone (`is-centered`; Tableau's default is centered).
        centered: bool,
        /// Link opened on click.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// A web page.
    #[serde(rename_all = "camelCase")]
    WebPage {
        /// The URL, when set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// A filter control or a legend: the field it shows, for a worksheet.
    #[serde(rename_all = "camelCase")]
    Field {
        /// The field as written.
        reference: FieldRef,
        /// The resolved field (`fld:<data source>/<name>`), when found.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<NodeId>,
        /// The worksheet the control or legend belongs to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worksheet: Option<NodeId>,
        /// The control mode, for example `dropdown`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
    },
    /// A parameter control.
    #[serde(rename_all = "camelCase")]
    Parameter {
        /// The resolved parameter (`param:<name>`), when found.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parameter: Option<NodeId>,
        /// The parameter as written.
        reference: FieldRef,
        /// The control mode, for example `slider`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
    },
    /// A button.
    #[serde(rename_all = "camelCase")]
    Button {
        /// The sheet a navigation button goes to (`ws:`, `db:` or `story:` id), when found.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<NodeId>,
        /// The zones a show/hide button toggles.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        toggles: Vec<NodeId>,
        /// The caption of the initial state.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
        /// The image of the initial state (a packaged file).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        /// Every visual state, in document order: one for a plain button, two for a show/hide
        /// button.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        states: Vec<ButtonStatePlan>,
        /// The index in `states` of the state drawn when the dashboard opens
        /// (`active-visual-state-index`); absent: the first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_state: Option<usize>,
    },
}

/// One visual state of a button: what it draws.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ButtonStatePlan {
    /// The caption.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// The image path, as the workbook names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The packaged file of [`ButtonStatePlan::image`], when it is packaged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// The tooltip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    /// The caption's font attributes (`bold`, `fontname`, `fontsize`, `fontcolor`, …), verbatim.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub font: BTreeMap<String, String>,
}

/// Margin, border, padding and background of a zone, as authored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Decoration {
    /// Margin, outside the border.
    pub margin: Edges,
    /// Border; absent when none is drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<Border>,
    /// Padding, inside the border.
    pub padding: Edges,
    /// Background color (`#rrggbb` or `#rrggbbaa`), when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

/// Widths of the four sides of a box, in pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Edges {
    /// Top.
    pub top: i64,
    /// Right.
    pub right: i64,
    /// Bottom.
    pub bottom: i64,
    /// Left.
    pub left: i64,
}

/// A border.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Border {
    /// Style, for example `solid` or `dotted`.
    pub style: String,
    /// Width in pixels, on every side.
    pub width: i64,
    /// Color, when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Whether a zone is shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZoneVisibility {
    /// Whether the zone is shown when the dashboard opens: false when it, or a container around
    /// it, is hidden (`hidden-by-user`).
    pub initially_visible: bool,
    /// Show/hide buttons that toggle the zone or a container around it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub toggled_by: Vec<NodeId>,
    /// The zone itself is hidden (`hidden-by-user`); [`ZoneVisibility::initially_visible`] is
    /// also false when only a container around it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// How a zone's rectangle was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GeometrySource {
    /// From the coordinates stored in the workbook, at the size they were authored for.
    Stored,
    /// Solved by the planner's layout rules at a size other than the authored one.
    Solved,
    /// An estimate: the file does not determine the rectangle (see the planner's diagnostics).
    Estimated,
}

/// The title of a worksheet zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TitlePlan {
    /// Whether the title is shown.
    pub shown: bool,
    /// The custom title; absent when the worksheet uses Tableau's default (its name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<FormattedText>,
    /// Estimated height of the title band at the top of [`ZonePlan::inner`], in pixels; zero
    /// when not shown. An estimate: it depends on font metrics.
    pub estimated_height: i64,
}

/// The caption of a worksheet zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaptionPlan {
    /// Whether the caption is shown (`show-caption`).
    pub shown: bool,
    /// The caption; absent when the worksheet has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<FormattedText>,
}
