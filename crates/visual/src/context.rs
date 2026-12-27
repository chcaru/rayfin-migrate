//! The per-worksheet planning context: field resolution, feature support and diagnostics.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::semantic::{
    ColumnInstance, Field, FieldKind, InstanceDerivation, ResolvedField, SemanticModel, ViewRole,
    WorksheetSemantics,
};
use rfm_ir::visual::{Feature, FeatureSupport, FieldUse};
use rfm_ir::workbook::{DataType, FieldRef, FieldType, Workbook, Worksheet};
use rfm_ir::{Diagnostic, DiagnosticCode, NodeId, SupportLevel};

use crate::codes;

/// Everything the planner of one worksheet reads, and what it reports.
pub(crate) struct Cx<'a> {
    pub workbook: &'a Workbook,
    pub model: &'a SemanticModel,
    pub ws: &'a Worksheet,
    pub sem: &'a WorksheetSemantics,
    resolved: BTreeMap<&'a FieldRef, &'a ResolvedField>,
    features: BTreeMap<Feature, (SupportLevel, BTreeSet<DiagnosticCode>)>,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'a> Cx<'a> {
    pub fn new(
        workbook: &'a Workbook,
        model: &'a SemanticModel,
        ws: &'a Worksheet,
        sem: &'a WorksheetSemantics,
    ) -> Self {
        let mut resolved: BTreeMap<&FieldRef, &ResolvedField> = BTreeMap::new();
        for usage in &sem.usages {
            let field = &usage.field;
            let complete = field.instance.is_some() && field.field.is_some();
            match resolved.get(&field.reference) {
                Some(existing) if existing.instance.is_some() && existing.field.is_some() => {}
                Some(_) if !complete => {}
                _ => {
                    resolved.insert(&field.reference, field);
                }
            }
        }
        Self {
            workbook,
            model,
            ws,
            sem,
            resolved,
            features: BTreeMap::from([(Feature::Table, (SupportLevel::Exact, BTreeSet::new()))]),
            diagnostics: Vec::new(),
        }
    }

    /// The field a reference names in this worksheet, if it resolves completely.
    pub fn lookup(&self, reference: &FieldRef) -> Option<FieldUse> {
        let resolved = self.resolved.get(reference)?;
        let instance = self.model.instance(resolved.instance.as_ref()?)?;
        let field = self.model.field(resolved.field.as_ref()?)?;
        Some(FieldUse {
            instance: instance.id.clone(),
            field: field.id.clone(),
            continuous: is_continuous(instance, field),
            role: instance.role,
        })
    }

    /// Like [`Cx::lookup`], reporting a reference that does not resolve against `feature`.
    pub fn require(
        &mut self,
        reference: &FieldRef,
        feature: Feature,
        node: &NodeId,
    ) -> Option<FieldUse> {
        let found = self.lookup(reference);
        if found.is_none() {
            self.report(
                feature,
                SupportLevel::Approximate,
                Diagnostic::warning(
                    codes::UNRESOLVED_FIELD,
                    format!(
                        "field {} does not resolve and is left out of the plan",
                        reference.to_xml()
                    ),
                )
                .with_node(node.clone()),
            );
        }
        found
    }

    pub fn instance(&self, field: &FieldUse) -> Option<&'a ColumnInstance> {
        self.model.instance(&field.instance)
    }

    pub fn field(&self, field: &FieldUse) -> Option<&'a Field> {
        self.model.field(&field.field)
    }

    pub fn kind(&self, field: &FieldUse) -> Option<FieldKind> {
        self.field(field).map(|f| f.kind)
    }

    /// Whether the field is a date: truncated or a date part, or of a date type.
    pub fn is_date(&self, field: &FieldUse) -> bool {
        let derived = self.instance(field).is_some_and(|instance| {
            matches!(
                instance.derivation,
                InstanceDerivation::DatePart { .. } | InstanceDerivation::DateTrunc { .. }
            )
        });
        derived
            || self
                .field(field)
                .is_some_and(|f| matches!(f.datatype, Some(DataType::Date | DataType::DateTime)))
    }

    /// Whether the field is a continuous date dimension (a date axis).
    pub fn is_date_axis(&self, field: &FieldUse) -> bool {
        let truncated = self
            .instance(field)
            .is_some_and(|i| matches!(i.derivation, InstanceDerivation::DateTrunc { .. }));
        let dated = self
            .field(field)
            .is_some_and(|f| matches!(f.datatype, Some(DataType::Date | DataType::DateTime)));
        field.role == ViewRole::Dimension && field.continuous && (truncated || dated)
    }

    /// The name shown for a field: its caption, else its name without brackets.
    pub fn display_name(&self, field: &FieldUse) -> String {
        self.field(field).map_or_else(String::new, |f| {
            f.caption
                .clone()
                .unwrap_or_else(|| rfm_ir::workbook::reference::unbracket(&f.name))
        })
    }

    /// The default format of the field's column on its data source, as written; for a parameter,
    /// its display format.
    pub fn column_format(&self, field: &FieldUse) -> Option<String> {
        column_format(self.workbook, self.field(field)?)
    }

    /// Records that the worksheet uses a feature (at [`SupportLevel::Exact`] unless lowered).
    pub fn use_feature(&mut self, feature: Feature) {
        self.features
            .entry(feature)
            .or_insert((SupportLevel::Exact, BTreeSet::new()));
    }

    /// Reports a diagnostic that lowers a feature to `level`.
    pub fn report(&mut self, feature: Feature, level: SupportLevel, diagnostic: Diagnostic) {
        let entry = self
            .features
            .entry(feature)
            .or_insert((SupportLevel::Exact, BTreeSet::new()));
        entry.0 = entry.0.max(level);
        entry.1.insert(diagnostic.code.clone());
        self.diagnostics.push(diagnostic.with_support(level));
    }

    /// The support of every feature used, sorted by feature, and the worksheet's level.
    pub fn support(&self) -> (SupportLevel, Vec<FeatureSupport>) {
        let features: Vec<FeatureSupport> = self
            .features
            .iter()
            .map(|(feature, (support, codes))| FeatureSupport {
                feature: *feature,
                support: *support,
                codes: codes.iter().cloned().collect(),
            })
            .collect();
        let core = [
            Feature::Table,
            Feature::Marks,
            Feature::Channels,
            Feature::Maps,
        ];
        let level = if features
            .iter()
            .any(|f| core.contains(&f.feature) && f.support == SupportLevel::Unsupported)
        {
            SupportLevel::Unsupported
        } else if features.iter().any(|f| f.support != SupportLevel::Exact) {
            SupportLevel::Approximate
        } else {
            SupportLevel::Exact
        };
        (level, features)
    }
}

