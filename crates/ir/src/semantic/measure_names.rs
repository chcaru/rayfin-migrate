//! Measure Names and Measure Values: which measures they stand for, and in what order.
//!
//! [`SemanticModel::measure_members`] is the one rule both the query planner (the rows of the
//! fold) and the visual plan (the headers, legends and their order) read.
//!
//! **With Measure Values in the view, or Measure Names as a header**, the members are the
//! measures the worksheet's Measure Names filter includes. Every one of the 546 worksheets with
//! Measure Values in the view among 300 public workbooks has such a filter. Tableau shows them in
//! the filter's order, unless the worksheet sorts Measure Names manually (`manual-sort`): then in
//! the sort's order, which differs from the filter's on 28 of those worksheets. Checked against
//! the header labels Tableau draws: the filter's order on two sample worksheets without a sort,
//! the sort's order on a public worksheet whose sort reverses its filter. A member the sort does
//! not list (63 worksheets) follows the listed ones in the filter's order: checked against the
//! headers Tableau draws on five public worksheets in three workbooks, one of them a filter
//! whose order the sort changes. On all 63 the unlisted members end the filter's list, so a
//! member placed at its filter position would land in the same place.
//!
//! With several Measure Names filters (4 worksheets, 1 workbook) the first one lists the
//! members: assumed. Tableau draws those worksheets empty as they open, so their headers do not
//! decide it.
//!
//! **Measure Names without Measure Values**, on the marks cards only, folds nothing: on a
//! worksheet with several measure axes (one layer per axis) Tableau names each layer's marks by
//! the layer's own axis measure. Its data lists every mark once per layer, the Measure Names
//! column holding that measure, and its legend lists the measures in the order of the layers
//! ([`SemanticModel::named_layers`]). Established on every layer of the samples' worksheets of this
//! form against Tableau's data and legends. A manual sort reorders them as above: checked on a
//! public worksheet whose sort reverses its layers, against its legend and its data.
//!
//! The forms that stay unestablished say why ([`UnlistedMembers`]).

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::NodeId;
use crate::workbook::DataSource;
use crate::workbook::reference::{FieldRef, unescape_member};
use crate::workbook::worksheet::{Sort, SortKind};

use super::{
    DomainMember, DomainSource, FieldKind, FilterKind, MeasureNamesDomain, MemberMode, Place,
    ResolvedField, SemanticModel, ViewRole, WorksheetSemantics,
};

/// The measures Measure Names and Measure Values stand for in a worksheet, in the order Tableau
/// shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasureMembers {
    /// What lists them.
    pub source: MembersSource,
    /// Column instances, in display order.
    pub members: Vec<NodeId>,
}

/// The drawing order of all members of a listed Measure Names domain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DrawingOrder {
    /// Member ids in drawing order, independent of the control's listing order.
    pub members: Vec<String>,
    /// Whether a manual sort of Measure Names applied.
    pub sorted: bool,
    /// Whether the order of the members not listed by that sort is established.
    pub tail: TailOrder,
    /// Whether the saved members keep their current visual order.
    pub saved_agrees: bool,
}

/// The evidence for the order after the members that the manual sort lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TailOrder {
    /// No manual sort, or fewer than two members not listed by it.
    Unchecked,
    /// Column declarations and metadata records agree on the order.
    Agrees,
    /// Column declarations and metadata records do not agree on the order.
    Differs,
    /// A count is among two or more members not listed by the sort.
    HasCount,
}

/// What lists the measures of Measure Names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MembersSource {
    /// The worksheet's Measure Names filter, which includes them.
    Filter {
        /// The filter.
        filter: NodeId,
    },
    /// The axis measures of the layers ([`SemanticModel::named_layers`]).
    Layers,
}

/// Why the measures of Measure Names are not established.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnlistedMembers {
    /// No filter on Measure Names includes a list of measures.
    NoFilter,
    /// Measure Names without Measure Values, and its layers are not named.
    Layers(UnnamedLayers),
}

