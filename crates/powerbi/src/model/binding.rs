use rfm_ir::{DiagnosticCode, SourceLocation};

use crate::budget::{Budget, Index};
use crate::decode::Scan;
use crate::error::Reason;
use crate::inventory::{
    BoundField, Field, FieldKind, FieldScope, Filter, Measure, ModelCatalog, Predicate,
    QueryBinding, Visual,
};
use crate::order::Names;
use crate::{Error, List, ModelBinding, predicate};

use super::keys::{self, Keys, Unresolved};

pub(crate) struct Binder<'a> {
    b: &'a Budget,
    model: Result<(&'a ModelCatalog, Keys), DiagnosticCode>,
    measures: &'a List<Measure>,
    measure_names: Index<Names>,
    extension_refusal: Option<&'a DiagnosticCode>,
}

type Resolved = Result<BoundField, Unresolved>;

enum FieldPath<'a> {
    Fixed(&'static str),
    Projection { role: &'a str, index: usize },
}

impl<'a> Binder<'a> {
    pub(crate) fn new(
        b: &'a Budget,
        binding: &ModelBinding,
        model: Option<&'a ModelCatalog>,
        measures: &'a List<Measure>,
        extension_refusal: Option<&'a DiagnosticCode>,
    ) -> Result<Self, Error> {
        let model = match (binding, model) {
            (ModelBinding::External { code }, _) => Err(code.clone()),
            (_, Some(model)) => match &model.status.refused_by {
                Some(code) => Err(code.clone()),
                None => Ok((model, Keys::index(b, model)?)),
            },
            _ => Err(Reason::Reference.code()),
        };
        let mut measure_names = Index::<Names>::default();
        if model.is_ok() {
            for entry in b.visits(measures.iter().enumerate()) {
                let (index, measure) = entry?;
                let scope = b.folded_name(&measure.entity)?;
                if measure_names.get(b, &scope)?.is_none() {
                    measure_names.insert(b, scope.clone(), Names::default())?;
                }
                let names = measure_names
                    .get_mut(b, &scope)?
                    .ok_or(Reason::CoverageInvariant)?;
                let key = b.folded_name(&measure.name)?;
                let address = names.get(b, &key)?.is_none().then_some(index);
                names.insert(b, key, address)?;
            }
        }
        Ok(Self {
            b,
            model,
            measures,
            measure_names,
            extension_refusal,
        })
    }

    fn resolve(&self, field: &Field) -> Result<Resolved, Error> {
        let (model, keys) = match &self.model {
            Ok(available) => available,
            Err(code) => return Ok(Err(Unresolved::Refused(code.clone()))),
        };
        let resolved = self.model_field(model, keys, field)?;
        if field.kind != FieldKind::Measure {
            return Ok(resolved);
        }
        if matches!(resolved, Err(Unresolved::Missing))
            && let Some(code) = self.extension_refusal
        {
            return Ok(Err(Unresolved::Refused(code.clone())));
        }
        let key = self.b.folded_name(&field.entity)?;
        let Some(names) = self.measure_names.get(self.b, &key)? else {
            return Ok(resolved);
        };
        let found = keys::find(self.b, names, &field.name)?;
        if let Some(code) = self.extension_refusal {
            return Ok(match found {
                Err(Unresolved::Missing) => resolved,
                _ => Err(Unresolved::Refused(code.clone())),
            });
        }
        Ok(match (resolved, found) {
            (Err(Unresolved::Missing), Ok(i)) => {
                let measure = self.measures.get(i).ok_or(Reason::CoverageInvariant)?;
                Ok(BoundField {
                    scope: FieldScope::Report,
                    entity: measure.entity.clone(),
                    name: measure.name.clone(),
                    level: None,
                })
            }
            (Ok(_), Ok(_)) | (_, Err(Unresolved::Ambiguous)) => Err(Unresolved::Ambiguous),
            (model, _) => model,
        })
    }

    fn model_field(
        &self,
        model: &ModelCatalog,
        keys: &Keys,
        field: &Field,
    ) -> Result<Resolved, Error> {
        let b = self.b;
        let scope = match keys.table(b, &field.entity)? {
            Ok(scope) => scope,
            Err(reason) => return Ok(Err(reason)),
        };
        let table = model
            .tables
            .get(scope.index)
            .ok_or(Reason::CoverageInvariant)?;
        if let Some(reason) = keys::refused(&table.status) {
            return Ok(Err(reason));
        }
        let entity = table.name.as_ref().ok_or(Reason::CoverageInvariant)?;
        let resolved = |name: &crate::Text, level: Option<crate::Text>| BoundField {
            scope: FieldScope::Model,
            entity: entity.clone(),
            name: name.clone(),
            level,
        };
        Ok(match field.kind {
            FieldKind::Column => {
                keys::lookup(b, &scope.columns, &table.columns, &field.name, |c| {
                    &c.status
                })?
                .map(|column| resolved(&column.name, None))
            }
            FieldKind::Measure => {
                keys::lookup(b, &scope.measures, &table.measures, &field.name, |m| {
                    &m.status
                })?
                .map(|measure| resolved(&measure.name, None))
            }
            FieldKind::Hierarchy => {
                let index = match keys::find(b, &scope.hierarchies, &field.name)? {
                    Ok(index) => index,
                    Err(reason) => return Ok(Err(reason)),
                };
                let hierarchy = table
                    .hierarchies
                    .get(index)
                    .ok_or(Reason::CoverageInvariant)?;
                if let Some(reason) = keys::refused(&hierarchy.status) {
                    return Ok(Err(reason));
                }
                let levels = scope.levels.get(index).ok_or(Reason::CoverageInvariant)?;
                if let Some(level) = &field.level {
                    keys::lookup(b, &levels.names, &hierarchy.levels, level, |level| {
                        &level.status
                    })?
                    .map(|level| resolved(&hierarchy.name, Some(level.name.clone())))
                } else if let Some(code) = &levels.blocked {
                    Err(Unresolved::Refused(code.clone()))
                } else {
                    Ok(resolved(&hierarchy.name, None))
                }
            }
        })
    }

    fn field(
        &self,
        scan: &mut Scan,
        location: &SourceLocation,
        path: FieldPath<'_>,
        field: &mut Field,
        force: bool,
    ) -> Result<Option<DiagnosticCode>, Error> {
        match self.resolve(field)? {
            Ok(target) => {
                field.binding = Some(target);
                Ok(None)
            }
            Err(Unresolved::Refused(code)) => Ok(Some(code)),
            Err(Unresolved::Missing | Unresolved::Ambiguous) => {
                let doc = location
                    .document
                    .as_ref()
                    .ok_or(Reason::CoverageInvariant)?;
                let pointer;
                let path = match (field.predicate_path.as_deref(), path) {
                    (Some(path), _) | (None, FieldPath::Fixed(path)) => path,
                    (None, FieldPath::Projection { role, index }) => {
                        pointer = self.b.projection_pointer(role, index)?;
                        pointer.as_str()
                    }
                };
                let position = self.b.location(doc, field.at, path)?;
                scan.issue(self.b, Reason::Reference, &position, force)?;
                Ok(Some(Reason::Reference.code()))
            }
        }
    }

    fn predicate(
        &self,
        scan: &mut Scan,
        pos: &SourceLocation,
        path: &'static str,
        predicate: &mut Predicate,
        slot: Option<(&Field, Option<&DiagnosticCode>)>,
        blocked: &mut Option<DiagnosticCode>,
    ) -> Result<(), Error> {
        self.b.step(1)?;
        let mut bind = |field: &mut Field| -> Result<(), Error> {
            let reason = if let Some((same, code)) = slot.filter(|(same, _)| *same == &*field) {
                field.binding = same.binding.clone();
                code.cloned()
            } else {
                self.field(scan, pos, FieldPath::Fixed(path), field, blocked.is_none())?
            };
            if blocked.is_none() {
                *blocked = reason;
            }
            Ok(())
        };
        match predicate {
            Predicate::In { field, .. }
            | Predicate::Comparison { field, .. }
            | Predicate::Between { field, .. }
            | Predicate::Contains { field, .. }
            | Predicate::StartsWith { field, .. } => bind(field),
            Predicate::TopN {
                field,
                selected,
                order_by,
                ..
            } => {
                bind(field)?;
                bind(selected)?;
                bind(order_by)
            }
            Predicate::Not { expression } => {
                self.predicate(scan, pos, path, expression, slot, blocked)
            }
            Predicate::And { left, right } | Predicate::Or { left, right } => {
                self.predicate(scan, pos, path, left, slot, blocked)?;
                self.predicate(scan, pos, path, right, slot, blocked)
            }
        }
    }

    pub(crate) fn filters(
        &self,
        scan: &mut Scan,
        pos: &SourceLocation,
        filters: &mut List<Filter>,
        mut blocked: Option<DiagnosticCode>,
    ) -> Result<Option<DiagnosticCode>, Error> {
        for filter in self.b.visits(filters.iter_mut()) {
            let filter = filter?;
            if let Some(code) = &filter.refused_by {
                blocked.get_or_insert_with(|| code.clone());
            }
            let slot = if let Some(field) = &mut filter.field {
                self.field(
                    scan,
                    pos,
                    FieldPath::Fixed("/filterConfig/filters/field"),
                    field,
                    blocked.is_none() && filter.predicate.is_some(),
                )?
            } else {
                None
            };
            if let Some(saved) = &mut filter.predicate {
                let slot = filter.field.as_ref().map(|field| (field, slot.as_ref()));
                self.predicate(scan, pos, predicate::FILTER, saved, slot, &mut blocked)?;
            }
        }
        Ok(blocked)
    }

    pub(crate) fn visual(
        &self,
        scan: &mut Scan,
        inherited: Option<&DiagnosticCode>,
        visual: &mut Visual,
    ) -> Result<(), Error> {
        let pos = &visual.status.position;
        let filters = self.filters(
            scan,
            pos,
            &mut visual.filters,
            visual.filter_blocker.clone(),
        )?;
        if let Some(selection) = &mut visual.selection
            && let Some(saved) = &mut selection.predicate
        {
            self.predicate(
                scan,
                pos,
                predicate::SELECTION,
                saved,
                None,
                &mut selection.binding_blocker,
            )?;
        }
        let Some(query) = &mut visual.query else {
            return Ok(());
        };
        let mut blocking = inherited
            .cloned()
            .or(filters)
            .or_else(|| self.model.as_ref().err().cloned());
        for role in self.b.visits(query.roles.iter_mut()) {
            let role = role?;
            for (index, projection) in self.b.visits(role.projections.iter_mut()).enumerate() {
                let found = self.field(
                    scan,
                    pos,
                    FieldPath::Projection {
                        role: role.name.as_str(),
                        index,
                    },
                    &mut projection?.field,
                    blocking.is_none(),
                )?;
                blocking = blocking.or(found);
            }
        }
        for sort in self.b.visits(query.sort.iter_mut()) {
            let found = self.field(
                scan,
                pos,
                FieldPath::Fixed("/visual/query/sortDefinition/sort/field"),
                &mut sort?.field,
                blocking.is_none(),
            )?;
            blocking = blocking.or(found);
        }
        query.binding = Some(QueryBinding {
            ready: blocking.is_none(),
            refused_by: blocking,
        });
        Ok(())
    }
}
