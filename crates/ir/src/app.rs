//! The assembly input: everything the assembler needs to write the source of a generated app.
//!
//! `rfm-assemble` builds one [`AppInput`] per workbook from the plans (layout, visual), the
//! semantic IR and the oracle capture; the TypeScript assembler (`packages/assembler`) turns it
//! into an app's source tree without looking anything up elsewhere. The document carries:
//!
//! - the app's identity ([`AppIdentity`]): its package name, connector and environment prefix;
//! - per dashboard, its layout plan or page descriptor and, per zone that draws something, what the zone renders
//!   ([`DashboardModule`], [`ZoneModule`]);
//! - per visible worksheet, its visual plan and the plan lowered to the component library's chart
//!   grammar ([`SheetModule`], [`ChartSpec`]), or the constructs that block it ([`Blocker`]);
//! - per worksheet, the query module the sheet reads ([`QueryModule`]): its fields, each standing
//!   for one column instance, and its DAX once the data path supplies it;
//! - scales shared by a sheet and a legend zone ([`ScaleModule`]), packaged images ([`AppAsset`]);
//! - separately from the app's own source, fixture rows per query, taken from the capture
//!   ([`Fixture`]), which the generated app renders in tests and under the gate harness.
//!
//! Every name in the document (components, files, field keys, DOM ids) is derived from Tableau's
//! names by the builder, deterministically; the assembler uses them as given.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::gates::NotEvaluable;
use crate::layout::{Border, DashboardPlan, Edges, PageKind, PixelSize, Rect};
use crate::plan::{
    FusedColumn, Literal, ModuleInput, ModuleStatus, NamedMember, PlanInput, QueryTemplate,
    VariantCase,
};
use crate::visual::{
    AxisLines, Direction, LabelScope, LabelSide, ReferenceScope, ShelfKind, WorksheetPlan,
};
use crate::{Diagnostics, NodeId};

/// Version of the assembly input's shape. Bump on any change a consumer could observe.
pub const APP_INPUT_VERSION: u32 = 23;

/// The assembly input of one workbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppInput {
    /// [`APP_INPUT_VERSION`].
    pub version: u32,
    /// The source workbook.
    pub workbook: NodeId,
    /// The app's identity.
    pub app: AppIdentity,
    /// The workbook's locale (`en_GB`), which orders the day and the month in Tableau's
    /// automatic date formats; absent, Tableau's default `en_US`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// One module per page, in the workbook's tab order: each dashboard, and each worksheet
    /// published as a tab of its own.
    pub dashboards: Vec<DashboardModule>,
    /// One module per worksheet a page shows when it opens, in document order, then one per
    /// worksheet only a parameter's value shows.
    pub sheets: Vec<SheetModule>,
    /// The inputs the query modules read, in the data plan's order: the parameters a viewer can
    /// change (`state/parameters.ts`) and the clock, which the app reads itself (the kit's
    /// `clock`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<AppParameter>,
    /// The workbook's filter and parameter actions as the app answers them, sorted by action
    /// and source (`state/actions.ts`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<AppAction>,
    /// The charts whose selection [`AppInput::actions`] read, in the order of
    /// [`AppInput::sheets`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selections: Vec<AppSelection>,
    /// One query module per sheet, in the order of [`AppInput::sheets`].
    pub queries: Vec<QueryModule>,
    /// The queries that list the members of the filter controls the dashboards draw, one per
    /// worksheet and filter, in the order the controls are first drawn. Added without a version
    /// bump: a consumer that does not read it draws the controls as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<AppDomain>,
    /// Queries that answer several sheets of one dashboard together, in the data plan's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fused: Vec<AppFusedQuery>,
    /// What each dashboard sends together, in the data plan's order: the app's default path to
    /// the model (each sheet's query, or its slice of a fused one, a statement of its request).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<AppRequest>,
    /// Scales shared by a sheet and the legend zones that show them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scales: Vec<ScaleModule>,
    /// Packaged images the app serves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<AppAsset>,
    /// Rows per query as Tableau showed them; test and gate data, never part of the app's source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixtures: Vec<Fixture>,
    /// What could not be carried over exactly (code prefix `ASM`).
    pub diagnostics: Diagnostics,
}

impl AppInput {
    /// Checks that every page has exactly one source of its kind and size.
    ///
    /// # Errors
    ///
    /// Returns [`PageShapeError`] for the first page with neither or both.
    pub fn check_pages(&self) -> Result<(), PageShapeError> {
        self.dashboards
            .iter()
            .try_for_each(|page| page.page_spec().map(|_| ()))
    }

    /// The sheet module of a worksheet.
    #[must_use]
    pub fn sheet(&self, worksheet: &NodeId) -> Option<&SheetModule> {
        self.sheets.iter().find(|sheet| &sheet.id == worksheet)
    }

    /// A query module by name.
    #[must_use]
    pub fn query(&self, name: &str) -> Option<&QueryModule> {
        self.queries.iter().find(|query| query.name == name)
    }

    /// The fixture of a query in the dashboard as it opens.
    #[must_use]
    pub fn fixture(&self, query: &str) -> Option<&Fixture> {
        self.fixtures
            .iter()
            .find(|fixture| fixture.query == query && fixture.scenario.is_none())
    }
}

/// Who the app is: names used in its package, its Rayfin project and its environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppIdentity {
    /// Human-readable title: the workbook's file name without its extension.
    pub title: String,
    /// npm package and Rayfin project name (lowercase, `-` separated). The frontend package is
    /// `@<package>/frontend`.
    pub package: String,
    /// Name of the semantic model connector in `rayfin.yml` (lowercase letters and digits).
    pub connector: String,
    /// Prefix of the environment variables that name the model (`<prefix>_MODEL_WORKSPACE_ID`,
    /// `<prefix>_MODEL_ID`).
    pub env_prefix: String,
}

/// One page as a module of the app: a dashboard (`src/dashboards/<component>.tsx`), or a
/// worksheet's own tab (`src/tabs/<component>.tsx`), laid out by its plan as a dashboard is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardModule {
    /// The dashboard (`db:<name>`), or the worksheet a tab shows (`ws:<name>`).
    pub id: NodeId,
    /// Its name in the workbook.
    pub name: String,
    /// React component name (PascalCase).
    pub component: String,
    /// Path of the module relative to `src/`, without extension.
    pub file: String,
    /// The dashboard element's id (`data-rfm-dashboard`).
    pub dom_id: String,
    /// The layout plan of the dashboard.
    ///
    /// Exactly one of `plan` and `page` is present; read the page's kind and size through
    /// `page_spec`, never from `plan`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "DashboardPlan")]
    pub plan: Option<DashboardPlan>,
    /// What the page is and the size it draws at, when it has no layout plan.
    ///
    /// Exactly one of `plan` and `page` is present; read the page's kind and size through `page_spec`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "PageSpec")]
    pub page: Option<PageSpec>,
    /// The zones that draw something, in drawing order. Zones that draw nothing (containers and
    /// blanks without a background or border) are left out; hidden zones are left out with a
    /// diagnostic, unless a show/hide button of the dashboard or a parameter's value shows them.
    pub zones: Vec<ZoneModule>,
    /// The dashboard's show/hide states: one per show/hide button the app draws, and one per zone
    /// that follows a parameter and has something to draw.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub toggles: Vec<ToggleState>,
    /// Groups of selectable chart DOM IDs sharing an unplanned on-select filter action.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub co_sources: Vec<Vec<String>>,
    /// What Tableau does on the dashboard that the app does not; each counts as unfinished.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omissions: Vec<Blocker>,
}

impl DashboardModule {
    /// The kind and size of this page, from its plan or its page descriptor.
    ///
    /// # Errors
    ///
    /// Returns [`PageShapeError`] if neither or both sources are present.
    pub fn page_spec(&self) -> Result<PageSpec, PageShapeError> {
        match (&self.plan, self.page) {
            (Some(plan), None) => Ok(PageSpec {
                kind: plan.page,
                size: plan.size,
            }),
            (None, Some(page)) => Ok(page),
            (None, None) => Err(PageShapeError::Neither(self.name.clone())),
            (Some(_), Some(_)) => Err(PageShapeError::Both(self.name.clone())),
        }
    }
}

/// Why a page does not have exactly one source of its kind and size.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PageShapeError {
    /// The named page has neither a layout plan nor a page descriptor.
    #[error("PageShapeError: page {0:?} has neither a layout plan nor a page descriptor")]
    Neither(String),
    /// The named page has both a layout plan and a page descriptor.
    #[error("PageShapeError: page {0:?} has both a layout plan and a page descriptor")]
    Both(String),
}

/// What a page is and the size it draws at, without a layout plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PageSpec {
    /// What the page is.
    #[serde(default, skip_serializing_if = "PageKind::is_dashboard")]
    pub kind: PageKind,
    /// The size of the page, in CSS pixels.
    pub size: PixelSize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planless_page_shape_requires_exactly_one_descriptor() {
        let mut input: AppInput =
            serde_json::from_str(include_str!("../../assemble/tests/golden/app-input.json"))
                .unwrap();
        let name = input.dashboards[0].name.clone();
        let page = input.dashboards[0].page_spec().unwrap();
        input.dashboards[0].page = Some(page);
        assert_eq!(input.check_pages(), Err(PageShapeError::Both(name.clone())));

        input.dashboards[0].plan = None;
        assert_eq!(input.check_pages(), Ok(()));
        assert_eq!(input.dashboards[0].page_spec(), Ok(page));

        input.dashboards[0].page = None;
        assert_eq!(input.check_pages(), Err(PageShapeError::Neither(name)));
    }
}

