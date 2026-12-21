use rfm_ir::data_app::PageFilter;

use super::entities::{Source, unbracket};
use super::{AssemblyError, Build, projection};
use crate::inventory::{
    Design, ExternalSource, HeldAs, InventoryEntry, Query, QueryDesign, SqlSource,
};
use crate::model::FormQueryExpression;
use crate::query_design::{
    FORM_QUERY_EXTERNAL_CLAUSE, FORM_QUERY_PARAMETERS, FORM_QUERY_UNMAPPED_REFERENCE,
    UNPROVED_FORM_QUERY,
};
use crate::statement::{
    ExpressionClause, ExpressionFailure, ExpressionProblem, expression_problem, has_form_reference,
    select_equality_filter, select_inputs, select_problem, sql_text_call_problem,
};
use crate::working::Vec;
use crate::{Spent, codes};

const MAX_QUERY_DEPTH: usize = 32;
const EXTERNAL: &str = "external source or locality could not be established";
const DEPTH_LIMIT: &str = "external source: query dependency depth limit";
const FORM_REFERENCE: &str = "form reference did not become a page filter";

#[derive(Clone, Copy)]
enum Proof<'a> {
    Local(usize),
    Refused(&'static str),
    LinkedInput(&'a str),
    Expression {
        query: Option<&'a str>,
        problem: ExpressionProblem<'a>,
    },
}

#[derive(Clone, Copy)]
pub(super) enum SourceUse<'a> {
    Record(&'a str),
    Control(&'a str),
}

impl Build<'_> {
    pub(super) fn source_filter<'q>(
        &'q self,
        form: &Design,
        using: SourceUse<'_>,
        source: Source<'q>,
    ) -> Result<Option<PageFilter>, AssemblyError> {
        let filter = if let (SourceUse::Record(_), Source::Query(query)) = (using, source) {
            self.query_filter(query, form)?
        } else {
            None
        };
        match self.source_proof(
            source,
            filter.as_ref().map(|filter| (form, filter)),
            &mut Vec::new(),
        )? {
            Proof::Refused(reason) => Err(self.source_refusal(form, using, reason)?),
            Proof::LinkedInput(name) => {
                self.budget.charge_text(
                    name.len()
                        .saturating_mul(10)
                        .saturating_add(EXTERNAL.len() + 16),
                )?;
                let reason = format!("{EXTERNAL}: linked input {name:?}");
                Err(self.source_refusal(form, using, &reason)?)
            }
            Proof::Expression { query, problem } => {
                Err(self.expression_refusal(form, using, query, problem)?)
            }
            Proof::Local(_) => Ok(filter),
        }
    }

    pub(super) fn linked_source(&self, name: &str) -> Result<bool, Spent> {
        self.budget.work(name.len())?;
        let name = unbracket(name.trim());
        for entry in self.budget.visits(&self.inventory.linked_tables) {
            let candidate = match entry? {
                InventoryEntry::Read(table) => Some(&table.name),
                InventoryEntry::NotRead(table) => table.name.as_ref(),
            };
            if candidate.is_some_and(|candidate| {
                projection::same(self.budget, candidate.as_str(), name) == Some(true)
            }) {
                return Ok(true);
            }
        }
        self.budget.check()?;
        Ok(false)
    }

    pub(super) fn source_refusal(
        &self,
        form: &Design,
        using: SourceUse<'_>,
        reason: &str,
    ) -> Result<AssemblyError, Spent> {
        let (kind, name) = match using {
            SourceUse::Record(name) => ("record source", name),
            SourceUse::Control(name) => ("control", name),
        };
        self.budget.charge_text(
            form.name
                .as_str()
                .len()
                .saturating_add(name.len())
                .saturating_mul(10)
                .saturating_add(reason.len() + 48),
        )?;
        Ok(AssemblyError::Unsupported(format!(
            "{}: form {:?}, {kind} {name:?}: {reason}",
            codes::REFUSED_FORM_SOURCE.as_str(),
            form.name.as_str(),
        )))
    }

    fn expression_refusal(
        &self,
        form: &Design,
        using: SourceUse<'_>,
        query: Option<&str>,
        problem: ExpressionProblem<'_>,
    ) -> Result<AssemblyError, Spent> {
        let query = query.unwrap_or("inline row source");
        let clause = problem.clause.label();
        let name_len = match problem.failure {
            ExpressionFailure::Syntax => 0,
            ExpressionFailure::Unresolved(name)
            | ExpressionFailure::TextCall(name)
            | ExpressionFailure::VbaCall(name) => name.len(),
        };
        self.budget.charge_text(
            (query.len() + name_len)
                .saturating_mul(10)
                .saturating_add(130),
        )?;
        let call_reason = |name: &str, tail: &str| {
            if problem.clause == ExpressionClause::Sql {
                format!("calls {name:?} in {}, {tail}", query.escape_debug())
            } else {
                format!(
                    "calls {name:?} in {clause} of {}, {tail}",
                    query.escape_debug(),
                )
            }
        };
        let reason = match problem.failure {
            ExpressionFailure::Syntax => {
                format!(
                    "unsupported expression syntax in {clause} of {}",
                    query.escape_debug()
                )
            }
            ExpressionFailure::Unresolved(name) => format!(
                "unresolved name {name:?} in {clause} of {}; could not prove it as an input field or mapped filter",
                query.escape_debug(),
            ),
            ExpressionFailure::TextCall(name) if name.eq_ignore_ascii_case("Eval") => {
                call_reason(name, "whose argument is text the tool does not read")
            }
            ExpressionFailure::TextCall(name) => call_reason(
                name,
                "whose table and criteria are text the tool does not read",
            ),
            ExpressionFailure::VbaCall(name) => call_reason(
                name,
                "a function defined in the database's VBA; the app does not run VBA",
            ),
        };
        self.source_refusal(form, using, &reason)
    }

    fn declared_vba_function(&self, name: &str) -> Result<bool, Spent> {
        let functions = &self.inventory.vba_functions;
        if functions.is_empty() {
            return Ok(false);
        }
        let name = projection::folded(self.budget, name.trim_end_matches('$'))?;
        self.budget.ordered_probe(functions.len(), name.len())?;
        Ok(functions.contains_key(name.as_str()))
    }

    fn source_proof<'q>(
        &'q self,
        source: Source<'q>,
        mapped_filter: Option<(&Design, &PageFilter)>,
        active: &mut Vec<&'q Query>,
    ) -> Result<Proof<'q>, Spent> {
        let budget = self.budget;
        let query = match source {
            Source::Table(table) => {
                return Ok(if self.linked_source(table.name.as_str())? {
                    Proof::Refused(EXTERNAL)
                } else {
                    Proof::Local(0)
                });
            }
            Source::Rows { text, .. } => return self.sql_proof(text, None, active),
            Source::Query(query) => query,
        };
        let name = query.name.as_str();
        let evidence = &self.inventory.form_query_evidence;
        budget.ordered_probe(evidence.len(), name.len())?;
        let evidence = evidence.get(name);
        let blocked = evidence.map_or(0, |proof| proof.blockers);
        if query.declares_parameters {
            return Ok(Proof::Refused("parameters are declared"));
        }
        if query.has_connection_string {
            return Ok(Proof::Refused("a connection string is present"));
        }
        let text = query
            .design
            .as_ref()
            .and_then(|design| design.filter.as_ref())
            .map_or("", |filter| filter.as_str());
        if blocked & FORM_QUERY_UNMAPPED_REFERENCE != 0
            || (mapped_filter.is_none() && has_form_reference(budget, text)?)
            || self.unmapped_engine_reference(query, mapped_filter)?
        {
            return Ok(Proof::Refused(FORM_REFERENCE));
        }
        if blocked & FORM_QUERY_PARAMETERS != 0 {
            return Ok(Proof::Refused("parameters are declared"));
        }
        if query.external_source == ExternalSource::External
            || blocked & (FORM_QUERY_EXTERNAL_CLAUSE | UNPROVED_FORM_QUERY) != 0
        {
            return Ok(Proof::Refused(EXTERNAL));
        }
        budget.step(active.len() as u64)?;
        if active.iter().any(|prior| std::ptr::eq(*prior, query)) {
            return Ok(Proof::Refused("external source: query dependency cycle"));
        }
        if active.len() == MAX_QUERY_DEPTH {
            return Ok(Proof::Refused(DEPTH_LIMIT));
        }
        let key = std::ptr::from_ref(query);
        // A mapped filter belongs to the calling form, not to the query's standalone proof.
        if mapped_filter.is_none() {
            let memo = self.proven_query_depths.borrow();
            budget.ordered_probe(memo.len(), size_of::<*const Query>())?;
            if let Some(&height) = memo.get(&key) {
                return Ok(if active.len() + height > MAX_QUERY_DEPTH {
                    Proof::Refused(DEPTH_LIMIT)
                } else {
                    Proof::Local(height)
                });
            }
        }
        budget.record::<&Query>()?;
        active.push(query);
        let inputs = if let Some(design) = &query.design
            && (query.external_source == ExternalSource::Local
                || (query.held_as == HeldAs::DesignTree && query.sql_source == SqlSource::Engine))
        {
            self.design_proof(
                query,
                design,
                evidence
                    .into_iter()
                    .flat_map(|proof| &proof.other_expressions),
                mapped_filter.is_some(),
                active,
            )
        } else if query.external_source == ExternalSource::Local
            && let Some(sql) = &query.sql
        {
            self.sql_proof(sql.as_str(), Some(name), active)
        } else {
            Ok(Proof::Refused(EXTERNAL))
        };
        active.pop();
        let inputs = inputs?;
        let Proof::Local(height) = inputs else {
            return Ok(inputs);
        };
        let height = height + 1;
        if mapped_filter.is_none() {
            let mut memo = self.proven_query_depths.borrow_mut();
            budget.ordered_probe(memo.len(), size_of::<*const Query>())?;
            budget.insert(&mut memo, key, height)?;
        }
        Ok(Proof::Local(height))
    }

    fn unmapped_engine_reference(
        &self,
        query: &Query,
        mapped_filter: Option<(&Design, &PageFilter)>,
    ) -> Result<bool, Spent> {
        let sql = query.sql.as_deref().unwrap_or_default();
        if query.design.is_none() || !has_form_reference(self.budget, sql)? {
            return Ok(false);
        }
        if let Some((form, filter)) = mapped_filter
            && let Some((left, right)) = select_equality_filter(self.budget, sql)?
            && let Some(term) = self.query_filter_term(query, form, left, right)?
        {
            return Ok(filter.terms.as_slice() != [term]);
        }
        Ok(true)
    }

    fn design_proof<'q>(
        &'q self,
        query: &'q Query,
        design: &'q QueryDesign,
        other_expressions: impl Iterator<Item = &'q FormQueryExpression>,
        mapped_filter: bool,
        active: &mut Vec<&'q Query>,
    ) -> Result<Proof<'q>, Spent> {
        let mut height = 0;
        for input in self.budget.visits(&design.inputs) {
            let proof = self.dependency_proof(input?.as_str(), active)?;
            let Proof::Local(input_height) = proof else {
                return Ok(proof);
            };
            height = height.max(input_height);
        }
        let name = query.name.as_str();
        if let Some(sql) = &query.sql
            && let Some(problem) = sql_text_call_problem(self.budget, sql.as_str())?
        {
            return Ok(Proof::Expression {
                query: Some(name),
                problem,
            });
        }
        Ok(
            match self.design_expression_problem(design, other_expressions, mapped_filter)? {
                Some(problem) => Proof::Expression {
                    query: Some(name),
                    problem,
                },
                None => Proof::Local(height),
            },
        )
    }

    fn design_expression_problem<'d>(
        &self,
        design: &'d QueryDesign,
        other_expressions: impl Iterator<Item = &'d FormQueryExpression>,
        mapped_filter: bool,
    ) -> Result<Option<ExpressionProblem<'d>>, Spent> {
        let expressions = design
            .columns
            .iter()
            .map(|column| (&column.expression, ExpressionClause::Field))
            .chain(
                design
                    .joins
                    .iter()
                    .map(|join| (&join.expression, ExpressionClause::Join)),
            )
            .chain(
                design
                    .group_by
                    .iter()
                    .map(|expr| (expr, ExpressionClause::Group)),
            )
            .chain(
                design
                    .order
                    .iter()
                    .map(|order| (&order.expression, ExpressionClause::Order)),
            )
            .chain(other_expressions.map(|expr| (&expr.value, expr.clause)))
            .chain(
                design
                    .filter
                    .iter()
                    .filter(|_| !mapped_filter)
                    .map(|expr| (expr, ExpressionClause::Criterion)),
            );
        for expression in self.budget.visits(expressions) {
            let (expression, clause) = expression?;
            if let Some(problem) = expression_problem(
                self.budget,
                expression.as_str(),
                clause,
                |qualifier, field| {
                    self.entities.proven_input_field(
                        design.inputs.iter().map(|input| input.as_str()),
                        qualifier,
                        field,
                    )
                },
                |name| self.declared_vba_function(name),
            )? {
                return Ok(Some(problem));
            }
        }
        Ok(None)
    }

    fn dependency_proof<'q>(
        &'q self,
        name: &'q str,
        active: &mut Vec<&'q Query>,
    ) -> Result<Proof<'q>, Spent> {
        if self.linked_source(name)? {
            Ok(Proof::LinkedInput(unbracket(name.trim())))
        } else if let Some(source) = self.entities.source(name) {
            self.source_proof(source, None, active)
        } else {
            Ok(Proof::Refused(EXTERNAL))
        }
    }

    fn sql_proof<'q>(
        &'q self,
        text: &'q str,
        query: Option<&'q str>,
        active: &mut Vec<&'q Query>,
    ) -> Result<Proof<'q>, Spent> {
        self.budget.work(text.len())?;
        if starts_with_word(text, "PARAMETERS") {
            return Ok(Proof::Refused("parameters are declared"));
        }
        if has_form_reference(self.budget, text)? {
            return Ok(Proof::Refused(FORM_REFERENCE));
        }
        let mut proof = Proof::Local(0);
        let mut inputs = Vec::new();
        let classification = select_inputs(self.budget, text, |name| {
            if let Proof::Local(height) = proof {
                proof = match self.dependency_proof(name, active)? {
                    Proof::Local(input_height) => {
                        self.budget.record::<&str>()?;
                        inputs.push(name);
                        Proof::Local(height.max(input_height))
                    }
                    refused => refused,
                };
            }
            Ok(())
        })?;
        if !matches!(proof, Proof::Local(_)) {
            return Ok(proof);
        }
        if classification != ExternalSource::Local {
            return Ok(Proof::Refused(EXTERNAL));
        }
        Ok(
            match select_problem(
                self.budget,
                text,
                |qualifier, field| {
                    self.entities
                        .proven_input_field(inputs.iter().copied(), qualifier, field)
                },
                |name| self.declared_vba_function(name),
            )? {
                Some(problem) => Proof::Expression { query, problem },
                None => proof,
            },
        )
    }
}

pub(super) fn starts_with_word(text: &str, keyword: &str) -> bool {
    text.split_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case(keyword))
}
