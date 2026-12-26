//! The view's grain: whether the planner can represent it (one grain for every pane, no
//! forecast, no missing values shown beyond a guarded date part), the view's dimensions in the
//! order of first use, and the model column of each dimension instance (a copied column, a
//! date part or truncation, or a row-level calculation).

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::calc::{BinaryOp, Expr, FieldRef, QualifiedRef, UnaryOp};
use rfm_ir::plan::{
    ColumnRef, FullRange, GrainSet, LodValue, ParameterSite, ResultColumn, ResultSource,
    ScalarType, TypedExpr,
};
use rfm_ir::semantic::{
    AggregateFunction, Calc, CalcLevel, CalcStatus, ColumnInstance, DatePart, Field, FieldKind,
    FilterInfo, FilterKind, FilterScope, InstanceDerivation, MemberMode, PaneGrain, Place, Stage,
    UnnamedLayers, ViewRole, WorksheetSemantics,
};
use rfm_ir::{NodeId, Span};

use rfm_ir::workbook::{DataType, EncodingChannel, MarkClass, TableCalcType};

use super::options::Deviation;
use super::worksheet::{Dimension, Sheet, oracle_field};
use crate::blockers as b;
use crate::expr::{date_node, field_label};

fn bare(mut expr: &Expr) -> &Expr {
    while let Expr::Paren(wrapped) = expr {
        expr = &wrapped.inner;
    }
    expr
}

/// The panes of one grain: its dimension instances and the measure instances drawn at it.
pub(super) struct PaneSet {
    pub(super) dimensions: BTreeSet<NodeId>,
    pub(super) measures: BTreeSet<NodeId>,
    /// The panes drawn at this grain, by index.
    pub(super) panes: Vec<usize>,
    /// The axis measure that names this layer, in a view that shows Measure Names without
    /// Measure Values (see [`Sheet::name_layers`]).
    pub(super) name: Option<NodeId>,
    /// Whether this is the layer that draws Measure Values on its axis, in a view of layers
    /// (see [`Sheet::mixed_layers`]).
    pub(super) values: bool,
}

/// What a worksheet's plan computes after its measures (stages 7 and 8), as far as the grains
/// of its panes are concerned.
#[derive(Debug, Clone, Copy)]
pub(super) struct Calcs {
    /// Whether it has table calculations.
    pub(super) table_calcs: bool,
    /// Whether it has table-calculation filters (hidden members included).
    pub(super) filters: bool,
}

/// What Tableau lists for a finer set's measure on the rows of a coarser set at the empty
/// grain that holds no field on its marks cards (see [`Sheet::filled_coarser`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyGrain {
    /// The measure over all the rows.
    Filled,
    /// Null.
    Empty,
}

/// Whether another worksheet computes a measure at the empty grain under the same filters, in
/// the views that show a worksheet (see [`Sheet::shared_at_empty_grain`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shared {
    /// In every view: a dashboard with such a worksheet.
    Everywhere,
    /// In no view.
    Nowhere,
    /// In some views and not in others.
    Somewhere,
}

/// Why a measure of a finer set blocks on a coarser set's rows (see [`Sheet::filled_coarser`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unsettled {
    /// Not established for its kind of aggregation.
    Kind,
    /// A sum on the finer set's axis.
    Sum,
    /// A count on the empty grain whose views differ in whether it is listed.
    Views,
}

/// What a dimension reads row by row (see [`Sheet::beyond_coarser`]).
enum Reads {
    /// These columns of the data, and parameters (none for a constant).
    Columns(BTreeSet<NodeId>),
    /// Measure Names, an aggregate or a level-of-detail expression.
    Beyond,
    /// Not known.
    Unknown,
}

/// How deep [`Sheet::beyond_coarser`] follows calculations into the fields they are built from.
const MAX_READS_DEPTH: usize = 32;

/// A worksheet filter as one on another worksheet can equal it (see [`Sheet::filters_key`]).
#[derive(Debug, PartialEq, Eq)]
struct FilterKey<'w> {
    reference: &'w rfm_ir::workbook::FieldRef,
    field: Option<&'w NodeId>,
    actions: &'w [NodeId],
    kind: FilterKind,
    context: bool,
    hidden: bool,
    stage: Option<Stage>,
}

/// Whether a filter's kind keeps every row: every member, none excluded.
fn keeps_every_row(kind: &FilterKind) -> bool {
    matches!(
        kind,
        FilterKind::Members { mode: MemberMode::All, members, ranges }
            if members.is_empty() && ranges.is_empty()
    )
}

/// What a filter is compared by: its kind, and an action's filter's kind in the saved state
/// (each target of an action holds its own filter, so a state of one target's filter input
/// stands for the same selection on every target: a selection sets them together). `None`
/// when that keeps every row, as the filter the planner adds for an action's target that saved
/// none does (`actions::with_action_filters`): such a filter is not in Tableau's query.
fn compared_kind(filter: &FilterInfo) -> Option<&FilterKind> {
    let kind = if filter.drivers.actions.is_empty() {
        &filter.kind
    } else {
        filter.saved.as_ref().unwrap_or(&filter.kind)
    };
    (!keeps_every_row(kind)).then_some(kind)
}
/// A filter's kind without the worksheet's own instances of its fields, which every worksheet
/// names in its own scope.
fn without_instances(kind: &FilterKind) -> FilterKind {
    let mut kind = kind.clone();
    if let FilterKind::Tuples { fields, .. } = &mut kind {
        for field in fields {
            field.instance = None;
        }
    }
    kind
}

/// Where a view shows Measure Names: the panes whose marks cards hold it, and whether a
/// shelf (rows or columns) does.
struct NamesPlaces {
    cards: BTreeSet<usize>,
    header: bool,
}