/// Whether some zones are shown: state of the dashboard component that a show/hide button
/// switches, or a test of a parameter's value. One of `button` and `follows` is present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToggleState {
    /// Name of the state (a camelCase identifier, unique in the dashboard).
    pub name: String,
    /// The button's zone in the layout plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<NodeId>,
    /// The parameter's values that show the zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<FollowedParameter>,
    /// The zones are shown when the dashboard opens.
    pub initially_shown: bool,
}

/// The values of a parameter that show some zones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FollowedParameter {
    /// The parameter's key in [`AppInput::inputs`].
    pub input: String,
    /// The values that show the zones.
    pub values: Vec<Literal>,
}

/// One zone of a dashboard as the app draws it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZoneModule {
    /// The zone in the layout plan.
    pub zone: NodeId,
    /// Tableau's zone id, which the capture reports as the dashboard object id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_id: Option<i64>,
    /// The zone element's id (`data-rfm-zone`).
    pub dom_id: String,
    /// The zone's outer rectangle, margin included: the rectangle Tableau reports for the object.
    pub rect: Rect,
    /// Margin, border, padding and background, from the outside in.
    pub frame: ZoneFrame,
    /// What the zone draws inside its frame.
    pub content: ZoneRender,
    /// The [`ToggleState`] that shows the zone: drawn only while it is on. Absent: always drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_by: Option<String>,
}

/// The frame of a zone. Background and border are drawn inside the margin, padding inside the
/// border.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZoneFrame {
    /// Margin.
    pub margin: Edges,
    /// Border, if drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<Border>,
    /// Padding.
    pub padding: Edges,
    /// Background color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

/// What a zone draws inside its frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ZoneRender {
    /// Only its frame: a container or blank with a background or border.
    Frame,
    /// A worksheet.
    #[serde(rename_all = "camelCase")]
    Sheet {
        /// The worksheet; its module is in [`AppInput::sheets`].
        sheet: NodeId,
        /// The zone hides the title the sheet's module draws: another zone showing the sheet
        /// shows it, as a worksheet's own tab does when a dashboard hides it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        untitled: bool,
        /// The zone places the sheet with Tableau's Standard fit, and its columns are one discrete
        /// field over continuous rows: they take Tableau's fixed width per column, and the view
        /// leaves the rest of the zone blank.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        standard: bool,
    },
    /// Formatted text (text zones and the dashboard title).
    #[serde(rename_all = "camelCase")]
    Text {
        /// Paragraphs, top to bottom.
        paragraphs: Vec<Paragraph>,
    },
    /// A packaged image.
    #[serde(rename_all = "camelCase")]
    Image {
        /// The image's file name in [`AppInput::assets`].
        asset: String,
        /// How the image fills the zone.
        fit: ImageFit,
        /// Centered in the zone.
        center: bool,
    },
    /// A legend: shows a scale of a sheet.
    #[serde(rename_all = "camelCase")]
    Legend {
        /// The legend's kind.
        channel: LegendChannel,
        /// The scale it shows, in [`AppInput::scales`].
        scale: String,
        /// The zone hides its title (`show-title='false'`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        untitled: bool,
        /// The title in the workbook's style, where it is not the legend title's default
        /// (formatted in the sheet's `legend-title-text`, or the style theme's); absent: the
        /// scale's title in the library's legend title style.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<Vec<Paragraph>>,
    },
    /// A size or shape legend: how a sheet's chart sizes or shapes its marks by a field, on the
    /// library's default scale for the field and the mark.
    #[serde(rename_all = "camelCase")]
    FieldLegend {
        /// The legend's kind: size or shape.
        channel: LegendChannel,
        /// The sheet, in [`AppInput::sheets`]; its chart has a layer sized or shaped by the field.
        sheet: NodeId,
        /// The field, by its key in the sheet's query.
        field: String,
        /// The zone hides its title (`show-title='false'`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        untitled: bool,
        /// The title, where the workbook renames the legend or styles its title; absent: the
        /// field's title in the library's legend title style.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<Vec<Paragraph>>,
    },
    /// A button that goes to a dashboard of the app.
    #[serde(rename_all = "camelCase")]
    NavigationButton {
        /// The dashboard it goes to, in [`AppInput::dashboards`].
        dashboard: NodeId,
        /// What it shows.
        face: ButtonFace,
    },
    /// A button that shows and hides zones of its dashboard.
    #[serde(rename_all = "camelCase")]
    ShowHideButton {
        /// The state it switches, in [`DashboardModule::toggles`].
        toggle: String,
        /// What it shows while the zones are shown.
        when_shown: Box<ButtonFace>,
        /// What it shows while the zones are hidden.
        when_hidden: Box<ButtonFace>,
    },
    /// A parameter control: shows one of the app's inputs and sets it.
    #[serde(rename_all = "camelCase")]
    ParameterControl {
        /// The input, a key of [`AppInput::inputs`].
        input: String,
        /// How it is drawn.
        mode: ControlMode,
        /// The labels Tableau shows for values of the domain instead of the value (aliases), in
        /// the domain's order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        aliases: Vec<ValueAlias>,
        /// The author's title, where it is not the parameter's caption.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The zone hides its title (`show-title='false'`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        untitled: bool,
    },
    /// A filter control. With an input it shows and sets that filter of the app's store, so the
    /// queries reading it re-run; without one (no data plan supplied the filter, or the filter is
    /// of a kind the store does not hold) it is drawn in the workbook's saved state and does not
    /// act, and counts as a placeholder ([`ZoneRender::unfinished`]).
    #[serde(rename_all = "camelCase")]
    FilterControl {
        /// The filter, a key of [`AppInput::inputs`]; `None`: not wired.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
        /// The filtered column instance's qualified Tableau id, when its date part formats the labels.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tableau_id: Option<String>,
        /// Its title: the author's, else Tableau's default (the field's caption, with the date
        /// part it is filtered by: "Year of Order Date").
        title: String,
        /// How it is drawn.
        mode: ControlMode,
        /// Whether several values can be chosen (check boxes, a multi-value drop-down).
        multiple: bool,
        /// What it shows selected in the saved state.
        shown: FilterShown,
        /// The zone hides its title (`show-title='false'`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        untitled: bool,
        /// Whether the workbook offers member search on this filter control.
        search: bool,
        /// The query that lists its members, a name of [`AppInput::domains`]; `None`: it lists
        /// the members its saved and current states name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        domain: Option<String>,
        /// The ordered items of a Measure Names control, which do not need a domain query.
        /// When present, this list takes precedence over members named by the control's states.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        measures: Option<Vec<NamedMember>>,
    },
    /// Something the app cannot draw yet: drawn as a visible, labelled placeholder.
    #[serde(rename_all = "camelCase")]
    Placeholder {
        /// The construct that blocks it.
        construct: Construct,
        /// What it is, for the placeholder's label.
        label: String,
    },
}

impl ZoneRender {
    /// The construct a zone stands in for and its label, when it is not finished: a
    /// placeholder, a control drawn but not acting, or a member control that acts but cannot
    /// list the field's members (no domain query or static list: it offers only the members its
    /// states name).
    #[must_use]
    pub fn unfinished(&self) -> Option<(Construct, String)> {
        match self {
            Self::Placeholder { construct, label } => Some((*construct, label.clone())),
            Self::FilterControl {
                input: None, title, ..
            } => Some((
                Construct::FilterControl,
                format!("Filter: {title} (drawn, not wired)"),
            )),
            Self::FilterControl {
                input: Some(_),
                title,
                mode: ControlMode::List | ControlMode::Dropdown | ControlMode::Slider,
                shown: FilterShown::All | FilterShown::Members { .. },
                domain: None,
                measures: None,
                ..
            } => Some((
                Construct::FilterControlDomain,
                format!("Filter: {title} (wired, lists only the members its states name)"),
            )),
            _ => None,
        }
    }
}

/// How a filter or parameter control is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ControlMode {
    /// A drop-down (Tableau's compact list).
    Dropdown,
    /// A list of radio buttons or check boxes.
    List,
    /// A slider.
    Slider,
    /// A text box (a date picker for a date).
    TypeIn,
}

/// What a filter control shows selected in the workbook's saved state. The workbook names only the
/// members a filter keeps or drops, not every member of the field: a list control shows those.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum FilterShown {
    /// Every member: "(All)".
    All,
    /// The listed members, as displayed, in the workbook's order.
    Members {
        /// The members.
        members: Vec<String>,
        /// Whether they are the members dropped (the rest is kept).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        exclude: bool,
    },
    /// A range of values, its bounds as displayed; an absent bound is open.
    Range {
        /// The lower bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<String>,
        /// The upper bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<String>,
    },
}

/// A value's display alias.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ValueAlias {
    /// The value.
    pub value: crate::plan::Literal,
    /// What Tableau shows for it.
    pub label: String,
}

