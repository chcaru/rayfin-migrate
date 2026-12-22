//! Typed inventory of the local report. The inventory is as sensitive as the source files.

use rfm_ir::{DiagnosticCode, Diagnostics, NodeId, SourceLocation, coverage::Counts};
use serde::{Serialize, Serializer, ser::SerializeMap};

use crate::error::REASONS;
use crate::{Boxed, Limit, List, Project, Text, budget::At};

mod model;
pub use model::{
    ModelCatalog, ModelColumn, ModelColumnRef, ModelContext, ModelContextKind, ModelDatabase,
    ModelDefinition, ModelHierarchy, ModelLevel, ModelMeasure, ModelPartition, ModelRelationship,
    ModelTable, ModelTableRef,
};

/// Report inspection and model field binding output.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    /// Selected source and content key.
    pub source: Project,
    /// Report-level filters, registrations and themes.
    pub report: Report,
    /// Read status of the report definition.
    pub report_status: Disposition,
    /// The catalog of the selected local model, when its definition is inspected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelCatalog>,
    /// Pages, in their declared and fallback order.
    pub pages: List<Page>,
    /// Opening page, when there is an unambiguous choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening_page: Option<Text>,
    /// Bookmark files, ordered by the metadata and then by identity.
    pub bookmarks: List<Bookmark>,
    /// Order and groups in the optional bookmark index.
    pub bookmark_order: List<BookmarkOrder>,
    /// Report-local measure definitions, not model measures.
    pub extensions: List<Measure>,
    /// Files with an explicit ignore or refusal disposition.
    pub excluded_parts: List<ExcludedPart>,
    /// Coverage of all discovered parts and parsed JSON.
    pub coverage: Coverage,
    /// Counts of objects read and refused.
    pub counts: InventoryCounts,
    /// Findings in canonical order.
    pub diagnostics: Diagnostics,
    /// Counts including findings whose details were suppressed.
    pub diagnostic_counts: DiagnosticCounts,
    /// Configured limits that refused a part, with locations when available.
    pub limit_refusals: List<LimitRefusal>,
}

/// Coverage of discovered parts and parsed source constructs.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    /// Discovered input parts and missing required parts.
    pub parts: Counts,
    /// Parsed JSON values (root, named members and array items).
    pub json: Counts,
    /// Parsed TMDL declarations, properties and references.
    #[serde(skip_serializing_if = "empty_counts")]
    pub tmdl: Counts,
    /// Parts that could not be scanned for their elements.
    pub unscanned: u64,
    /// No unscanned parts were encountered.
    pub complete: bool,
    /// Counts under each named ignore rule.
    pub ignored_by_rule: IgnoreCounts,
    /// Findings counted but omitted from the detailed list.
    pub suppressed_diagnostics: u64,
}

fn empty_counts(counts: &Counts) -> bool {
    counts.total == 0
}

/// Named and documented reasons to set input aside.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Ignore {
    /// Provenance and editor metadata do not affect the supported report.
    AuthoringMetadata,
    /// This reader targets only the desktop layout.
    MobileLayout,
    /// Not the selected saved definition.
    EditorState,
    /// Not referenced by supported content; not executed or decoded.
    UnusedPayload,
    /// Pane presentation is not a saved query constraint.
    EditorOrPanePresentation,
    /// The original semantic model keeps its sources and policies.
    ModelRemainsInPlace,
}

/// Number of covered items under each ignore rule.
#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoreCounts {
    /// Provenance and editor metadata.
    pub authoring_metadata: u64,
    /// Mobile layouts.
    pub mobile_layout: u64,
    /// Editor state and alternate definitions.
    pub editor_state: u64,
    /// Unused or executable payloads.
    pub unused_payload: u64,
    /// Editor and filter pane presentation.
    pub editor_or_pane_presentation: u64,
    /// Source, policy and authoring bodies kept by the original semantic model.
    #[serde(skip_serializing_if = "zero")]
    pub model_remains_in_place: u64,
}

impl IgnoreCounts {
    pub(crate) fn add(&mut self, rule: Ignore, count: u64) {
        *match rule {
            Ignore::AuthoringMetadata => &mut self.authoring_metadata,
            Ignore::MobileLayout => &mut self.mobile_layout,
            Ignore::EditorState => &mut self.editor_state,
            Ignore::UnusedPayload => &mut self.unused_payload,
            Ignore::EditorOrPanePresentation => &mut self.editor_or_pane_presentation,
            Ignore::ModelRemainsInPlace => &mut self.model_remains_in_place,
        } += count;
    }
}