pub(crate) fn column_format(workbook: &Workbook, base: &Field) -> Option<String> {
    if base.datasource == rfm_ir::workbook::reference::PARAMETERS_DATASOURCE {
        return workbook
            .parameters
            .iter()
            .find(|p| p.name == base.name)
            .and_then(|p| p.default_format.clone());
    }
    let datasource = workbook
        .datasources
        .iter()
        .find(|ds| ds.name == base.datasource)?;
    datasource
        .columns
        .iter()
        .find(|column| column.name == base.name)
        .and_then(|column| column.default_format.clone())
}

/// Whether a column instance is continuous: as the instance says, else by its field's kind and
/// type (Measure Values and generated coordinates are continuous, Measure Names discrete; a
/// parameter goes by its own type, as Tableau does).
pub(crate) fn is_continuous(instance: &ColumnInstance, field: &Field) -> bool {
    if let Some(continuous) = instance.continuous {
        return continuous;
    }
    match field.kind {
        FieldKind::MeasureValues | FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude => {
            true
        }
        FieldKind::MeasureNames => false,
        _ => field.field_type == Some(FieldType::Quantitative),
    }
}

/// The reference Tableau's report uses for a field: `[datasource].[instance]`.
pub(crate) fn report_key(model: &SemanticModel, field: &FieldUse) -> String {
    model.instance(&field.instance).map_or_else(
        || field.instance.as_str().to_owned(),
        |instance| FieldRef::new(Some(&instance.datasource), &instance.name).to_xml(),
    )
}
