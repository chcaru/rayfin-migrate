//! The data application's assembly input: what the assembler needs to write a generated app over
//! a database's forms. A contract of its own beside [`crate::app::AppInput`], with its own version
//! and schema snapshot.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::app::{AppAsset, AppIdentity};
use crate::{DiagnosticCode, Diagnostics, NodeId, SourceLocation};

/// Version of the data app input's shape. Bump on any change a consumer could observe.
pub const DATA_APP_INPUT_VERSION: u32 = 2;

/// The assembly input of one database's forms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataAppInput {
    /// [`DATA_APP_INPUT_VERSION`].
    pub version: u32,
    /// `database:<package file stem>`.
    pub database: NodeId,
    /// The app's shared identity.
    pub app: AppIdentity,
    /// The oracle machine's settings.
    pub regional: RegionalSettings,
    /// Entities, sorted by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<Entity>,
    /// Forms, sorted by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forms: Vec<FormModule>,
    /// Lists, sorted by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lists: Vec<ListModule>,
    /// Navigation, sorted by slot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub navigation: Vec<NavItem>,
    /// Slots, sorted by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<Slot>,
    /// Residue, sorted by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub residue: Vec<ResidueItem>,
    /// Assets, sorted by file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<AppAsset>,
    /// ACC diagnostics.
    pub diagnostics: Diagnostics,
}

/// Windows' settings (`HKCU\Control Panel\International`), as recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegionalSettings {
    /// `LocaleName`.
    pub locale_name: String,
    /// `sDecimal`.
    pub decimal: String,
    /// `sThousand`.
    pub grouping_symbol: String,
    /// `sGrouping` as written.
    pub grouping: String,
    /// `iDigits`.
    pub digits: u8,
    /// `iLZero` is 1.
    pub leading_zero: bool,
    /// `iNegNumber`, 0–4.
    pub negative_number: u8,
    /// `sNegativeSign`.
    pub negative_sign: String,
    /// `sCurrency`.
    pub currency_symbol: String,
    /// `iCurrency`, 0–3.
    pub currency_positive: u8,
    /// `iNegCurr`, 0–15.
    pub currency_negative: u8,
    /// `iCurrDigits`.
    pub currency_digits: u8,
    /// `sMonDecimalSep`.
    pub currency_decimal: String,
    /// `sMonThousandSep`.
    pub currency_grouping_symbol: String,
    /// `sMonGrouping`.
    pub currency_grouping: String,
    /// `sDate`.
    pub date_separator: String,
    /// `sShortDate`.
    pub short_date: String,
    /// `sLongDate`.
    pub long_date: String,
    /// `sTime`.
    pub time_separator: String,
    /// `sTimeFormat`.
    pub long_time: String,
    /// `sShortTime`.
    pub short_time: String,
    /// `s1159`.
    pub am: String,
    /// `s2359`.
    pub pm: String,
    /// Twelve month names, January first.
    pub months: Vec<String>,
    /// Twelve short month names, January first.
    pub months_short: Vec<String>,
    /// Seven day names, Sunday first.
    pub days: Vec<String>,
    /// Seven short day names, Sunday first.
    pub days_short: Vec<String>,
}

/// A connector entity a form reads or writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Entity {
    /// The connector's name.
    pub id: String,
    /// `table:<name>`, or `query:<name>` for a view.
    pub source: NodeId,
    /// Exact inventory text for an inline SQL row source; not emitted into the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_text: Option<String>,
    /// Name of the field carrying a saved query's written order instead of its sort terms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_order: Option<String>,
    /// Entity kind.
    pub kind: EntityKind,
    /// Fields in key order, empty for a view.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key: Vec<String>,
    /// Row version column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_version: Option<String>,
    /// Fields in column order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<EntityField>,
}

/// A view is read only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EntityKind {
    /// Table.
    Table,
    /// View.
    View,
}

/// Entity field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EntityField {
    /// Field name.
    pub name: String,
    /// Access type.
    pub access_type: AccessType,
    /// Filled by the server.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub server_filled: bool,
    /// Required.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// A literal default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Literal>,
    /// Read as an `ExactNumber`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
    /// A column the view adds for an aggregate over an expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computed: Option<FormExpr>,
}

