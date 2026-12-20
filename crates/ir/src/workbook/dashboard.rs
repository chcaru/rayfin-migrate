//! Dashboards, zones, device layouts and stories.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::datasource::{DataSourceUse, Dependency};
use super::style::{Format, StyleRule};
use super::{
    FieldRef, FormattedText, GenericElement, LayoutDirection, SheetRef, SizingMode, ZoneType,
};
use crate::{NodeId, SourceLocation};

/// A dashboard (`<dashboard>` other than a storyboard).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    /// Node id (`db:<name>`).
    pub id: NodeId,
    /// The `<dashboard>` element.
    pub location: SourceLocation,
    /// Name (`name`).
    pub name: String,
    /// Sheet id (`simple-id@uuid`). Navigation buttons refer to the window id instead
    /// ([`Window::uuid`](super::Window::uuid)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// Custom title (`layout-options/title`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<FormattedText>,
    /// Size.
    pub sizing: Sizing,
    /// `enable-sort-zone-taborder`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_sort_zone_taborder: Option<bool>,
    /// The zone tree: the top-level zones in document order. The first is the tiled root
    /// layout; the others are floating (see [`Zone::floating`]).
    pub zones: Vec<Zone>,
    /// Device layouts (phone, tablet), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub device_layouts: Vec<DeviceLayout>,
    /// Data sources the dashboard uses directly (`datasources`), for filter and parameter
    /// controls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datasources: Vec<DataSourceUse>,
    /// Fields the dashboard uses directly (`datasource-dependencies`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<Dependency>,
    /// The dashboard's style rules, in document order.
    pub style: Vec<StyleRule>,
}

/// The size of a dashboard, story or device layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Sizing {
    /// The sizing mode: `sizing-mode` when written; otherwise `automatic` without a `<size>`
    /// element, `fixed` when the minimum and maximum sizes are equal, and `range` when they
    /// are not.
    pub mode: SizingMode,
    /// Whether [`Sizing::mode`] was written (`sizing-mode`) rather than derived.
    pub explicit: bool,
    /// `minwidth`, in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_width: Option<i64>,
    /// `minheight`, in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_height: Option<i64>,
    /// `maxwidth`, in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width: Option<i64>,
    /// `maxheight`, in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<i64>,
    /// Preset (`preset-index`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_index: Option<String>,
}

/// A zone of a dashboard or story (`<zone>`).
///
/// Coordinates are in Tableau's layout units: the root zone spans 0 to 100000 on each axis,
/// regardless of the dashboard size in pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Zone {
    /// Node id (`zone:<dashboard>[/<layout>]/<zone id>`).
    pub id: NodeId,
    /// The `<zone>` element.
    pub location: SourceLocation,
    /// Zone id (`id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_id: Option<i64>,
    /// Zone type: `type-v2`, else `type`, else a worksheet when `name` is set. A zone with
    /// none of these is reported and typed `Unknown("")`.
    pub zone_type: ZoneType,
    /// `name`: the worksheet shown, for a worksheet zone; the worksheet a control or legend
    /// belongs to, for filter, parameter and legend zones; otherwise a label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The worksheet shown, for worksheet zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<SheetRef>,
    /// `x`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i64>,
    /// `y`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i64>,
    /// `w`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<i64>,
    /// `h`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<i64>,
    /// Whether the zone floats. Tableau writes no attribute for this: floating zones are the
    /// top-level zones after the first (the tiled root). Zones inside containers never float.
    pub floating: bool,
    /// Direction of a flow container (`param` of a `layout-flow` zone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<LayoutDirection>,
    /// The field or parameter of a control or legend (`param` of `filter`, `paramctrl`,
    /// `color`, `size`, `shape`, `map` and `highlighter` zones). A `color` zone of a color by
    /// several fields lists them one per line; this is the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<FieldRef>,
    /// `param` of any other zone type, verbatim (for example the image path of a `bitmap`
    /// zone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    /// Control mode (`mode`), for example `dropdown`, `checkdropdown`, `slider`, `radiolist`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Which values a filter control lists (`values`), for example `relevant` or `database`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<String>,
    /// URL of a `web` zone, or link of an image (`url`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Alternative text (`alt-text`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_text: Option<String>,
    /// Hidden by the user (`hidden-by-user`).
    pub hidden: bool,
    /// Whether the title is shown (`show-title`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_title: Option<bool>,
    /// Fixed size along the parent's direction (`fixed-size`), in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_size: Option<i64>,
    /// Whether the zone has a fixed size (`is-fixed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_fixed: Option<bool>,
    /// Other display options (`forceUpdate`, `hide-readout`, `is-centered`, `is-scaled`,
    /// `removable`, `show-domain`, `show-null-ctrls`, `show-apply`, `leg-item-layout`,
    /// `single-line`, `show-caption`, `custom-title`, `layout-strategy-id`,
    /// `paired-zone-id`, `pane-specification-id`), by attribute name. Generic.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
    /// Text of a `text` or `title` zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<FormattedText>,
    /// The zone's style (`zone-style/format`): borders, background, margins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub style: Vec<Format>,
    /// The button of a `dashboard-object` zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<Button>,
    /// The story point navigator of a `flipboard` zone. Its story points are in
    /// [`Story::points`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flipboard: Option<Flipboard>,
    /// Child zones, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Zone>,
}

