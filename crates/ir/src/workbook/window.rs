//! Windows (`windows/window`): the tabs of the authoring UI and the cards around each sheet.
//!
//! Only what later stages need is modelled: which sheets are hidden, the window id that
//! navigation buttons refer to, the cards (filter and parameter controls, legends, shelves)
//! shown around a worksheet with the size of the strip each is in, and how a worksheet's tab or
//! a dashboard sizes each sheet it shows (its zoom). The rest of a viewpoint (highlight,
//! selection, map tools) is UI state and is not extracted (it is on the extractor's ignore
//! list).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{CardType, FieldRef, SheetRef, ViewZoom, WindowClass};
use crate::{NodeId, SourceLocation};

/// A window (`<window>`): one tab of the workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    /// Node id (`window:<name>`).
    pub id: NodeId,
    /// The `<window>` element.
    pub location: SourceLocation,
    /// The worksheet, dashboard or story shown (`name`).
    pub sheet: SheetRef,
    /// What kind of sheet it shows (`class`). Story windows have class `dashboard`, as a
    /// story is a dashboard of type `storyboard` in the XML.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<WindowClass>,
    /// Window id (`simple-id@uuid`), which navigation buttons refer to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// Whether the tab is hidden (`hidden`), as for worksheets used only in dashboards.
    pub hidden: bool,
    /// Whether the window is maximized (`maximized`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximized: Option<bool>,
    /// Tab color (`tab-color`), for example `#17927d`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_color: Option<String>,
    /// Cards around the view (`cards/edge/strip/card`), in document order.
    pub cards: Vec<Card>,
    /// How a worksheet's own tab fits the view to the window (`viewpoint/zoom@type`); absent:
    /// standard, the sheet's own size. Absent for other windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<ViewZoom>,
    /// How a dashboard window sizes each sheet it shows (`viewpoints/viewpoint`), in document
    /// order; empty for other windows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub viewpoints: Vec<Viewpoint>,
}

/// A sheet shown in a dashboard window, and how the window sizes it (`<viewpoint>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Viewpoint {
    /// The sheet (`name`).
    pub sheet: SheetRef,
    /// The zoom (`zoom@type`); absent: standard, the sheet's own size, scrolling in its zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<ViewZoom>,
}

/// A card shown around a worksheet view (`<card>`): a shelf, a legend or a control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    /// The edge of the window the card is docked to (`edge@name`), for example `left`.
    pub edge: String,
    /// The size of the strip the card is in (`strip@size`): for a strip docked to the left or
    /// right edge, the width of its column of cards (Tableau draws the column 5 pixels wider).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strip_size: Option<i64>,
    /// What the card is (`type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_type: Option<CardType>,
    /// The fields, parameters or column instances the card is about (`param`), in order. A
    /// legend for a combined encoding lists several, one per line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldRef>,
    /// Control style (`mode`), for example `checkdropdown`, `slider`, `compact` or `type_in`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Pane a legend belongs to (`pane-specification-id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_specification_id: Option<String>,
    /// `show-all`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_all: Option<bool>,
    /// `show-domain`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_domain: Option<bool>,
    /// `show-null-ctrls`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_null_controls: Option<bool>,
    /// `show-title`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_title: Option<bool>,
    /// Which values a filter card lists (`values`), as written: for example `relevant`,
    /// `database` or `cascading`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<String>,
}