/// The name of Measure Names, as a reference writes it.
const MEASURE_NAMES: &str = "[:Measure Names]";

/// A layer of a worksheet that shows Measure Names without Measure Values, and the measure that
/// names its marks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedLayer {
    /// The semantic pane (`Place::Axis { pane }`), from 1.
    pub pane: usize,
    /// The layer's axis measure: a column instance.
    pub measure: NodeId,
}

/// Why the layers of a worksheet that shows Measure Names without Measure Values are not named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnnamedLayers {
    /// A layer has no axis measure, or several.
    AxisMeasures {
        /// The layer's pane.
        pane: usize,
    },
    /// Two layers draw the same axis measure.
    SharedMeasure {
        /// The measure.
        measure: NodeId,
    },
    /// The worksheet has fewer than two layers.
    OneLayer,
}

impl SemanticModel {
    /// The Measure Names instance of a worksheet that shows it on its marks cards only, once,
    /// with no Measure Values in the view; `None` otherwise (Measure Names and Values fold, or
    /// Measure Names is a header).
    #[must_use]
    pub fn names_without_values(&self, ws: &WorksheetSemantics) -> Option<NodeId> {
        let kind = |id: &NodeId| {
            self.instance(id)
                .and_then(|i| i.field.as_ref())
                .and_then(|f| self.field(f))
                .map(|f| f.kind)
        };
        let mut names: BTreeSet<&NodeId> = BTreeSet::new();
        for u in &ws.usages {
            let Some(id) = &u.field.instance else {
                continue;
            };
            let on_view = matches!(
                u.place,
                Place::Rows | Place::Columns | Place::Encoding { .. }
            );
            match kind(id) {
                Some(FieldKind::MeasureValues) if on_view => return None,
                Some(FieldKind::MeasureNames)
                    if matches!(u.place, Place::Rows | Place::Columns) =>
                {
                    return None;
                }
                Some(FieldKind::MeasureNames) if on_view => {
                    names.insert(id);
                }
                _ => {}
            }
        }
        let mut names = names.into_iter();
        match (names.next(), names.next()) {
            (Some(id), None) => Some(id.clone()),
            _ => None,
        }
    }

    /// The axis measures of a worksheet's pane `pane`: measure instances on `Place::Axis`, Measure
    /// Values aside.
    #[must_use]
    pub fn axis_measures(&self, ws: &WorksheetSemantics, pane: usize) -> BTreeSet<NodeId> {
        ws.usages
            .iter()
            .filter(|u| matches!(u.place, Place::Axis { pane: k } if k == pane))
            .filter_map(|u| u.field.instance.clone())
            .filter(|id| {
                self.instance(id).is_some_and(|i| {
                    i.role == ViewRole::Measure
                        && i.field
                            .as_ref()
                            .and_then(|f| self.field(f))
                            .is_none_or(|f| f.kind != FieldKind::MeasureValues)
                })
            })
            .collect()
    }

    /// For a worksheet that shows Measure Names without Measure Values
    /// ([`Self::names_without_values`]), each layer in pane order with the measure that names
    /// its marks: its one axis measure. The members of Measure Names are those measures, in that
    /// order.
    ///
    /// # Errors
    /// [`UnnamedLayers`] when a layer has no axis measure or several, two layers share one, or
    /// there are fewer than two layers: what names the marks there is not established.
    pub fn named_layers(&self, ws: &WorksheetSemantics) -> Result<Vec<NamedLayer>, UnnamedLayers> {
        let mut named: Vec<NamedLayer> = Vec::new();
        for pane in ws.grain.panes.iter().map(|p| p.pane).filter(|p| *p != 0) {
            let mut axis = self.axis_measures(ws, pane).into_iter();
            let (Some(measure), None) = (axis.next(), axis.next()) else {
                return Err(UnnamedLayers::AxisMeasures { pane });
            };
            if named.iter().any(|l| l.measure == measure) {
                return Err(UnnamedLayers::SharedMeasure { measure });
            }
            named.push(NamedLayer { pane, measure });
        }
        if named.len() < 2 {
            return Err(UnnamedLayers::OneLayer);
        }
        Ok(named)
    }