/// A field's type, as `access.md`'s table of types names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AccessType {
    /// Yes/No.
    YesNo,
    /// Byte.
    Byte,
    /// Integer.
    Integer,
    /// Long Integer.
    LongInteger,
    /// AutoNumber.
    AutoNumber,
    /// Replication ID.
    ReplicationId,
    /// Large Number.
    LargeNumber,
    /// Single.
    Single,
    /// Double.
    Double,
    /// Currency.
    Currency,
    /// Decimal.
    Decimal {
        /// Precision.
        precision: u8,
        /// Scale.
        scale: u8,
    },
    /// Date/Time.
    DateTime,
    /// Date/Time Extended.
    DateTimeExtended,
    /// Short Text.
    ShortText {
        /// Size.
        size: u16,
    },
    /// Long Text.
    LongText {
        /// Rich text.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        rich: bool,
    },
    /// Hyperlink.
    Hyperlink,
    /// OLE Object.
    OleObject,
    /// Attachment.
    Attachment,
    /// Multi-valued.
    MultiValued,
    /// Calculated.
    Calculated {
        /// Result type.
        result: Box<AccessType>,
    },
}

/// A literal as Access holds it; never a float.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Literal {
    /// Null.
    Null,
    /// Boolean.
    Boolean {
        /// Boolean value.
        value: bool,
    },
    /// Text.
    Text {
        /// Text value.
        value: String,
    },
    /// A number in `ExactNumber`'s canonical form.
    Number {
        /// Canonical decimal.
        decimal: String,
        /// Fraction length.
        scale: u32,
    },
    /// Date/Time.
    DateTime {
        /// `YYYY-MM-DDTHH:MM:SS[.fff]`, no zone.
        value: String,
    },
}

/// One form: a page of the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormModule {
    /// Form id.
    pub id: String,
    /// `form:<name>`.
    pub source: NodeId,
    /// Component.
    pub component: String,
    /// File.
    pub file: String,
    /// DOM id.
    pub dom_id: String,
    /// Form caption.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// None: unbound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_source: Option<RecordSource>,
    /// Form view.
    pub view: FormView,
    /// Window kind.
    pub window: WindowKind,
    /// Form permissions.
    pub permissions: Permissions,
    /// Record selectors.
    pub record_selectors: bool,
    /// Navigation buttons.
    pub navigation_buttons: bool,
    /// Width in twips.
    pub width: i64,
    /// Sections in header, detail, footer order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<Section>,
    /// Controls in the text's order, which stacks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<Control>,
}

/// Form view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FormView {
    /// Single form.
    Single,
    /// Continuous forms.
    Continuous,
    /// Datasheet.
    Datasheet,
    /// Split form.
    Split {
        /// Split orientation.
        orientation: SplitOrientation,
        /// Split size.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<i64>,
        /// The datasheet is editable.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        editable: bool,
        /// Show a splitter.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        splitter: bool,
    },
}

/// Split orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SplitOrientation {
    /// Datasheet on top.
    DatasheetOnTop,
    /// Datasheet on bottom.
    DatasheetOnBottom,
    /// Datasheet on left.
    DatasheetOnLeft,
    /// Datasheet on right.
    DatasheetOnRight,
}

/// Window kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WindowKind {
    /// Page.
    Page,
    /// Pop-up.
    PopUp,
    /// Modal.
    Modal,
    /// Dialog.
    Dialog,
}

/// Form permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    /// Allow edits.
    pub edits: bool,
    /// Allow additions.
    pub additions: bool,
    /// Allow deletions.
    pub deletions: bool,
    /// Data entry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub data_entry: bool,
}

/// Record source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordSource {
    /// An entity.
    pub read: String,
    /// The `ORDER BY`, or an `OrderBy` applied on load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<OrderTerm>,
    /// The query's form references, as a page filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<PageFilter>,
    /// None: read only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<WriteTarget>,
}

/// Order term.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderTerm {
    /// Field.
    pub field: String,
    /// Descending.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub descending: bool,
}

/// A page filter. Every term holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PageFilter {
    /// Filter terms.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<FilterTerm>,
}