/// What a button shows: a caption or an image (neither: the library's glyph), and a tooltip.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ButtonFace {
    /// The caption, in its style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Run>,
    /// The image's file name in [`AppInput::assets`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The tooltip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
}

/// How an image fills its zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ImageFit {
    /// Scaled to fit, keeping its aspect ratio.
    Fit,
    /// Stretched to the zone.
    Stretch,
    /// At its natural size.
    None,
}

/// The channel a legend shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LegendChannel {
    /// A color legend.
    Color,
    /// A size legend.
    Size,
    /// A shape legend.
    Shape,
}

/// A paragraph of formatted text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Paragraph {
    /// Horizontal alignment; absent: left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<TextAlign>,
    /// Runs, left to right. An empty paragraph is an empty line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<Run>,
}

/// Horizontal text alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TextAlign {
    /// Left.
    Left,
    /// Centered.
    Center,
    /// Right.
    Right,
}

/// A run of text in one style; absent style properties take the text block's base style.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    /// The text, without line breaks.
    pub text: String,
    /// Bold.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    /// Italic.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// Underlined.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
    /// Font family.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    /// Font size in points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    /// Text color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// The parameter whose current value the run shows (Tableau's `<[Parameters].[P]>`), or in a
    /// worksheet's title the filter whose current members it shows (`All`, `None`, two joined
    /// by ` & `, three by commas, else the first three and how many more), a key of
    /// [`AppInput::inputs`]; `text` is then what the filter's saved state shows, or for a
    /// parameter the alias of its saved value, else the value as the workbook writes it (a date
    /// as `YYYY-MM-DD`), which the app does not draw: it draws the library's label of the current
    /// value (its alias, else in the parameter's format), and its tests expect that label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// The query field whose value the run shows (a field of the view in a worksheet's title,
    /// `<[ds].[field]>`), a key of the sheet's query fields: its value across the sheet's rows,
    /// formatted; `text` is then the reference as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The labels Tableau shows for values of that parameter or filter instead of the value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<ValueAlias>,
}

/// One worksheet as a module of the app (`src/sheets/<component>.tsx`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetModule {
    /// The worksheet (`ws:<name>`).
    pub id: NodeId,
    /// Its name in the workbook.
    pub name: String,
    /// React component name (PascalCase).
    pub component: String,
    /// Path of the module relative to `src/`, without extension.
    pub file: String,
    /// The chart's id (`data-rfm-chart`, and the probe's chart id).
    pub dom_id: String,
    /// The query module the sheet reads.
    pub query: String,
    /// The worksheet's visual plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "WorksheetPlan")]
    pub plan: Option<WorksheetPlan>,
    /// The plan in the chart grammar; absent when a construct other than a layout blocks it (a
    /// sheet refused for where its marks go keeps it for the legends that show its scales).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<ChartSpec>,
    /// Constructs the component library cannot express yet; the sheet is drawn as a placeholder
    /// when there is any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<Blocker>,
    /// Parts of the worksheet a viewer sees in Tableau that the app leaves out while drawing the
    /// rest, such as a row of totals; each counts as an unfinished construct, as a placeholder
    /// does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omissions: Vec<Blocker>,
    /// Its rows scroll as Tableau scrolls a table: the rows shelf is discrete with no axis, and
    /// every dashboard showing the sheet sizes it standard or to its width. The app draws it as a
    /// table of fixed row height showing the rows in view.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scrolls_rows: bool,
    /// The height of one row of a scrolling table, in pixels, as the workbook sets it (a cell
    /// height for the innermost field on rows, or the cell height); absent for the library's
    /// default, 20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_height: Option<u32>,
    /// The grand totals the sheet draws, in the data plan's order (rows, columns, both): each a
    /// query of its own beside the sheet's. A total the view shows and the sheet does not draw
    /// is an omission.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub totals: Vec<SheetTotal>,
}

/// A grand total a sheet draws (the data plan's [`crate::plan::TotalPlan`]): the sheet's
/// measures aggregated again without the dimensions it totals across, drawn as a last row or
/// column headed by its label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetTotal {
    /// Which total.
    pub kind: crate::plan::TotalKind,
    /// The sheet's fields it totals across, by key, in the sheet query's order: the fields its
    /// query does not return, whose header reads the label.
    pub across: Vec<String>,
    /// What its header reads: the label the workbook sets on the outermost field it totals
    /// across, or Tableau's "Grand Total".
    pub label: String,
    /// Its query: [`QueryModule::sheet`] is the sheet's worksheet, its fields the sheet's less
    /// `across`, in the same order.
    pub query: QueryModule,
}

/// A construct that blocks a sheet or zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Blocker {
    /// The kind of construct.
    pub construct: Construct,
    /// What exactly, for the placeholder and the report.
    pub detail: String,
}

/// The most marks a chart of the component library draws (the library's `MARK_BUDGET`): a sheet
/// whose rows would draw more draws the first rows within it and says so, unless its rows scroll.
pub const MARK_BUDGET: usize = 10_000;

/// The kinds of construct the generated app cannot express yet.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Construct {
    /// A mark type the library does not draw (polygon, map, density).
    Mark,
    /// Marks placed by a layout the library does not compute, with no axis to position them: a
    /// treemap, packed bubbles or a word cloud.
    Layout,
    /// Measure Names and Measure Values.
    MeasureValues,
    /// A shelf arrangement the grammar cannot express.
    Shelves,
    /// A field on a channel the grammar cannot bind that way.
    Channel,
    /// A color, size or shape scheme the library does not support.
    Scheme,
    /// Color by the combination of several fields: one color per combination of their members.
    ColorCombination,
    /// A reference line, band or distribution.
    ReferenceLine,
    /// A sheet that the plan marks unsupported or that draws no layer.
    Sheet,
    /// A filter control.
    FilterControl,
    /// A filter control over members (a list, a drop-down or a slider) that sets its filter
    /// but has no query of the field's members, so it offers only those its states name.
    FilterControlDomain,
    /// A parameter control.
    ParameterControl,
    /// A legend the app has no scale for (size, shape and map legends, or a field without one).
    Legend,
    /// A button, web page, extension or other dashboard object.
    DashboardObject,
    /// An image the app cannot include: not packaged with the workbook, or unreadable.
    Image,
    /// A grand total or subtotal the view shows and the drawn sheet leaves out.
    Totals,
    /// More marks than the library draws ([`MARK_BUDGET`]): the sheet draws its first rows.
    MarkBudget,
    /// A layer of a map the map component does not draw: it draws one layer, the finest.
    MapLayer,
    /// A filter action whose selection the sheet does not follow: selecting marks of its
    /// source leaves the sheet unserved (`rfm_ir::plan::DataPlan::unserved_actions`); or, on a
    /// source sheet, an action the app does not answer, so a selection there is refused
    /// ([`AppAction::Refused`]); or, on a source sheet, an action the app does not wire,
    /// named by why: on hover (`activationHover`), from the tooltip menu (`activationMenu`,
    /// which the workbook writes with no activation type; a click does not fire it, in
    /// Tableau or in the app) or one not known (`activationUnknown`), or a URL, navigation or set
    /// action (`urlAction`, `navigationAction`, `setAction`) or one of a kind not known
    /// (`actionTypeUnknown`). An on-select highlight on named fields dims the other marks on its
    /// drawn targets; with no usable plan record it is left out as `highlightAction`. A drawn
    /// source missing from the record has no planned query and is left out as
    /// `highlightSourceUnplanned`, unless the plan refuses the whole action. The plan or
    /// drawn charts can leave it out as
    /// `activationHover`, `highlightAllFields`, `highlightField` or `highlightTarget`. A filter
    /// action the data plan cannot serve is left out as `filterTargetUnplanned` (no worksheet it
    /// filters is planned with its filter), `filterSourceUnplanned` (the source has no planned
    /// query) or `filterTargetNotDrawn` (no worksheet it filters is drawn from a planned query);
    /// a parameter action as `parameterUnread` (nothing drawn reads the parameter). A parameter
    /// action that sets the parameter the same way from the same marks as another is not an
    /// omission: the other is wired for it ([`AppParameterSource::stands_for`]).
    /// On a source drawn as a placeholder, every action naming it is left out as `sourceNotDrawn`.
    Actions,
    /// Zones of a dashboard a parameter shows or hides: the app keeps them as they open.
    ZoneVisibility,
}

impl Construct {
    /// The construct as serialized, for example `measureValues`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mark => "mark",
            Self::Layout => "layout",
            Self::MeasureValues => "measureValues",
            Self::Shelves => "shelves",
            Self::Channel => "channel",
            Self::Scheme => "scheme",
            Self::ColorCombination => "colorCombination",
            Self::ReferenceLine => "referenceLine",
            Self::Sheet => "sheet",
            Self::FilterControl => "filterControl",
            Self::FilterControlDomain => "filterControlDomain",
            Self::ParameterControl => "parameterControl",
            Self::Legend => "legend",
            Self::DashboardObject => "dashboardObject",
            Self::Image => "image",
            Self::Totals => "totals",
            Self::MarkBudget => "markBudget",
            Self::MapLayer => "mapLayer",
            Self::Actions => "actions",
            Self::ZoneVisibility => "zoneVisibility",
        }
    }
}