/// A button (`<button>`): navigation, show/hide or download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Button {
    /// The action command (`action`), verbatim, for example
    /// `tabdoc:goto-sheet window-id="{...}"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// The sheet a navigation button goes to, resolved from the window id in
    /// [`Button::action`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<SheetRef>,
    /// The show/hide command (`toggle-action`), verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle_action: Option<String>,
    /// Zone ids a show/hide button toggles, from [`Button::toggle_action`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub toggled_zones: Vec<i64>,
    /// `button-type`: `text` or image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_type: Option<String>,
    /// `active-visual-state-index`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_state: Option<String>,
    /// Visual states (`button-visual-state`), in document order: one for a plain button,
    /// two (off, on) for a show/hide button.
    pub states: Vec<ButtonState>,
}

/// A visual state of a button (`<button-visual-state>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ButtonState {
    /// Image (`image-path`), a packaged file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Caption (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Tooltip (`tooltip-text`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    /// Caption font (`button-caption-font-style`), by attribute name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub font: BTreeMap<String, String>,
}

/// The story point navigator (`<flipboard>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Flipboard {
    /// Story point shown (`active-id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_id: Option<String>,
    /// Navigator style (`nav-type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nav_type: Option<String>,
    /// `show-nav-arrows`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_nav_arrows: Option<bool>,
}

/// A device layout (`<devicelayout>`): an alternative zone tree for phones or tablets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLayout {
    /// Node id (`layout:<dashboard>/<name>`).
    pub id: NodeId,
    /// The `<devicelayout>` element.
    pub location: SourceLocation,
    /// Name (`name`), for example `Phone`.
    pub name: String,
    /// Whether Tableau generated it (`auto-generated`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_generated: Option<bool>,
    /// Size.
    pub sizing: Sizing,
    /// The zone tree.
    pub zones: Vec<Zone>,
}

/// A story (`<dashboard type='storyboard'>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Story {
    /// Node id (`story:<name>`).
    pub id: NodeId,
    /// The `<dashboard>` element.
    pub location: SourceLocation,
    /// Name (`name`).
    pub name: String,
    /// Sheet id (`simple-id@uuid`). Navigation buttons refer to the window id instead
    /// ([`Window::uuid`](super::Window::uuid)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// Size.
    pub sizing: Sizing,
    /// The zone tree (title, navigator and the story point area).
    pub zones: Vec<Zone>,
    /// Story points, in order.
    pub points: Vec<StoryPoint>,
    /// Custom title (`layout-options/title`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<FormattedText>,
    /// Device layouts, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub device_layouts: Vec<DeviceLayout>,
    /// Data sources the story uses directly.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datasources: Vec<DataSourceUse>,
    /// Fields the story uses directly.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<Dependency>,
    /// The story's style rules.
    pub style: Vec<StyleRule>,
}

/// A story point (`<story-point>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoryPoint {
    /// Node id (`point:<story>/<id>`).
    pub id: NodeId,
    /// The `<story-point>` element.
    pub location: SourceLocation,
    /// Story point id (`id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point_id: Option<String>,
    /// Caption (`caption`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// The worksheet or dashboard shown (`captured-sheet`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<SheetRef>,
    /// Changes captured with the story point (`capturedDeltas`): filter, parameter and zone
    /// state of the shown sheet. Generic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_deltas: Option<GenericElement>,
    /// Unsaved changes (`currentDeltas`). Generic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_deltas: Option<GenericElement>,
}