/// Filter term.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FilterTerm {
    /// Field.
    pub field: String,
    /// The value the field equals.
    pub equals: ValueRef,
}

/// Write target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WriteTarget {
    /// Entity.
    pub entity: String,
    /// Fields written, in column order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
}

/// Form section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    /// Section kind.
    pub kind: SectionKind,
    /// Height.
    pub height: i64,
    /// Visible.
    pub visible: bool,
    /// Can grow.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_grow: bool,
    /// Background colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<Color>,
    /// Alternate background colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternate_back: Option<Color>,
}

/// The form's sections; page sections only print and are not carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SectionKind {
    /// Header.
    Header,
    /// Detail.
    Detail,
    /// Footer.
    Footer,
}

/// Colour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Color {
    /// RGB colour.
    Rgb {
        /// `#rrggbb`, lower case.
        hex: String,
    },
    /// System colour.
    System {
        /// The stored value less `0x80000000`.
        index: u32,
    },
    /// Theme colour, with no stored colour (ACC0607).
    Theme {
        /// Theme index.
        index: u8,
        /// Tint as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<String>,
        /// Shade as written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shade: Option<String>,
    },
}

/// Form control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    /// The position in the form's text.
    pub index: u32,
    /// Control name.
    pub name: String,
    /// DOM id.
    pub dom_id: String,
    /// `control:<form>/<control>`.
    pub source: NodeId,
    /// Section kind.
    pub section: SectionKind,
    /// Rectangle in twips.
    pub rect: TwipsRect,
    /// A label's control, an option's group, or a page's tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    /// Anchor.
    pub anchor: Anchor,
    /// Visible.
    pub visible: bool,
    /// Enabled.
    pub enabled: bool,
    /// Locked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// None: not a tab stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<TabStop>,
    /// Control style.
    pub style: ControlStyle,
    /// Tip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip: Option<String>,
    /// Control kind.
    pub kind: ControlKind,
}

/// Rectangle in twips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TwipsRect {
    /// Left.
    pub left: i64,
    /// Top.
    pub top: i64,
    /// Width.
    pub width: i64,
    /// Height.
    pub height: i64,
}

/// Control anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    /// Horizontal anchor.
    pub horizontal: HorizontalAnchor,
    /// Vertical anchor.
    pub vertical: VerticalAnchor,
}

/// Horizontal anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HorizontalAnchor {
    /// Left.
    Left,
    /// Right.
    Right,
    /// Both.
    Both,
}

/// Vertical anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum VerticalAnchor {
    /// Top.
    Top,
    /// Bottom.
    Bottom,
    /// Both.
    Both,
}

/// Tab stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TabStop {
    /// `TabIndex`.
    pub index: u32,
}

/// Control style.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ControlStyle {
    /// Font, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<Font>,
    /// Foreground colour, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fore: Option<Color>,
    /// Background colour, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<Color>,
    /// `BackStyle` Transparent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub transparent: bool,
    /// None: no border.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<BorderStyle>,
    /// Margins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margins: Option<TwipsMargins>,
    /// Text alignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<TextAlign>,
    /// Special effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<SpecialEffect>,
}

/// Font.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Font {
    /// Font name.
    pub name: String,
    /// Size in points.
    pub size: u16,
    /// Weight, 100–900.
    pub weight: u16,
    /// Italic.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// Underline.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
}

/// Border style. The page converts Access's codes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BorderStyle {
    /// Access's style code.
    pub style: u8,
    /// Access's width code.
    pub width: u8,
    /// Border colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
}

/// Margins in twips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TwipsMargins {
    /// Top.
    pub top: i64,
    /// Right.
    pub right: i64,
    /// Bottom.
    pub bottom: i64,
    /// Left.
    pub left: i64,
}

/// Text alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TextAlign {
    /// General.
    General,
    /// Left.
    Left,
    /// Center.
    Center,
    /// Right.
    Right,
    /// Distribute.
    Distribute,
}

/// Special effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SpecialEffect {
    /// Flat.
    Flat,
    /// Raised.
    Raised,
    /// Sunken.
    Sunken,
    /// Etched.
    Etched,
    /// Shadowed.
    Shadowed,
    /// Chiseled.
    Chiseled,
}