/// A worksheet in the chart grammar of the component library (`Chart` and its children). Field
/// names are keys of the sheet's query module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChartSpec {
    /// Title drawn above the chart, when the zone shows one: paragraphs of styled runs, as the
    /// workbook stores them; a style a run leaves unset is the library's text style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Vec<Paragraph>>,
    /// Rows shelf, outer to inner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<ShelfItem>,
    /// Columns shelf, outer to inner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<ShelfItem>,
    /// Marks cards, in drawing order.
    pub layers: Vec<LayerSpec>,
    /// Axes with formatting other than the defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axes: Vec<AxisSpec>,
    /// Headers with formatting or order other than the defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<HeaderSpec>,
    /// Reference lines and bands, in the order of the visual plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ReferenceSpec>,
    /// Row and column dividers Tableau draws across the panes, at most one per shelf.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dividers: Vec<DividerSpec>,
    /// Measure Names and Measure Values, when the sheet uses them: the query returns them
    /// unpivoted, as Tableau's own data has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure_values: Option<MeasureValuesSpec>,
    /// The query field saying which grain a row is at, when the query returns the panes' grains
    /// as one result; each layer then names its grain ([`LayerSpec::grain`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<String>,
    /// The fill behind the table where the worksheet sets one: a CSS colour, `transparent` for
    /// Tableau's "None". Absent: the library's default, white, as Tableau's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// A 1 px line round each pane, a CSS colour, where the workbook's theme draws one (Tableau's
    /// clean theme). Absent: none, as Tableau's default theme. Not drawn on a map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_border: Option<String>,
    /// A geographic map, drawn by the library's `MapChart` instead of `Chart` (experimental, only
    /// with the maps switch). The shelves are then empty and each layer holds the color, size
    /// and tooltip of its marks ([`MapSpec::layers`] says how each is placed when there are
    /// several).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<MapSpec>,
}

/// How a map places its marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MapKind {
    /// A mark per row at its coordinates.
    Symbol,
    /// Each row's area filled.
    Filled,
    /// Each row's spatial value stroked: a line the data's own coordinates build (`MAKELINE`).
    Line,
    /// A text mark per row at its coordinates: the label centred on the point, with no symbol.
    Text,
    /// A line through the rows' points, in the layer's path order (Tableau's line mark on a
    /// map), straight in the map's projection.
    Path,
}

/// The shape of a symbol layer's marks, where it is not the library's circle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MapShape {
    /// A custom shape whose image draws nothing (every pixel transparent): no symbol is drawn,
    /// and the mark keeps a transparent area of its size for hover and tooltips, and its labels.
    None,
}

/// A geographic map: which query fields place the marks and which bundled outlines it draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapSpec {
    /// Symbols at coordinates, filled areas, or lines.
    pub kind: MapKind,
    /// The query field of the finest geographic member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// The query field of the latitude, generated or the author's (symbol maps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latitude: Option<String>,
    /// The query field of the longitude, generated or the author's (symbol maps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longitude: Option<String>,
    /// The query field of Tableau's generated geometry, which its description lists on the marks
    /// card; reported, not drawn from (the outlines are the library's). On a `line` map, the
    /// query field of the spatial value each row's line is drawn from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<String>,
    /// The query field of the gazetteer area id, when the query returns it (filled maps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    /// The outline files the marks join to, relative to the library's `geo` folder
    /// (`countries.json`, `regions/840.json`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<String>,
    /// The line round a filled map's areas when the worksheet sets the marks' border (Color,
    /// Border): its colour (`#rrggbb`), or `none` when the border is off. Absent: Tableau's
    /// automatic outline, a 1 px grey (`docs/spikes/maps.md`, round 16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<String>,
    /// The worksheet writes the marks fully opaque (Color, Opacity 100%), which the chart layer's
    /// opacity does not say apart from none written: Tableau draws a filled map's areas at 80%
    /// when none is written (`docs/spikes/maps.md`, round 16).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opaque: bool,
    /// The colour (`#rrggbb`) of the halo Tableau draws round a symbol map's marks over its
    /// background map: a pale ring just outside each mark (`docs/spikes/maps.md`, round 19).
    /// Absent: no halo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub halo: Option<String>,
    /// Tableau's mark size slider for a symbol map's marks, as the worksheet writes it (Size on
    /// the marks card): the library scales a symbol's area, or a size field's largest symbol, by
    /// it (`docs/spikes/maps.md`, round 19). Absent: none written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_size: Option<f64>,
    /// The shape of a symbol map's marks; absent: the library's circle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<MapShape>,
    /// The outline file drawn as land under the marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// The extent the workbook saves (west, south, east, north, in degrees); else the marks'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extent: Option<[f64; 4]>,
    /// The outline files a filled map loads on demand, by the country prefix of an area id
    /// (`US` → `regions/840.json`, `regions/630.json`): the app loads only those the query's
    /// area ids name.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub regions: std::collections::BTreeMap<String, Vec<String>>,
    /// Tableau's view has a basemap whose streets show at city scale (a background map, not
    /// washed out, its street layers not switched off): at that scale the map says in its corner
    /// that the streets are not shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub streets: bool,
    /// The credits the map shows in its corner: the bundled data it may place a mark by whose
    /// licence requires one wherever it is shipped. Empty: the map is placed only by public-domain
    /// data, and shows none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<MapCredit>,
    /// The map's layers when it draws several, one per layer of the chart and in its order
    /// ([`ChartSpec::layers`], whose color, size, tooltip, detail, label and grain each layer
    /// draws by): how each places its marks. The fields above are then the finest layer's, and
    /// the map draws by these. Empty: the map is one layer, the fields above.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<MapLayerSpec>,
    /// The basemap Tableau's view draws under the marks, as the app draws it from bundled
    /// outlines: its style's water and land, washed out as the workbook saves, and the border
    /// lines its layers show. Absent: the map draws [`MapSpec::background`] in the library's
    /// default look, or nothing without one (Tableau's view has no basemap).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basemap: Option<MapBasemap>,
    /// The view's coordinate on a dual axis (two layers on one coordinate's shelf): Tableau's
    /// description lists that coordinate twice on its shelf, and the probe does too. It changes
    /// nothing the map draws.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dual_axis: Option<MapDualAxis>,
    /// Tableau frames the map's pane with a 1 px grey line: on the evidence, on a map drawn on the
    /// author's own coordinates (latitude and longitude fields on the shelves, not Tableau's
    /// generated ones) and on no other (`docs/spikes/maps.md`, "The map pane's frame").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub framed: bool,
    /// The worksheet centres its labels vertically (the label's vertical alignment `center`):
    /// a symbol's label is drawn on the mark, not below it (Tableau's automatic placement).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub labels_on_marks: bool,
    /// The colour of the worksheet's text (`#rrggbb`), when the workbook or the sheet sets one
    /// other than black: Tableau draws the map's automatic labels in it where it would draw them
    /// black. A label colour the worksheet sets wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_ink: Option<String>,
}

/// A map's coordinate on a dual axis ([`MapSpec::dual_axis`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapDualAxis {
    /// The shelf whose coordinate is on two axes.
    pub shelf: ShelfKind,
    /// Whether its two axes share one scale.
    pub synchronized: bool,
}

/// A map's basemap ([`MapSpec::basemap`]): Tableau's background map, drawn from the bundled
/// outlines with the colours measured on Tableau's renders of each style (`docs/spikes/maps.md`,
/// "The basemap").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapBasemap {
    /// The background map's style.
    pub style: MapStyle,
    /// How far the basemap is washed out toward white, from 0 (not at all) below 1 (a basemap
    /// washed out fully is none).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub washout: f64,
    /// Whether the water layer is shown; without it the sea is the style's plain background.
    pub water: bool,
    /// The border line files drawn over the land, relative to the library's `geo` folder:
    /// `borders.json` (between countries) when the country borders are shown, and
    /// `borders/<country id>.json` (between a country's first-level regions) for each country
    /// the map's members lie in when the state borders are shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub borders: Vec<String>,
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

/// The style of Tableau's background map ([`MapBasemap::style`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MapStyle {
    /// Light: white water, light grey land (the style when the workbook names none).
    Light,
    /// Normal: blue-grey water, light grey land.
    Normal,
    /// Dark.
    Dark,
    /// Streets: blue water, pale green land.
    Streets,
}

/// Bundled data a map may be placed by whose licence requires a credit ([`MapSpec::credits`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MapCredit {
    /// The GeoNames cities outside the US (CC BY 4.0): the library's `GEONAMES_CREDIT`.
    Geonames,
}

/// How one layer of a map of several places its marks ([`MapSpec::layers`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapLayerSpec {
    /// Symbols at the map's coordinates, filled areas, or lines.
    pub kind: MapKind,
    /// The query field of the layer's finest geographic member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// The query field of Tableau's generated geometry on the layer's marks card; reported, not
    /// drawn from. On a `line` layer, the query field of the spatial value its lines are drawn
    /// from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<String>,
    /// The query field of the gazetteer area id the layer's areas join by (filled layers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    /// The outline files the layer's areas join to, relative to the library's `geo` folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<String>,
    /// The line round a filled layer's areas, as [`MapSpec::outline`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<String>,
    /// The layer's pane writes its marks fully opaque, as [`MapSpec::opaque`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opaque: bool,
    /// The halo round the layer's symbols, as [`MapSpec::halo`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub halo: Option<String>,
    /// The mark size slider of the layer's symbols, as [`MapSpec::mark_size`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_size: Option<f64>,
    /// The shape of the layer's symbols, as [`MapSpec::shape`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<MapShape>,
}

