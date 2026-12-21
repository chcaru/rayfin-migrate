//! Text that differs only in case (`caseVariants`).
//!
//! The model's engine compares text case-insensitively and accent-sensitively (its default
//! collation): values that differ only in case are one member, one distinct value, and match the
//! same filters; Spark, in the derive step, compares exactly. Tableau compares by the collation
//! the workbook declares for the column ([`case_rule`]): `LEN_RUS_S2` ignores case, the default
//! (tertiary) does not.
//!
//! The statistics program counts, for each text column of a staged copy, its distinct values
//! and its distinct lower-cased values; when the two are equal the column has no values that
//! differ only in case, every engine agrees with Tableau on it, and nothing here applies or
//! costs anything. When they differ, a model column the worksheet reads from it is blocked where
//! an engine would disagree with Tableau:
//!
//! - a copy of the column when Tableau keeps the variants apart (or its collation is not one
//!   [`case_rule`] reads): the model would merge two of Tableau's marks into one;
//! - a derived column that reads it when Tableau ignores case (or its collation is not one
//!   [`case_rule`] reads): Spark would compare exactly where Tableau does not, so a distinct
//!   count of text (`COUNTD`, `{FIXED : COUNTD}`) or a text comparison computed by Spark is
//!   exact only when Tableau's collation is too, or the column has no variants; and a derived
//!   text column whatever the collation, whose values the model would merge.
//!
//! A copy under a collation that ignores case has the same members and counts in both engines,
//! but not the same spelling: Tableau shows in each mark the spelling of that mark's rows, and
//! the model one spelling for the member in every mark. Such a copy is blocked only where the
//! worksheet shows its text ([`shown_text`]): a grouping column of the result (a header, a
//! label, a tooltip, the detail Tableau's summary data holds), or text that a measure, a table
//! calculation or a computed dimension of the result takes from it (`ATTR`, `MIN`, `MAX`). A
//! worksheet that only filters on it, or counts it, plans: a filter of literals matches every
//! spelling of a member in the model, as Tableau's comparison does.
//!
//! A collation of ICU primary strength (`S1`, [`ignores_accents`]) also counts letters that
//! differ only in accents as one value, which neither the model (accent-sensitive) nor Spark
//! does. The statistics count, per text column, the distinct values holding a character other
//! than printable ASCII, tab, line feed and carriage return (`nonAsciiCount`). When there are
//! none, the rule assumes no two values differ only in accents or in characters the collation
//! ignores, and treats the column as under the secondary collation with the same case level: the
//! case rule above applies. Otherwise a copy of the column or a derived column that reads it is
//! blocked as `collation:accentInsensitive`, whether or not two of those values are actually
//! merged (the statistic does not say). Planning without a Lakehouse blocks it too: nothing
//! there says the column is plain ASCII. The rule assumes non-ignorable punctuation and white
//! space and a language whose tailoring does not make two different ASCII strings equal at
//! primary strength. An alternate option such as `_AS`, which the planner does not read, can
//! make punctuation and white space ignorable; the rule does not cover that comparison (#26).
//!
//! Where the rule would block if the column had variants and the statistics do not say whether
//! it has (the program has not run on the staged copy), the worksheet is blocked as
//! `statistics:missing`, naming the command that computes them: unknown is not "no variants".
//! A column the rule would leave alone needs no statistics. Planning without a Lakehouse (no
//! statistics command on the binding) applies neither: G1 is the check.
use std::collections::BTreeSet;

use rfm_ir::plan::{
    ColumnDefinition, ExprNode, LodRealization, QueryPlan, ResultSource, ScalarType, TypedExpr,
};

use super::worksheet::Sheet;
use crate::blockers as b;
use crate::names::{BoundColumn, CaseRule, case_rule, ignores_accents};

pub(super) fn column_case_rule(column: &BoundColumn) -> Option<CaseRule> {
    match column.collation.as_deref() {
        None => Some(CaseRule::Distinguishes),
        Some(name) => case_rule(name),
    }
}

pub(super) fn column_ignores_accents(column: &BoundColumn) -> bool {
    // A primary collation over printable ASCII applies only its case rule.
    column.collation.as_deref().is_some_and(ignores_accents) && column.non_ascii_count != Some(0)
}