/// Control kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ControlKind {
    /// Label.
    Label {
        /// Caption.
        caption: String,
    },
    /// Text box.
    TextBox {
        /// Binding.
        binding: Binding,
        /// Display.
        display: Display,
        /// Datasheet column.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        column: Option<DatasheetColumn>,
    },
    /// Combo box.
    ComboBox {
        /// Binding.
        binding: Binding,
        /// A [`ListModule`]'s id.
        list: String,
        /// Datasheet column.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        column: Option<DatasheetColumn>,
    },
    /// List box; unproven.
    ListBox {
        /// Binding.
        binding: Binding,
        /// A [`ListModule`]'s id.
        list: String,
    },
    /// Check box.
    CheckBox {
        /// Binding.
        binding: Binding,
    },
    /// Toggle button; unproven.
    ToggleButton {
        /// Binding.
        binding: Binding,
        /// Caption.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    /// Option group.
    OptionGroup {
        /// Binding.
        binding: Binding,
        /// Default value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<i64>,
    },
    /// Option button.
    OptionButton {
        /// Value.
        value: i64,
    },
    /// Tab.
    Tab {
        /// Pages by index.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pages: Vec<u32>,
    },
    /// Page; unproven on a bound form.
    Page {
        /// Caption.
        caption: String,
    },
    /// Subform.
    Subform {
        /// Subform source.
        source: SubformSource,
    },
    /// Command button.
    CommandButton {
        /// Caption.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
        /// An asset's file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picture: Option<String>,
        /// Default button.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        default: bool,
    },
    /// Image.
    #[serde(rename_all = "camelCase")]
    Image {
        /// An asset's file.
        picture: String,
        /// Size mode.
        size_mode: SizeMode,
        /// Picture alignment.
        alignment: PictureAlignment,
    },
    /// Rectangle.
    Rectangle,
    /// Line; unproven.
    Line {
        /// Slant.
        slant: Slant,
        /// `BorderWidth`'s code.
        width: u8,
    },
    /// Attachment; gated after slice E.
    Attachment {
        /// Binding.
        binding: Binding,
    },
    /// Residue.
    #[serde(rename_all = "camelCase")]
    Residue {
        /// Access kind.
        access_kind: String,
        /// A [`ResidueItem`]'s id.
        item: String,
    },
}

/// Image size mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SizeMode {
    /// Clip.
    Clip,
    /// Stretch.
    Stretch,
    /// Zoom.
    Zoom,
}

/// Picture alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PictureAlignment {
    /// Top left.
    TopLeft,
    /// Top right.
    TopRight,
    /// Center.
    Center,
    /// Bottom left.
    BottomLeft,
    /// Bottom right.
    BottomRight,
}

/// `LineSlant` No (`\`) and Yes (`/`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Slant {
    /// Down.
    Down,
    /// Up.
    Up,
}

/// Control binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Binding {
    /// Bound field.
    Field {
        /// Field name.
        name: String,
    },
    /// Unbound.
    Unbound,
    /// Expression binding.
    Expression {
        /// Expression text.
        text: String,
        /// None: outside the subset, a Value slot (ACC0602).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expr: Option<FormExpr>,
    },
}

/// A form expression in the admitted subset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FormExpr {
    /// Literal.
    Literal {
        /// Literal value.
        value: Literal,
    },
    /// Field reference.
    Field {
        /// Field name.
        name: String,
    },
    /// Control reference.
    Control {
        /// Control name.
        name: String,
    },
    /// Binary expression.
    Binary {
        /// Binary operator.
        op: BinaryOp,
        /// Left operand.
        left: Box<FormExpr>,
        /// Right operand.
        right: Box<FormExpr>,
    },
    /// Function call.
    Call {
        /// Function.
        function: FormFunction,
        /// Iif: 3 arguments; Nz: 1 or 2.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<FormExpr>,
    },
    /// Aggregate.
    Aggregate {
        /// Aggregate function.
        function: AggregateFunction,
        /// None: `Count(*)`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arg: Option<Box<FormExpr>>,
    },
}