/// Measure Values as the query returns them: one row per member, a names column saying which
/// member and a values column holding its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureValuesSpec {
    /// The query field of Measure Names.
    pub names: String,
    /// The query field of Measure Values; absent when the view shows Measure Names without it,
    /// each layer's marks named by the layer's measure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<String>,
    /// The members, in the order Tableau shows them: Measure Values' measures, then the measure
    /// of each other axis a layer draws on (its marks' member, with no value).
    pub members: Vec<MeasureMemberSpec>,
}

/// One member of Measure Values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureMemberSpec {
    /// The value of Measure Names in the member's rows: the member's Tableau id
    /// (`[datasource].[instance]`), as Tableau's data and the data path's query both carry it.
    pub key: String,
    /// The member's column instance.
    pub instance: NodeId,
    /// The name Tableau shows for the member.
    pub title: String,
    // Assembly also uses this slot for the saved Measure Values cell format or the grouped integer
    // format for a labelled, all-whole fold.
    /// Tableau's number format for the member's values, when the worksheet sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau_format: Option<String>,
}

/// A reference line or band on a continuous axis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ReferenceSpec {
    /// A line at one value.
    Line {
        /// The axis's query field.
        axis: String,
        /// Where one value applies.
        scope: ReferenceScope,
        /// The value.
        value: ReferenceValueSpec,
        /// The line's stroke.
        #[serde(default, skip_serializing_if = "LineStyleSpec::is_empty")]
        line: LineStyleSpec,
        /// The visual plan's reference line.
        plan: NodeId,
    },
    /// A band between two values.
    Band {
        /// The axis's query field.
        axis: String,
        /// Where one pair of values applies.
        scope: ReferenceScope,
        /// The band's first edge.
        from: ReferenceValueSpec,
        /// The band's second edge.
        to: ReferenceValueSpec,
        /// Fill color, `#rrggbb`; absent: the library's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<String>,
        /// Fill opacity from 0 to 1, when `fill` is given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_opacity: Option<f64>,
        /// The stroke of both edges; absent: edges are not drawn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<LineStyleSpec>,
        /// The visual plan's reference lines for the two edges.
        plan: [NodeId; 2],
    },
}

/// The value of a reference line or of a band's edge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ReferenceValueSpec {
    /// A number.
    Constant {
        /// The number.
        value: f64,
    },
    /// An aggregate of a field's values over the marks in the scope, computed by the chart from
    /// the rows it draws.
    Aggregate {
        /// The aggregation.
        function: ReferenceFunction,
        /// The field, used continuously.
        field: String,
    },
    /// A parameter's value, which the line follows as the parameter changes. Tableau draws a
    /// line at a parameter written as an aggregate (`AVG`, `MIN`, …) at the parameter's value:
    /// it is one value in every scope.
    Parameter {
        /// The app input of the parameter (an integer, a real, a date or a date and time).
        input: String,
    },
}

/// The aggregations a chart computes for a reference value.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ReferenceFunction {
    /// Mean of the non-null values.
    Average,
    /// Median of the non-null values; of an even count, the mean of the middle two.
    Median,
    /// Smallest value.
    Minimum,
    /// Largest value.
    Maximum,
    /// Sum of the non-null values.
    Sum,
}

/// The stroke of a reference line; each property absent takes the library's default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LineStyleSpec {
    /// Color, `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Opacity from 0 to 1, when not opaque.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    /// Width in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    /// Pattern.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<LinePattern>,
}

impl LineStyleSpec {
    /// Nothing is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// A line's pattern.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum LinePattern {
    /// Solid.
    Solid,
    /// Dashed.
    Dashed,
    /// Dotted.
    Dotted,
}

/// A field used discretely or continuously.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FieldUseSpec {
    /// The query field.
    pub field: String,
    /// Continuous (else discrete).
    pub continuous: bool,
}

/// One item on a shelf.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ShelfItem {
    /// A discrete field: headers.
    Discrete {
        /// The query field.
        field: String,
    },
    /// A continuous field: an axis.
    Continuous {
        /// The query field.
        field: String,
    },
    /// Two continuous fields sharing a pane on two axes.
    #[serde(rename_all = "camelCase")]
    DualAxis {
        /// The first (primary) axis.
        primary: String,
        /// The second axis.
        secondary: String,
        /// Both axes have one range.
        synchronized: bool,
    },
}

/// One marks card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerSpec {
    /// Index of the layer in the visual plan (and of its mark in Tableau's visual specification).
    pub plan_layer: u32,
    /// The library's mark type.
    pub mark: String,
    /// The measure whose panes the layer draws; absent for the "All" card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure: Option<String>,
    /// Color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorSpec>,
    /// Size by a field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<FieldUseSpec>,
    /// Shape by a field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<FieldUseSpec>,
    /// Label fields.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub label: Vec<FieldUseSpec>,
    /// The label fields are bound but labels are not drawn (Tableau's "Show mark labels" off);
    /// never set for text marks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub labels_hidden: bool,
    /// What the label says, as authored in the workbook; absent for the default text (the label
    /// fields, one per line).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_text: Option<Vec<MarkTextPart>>,
    /// The colour labels are drawn in (`#rrggbb`), when the workbook sets one; absent for
    /// Tableau's automatic label colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_color: Option<String>,
    /// The base label font size, when set by the workbook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_font_size: Option<f64>,
    /// The base label font family, when set by the workbook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_font_family: Option<String>,
    /// Whether the base label font is bold, when the workbook sets its weight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_bold: Option<bool>,
    /// Which marks a shown label is drawn on (Tableau's "Marks to label"); absent where every
    /// mark is labelled, and for text marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_marks: Option<LabelMarksSpec>,
    /// The side of a circle or shape its label stands on, when the author sets one; absent for the
    /// library's own place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_side: Option<LabelSide>,
    /// Tooltip fields (Tableau's Tooltip shelf).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tooltip: Vec<FieldUseSpec>,
    /// What the tooltip says, as authored in the workbook; absent for the library's default text
    /// (one `Title: value` line per tooltip field) or no tooltip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip_text: Option<Vec<MarkTextPart>>,
    /// Detail fields.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail: Vec<FieldUseSpec>,
    /// Path field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<FieldUseSpec>,
    /// Angle field (pie).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<FieldUseSpec>,
    /// Stacking, when it differs from the library's default for the mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<StackSpec>,
    /// Mark opacity from 0 to 1, when not opaque.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    /// The marks are one custom image with no visible pixel: nothing is painted for them, and
    /// their labels, tooltips and selection stay. Never set on a map ([`MapSpec::shape`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blank_shape: bool,
    /// The grain whose rows the layer draws (the value of [`ChartSpec::grain`] in its rows),
    /// when the chart has a grain column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<u32>,
    /// The width of a line in pixels, from Tableau's mark size; absent for the library's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_width: Option<f64>,
    /// The share of its band a bar or a Gantt tick fills, or a circle's diameter as a share of its
    /// band, from Tableau's mark size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub band: Option<f64>,
    /// A pie's diameter as a share of its cell's shorter side, from Tableau's mark size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pie_diameter: Option<f64>,
    /// Whether a line draws a marker at each point (Tableau's line markers set to all).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub markers: bool,
    /// The colour of a border round each mark (Tableau's mark borders); not for text, lines or
    /// shapes, which Tableau draws without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
}

/// The marks a layer labels, where not all of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LabelMarksSpec {
    /// The first and last mark of each line.
    LineEnds {
        /// Whether the first mark is labelled.
        first: bool,
        /// Whether the last mark is labelled.
        last: bool,
    },
    /// The marks at the minimum and maximum of a field within each scope.
    Range {
        /// Whether the marks at the minimum are labelled.
        min: bool,
        /// Whether the marks at the maximum are labelled.
        max: bool,
        /// Over which marks the extremes are taken.
        scope: LabelScope,
        /// The field whose extremes are taken; absent for the measure the marks are drawn at.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<FieldUseSpec>,
    },
}

/// A piece of a mark's text: literal text, or a field's value for the mark in the field's format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MarkTextPart {
    /// Literal text; it may hold line breaks.
    Text {
        /// The text.
        text: String,
        /// Its style, when the workbook sets one and the app draws it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<MarkTextStyle>,
    },
    /// A field's value.
    Field {
        /// The field.
        #[serde(flatten)]
        field: FieldUseSpec,
        /// The format the text writes it in, as Tableau writes formats, when it is not the
        /// field's own: the worksheet's cell format of a field whose axis or header writes it in
        /// another.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
        /// Its style, as for text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<MarkTextStyle>,
    },
    /// A parameter's current value, as its control shows it (Tableau's `<[Parameters].[P]>`).
    Parameter {
        /// The app input that holds it, a key of [`AppInput::inputs`].
        input: String,
        /// The labels Tableau shows for values of that parameter instead of the value.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        aliases: Vec<ValueAlias>,
        /// Its style, as for text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<MarkTextStyle>,
    },
}