/// How Tableau lists the marks of layers at one grain.
enum Listing {
    /// Once: the layers share their rows.
    Once,
    /// Once per layer, each copy a whole row.
    PerLayer,
    /// Not established for the arrangement; a narrower rule may apply.
    Unknown(&'static str),
    /// A specific refusal that takes precedence over fallback rules.
    Refused(&'static str),
}

#[derive(Clone, Copy)]
enum ListingContext {
    SameLayerGrain,
    AboveCoarserPane,
    MixedLayerGrains,
}

const RAW_LINE_AND_SYMBOLS_REFUSAL: &str = "a dual axis folds a line with circles or shapes under a raw discrete header; \
     whether Tableau lists each mark once or once per layer is not established";

/// What else a view computes that an area chart's padding is not planned beside.
#[derive(Debug, Clone, Copy)]
pub(super) enum Obstacle {
    /// The padding is not planned, and whether it adds a row is not checked either: the
    /// reason, named in the blocker.
    Blocks(&'static str),
    /// The query can check on its grouped result that the padding adds no row.
    Guarded,
}

/// The axes along which a query pads an area chart, or checks that padding adds no row
/// (`QueryPlan::padded_along`, `QueryPlan::dense_along`).
pub(super) struct Padding {
    pub(super) padded: Vec<ColumnRef>,
    pub(super) dense: Vec<ColumnRef>,
}

impl<'a> Sheet<'a> {
    /// Whether the view shows the full range ("show missing values") of a dimension instance.
    fn shows_full_range(&self, id: &NodeId) -> bool {
        let field = self.model.instance(id).and_then(|i| i.field.as_ref());
        self.ws.usages.iter().any(|u| {
            u.place == Place::ShowFullRange
                && (u.field.instance.as_ref() == Some(id)
                    || (u.field.field.is_some() && u.field.field.as_ref() == field))
        })
    }

    /// The members of a dimension's full range when they are fixed whatever the data: a
    /// discrete date part with a fixed numeric domain. These are the widest members Tableau
    /// could add, whatever its bounds.
    fn full_range_members(&self, id: &NodeId) -> Option<(i64, i64)> {
        let instance = self.model.instance(id)?;
        if instance.continuous == Some(true) {
            return None;
        }
        let InstanceDerivation::DatePart { part } = instance.derivation else {
            return None;
        };
        match part {
            DatePart::Quarter => Some((1, 4)),
            DatePart::Month => Some((1, 12)),
            DatePart::Weekday => Some((1, 7)),
            DatePart::Day => Some((1, 31)),
            DatePart::Hour => Some((0, 23)),
            DatePart::Minute | DatePart::Second => Some((0, 59)),
            DatePart::Year | DatePart::Week | DatePart::My | DatePart::Mdy => None,
        }
    }

    /// The full ranges the query guards (`QueryPlan::full_ranges`): the query adds no row a
    /// range would add, and refuses unless the range would add none. Blocks a full range over
    /// panes at different grains, and one whose column is not the date part's number.
    pub(super) fn full_ranges(&mut self, dimensions: &[Dimension], multi: bool) -> Vec<FullRange> {
        let mut out = Vec::new();
        for d in dimensions {
            if !self.shows_full_range(&d.instance) {
                continue;
            }
            let Some((first, last)) = self.full_range_members(&d.instance) else {
                continue;
            };
            if multi || d.value_type != ScalarType::Integer {
                self.block(
                    b::SHOW_FULL_RANGE.raise(),
                    Some(&d.instance),
                    if multi {
                        "the view shows missing values of a dimension, over panes at different \
                         grains"
                    } else {
                        "the view shows missing values of a date part that is not a number"
                    },
                );
                continue;
            }
            let shift = i64::from(self.options.deviation == Some(Deviation::FullRangeShifted));
            out.push(FullRange {
                column: d.column.clone(),
                first: first + shift,
                last: last + shift,
            });
        }
        out
    }

    /// The grouping columns along which Tableau pads an area chart's series
    /// (`QueryPlan::padded_along`): the column of the continuous dimension on a shelf, when
    /// every pane draws areas and the query groups by other columns too (a dimension on the
    /// marks card). Tableau stacks areas, and lists a mark, null, for every series at every
    /// value of the axis that any series has (13 captured public worksheets, quarters and weeks
    /// by a colour dimension: every one the full cross product; 7 more complete in their data).
    /// With Stack Marks off on every pane it does not (one captured public worksheet): the
    /// query is not padded.
    ///
    /// `obstacle` is what else the plan computes that padding is not planned with. Where the
    /// data can show that the padding adds no row (a table calculation, a measure filter, a
    /// computed dimension or a full range), the axis is returned as `dense` instead: the query
    /// is not padded and refuses at query time unless every pairing the padding would add has
    /// a row. Measure Names and panes at different grains block (`areaPadding`), as do a
    /// discrete header on a shelf, two continuous dimensions on the shelves, and a continuous
    /// dimension on the marks card, none of which was observed padded. Lines along a continuous
    /// axis are not padded, nor are lines and areas drawn together along one. A view of lines,
    /// areas or both with no continuous dimension on its shelves is padded along its discrete
    /// headers ([`Self::padded_along_header`]).
    ///
    /// A rank column grouped beside the text it orders (`Sheet::ranks`) has one value per member
    /// and splits no mark: the padding is decided without it, and a column padded or checked
    /// carries its rank, so that each member is crossed with its own rank.
    pub(super) fn padded_along(
        &mut self,
        dimensions: &[Dimension],
        group_by: &[ColumnRef],
        obstacle: Option<Obstacle>,
    ) -> Padding {
        let ranked: Vec<(ColumnRef, ColumnRef)> = self
            .ranks
            .iter()
            .filter(|(_, rank)| group_by.contains(rank))
            .filter_map(|(id, rank)| {
                dimensions
                    .iter()
                    .find(|d| &d.instance == id)
                    .map(|d| (d.column.clone(), rank.clone()))
            })
            .collect();
        let unranked: Vec<ColumnRef> = group_by
            .iter()
            .filter(|c| !self.ranks.values().any(|r| r == *c))
            .cloned()
            .collect();
        let mut padding = self.padded_along_unranked(dimensions, &unranked, obstacle);
        for along in [&mut padding.padded, &mut padding.dense] {
            let texts = along.clone();
            for (text, rank) in &ranked {
                if texts.contains(text) && !along.contains(rank) {
                    along.push(rank.clone());
                }
            }
        }
        padding
    }

    fn padded_along_unranked(
        &mut self,
        dimensions: &[Dimension],
        group_by: &[ColumnRef],
        obstacle: Option<Obstacle>,
    ) -> Padding {
        let none = Padding {
            padded: Vec::new(),
            dense: Vec::new(),
        };
        let panes = &self.ws.grain.panes;
        if panes.is_empty()
            || !panes
                .iter()
                .all(|p| matches!(p.mark, Some(MarkClass::Area | MarkClass::Line)))
        {
            return none;
        }
        let areas = panes.iter().all(|p| p.mark == Some(MarkClass::Area));
        let shelf: BTreeSet<&NodeId> = self
            .ws
            .usages
            .iter()
            .filter(|u| matches!(u.place, Place::Rows | Place::Columns))
            .filter_map(|u| u.field.instance.as_ref())
            .collect();
        let continuous = |id: &NodeId| {
            self.model
                .instance(id)
                .is_some_and(|i| i.continuous == Some(true))
        };
        let grouped: Vec<&Dimension> = dimensions
            .iter()
            .filter(|d| group_by.contains(&d.column))
            .collect();
        let mut along: Vec<ColumnRef> = Vec::new();
        for d in &grouped {
            if shelf.contains(&d.instance) && continuous(&d.instance) && !along.contains(&d.column)
            {
                along.push(d.column.clone());
            }
        }
        if along.is_empty() {
            let mut headers: Vec<ColumnRef> = Vec::new();
            let mut card: Vec<NodeId> = Vec::new();
            for d in &grouped {
                if shelf.contains(&d.instance) {
                    if !headers.contains(&d.column) {
                        headers.push(d.column.clone());
                    }
                } else if !card.contains(&d.instance) {
                    card.push(d.instance.clone());
                }
            }
            // The marks run along the shelf without the measure: its innermost header.
            let on_shelf = |rows: bool| -> Vec<&NodeId> {
                self.ws
                    .usages
                    .iter()
                    .filter(|u| {
                        if rows {
                            matches!(u.place, Place::Rows)
                        } else {
                            matches!(u.place, Place::Columns)
                        }
                    })
                    .filter_map(|u| u.field.instance.as_ref())
                    .collect()
            };
            let measured = |ids: &[&NodeId]| {
                ids.iter()
                    .any(|id| continuous(id) && !grouped.iter().any(|d| &d.instance == *id))
            };
            let (rows, columns) = (on_shelf(true), on_shelf(false));
            let axis_shelf = match (measured(&rows), measured(&columns)) {
                (true, false) => Some(columns),
                (false, true) => Some(rows),
                _ => None,
            };
            let inner = axis_shelf.and_then(|ids| {
                ids.iter().rev().find_map(|id| {
                    grouped
                        .iter()
                        .find(|d| &d.instance == *id)
                        .map(|d| d.column.clone())
                })
            });
            return self.padded_along_header(&headers, inner, &card, group_by, obstacle);
        }
        // Lines along a continuous axis are not padded (captured census worksheets).
        if !areas || group_by.iter().all(|c| along.contains(c)) {
            return none;
        }
        let reason = if along.len() > 1 {
            Some("two continuous dimensions on the shelves")
        } else if grouped
            .iter()
            .any(|d| shelf.contains(&d.instance) && !continuous(&d.instance))
        {
            Some("a header on a shelf")
        } else if grouped
            .iter()
            .any(|d| !shelf.contains(&d.instance) && continuous(&d.instance))
        {
            Some("a continuous dimension on the marks card")
        } else {
            match obstacle {
                Some(Obstacle::Blocks(reason)) => Some(reason),
                Some(Obstacle::Guarded) => {
                    if self.options.deviation == Some(Deviation::AreaUnpadded) {
                        return none;
                    }
                    return Padding {
                        padded: Vec::new(),
                        dense: along,
                    };
                }
                None => None,
            }
        };
        if let Some(reason) = reason {
            self.block(
                b::AREA_PADDING.raise(),
                None,
                format!(
                    "an area chart Tableau pads with a null mark for every series at every value \
                     of its continuous axis, with {reason}, which the padding is not planned for"
                ),
            );
            return none;
        }
        if self.options.deviation == Some(Deviation::AreaUnpadded) {
            return none;
        }
        // With Stack Marks off, Tableau lists only the series' marks that have rows (one
        // captured public worksheet, 27 pairings absent and no null mark); the query does not
        // pad. Panes of which only some are unstacked pad as stacked ones do.
        if self.ws.grain.panes.iter().all(|p| p.unstacked)
            && self.options.deviation != Some(Deviation::UnstackedAreaPadded)
        {
            return none;
        }
        Padding {
            padded: along,
            dense: Vec::new(),
        }
    }

    /// The padding of a view of lines, areas or both over discrete headers on its shelves and no
    /// continuous dimension: Tableau lists a mark, null, for every series at every member of the
    /// innermost header of the shelf the marks run along (`inner`, the shelf without the measure)
    /// that any series has, within every combination of the other grouping columns that has a
    /// row. Captured worksheets of one header and one colour dimension list the whole cross: two
    /// of one census workbook, a line and an area, with null marks (31 × 2 and 100 × 2 rows where
    /// the data has 57 and 186 pairings); the others of that shape complete in their data. Two of
    /// another census workbook draw an unstacked area and a line on two axes by a colour
    /// dimension, over an ordinal header of 12 members alone (24 rows where the data has 20) and
    /// under a second header outside it (840 where the data has 756: the 70 pairings of the outer
    /// header and the colour with a row, each at all 12 members, and not the 72 of the full
    /// cross). Stack Marks does not change it.
    ///
    /// That shape is padded along the inner header. Where the query computes something the
    /// padding is not planned with (`obstacle`, guarded), the shelf the marks run along is not
    /// known, or the card holds anything but one dimension on colour (a detail, a second
    /// dimension, a dimension also on another channel), none of which was observed, the header
    /// is returned as `dense`: the query is not padded and refuses unless every pairing has a
    /// row. Measure Names and panes at different grains are left unpadded, as before: one
    /// captured view of Measure Values over a header lists null marks too, but plans for other
    /// reasons not, so how its padding meets the unpivot is not established. A view with nothing
    /// on its card but headers draws one series per pane and is not padded, as before.
    fn padded_along_header(
        &self,
        headers: &[ColumnRef],
        inner: Option<ColumnRef>,
        card: &[NodeId],
        group_by: &[ColumnRef],
        obstacle: Option<Obstacle>,
    ) -> Padding {
        let none = Padding {
            padded: Vec::new(),
            dense: Vec::new(),
        };
        let Some(last) = headers.last() else {
            return none;
        };
        if group_by.iter().all(|c| headers.contains(c))
            || matches!(obstacle, Some(Obstacle::Blocks(_)))
            || self.options.deviation == Some(Deviation::HeaderUnpadded)
        {
            return none;
        }
        // A colour dimension may also be in a tooltip, a filter or a text, which split no mark.
        let coloured = |id: &NodeId| {
            let mut on_colour = false;
            for u in self
                .ws
                .usages
                .iter()
                .filter(|u| u.field.instance.as_ref() == Some(id))
            {
                match u.place {
                    Place::Encoding {
                        channel: EncodingChannel::Color,
                        ..
                    } => on_colour = true,
                    Place::Encoding {
                        channel: EncodingChannel::Tooltip,
                        ..
                    } => {}
                    Place::Encoding { .. } | Place::Rows | Place::Columns => return false,
                    _ => {}
                }
            }
            on_colour
        };
        let observed = inner.is_some()
            && matches!(card, [one] if coloured(one))
            && group_by.len() == headers.len() + 1;
        let along = inner.unwrap_or_else(|| last.clone());
        if observed && obstacle.is_none() {
            Padding {
                padded: vec![along],
                dense: Vec::new(),
            }
        } else {
            Padding {
                padded: Vec::new(),
                dense: vec![along],
            }
        }
    }
    /// Blocks a view whose grain the planner cannot represent: an undecided grain, a forecast,
    /// missing values shown that cannot be guarded. Panes at different grains are planned by [`Self::pane_grains`].
    pub(super) fn check_grain(&mut self) {
        let ws = self.ws;
        if !ws.grain.complete {
            self.block(
                b::INCOMPLETE_GRAIN.raise(),
                None,
                "the resolver could not decide the worksheet's grain",
            );
        }
        let instances = self.view_instances();
        for instance in &instances {
            if instance.forecast.is_some() {
                self.block(
                    b::FORECAST.raise(),
                    Some(&instance.id),
                    "the view shows a forecast, the values of a model Tableau fits to the data; \
                     a forecast is not reproduced",
                );
            }
        }
        // "Show missing values" makes Tableau add a row for every value in the field's range
        // that has no data; a grouped query returns only the values the data has. A date part
        // with a fixed range is planned with a guard (`full_ranges`); any other range blocks.
        for id in &ws.grain.dimensions {
            if self.shows_full_range(id) && self.full_range_members(id).is_none() {
                self.block(
                    b::SHOW_FULL_RANGE.raise(),
                    Some(id),
                    "the view shows missing values of this dimension, whose range depends on the \
                     data and the filters, so Tableau adds rows the data does not have",
                );
            }
        }
        // Grand totals and subtotals are not planned here: Tableau's summary data lists the
        // marks only, never a total row (two public workbooks' captures: a grand total on both
        // shelves, and subtotals with a grand total), so the query is the view's marks. The
        // totals themselves are the visual plan's (left out there, by name).
        //
        // "Show empty rows" (or columns) makes Tableau list every combination of the row
        // headers' members with the column headers', a cell with no data included (two public
        // heat maps, a weekday on one shelf and an hour on the other: 65 marks of which 4 have no
        // data, and 70 of which 9 have none). Headers nested on one shelf are not crossed: a
        // public pipeline chart nests a stage name in its stage on rows and lists the 7 pairs
        // the data has, where a cross would list 49. So headers on one shelf plan, nested or
        // alone; headers on both shelves block, as does a shelf that crosses two discrete fields
        // (`a * b`), which Tableau has not been seen to list.
        if ws.show_empty {
            let headers = |place: fn(&Place) -> bool| {
                ws.usages
                    .iter()
                    .filter(|u| place(&u.place))
                    .filter_map(|u| u.field.instance.as_ref())
                    .any(|id| {
                        self.model
                            .instance(id)
                            .is_some_and(|i| i.continuous == Some(false))
                    })
            };
            let both =
                headers(|p| matches!(p, Place::Rows)) && headers(|p| matches!(p, Place::Columns));
            if both || ws.crossed_headers {
                self.block(
                    b::SHOW_EMPTY.raise(),
                    None,
                    "the view shows empty rows or columns with headers crossed (on both rows and \
                     columns, or `a * b` on one shelf): Tableau adds a mark for every combination \
                     of their members, data or not",
                );
            }
        }
    }

    /// The grains of a view whose panes are at different grains, each with the measure
    /// instances drawn at it, or the copies of a view whose layers Tableau lists once each;
    /// `None` when the view has one grain and lists each mark once (or blocks).
    ///
    /// Tableau draws every pane but the first, the marks card for all panes, when there are
    /// several; panes at different grains give one set of rows each. A pane's measures are its
    /// axis measures, the measures on its marks card, and the shelf measures that are no pane's
    /// axis (with one measure per shelf every pane draws it).
    ///
    /// Panes at the same grain share their rows, except where several layers draw the same
    /// axis measure: with no dimension on any marks card and a discrete header on a shelf,
    /// Tableau lists every mark once per layer (one copy per pane, each a whole row); with a
    /// dimension on the marks cards and no discrete header, once. Any other such view blocks,
    /// because the two regimes are only observed together. A view at one grain that shows
    /// Measure Names on its marks cards without Measure Values is one set per layer
    /// ([`Self::name_layers`]).
    ///
    /// Where one set's grain lies strictly within another's, a measure that the finer set
    /// draws and the coarser does not is null on the coarser set's rows only when it is of a
    /// kind Tableau was seen to leave empty there ([`Self::unfilled`]), or a sum or a count the
    /// finer set draws only on its marks cards; any other such measure blocks
    /// ([`Self::filled_coarser`]). Under a coarser set at the empty grain whose panes hold no
    /// field on their marks cards, a count that sizes the finer set's wedges is filled: the
    /// coarser set computes it too, over all its rows.
    pub(super) fn pane_grains(&mut self) -> Option<Vec<PaneSet>> {
        let mut sorted_literal = None;
        let mut sets = self.pane_sets(&mut sorted_literal)?;
        match self.filled_coarser(&sets) {
            Ok(fills) => {
                if self.options.deviation != Some(Deviation::EmptyGrainCountUnfilled) {
                    for (k, id) in fills {
                        if let Some(set) = sets.get_mut(k) {
                            set.measures.insert(id);
                        }
                    }
                }
            }
            Err((id, why)) => {
                self.block(
                    b::PANE_GRAINS.raise(),
                    Some(&id),
                    match why {
                        Unsettled::Sum => {
                            "a pane's axis draws a sum at a grain that holds a coarser pane's \
                             grain: Tableau lists the sum filled on the coarser pane's rows too, \
                             by a rule not established"
                        }
                        Unsettled::Kind => {
                            "a pane draws a measure at a grain that holds a coarser pane's grain: \
                             whether Tableau lists it on the coarser pane's rows is not \
                             established for its kind of aggregation"
                        }
                        Unsettled::Views => {
                            "a pane draws a count at a grain that holds the empty grain of a \
                             pane with nothing on its marks card: Tableau lists the count on \
                             that pane's row only where another worksheet beside it computes the \
                             same count over all the rows, and the views that show this \
                             worksheet differ in that"
                        }
                    },
                );
                return None;
            }
        }
        if let Some(id) = sorted_literal {
            self.block(
                b::PANE_GRAINS.raise(),
                Some(&id),
                "a sort reads a constant (such as AVG(0)) that only some panes draw: whether \
                 Tableau also lists the constant on the other panes' rows is not established",
            );
            return None;
        }
        Some(sets)
    }

    /// A measure that a set draws and a set at a strictly coarser grain (its dimensions a
    /// proper subset) does not, unless Tableau was seen to leave that kind empty on the
    /// coarser rows; with whether its aggregation is a sum. Measure Names and Values aside.
    ///
    /// Where a dimension the finer set adds reads something the coarser dimensions do not
    /// ([`Self::beyond_coarser`]), Tableau leaves every measure of the finer set empty on the
    /// coarser rows, whatever its kind. Otherwise (the finer dimensions computed from the
    /// coarser pane's own columns), it was seen to fill a sum that is the finer pane's axis
    /// measure on the coarser pane's rows (a dual axis whose second pane draws the other measure
    /// at the header's grain only), and to leave empty a sum or a count the finer pane draws
    /// only on its marks cards, an average, a distinct count, a ratio of aggregates, an
    /// attribute, a conditional of those, and a quick table calculation (`view-shape.md`, "A
    /// measure of a finer pane on a coarser pane's rows" and "A finer dimension the coarser
    /// pane does not read").
    /// A pair whose finer set adds a dimension a concatenation leaves out of a pane's grain
    /// keeps the kind rules: no capture shows such a pair.
    /// Panes whose grains do not nest leave every measure of the other empty, a sum included.
    /// Also leave empty an independent literal `MIN` drawn only by the finer axis, in the
    /// nested shape described in `docs/evidence.md`, "A constant axis at a finer pane grain".
    ///
    /// A coarser set at the empty grain whose panes hold no field on their marks cards (the
    /// hole of a donut whose axis is a constant) is another regime: Tableau lists a count or a
    /// distinct count that sizes the finer set's wedges (its angle), computed over all the rows,
    /// only where every view that shows the worksheet is a dashboard on which another
    /// worksheet computes that count at the empty grain under the same filters
    /// ([`Self::shared_at_empty_grain`]); without one it leaves the count empty, and where
    /// the views differ the worksheet blocks. It leaves empty the same count drawn only on
    /// the other cards, an average, a ratio of aggregates, a quick table calculation, an
    /// attribute and a sum that sizes the wedges (`view-shape.md`, "The empty grain"). A
    /// measure or a parameter on the coarser set's card leaves the count empty (the nested
    /// rule). Any other kind there blocks. `Ok` holds the fills, by set index.
    fn filled_coarser(
        &self,
        sets: &[PaneSet],
    ) -> Result<Vec<(usize, NodeId)>, (NodeId, Unsettled)> {
        let model = self.model;
        let apart = self.apart_dimensions();
        let mut fills = Vec::new();
        for (k, coarse) in sets.iter().enumerate() {
            let empty = coarse.dimensions.is_empty() && !self.holds_on_cards(coarse);
            for fine in sets {
                if coarse.dimensions.len() >= fine.dimensions.len()
                    || !coarse.dimensions.is_subset(&fine.dimensions)
                    || self.copies_of(&fine.dimensions, &coarse.dimensions)
                    || (!coarse.dimensions.is_empty()
                        && self.beyond_coarser_unless_apart(
                            &fine.dimensions,
                            &coarse.dimensions,
                            &apart,
                        ))
                {
                    continue;
                }
                for id in fine.measures.difference(&coarse.measures) {
                    let Some(instance) = model.instance(id) else {
                        return Err((id.clone(), Unsettled::Kind));
                    };
                    let names = instance
                        .field
                        .as_ref()
                        .and_then(|f| model.field(f))
                        .is_some_and(|f| {
                            matches!(f.kind, FieldKind::MeasureNames | FieldKind::MeasureValues)
                        });
                    if names || instance.role != ViewRole::Measure {
                        continue;
                    }
                    let on_axis = self.ws.usages.iter().any(|u| {
                        u.field.instance.as_ref() == Some(id)
                            && matches!(u.place, Place::Axis { pane } if fine.panes.contains(&pane))
                    });
                    if empty {
                        let on_angle = self.ws.usages.iter().any(|u| {
                            u.field.instance.as_ref() == Some(id)
                                && matches!(
                                    u.place,
                                    Place::Encoding {
                                        pane,
                                        channel: EncodingChannel::Angle,
                                    } if fine.panes.contains(&pane)
                                )
                        });
                        match self.empty_grain_kind(instance) {
                            Some(EmptyGrain::Empty) => continue,
                            Some(EmptyGrain::Filled) if !on_axis => {
                                if on_angle {
                                    match self.shared_at_empty_grain(instance) {
                                        Shared::Everywhere => fills.push((k, id.clone())),
                                        Shared::Nowhere => {}
                                        Shared::Somewhere => {
                                            return Err((id.clone(), Unsettled::Views));
                                        }
                                    }
                                }
                                continue;
                            }
                            // A sum that sizes the wedges stays empty (a public donut, G1).
                            None if !on_axis && on_angle && self.sums(instance) => continue,
                            _ => return Err((id.clone(), Unsettled::Kind)),
                        }
                    }
                    if self.unfilled(instance) {
                        continue;
                    }
                    let sums = self.sums(instance);
                    let counts = matches!(
                        instance.derivation,
                        InstanceDerivation::Aggregate {
                            function: AggregateFunction::Count
                        }
                    );
                    if (sums || counts) && !on_axis {
                        continue;
                    }
                    if on_axis && self.finer_literal_axis(instance, coarse, fine, &apart) {
                        if self.options.deviation == Some(Deviation::FinerLiteralAxisFilled) {
                            fills.push((k, id.clone()));
                        }
                        continue;
                    }
                    return Err((
                        id.clone(),
                        if sums {
                            Unsettled::Sum
                        } else {
                            Unsettled::Kind
                        },
                    ));
                }
            }
        }
        Ok(fills)
    }

    fn finer_literal_axis(
        &self,
        instance: &ColumnInstance,
        coarse: &PaneSet,
        fine: &PaneSet,
        apart: &BTreeSet<NodeId>,
    ) -> bool {
        if instance.derivation != InstanceDerivation::UserAggregate
            || instance.has_quick_table_calc()
        {
            return false;
        }
        let Some(field) = instance.field.as_ref().and_then(|id| self.model.field(id)) else {
            return false;
        };
        let Some(calc) = &field.calc else {
            return false;
        };
        let Some(Expr::Call(call)) = calc.expr.as_ref().map(bare) else {
            return false;
        };
        let [argument] = call.args.as_slice() else {
            return false;
        };
        let number = match bare(argument) {
            Expr::Unary(u) if u.op == UnaryOp::Neg => bare(&u.operand),
            expr => expr,
        };
        calc.status == CalcStatus::Resolved
            && calc.references.is_empty()
            && call
                .function
                .as_ref()
                .is_some_and(|f| f.name == "MIN" && f.aggregate && !f.table_calculation)
            && matches!(number, Expr::Number(_))
            && fine.dimensions.difference(&coarse.dimensions).all(|id| {
                !apart.contains(id)
                    && self
                        .model
                        .instance(id)
                        .and_then(|i| i.field.as_ref())
                        .and_then(|id| self.model.field(id))
                        .is_some_and(|f| f.kind != FieldKind::MeasureNames)
            })
            && !self.sort_reads_axis(instance, &field.id)
    }

    fn is_folded_literal_aggregate(&self, id: &NodeId) -> bool {
        let literal = |expr| match bare(expr) {
            Expr::Unary(u) if u.op == UnaryOp::Neg => matches!(bare(&u.operand), Expr::Number(_)),
            Expr::Number(_)
            | Expr::String(_)
            | Expr::Boolean(_)
            | Expr::Date(_)
            | Expr::Null(_) => true,
            _ => false,
        };
        let Some(instance) = self.model.instance(id) else {
            return false;
        };
        let Some(calc) = instance
            .field
            .as_ref()
            .and_then(|id| self.model.field(id))
            .and_then(|field| field.calc.as_ref())
        else {
            return false;
        };
        if calc.status != CalcStatus::Resolved || instance.has_quick_table_calc() {
            return false;
        }
        let Some(expr) = calc.expr.as_ref().map(bare) else {
            return false;
        };
        match (&instance.derivation, expr) {
            (InstanceDerivation::Aggregate { function }, expr) => {
                super::measures::folds_constant(*function, self.lowering.constants_per_mark)
                    && literal(expr)
            }
            (InstanceDerivation::UserAggregate, Expr::Call(call)) => {
                call.function.as_ref().is_some_and(|f| {
                    matches!(f.name.as_str(), "MIN" | "MAX" | "AVG" | "ATTR" | "MEDIAN")
                }) && matches!(call.args.as_slice(), [arg] if literal(arg))
            }
            _ => false,
        }
    }

    /// Whether a sort of the view reads the constant axis: directly, through a calculation, or
    /// as what the addressing of the table calculation it sorts by is sorted by. The settings
    /// of a table calculation the panes draw are not read: [`Self::grain_sets`] refuses one over
    /// panes at different grains, and a total ignores the sort of its addressing.
    fn sort_reads_axis(&self, axis: &ColumnInstance, field: &NodeId) -> bool {
        let reads = |instance: Option<&NodeId>, id: Option<&NodeId>| {
            instance == Some(&axis.id)
                || id.is_some_and(|id| {
                    id == field
                        || self
                            .model
                            .field(id)
                            .and_then(|f| f.calc.as_ref())
                            .is_some_and(|c| c.dependencies.transitive.calcs.contains(field))
                })
        };
        self.ws
            .sorts
            .iter()
            .filter_map(|s| s.using.as_ref())
            .any(|id| {
                let by = self.model.instance(id);
                reads(Some(id), by.and_then(|i| i.field.as_ref()))
                    || by
                        .into_iter()
                        .flat_map(|i| &i.table_calcs)
                        .filter_map(|calc| calc.sort_using.as_ref())
                        .any(|s| reads(s.instance.as_ref(), s.field.as_ref()))
            })
    }

    /// Whether a pane of the set holds any field on its own marks card: a measure (a constant
    /// sum on the text card, null on a public attrition donut) or a parameter (on the detail
    /// card, null on a public healthcare donut).
    fn holds_on_cards(&self, set: &PaneSet) -> bool {
        self.ws
            .usages
            .iter()
            .any(|u| matches!(u.place, Place::Encoding { pane, .. } if set.panes.contains(&pane)))
    }

    /// Whether, in the views that show this worksheet, another worksheet computes `measure`
    /// at the empty grain under the same filters: Tableau answers the same query once for a
    /// dashboard and lists the result on the hole's row of a donut that does not draw it there
    /// (`view-shape.md`, "The empty grain"). A view is a dashboard with a zone for the worksheet,
    /// or its own tab, on which it has no such neighbour. The other worksheet is any worksheet on
    /// the dashboard whose level of detail is empty, that draws an instance of the same name
    /// from the same data source, and whose filters, and filter shelf, are the same in the
    /// same order (two filters in another order are another query, a public workbook).
    fn shared_at_empty_grain(&self, measure: &ColumnInstance) -> Shared {
        if self.options.deviation == Some(Deviation::EmptyGrainFillUnshared) {
            return Shared::Everywhere;
        }
        let visibility = &self.ws.visibility;
        let mut views: Vec<bool> = Vec::new();
        if visibility.tab {
            views.push(false);
        }
        for dashboard in &visibility.dashboards {
            views.push(self.model.worksheets.iter().any(|other| {
                other.id != self.ws.id
                    && other.visibility.dashboards.contains(dashboard)
                    && other.grain.complete
                    && other.grain.dimensions.is_empty()
                    && other.measures.iter().any(|id| {
                        self.model.instance(id).is_some_and(|i| {
                            i.datasource == measure.datasource && i.name == measure.name
                        })
                    })
                    && self.filters_key(self.ws) == self.filters_key(other)
                    && self.selected_alike(other)
            }));
        }
        if !views.is_empty() && views.iter().all(|shared| *shared) {
            Shared::Everywhere
        } else if views.iter().any(|shared| *shared) {
            Shared::Somewhere
        } else {
            Shared::Nowhere
        }
    }

    /// Whether `other` is filtered as this worksheet is by the action selections of the state:
    /// for each of this worksheet's action filters that keeps every row when saved and fewer
    /// in the state, `other` holds a filter the same actions set.
    fn selected_alike(&self, other: &WorksheetSemantics) -> bool {
        let actions_of = |ws: &WorksheetSemantics| -> Vec<&[NodeId]> {
            ws.filters
                .iter()
                .filter_map(|id| self.model.filter(id))
                .filter(|f| !f.drivers.actions.is_empty())
                .map(|f| f.drivers.actions.as_slice())
                .collect()
        };
        let theirs = actions_of(other);
        self.ws
            .filters
            .iter()
            .filter_map(|id| self.model.filter(id))
            .filter(|f| {
                !f.drivers.actions.is_empty()
                    && !keeps_every_row(&f.kind)
                    && compared_kind(f).is_none()
            })
            .all(|f| theirs.contains(&f.drivers.actions.as_slice()))
    }

    /// A worksheet's filters as another worksheet's can equal them, those in Tableau's query
    /// alone ([`compared_kind`]): each filter's field, the actions that set it, kind, context,
    /// hiding and stage, in order, and their order on its filter shelf, by reference. Two
    /// worksheets whose filters keep every row are the same query in any order (a public
    /// telecom donut); two that list the same two filters in another order are not (a public
    /// insurance donut).
    #[allow(clippy::type_complexity)]
    fn filters_key<'w>(
        &'w self,
        ws: &'w WorksheetSemantics,
    ) -> (
        Vec<(&'w rfm_ir::workbook::FieldRef, Option<&'w NodeId>)>,
        Vec<FilterKey<'w>>,
    ) {
        let filters: Vec<FilterKey<'w>> = ws
            .filters
            .iter()
            .filter_map(|id| self.model.filter(id))
            .filter_map(|f| Some((f, compared_kind(f)?)))
            .map(|(f, kind)| FilterKey {
                reference: &f.field.reference,
                field: f.field.field.as_ref(),
                actions: &f.drivers.actions,
                kind: without_instances(kind),
                context: f.context,
                hidden: f.hidden,
                stage: f.stage,
            })
            .collect();
        let shelf = ws
            .usages
            .iter()
            .filter(|u| matches!(u.place, Place::FilterShelf))
            .filter(|u| filters.iter().any(|f| *f.reference == u.field.reference))
            .map(|u| (&u.field.reference, u.field.field.as_ref()))
            .collect();
        (shelf, filters)
    }

    /// What Tableau was seen to list for a finer set's measure on the rows of a coarser set at
    /// the empty grain that holds no field on its cards: a count or a distinct count (on the
    /// instance, or a calculation that is one) filled where it sizes the wedges (the caller
    /// checks the channel); a quick table calculation, an average, an attribute
    /// and a ratio of aggregates empty; `None` for any other kind, not established (the caller
    /// leaves a sum that sizes the wedges empty).
    fn empty_grain_kind(&self, instance: &ColumnInstance) -> Option<EmptyGrain> {
        if instance.has_quick_table_calc() {
            return Some(EmptyGrain::Empty);
        }
        match &instance.derivation {
            InstanceDerivation::Aggregate { function } => match function {
                AggregateFunction::Count | AggregateFunction::CountD => Some(EmptyGrain::Filled),
                AggregateFunction::Avg | AggregateFunction::Attribute => Some(EmptyGrain::Empty),
                _ => None,
            },
            InstanceDerivation::UserAggregate => {
                let field = instance.field.as_ref().and_then(|f| self.model.field(f))?;
                let calc = field.calc.as_ref()?;
                let mut e = calc.expr.as_ref()?;
                while let Expr::Paren(p) = e {
                    e = &p.inner;
                }
                match e {
                    Expr::Call(call) => {
                        let f = call.function.as_ref()?;
                        if !f.aggregate || f.table_calculation {
                            return None;
                        }
                        match f.name.as_str() {
                            "COUNT" | "COUNTD" => Some(EmptyGrain::Filled),
                            "AVG" => Some(EmptyGrain::Empty),
                            _ => None,
                        }
                    }
                    Expr::Binary(bin)
                        if bin.op == BinaryOp::Div
                            && self.aggregates(&bin.left, calc)
                            && self.aggregates(&bin.right, calc) =>
                    {
                        Some(EmptyGrain::Empty)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Whether every dimension of `fine` beyond `coarse` reads the same field the same way as
    /// one of `coarse` (a discrete and a continuous copy of one field): the two sets then group
    /// the same rows, and the copy is null on the rows of the set that does not show it.
    fn copies_of(&self, fine: &BTreeSet<NodeId>, coarse: &BTreeSet<NodeId>) -> bool {
        let model = self.model;
        fine.difference(coarse).all(|id| {
            let Some(extra) = model.instance(id) else {
                return false;
            };
            coarse.iter().filter_map(|c| model.instance(c)).any(|c| {
                c.field.is_some() && c.field == extra.field && c.derivation == extra.derivation
            })
        })
    }

    /// [`Self::beyond_coarser`] for a pair of sets, unless a dimension the finer set adds is one
    /// a concatenation left out of a pane's grain (`apart`, [`Self::concatenated_dimension`]):
    /// no capture shows such a pair, so the kind rules keep it.
    fn beyond_coarser_unless_apart(
        &self,
        fine: &BTreeSet<NodeId>,
        coarse: &BTreeSet<NodeId>,
        apart: &BTreeSet<NodeId>,
    ) -> bool {
        fine.difference(coarse).all(|d| !apart.contains(d)) && self.beyond_coarser(fine, coarse)
    }

    /// Every dimension a concatenation leaves out of some pane's grain.
    fn apart_dimensions(&self) -> BTreeSet<NodeId> {
        let layers: Vec<_> = self.ws.grain.panes.iter().filter(|p| p.pane != 0).collect();
        self.concatenated_dimension(&layers)
            .into_values()
            .flatten()
            .collect()
    }

    /// Whether a dimension of `fine` beyond `coarse` reads something the dimensions of `coarse`
    /// do not: Measure Names, an aggregate or a level-of-detail expression, or a column none of
    /// them reads. Tableau then leaves every measure of the finer set empty on the coarser
    /// set's rows, whatever its kind and wherever the finer set draws it, even where the data
    /// gives each coarser row one finer row (`view-shape.md`, "A finer dimension the coarser
    /// pane does not read"). False when what any of the dimensions reads is not known, and
    /// when every dimension beyond `coarse` reads only columns `coarse` reads (a flag computed
    /// from the coarser pane's own date, where Tableau was seen to fill a sum).
    fn beyond_coarser(&self, fine: &BTreeSet<NodeId>, coarse: &BTreeSet<NodeId>) -> bool {
        let mut columns = BTreeSet::new();
        for id in coarse {
            match self.reads(id) {
                Reads::Columns(c) => columns.extend(c),
                Reads::Beyond | Reads::Unknown => return false,
            }
        }
        let mut beyond = false;
        for id in fine.difference(coarse) {
            match self.reads(id) {
                Reads::Beyond => beyond = true,
                Reads::Columns(c) => beyond |= !c.is_subset(&columns),
                Reads::Unknown => return false,
            }
        }
        beyond
    }

    /// What a dimension instance reads row by row (see [`Self::beyond_coarser`]).
    fn reads(&self, id: &NodeId) -> Reads {
        let Some(instance) = self.model.instance(id) else {
            return Reads::Unknown;
        };
        let Some(field) = instance.field.as_ref().and_then(|f| self.model.field(f)) else {
            return Reads::Unknown;
        };
        match instance.derivation {
            InstanceDerivation::None
            | InstanceDerivation::DatePart { .. }
            | InstanceDerivation::DateTrunc { .. }
            | InstanceDerivation::SetMembership => self.field_reads(field, 0),
            InstanceDerivation::UserAggregate | InstanceDerivation::Aggregate { .. } => {
                Reads::Beyond
            }
            InstanceDerivation::Unknown { .. } => Reads::Unknown,
        }
    }

    fn field_reads(&self, field: &Field, depth: usize) -> Reads {
        if depth > MAX_READS_DEPTH {
            return Reads::Unknown;
        }
        match field.kind {
            FieldKind::Physical => Reads::Columns(BTreeSet::from([field.id.clone()])),
            FieldKind::Parameter => Reads::Columns(BTreeSet::new()),
            FieldKind::MeasureNames => Reads::Beyond,
            FieldKind::Calculated => {
                let Some(calc) = field.calc.as_ref() else {
                    return Reads::Unknown;
                };
                if calc.status != rfm_ir::semantic::CalcStatus::Resolved {
                    return Reads::Unknown;
                }
                match calc.level {
                    Some(CalcLevel::RowLevel) if !calc.lod.in_closure => {
                        self.depends_reads(field, depth)
                    }
                    Some(
                        CalcLevel::RowLevel | CalcLevel::Aggregate | CalcLevel::AggregateWithLod,
                    ) => Reads::Beyond,
                    _ => Reads::Unknown,
                }
            }
            FieldKind::Bin | FieldKind::Group | FieldKind::Set | FieldKind::CombinedField
                if !field.depends_on.is_empty() =>
            {
                self.depends_reads(field, depth)
            }
            _ => Reads::Unknown,
        }
    }

    fn depends_reads(&self, field: &Field, depth: usize) -> Reads {
        let mut columns = BTreeSet::new();
        let mut beyond = false;
        for dep in &field.depends_on {
            let Some(f) = self.model.field(dep) else {
                return Reads::Unknown;
            };
            match self.field_reads(f, depth + 1) {
                Reads::Columns(c) => columns.extend(c),
                Reads::Beyond => beyond = true,
                Reads::Unknown => return Reads::Unknown,
            }
        }
        if beyond {
            Reads::Beyond
        } else {
            Reads::Columns(columns)
        }
    }

    /// Whether a measure instance is of a kind Tableau leaves empty on a coarser pane's rows:
    /// a quick table calculation, an average, a distinct count or an attribute, or a
    /// calculation that is one of those, a ratio of aggregates, or a conditional whose every
    /// result is one of those. Behind the maps switch, also a layer's `COLLECT` (its point or
    /// geometry): Tableau lists each layer's point on that layer's rows only, the finer layer's
    /// point empty on a coarser layer's rows (two captured public workbooks, nine layered
    /// sheets). Only points are evidenced; a spatial file's geometry is taken alike, unseen. The
    /// column is never compared (G1 leaves spatial columns out); the rule only lets the layers
    /// plan at their own grains. A coarser layer at the empty grain with nothing on its cards
    /// takes the empty-grain rule, which this does not change.
    fn unfilled(&self, instance: &ColumnInstance) -> bool {
        if instance.has_quick_table_calc() {
            return true;
        }
        match &instance.derivation {
            InstanceDerivation::Aggregate {
                function: AggregateFunction::Collect,
            } => self.lowering.maps,
            InstanceDerivation::Aggregate { function } => matches!(
                function,
                AggregateFunction::Avg | AggregateFunction::CountD | AggregateFunction::Attribute
            ),
            InstanceDerivation::UserAggregate => {
                let field = instance.field.as_ref().and_then(|f| self.model.field(f));
                field.is_some_and(|f| self.unfilled_calc(f, 0))
            }
            _ => false,
        }
    }

    fn unfilled_calc(&self, field: &Field, depth: usize) -> bool {
        let Some(calc) = field.calc.as_ref() else {
            return false;
        };
        calc.expr
            .as_ref()
            .is_some_and(|e| self.unfilled_expr(e, calc, depth))
    }

    fn unfilled_expr(&self, e: &Expr, calc: &Calc, depth: usize) -> bool {
        const DEPTH: usize = 16;
        if depth > DEPTH {
            return false;
        }
        match e {
            Expr::Paren(p) => self.unfilled_expr(&p.inner, calc, depth),
            Expr::Null(_) => true,
            Expr::Call(call) => call.function.as_ref().is_some_and(|f| {
                f.aggregate
                    && !f.table_calculation
                    && matches!(f.name.as_str(), "AVG" | "COUNTD" | "ATTR")
            }),
            Expr::Field(r) => self.unfilled_reference(r.span, calc, depth),
            Expr::Qualified(r) => self.unfilled_reference(r.span, calc, depth),
            Expr::Binary(bin) if bin.op == BinaryOp::Div => {
                self.aggregates(&bin.left, calc) && self.aggregates(&bin.right, calc)
            }
            Expr::If(i) => {
                i.branches
                    .iter()
                    .all(|b| self.unfilled_expr(&b.then, calc, depth + 1))
                    && i.otherwise
                        .as_ref()
                        .is_none_or(|o| self.unfilled_expr(o, calc, depth + 1))
            }
            _ => false,
        }
    }

    fn unfilled_reference(&self, span: Span, calc: &Calc, depth: usize) -> bool {
        self.referenced(span, calc)
            .is_some_and(|f| self.unfilled_calc(f, depth + 1))
    }

    /// Whether an expression is an aggregate: an aggregate call, or a reference to a
    /// calculation that aggregates, through parentheses.
    fn aggregates(&self, e: &Expr, calc: &Calc) -> bool {
        match e {
            Expr::Paren(p) => self.aggregates(&p.inner, calc),
            Expr::Call(call) => call
                .function
                .as_ref()
                .is_some_and(|f| f.aggregate && !f.table_calculation),
            Expr::Field(FieldRef { span, .. }) | Expr::Qualified(QualifiedRef { span, .. }) => self
                .referenced(*span, calc)
                .and_then(|f| f.calc.as_ref())
                .is_some_and(|c| {
                    matches!(
                        c.level,
                        Some(CalcLevel::Aggregate | CalcLevel::AggregateWithLod)
                    )
                }),
            _ => false,
        }
    }

    fn referenced(&self, span: Span, calc: &Calc) -> Option<&'a Field> {
        let target = calc.references.iter().find(|r| r.span == span)?;
        self.model.field(target.target.as_ref()?)
    }

    /// Whether a measure instance's aggregation is a sum: `SUM` on the instance, or a
    /// calculation whose expression is a `SUM` call.
    fn sums(&self, instance: &ColumnInstance) -> bool {
        match &instance.derivation {
            InstanceDerivation::Aggregate { function } => *function == AggregateFunction::Sum,
            InstanceDerivation::UserAggregate => instance
                .field
                .as_ref()
                .and_then(|f| self.model.field(f))
                .and_then(|f| f.calc.as_ref())
                .and_then(|c| c.expr.as_ref())
                .is_some_and(|mut e| {
                    while let Expr::Paren(p) = e {
                        e = &p.inner;
                    }
                    matches!(e, Expr::Call(call) if call.function.as_ref().is_some_and(|f| f.aggregate && f.name == "SUM"))
                }),
            _ => false,
        }
    }

    /// A dimension of the view's grain that one layer draws as its axis while another layer
    /// draws another field of the same shelf as its axis, a measure or a dimension, and holds
    /// the dimension on no axis and no marks card: the shelf concatenates the two (`a + b`,
    /// folded into a dual axis or not). Tableau draws each operand in its own pane, and the
    /// other pane's level of detail does not hold the dimension. Two public views show it, G1
    /// against Tableau: a KPI card's measure pane has one row with the dimension null, where a
    /// query grouped by it gives one row per member; a Gantt of a start date and an end date,
    /// each its own layer's axis, lists every mark once per axis with the other date null,
    /// where one grain grouped by both matches no row. The resolver gives every pane every
    /// shelf field, so the planner cannot tell those grains apart. A field shared by every pane
    /// (measures concatenated on the other shelf) is not this case: each pane draws it, or
    /// none records it as an axis.
    fn concatenated_dimension(&self, layers: &[&PaneGrain]) -> BTreeMap<usize, BTreeSet<NodeId>> {
        let ws = self.ws;
        let at = |pred: &dyn Fn(&Place) -> bool| {
            ws.usages
                .iter()
                .filter(|u| pred(&u.place))
                .filter_map(|u| u.field.instance.clone())
                .collect::<BTreeSet<NodeId>>()
        };
        let rows = at(&|p| matches!(p, Place::Rows));
        let columns = at(&|p| matches!(p, Place::Columns));
        let axes = |k: usize| at(&|p| matches!(p, Place::Axis { pane } if *pane == k));
        let cards = |k: usize| at(&|p| matches!(p, Place::Encoding { pane, .. } if *pane == k));
        let mut apart: BTreeMap<usize, BTreeSet<NodeId>> = BTreeMap::new();
        for own in layers {
            for id in axes(own.pane) {
                if !ws.grain.dimensions.contains(&id) {
                    continue;
                }
                let shelf = if columns.contains(&id) {
                    &columns
                } else if rows.contains(&id) {
                    &rows
                } else {
                    continue;
                };
                for other in layers.iter().filter(|p| p.pane != own.pane) {
                    let theirs = axes(other.pane);
                    if !theirs.contains(&id)
                        && !cards(other.pane).contains(&id)
                        && theirs.iter().any(|a| shelf.contains(a))
                    {
                        apart.entry(other.pane).or_default().insert(id.clone());
                    }
                }
            }
        }
        apart
    }

    /// Whether two groups of layers (panes, by index) compute their values apart, so that
    /// layers grouping by the same dimensions are not copies of one grain: each lists its own
    /// rows and is its own set, its values computed for it
    /// ([`GrainSet::computed_by`](rfm_ir::plan::GrainSet)). Layers are copies only where what
    /// computes their values agrees. The one value known before planning to be computed per
    /// layer is the point that places a layer's marks ([`Self::layer_points`], behind the maps
    /// switch): Tableau lists each layer's marks at its own point, one row per mark of each
    /// layer, a layer with no dimension being one mark. The deviation `layer-points-shared`
    /// takes every layer as computed alike.
    fn computed_apart(&self, a: &[usize], b: &[usize]) -> bool {
        self.options.deviation != Some(Deviation::LayerPointsShared)
            && self.layer_points(a) != self.layer_points(b)
    }

    /// [`Self::pane_grains`] before the check of measures on coarser panes.
    fn pane_sets(&mut self, sorted_literal: &mut Option<NodeId>) -> Option<Vec<PaneSet>> {
        let ws = self.ws;
        let model = self.model;
        let full: BTreeSet<&NodeId> = ws.grain.dimensions.iter().collect();
        let same = ws
            .grain
            .panes
            .iter()
            .all(|p| p.dimensions.iter().collect::<BTreeSet<_>>() == full);
        let is_values = |id: &NodeId| {
            model.instance(id).is_some_and(|i| {
                i.field
                    .as_ref()
                    .and_then(|f| model.field(f))
                    .is_some_and(|f| f.kind == FieldKind::MeasureValues)
            })
        };
        let is_measure = |id: &NodeId| {
            model
                .instance(id)
                .is_some_and(|i| i.role == ViewRole::Measure && !is_values(id))
        };
        let instances_at = |pred: &dyn Fn(&Place) -> bool, keep: &dyn Fn(&NodeId) -> bool| {
            ws.usages
                .iter()
                .filter(|u| pred(&u.place))
                .filter_map(|u| u.field.instance.clone())
                .filter(|id| keep(id))
                .collect::<BTreeSet<NodeId>>()
        };
        let measures_at = |pred: &dyn Fn(&Place) -> bool| instances_at(pred, &is_measure);
        let axes = measures_at(&|p| matches!(p, Place::Axis { .. }));
        let shared: BTreeSet<NodeId> = measures_at(&|p| matches!(p, Place::Rows | Place::Columns))
            .into_iter()
            .filter(|id| !axes.contains(id))
            .collect();
        let value_axes = instances_at(&|p| matches!(p, Place::Axis { .. }), &is_values);
        let shared_values: BTreeSet<NodeId> =
            instances_at(&|p| matches!(p, Place::Rows | Place::Columns), &is_values)
                .into_iter()
                .filter(|id| !value_axes.contains(id))
                .collect();
        let layers: Vec<_> = ws.grain.panes.iter().filter(|p| p.pane != 0).collect();
        let axis_of = |k: usize| measures_at(&|p| matches!(p, Place::Axis { pane } if *pane == k));
        let apart = self.concatenated_dimension(&layers);
        let names_or_values = ws.usages.iter().any(|u| {
            u.field
                .instance
                .as_ref()
                .and_then(|id| model.instance(id))
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .is_some_and(|f| {
                    matches!(f.kind, FieldKind::MeasureNames | FieldKind::MeasureValues)
                })
        });
        if let Some(id) = apart.values().flatten().next().filter(|_| names_or_values) {
            self.block(
                b::PANE_GRAINS.raise(),
                Some(id),
                "a dimension on one axis of a concatenation (`a + b` on a shelf) is not in the other \
                 panes' level of detail, and such panes beside Measure Names or Measure Values are \
                 not planned",
            );
            return None;
        }
        // Each operand of a concatenation is in its own pane's level of detail only: the other
        // panes are at their own grains, and the union of grains lists each mark once per axis.
        let same = same && apart.is_empty();
        let repeated = axes.iter().find(|id| {
            layers
                .iter()
                .filter(|p| axis_of(p.pane).contains(*id))
                .count()
                > 1
        });
        let pane0_card_empty = !ws
            .usages
            .iter()
            .any(|u| matches!(u.place, Place::Encoding { pane: 0, .. }));
        if !same
            && ws.grain.folded
            && pane0_card_empty
            && layers.len() >= 2
            && repeated.is_some()
            && layers
                .iter()
                .all(|p| p.dimensions.iter().collect::<BTreeSet<_>>() == full)
            && matches!(
                self.listing(
                    &layers,
                    &axis_of,
                    repeated,
                    ListingContext::AboveCoarserPane
                ),
                Listing::PerLayer
            )
        {
            return self.layer_listing(
                &layers,
                &axis_of,
                repeated.cloned(),
                ListingContext::AboveCoarserPane,
            );
        }
        if same {
            if let Some(names) = self.names_without_values() {
                let places = self.names_places();
                if layers.is_empty() {
                    return self.single_layer(&names);
                }
                if places.cards.contains(&0)
                    || layers.iter().all(|p| places.cards.contains(&p.pane))
                    || self.options.deviation == Some(Deviation::UnnamedLayersNamed)
                {
                    return self.name_layers(&names);
                }
                return self.mixed_layers(&layers, &axis_of, &places, &names, None);
            } else if let Some((names, values, pane)) = self.values_layer(&layers, &value_axes) {
                let places = self.names_places();
                return self.mixed_layers(
                    &layers,
                    &axis_of,
                    &places,
                    &names,
                    Some((&values, pane)),
                );
            }
            if layers.len() < 2 {
                return None;
            }
            // Layers that compute their values apart are not copies: each is its own set, as
            // panes at different grains are (below).
            if !layers
                .windows(2)
                .any(|w| self.computed_apart(&[w[0].pane], &[w[1].pane]))
            {
                return self.layer_listing(
                    &layers,
                    &axis_of,
                    repeated.cloned(),
                    ListingContext::SameLayerGrain,
                );
            }
        } else if self.options.deviation == Some(Deviation::PanesAtViewGrain) {
            return None;
        }
        let layer_dimensions: Vec<BTreeSet<NodeId>> = layers
            .iter()
            .map(|pane| {
                pane.dimensions
                    .iter()
                    .filter(|d| !apart.get(&pane.pane).is_some_and(|s| s.contains(*d)))
                    .cloned()
                    .collect()
            })
            .collect();
        // A coarser pane 0 or computations that run apart can reach this union even when
        // every drawn layer has the same effective dimensions.
        let context = if layer_dimensions.windows(2).all(|pair| pair[0] == pair[1]) {
            ListingContext::SameLayerGrain
        } else {
            ListingContext::MixedLayerGrains
        };
        let mut sets: Vec<PaneSet> = Vec::new();
        for (pane, dimensions) in layers.iter().zip(layer_dimensions) {
            let k = pane.pane;
            let mut measures = measures_at(&|p| match p {
                Place::Axis { pane } | Place::Encoding { pane, .. } => *pane == k,
                _ => false,
            });
            measures.extend(shared.iter().cloned());
            // Measure Values drawn by the pane, or on a shelf and no pane's axis (every pane
            // draws it): its members are drawn at the pane's grain.
            measures.extend(instances_at(
                &|p| match p {
                    Place::Axis { pane } | Place::Encoding { pane, .. } => *pane == k,
                    _ => false,
                },
                &is_values,
            ));
            measures.extend(shared_values.iter().cloned());
            match sets
                .iter_mut()
                .find(|s| s.dimensions == dimensions && !self.computed_apart(&s.panes, &[k]))
            {
                Some(s) => {
                    // Layers merged at one grain (also when they draw the same axis measure: in a
                    // view whose panes are at different grains Tableau lists each mark once); of
                    // a dual axis, only in the arrangements Tableau has been seen to list once.
                    if ws.grain.folded {
                        let group: Vec<&PaneGrain> = layers
                            .iter()
                            .copied()
                            .filter(|p| p.pane == k || s.panes.contains(&p.pane))
                            .collect();
                        let reason = match self.listing(&group, &axis_of, None, context) {
                            Listing::Once => None,
                            Listing::PerLayer => Some(
                                "layers of a dual axis at one grain, in a view whose panes are \
                                 at different grains, are listed once per layer",
                            ),
                            Listing::Unknown(reason) | Listing::Refused(reason) => Some(reason),
                        };
                        if let Some(reason) = reason {
                            let node = axis_of(k).pop_first();
                            self.block(b::LAYER_COPIES.raise(), node.as_ref(), reason);
                            return None;
                        }
                    }
                    s.measures.extend(measures);
                    s.panes.push(k);
                }
                None => sets.push(PaneSet {
                    dimensions,
                    measures,
                    panes: vec![k],
                    name: None,
                    values: false,
                }),
            }
        }
        let drawn = |id: &NodeId| sets.iter().any(|s| s.dimensions.contains(id));
        if let Some(id) = ws.grain.dimensions.iter().find(|id| !drawn(id)) {
            self.block(
                b::PANE_GRAINS.raise(),
                Some(id),
                "a dimension is used only on the marks card for all panes",
            );
            return None;
        }
        // A member of Measure Values (a measure in a Measure Names filter) is drawn wherever
        // Measure Values is; the unpivot checks its membership.
        let draws_values = sets.iter().any(|s| s.measures.iter().any(&is_values));
        let member = |id: &NodeId| {
            draws_values
                && ws.usages.iter().any(|u| {
                    u.field.instance.as_ref() == Some(id)
                        && matches!(&u.place, Place::Filter { filter } if model
                            .filter(filter)
                            .and_then(|f| f.field.field.as_ref())
                            .and_then(|f| model.field(f))
                            .is_some_and(|f| f.kind == FieldKind::MeasureNames))
                })
        };
        let drawn = |id: &NodeId| sets.iter().any(|s| s.measures.contains(id)) || member(id);
        if let Some(id) = ws.measures.iter().find(|id| !drawn(id)) {
            self.block(
                b::PANE_GRAINS.raise(),
                Some(id),
                "a measure is used only on the marks card for all panes",
            );
            return None;
        }
        if sets.len() < 2 {
            return None;
        }
        // A measure the view sorts by and no pane draws is listed, when it is listed at all
        // ([`Self::sort_measure_listed_across`]), on the rows of every set without Measure
        // Names, at that set's own grain, and null on the rows of a set with Measure Names.
        // A varying measure drawn by only some panes is null on another set's rows only if
        // every drawing set reads something that set does not. Otherwise it is refused.
        // A partly drawn constant (rule M1) is refused even when the null rule would apply.
        let sorted_by = measures_at(&|p| matches!(p, Place::Sort { .. }));
        // Grains that differ because of a concatenation are not in the captures that settle
        // the sort across grains: there the sort keeps the refusal it had.
        if !apart.is_empty()
            && let Some(id) = sorted_by
                .iter()
                .find(|id| !sets.iter().all(|s| s.measures.contains(*id)))
        {
            self.block(
                b::PANE_GRAINS.raise(),
                Some(id),
                "the view sorts by a measure some of its panes at other grains do not draw; \
                 Tableau lists it on those panes' rows too, at a grain not established",
            );
            return None;
        }
        let listed = self.sort_measures && self.sort_measure_listed_across(&sets);
        // A set draws a member of Measure Values where it draws Measure Values.
        let draws = |s: &PaneSet, id: &NodeId| {
            s.measures.contains(id) || (s.measures.iter().any(&is_values) && member(id))
        };
        for id in &sorted_by {
            if sets.iter().all(|s| draws(s, id)) {
                continue;
            }
            let drawers: Vec<&PaneSet> = sets.iter().filter(|s| draws(s, id)).collect();
            if drawers.is_empty() {
                if listed && self.options.deviation != Some(Deviation::SortMeasureUnfilled) {
                    for s in sets.iter_mut().filter(|s| !self.names_in(s)) {
                        s.measures.insert(id.clone());
                    }
                }
                continue;
            }
            let finer = sets.iter().any(|s| {
                !draws(s, id)
                    && drawers.iter().any(|d| {
                        d.dimensions.len() < s.dimensions.len()
                            && d.dimensions.is_subset(&s.dimensions)
                    })
            });
            if finer {
                self.block(
                    b::PANE_GRAINS.raise(),
                    Some(id),
                    "the view sorts by a measure a pane draws, and a pane at a finer grain does \
                     not: whether Tableau lists it on the finer pane's rows is not established",
                );
                return None;
            }
            // Null was seen only where a drawing set reads something the other set does not.
            // Sets whose differing dimensions read only columns the other reads (constants, say)
            // group the same rows, and Tableau was once seen to fill the measure there.
            let reads_as_fine = sets.iter().any(|s| {
                !draws(s, id)
                    && drawers
                        .iter()
                        .any(|d| !self.beyond_coarser(&d.dimensions, &s.dimensions))
            });
            if reads_as_fine {
                self.block(
                    b::PANE_GRAINS.raise(),
                    Some(id),
                    "the view sorts by a measure a pane draws, and a pane that does not draw it \
                     reads every column the drawing pane's dimensions read: whether Tableau \
                     lists it on that pane's rows is not established",
                );
                return None;
            }
            if self.is_folded_literal_aggregate(id) {
                sorted_literal.get_or_insert_with(|| id.clone());
            }
        }
        if self.options.deviation == Some(Deviation::FinerMeasureFilled) {
            let apart: BTreeSet<NodeId> = apart.values().flatten().cloned().collect();
            let mut fills = Vec::new();
            for (i, coarse) in sets.iter().enumerate() {
                for fine in sets.iter() {
                    if !coarse.dimensions.is_empty()
                        && coarse.dimensions.len() < fine.dimensions.len()
                        && coarse.dimensions.is_subset(&fine.dimensions)
                        && self.beyond_coarser_unless_apart(
                            &fine.dimensions,
                            &coarse.dimensions,
                            &apart,
                        )
                    {
                        fills.extend(fine.measures.iter().map(|m| (i, m.clone())));
                    }
                }
            }
            for (i, m) in fills {
                sets[i].measures.insert(m);
            }
        }
        sets.sort_by(|a, b| a.dimensions.cmp(&b.dimensions));
        Some(sets)
    }

    /// The fields that split or size a pane's marks: its encodings but text and tooltip.
    fn split_by(&self, pane: usize) -> BTreeSet<(EncodingChannel, NodeId)> {
        self.ws
            .usages
            .iter()
            .filter_map(|u| match &u.place {
                Place::Encoding { pane: p, channel }
                    if *p == pane
                        && !matches!(channel, EncodingChannel::Text | EncodingChannel::Tooltip) =>
                {
                    u.field.instance.clone().map(|id| (channel.clone(), id))
                }
                _ => None,
            })
            .collect()
    }

    /// Whether every layer draws the same mark, of a type the workbook names, split and sized
    /// alike.
    fn layers_alike(&self, layers: &[&PaneGrain]) -> bool {
        layers.first().is_some_and(|f| {
            matches!(&f.mark, Some(m) if !matches!(m, MarkClass::Automatic | MarkClass::Unknown(_)))
                && layers
                    .iter()
                    .all(|p| p.mark == f.mark && self.split_by(p.pane) == self.split_by(f.pane))
        })
    }

    fn discrete_card_aggregates(&self, pane: usize) -> BTreeSet<NodeId> {
        self.ws
            .usages
            .iter()
            .filter(|u| matches!(u.place, Place::Encoding { pane: p, .. } if p == pane))
            .filter_map(|u| u.field.instance.as_ref())
            .filter(|id| {
                self.model
                    .instance(id)
                    .is_some_and(|i| i.role == ViewRole::Measure && i.continuous == Some(false))
            })
            .cloned()
            .collect()
    }

    fn folds_line_and_symbols(first: &PaneGrain, second: &PaneGrain) -> bool {
        matches!(
            (&first.mark, &second.mark),
            (
                Some(MarkClass::Line),
                Some(MarkClass::Circle | MarkClass::Shape)
            ) | (
                Some(MarkClass::Circle | MarkClass::Shape),
                Some(MarkClass::Line)
            )
        )
    }

    fn line_and_symbols_under_header(
        &self,
        layers: &[&PaneGrain],
        is_axis: impl Fn(&NodeId) -> bool,
    ) -> bool {
        if !matches!(layers, [a, b] if Self::folds_line_and_symbols(a, b)) {
            return false;
        }
        let on_shelf = |shelf| {
            self.ws
                .usages
                .iter()
                .filter(move |u| u.place == shelf)
                .filter_map(|u| u.field.instance.as_ref())
        };
        let opposite = match (
            on_shelf(Place::Rows).any(&is_axis),
            on_shelf(Place::Columns).any(&is_axis),
        ) {
            (true, false) => Place::Columns,
            (false, true) => Place::Rows,
            _ => return false,
        };
        let is_header = |i: &ColumnInstance| i.continuous == Some(false);
        let is_header_id = |id| {
            self.model
                .instance(id)
                .is_some_and(|i| i.role == ViewRole::Dimension && is_header(i))
        };
        on_shelf(opposite).any(is_header_id)
            && on_shelf(Place::Rows)
                .chain(on_shelf(Place::Columns))
                .filter(|id| !is_axis(id))
                .filter_map(|id| self.model.instance(id))
                .all(|i| {
                    (i.role != ViewRole::Dimension || i.continuous != Some(true))
                        && match i.derivation {
                            InstanceDerivation::DatePart { .. } => is_header(i),
                            InstanceDerivation::DateTrunc { .. } => false,
                            _ => true,
                        }
                })
    }

    fn quick_percent_axis(&self, id: &NodeId) -> bool {
        self.model.instance(id).is_some_and(|i| {
            i.table_calcs
                .iter()
                .any(|c| c.quick == Some(TableCalcType::PctTotal))
        })
    }

    /// How Tableau lists the marks of a view whose layers (two or more) are all at its grain:
    /// once (`None`, the layers share their rows), or once per layer (one set per layer, each
    /// with every measure: a copy is a whole row). `repeated` is an axis measure several layers
    /// draw.
    ///
    /// Layered views that look alike to the planner are listed both ways by Tableau, and no
    /// feature of the workbook found so far decides it (`view-shape.md`, "Layers at one grain").
    /// So only the arrangements Tableau has been seen to list are planned, each as it was seen,
    /// and every other blocks. A header is a discrete field on a shelf; a continuous dimension is
    /// one on a shelf that is not itself a layer's axis.
    /// - Measures side by side (concatenated on a shelf, not folded into a dual axis): once.
    /// - No dimension on either shelf: once, unless the shelves hold only the layers' axes, two
    ///   different measures, and the marks cards hold dimensions on a channel other than detail
    ///   (a donut), which blocks; a donut whose layers draw the same mark, split and sized by the
    ///   same fields, is once.
    /// - A dual axis of one measure:
    ///   - no dimension on the marks cards, a header and a continuous dimension: once per layer;
    ///   - a header without a continuous dimension, card dimensions only on colour (or none):
    ///     once if the cards pass their aggregate check, except a folded line with circles or
    ///     shapes under a raw or date-part header opposite its repeated axis;
    ///   - no header, dimensions on the marks cards only on colour, a continuous date: once,
    ///     unless the measure is a table calculation, which blocks;
    ///   - no header, dimensions on detail, a continuous dimension that is not a date and none
    ///     that is: once.
    /// - A dual axis of different measures, each layer drawing one, with a header and continuous
    ///   dimensions: once, except that at the view's grain the continuous dimensions must
    ///   be date truncations.
    /// - A dual axis of different measures, each layer drawing one, with no header, continuous
    ///   date truncations the only continuous dimensions, and dimensions on the marks cards only
    ///   on detail (or none): once.
    ///
    /// Quick percent of total on either axis of a two-layer fold of different measures makes a
    /// once-listing uncertain without replacing an existing refusal or per-layer answer.
    /// `shared_fold_listing` checks another bounded arrangement only when the older arms
    /// have no established listing or specific refusal.
    ///
    /// A dual axis of two dimensions, each its own layer's axis, does not reach here: it is
    /// refused before (`concatenated_dimension`), since Tableau lists it once per axis.
    fn listing(
        &self,
        layers: &[&PaneGrain],
        axis_of: &dyn Fn(usize) -> BTreeSet<NodeId>,
        repeated: Option<&NodeId>,
        context: ListingContext,
    ) -> Listing {
        let ws = self.ws;
        let model = self.model;
        let repeated_table_calc = repeated.is_some_and(|id| self.table_calc_measure(id));
        let repeated = repeated.is_some();
        let axes: BTreeSet<NodeId> = layers.iter().flat_map(|p| axis_of(p.pane)).collect();
        let percent_axis = ws.grain.folded
            && layers.len() == 2
            && axes.len() == 2
            && layers.iter().all(|p| axis_of(p.pane).len() == 1)
            && axes.iter().any(|id| self.quick_percent_axis(id));
        let on_shelves: Vec<&ColumnInstance> = ws
            .usages
            .iter()
            .filter(|u| matches!(u.place, Place::Rows | Place::Columns))
            .filter_map(|u| u.field.instance.as_ref())
            .filter(|id| !axes.contains(*id))
            .filter_map(|id| model.instance(id))
            .collect();
        let dimensions: Vec<&ColumnInstance> = on_shelves
            .iter()
            .copied()
            .filter(|i| i.role == ViewRole::Dimension)
            .collect();
        let header = on_shelves.iter().any(|i| i.continuous == Some(false));
        let is_date = |i: &ColumnInstance| {
            matches!(
                i.derivation,
                InstanceDerivation::DatePart { .. } | InstanceDerivation::DateTrunc { .. }
            )
        };
        let continuous: Vec<&ColumnInstance> = dimensions
            .iter()
            .copied()
            .filter(|i| i.continuous == Some(true))
            .collect();
        let continuous_date = continuous.iter().any(|i| is_date(i));
        let continuous_other = continuous.iter().any(|i| !is_date(i));
        let cards: BTreeSet<EncodingChannel> = ws
            .usages
            .iter()
            .filter_map(|u| match &u.place {
                Place::Encoding { channel, .. } => u
                    .field
                    .instance
                    .as_ref()
                    .and_then(|id| model.instance(id))
                    .filter(|i| i.role == ViewRole::Dimension)
                    .map(|_| channel.clone()),
                _ => None,
            })
            .collect();
        let shelf_dimensions = ws
            .usages
            .iter()
            .filter(|u| matches!(u.place, Place::Rows | Place::Columns))
            .filter_map(|u| u.field.instance.as_ref().and_then(|id| model.instance(id)))
            .any(|i| i.role == ViewRole::Dimension);
        let first = layers.first().map(|p| axis_of(p.pane)).unwrap_or_default();
        let one_axis = layers.iter().all(|p| axis_of(p.pane) == first);
        let names_or_values = ws.usages.iter().any(|u| {
            u.field
                .instance
                .as_ref()
                .and_then(|id| model.instance(id))
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .is_some_and(|f| {
                    matches!(f.kind, FieldKind::MeasureNames | FieldKind::MeasureValues)
                })
        });
        let drawn = |pane: usize| self.split_by(pane);
        // These older arms keep the subset check. The per-layer evidence in R8 has
        // a later-card aggregate and no first-card aggregate, not two different aggregates.
        let cards_alike = layers.first().is_some_and(|f| {
            let first = self.discrete_card_aggregates(f.pane);
            layers
                .iter()
                .skip(1)
                .all(|p| self.discrete_card_aggregates(p.pane).is_subset(&first))
        });
        let alike = self.layers_alike(layers);
        if matches!(context, ListingContext::AboveCoarserPane) {
            // Pane 0 draws nothing on its marks card and is coarser than the layers, which are
            // all at one grain: a measure every layer draws on its axis, under a header, with no
            // continuous dimension and dimensions on the layers' cards, is listed once per layer.
            return if repeated
                && one_axis
                && header
                && continuous.is_empty()
                && !cards.is_empty()
                && !names_or_values
            {
                Listing::PerLayer
            } else {
                Listing::Unknown("")
            };
        }
        let listing = if !ws.grain.folded
            || (!shelf_dimensions
                && (cards.is_empty()
                    || !on_shelves.is_empty()
                    || (repeated && one_axis)
                    || cards.iter().all(|c| *c == EncodingChannel::Lod)
                    || alike))
        {
            Listing::Once
        } else if !shelf_dimensions {
            // A donut: the shelves hold only the layers' axes, two different measures, and the
            // marks are split on the cards by more than their detail. Tableau lists a public one
            // once per layer; the single totals it lists once have no dimension at all, a
            // scatter plot (another measure on the other shelf) once, a dual axis of one measure
            // twice over, split on the cards, once (a public workbook, five worksheets), and two
            // different measures with a dimension on detail only once (another, four), and two
            // layers of one mark split and sized alike once (another, two).
            Listing::Refused(
                "a dual axis with no dimension on its shelves splits its marks by dimensions on \
                 the marks cards; Tableau lists such a view once per layer in a public workbook \
                 and has not been seen to list one once",
            )
        } else if repeated {
            if !one_axis {
                Listing::Unknown(
                    "a dual axis draws this measure on several layers beside other axis \
                     measures; whether Tableau lists each mark once or once per layer is not \
                     established for it",
                )
            } else if cards.is_empty() && header && !continuous.is_empty() {
                Listing::PerLayer
            } else if header
                && continuous.is_empty()
                && cards_alike
                && cards.iter().all(|c| *c == EncodingChannel::Color)
            {
                // A header, no continuous dimension, dimensions on the cards only on colour (or
                // none), and no later layer's card holds a discrete aggregate the first layer's
                // lacks: once.
                if matches!(context, ListingContext::SameLayerGrain)
                    && axes.len() == 1
                    && !names_or_values
                    && self.line_and_symbols_under_header(layers, |id| axes.contains(id))
                {
                    if on_shelves
                        .iter()
                        .any(|i| matches!(i.derivation, InstanceDerivation::DatePart { .. }))
                    {
                        Listing::Refused(
                            "a dual axis folds a line with circles or shapes beside a discrete \
                             date-part header; whether Tableau lists each mark once or once per \
                             layer is not established",
                        )
                    } else {
                        Listing::Refused(RAW_LINE_AND_SYMBOLS_REFUSAL)
                    }
                } else {
                    Listing::Once
                }
            } else if !header && !continuous.is_empty() && cards.is_empty() && cards_alike {
                // No header, a continuous dimension, no dimension on the cards, and no later
                // layer's card holds a discrete aggregate the first layer's lacks: once.
                Listing::Once
            } else if !header
                && !cards.is_empty()
                && cards.iter().all(|c| *c == EncodingChannel::Color)
                && continuous_date
                && repeated_table_calc
            {
                // Seen listed once with an aggregate on both axes (Automatic, Automatic and
                // Circle marks), and once per layer with a table calculation over the same
                // arrangement and the same marks. The measure, the date part and the colour
                // field differ between the two views; one view each way does not establish which
                // decides, so the narrow condition (a table calculation) blocks.
                Listing::Unknown(
                    "a dual axis draws a table calculation on every layer over a continuous \
                     date, coloured by a dimension; whether Tableau lists each mark once or once \
                     per layer is not established when the repeated measure is a table \
                     calculation",
                )
            } else if !header
                && ((!cards.is_empty()
                    && cards.iter().all(|c| *c == EncodingChannel::Color)
                    && continuous_date)
                    // Or the level of detail on the cards, over a continuous axis that is not a
                    // date.
                    || (cards.contains(&EncodingChannel::Lod)
                        && continuous_other
                        && !continuous_date))
            {
                Listing::Once
            } else {
                Listing::Unknown(
                    "a dual axis draws this measure on every layer, in an arrangement Tableau has \
                     not been seen to list; views like it are listed once by Tableau in some \
                     workbooks and once per layer in others",
                )
            }
        } else if layers.iter().all(|p| !axis_of(p.pane).is_empty())
            && header
            && !continuous.is_empty()
        {
            if matches!(context, ListingContext::MixedLayerGrains)
                || continuous
                    .iter()
                    .all(|i| matches!(i.derivation, InstanceDerivation::DateTrunc { .. }))
            {
                Listing::Once
            } else {
                Listing::Refused(
                    "a dual axis of different measures has a header beside a continuous \
                     dimension that is not a continuous date truncation; whether Tableau lists \
                     each mark once or once per layer is not established",
                )
            }
        } else if layers.iter().all(|p| !axis_of(p.pane).is_empty())
            && !header
            && !continuous.is_empty()
            && continuous
                .iter()
                .all(|i| matches!(i.derivation, InstanceDerivation::DateTrunc { .. }))
            && cards.iter().all(|c| *c == EncodingChannel::Lod)
        {
            // No header, a continuous date truncation the only continuous dimension, dimensions
            // on the cards only on detail. Listed once when the layers draw alike, whatever their
            // marks (Automatic on every layer, a line beside a circle, a line beside an area: three
            // public workbooks), and when Automatic layers differ by a measure that is no layer's
            // own axis (one coloured by another measure: one). Listed once per layer when named
            // marks differ by a layer drawing its own axis measure on its card (an area beside a
            // circle coloured by its measure: one). Any other difference has not been seen.
            let drawn_by: Vec<BTreeSet<(EncodingChannel, NodeId)>> =
                layers.iter().map(|p| drawn(p.pane)).collect();
            let common = drawn_by
                .iter()
                .skip(1)
                .fold(drawn_by.first().cloned().unwrap_or_default(), |acc, d| {
                    acc.intersection(d).cloned().collect()
                });
            let extra: Vec<(usize, NodeId)> = layers
                .iter()
                .zip(&drawn_by)
                .flat_map(|(p, d)| d.difference(&common).map(|(_, id)| (p.pane, id.clone())))
                .collect();
            let measures = extra.iter().all(|(_, id)| {
                model
                    .instance(id)
                    .is_some_and(|i| i.role == ViewRole::Measure)
            });
            let own_axis = extra.iter().all(|(pane, id)| axis_of(*pane).contains(id));
            let other = extra.iter().all(|(pane, id)| !axis_of(*pane).contains(id));
            let automatic = layers
                .iter()
                .all(|p| matches!(p.mark, Some(MarkClass::Automatic)));
            let named = layers.iter().all(|p| {
                matches!(&p.mark, Some(m) if !matches!(m, MarkClass::Automatic | MarkClass::Unknown(_)))
            });
            if extra.is_empty() || (measures && other && automatic) {
                Listing::Once
            } else if measures && own_axis && named {
                Listing::PerLayer
            } else {
                Listing::Refused(
                    "a dual axis draws different measures over a continuous date, its layers \
                     differing in what their cards draw in a way Tableau has not been seen to \
                     list; layers that draw alike are listed once, named marks one of which \
                     draws its own measure on its card once per layer",
                )
            }
        } else if header
            && continuous.is_empty()
            && !names_or_values
            && cards_alike
            && !on_shelves.iter().any(|i| {
                i.continuous == Some(false)
                    && matches!(i.derivation, InstanceDerivation::DateTrunc { .. })
            })
            && cards
                .iter()
                .all(|c| matches!(c, EncodingChannel::Color | EncodingChannel::Text))
        {
            // Different measures under a header that is not a date truncation, no continuous
            // dimension, no Measure Names or Values, dimensions on the cards only on colour or
            // text (or none): once. Under a truncation header Tableau lists each layer.
            Listing::Once
        } else if !header
            && !continuous.is_empty()
            && !continuous_date
            && cards.is_empty()
            && cards_alike
            && layers
                .iter()
                .all(|p| matches!(p.mark, Some(MarkClass::Automatic)))
            && layers.iter().all(|p| {
                layers
                    .first()
                    .is_some_and(|f| drawn(p.pane) == drawn(f.pane))
            })
        {
            // Different measures over a continuous dimension that is not a date, no header, no
            // dimension on the cards, Automatic layers drawing alike: once.
            Listing::Once
        } else {
            Listing::Unknown(
                "a dual axis draws different measures at one grain, in an arrangement Tableau \
                 has not been seen to list; views like it are listed once by Tableau in \
                 some workbooks and once per layer in others",
            )
        };
        if percent_axis && matches!(listing, Listing::Once) {
            Listing::Refused(
                "a dual axis of two different measures has a quick percent of total on an \
                 axis; whether Tableau lists each mark once or once per layer is not established",
            )
        } else {
            listing
        }
    }

    /// The saved-summary rule for a fold of two different axes where the older arms cannot tell.
    fn shared_fold_listing(
        &self,
        first: &PaneGrain,
        second: &PaneGrain,
        axes: [&NodeId; 2],
    ) -> Listing {
        let ws = self.ws;
        let model = self.model;
        let field_kind = |i: &ColumnInstance| {
            i.field
                .as_ref()
                .and_then(|id| model.field(id))
                .map(|field| field.kind)
        };
        if ws.usages.iter().any(|u| {
            // A filter-only Measure Names instance does not put Measure Names on the view.
            !matches!(u.place, Place::Filter { .. } | Place::FilterShelf)
                && u.field
                    .instance
                    .as_ref()
                    .and_then(|id| model.instance(id))
                    .and_then(field_kind)
                    .is_some_and(|kind| {
                        matches!(kind, FieldKind::MeasureNames | FieldKind::MeasureValues)
                    })
        }) {
            return Listing::Unknown(
                "Measure Names or Measure Values is on the view, so a shared row set is not \
                 established for this fold",
            );
        }

        let shelves: BTreeSet<_> = ws
            .usages
            .iter()
            .filter(|u| matches!(u.place, Place::Rows | Place::Columns))
            .filter_map(|u| u.field.instance.as_ref())
            .collect();
        let dimensions: Vec<_> = shelves
            .iter()
            .filter_map(|id| model.instance(id))
            .filter(|i| i.role == ViewRole::Dimension)
            .collect();
        if shelves.iter().any(|id| {
            !axes.contains(id)
                && model
                    .instance(id)
                    .is_some_and(|i| i.role == ViewRole::Measure && i.continuous == Some(true))
        }) {
            return Listing::Unknown(
                "both layers share a continuous measure on a shelf outside their own axes, \
                 so a shared row set is not established for this fold",
            );
        }
        let discrete_date_part = dimensions.iter().any(|i| {
            i.continuous == Some(false)
                && matches!(i.derivation, InstanceDerivation::DatePart { .. })
        });
        if ws.grain.dimensions.iter().any(|id| !shelves.contains(id)) {
            return Listing::Unknown(if discrete_date_part {
                "a marks-card dimension is absent from the shelves beside a discrete date-part \
                 header, so a shared row set is not established for this fold"
            } else {
                "a marks-card dimension is absent from the shelves, so a shared row set is not \
                 established for this fold"
            });
        }
        if let Some(reason) = dimensions
            .iter()
            .find_map(|i| match (&i.derivation, i.continuous) {
                (InstanceDerivation::DateTrunc { .. }, Some(false)) => Some(
                    "a discrete date-truncation header does not establish a shared row set \
                          for this fold",
                ),
                (InstanceDerivation::DateTrunc { .. }, Some(true)) => Some(
                    "a continuous date truncation does not establish a shared row set for \
                          this fold",
                ),
                (InstanceDerivation::DatePart { .. }, Some(false)) => Some(
                    "a discrete date-part header does not establish a shared row set for \
                          this fold",
                ),
                (InstanceDerivation::None, Some(true)) => Some(
                    "a raw continuous shelf dimension does not establish a shared row set \
                          for this fold",
                ),
                (InstanceDerivation::None, Some(false))
                    if i.field
                        .as_ref()
                        .and_then(|id| model.field(id))
                        .is_some_and(|f| {
                            matches!(f.datatype, Some(DataType::Date | DataType::DateTime))
                        }) =>
                {
                    Some(
                        "a raw discrete date header does not establish a shared row set for \
                          this fold",
                    )
                }
                _ => None,
            })
        {
            return Listing::Unknown(reason);
        }
        let is_plain_header = |i: &ColumnInstance| {
            matches!(i.derivation, InstanceDerivation::None)
                && (i.continuous == Some(false)
                    || (i.continuous.is_none() && field_kind(i) == Some(FieldKind::Group)))
        };
        let plain_header = !dimensions.is_empty() && dimensions.iter().all(|i| is_plain_header(i));
        let date_part_without_header = !dimensions.is_empty()
            && dimensions.iter().all(|i| {
                i.continuous == Some(true)
                    && matches!(i.derivation, InstanceDerivation::DatePart { .. })
            })
            && !shelves.iter().any(|id| {
                model
                    .instance(id)
                    .is_some_and(|i| i.continuous == Some(false))
            });
        if !(plain_header || date_part_without_header) {
            return Listing::Unknown(
                "the shelves have neither a plain or grouped header nor a continuous date \
                 part without a header, so a shared row set is not established for this fold",
            );
        }
        // Keep the later-aggregate exception when the first card holds none. The new
        // witnesses with different aggregates use both cards, not an empty first one.
        if self.discrete_card_aggregates(first.pane).is_empty()
            && !self.discrete_card_aggregates(second.pane).is_empty()
        {
            return Listing::Unknown(
                "only the later marks card holds a discrete aggregate, so a shared row set is \
                 not established for this fold",
            );
        }
        if axes.iter().any(|id| self.quick_percent_axis(id)) {
            return Listing::Refused(
                "a quick percent of total on either axis can affect the listing, so a shared \
                 row set is not established for this fold",
            );
        }
        let automatic_not_bar_with_symbols = matches!(
            (&first.mark, &second.mark),
            (
                Some(MarkClass::Automatic),
                Some(MarkClass::Circle | MarkClass::Shape)
            ) | (
                Some(MarkClass::Circle | MarkClass::Shape),
                Some(MarkClass::Automatic)
            )
        ) && self.automatic_is_bar() != Some(true);
        if Self::folds_line_and_symbols(first, second) || automatic_not_bar_with_symbols {
            return Listing::Refused(
                "a dual axis folds a line with circles or shapes, so a shared row set is \
                 not established for this fold",
            );
        }
        Listing::Once
    }

    /// The sets of a view whose layers (two or more) are all at its grain, as Tableau lists them
    /// (`listing`): `None` when once, one set per layer when once per layer.
    fn layer_listing(
        &mut self,
        layers: &[&PaneGrain],
        axis_of: &dyn Fn(usize) -> BTreeSet<NodeId>,
        repeated: Option<NodeId>,
        context: ListingContext,
    ) -> Option<Vec<PaneSet>> {
        let ws = self.ws;
        let listing = self.listing(layers, axis_of, repeated.as_ref(), context);
        let listing = match (&listing, layers) {
            (Listing::Unknown(_), [first, second])
                if matches!(context, ListingContext::SameLayerGrain)
                    && ws.grain.folded
                    && repeated.is_none() =>
            {
                let first_axes = axis_of(first.pane);
                let second_axes = axis_of(second.pane);
                match (first_axes.iter().next(), second_axes.iter().next()) {
                    (Some(a), Some(b))
                        if first_axes.len() == 1 && second_axes.len() == 1 && a != b =>
                    {
                        self.shared_fold_listing(first, second, [a, b])
                    }
                    _ => listing,
                }
            }
            _ => listing,
        };
        let listing = match (listing, self.options.deviation) {
            (Listing::PerLayer, Some(Deviation::MergeLayerCopies)) => Listing::Once,
            (Listing::Once, Some(Deviation::LayersListedPerLayer)) => Listing::PerLayer,
            (listing, _) => listing,
        };
        match listing {
            Listing::Once => None,
            Listing::PerLayer => {
                let dimensions: BTreeSet<NodeId> = ws.grain.dimensions.iter().cloned().collect();
                let measures: BTreeSet<NodeId> = ws.measures.iter().cloned().collect();
                Some(
                    layers
                        .iter()
                        .map(|p| PaneSet {
                            dimensions: dimensions.clone(),
                            measures: measures.clone(),
                            panes: vec![p.pane],
                            name: None,
                            values: false,
                        })
                        .collect(),
                )
            }
            Listing::Unknown(reason) | Listing::Refused(reason) => {
                let node =
                    repeated.or_else(|| layers.iter().find_map(|p| axis_of(p.pane).pop_first()));
                self.block(b::LAYER_COPIES.raise(), node.as_ref(), reason);
                None
            }
        }
    }
    /// The Measure Names instance of a view that shows it on its marks cards only, once, with no
    /// Measure Values; `None` otherwise (the unpivot plans or blocks those views). The model's
    /// one rule ([`rfm_ir::semantic::SemanticModel::names_without_values`]).
    pub(super) fn names_without_values(&self) -> Option<NodeId> {
        self.model.names_without_values(self.ws)
    }

    /// The marks cards that hold Measure Names, by pane, and whether a shelf does.
    fn names_places(&self) -> NamesPlaces {
        let model = self.model;
        let is_names = |id: &NodeId| {
            model
                .instance(id)
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .is_some_and(|f| f.kind == FieldKind::MeasureNames)
        };
        let mut places = NamesPlaces {
            cards: BTreeSet::new(),
            header: false,
        };
        for u in &self.ws.usages {
            if !u.field.instance.as_ref().is_some_and(is_names) {
                continue;
            }
            match u.place {
                Place::Encoding { pane, .. } => {
                    places.cards.insert(pane);
                }
                Place::Rows | Place::Columns => places.header = true,
                _ => {}
            }
        }
        places
    }

    /// The measures on the marks card of pane `k`, other than Measure Names and Values.
    fn card_measures(&self, k: usize) -> BTreeSet<NodeId> {
        let model = self.model;
        self.ws
            .usages
            .iter()
            .filter(|u| matches!(u.place, Place::Encoding { pane, .. } if pane == k))
            .filter_map(|u| u.field.instance.clone())
            .filter(|id| {
                model.instance(id).is_some_and(|i| {
                    i.role == ViewRole::Measure
                        && !i
                            .field
                            .as_ref()
                            .and_then(|f| model.field(f))
                            .is_some_and(|f| {
                                matches!(f.kind, FieldKind::MeasureNames | FieldKind::MeasureValues)
                            })
                })
            })
            .collect()
    }

    /// The one layer of a view of one pane that shows Measure Names on its marks card without
    /// Measure Values (blocks and returns `None` when the view is not of that form).
    ///
    /// Tableau lists the view's marks once, as without Measure Names, with Measure Names
    /// holding the measure on the view's one axis (the continuous measure of the rows or
    /// columns shelf); every measure is filled.
    fn single_layer(&mut self, names: &NodeId) -> Option<Vec<PaneSet>> {
        let ws = self.ws;
        let model = self.model;
        let axis: BTreeSet<NodeId> = ws
            .usages
            .iter()
            .filter(|u| matches!(u.place, Place::Rows | Place::Columns))
            .filter_map(|u| u.field.instance.clone())
            .filter(|id| {
                model.instance(id).is_some_and(|i| {
                    i.role == ViewRole::Measure
                        && i.continuous != Some(false)
                        && !i
                            .field
                            .as_ref()
                            .and_then(|f| model.field(f))
                            .is_some_and(|f| f.kind == FieldKind::MeasureValues)
                })
            })
            .collect();
        let mut axis = axis.into_iter();
        let (Some(measure), None) = (axis.next(), axis.next()) else {
            self.block(
                b::MEASURE_NAMES.raise(),
                Some(names),
                "Measure Names without Measure Values on a view of one pane with no axis measure \
                 or several: what names its rows is not established",
            );
            return None;
        };
        Some(vec![PaneSet {
            dimensions: ws.grain.dimensions.iter().cloned().collect(),
            measures: ws.measures.iter().cloned().collect(),
            panes: vec![0],
            name: Some(measure),
            values: false,
        }])
    }

    /// The Measure Names instance, the Measure Values instance and the layer that draws it on
    /// its axis, in a view of several layers at one grain that shows Measure Values once, on
    /// one layer's axis only, and Measure Names once, on marks cards only; `None` otherwise.
    fn values_layer(
        &self,
        layers: &[&PaneGrain],
        value_axes: &BTreeSet<NodeId>,
    ) -> Option<(NodeId, NodeId, usize)> {
        let ws = self.ws;
        let model = self.model;
        if layers.len() < 2 {
            return None;
        }
        let kind = |id: &NodeId| {
            model
                .instance(id)
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .map(|f| f.kind)
        };
        let mut values = value_axes.iter();
        let (Some(values), None) = (values.next(), values.next()) else {
            return None;
        };
        let mut panes = BTreeSet::new();
        let mut texts = BTreeSet::new();
        let mut names: BTreeSet<&NodeId> = BTreeSet::new();
        for u in &ws.usages {
            let Some(id) = &u.field.instance else {
                continue;
            };
            match (kind(id), &u.place) {
                (Some(FieldKind::MeasureValues), Place::Axis { pane }) if id == values => {
                    panes.insert(*pane);
                }
                (Some(FieldKind::MeasureValues), Place::Encoding { pane, .. }) if id == values => {
                    texts.insert(*pane);
                }
                (Some(FieldKind::MeasureValues), Place::Rows | Place::Columns) if id == values => {}
                (
                    Some(FieldKind::MeasureValues),
                    Place::Rows | Place::Columns | Place::Encoding { .. },
                )
                | (Some(FieldKind::MeasureNames), Place::Rows | Place::Columns) => return None,
                (Some(FieldKind::MeasureNames), Place::Encoding { .. }) => {
                    names.insert(id);
                }
                _ => {}
            }
        }
        let mut panes = panes.into_iter();
        let (Some(pane), None) = (panes.next(), panes.next()) else {
            return None;
        };
        // Measure Values on the layer's own marks card labels its marks; anywhere else it
        // draws on another layer.
        if texts.iter().any(|p| *p != pane) {
            return None;
        }
        let mut names = names.into_iter();
        match (names.next(), names.next()) {
            (Some(n), None) if pane != 0 => Some((n.clone(), values.clone(), pane)),
            _ => None,
        }
    }

    /// The layers of a view at one grain that shows Measure Names on the marks cards of some
    /// layers and not others, or Measure Values on one layer's axis: one set per layer (blocks
    /// and returns `None` when the view is not of the established form).
    ///
    /// Tableau lists every mark once per layer. A layer whose marks card shows Measure Names
    /// (or every layer's, through the marks card for all panes) is named: Measure Names holds
    /// its one axis measure, and only the measures it draws (its axis, its marks card and the
    /// marks card for all panes) are filled. The layer that draws Measure Values on its axis,
    /// with Measure Names on its card, is unpivoted over the members and holds beside them only
    /// the measures it draws (its marks card and the marks card for all panes); a member another
    /// layer draws keeps its column, empty on the members' rows ("Measure Values on one layer
    /// of several" in docs/spikes/view-shape.md). A layer whose card does not show Measure
    /// Names is unnamed: Measure Names and Measure Values are null, and only the measures it
    /// draws are filled (beside a layer of Measure Values, it must draw every measure of the
    /// view and every member, or the view blocks). An unnamed layer with an
    /// aggregate calculation on its marks card fills every named layer's axis measure too
    /// ([`Self::fill_beside_unnamed_flag`]).
    fn mixed_layers(
        &mut self,
        layers: &[&PaneGrain],
        axis_of: &dyn Fn(usize) -> BTreeSet<NodeId>,
        places: &NamesPlaces,
        names: &NodeId,
        values: Option<(&NodeId, usize)>,
    ) -> Option<Vec<PaneSet>> {
        let ws = self.ws;
        let all_cards = self.card_measures(0);
        if values.is_none()
            && let Some(id) = all_cards.iter().next()
        {
            self.block(
                b::MEASURE_NAMES.raise(),
                Some(id),
                "a measure on the marks card for all panes, in a view of layers that Measure \
                 Names names unevenly: which layers' rows hold it is not established",
            );
            return None;
        }
        if places.header {
            self.block(
                b::MEASURE_NAMES.raise(),
                Some(names),
                "Measure Names on a shelf beside Measure Values on one layer's axis is not \
                 established",
            );
            return None;
        }
        let mut all: BTreeSet<NodeId> = ws.measures.iter().cloned().collect();
        let members = if values.is_some() {
            self.names_filter_members()
        } else {
            BTreeSet::new()
        };
        all.extend(members.iter().cloned());
        let dimensions: BTreeSet<NodeId> = ws.grain.dimensions.iter().cloned().collect();
        let mut sets: Vec<PaneSet> = Vec::new();
        let mut unnamed = 0;
        for p in layers {
            let k = p.pane;
            let axis = axis_of(k);
            let named = places.cards.contains(&k) || places.cards.contains(&0);
            if let Some((id, pane)) = values
                && pane == k
            {
                if !named {
                    self.block(
                        b::MEASURE_VALUES.raise(),
                        Some(id),
                        "Measure Values on the axis of a layer whose marks card does not show \
                         Measure Names is not established",
                    );
                    return None;
                }
                if let Some(other) = axis.iter().next() {
                    self.block(
                        b::MEASURE_VALUES.raise(),
                        Some(other),
                        "a measure beside Measure Values on its layer, in a view of layers: \
                         which rows hold it is not established",
                    );
                    return None;
                }
                let mut measures = BTreeSet::from([id.clone()]);
                measures.extend(self.card_measures(k));
                measures.extend(all_cards.iter().cloned());
                sets.push(PaneSet {
                    dimensions: dimensions.clone(),
                    measures,
                    panes: vec![k],
                    name: None,
                    values: true,
                });
            } else if named {
                let mut one = axis.iter();
                let (Some(measure), None) = (one.next(), one.next()) else {
                    self.block(
                        b::MEASURE_NAMES.raise(),
                        Some(names),
                        "Measure Names on a layer with no axis measure or several: what names \
                         its rows is not established",
                    );
                    return None;
                };
                if sets.iter().any(|s| s.name.as_ref() == Some(measure)) {
                    // Its own name only beside a layer of Measure Values; without one, the
                    // arrangement is refused as `name_layers` refuses it.
                    let construct = if values.is_some() {
                        b::MEASURE_NAMES_SAME_AXIS.raise()
                    } else {
                        b::MEASURE_NAMES.raise()
                    };
                    self.block(
                        construct,
                        Some(measure),
                        "Measure Names on layers that draw the same axis measure: what tells \
                         their rows apart is not established",
                    );
                    return None;
                }
                if members.contains(measure) && self.layers_alike(layers) {
                    // Tableau merged such a layer's rows onto its member's rows in one public
                    // worksheet (a line); it lists them apart where the layers draw unlike or
                    // their mark is automatic. What decides it is not established.
                    self.block(
                        b::MEASURE_VALUES_MEMBER_NAMED.raise(),
                        Some(measure),
                        "Measure Names on a layer whose axis measure is a member of Measure \
                         Values, beside the layer of Measure Values, with the layers drawn \
                         alike: whether Tableau lists the layer's rows apart or merges them \
                         onto the member's is not established",
                    );
                    return None;
                }
                let mut measures = axis.clone();
                measures.extend(self.card_measures(k));
                measures.extend(all_cards.iter().cloned());
                sets.push(PaneSet {
                    dimensions: dimensions.clone(),
                    measures,
                    panes: vec![k],
                    name: Some(measure.clone()),
                    values: false,
                });
            } else {
                unnamed += 1;
                let mut measures = axis.clone();
                measures.extend(self.card_measures(k));
                measures.extend(all_cards.iter().cloned());
                // Beside a layer of Measure Values, no capture shows whether an unnamed layer
                // fills what it draws or every measure: plan only where the two agree.
                if values.is_some()
                    && let Some(id) = all.iter().find(|id| !measures.contains(*id))
                {
                    self.block(
                        b::MEASURE_VALUES_BESIDE_UNNAMED.raise(),
                        Some(id),
                        "a measure that a layer Measure Names does not name does not draw, \
                         beside a layer of Measure Values: whether its rows hold it is not \
                         established",
                    );
                    return None;
                }
                sets.push(PaneSet {
                    dimensions: dimensions.clone(),
                    measures,
                    panes: vec![k],
                    name: None,
                    values: false,
                });
            }
        }
        if unnamed > 1 {
            self.block(
                b::MEASURE_NAMES.raise(),
                Some(names),
                "several layers that Measure Names does not name, in a view where it names \
                 others: whether Tableau lists their marks once or once per layer is not \
                 established",
            );
            return None;
        }
        let drawn =
            |id: &NodeId| sets.iter().any(|s| s.measures.contains(id)) || members.contains(id);
        if let Some(id) = ws.measures.iter().find(|id| !drawn(id)) {
            self.block(
                b::MEASURE_NAMES.raise(),
                Some(id),
                "a measure that no layer draws, in a view of layers named by Measure Names",
            );
            return None;
        }
        if self.fill_beside_unnamed_flag(&mut sets) {
            return None;
        }
        Some(sets)
    }

    /// Fills every named layer's axis measure on the rows of the layer that Measure Names does
    /// not name, where that layer draws an aggregate calculation (not a table calculation) on
    /// its marks card or its axis; blocks, and says so, where such a measure is not an aggregate
    /// of the data.
    ///
    /// A public workbook's two layered bars, one named by Measure Names and drawing a target, the
    /// other unnamed and coloured by an aggregate calculation comparing an actual with a target,
    /// list the target on the unnamed layer's rows too: in one worksheet the calculation reads
    /// the target measure, in the other it reads two other calculations, neither of them a
    /// layer's axis measure. So what the calculation reads does not decide it. Nor does where it
    /// is drawn: a public workbook's unnamed area layer, its card empty, draws on its axis an
    /// aggregate calculation of the named line layer's axis measure, and Tableau lists that
    /// measure on the area's rows too. A parameter on the unnamed axis is not an aggregate
    /// calculation, and the named measure stays empty there (six worksheets). Where the
    /// unnamed layer's marks card holds a table calculation reading the named measure instead,
    /// Tableau leaves the named measure empty on its rows, as a layer that fills only what it
    /// draws (ten worksheets of two public workbooks): a table calculation is not taken for an
    /// aggregate calculation here (such a view blocks later, for its table calculation across
    /// layers). A named axis measure that is a constant (a calculation of parameters) was seen
    /// empty beside such an aggregate calculation (three worksheets of one public workbook,
    /// blocked before this point), and one that is a table calculation was not seen: both block
    /// here. A quick table calculation applied to an aggregate calculation is not a flag either:
    /// a public workbook's running sum of one, on the unnamed layer, leaves the named measure
    /// empty on its rows. The deliberate violation [`Deviation::UnnamedFlagUnfilled`] leaves the
    /// measure empty.
    ///
    /// Three shapes are refused because the public worksheets disagree on them, and the
    /// deliberate violation [`Deviation::UnnamedFillUndecided`] plans all three as before
    /// (filled beside a flag, empty without one):
    /// - a named axis measure that is a literal constant (`MIN(0)`, reading neither a field
    ///   nor a parameter) beside a flag: six worksheets of one public workbook show it empty
    ///   beside an unnamed axis of another constant, and two of another show it filled where
    ///   the unnamed layer draws a calculation of the same formula, which is kept planned;
    /// - an unnamed layer with no flag, on a dual axis, drawing an aggregation of a field and no
    ///   table calculation: one public worksheet shows the named measure filled on its rows,
    ///   three of another show it empty. On separate axes (two worksheets) and beside a table
    ///   calculation (eleven) it stays empty, and is planned so;
    /// - a flag drawn only on the unnamed layer's axis (none on its marks card) that reads
    ///   neither the named measure nor a calculation reading it: one public worksheet shows the
    ///   named measure empty on that layer's rows, while the flag that fills it on an axis reads
    ///   it, and the flags on a marks card that fill read it or not.
    fn fill_beside_unnamed_flag(&mut self, sets: &mut [PaneSet]) -> bool {
        let named: Vec<NodeId> = sets.iter().filter_map(|s| s.name.clone()).collect();
        for s in sets.iter_mut() {
            if s.name.is_some() || s.values {
                continue;
            }
            let unheld: Vec<NodeId> = named
                .iter()
                .filter(|m| !s.measures.contains(*m))
                .cloned()
                .collect();
            let refuse = self.options.deviation != Some(Deviation::UnnamedFillUndecided);
            let flagged = s.measures.iter().any(|id| self.aggregate_calc(id));
            if !flagged {
                if refuse
                    && self.ws.grain.folded
                    && s.measures.iter().any(|id| self.field_aggregate(id))
                    && !s.measures.iter().any(|id| self.table_calc_measure(id))
                    && let Some(m) = unheld.first()
                {
                    self.block(
                        b::MEASURE_NAMES.raise(),
                        Some(m),
                        "a named layer's axis measure beside the layer Measure Names does not \
                         name, on a dual axis where that layer draws an aggregation of a field \
                         and no calculation that aggregates: Tableau fills the named measure on \
                         that layer's rows in one public worksheet and leaves it empty in three \
                         others, and what decides it is not established",
                    );
                    return true;
                }
                continue;
            }
            if refuse
                && let Some(m) = unheld
                    .iter()
                    .find(|m| self.constant_aggregate_calc(m) && !self.draws_formula_of(s, m))
            {
                self.block(
                    b::MEASURE_NAMES.raise(),
                    Some(m),
                    "a named layer's axis measure that aggregates a constant, beside an aggregate \
                     calculation on the layer Measure Names does not name: public worksheets \
                     show it empty on that layer's rows, and filled where the layer draws a \
                     calculation of the same formula; what decides it is not established",
                );
                return true;
            }
            if refuse && let Some(m) = self.unread_beside_axis_flags(s, &unheld) {
                self.block(
                    b::MEASURE_NAMES.raise(),
                    Some(&m),
                    "a named layer's axis measure beside the layer Measure Names does not name, \
                     where that layer draws aggregate calculations only on its axis and none of \
                     them reads the named measure: Tableau leaves the named measure empty on \
                     that layer's rows in one public worksheet, fills it where the calculation \
                     reads it or is on the marks card, and what decides it is not established",
                );
                return true;
            }
            if let Some(m) = unheld.iter().find(|m| !self.data_aggregate(m)) {
                self.block(
                    b::MEASURE_NAMES.raise(),
                    Some(m),
                    "a named layer's axis measure that is not an aggregate of the data, beside an \
                     aggregate calculation on the marks card of the layer Measure Names does not \
                     name: whether Tableau fills it on that layer's rows is not established",
                );
                return true;
            }
            if self.options.deviation != Some(Deviation::UnnamedFlagUnfilled) {
                s.measures.extend(unheld);
            }
        }
        false
    }

    /// Whether a measure instance is a calculation that aggregates and is not a table
    /// calculation (nor has a quick table calculation applied to it).
    fn aggregate_calc(&self, id: &NodeId) -> bool {
        let model = self.model;
        model.instance(id).is_some_and(|i| {
            matches!(i.derivation, InstanceDerivation::UserAggregate)
                && !i.has_quick_table_calc()
                && i.field
                    .as_ref()
                    .and_then(|f| model.field(f))
                    .and_then(|f| f.calc.as_ref())
                    .is_some_and(|c| {
                        matches!(
                            c.level,
                            Some(CalcLevel::Aggregate | CalcLevel::AggregateWithLod)
                        )
                    })
        })
    }

    /// Whether a measure instance aggregates the data: an aggregation of a field, or a
    /// calculation that aggregates and is not a table calculation.
    fn data_aggregate(&self, id: &NodeId) -> bool {
        let field_reads_data = self
            .model
            .instance(id)
            .is_some_and(|i| matches!(i.derivation, InstanceDerivation::Aggregate { .. }));
        field_reads_data || self.aggregate_calc(id)
    }

    /// Whether a measure instance is an aggregation of a field with no quick table calculation
    /// (`SUM(Sales)`, or `SUM` of a row-level calculation).
    fn field_aggregate(&self, id: &NodeId) -> bool {
        self.model.instance(id).is_some_and(|i| {
            matches!(i.derivation, InstanceDerivation::Aggregate { .. })
                && !i.has_quick_table_calc()
        })
    }

    /// Whether a measure instance computes over the rows of the view: a quick table
    /// calculation, or a calculation at the table-calculation level.
    pub(super) fn table_calc_measure(&self, id: &NodeId) -> bool {
        let model = self.model;
        model.instance(id).is_some_and(|i| {
            i.has_quick_table_calc()
                || i.field
                    .as_ref()
                    .and_then(|f| model.field(f))
                    .and_then(|f| f.calc.as_ref())
                    .is_some_and(|c| c.level == Some(CalcLevel::TableCalc))
        })
    }

    /// The formula of the calculation a measure instance aggregates itself through, where that
    /// calculation reads neither a field nor a parameter (`MIN(0)`).
    fn constant_formula(&self, id: &NodeId) -> Option<String> {
        let model = self.model;
        if !self.aggregate_calc(id) {
            return None;
        }
        let calc = model
            .instance(id)
            .and_then(|i| i.field.as_ref())
            .and_then(|f| model.field(f))
            .and_then(|f| f.calc.as_ref())?;
        let reads = &calc.dependencies.transitive;
        (reads.fields.is_empty() && reads.parameters.is_empty()).then(|| {
            calc.formula
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
        })
    }

    /// Whether a measure instance is a calculation that aggregates a constant.
    fn constant_aggregate_calc(&self, id: &NodeId) -> bool {
        self.constant_formula(id).is_some()
    }

    /// The first unheld named measure that a layer's aggregate calculations do not read, where
    /// every one of them is drawn only on the layer's axis (none on its marks card) and the
    /// layer draws no calculation of the measure's constant formula.
    fn unread_beside_axis_flags(&self, set: &PaneSet, unheld: &[NodeId]) -> Option<NodeId> {
        let model = self.model;
        let flags: Vec<&NodeId> = set
            .measures
            .iter()
            .filter(|id| self.aggregate_calc(id))
            .collect();
        let card: BTreeSet<NodeId> = set
            .panes
            .iter()
            .flat_map(|&k| self.card_measures(k))
            .collect();
        if flags.iter().any(|id| card.contains(*id)) {
            return None;
        }
        let reads = |flag: &NodeId, m: &NodeId| {
            let Some(field) = model.instance(m).and_then(|i| i.field.as_ref()) else {
                return true;
            };
            model
                .instance(flag)
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .and_then(|f| f.calc.as_ref())
                .is_none_or(|c| {
                    let read = &c.dependencies.transitive;
                    read.fields.contains(field) || read.calcs.contains(field)
                })
        };
        unheld
            .iter()
            .find(|m| !self.draws_formula_of(set, m) && !flags.iter().any(|f| reads(f, m)))
            .cloned()
    }

    /// Whether a layer draws a calculation written as the constant calculation `id` is
    /// (ignoring spaces).
    fn draws_formula_of(&self, set: &PaneSet, id: &NodeId) -> bool {
        let Some(formula) = self.constant_formula(id) else {
            return false;
        };
        set.measures
            .iter()
            .any(|other| self.constant_formula(other).as_ref() == Some(&formula))
    }

    /// The layers of a view at one grain that shows Measure Names on its marks cards without
    /// Measure Values: one set per layer, named by its axis measure (blocks and returns `None`
    /// when the view is not of that form).
    ///
    /// Tableau lists every mark once per layer, Measure Names holding the layer's axis measure.
    /// A measure that one layer draws (on its axis or its marks card) is filled on that layer's
    /// rows only, and is empty on the others. A field that every layer draws (the marks card for
    /// all panes) is filled on every layer's rows, as Tableau's own hover shows it on every
    /// layer's marks: its summary data often lists it on the rows of one layer only (the one
    /// whose Measure Names value sorts last, in the samples), and the value gate is to accept
    /// that export's null where the value equals the listing layer's for the same mark (a gate
    /// change that merges with this rule). A count, and a layer's axis measure that every layer
    /// draws, are listed on every layer's rows in public workbooks. A row exists wherever the
    /// grain's group has rows, whatever its measures hold. A named layer that draws an aggregate
    /// calculation reading another layer's measure plans: ten worksheets of public workbooks of
    /// that form pass G1.
    fn name_layers(&mut self, names: &NodeId) -> Option<Vec<PaneSet>> {
        let ws = self.ws;
        let model = self.model;
        let layers = match model.named_layers(ws) {
            Ok(layers) => layers,
            Err(UnnamedLayers::AxisMeasures { .. }) => {
                self.block(
                    b::MEASURE_NAMES.raise(),
                    Some(names),
                    "Measure Names without Measure Values on a layer with no axis measure or \
                     several: what names its rows is not established",
                );
                return None;
            }
            Err(UnnamedLayers::SharedMeasure { measure }) => {
                self.block(
                    b::MEASURE_NAMES.raise(),
                    Some(&measure),
                    "Measure Names without Measure Values on layers that draw the same axis \
                     measure: what tells their rows apart is not established",
                );
                return None;
            }
            Err(UnnamedLayers::OneLayer) => {
                self.block(
                    b::MEASURE_NAMES.raise(),
                    Some(names),
                    "Measure Names without Measure Values on a view with one layer is not established",
                );
                return None;
            }
        };
        let mut named: Vec<(usize, NodeId, String)> = layers
            .into_iter()
            .map(|l| {
                let value = model
                    .instance(&l.measure)
                    .map(oracle_field)
                    .unwrap_or_default();
                (l.pane, l.measure, value)
            })
            .collect();
        let draws = |k: usize, id: &NodeId| {
            ws.usages.iter().any(|u| {
                u.field.instance.as_ref() == Some(id)
                    && matches!(u.place, Place::Axis { pane } | Place::Encoding { pane, .. }
                        if pane == k || pane == 0)
            })
        };
        if self.options.deviation == Some(Deviation::MeasureNamesFilterApplied) {
            let kept = self.names_filter_members();
            named.retain(|(_, m, _)| kept.contains(m));
        }
        let shared_first = self.options.deviation == Some(Deviation::NameLayersSharedFirst);
        let first = named
            .iter()
            .min_by(|a, b| a.2.cmp(&b.2))
            .map(|(k, _, _)| *k);
        let mut sets: Vec<PaneSet> = named
            .iter()
            .map(|(k, m, _)| PaneSet {
                dimensions: ws.grain.dimensions.iter().cloned().collect(),
                measures: BTreeSet::new(),
                panes: vec![*k],
                name: Some(m.clone()),
                values: false,
            })
            .collect();
        for id in &ws.measures {
            let by: Vec<usize> = named
                .iter()
                .map(|(k, _, _)| *k)
                .filter(|k| draws(*k, id))
                .collect();
            let layer = match by.as_slice() {
                [k] => *k,
                [_, _, ..] if by.len() == named.len() && !shared_first => {
                    for set in &mut sets {
                        set.measures.insert(id.clone());
                    }
                    continue;
                }
                [_, _, ..] if by.len() == named.len() => match first {
                    Some(k) => k,
                    None => continue,
                },
                [] if self.options.deviation == Some(Deviation::MeasureNamesFilterApplied) => {
                    continue;
                }
                [] => {
                    self.block(
                        b::MEASURE_NAMES.raise(),
                        Some(id),
                        "a measure that no layer draws, in a view that shows Measure Names \
                         without Measure Values",
                    );
                    return None;
                }
                _ => {
                    self.block(
                        b::MEASURE_NAMES.raise(),
                        Some(id),
                        "a measure that some layers draw and others do not, in a view that \
                         shows Measure Names without Measure Values: which layer's rows hold it \
                         is not established",
                    );
                    return None;
                }
            };
            if let Some(set) = sets.iter_mut().find(|s| s.panes == [layer]) {
                set.measures.insert(id.clone());
            }
        }
        Some(sets)
    }

    /// The measures a Measure Names filter of the worksheet lists.
    fn names_filter_members(&self) -> BTreeSet<NodeId> {
        let model = self.model;
        let filters = self.names_filters();
        self.ws
            .usages
            .iter()
            .filter(|u| {
                matches!(&u.place, Place::Filter { filter } if filters.iter().any(|f| f.id == *filter))
            })
            .filter_map(|u| u.field.instance.clone())
            .filter(|id| model.instance(id).is_some_and(|i| i.role == ViewRole::Measure))
            .collect()
    }

    /// The worksheet's filters on Measure Names.
    pub(super) fn names_filters(&self) -> Vec<&'a FilterInfo> {
        let model = self.model;
        self.ws
            .filters
            .iter()
            .filter_map(|id| model.filter(id))
            .filter(|f| {
                f.field
                    .field
                    .as_ref()
                    .and_then(|id| model.field(id))
                    .is_some_and(|f| f.kind == FieldKind::MeasureNames)
            })
            .collect()
    }

    /// The filter ids without the Measure Names filters of a view planned as layers of Measure
    /// Names. Such a filter keeps no row out: a worksheet whose Measure Names filter lists one
    /// layer's measure lists the rows of both. One that does not simply keep listed measures is
    /// not established, and blocks.
    pub(super) fn without_names_filters(&mut self, mut filter_ids: Vec<NodeId>) -> Vec<NodeId> {
        for filter in self.names_filters() {
            let simple = matches!(
                filter.kind,
                FilterKind::Members {
                    mode: MemberMode::Include,
                    ..
                }
            ) && !filter.context
                && matches!(filter.scope, FilterScope::Worksheet { .. });
            if !simple {
                self.block(
                    b::MEASURE_NAMES.raise(),
                    Some(&filter.id),
                    "a Measure Names filter that does not simply keep the listed measures, on a \
                     view that shows Measure Names without Measure Values",
                );
            }
            filter_ids.retain(|id| *id != filter.id);
        }
        filter_ids
    }

    /// Whether Measure Names or Measure Values is on the view's shelves or marks cards.
    pub(super) fn names_on_view(&self) -> bool {
        let model = self.model;
        self.ws.usages.iter().any(|u| {
            matches!(
                u.place,
                Place::Rows | Place::Columns | Place::Encoding { .. }
            ) && u
                .field
                .instance
                .as_ref()
                .and_then(|id| model.instance(id))
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
                .is_some_and(|f| {
                    matches!(f.kind, FieldKind::MeasureNames | FieldKind::MeasureValues)
                })
        })
    }

    /// The filter ids without the Measure Names filters of a view that shows neither Measure
    /// Names nor Measure Values. Such a filter is left on the filters shelf from an earlier
    /// arrangement of the view and filters nothing: Tableau lists every measure of the view, the
    /// ones it does not list included (public workbooks, G1 against Tableau). With the measures
    /// of the view the filters do not list, which the deviation `measure-names-filter-applied`
    /// leaves out of the query.
    pub(super) fn without_unused_names_filters(
        &mut self,
        mut filter_ids: Vec<NodeId>,
    ) -> (Vec<NodeId>, BTreeSet<NodeId>) {
        let filters: Vec<NodeId> = self.names_filters().iter().map(|f| f.id.clone()).collect();
        let mut unlisted = BTreeSet::new();
        if filters.is_empty() {
            return (filter_ids, unlisted);
        }
        if self.options.deviation == Some(Deviation::MeasureNamesFilterApplied) {
            let kept = self.names_filter_members();
            unlisted = self
                .ws
                .measures
                .iter()
                .filter(|id| !kept.contains(*id))
                .cloned()
                .collect();
        }
        filter_ids.retain(|id| !filters.contains(id));
        (filter_ids, unlisted)
    }

    /// The query's grains for panes at different grains, or for layer copies: each pane set's
    /// grouping columns, measures and panes. A Measure Values member is drawn at the grains of
    /// its measure. Blocks what is not planned across different grains: window table
    /// calculations (Tableau computes them per pane), level-of-detail values that iterate below
    /// the view's grain, and a measure filter (which grain Tableau evaluates it at is not
    /// established). Copies are one grain listed once per layer, so they block none of these.
    /// Layers of Measure Names are one grain each, with their own measures: they block table
    /// calculations and measure filters, which would have to see every layer's rows.
    pub(super) fn grain_sets(
        &mut self,
        panes: &[PaneSet],
        dimensions: &[Dimension],
        calcs: Calcs,
        has_measure_filter: bool,
        lods: &[LodValue],
        result: &[ResultColumn],
    ) -> Vec<GrainSet> {
        let layered = panes.iter().any(|p| p.name.is_some() || p.values);
        let one_grouping = panes.windows(2).all(|w| w[0].dimensions == w[1].dimensions);
        let copies = !layered
            && one_grouping
            && !panes
                .windows(2)
                .any(|w| self.computed_apart(&w[0].panes, &w[1].panes));
        let has_calcs = calcs.table_calcs || calcs.filters;
        let shared = layered && calcs.table_calcs;
        let blocked = if copies {
            None
        } else if layered && has_measure_filter {
            Some((
                b::MEASURE_NAMES,
                "a measure filter in a view of layers named by Measure Names: Tableau lists the \
                 filter's measure on the rows of the layer Measure Names does not name, and how \
                 it lists it across the layers is not established",
            ))
        } else if layered && calcs.filters {
            Some((
                b::MEASURE_NAMES,
                "a table-calculation filter in a view of layers named by Measure Names: which \
                 layers' rows it keeps is not established",
            ))
        } else if shared && !one_grouping {
            Some((
                b::MEASURE_NAMES,
                "a table calculation in a view of layers named by Measure Names that group by \
                 different dimensions: over which layer's marks Tableau computes it is not \
                 established",
            ))
        } else if layered {
            None
        } else if has_calcs {
            Some((
                b::PANE_GRAINS,
                "a table calculation in a view whose panes are at different grains",
            ))
        } else if lods.iter().any(|l| !l.iterate.is_empty()) {
            Some((
                b::PANE_GRAINS,
                "a level-of-detail value finer than the view in a view whose panes are at different grains",
            ))
        } else if has_measure_filter {
            Some((
                b::MEASURE_FILTER_ACROSS_GRAINS,
                "a measure filter in a view whose panes are at different grains",
            ))
        } else {
            None
        };
        if let Some((blocker, message)) = blocked {
            self.block(blocker.raise(), None, message);
            return Vec::new();
        }
        let mut grains = Vec::new();
        for set in panes {
            let mut group_by: Vec<ColumnRef> = Vec::new();
            for d in dimensions {
                if set.dimensions.contains(&d.instance) && !group_by.contains(&d.column) {
                    group_by.push(d.column.clone());
                }
            }
            let mut measures: Vec<String> = Vec::new();
            let calcs_filled = self.options.deviation == Some(Deviation::LayerCalcsFilled);
            let mut add = |source: &ResultSource, drawn: bool| {
                let (name, drawn) = match source {
                    ResultSource::Measure { name } => (name, drawn),
                    // Layers at one grouping share their table calculations, computed once over
                    // it; each layer's rows show those its panes draw (the deliberate violation
                    // [Deviation::LayerCalcsFilled] shows them all).
                    ResultSource::TableCalc { name } if shared => (name, drawn || calcs_filled),
                    _ => return,
                };
                if drawn && !measures.contains(name) {
                    measures.push(name.clone());
                }
            };
            for c in result {
                match &c.source {
                    ResultSource::MeasureValues { members } => {
                        let all = set.measures.contains(&c.instance);
                        for m in members {
                            add(&m.source, all || set.measures.contains(&m.instance));
                        }
                    }
                    other => add(other, set.measures.contains(&c.instance)),
                }
            }
            // A result column belongs to its field instance: a grain that groups by its column
            // only because another field of the view reads the same column leaves it null.
            let filled = self.options.deviation == Some(Deviation::SharedColumnFilled);
            let grouped = |c: &ResultColumn| match &c.source {
                ResultSource::GroupBy { column } => group_by.contains(column),
                _ => false,
            };
            let mut absent: Vec<String> = result
                .iter()
                .filter(|c| {
                    !filled
                        && (grouped(c)
                            && !set.dimensions.contains(&c.instance)
                            && dimensions.iter().any(|d| d.instance == c.instance)
                            || !copies && self.parameter_elsewhere(c, &set.panes))
                })
                .map(|c| c.name.clone())
                .collect();
            // The layer of Measure Values computes every member, and its rows hold a member's own
            // column only where that layer draws it (under the deviation, none: they hold only
            // the members).
            if set.values {
                let only_members =
                    self.options.deviation == Some(Deviation::ValuesLayerDrawsOnlyMembers);
                for c in result {
                    if let ResultSource::Measure { name } | ResultSource::TableCalc { name } =
                        &c.source
                        && measures.contains(name)
                        && (only_members || !set.measures.contains(&c.instance))
                        && !absent.contains(&c.name)
                    {
                        absent.push(c.name.clone());
                    }
                }
            }
            grains.push(GrainSet {
                group_by,
                measures,
                panes: set.panes.clone(),
                measure_names: set
                    .name
                    .as_ref()
                    .and_then(|id| self.model.instance(id))
                    .map(oracle_field),
                measure_values: set.values,
                absent,
                computed_by: std::collections::BTreeMap::new(),
            });
        }
        let measure_values = result
            .iter()
            .any(|c| matches!(c.source, ResultSource::MeasureValues { .. }));
        if let Some(c) = result.iter().find(|c| {
            matches!(c.source, ResultSource::Parameter { .. })
                && c.value_type == ScalarType::Boolean
                && grains.iter().any(|g| g.absent.contains(&c.name))
        }) {
            self.block(
                b::BOOLEAN_ACROSS_GRAINS.raise(),
                Some(&c.instance),
                "a true-or-false parameter that some layers draw and others do not: DAX has no \
                 blank true-or-false value to leave on the other layers' rows",
            );
            return Vec::new();
        }
        if !copies
            && (measure_values || shared)
            && let Some(at) = boolean_padded(&grains, dimensions, result)
        {
            let message = if measure_values {
                "a true-or-false column or measure that some grain does not have, in a view with \
                 Measure Values: the union of grains carries it as its integer code, and that the \
                 second union Measure Values makes keeps the blank of the decoded value is not \
                 established"
            } else {
                "a true-or-false column, measure or table calculation that some layer does not \
                 show, in a view of layers with table calculations: DAX has no blank \
                 true-or-false value to leave on that layer's rows"
            };
            self.block(b::BOOLEAN_ACROSS_GRAINS.raise(), Some(at), message);
            return Vec::new();
        }
        grains
    }
    /// Whether a parameter column is drawn by panes of the view other than these and by none of
    /// these: on one layer's axis, or on one layer's marks card. Like a field, a parameter's
    /// column belongs to the panes that draw it: Tableau leaves it null on the other layers'
    /// rows (a public workbook's six layered bars of a measure against a target parameter). On a
    /// shelf with no axis of its own, on the card for all panes, or drawn nowhere, every pane
    /// has it.
    fn parameter_elsewhere(&self, column: &ResultColumn, panes: &[usize]) -> bool {
        if !matches!(column.source, ResultSource::Parameter { .. }) {
            return false;
        }
        let places: Vec<&Place> = self
            .ws
            .usages
            .iter()
            .filter(|u| u.field.instance.as_ref() == Some(&column.instance))
            .map(|u| &u.place)
            .collect();
        let on_pane = |p: &Place| match p {
            Place::Axis { pane } | Place::Encoding { pane, .. } if *pane != 0 => Some(*pane),
            _ => None,
        };
        let axis = places.iter().any(|p| matches!(p, Place::Axis { .. }));
        let everywhere = places.iter().any(|p| {
            matches!(p, Place::Encoding { pane: 0, .. })
                || matches!(p, Place::Rows | Place::Columns) && !axis
        });
        let drawn: Vec<usize> = places.iter().filter_map(|p| on_pane(p)).collect();
        !everywhere && !drawn.is_empty() && !drawn.iter().any(|k| panes.contains(k))
    }
    /// The view's dimensions, in the order of first use.
    pub(super) fn dimensions(&mut self) -> Vec<Dimension> {
        let model = self.model;
        let mut dimensions = Vec::new();
        for id in self.grain_in_usage_order() {
            let Some(instance) = model.instance(id) else {
                self.block(
                    b::UNRESOLVED_INSTANCE.raise(),
                    Some(id),
                    "a grain dimension has no column instance",
                );
                continue;
            };
            self.lowering.params.at(ParameterSite::GroupBy {
                instance: instance.id.clone(),
            });
            if let Some((column, value_type)) = self.instance_column(instance) {
                dimensions.push(Dimension {
                    instance: instance.id.clone(),
                    oracle_field: oracle_field(instance),
                    column,
                    value_type,
                });
            }
        }
        dimensions
    }

    /// The grain's dimensions in the order of their first use in the worksheet.
    pub(super) fn grain_in_usage_order(&self) -> Vec<&'a NodeId> {
        let ws = self.ws;
        let mut out: Vec<&NodeId> = Vec::new();
        for usage in &ws.usages {
            if let Some(id) = &usage.field.instance
                && let Some(g) = ws.grain.dimensions.iter().find(|g| *g == id)
                && !out.contains(&g)
            {
                out.push(g);
            }
        }
        for g in &ws.grain.dimensions {
            if !out.contains(&g) {
                out.push(g);
            }
        }
        out
    }

    /// The model column holding a dimension-like instance's values.
    pub(super) fn instance_column(
        &mut self,
        instance: &ColumnInstance,
    ) -> Option<(ColumnRef, ScalarType)> {
        self.instance_column_for(instance, false)
    }

    /// The column a member or range filter on a dimension-like instance reads: as
    /// [`Sheet::instance_column`], except that a value over parameters too many for a column per
    /// value is computed in the query (rule P9, [`Sheet::filtered_value`]).
    pub(super) fn filtered_column(
        &mut self,
        instance: &ColumnInstance,
    ) -> Option<(ColumnRef, ScalarType)> {
        self.instance_column_for(instance, true)
    }

    /// The row expression and the label of a date part or truncation of `field`
    /// (`derivation`), as a dimension's column computes it: "Date (Quarter)", "Date (Date)",
    /// "Date (Start of Month)". Blocked at `node` when the data source's date settings decide
    /// the part, or the part does not apply to the field's type. `None` for a derivation that is
    /// neither.
    pub(super) fn date_row(
        &mut self,
        field: &'a Field,
        derivation: &InstanceDerivation,
        node: Option<&NodeId>,
    ) -> Option<(TypedExpr, String)> {
        let (is_part, part) = match derivation {
            InstanceDerivation::DatePart { part } => (true, *part),
            InstanceDerivation::DateTrunc { part } => (false, *part),
            _ => return None,
        };
        let base = field_label(field);
        let dates = self.lowering.dates_of(field);
        if let Some(member) = dates.blocks(part) {
            self.block(
                b::DATE_PART.member(member),
                node,
                "the data source's date settings decide this date part",
            );
            return None;
        }
        let clock =
            if is_part && matches!(part, DatePart::Hour | DatePart::Minute | DatePart::Second) {
                self.lowering.make_datetime_clock(field)
            } else {
                None
            };
        let row = clock.unwrap_or_else(|| self.lowering.field_row(field))?;
        let (is_part, part) = if part == DatePart::Mdy {
            (false, DatePart::Day)
        } else {
            (is_part, part)
        };
        let Some(expr) = date_node(is_part, part, dates, row.clone()) else {
            self.block(
                b::DERIVATION.member(derivation.family()),
                node,
                format!("{} of a {:?} value", part_name(part), row.value_type),
            );
            return None;
        };
        let label = if is_part {
            format!("{base} ({})", part_name(part))
        } else if part == DatePart::Day {
            format!("{base} (Date)")
        } else {
            format!("{base} (Start of {})", part_name(part))
        };
        Some((expr, label))
    }

    fn instance_column_for(
        &mut self,
        instance: &ColumnInstance,
        filtered: bool,
    ) -> Option<(ColumnRef, ScalarType)> {
        let model = self.model;
        let Some(field) = instance.field.as_ref().and_then(|id| model.field(id)) else {
            self.block(
                b::UNRESOLVED_FIELD.raise(),
                Some(&instance.id),
                format!("{} does not resolve to a field", instance.name),
            );
            return None;
        };
        let base = field_label(field);
        let mark = self.lowering.params.mark();
        // A filled map's geometry is the area of the member of the view's finest geographic role:
        // with the experiment, the gazetteer's area id, which the app draws (`docs/spikes/maps.md`).
        if self.lowering.maps
            && field.kind == FieldKind::GeneratedGeometry
            && matches!(instance.derivation, InstanceDerivation::None)
            && self.has_places()
        {
            return self.geocode_column(instance, field);
        }
        let (expr, label) = match &instance.derivation {
            InstanceDerivation::None => (self.lowering.field_row(field)?, base),
            InstanceDerivation::DatePart { part } | InstanceDerivation::DateTrunc { part } => {
                if *part == DatePart::My && instance.continuous == Some(true) {
                    self.block(
                        b::DERIVATION.member(instance.derivation.family()),
                        Some(&instance.id),
                        "only the discrete month/year part is supported",
                    );
                    return None;
                }
                self.date_row(field, &instance.derivation, Some(&instance.id))?
            }
            InstanceDerivation::Aggregate { .. } | InstanceDerivation::UserAggregate => {
                self.block(
                    b::AGGREGATE_DIMENSION.raise(),
                    Some(&instance.id),
                    format!("{} is aggregated but splits the marks", instance.name),
                );
                return None;
            }
            InstanceDerivation::SetMembership => {
                self.block(
                    b::SET_MEMBERSHIP.raise(),
                    Some(&instance.id),
                    "set membership (in/out) is not planned yet",
                );
                return None;
            }
            InstanceDerivation::Unknown { value } => {
                self.block(
                    b::DERIVATION.member(value),
                    Some(&instance.id),
                    format!("derivation '{value}' is not known"),
                );
                return None;
            }
        };
        let value_type = expr.value_type;
        let represents = [&instance.id, &field.id];
        if filtered && let Some(column) = self.filtered_value(&expr, &label, &represents) {
            return Some((column, value_type));
        }
        let column = self.dimension_column(&expr, &label, mark, &instance.id, &represents)?;
        Some((column, value_type))
    }
}

/// The first true-or-false dimension or measure that some grain lacks, by instance: the union
/// of grains carries it as its integer code (`dax.rs`, `Coded`).
fn boolean_padded<'r>(
    grains: &[GrainSet],
    dimensions: &'r [Dimension],
    result: &'r [ResultColumn],
) -> Option<&'r NodeId> {
    let dimension = dimensions.iter().find(|d| {
        d.value_type == ScalarType::Boolean
            && grains.iter().any(|g| {
                !g.group_by.contains(&d.column)
                    || result
                        .iter()
                        .any(|c| c.instance == d.instance && g.absent.contains(&c.name))
            })
    });
    if let Some(d) = dimension {
        return Some(&d.instance);
    }
    result
        .iter()
        .find(|c| {
            c.value_type == ScalarType::Boolean
                && matches!(&c.source, ResultSource::Measure { name } | ResultSource::TableCalc { name }
                    if grains.iter().any(|g| !g.measures.contains(name)))
        })
        .map(|c| &c.instance)
}

/// The grouping columns: the dimensions' columns, each once, in the dimensions' order.
pub(super) fn group_by(dimensions: &[Dimension]) -> Vec<ColumnRef> {
    let mut group_by: Vec<ColumnRef> = Vec::new();
    for d in dimensions {
        if !group_by.contains(&d.column) {
            group_by.push(d.column.clone());
        }
    }
    group_by
}

pub(super) const fn part_name(part: DatePart) -> &'static str {
    match part {
        DatePart::Year => "Year",
        DatePart::Quarter => "Quarter",
        DatePart::Month => "Month",
        DatePart::Week => "Week",
        DatePart::Weekday => "Weekday",
        DatePart::Day => "Day",
        DatePart::Hour => "Hour",
        DatePart::Minute => "Minute",
        DatePart::Second => "Second",
        DatePart::My => "Month / Year",
        DatePart::Mdy => "Date",
    }
}