impl Sheet<'_> {
    /// Blocks the worksheet when a model column of its design reads a text column with values
    /// that differ only in case where an engine would compare them unlike Tableau, or where
    /// that is not known.
    pub(super) fn check_case_variants(&mut self, query: &QueryPlan) {
        let binding = self.lowering.binding();
        let design = &self.design;
        let shown = shown_text(query, &design.table);
        let text = |delta: &str| -> Option<&BoundColumn> {
            binding.fields.values().find(|f| {
                f.relation == design.relation && f.delta_name == delta && f.delta_type == "string"
            })
        };
        // The text columns the rule reads, each with what would differ if it had variants.
        let mut concerns: Vec<(&BoundColumn, String)> = Vec::new();
        // The same for values that differ only in accents, which a primary collation merges.
        let mut accent: Vec<(&BoundColumn, String)> = Vec::new();
        for column in &design.columns {
            match &column.definition {
                ColumnDefinition::Copy { column: delta } => {
                    if let Some(f) = text(delta)
                        && column_ignores_accents(f)
                    {
                        accent.push((
                            f,
                            format!(
                                "{} is compared by {}, and the model's engine keeps them apart",
                                f.column,
                                accent_collation_clause(f)
                            ),
                        ));
                    } else if let Some(f) = text(delta)
                        && column_case_rule(f) != Some(CaseRule::Ignores)
                    {
                        concerns.push((
                            f,
                            format!(
                                "{} holds values that differ only in case, which {} keeps \
                                 apart and the model's engine merges",
                                f.column,
                                collation_text(f)
                            ),
                        ));
                    } else if let Some(f) = text(delta)
                        && shown.contains(column.name.as_str())
                    {
                        concerns.push((
                            f,
                            format!(
                                "{} holds values that differ only in case, which {} counts as \
                                 one member and shows in each mark with the spelling of the \
                                 mark's own rows, and the model's engine shows one spelling of \
                                 the member in every mark; the worksheet shows its text",
                                f.column,
                                collation_text(f)
                            ),
                        ));
                    }
                }
                ColumnDefinition::Derived { expr } => {
                    let mut read = Vec::new();
                    crate::functions::visit(expr, &mut |e| {
                        if let ExprNode::Source { column: delta } = &e.node
                            && let Some(f) = text(delta)
                            && !read
                                .iter()
                                .any(|r: &&BoundColumn| r.delta_name == f.delta_name)
                        {
                            read.push(f);
                        }
                    });
                    for f in read {
                        if column_ignores_accents(f) {
                            accent.push((
                                f,
                                format!(
                                    "{} is compared by {}, and the derive step compares \
                                     exactly in {}",
                                    f.column,
                                    accent_collation_clause(f),
                                    column.name
                                ),
                            ));
                        } else if column_case_rule(f) != Some(CaseRule::Distinguishes) {
                            let treats = if column_case_rule(f).is_some() {
                                "treats"
                            } else {
                                "may treat"
                            };
                            concerns.push((
                                f,
                                format!(
                                    "{} holds values that differ only in case, which {} \
                                     {treats} as one value and the derive step compares \
                                     exactly in {}",
                                    f.column,
                                    collation_text(f),
                                    column.name
                                ),
                            ));
                        } else if column.value_type == ScalarType::String {
                            concerns.push((
                                f,
                                format!(
                                    "{} holds values that differ only in case, and the text \
                                     column {} computed from it would be merged by the model's \
                                     engine",
                                    f.column, column.name
                                ),
                            ));
                        }
                    }
                }
                // A rank is a number; values its collation counts as one share it. A key's text
                // parts are checked by rule R2 itself (`planner/relationships.rs`). Microseconds
                // are numbers.
                ColumnDefinition::Key { .. }
                | ColumnDefinition::ComputedKey { .. }
                | ColumnDefinition::Rank { .. }
                | ColumnDefinition::Microseconds { .. } => {}
                // The lookup lower-cases the member, and the area id it yields has no case
                // variants; the member's own column is checked as a copy.
                ColumnDefinition::Geocode { .. } => {}
            }
        }
        let mut accented = Vec::new();
        let mut unknown_accents = Vec::new();
        for (f, message) in accent {
            match f.non_ascii_count {
                Some(count) => accented.push(format!(
                    "{message}; the staged copy holds {count} distinct values with characters \
                     other than printable ASCII"
                )),
                None if binding.statistics_command.is_some() => {
                    unknown_accents.push(f.column.clone());
                }
                // Without a Lakehouse nothing can say the column is plain ASCII.
                None => accented.push(message),
            }
        }
        accented.sort();
        accented.dedup();
        for message in accented {
            self.block(b::COLLATION.member("accentInsensitive"), None, message);
        }
        unknown_accents.sort();
        unknown_accents.dedup();
        if let (false, Some(command)) = (unknown_accents.is_empty(), &binding.statistics_command) {
            let message = format!(
                "whether {} hold values with characters other than printable ASCII, which a \
                 collation of ICU primary strength may count as one, is not known: the staged \
                 copy's statistics do not count them (run `{command}`)",
                unknown_accents.join(", ")
            );
            self.block(b::STATISTICS.member("missing"), None, message);
        }
        let mut found = Vec::new();
        let mut unknown = Vec::new();
        for (f, message) in concerns {
            match f.has_case_variants() {
                Some(true) => found.push(message),
                Some(false) => {}
                None if binding.statistics_command.is_some() => unknown.push(f.column.clone()),
                None => {}
            }
        }
        found.sort();
        found.dedup();
        for message in found {
            self.block(b::CASE_VARIANTS.raise(), None, message);
        }
        unknown.sort();
        unknown.dedup();
        if let (false, Some(command)) = (unknown.is_empty(), &binding.statistics_command) {
            let message = format!(
                "whether {} hold values that differ only in case is not known: the staged \
                 copy's statistics do not count them (run `{command}`)",
                unknown.join(", ")
            );
            self.block(b::STATISTICS.member("missing"), None, message);
        }
    }
}