impl MarkTextPart {
    /// Literal text without a style.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            style: None,
        }
    }

    /// A field's value without a style.
    #[must_use]
    pub fn field(field: FieldUseSpec) -> Self {
        Self::Field {
            field,
            format: None,
            style: None,
        }
    }
}

/// The style of a piece of mark text; absent properties take the base style. A line is aligned
/// as its first piece that sets an alignment says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkTextStyle {
    /// Bold, or false for a label run that explicitly overrides its bold base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub bold: Option<bool>,
    /// Italic.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// Underlined.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
    /// Font family.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    /// Font size in points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    /// Text color, `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Horizontal alignment of the line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<TextAlign>,
}

/// Stacking of a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StackSpec {
    /// Stacked from zero.
    On,
    /// Overlapping.
    Off,
}

/// The color of a layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ColorSpec {
    /// One color for every mark.
    Fixed {
        /// CSS color.
        color: String,
    },
    /// A field with the library's default scale.
    Field {
        /// The query field.
        field: String,
        /// Used continuously (else discretely).
        continuous: bool,
    },
    /// A field with a categorical scale.
    #[serde(rename_all = "camelCase")]
    Categorical {
        /// The scale; declared in the sheet's module, or shared in [`AppInput::scales`] when a
        /// legend shows it.
        scale: String,
    },
    /// A continuous field with the workbook's ramp.
    #[serde(rename_all = "camelCase")]
    Ramp {
        /// The scale, as for [`ColorSpec::Categorical`]; its [`ScaleModule::ramp`] is set.
        scale: String,
    },
}

/// Formatting of an axis that differs from the defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AxisSpec {
    /// The axis's field.
    pub field: String,
    /// The title when it differs from the field's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// No title.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untitled: bool,
    /// Hidden axis.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Fixed start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<AxisBound>,
    /// Fixed end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<AxisBound>,
    /// The automatic range does not include zero.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_zero: bool,
    /// Each pane has its own range.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub independent: bool,
    /// Reversed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reversed: bool,
    /// Logarithmic scale.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub log: bool,
    /// The major ticks the worksheet sets; Tableau's automatic ticks where absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticks: Option<AxisTicks>,
    /// The lines the worksheet formats; the library's defaults where absent.
    #[serde(default, skip_serializing_if = "AxisLines::is_default")]
    pub lines: AxisLines,
    /// The axis's thickness in pixels across its length, title included, where the worksheet
    /// stores one; what its labels and title need where absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
}

/// An axis's major ticks as the worksheet sets them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AxisTicks {
    /// No major ticks: no tick marks, tick labels or grid lines.
    None,
    /// A tick every `step` (in `unit`s on a date axis), one of them on `origin`.
    Fixed {
        /// Distance between ticks.
        step: f64,
        /// A value a tick falls on; zero (or the epoch) where absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<AxisBound>,
        /// Calendar unit of `step` on a date axis.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<TickUnit>,
    },
}

/// The calendar unit of a date axis's tick spacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TickUnit {
    /// Years.
    Year,
    /// Quarters.
    Quarter,
    /// Months.
    Month,
    /// Weeks.
    Week,
    /// Days.
    Day,
}

/// A fixed end of an axis range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum AxisBound {
    /// A number.
    Number(f64),
    /// A date-time, ISO 8601 without zone (read as UTC).
    Date(String),
}

/// Formatting or order of a discrete field's headers that differs from the defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeaderSpec {
    /// The header's field.
    pub field: String,
    /// Header labels hidden.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Member order as a list, when it is not the query's row order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<serde_json::Value>>,
    /// Members drawn after those the order does not list, where a manual order places "all
    /// others" (`%all%`) before its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_last: Option<Vec<serde_json::Value>>,
    /// Member order computed from the rows; never with `order`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<HeaderSort>,
    /// The field label, where Tableau writes one other than the field's title: column headers
    /// under a vertical axis are labelled above the plot by the field's own name ("Order Date",
    /// not "Month of Order Date").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_label: Option<String>,
    /// The worksheet hides the field labels of the header's shelf.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub field_label_hidden: bool,
    /// The height in pixels the worksheet stores for a column header's band.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// The width in pixels the worksheet stores for a row header's band.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

/// A header's member order computed from the rows (the library's `{ by, ... }` order): Tableau's
/// alphabetic order and its order by a field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", tag = "by")]
pub enum HeaderSort {
    /// By the members themselves: numbers and dates by value, text ignoring case.
    Member {
        /// Direction.
        direction: Direction,
    },
    /// By a field's value per member.
    Field {
        /// The field sorted by.
        field: String,
        /// How a member's rows combine into its value; absent: their sum, which is also the value
        /// where each member is one row.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        aggregate: Option<SortAggregate>,
        /// Direction.
        direction: Direction,
        /// Within each member of the headers before it on its shelf, rather than over the whole
        /// view.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        nested: bool,
        /// How members with equal values are ordered among themselves, by the members; absent:
        /// ascending.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ties: Option<Direction>,
    },
}

/// How a member's rows combine into the value a header is sorted by, other than their sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SortAggregate {
    /// The smallest.
    Min,
    /// The largest.
    Max,
}

/// Lines across a chart's panes between a shelf's header groups and along the table's edges
/// (the library's `Divider`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DividerSpec {
    /// Rows (horizontal lines) or columns (vertical lines).
    pub shelf: DividerShelf,
    /// How many header levels, outermost first, are divided.
    pub level: u32,
    /// The table edges that get a line.
    pub edges: DividerEdges,
    /// The line color, when not the library's default grey.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// The line pattern, when not solid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<LinePattern>,
}

/// The shelf a divider divides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DividerShelf {
    /// Horizontal lines between row headers.
    Rows,
    /// Vertical lines between column headers.
    Columns,
}

/// Which outer edges of the table a divider rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DividerEdges {
    /// Both.
    Both,
    /// The top (rows) or the left (columns).
    Start,
    /// The bottom (rows) or the right (columns).
    End,
    /// Neither.
    None,
}

/// A categorical color scale shared by a sheet and the legends that show it
/// (`src/sheets/<file>.ts`), or declared inside a sheet's module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScaleModule {
    /// The exported constant (camelCase).
    pub name: String,
    /// Path of the module relative to `src/`, without extension.
    pub file: String,
    /// The sheet whose layer defines the scale.
    pub sheet: NodeId,
    /// The query module of that sheet.
    pub query: String,
    /// The field the scale maps: discretely, or continuously when [`ScaleModule::ramp`] is set.
    pub field: String,
    /// Member order, when not the data's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<serde_json::Value>,
    /// Member-to-color assignments, keyed as the library keys members (the string, the number
    /// as a string, or the ISO timestamp with `Z`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assign: BTreeMap<String, String>,
    /// Colors of unassigned members, in member order, when not the library's default palette.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette: Vec<String>,
    /// The ramp of a continuous field; members, assignments and palette are then empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ramp: Option<Ramp>,
    /// Set when the scale colors the combination of several fields: their query fields, in the
    /// order an assignment lists their members. [`ScaleModule::field`] is then the first, and an
    /// assignment's key is the library's key of each member, joined by a newline.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub combination: Vec<String>,
    /// The legend's title, when the workbook renames it (`legend-title-text`); else the field's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// A color ramp as the workbook defines it (Tableau's rule: `docs/spikes/assembler.md`); the
/// default is the library's default sequential ramp.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Ramp {
    /// Diverging around [`Ramp::center`], else sequential.
    pub diverging: bool,
    /// Colors, low to high (already reversed when the workbook reverses the ramp); empty: the
    /// library's default ramp, where the workbook's is Tableau's own or not set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colors: Vec<String>,
    /// Fixed start of the range; else the data's minimum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Fixed end of the range; else the data's maximum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Center of a diverging ramp, as written; absent, 0 when the data reach both sides of 0 and
    /// otherwise the middle of the data's range (Tableau's default, measured on rendered views).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<f64>,
    /// Tableau's "Use Full Color Range": each side of a diverging ramp's center spans its own
    /// distance to the end of the range; else both span the farther.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full_range: bool,
    /// Number of equal steps, when stepped rather than smooth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
}

/// A query module (`src/queries/<name>.ts` and `.dax`): the result a sheet reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueryModule {
    /// Query name: file stem, fixture key and the name the executor sees (lowercase, `-`
    /// separated).
    pub name: String,
    /// The exported constant (camelCase).
    pub export: String,
    /// The worksheet the query serves.
    pub sheet: NodeId,
    /// Result fields, in result column order.
    pub fields: Vec<QueryField>,
    /// The DAX text in the workbook's saved state; absent until the data path supplies it, in
    /// which case the assembler writes a query that fails with a clear message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dax: Option<String>,
    /// The query in every state of the inputs it reads, when it reads any: the data plan's
    /// module, its result columns joined to [`QueryModule::fields`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<AppQueryModule>,
    /// For a worksheet the data path blocked: what finishing it by hand needs, as a Markdown
    /// document the assembler writes beside the query (`src/queries/<name>.remainder.md`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remainder: Option<String>,
}