/// One excluded part and why it did not enter the inventory.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExcludedPart {
    /// Project-relative location.
    pub position: SourceLocation,
    /// Ignore rule, if this part was intentionally skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_by: Option<Ignore>,
    /// Refusal, if this part was not ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_by: Option<DiagnosticCode>,
}

/// Number of represented objects, plus objects not interpreted.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryCounts {
    /// Pages read.
    pub pages: u64,
    /// Visuals read, excluding visual groups.
    pub visuals: u64,
    /// Groups read.
    pub groups: u64,
    /// Visual container files read under the unpublished-revision exception, including refusals.
    #[serde(skip_serializing_if = "zero")]
    pub unpublished_revision_files: u64,
    /// Bookmarks read.
    pub bookmarks: u64,
    /// Report-local measures read.
    pub measures: u64,
    /// Model tables read.
    #[serde(skip_serializing_if = "zero")]
    pub model_tables: u64,
    /// Model columns read.
    #[serde(skip_serializing_if = "zero")]
    pub model_columns: u64,
    /// Model measures read.
    #[serde(skip_serializing_if = "zero")]
    pub model_measures: u64,
    /// Model hierarchies read.
    #[serde(skip_serializing_if = "zero")]
    pub model_hierarchies: u64,
    /// Model hierarchy levels read.
    #[serde(skip_serializing_if = "zero")]
    pub model_levels: u64,
    /// Model relationships read.
    #[serde(skip_serializing_if = "zero")]
    pub model_relationships: u64,
    /// Partition headers read.
    #[serde(skip_serializing_if = "zero")]
    pub model_partitions: u64,
    /// Model context headers read.
    #[serde(skip_serializing_if = "zero")]
    pub model_context: u64,
    /// Objects not read.
    pub not_read: u64,
    /// External model bindings.
    pub external: u64,
    /// Decoded values outside the supported vocabulary, not diagnostic occurrences.
    pub undecided: u64,
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "Serde's predicate takes a reference"
)]
fn zero(value: &u64) -> bool {
    *value == 0
}

/// Diagnostic frequencies by stable code.
#[derive(Debug, Default)]
pub struct DiagnosticCounts(pub(crate) [u64; REASONS.len()]);

impl Serialize for DiagnosticCounts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        for (reason, count) in REASONS.into_iter().zip(self.0) {
            if count != 0 {
                map.serialize_entry(&reason.code(), &count)?;
            }
        }
        map.end()
    }
}

/// A structured limit refusal.
#[derive(Debug, Serialize)]
pub struct LimitRefusal {
    /// Limit name and value.
    pub limit: Limit,
    /// Project-relative document position, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<SourceLocation>,
}

/// Read disposition, shared by page, visual and bookmark entries.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Disposition {
    /// Whether the entry was interpreted.
    pub read: bool,
    /// First refusal that prevented interpretation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_by: Option<DiagnosticCode>,
    /// Position, retained even when the entry was refused.
    pub position: SourceLocation,
}

impl Disposition {
    pub(crate) fn refuse(&mut self, code: DiagnosticCode) {
        self.refused_by.get_or_insert(code);
        self.read = false;
    }
}

/// Report-level data.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Saved filters at report scope.
    pub filters: List<Filter>,
    #[serde(skip)]
    pub(crate) filter_blocker: Option<DiagnosticCode>,
    /// Base and override themes.
    pub themes: List<Theme>,
    /// Resource item registrations.
    pub resources: List<Resource>,
    /// Types registered as custom visuals.
    pub custom_visuals: List<Text>,
    /// Explicit default drill-filter behavior, with absence preserved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_drill_filter_other_visuals: Option<bool>,
    /// Whether display units default to none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_display_units_to_none: Option<bool>,
    /// Whether selecting a data point filters other visuals rather than highlighting them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_filter_action_is_data_filter: Option<bool>,
    /// Whether summarized field labels show the default aggregate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_default_aggregate_display_name: Option<bool>,
    /// Explicit report locale, in preference to the host's locale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<Text>,
    /// Whether the report disables saving viewers' slicer and filter changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_persistent_user_state_disabled: Option<bool>,
    /// Explicit report-wide field parameter settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_parameter_report_settings: Option<FieldParameterReportSettings>,
    /// Explicit slow data source interaction settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slow_data_source_settings: Option<SlowDataSourceSettings>,
    /// Literal formatting recognized by this reader.
    pub formatting: List<Formatting>,
}