fn accent_collation_clause(f: &BoundColumn) -> String {
    if let Some(name) = f.collation.as_deref()
        && case_rule(name).is_none()
    {
        format!(
            "the collation {name}, which may count letters that differ only in accents as one \
             (the planner read only its S1 token, ICU's primary strength)"
        )
    } else {
        format!(
            "{}, which counts letters that differ only in accents as one",
            collation_text(f)
        )
    }
}

fn collation_text(f: &BoundColumn) -> String {
    match &f.collation {
        Some(name) if case_rule(name).is_some() => format!("Tableau's collation {name}"),
        Some(name) => format!("the collation {name}, which the planner does not read,"),
        None => "Tableau's default collation".to_owned(),
    }
}

/// The model columns of `table` whose text the query's result shows: each grouping column of
/// the result, and each column whose text reaches a text column of the result through a
/// measure, a table calculation, a level-of-detail value the query computes or a computed
/// dimension. Only text-valued sub-expressions are followed: a condition, a comparison or a
/// count reads a column without showing it.
fn shown_text(query: &QueryPlan, table: &str) -> BTreeSet<String> {
    let mut walk = TextWalk {
        query,
        table,
        shown: BTreeSet::new(),
        cells: BTreeSet::new(),
    };
    for column in &query.result {
        walk.source(&column.source, column.value_type);
    }
    walk.shown
}

struct TextWalk<'q> {
    query: &'q QueryPlan,
    table: &'q str,
    shown: BTreeSet<String>,
    /// The measures and table calculations already followed, by name.
    cells: BTreeSet<&'q str>,
}

impl<'q> TextWalk<'q> {
    fn source(&mut self, source: &'q ResultSource, value_type: ScalarType) {
        match source {
            ResultSource::GroupBy { column } => {
                if let Some(computed) = self
                    .query
                    .computed_dimensions
                    .iter()
                    .find(|d| &d.column == column)
                {
                    if computed.expr.value_type == ScalarType::String {
                        self.expr(&computed.expr);
                    }
                } else if column.table == self.table {
                    self.shown.insert(column.column.clone());
                }
            }
            ResultSource::Measure { name } | ResultSource::TableCalc { name } => {
                if value_type == ScalarType::String {
                    self.cell(name);
                }
            }
            ResultSource::MeasureValues { members } => {
                for member in members {
                    if let ResultSource::Measure { name } | ResultSource::TableCalc { name } =
                        &member.source
                    {
                        self.cell(name);
                    }
                }
            }
            ResultSource::Parameter { .. } | ResultSource::MeasureNames | ResultSource::Grain => {}
        }
    }

    /// A measure or table calculation, by name, when it is text.
    fn cell(&mut self, name: &'q str) {
        if !self.cells.insert(name) {
            return;
        }
        if let Some(measure) = self.query.measures.iter().find(|m| m.name == name) {
            self.expr(&measure.expr);
        } else if let Some(calc) = self.query.table_calcs.iter().find(|t| t.name == name) {
            match &calc.expr {
                Some(expr) => self.expr(expr),
                None if !calc.measure.is_empty() => self.cell(&calc.measure),
                None => {}
            }
        }
    }

    fn expr(&mut self, expr: &'q TypedExpr) {
        if expr.value_type != ScalarType::String {
            return;
        }
        match &expr.node {
            ExprNode::Column { column } => {
                if column.table == self.table {
                    self.shown.insert(column.column.clone());
                }
            }
            ExprNode::Lod { name } => {
                if let Some(lod) = self.query.lods.iter().find(|l| &l.name == name) {
                    match &lod.realization {
                        LodRealization::Query { body, .. } => self.expr(body),
                        LodRealization::Column { column } => {
                            if column.table == self.table {
                                self.shown.insert(column.column.clone());
                            }
                        }
                    }
                }
            }
            ExprNode::Cell { name } => self.cell(name),
            ExprNode::Source { .. } | ExprNode::Literal { .. } | ExprNode::Parameter { .. } => {}
            ExprNode::Unary { operand, .. } => self.expr(operand),
            ExprNode::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            ExprNode::If {
                branches,
                otherwise,
            } => {
                for branch in branches {
                    self.expr(&branch.then);
                }
                if let Some(otherwise) = otherwise {
                    self.expr(otherwise);
                }
            }
            ExprNode::Call { args, .. } => {
                for arg in args {
                    self.expr(arg);
                }
            }
            ExprNode::Aggregate { arg, .. } => self.expr(arg),
            ExprNode::Window { arg, .. } => self.expr(arg),
        }
    }
}
