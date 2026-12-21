use rfm_ir::DiagnosticCode;

use crate::budget::{Budget, Index};
use crate::error::Reason;
use crate::inventory::{Disposition, ModelCatalog, ModelColumn};
use crate::order::{Named, Names};
use crate::{Error, List, Text};

#[derive(Default)]
pub(super) struct Keys {
    tables: Index<Option<Scope>>,
    unavailable: Option<DiagnosticCode>,
}

pub(super) struct Scope {
    pub(super) index: usize,
    pub(super) columns: Names,
    pub(super) measures: Names,
    pub(super) hierarchies: Names,
    pub(super) levels: List<Levels>,
}

pub(super) struct Levels {
    pub(super) names: Names,
    pub(super) blocked: Option<DiagnosticCode>,
}

pub(super) enum Unresolved {
    Missing,
    Ambiguous,
    Refused(DiagnosticCode),
}

impl Keys {
    pub(super) fn index(b: &Budget, model: &ModelCatalog) -> Result<Self, Error> {
        let mut out = Self::default();
        for entry in b.visits(model.tables.iter().enumerate()) {
            let (index, table) = entry?;
            let Some(name) = &table.name else {
                if let Some(code) = &table.status.refused_by {
                    out.unavailable.get_or_insert_with(|| code.clone());
                }
                continue;
            };
            let key = b.folded_name(name)?;
            if out.tables.get(b, &key)?.is_some() {
                out.tables.insert(b, key, None)?;
            } else {
                let scope = Scope {
                    index,
                    columns: names(b, &table.columns)?,
                    measures: names(b, &table.measures)?,
                    hierarchies: names(b, &table.hierarchies)?,
                    levels: level_keys(b, table)?,
                };
                out.tables.insert(b, key, Some(scope))?;
            }
        }
        Ok(out)
    }

    pub(super) fn table<'a>(
        &'a self,
        b: &Budget,
        name: &Text,
    ) -> Result<Result<&'a Scope, Unresolved>, Error> {
        let folded = b.folded_name(name)?;
        Ok(match self.tables.get(b, &folded)? {
            Some(Some(table)) => Ok(table),
            Some(None) => Err(Unresolved::Ambiguous),
            None => Err(self
                .unavailable
                .clone()
                .map_or(Unresolved::Missing, Unresolved::Refused)),
        })
    }

    pub(super) fn column<'a>(
        &self,
        b: &Budget,
        model: &'a ModelCatalog,
        table: &Text,
        column: &Text,
    ) -> Result<Result<&'a ModelColumn, Unresolved>, Error> {
        let scope = match self.table(b, table)? {
            Ok(scope) => scope,
            Err(reason) => return Ok(Err(reason)),
        };
        let table = model
            .tables
            .get(scope.index)
            .ok_or(Reason::CoverageInvariant)?;
        if let Some(reason) = refused(&table.status) {
            return Ok(Err(reason));
        }
        lookup(b, &scope.columns, &table.columns, column, |column| {
            &column.status
        })
    }
}

pub(super) fn names<T: Named>(b: &Budget, values: &List<T>) -> Result<Names, Error> {
    let mut names = Names::default();
    for entry in b.visits(values.iter().enumerate()) {
        let (i, item) = entry?;
        if let Some(name) = item.name() {
            let key = b.folded_name(name)?;
            let index = names.get(b, &key)?.is_none().then_some(i);
            names.insert(b, key, index)?;
        }
    }
    Ok(names)
}

pub(super) fn lookup<'a, T>(
    b: &Budget,
    names: &Names,
    values: &'a List<T>,
    name: &Text,
    status: impl FnOnce(&T) -> &Disposition,
) -> Result<Result<&'a T, Unresolved>, Error> {
    let index = match find(b, names, name)? {
        Ok(index) => index,
        Err(reason) => return Ok(Err(reason)),
    };
    let entry = values.get(index).ok_or(Reason::CoverageInvariant)?;
    Ok(refused(status(entry)).map_or(Ok(entry), Err))
}

pub(super) fn find(
    b: &Budget,
    names: &Names,
    name: &Text,
) -> Result<Result<usize, Unresolved>, Error> {
    let key = b.folded_name(name)?;
    Ok(match names.get(b, &key)? {
        Some(Some(i)) => Ok(*i),
        Some(None) => Err(Unresolved::Ambiguous),
        None => Err(Unresolved::Missing),
    })
}

fn level_keys(b: &Budget, table: &crate::inventory::ModelTable) -> Result<List<Levels>, Error> {
    let mut entries = List::default();
    for hierarchy in b.visits(table.hierarchies.iter()) {
        let hierarchy = hierarchy?;
        let mut blocked = None;
        for level in b.visits(hierarchy.levels.iter()) {
            if let Some(code) = &level?.status.refused_by {
                blocked = Some(code.clone());
                break;
            }
        }
        b.list_push(
            &mut entries,
            Levels {
                names: names(b, &hierarchy.levels)?,
                blocked,
            },
        )?;
    }
    Ok(entries)
}

pub(super) fn refused(status: &Disposition) -> Option<Unresolved> {
    status.refused_by.clone().map(Unresolved::Refused)
}