/// Saved state policy for visuals using field parameters.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldParameterReportSettings {
    /// Whether to skip preserving the hierarchy level and expanded state on parameter changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_hierarchy_level_persistence: Option<bool>,
}

/// Saved query reduction controls for slow data sources.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlowDataSourceSettings {
    /// Whether to disable cross highlighting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_cross_highlighting_disabled: Option<bool>,
    /// Whether slicers have an apply button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_slicer_selections_button_enabled: Option<bool>,
    /// Whether filters have an apply button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_filter_selections_button_enabled: Option<bool>,
    /// Whether changes to field wells have an apply button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_field_well_button_enabled: Option<bool>,
    /// Whether to show an apply-all button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_apply_all_button_enabled: Option<bool>,
}

/// A page and its scoped containers and interactions.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    /// Read status.
    #[serde(flatten)]
    pub status: Disposition,
    /// Scoped stable node identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<NodeId>,
    /// Internal identity, not the folder name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    /// Display label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<Text>,
    /// Desktop dimensions if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    /// Desktop dimensions if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// Explicit display option.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_option: Option<Text>,
    /// Explicit page visibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<Text>,
    /// Explicit tooltip or drillthrough kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Text>,
    /// Whether the page appears in the explicit order.
    pub listed: bool,
    /// Saved filters at page scope.
    pub filters: List<Filter>,
    #[serde(skip)]
    pub(crate) filter_blocker: Option<DiagnosticCode>,
    /// Explicit page binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<PageBinding>,
    /// Explicit interactions; an absent edge is not `NoFilter`.
    pub interactions: List<Interaction>,
    /// Literal formatting recognized by this reader.
    pub formatting: List<Formatting>,
    /// Containers in paint order, parents before their children.
    pub visuals: List<Visual>,
}

/// A page binding and its explicit field parameters.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageBinding {
    /// Declared binding identity.
    pub name: Text,
    /// Binding kind.
    pub kind: Text,
    /// Local or cross-report scope, if declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_scope: Option<Text>,
    /// Explicit filter-context policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepts_filter_context: Option<Text>,
    /// Named parameters in source order.
    pub parameters: List<BindingParameter>,
}

/// A parameter of a tooltip or drillthrough binding.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BindingParameter {
    /// Parameter identity.
    pub name: Text,
    /// Field descriptor, if declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<Field>,
    /// Saved filter name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_filter: Option<Text>,
    /// Explicit aggregation behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_aggregation: Option<bool>,
}

/// Source and target containers and the saved interaction kind.
#[derive(Debug, Serialize)]
pub struct Interaction {
    /// Source visual identity.
    pub source: Text,
    /// Target visual identity.
    pub target: Text,
    /// Explicit interaction.
    pub kind: Text,
    /// Whether both endpoints resolve.
    pub resolved: bool,
}

/// Desktop container or visual group.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Visual {
    /// Read status.
    #[serde(flatten)]
    pub status: Disposition,
    /// Identity scoped by page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<NodeId>,
    /// Internal identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    /// Parent group name, not inferred from overlap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Text>,
    /// Position, retained for a refused body when valid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rectangle: Option<Rectangle>,
    /// Explicit local visibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip)]
    pub(crate) is_group: bool,
    #[serde(skip)]
    pub(crate) facts: crate::facts::VisualFacts,
    /// Group display label when the container is a group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_label: Option<Text>,
    /// Group layout mode when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_mode: Option<Text>,
    /// Source visual type when the container is a leaf.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_type: Option<Text>,
    /// Ordered query field wells, not a ready query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<Query>,
    /// Saved filters at visual scope.
    pub filters: List<Filter>,
    #[serde(skip)]
    pub(crate) filter_blocker: Option<DiagnosticCode>,
    /// Saved selection on a slicer, independent of the visual filter list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<SlicerSelection>,
    #[serde(skip)]
    pub(crate) slicer_objects_read: bool,
    #[serde(skip)]
    pub(crate) advanced_slicer: Option<AdvancedSlicer>,
    /// Literal non-query content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    /// Optional selector sync state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<SyncGroup>,
    /// Saved action, never executed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
    /// Explicit drill filter behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill_filter_other_visuals: Option<bool>,
    /// Literal formatting recognized by this reader.
    pub formatting: List<Formatting>,
}

