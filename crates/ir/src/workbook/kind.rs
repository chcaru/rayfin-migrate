//! Node kinds of the source IR.
//!
//! | Kind | Node | Path segments |
//! |---|---|---|
//! | `wb` | [`Workbook`](super::Workbook) | `workbook` |
//! | `ds` | [`DataSource`](super::DataSource) | data source name |
//! | `conn` | [`Connection`](super::datasource::Connection) | data source, then `connection`, then named connection names |
//! | `obj` | [`LogicalObject`](super::datasource::LogicalObject) | data source, object id |
//! | `extract` | [`Extract`](super::datasource::Extract) | data source |
//! | `dep` | [`Dependency`](super::datasource::Dependency) | owner path, data source |
//! | `col` | [`Column`](super::datasource::Column) | owner path, column name without brackets |
//! | `ci` | [`ColumnInstance`](super::datasource::ColumnInstance) | owner path, instance name without brackets |
//! | `group` | [`Group`](super::datasource::Group) | owner path, group name without brackets |
//! | `drill` | [`DrillPath`](super::datasource::DrillPath) | data source, drill path name |
//! | `param` | [`Parameter`](super::Parameter) | parameter name without brackets |
//! | `ws` | [`Worksheet`](super::Worksheet) | worksheet name |
//! | `pane` | [`Pane`](super::worksheet::Pane) | worksheet, pane position |
//! | `enc` | [`Encoding`](super::worksheet::Encoding) | worksheet, pane position, channel, position |
//! | `filter` | [`Filter`](super::worksheet::Filter) | owner path, position |
//! | `sort` | [`Sort`](super::worksheet::Sort) | worksheet or data source, position |
//! | `refline` | [`ReferenceLine`](super::worksheet::ReferenceLine) | worksheet, pane position, position |
//! | `annot` | [`Annotation`](super::worksheet::Annotation) | worksheet, position |
//! | `db` | [`Dashboard`](super::Dashboard) | dashboard name |
//! | `story` | [`Story`](super::Story) | story name |
//! | `layout` | [`DeviceLayout`](super::dashboard::DeviceLayout) | dashboard, layout name |
//! | `zone` | [`Zone`](super::dashboard::Zone) | dashboard (and layout), zone id or position |
//! | `point` | [`StoryPoint`](super::dashboard::StoryPoint) | story, story point id |
//! | `action` | [`Action`](super::Action) | action name without brackets |
//!
//! "Position" is the 1-based position among siblings of the same kind. Identifiers are unique
//! within a workbook; when the XML repeats a name, the extractor appends `~2`, `~3` and so on to
//! the last segment and reports the duplicate.

use crate::NodeKind;

/// The workbook.
pub const WORKBOOK: NodeKind = NodeKind::new("wb");
/// A data source.
pub const DATASOURCE: NodeKind = NodeKind::new("ds");
/// A connection.
pub const CONNECTION: NodeKind = NodeKind::new("conn");
/// A logical-layer object.
pub const OBJECT: NodeKind = NodeKind::new("obj");
/// An extract.
pub const EXTRACT: NodeKind = NodeKind::new("extract");
/// A data source dependency block.
pub const DEPENDENCY: NodeKind = NodeKind::new("dep");
/// A column.
pub const COLUMN: NodeKind = NodeKind::new("col");
/// A column instance.
pub const COLUMN_INSTANCE: NodeKind = NodeKind::new("ci");
/// A group, set or combined field.
pub const GROUP: NodeKind = NodeKind::new("group");
/// A drill path (hierarchy).
pub const DRILL_PATH: NodeKind = NodeKind::new("drill");
/// A parameter.
pub const PARAMETER: NodeKind = NodeKind::new("param");
/// A worksheet.
pub const WORKSHEET: NodeKind = NodeKind::new("ws");
/// A pane.
pub const PANE: NodeKind = NodeKind::new("pane");
/// An encoding.
pub const ENCODING: NodeKind = NodeKind::new("enc");
/// A filter.
pub const FILTER: NodeKind = NodeKind::new("filter");
/// A sort.
pub const SORT: NodeKind = NodeKind::new("sort");
/// A reference line.
pub const REFERENCE_LINE: NodeKind = NodeKind::new("refline");
/// An annotation.
pub const ANNOTATION: NodeKind = NodeKind::new("annot");
/// A dashboard.
pub const DASHBOARD: NodeKind = NodeKind::new("db");
/// A story.
pub const STORY: NodeKind = NodeKind::new("story");
/// A device layout.
pub const DEVICE_LAYOUT: NodeKind = NodeKind::new("layout");
/// A dashboard zone.
pub const ZONE: NodeKind = NodeKind::new("zone");
/// A story point.
pub const STORY_POINT: NodeKind = NodeKind::new("point");
/// An action.
pub const ACTION: NodeKind = NodeKind::new("action");
/// A window (tab).
pub const WINDOW: NodeKind = NodeKind::new("window");