/// The query that lists the members of a filter control (`src/queries/<name>.ts` and `.dax`):
/// the data plan's domain query for one worksheet's filter, as a query module of one field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppDomain {
    /// The filter whose members it lists, a key of [`AppInput::inputs`].
    pub input: String,
    /// Which values the control lists, as the workbook says; absent when it does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<crate::semantic::ControlDomain>,
    /// How the data plan formed the query.
    pub form: crate::plan::DomainForm,
    /// The query: [`QueryModule::sheet`] is the worksheet whose control it lists, its one field
    /// (`member`) the filtered column. Its rows may repeat a member; the control lists each
    /// once, in the order the query returns them (its `ORDER BY`).
    pub query: QueryModule,
}

/// An input of the app (`state/parameters.ts`): the data plan's input under the key the app
/// names it by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppParameter {
    /// Key in `state/parameters.ts` and in the modules that read it (camelCase), unique in the
    /// app; for the clock, `today` or `now`, the kit's `clock` handle the modules name.
    pub key: String,
    /// The input, as the data plan lists it.
    pub input: PlanInput,
    /// For a parameter, Tableau's format for its value (`default-format`, verbatim), which its
    /// control and text show it in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau_format: Option<String>,
    /// For a parameter that opens on a field's value: the query the app sends once at load,
    /// whose one value is the parameter's opening value
    /// ([`crate::plan::OpeningQuery`]). Absent for every other input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening: Option<AppOpening>,
}

/// The opening of a parameter that opens on a field's value, as the app reads it: until it is
/// read, no query that reads the parameter is sent. An answer of exactly one row whose value is
/// not blank and is in the parameter's domain is the opening value; any other answer, or an
/// opening refused here, leaves the parameter refused (`parameter:fieldDefault`) until a viewer
/// sets a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AppOpening {
    /// The query the app sends once at load.
    Query {
        /// The query's name, unique among the app's queries: its fixture is
        /// `fixtures/<query>.json`.
        query: String,
        /// The query text.
        dax: String,
        /// The result column whose value is the opening value, as the result names it
        /// (`[name]`).
        column: String,
    },
    /// The planned query cannot be sent: why. The parameter opens refused.
    Refused {
        /// Why, in words.
        reason: String,
    },
}

/// A filter or parameter action of the workbook as the app answers it (`state/actions.ts`):
/// what selecting marks on its source charts changes. One the app does not answer is
/// [`AppAction::Refused`]: a selection on its sources is refused by name and changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AppAction {
    /// A filter action of the data plan's action record ([`crate::plan::ActionPlan`]).
    Filter {
        /// The action.
        id: NodeId,
        /// Its name, as the workbook shows it.
        caption: String,
        /// The exported constant in `state/actions.ts` (camelCase), unique in the app.
        export: String,
        /// The source sheets the app draws, in the record's order.
        sources: Vec<AppActionSource>,
        /// The filter inputs it sets, in the record's order.
        targets: Vec<AppActionTarget>,
    },
    /// A parameter action that fires on a selection.
    Parameter {
        /// The action.
        id: NodeId,
        /// Its name, as the workbook shows it.
        caption: String,
        /// The exported constant in `state/actions.ts` (camelCase), unique in the app.
        export: String,
        /// The source sheets whose marks carry its field, sorted by sheet.
        sources: Vec<AppParameterSource>,
        /// The parameter it sets: its key in `state/parameters.ts`.
        parameter: String,
        /// How the selected marks' values combine.
        combine: ParameterCombine,
        /// What clearing the selection does to the parameter.
        clearing: AppParameterClearing,
    },
    /// An action the app does not answer on these sources: a selection of marks there is
    /// refused, naming why, and changes nothing.
    Refused {
        /// The action.
        id: NodeId,
        /// Its name, as the workbook shows it.
        caption: String,
        /// The exported constant in `state/actions.ts` (camelCase), unique in the app.
        export: String,
        /// The source sheets it refuses a selection on, sorted.
        sources: Vec<NodeId>,
        /// The construct that is not answered (`actionClearing`, `actionField`, …).
        construct: String,
        /// Why, in words.
        reason: String,
    },
    /// A highlight action on select: a selection of marks on a source highlights, on each target,
    /// the marks with the same values of the action's fields and dims the rest; nothing is filtered.
    Highlight {
        /// The action.
        id: NodeId,
        /// Its name, as the workbook shows it.
        caption: String,
        /// The exported constant in `state/actions.ts` (camelCase), unique in the app.
        export: String,
        /// The action's fields' captions, in the action's order.
        fields: Vec<String>,
        /// Drawn sources, pane by pane, as a filter action's.
        sources: Vec<AppActionSource>,
        /// Drawn targets, in the record's order.
        targets: Vec<AppHighlightTarget>,
    },
}

impl AppAction {
    /// The action's exported constant.
    #[must_use]
    pub fn export(&self) -> &str {
        match self {
            Self::Filter { export, .. }
            | Self::Parameter { export, .. }
            | Self::Refused { export, .. }
            | Self::Highlight { export, .. } => export,
        }
    }
}

/// A source sheet of a filter action, pane by pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppActionSource {
    /// The sheet.
    pub sheet: NodeId,
    /// What each pane Tableau draws marks on carries of the action's fields
    /// ([`crate::plan::SourceGrain`]); empty when the action reads no field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<AppActionPane>,
}

/// What one pane of a filter action's source carries of its fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppActionPane {
    /// The pane, numbered as [`crate::plan::SourceGrain::pane`] (with several panes, 0 is the
    /// marks card for all panes, which draws nothing).
    pub pane: usize,
    /// The action's fields in its order, each as a key of the sheet's query fields; empty when
    /// one is absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// The captions of the action's fields the pane does not carry: a selection of its marks
    /// is refused (`selectionFieldAbsent`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absent: Vec<String>,
    /// The pane has no dimension ([`crate::plan::SourceGrain::no_dimension`]): a selection of
    /// only its marks changes nothing on screen, as in Tableau, and the refusal is a diagnostic.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_dimension: bool,
}

/// A filter input a filter action sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppActionTarget {
    /// The filter's key in `state/filters.ts`.
    pub filter: String,
    /// The plan's target worksheet, whether or not a sheet module draws it.
    pub target: NodeId,
    /// The target-side semantic field IDs this filter writes; empty for an unserved target.
    pub fields: Vec<NodeId>,
    /// What clearing the selection does to it.
    pub clearing: crate::semantic::ActionClearing,
    /// The plan does not apply the selection to the target: any selection sets the filter to
    /// `empty`, which its sheet's query module shows as unserved by name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unserved: bool,
    /// The source sheets whose selection sets the filter ([`crate::plan::ActionWrite::sources`]):
    /// a selection on another source sets it to its clearing state. Empty for every source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<NodeId>,
}

/// A target of a highlight action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppHighlightTarget {
    /// The sheet.
    pub sheet: NodeId,
    /// Each of the action's fields, in order, as the key of the target's query field; all
    /// `None` when the target carries none of them (the app leaves it undimmed). Never a mix.
    pub fields: Vec<Option<String>>,
}

/// A source sheet of a parameter action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppParameterSource {
    /// The sheet.
    pub sheet: NodeId,
    /// The action's source field, as a key of the sheet's query fields.
    pub field: String,
    /// The other parameter actions this one is kept for on the sheet (`parameterDuplicate`):
    /// each sets the same parameter the same way from the same marks, so a selection applies
    /// them once, through this one. Sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stands_for: Vec<NodeId>,
}

/// How a parameter action combines the selected marks' values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ParameterCombine {
    /// The one value every mark has.
    Attr,
    /// The sum of the marks' numbers.
    Sum,
    /// The least.
    Min,
    /// The greatest.
    Max,
    /// How many marks have a value.
    Count,
}

/// What clearing the selection does to a parameter action's parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AppParameterClearing {
    /// It keeps its value.
    Keep,
    /// It takes this value.
    Assign {
        /// The value, of the parameter's type.
        value: crate::plan::Literal,
    },
}

/// A chart whose selection the app's actions read: its `onSelect` in `state/actions.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppSelection {
    /// The sheet.
    pub sheet: NodeId,
    /// The exported selection registration (camelCase), unique in the app.
    pub export: String,
    /// The pane each layer of the chart draws, by the chart's layer, numbered as
    /// [`AppActionPane::pane`].
    pub layer_panes: Vec<usize>,
    /// The actions it applies, by export, in the order of [`AppInput::actions`].
    pub actions: Vec<String>,
    /// Whether the selection ends with the click: an action of the workbook filters the clicked
    /// mark away, so the app runs the click's actions and then clears them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once: bool,
}

/// A query module that reads inputs: the data plan's module
/// ([`crate::plan::QueryModule`]) as the app holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppQueryModule {
    /// Whether every state is served.
    pub status: ModuleStatus,
    /// The inputs it reads, by input id, sorted.
    pub inputs: Vec<ModuleInput>,
    /// The variants, in the plan's order: for a state, the first whose `when` holds applies.
    pub variants: Vec<AppVariant>,
}