/// Container position with an independent keyboard order.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rectangle {
    /// Horizontal coordinate.
    pub x: f64,
    /// Vertical coordinate.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
    /// Explicit paint rank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<f64>,
    /// Explicit keyboard rank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_order: Option<f64>,
    /// Explicit rotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
}

/// Ordered field wells and explicit sort.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Query {
    /// Role names in ordinal order; order within a role is authored.
    pub roles: List<Role>,
    /// Explicit sort fields and directions in order.
    pub sort: List<Sort>,
    /// Whether the saved sort is marked default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_sort: Option<bool>,
    /// Whether drilling is explicitly disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill_disabled: Option<bool>,
    /// Whether its model references and applicable saved filters are bound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<QueryBinding>,
}

/// Readiness to use the declared fields and constraints, not to execute a query.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryBinding {
    /// Every required field and applicable filter is bound.
    pub ready: bool,
    /// The first unavailable prerequisite, or the code for a missing reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused_by: Option<DiagnosticCode>,
}

/// One query role.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Role {
    /// Role name, such as a matrix row, column or value role.
    pub name: Text,
    /// Authored ordering of the projections.
    pub projections: List<Projection>,
    /// Explicit show-all choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_all: Option<bool>,
}

/// A field projected into a visual.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Projection {
    /// Model field descriptor.
    pub field: Field,
    /// Projection alias, not a model identity.
    pub query_ref: Text,
    /// Saved native alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_query_ref: Option<Text>,
    /// Optional display label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<Text>,
    /// Optional format override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Text>,
    /// Saved active flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    /// Saved hidden flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
}

/// A simple field reference and its resolved identity, when available.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    /// Column, measure or hierarchy.
    pub kind: FieldKind,
    /// Entity name, not an alias.
    pub entity: Text,
    /// Column, measure or hierarchy name.
    pub name: Text,
    /// Hierarchy level if selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<Text>,
    /// Explicit semantic query aggregate function identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregate: Option<u64>,
    /// Declaration selected by table, symbol kind, and authored name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<BoundField>,
    #[serde(skip)]
    pub(crate) at: At,
    #[serde(skip)]
    pub(crate) predicate_path: Option<Text>,
}

impl PartialEq for Field {
    fn eq(&self, other: &Self) -> bool {
        (
            &self.kind,
            &self.entity,
            &self.name,
            &self.level,
            self.aggregate,
        ) == (
            &other.kind,
            &other.entity,
            &other.name,
            &other.level,
            other.aggregate,
        )
    }
}

impl Eq for Field {}

/// Canonical identity of a resolved field.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundField {
    /// The catalog that declares the field.
    pub scope: FieldScope,
    /// Declared table or extension entity spelling.
    pub entity: Text,
    /// Declared column, measure, or hierarchy spelling.
    pub name: Text,
    /// Declared hierarchy level spelling, if selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<Text>,
}

/// The namespace of a resolved field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldScope {
    /// A local semantic model declaration.
    Model,
    /// A report-extension measure, not a semantic model measure.
    Report,
}

/// Category of model field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldKind {
    /// Model column.
    Column,
    /// Named measure.
    Measure,
    /// Named hierarchy.
    Hierarchy,
}

/// One explicit sort key.
#[derive(Debug, Serialize)]
pub struct Sort {
    /// Model field.
    pub field: Field,
    /// Ascending or descending.
    pub direction: Text,
}

/// One saved filter slot. Absence of a condition is not an empty selection.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    /// Source identity.
    pub name: Text,
    /// Declared filter category.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Text>,
    /// Slot field, independent of the predicate's operands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<Field>,
    /// Saved filter condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicate: Option<Predicate>,
    /// Refusal, if the saved condition cannot be represented.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_by: Option<DiagnosticCode>,
}