/// Binary operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BinaryOp {
    /// Concatenate.
    Concat,
    /// Add.
    Add,
    /// Subtract.
    Subtract,
    /// Multiply.
    Multiply,
    /// Divide.
    Divide,
    /// Equal.
    Equal,
    /// Not equal.
    NotEqual,
    /// Less than.
    Less,
    /// Less than or equal.
    LessOrEqual,
    /// Greater than.
    Greater,
    /// Greater than or equal.
    GreaterOrEqual,
}

/// Form function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FormFunction {
    /// Iif.
    Iif,
    /// Nz.
    Nz,
}

/// Aggregate function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AggregateFunction {
    /// Sum.
    Sum,
    /// Count.
    Count,
}

/// Control display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Display {
    /// The control's format, else the field's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Decimal places. None: Auto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    /// Input mask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_mask: Option<String>,
    /// Rich text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rich_text: bool,
    /// Hyperlink.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hyperlink: bool,
    /// Date picker.
    pub date_picker: bool,
    /// Scroll bar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scroll_bar: bool,
}

/// Datasheet column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DatasheetColumn {
    /// `ColumnOrder`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    /// `TabIndex` for ordering a column that is not a tab stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_index: Option<u32>,
    /// `ColumnWidth`, in twips.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// `ColumnHidden`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// `DatasheetCaption`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

/// Subform source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SubformSource {
    /// Linked subform.
    Linked {
        /// A form's id.
        form: String,
        /// Master link fields in order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        master: Vec<String>,
        /// Child link fields in order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        child: Vec<String>,
    },
    /// Unlinked subform (ACC0605).
    Unlinked {
        /// A form's id.
        form: String,
        /// Why it is unlinked.
        why: Unlinked,
    },
    /// Empty subform.
    #[serde(rename_all = "camelCase")]
    Empty {
        /// Slots that set its source at run time.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        set_by: Vec<String>,
    },
}

/// Why a subform has no link fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Unlinked {
    /// Shows all records.
    ShowsAll,
    /// Filtered by its query.
    FilteredByQuery {
        /// Query filter.
        filter: PageFilter,
    },
}

/// List module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListModule {
    /// List id.
    pub id: String,
    /// List source.
    pub source: ListSource,
    /// Column count.
    pub columns: u8,
    /// Bound column, 1-based, or 0 for the row's index.
    pub bound_column: u8,
    /// Widths in twips; a zero width hides a column.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub widths: Vec<i64>,
    /// Limit to list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limit_to_list: bool,
}

/// List source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ListSource {
    /// A connector entity.
    Entity {
        /// Entity id.
        entity: String,
        /// Stated list order; empty uses the entity's default order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        order: Vec<OrderTerm>,
    },
    /// A list of values.
    Values {
        /// Values.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        values: Vec<String>,
    },
}

/// Navigation item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NavItem {
    /// Slot read from the closed list.
    pub slot: String,
    /// Steps, run in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<NavStep>,
}

/// Navigation step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NavStep {
    /// Open a form.
    #[serde(rename_all = "camelCase")]
    OpenForm {
        /// Form id.
        form: String,
        /// Record to open on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<KeyMatch>,
        /// Data mode.
        data_mode: DataMode,
        /// Window mode.
        window: WindowMode,
    },
    /// Open a report.
    OpenReport {
        /// Report id.
        report: String,
        /// Report view.
        view: ReportView,
    },
    /// Close a window.
    Close {
        /// None: the active window.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<ObjectRef>,
    },
    /// Go to a record.
    GoToRecord {
        /// Object to move in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<ObjectRef>,
        /// Record move.
        to: RecordMove,
    },
}

/// Match a record by its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KeyMatch {
    /// The target's one key field.
    pub key: String,
    /// Where the value comes from.
    pub from: ValueRef,
}

/// A reference to a value on a form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ValueRef {
    /// Field value.
    Field {
        /// Form id.
        form: String,
        /// Field name.
        field: String,
    },
    /// Control value.
    Control {
        /// Form id.
        form: String,
        /// Control name.
        control: String,
        /// Path through a subform.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        through: Option<SubformPath>,
    },
}