/// A variant of an [`AppQueryModule`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "status"
)]
pub enum AppVariant {
    /// The planner's query in these states.
    Served {
        /// Any of these cases; empty for every state.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<VariantCase>,
        /// The query.
        template: QueryTemplate,
        /// The result column of each field, by field key, where it is not the field's
        /// [`QueryField::column`]: a variant can name a column instance's column otherwise.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        columns: BTreeMap<String, String>,
    },
    /// States that have no rows and run no query.
    Empty {
        /// Any of these cases; empty for every state.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<VariantCase>,
    },
    /// States the planner cannot plan the worksheet in. One per case of the plan's unserved
    /// variant, in its order (which selects the same states), so that each names its check.
    Unserved {
        /// The case; none for every state no earlier variant serves.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        when: Option<VariantCase>,
        /// The check that names these states (`module:<case>`), as a run reports them.
        check: String,
        /// The constructs that block the planner there, sorted.
        constructs: Vec<String>,
    },
}

/// A fused query module (`src/queries/<name>.ts`): one query that answers several sheets of a
/// dashboard together, the data plan's [`crate::plan::FusedQuery`] as the app holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppFusedQuery {
    /// File stem and the name the data layer sees (`fused-1`, …), unique among the app's queries.
    pub name: String,
    /// The exported constant (camelCase).
    pub export: String,
    /// The dashboard whose sheets it answers.
    pub dashboard: NodeId,
    /// Its members' query modules ([`QueryModule::name`]), in the plan's order: each sends its
    /// own query in a state the group does not fuse.
    pub members: Vec<String>,
    /// The inputs any member reads, by input id, sorted; empty when none reads one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<ModuleInput>,
    /// The variants, in the plan's order: for a state, the first whose `when` holds applies. One
    /// fused variant for every state when no member reads an input.
    pub variants: Vec<AppFusedVariant>,
}

/// A variant of an [`AppFusedQuery`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "status"
)]
pub enum AppFusedVariant {
    /// One query for the members listed (a member its own module leaves unserved in these
    /// states is not listed and shows its unserved state).
    Fused {
        /// Any of these cases; empty for every state.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<VariantCase>,
        /// The query.
        template: QueryTemplate,
        /// The members it answers, in the plan's order.
        members: Vec<AppFusedMember>,
    },
    /// States in which each member sends its own query.
    Unfused {
        /// Any of these cases; empty for every state no earlier variant serves.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<VariantCase>,
    },
}

/// A member of a fused variant: where its rows and columns are in the fused result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppFusedMember {
    /// Its query module ([`QueryModule::name`]).
    pub query: String,
    /// Its rows are those whose `[@grain]` column holds this; absent: every row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<usize>,
    /// Each result column of its own query, in its order, and the fused column that holds it.
    pub columns: Vec<FusedColumn>,
}

/// A request module (`src/queries/<name>.ts`): what one dashboard sends together, the data
/// plan's [`crate::plan::RequestPlan`] as the app holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppRequest {
    /// File stem and the name the data layer sees (`request-1`, …).
    pub name: String,
    /// The exported constant (camelCase).
    pub export: String,
    /// The dashboard.
    pub dashboard: NodeId,
    /// What issues its statements, in the plan's order (those that can raise an error last).
    pub issuers: Vec<AppRequestIssuer>,
}

/// What contributes statements to an [`AppRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum AppRequestIssuer {
    /// A sheet's own query module ([`QueryModule::name`]).
    Query {
        /// The query module.
        query: String,
    },
    /// A fused query module ([`AppFusedQuery::name`]).
    Fused {
        /// The fused module.
        fused: String,
    },
}

/// One field of a query: one column instance of the worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueryField {
    /// Field key in the app (camelCase), unique in the query.
    pub key: String,
    /// The column instance it stands for.
    pub instance: NodeId,
    /// Tableau's id of that instance in captures and visual specifications (`[ds].[name]`).
    pub tableau_id: String,
    /// Result column name.
    pub column: String,
    /// Value type.
    #[serde(rename = "type")]
    pub value_type: QueryFieldType,
    /// Role.
    pub role: QueryFieldRole,
    /// Title in headers, axes, legends and tooltips.
    pub title: String,
    /// Tableau's number or date format for the field, kept for the format translation; the app
    /// uses the library's default format until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau_format: Option<String>,
    /// Optional precision for the field's numeric `tableau_format`; unset uses the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tableau_format_precision: Option<TableauFormatPrecision>,
    /// The default format of the field's column on its data source, as written: the format
    /// Tableau's summary data writes the field's cells with (gate G2 reads it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column_format: Option<String>,
    /// The truncation a custom date bin of the field's column stands for, as the prefix of a
    /// column instance truncated so (`twk` for `Week-Trunc`): Tableau writes the field's dates
    /// as it writes that truncation's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_bin: Option<String>,
    /// Its numbers are real (Tableau's float), not integers: Tableau's automatic format writes
    /// them with decimals even where they are whole (`334.0`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub real: bool,
    /// Its dates carry a time of day (Tableau's `datetime`): Tableau's automatic format writes
    /// an untruncated one with its time (`3/14/2024 9:05:00 AM`, midnight too).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub date_time: bool,
    /// The labels Tableau shows for members of the field's column instead of the member (the
    /// column's aliases), where they differ from it: the app writes them wherever it writes the
    /// field's values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<MemberAlias>,
    /// `tableau_format` is not the workbook's but the one Tableau chooses for the view when the
    /// worksheet sets none (a percent quick table calculation's `p0.00%`): text takes it, an axis
    /// keeps its automatic tick labels.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic_format: bool,
}

/// Precision override for a numeric pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TableauFormatPrecision {
    /// Keep exact whole digits and use default rounding for fractions.
    Whole,
    /// Format the received decimal without rounding to 15 significant digits first.
    Fixed,
    /// Round a double to 15 significant digits, then format that decimal exactly.
    Double,
}

/// A member's alias: what Tableau shows for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemberAlias {
    /// The member, by the key the library matches members by (its text; a number or boolean as
    /// JavaScript prints it; a date's ISO timestamp; the empty string for null).
    pub member: String,
    /// What Tableau shows for it.
    pub label: String,
}

/// Value type of a query field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum QueryFieldType {
    /// Text (and booleans, as `True`/`False`, as Tableau writes them).
    String,
    /// A number.
    Number,
    /// A date or date-time.
    Date,
}

/// Role of a query field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum QueryFieldRole {
    /// A dimension.
    Dimension,
    /// A measure.
    Measure,
}

/// A packaged image (`src/assets/<file>`), imported by the dashboards that show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppAsset {
    /// File name in the app.
    pub file: String,
    /// The identifier its URL is imported as (camelCase).
    pub name: String,
    /// The entry in the workbook package.
    pub source: String,
    /// Content, base64.
    pub base64: String,
}

/// The rows a query returned in Tableau, in the result shape the executor returns.
///
/// Whether Tableau's rows are known follows the one rule G1 applies
/// (`rfm_validate::gates::g1::oracle_summary`, in the capture's first scenario). When they are
/// not, `missing` says why and `rows` is empty: the app still renders the query's structure, but
/// the empty rows say nothing about what Tableau shows, so no gate compares data with them. A
/// fixture without `missing` and without rows is a worksheet Tableau showed with no data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Fixture {
    /// The query.
    pub query: String,
    /// The captured scenario whose rows these are (an oracle scenario id), for a query that
    /// reads inputs answered in another state than the saved one; absent for the dashboard as it
    /// opens (the capture's first scenario).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    /// The query text these rows answer: the planner's query in the fixture's state. Present for
    /// a query that reads inputs, which is answered only for exactly this text; absent for one
    /// that reads none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dax: Option<String>,
    /// Result column names, as in the query module.
    pub columns: Vec<String>,
    /// Rows: strings, numbers, booleans, `null`, and dates as ISO 8601 without zone.
    pub rows: Vec<Vec<serde_json::Value>>,
    /// Why Tableau's rows are not known; absent when they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<NotEvaluable>,
    /// Result columns the captured rows do not carry: their values are null in `rows` and say
    /// nothing about what Tableau shows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_columns: Vec<String>,
    /// Cells that Tableau's summary data leaves null on one marks layer of a field the layers
    /// share and that no hover on that layer shows: layer padding no gate can judge, by gate G1's
    /// layer-null rule (`rfm_validate::gates::g1::layer_null`). Where a hover shows the listing
    /// layer's value, `rows` hold that value instead and nothing is listed here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unjudged: Option<UnjudgedCells>,
}

/// The cells of a [`Fixture`] that say nothing about what Tableau shows, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnjudgedCells {
    /// Gate G1's cause (`layerNullUnconfirmed`), in its words.
    pub cause: String,
    /// By result column, the rows (by index in the fixture's `rows`, ascending).
    pub cells: BTreeMap<String, Vec<usize>>,
}

impl Fixture {
    /// Whether Tableau's values of a result column are known.
    #[must_use]
    pub fn knows(&self, column: &str) -> bool {
        self.missing.is_none() && !self.missing_columns.iter().any(|c| c == column)
    }

    /// The rows whose cells of a result column no gate judges (see [`Fixture::unjudged`]).
    #[must_use]
    pub fn unjudged_rows(&self, column: &str) -> &[usize] {
        self.unjudged
            .as_ref()
            .and_then(|u| u.cells.get(column))
            .map_or(&[], Vec::as_slice)
    }
}