/// A slicer's saved condition and any refusal to decode it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlicerSelection {
    /// Decoded condition, retained even if an operand does not bind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub predicate: Option<Predicate>,
    /// The decoding refusal that blocks the selection's scope, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused_by: Option<DiagnosticCode>,
    #[serde(skip)]
    pub(crate) binding_blocker: Option<DiagnosticCode>,
}

#[derive(Debug)]
pub(crate) struct AdvancedSlicer {
    pub(crate) has_selection: Option<bool>,
    pub(crate) sync: Option<SyncGroup>,
}

/// A saved semantic condition, not an executable expression.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Predicate {
    /// Membership in an ordered list of literal values.
    In {
        /// The field being filtered.
        field: Field,
        /// Single-literal tuples in their authored order.
        values: List<Scalar>,
    },
    /// Logical negation.
    Not {
        /// The condition being negated.
        expression: Boxed<Predicate>,
    },
    /// Logical conjunction.
    And {
        /// The first condition.
        left: Boxed<Predicate>,
        /// The second condition.
        right: Boxed<Predicate>,
    },
    /// Logical disjunction.
    Or {
        /// The first condition.
        left: Boxed<Predicate>,
        /// The second condition.
        right: Boxed<Predicate>,
    },
    /// Comparison of a field to a literal.
    Comparison {
        /// The field being compared.
        field: Field,
        /// The comparison operator.
        operator: ComparisonKind,
        /// The right-hand literal.
        value: Scalar,
    },
    /// Comparison with two bounds.
    Between {
        /// The field being bounded.
        field: Field,
        /// The lower bound as written.
        lower: Scalar,
        /// The upper bound as written.
        upper: Scalar,
    },
    /// Text containment.
    Contains {
        /// The field being tested.
        field: Field,
        /// The text sought in the field.
        text: Text,
    },
    /// Text prefix test.
    StartsWith {
        /// The field being tested.
        field: Field,
        /// The prefix sought at the start of the field.
        text: Text,
    },
    /// Membership in the ranked results of a single-column subquery.
    #[serde(rename_all = "camelCase")]
    TopN {
        /// The outer column being filtered.
        field: Field,
        /// The matching column selected in the subquery.
        selected: Field,
        /// The measure or aggregated column used for ranking.
        order_by: Boxed<Field>,
        /// The ranking direction.
        direction: TopDirection,
        /// The positive row limit.
        count: u64,
    },
}

/// A semantic-query comparison operator.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ComparisonKind {
    /// Equal.
    Equal,
    /// Strictly greater than.
    GreaterThan,
    /// Greater than or equal.
    GreaterThanOrEqual,
    /// Strictly less than.
    LessThan,
    /// Less than or equal.
    LessThanOrEqual,
}

/// A semantic-query ranking direction.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TopDirection {
    /// Ascending.
    Ascending,
    /// Descending.
    Descending,
}

/// Inert literal values decoded from a semantic expression.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum Scalar {
    /// Null.
    Null,
    /// Boolean.
    Boolean(bool),
    /// Text.
    Text(Text),
    /// An integer.
    Integer(i64),
    /// Decimal spelling, preserved without binary rounding.
    Decimal(Text),
    /// Date and time spelling, with no time-zone conversion.
    DateTime(Text),
}

/// A recognized literal formatting property.
#[derive(Debug, Serialize)]
pub struct Formatting {
    /// Static formatting object name.
    pub object: &'static str,
    /// Static property within it.
    pub property: &'static str,
    /// Literal value.
    pub value: Scalar,
}

/// Literal non-query content or categorical selector metadata.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum Content {
    /// Text box paragraphs and the runs within them, both in order.
    Text(List<List<Text>>),
    /// Shape name.
    Shape(Text),
    /// A decoded value outside the supported vocabulary.
    Undecided(UndecidedValue),
    /// Local asset reference.
    Image(AssetRef),
    /// Explicit slicer mode.
    Slicer(Text),
}

/// Location of a value whose interpretation is undecided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum UndecidedValue {
    /// An unlisted shape name. Its source spelling is not retained.
    #[serde(rename = "shape.tileShape")]
    TileShape,
}

/// A resource reference by package and item identity.
#[derive(Debug, Serialize)]
pub struct AssetRef {
    /// Package registration name.
    pub package: Text,
    /// Item registration name.
    pub item: Text,
}