/// A subform path, admitted for the state at load only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubformPath {
    /// Host form.
    pub host: String,
    /// Subform control.
    pub control: String,
}

/// Data mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DataMode {
    /// The argument is absent.
    PropertySettings,
    /// Add.
    Add,
    /// Edit.
    Edit,
    /// Read only.
    ReadOnly,
}

/// Window mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WindowMode {
    /// Normal.
    Normal,
    /// Dialog.
    Dialog,
}

/// Report view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReportView {
    /// Report.
    Report,
    /// Print preview.
    PrintPreview,
}

/// Reference to an object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObjectRef {
    /// Object type.
    pub object_type: ObjectType,
    /// A form's or report's id.
    pub name: String,
}

/// Object type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ObjectType {
    /// Form.
    Form,
    /// Report.
    Report,
}

/// Move to a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RecordMove {
    /// First record.
    First,
    /// Last record.
    Last,
    /// New record.
    New,
    /// Move to a previous record.
    Previous {
        /// Offset.
        by: u32,
    },
    /// Move to a next record.
    Next {
        /// Offset.
        by: u32,
    },
    /// Go to a specific record.
    GoTo {
        /// Record.
        record: u32,
    },
}

/// A form slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    /// `<form id>.<control name | form>.<event>`.
    pub id: String,
    /// Form id.
    pub form: String,
    /// Control name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<String>,
    /// Access's event, or Value or Render.
    pub event: String,
    /// Handler.
    pub handler: Handler,
    /// Source location.
    pub location: SourceLocation,
    /// Index into `navigation`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub navigation: Option<u32>,
}

/// Slot handler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Handler {
    /// Embedded macro.
    EmbeddedMacro,
    /// Named macro.
    NamedMacro {
        /// Macro name.
        name: String,
    },
    /// Event procedure.
    EventProcedure,
    /// Expression.
    Expression,
    /// Render.
    Render,
}