    /// The measures Measure Names and Measure Values stand for in `ws`, in display order (the
    /// module's rule). `sorts` are the worksheet's sorts in the workbook IR, which the semantic
    /// model does not carry.
    ///
    /// # Errors
    /// [`UnlistedMembers`] when no filter lists the measures, or the layers are not named.
    pub fn measure_members(
        &self,
        ws: &WorksheetSemantics,
        sorts: &[Sort],
    ) -> Result<MeasureMembers, UnlistedMembers> {
        let (source, members) = if self.names_without_values(ws).is_some() {
            let layers = self.named_layers(ws).map_err(UnlistedMembers::Layers)?;
            let members = layers.into_iter().map(|layer| layer.measure).collect();
            (MembersSource::Layers, members)
        } else {
            let (filter, members) = self
                .measure_names_filter(ws)
                .ok_or(UnlistedMembers::NoFilter)?;
            (MembersSource::Filter { filter }, members)
        };
        Ok(MeasureMembers {
            source,
            members: self.manual_order(members, sorts),
        })
    }

    /// The drawing order of `domain`, with the saved members checked against the order the
    /// visual plan uses. Without a manual sort the domain order applies; after a manual sort
    /// the remaining members follow the data source's column declarations.
    #[must_use]
    pub fn measure_drawing_order(
        &self,
        ws: &WorksheetSemantics,
        domain: &MeasureNamesDomain,
        datasource: &DataSource,
        sorts: &[Sort],
    ) -> DrawingOrder {
        let members: Vec<&DomainMember> = domain.members.iter().collect();
        let sort = manual_sort(sorts);
        let (members, tail) = if let Some(sort) = sort {
            let prefix = format!("[{}].", domain.datasource);
            let (mut listed, mut rest) = promote(members, sort, |member, reference| {
                member.id.strip_prefix(&prefix) == Some(reference.name.as_str())
                    && reference
                        .datasource
                        .as_ref()
                        .is_none_or(|ds| *ds == domain.datasource)
            });
            let tail = self.order_tail(&mut rest, datasource);
            listed.extend(rest);
            (listed, tail)
        } else {
            (members, TailOrder::Unchecked)
        };
        let members: Vec<String> = members.iter().map(|m| m.id.clone()).collect();
        let saved_agrees = self.measure_members(ws, sorts).is_ok_and(|saved| {
            if !matches!(&saved.source, MembersSource::Filter { filter } if *filter == domain.filter) {
                return false;
            }
            let saved_ids: Option<Vec<String>> = saved
                .members
                .iter()
                .map(|id| {
                    self.instance(id)
                        .map(|i| FieldRef::new(Some(&i.datasource), &i.name).to_xml())
                })
                .collect();
            saved_ids.is_some_and(|ids| members.iter().filter(|id| ids.contains(id)).eq(&ids))
        });
        DrawingOrder {
            members,
            sorted: sort.is_some(),
            tail,
            saved_agrees,
        }
    }

    fn order_tail(&self, tail: &mut [&DomainMember], datasource: &DataSource) -> TailOrder {
        if tail.len() < 2 {
            return TailOrder::Unchecked;
        }
        let field = |member: &DomainMember| {
            member
                .field
                .as_ref()
                .and_then(|id| self.field(id))
                .map(|f| f.name.as_str())
        };
        let declarations = positions(datasource.columns.iter().map(|c| c.name.as_str()));
        tail.sort_by_key(|member| {
            field(member)
                .and_then(|name| declarations.get(name).copied())
                .unwrap_or(usize::MAX)
        });
        if tail.iter().any(|m| {
            matches!(
                m.source,
                DomainSource::ObjectCount | DomainSource::ImpliedCount
            )
        }) {
            return TailOrder::HasCount;
        }
        let records = positions(
            datasource
                .connection
                .iter()
                .flat_map(|connection| &connection.metadata_records)
                .filter(|record| record.class == "column")
                .filter_map(|record| record.values.get("local-name").map(String::as_str)),
        );
        let ordered = |order: &BTreeMap<&str, usize>| {
            let mut last = None;
            tail.iter().all(|member| {
                let at = field(member).and_then(|name| order.get(name).copied());
                let follows = at.is_some() && (last.is_none() || at > last);
                last = at;
                follows
            })
        };
        if ordered(&declarations) && ordered(&records) {
            TailOrder::Agrees
        } else {
            TailOrder::Differs
        }
    }