/// Explicit slicer synchronization membership.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncGroup {
    /// Sync group identity.
    pub name: Text,
    /// Explicit field synchronization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_changes: Option<bool>,
    /// Explicit filter synchronization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_changes: Option<bool>,
}

/// Encoded action, with no side effects.
#[derive(Debug, Serialize)]
pub struct Action {
    /// Action kind or navigator identity.
    pub kind: ActionKind,
    /// Saved enabled flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Page, bookmark or URL target. URLs remain inert.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Text>,
}

/// Report navigation action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionKind {
    /// Navigate to a page.
    Page,
    /// Apply a bookmark.
    Bookmark,
    /// Back.
    Back,
    /// Clear selectors.
    ClearSlicers,
    /// Open a URL.
    Url,
    /// Page navigation visual.
    PageNavigator,
    /// Bookmark navigation visual.
    BookmarkNavigator,
    /// Navigate through a drillthrough binding.
    Drillthrough,
    /// Show a report-page tooltip.
    Tooltip,
}

/// Named report theme, possibly with a local palette.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    /// Status of the theme reference, separate from the status of the report or theme file.
    #[serde(flatten)]
    pub status: Disposition,
    /// Base or override.
    pub custom: bool,
    /// Registered or shared theme name.
    pub name: Text,
    /// Resource package category.
    pub kind: Text,
    /// Imported visual, page and report versions, in that order.
    pub versions: [Text; 3],
    /// Theme file's own display name, when a local theme was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<Text>,
    /// Palette in order for a decoded local theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub palette: Option<List<Text>>,
}

/// Resource registration and metadata for a referenced local raster.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    /// Read status of the item declaration.
    #[serde(flatten)]
    pub status: Disposition,
    /// Package identity.
    pub package: Text,
    /// Package category.
    pub package_type: Text,
    /// Item identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    /// Item kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Text>,
    /// Registered path within the package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Text>,
    /// Explicit package-level disabled flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    /// Digest, length and media type of a supported, referenced raster.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Raster>,
}

/// Metadata of a PNG or JPEG file. Neither its bytes nor pixels are retained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Raster {
    /// SHA-256 of the file, serialized in lowercase hexadecimal.
    #[serde(serialize_with = "crate::project::serialize_sha256")]
    pub sha256: [u8; 32],
    /// Size of the file in bytes.
    pub bytes: u64,
    /// Media type identified by the file signature.
    pub media_type: RasterMediaType,
}

/// Media types of admitted raster files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RasterMediaType {
    /// PNG.
    #[serde(rename = "image/png")]
    Png,
    /// JPEG.
    #[serde(rename = "image/jpeg")]
    Jpeg,
}

/// A report-local measure, with inert DAX and static presentation.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Measure {
    /// Report scope.
    pub extension: Text,
    /// Declaring entity.
    pub entity: Text,
    /// Measure name.
    pub name: Text,
    /// Declared type.
    pub data_type: Text,
    /// DAX preserved without evaluation.
    pub expression: Text,
    /// Declared static format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Text>,
    /// Explicit visibility flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
}

/// A saved page bookmark or a refused bookmark part.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    /// Read status.
    #[serde(flatten)]
    pub status: Disposition,
    /// Bookmark identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    /// Display label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<Text>,
    /// Active page in its saved state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Text>,
    /// Exploration state version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_version: Option<Text>,
    /// Pages with explicitly empty saved visual state.
    pub sections: List<Text>,
    /// Saved options.
    pub options: BookmarkOptions,
}

/// Explicit bookmark options.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkOptions {
    /// Do not restore the active page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppress_active_section: Option<bool>,
    /// Do not restore data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppress_data: Option<bool>,
    /// Do not restore display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppress_display: Option<bool>,
    /// Apply to specified visuals only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_only_to_targets: Option<bool>,
    /// Target visual names at the saved page.
    pub targets: List<Text>,
}

/// One authored entry or bookmark group in the optional index.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkOrder {
    /// Bookmark or group identity.
    pub name: Text,
    /// Group label, when the entry is a group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<Text>,
    /// Ordered bookmarks in a group.
    pub children: List<BookmarkOrder>,
}