/// Residue item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResidueItem {
    /// Item id.
    pub id: String,
    /// Diagnostic code.
    pub code: DiagnosticCode,
    /// Source location.
    pub location: SourceLocation,
    /// Slot id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_app_input_round_trips() {
        let regional = RegionalSettings {
            locale_name: "en-US".into(),
            decimal: ".".into(),
            grouping_symbol: ",".into(),
            grouping: "3;0".into(),
            digits: 2,
            leading_zero: true,
            negative_number: 1,
            negative_sign: "-".into(),
            currency_symbol: "$".into(),
            currency_positive: 0,
            currency_negative: 0,
            currency_digits: 2,
            currency_decimal: ".".into(),
            currency_grouping_symbol: ",".into(),
            currency_grouping: "3;0".into(),
            date_separator: "/".into(),
            short_date: "M/d/yyyy".into(),
            long_date: "dddd, MMMM d, yyyy".into(),
            time_separator: ":".into(),
            long_time: "h:mm:ss tt".into(),
            short_time: "h:mm tt".into(),
            am: "AM".into(),
            pm: "PM".into(),
            months: "January February March April May June July August September October November December"
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            months_short: "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec"
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            days: "Sunday Monday Tuesday Wednesday Thursday Friday Saturday"
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            days_short: "Sun Mon Tue Wed Thu Fri Sat"
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        };

        let expression = FormExpr::Call {
            function: FormFunction::Iif,
            args: vec![
                FormExpr::Binary {
                    op: BinaryOp::Equal,
                    left: Box::new(FormExpr::Field {
                        name: "name".into(),
                    }),
                    right: Box::new(FormExpr::Control {
                        name: "label".into(),
                    }),
                },
                FormExpr::Aggregate {
                    function: AggregateFunction::Count,
                    arg: None,
                },
                FormExpr::Literal {
                    value: Literal::Number {
                        decimal: "0.00".into(),
                        scale: 2,
                    },
                },
            ],
        };
        let kinds = [
            ControlKind::Label {
                caption: "Name".into(),
            },
            ControlKind::TextBox {
                binding: Binding::Expression {
                    text: r#"=Iif([name]=[label],Count(*),0.00)"#.into(),
                    expr: Some(expression),
                },
                display: Display {
                    format: Some("0.00".into()),
                    decimals: None,
                    input_mask: None,
                    rich_text: false,
                    hyperlink: false,
                    date_picker: false,
                    scroll_bar: false,
                },
                column: None,
            },
            ControlKind::ComboBox {
                binding: Binding::Field {
                    name: "name".into(),
                },
                list: "names".into(),
                column: None,
            },
            ControlKind::ListBox {
                binding: Binding::Unbound,
                list: "names".into(),
            },
            ControlKind::CheckBox {
                binding: Binding::Field {
                    name: "active".into(),
                },
            },
            ControlKind::ToggleButton {
                binding: Binding::Unbound,
                caption: None,
            },
            ControlKind::OptionGroup {
                binding: Binding::Unbound,
                default: Some(1),
            },
            ControlKind::OptionButton { value: 1 },
            ControlKind::Tab { pages: vec![9] },
            ControlKind::Page {
                caption: "Details".into(),
            },
            ControlKind::Subform {
                source: SubformSource::Empty {
                    set_by: vec!["sample.form.onLoad".into()],
                },
            },
            ControlKind::CommandButton {
                caption: Some("Open".into()),
                picture: None,
                default: true,
            },
            ControlKind::Image {
                picture: "badge.svg".into(),
                size_mode: SizeMode::Zoom,
                alignment: PictureAlignment::Center,
            },
            ControlKind::Rectangle,
            ControlKind::Line {
                slant: Slant::Up,
                width: 1,
            },
            ControlKind::Attachment {
                binding: Binding::Unbound,
            },
            ControlKind::Residue {
                access_kind: "Other".into(),
                item: "unknown".into(),
            },
        ];
        let controls = (0..)
            .zip(kinds)
            .map(|(index, kind)| Control {
                index,
                name: format!("Control{index}"),
                dom_id: format!("sample-control-{index}"),
                source: format!("control:sample/Control{index}").parse().unwrap(),
                section: SectionKind::Detail,
                rect: TwipsRect {
                    left: 0,
                    top: i64::from(index) * 100,
                    width: 400,
                    height: 100,
                },
                parent: None,
                anchor: Anchor {
                    horizontal: HorizontalAnchor::Left,
                    vertical: VerticalAnchor::Top,
                },
                visible: index != 0,
                enabled: index != 0,
                locked: false,
                tab: None,
                style: ControlStyle {
                    font: None,
                    fore: None,
                    back: None,
                    transparent: false,
                    border: None,
                    margins: None,
                    align: None,
                    effect: None,
                },
                tip: None,
                kind,
            })
            .collect();
        let fields = [
            ("blank", AccessType::LongInteger, Literal::Null),
            (
                "active",
                AccessType::YesNo,
                Literal::Boolean { value: false },
            ),
            (
                "name",
                AccessType::ShortText { size: 30 },
                Literal::Text {
                    value: "Example".into(),
                },
            ),
            (
                "price",
                AccessType::Currency,
                Literal::Number {
                    decimal: "1.5000".into(),
                    scale: 4,
                },
            ),
            (
                "created",
                AccessType::DateTime,
                Literal::DateTime {
                    value: "2026-01-05T13:02:03".into(),
                },
            ),
        ]
        .into_iter()
        .map(|(name, access_type, default)| EntityField {
            name: name.into(),
            exact: access_type == AccessType::Currency,
            access_type,
            server_filled: false,
            required: false,
            default: Some(default),
            computed: None,
        })
        .collect();
        let input = DataAppInput {
            version: DATA_APP_INPUT_VERSION,
            database: "database:sample".parse().unwrap(),
            app: AppIdentity {
                title: "Sample".into(),
                package: "sample".into(),
                connector: "sample".into(),
                env_prefix: "SAMPLE".into(),
            },
            regional,
            entities: vec![
                Entity {
                    id: "sample".into(),
                    source: "table:Sample".parse().unwrap(),
                    source_text: None,
                    source_order: None,
                    kind: EntityKind::Table,
                    key: vec!["id".into()],
                    row_version: None,
                    fields,
                },
                Entity {
                    id: "total".into(),
                    source: "query:Total".parse().unwrap(),
                    source_text: None,
                    source_order: None,
                    kind: EntityKind::View,
                    key: Vec::new(),
                    row_version: None,
                    fields: vec![EntityField {
                        name: "lineTotal".into(),
                        access_type: AccessType::Currency,
                        server_filled: false,
                        required: false,
                        default: None,
                        exact: true,
                        computed: Some(FormExpr::Binary {
                            op: BinaryOp::Multiply,
                            left: Box::new(FormExpr::Field {
                                name: "price".into(),
                            }),
                            right: Box::new(FormExpr::Field {
                                name: "units".into(),
                            }),
                        }),
                    }],
                },
            ],
            forms: vec![FormModule {
                id: "sample".into(),
                source: "form:Sample".parse().unwrap(),
                component: "Sample".into(),
                file: "sample".into(),
                dom_id: "sample".into(),
                caption: None,
                record_source: None,
                view: FormView::Single,
                window: WindowKind::Page,
                permissions: Permissions {
                    edits: false,
                    additions: false,
                    deletions: false,
                    data_entry: false,
                },
                record_selectors: false,
                navigation_buttons: false,
                width: 400,
                sections: vec![Section {
                    kind: SectionKind::Detail,
                    height: 100,
                    visible: false,
                    can_grow: false,
                    back: None,
                    alternate_back: None,
                }],
                controls,
            }],
            lists: vec![
                ListModule {
                    id: "ordered".into(),
                    source: ListSource::Entity {
                        entity: "sample".into(),
                        order: vec![OrderTerm {
                            field: "name".into(),
                            descending: true,
                        }],
                    },
                    columns: 1,
                    bound_column: 1,
                    widths: Vec::new(),
                    limit_to_list: false,
                },
                ListModule {
                    id: "usual".into(),
                    source: ListSource::Entity {
                        entity: "sample".into(),
                        order: Vec::new(),
                    },
                    columns: 1,
                    bound_column: 1,
                    widths: Vec::new(),
                    limit_to_list: false,
                },
            ],
            navigation: vec![NavItem {
                slot: "sample.Open.onClick".into(),
                steps: vec![
                    NavStep::OpenForm {
                        form: "details".into(),
                        at: None,
                        data_mode: DataMode::PropertySettings,
                        window: WindowMode::Normal,
                    },
                    NavStep::GoToRecord {
                        object: None,
                        to: RecordMove::Next { by: 1 },
                    },
                    NavStep::OpenReport {
                        report: "summary".into(),
                        view: ReportView::PrintPreview,
                    },
                    NavStep::Close { object: None },
                ],
            }],
            slots: Vec::new(),
            residue: Vec::new(),
            assets: Vec::new(),
            diagnostics: Diagnostics::new(),
        };

        let bytes = serde_json::to_vec(&input).unwrap();
        assert_eq!(serde_json::to_vec(&input).unwrap(), bytes);
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            json.pointer("/lists/0/source/order"),
            Some(&serde_json::json!([{"field": "name", "descending": true}]))
        );
        assert_eq!(
            json.pointer("/entities/1/fields/0/computed"),
            Some(&serde_json::json!({
                "kind": "binary",
                "op": "multiply",
                "left": {"kind": "field", "name": "price"},
                "right": {"kind": "field", "name": "units"},
            }))
        );
        assert!(json.pointer("/lists/1/source/order").is_none());
        assert!(json.pointer("/entities/0/fields/0/computed").is_none());
        for path in [
            "/entities/0/fields/1/default/value",
            "/forms/0/recordSelectors",
            "/forms/0/navigationButtons",
            "/forms/0/permissions/edits",
            "/forms/0/permissions/additions",
            "/forms/0/permissions/deletions",
            "/forms/0/sections/0/visible",
            "/forms/0/controls/0/visible",
            "/forms/0/controls/0/enabled",
            "/forms/0/controls/1/kind/display/datePicker",
        ] {
            assert_eq!(
                json.pointer(path).and_then(serde_json::Value::as_bool),
                Some(false),
                "{path}",
            );
        }
        assert_eq!(
            serde_json::from_slice::<DataAppInput>(&bytes).unwrap(),
            input
        );
    }
}