    /// The first filter of `ws` on Measure Names that includes a list of members, and its
    /// members in the filter's order.
    fn measure_names_filter(&self, ws: &WorksheetSemantics) -> Option<(NodeId, Vec<NodeId>)> {
        let mut filters: Vec<(&NodeId, Vec<&ResolvedField>)> = Vec::new();
        for usage in &ws.usages {
            let Place::Filter { filter } = &usage.place else {
                continue;
            };
            match filters.iter_mut().find(|(id, _)| *id == filter) {
                Some((_, fields)) => fields.push(&usage.field),
                None => filters.push((filter, vec![&usage.field])),
            }
        }
        filters.into_iter().find_map(|(filter, fields)| {
            let (head, members) = fields.split_first()?;
            let include = self.filter(filter).is_some_and(|info| {
                matches!(
                    info.kind,
                    FilterKind::Members {
                        mode: MemberMode::Include,
                        ..
                    }
                )
            });
            if !include || self.kind_of(head) != Some(FieldKind::MeasureNames) {
                return None;
            }
            let mut listed: Vec<NodeId> = Vec::new();
            for id in members.iter().filter_map(|m| m.instance.as_ref()) {
                if !listed.contains(id) {
                    listed.push(id.clone());
                }
            }
            Some((filter.clone(), listed))
        })
    }

    /// `members` reordered by the worksheet's manual sort of Measure Names, when it has one:
    /// the members it lists in its order, then the others in theirs.
    fn manual_order(&self, members: Vec<NodeId>, sorts: &[Sort]) -> Vec<NodeId> {
        let Some(order) = manual_sort(sorts) else {
            return members;
        };
        let (mut sorted, rest) = promote(members, order, |id, reference| {
            self.instance(id).is_some_and(|instance| {
                instance.name == reference.name
                    && reference
                        .datasource
                        .as_ref()
                        .is_none_or(|ds| *ds == instance.datasource)
            })
        });
        sorted.extend(rest);
        sorted
    }

    fn kind_of(&self, field: &ResolvedField) -> Option<FieldKind> {
        let id = field.field.as_ref().or_else(|| {
            field
                .instance
                .as_ref()
                .and_then(|i| self.instance(i))
                .and_then(|i| i.field.as_ref())
        })?;
        self.field(id).map(|f| f.kind)
    }
}

fn manual_sort(sorts: &[Sort]) -> Option<&[String]> {
    sorts.iter().find_map(|sort| match &sort.kind {
        SortKind::Manual { field, members, .. } if field.name == MEASURE_NAMES => {
            Some(members.as_slice())
        }
        _ => None,
    })
}

/// The members listed by the manual sort, then the still unordered rest.
fn promote<T>(
    mut rest: Vec<T>,
    order: &[String],
    matches: impl Fn(&T, &FieldRef) -> bool,
) -> (Vec<T>, Vec<T>) {
    let mut sorted = Vec::with_capacity(rest.len());
    for literal in order {
        let Some(reference) = FieldRef::parse(&unescape_member(literal)) else {
            continue;
        };
        if let Some(at) = rest.iter().position(|item| matches(item, &reference)) {
            sorted.push(rest.remove(at));
        }
    }
    (sorted, rest)
}

fn positions<'a>(names: impl Iterator<Item = &'a str>) -> BTreeMap<&'a str, usize> {
    let mut positions = BTreeMap::new();
    for (at, name) in names.enumerate() {
        positions.entry(name).or_insert(at);
    }
    positions
}
