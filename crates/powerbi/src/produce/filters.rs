//! Validate the saved filter tree before making it available to the DAX writer.

use std::collections::{BTreeMap, BTreeSet};

use crate::inventory::{ComparisonKind, FieldKind, Page, Predicate, Scalar, Visual};
use crate::{Limit, List};

use super::query::{Context, Field, numeric};
use super::{Refusal, RefusalKind as R, first};

pub(super) struct Filter<'a> {
    pub(super) column: Field<'a>,
    pub(super) conditions: Vec<Condition<'a>>,
}

pub(super) struct Condition<'a> {
    pub(super) source: Scope<'a>,
    pub(super) test: Test<'a>,
}

#[derive(Clone, Copy)]
pub(super) enum Scope<'a> {
    Report,
    Page,
    Visual,
    Slicer(&'a str),
}

#[derive(Clone, Copy)]
pub(super) enum Literal<'a> {
    Null,
    Text(&'a str),
    Boolean(bool),
    Integer(i64),
    Decimal(&'a str),
    DateTime(&'a str),
}

pub(super) enum Test<'a> {
    In(Vec<Literal<'a>>),
    Equal(Literal<'a>),
    Not(Box<Self>),
    And([Box<Self>; 2]),
    Or([Box<Self>; 2]),
}

pub(super) fn compile<'a>(
    ctx: &Context<'a>,
    page: &'a Page,
    visual: &'a Visual,
) -> Result<Result<Vec<Filter<'a>>, Refusal>, Limit> {
    let mut output = Columns::default();
    let mut refusal = None;
    for (scope, filters, name) in [
        (Scope::Report, &ctx.inv.report.filters, "report"),
        (Scope::Page, &page.filters, "page"),
        (Scope::Visual, &visual.filters, "visual"),
    ] {
        for filter in ctx.b.visits(filters.iter()) {
            let Some(predicate) = &filter?.predicate else {
                continue;
            };
            let mut reason = None;
            inspect(ctx, predicate, Some(name), &mut reason)?;
            if reason.is_none() {
                match test(ctx, predicate).map_err(|why| why.detail(name)) {
                    Ok((field, test)) => output.add(
                        field,
                        Condition {
                            source: scope,
                            test,
                        },
                    ),
                    Err(why) => reason = Some(why),
                }
            }
            first(&mut refusal, reason);
        }
    }

    for slicer in ctx.b.visits(page.visuals.iter()) {
        let slicer = slicer?;
        let Some(predicate) = readable_selection(slicer) else {
            continue;
        };
        let mut reason = None;
        inspect(ctx, predicate, None, &mut reason)?;
        if let Some(reason) = reason {
            first(&mut refusal, Some(reason));
            continue;
        }
        let Some(name) = slicer.name.as_deref() else {
            continue;
        };
        match selection(ctx, page, slicer, visual, predicate)? {
            Some((column, test)) => output.add(
                column,
                Condition {
                    source: Scope::Slicer(name),
                    test,
                },
            ),
            None => first(&mut refusal, Some(R::SlicerSelection.detail(name))),
        }
    }
    Ok(refusal.map_or(Ok(output.filters), Err))
}

#[derive(Default)]
struct Columns<'a> {
    index: BTreeMap<(&'a str, &'a str), usize>,
    filters: Vec<Filter<'a>>,
}

impl<'a> Columns<'a> {
    fn add(&mut self, field: Field<'a>, condition: Condition<'a>) {
        let i = *self
            .index
            .entry((field.table, field.name))
            .or_insert_with(|| {
                let i = self.filters.len();
                self.filters.push(Filter {
                    column: field,
                    conditions: vec![],
                });
                i
            });
        self.filters[i].conditions.push(condition);
    }
}

fn inspect(
    ctx: &Context<'_>,
    predicate: &Predicate,
    scope: Option<&str>,
    reason: &mut Option<Refusal>,
) -> Result<(), Limit> {
    ctx.b.reserve(256)?;
    let field = match predicate {
        Predicate::Not { expression } => return inspect(ctx, expression, scope, reason),
        Predicate::And { left, right } | Predicate::Or { left, right } => {
            inspect(ctx, left, scope, reason)?;
            return inspect(ctx, right, scope, reason);
        }
        Predicate::In { field, values } => {
            for value in ctx.b.visits(values.iter()) {
                charge_literal(ctx, value?)?;
            }
            field
        }
        Predicate::Comparison { field, value, .. } => {
            charge_literal(ctx, value)?;
            field
        }
        Predicate::Between { field, .. }
        | Predicate::Contains { field, .. }
        | Predicate::StartsWith { field, .. } => field,
        Predicate::TopN {
            field,
            selected,
            order_by,
            ..
        } => {
            first(reason, ctx.model_refusal(selected));
            first(reason, ctx.model_refusal(order_by));
            field
        }
    };
    ctx.b
        .reserve((field.entity.len() + field.name.len()) as u64 * 8)?;
    first(reason, ctx.model_refusal(field));
    if let Some(scope) = scope
        && (field.kind == FieldKind::Measure || field.aggregate.is_some())
    {
        first(reason, Some(R::FilterOnMeasure.detail(scope)));
    }
    Ok(())
}

fn charge_literal(ctx: &Context<'_>, value: &Scalar) -> Result<(), Limit> {
    let len = match value {
        Scalar::Text(s) | Scalar::DateTime(s) | Scalar::Decimal(s) => s.len(),
        _ => 32,
    };
    ctx.b.work(len)?;
    ctx.b.reserve(128 + len as u64 * 8)
}

fn test<'a>(ctx: &Context<'a>, predicate: &'a Predicate) -> Result<(Field<'a>, Test<'a>), R> {
    match predicate {
        Predicate::In { field, values } if !values.is_empty() && field.aggregate.is_none() => {
            let field = ctx.resolve(field).ok_or(R::FilterForm)?;
            let literals = values
                .iter()
                .map(|value| literal(field, value))
                .collect::<Result<_, _>>()?;
            Ok((field, Test::In(literals)))
        }
        Predicate::Comparison {
            field,
            operator: ComparisonKind::Equal,
            value,
        } if field.aggregate.is_none() => {
            let field = ctx.resolve(field).ok_or(R::FilterForm)?;
            let lit = literal(field, value)?;
            if matches!(
                lit,
                Literal::Text("") | Literal::Integer(0) | Literal::Boolean(false)
            ) || matches!(lit, Literal::Decimal(s) if number_key(s).as_deref() == Some("0"))
                || matches!(lit, Literal::DateTime(s) if &s[..10] == "1899-12-30" && &s[11..] == "00:00:00")
            {
                return Err(R::FilterLiteral);
            }
            Ok((field, Test::Equal(lit)))
        }
        Predicate::Not { expression } => {
            let (field, child) = test(ctx, expression)?;
            Ok((field, Test::Not(Box::new(child))))
        }
        Predicate::And { left, right } | Predicate::Or { left, right } => {
            let left = test(ctx, left);
            let right = test(ctx, right);
            match (left, right) {
                (Ok((field, a)), Ok((other, b))) if field == other => {
                    let pair = [Box::new(a), Box::new(b)];
                    let test = if matches!(predicate, Predicate::And { .. }) {
                        Test::And(pair)
                    } else {
                        Test::Or(pair)
                    };
                    Ok((field, test))
                }
                (Err(a), Err(b)) => Err(a.min(b)),
                (Err(why), _) | (_, Err(why)) => Err(why),
                _ => Err(R::FilterForm),
            }
        }
        _ => Err(R::FilterForm),
    }
}

fn literal<'a>(field: Field<'_>, value: &'a Scalar) -> Result<Literal<'a>, R> {
    if matches!(value, Scalar::Null) {
        return Ok(Literal::Null);
    }
    let t = field.data_type.ok_or(R::FilterLiteral)?;
    match value {
        Scalar::Text(s) if t.eq_ignore_ascii_case("string") => Ok(Literal::Text(s)),
        Scalar::Integer(n) if numeric(t) => Ok(Literal::Integer(*n)),
        Scalar::Decimal(s) if numeric(t) && number_key(s).is_some() => Ok(Literal::Decimal(s)),
        Scalar::Boolean(b) if t.eq_ignore_ascii_case("boolean") => Ok(Literal::Boolean(*b)),
        Scalar::DateTime(s) if t.eq_ignore_ascii_case("dateTime") && s.len() == 19 => {
            Ok(Literal::DateTime(s))
        }
        _ => Err(R::FilterLiteral),
    }
}

fn readable_selection(visual: &Visual) -> Option<&Predicate> {
    let selection = visual.selection.as_ref()?;
    if selection.refused_by.is_some() || selection.binding_blocker.is_some() {
        return None;
    }
    selection.predicate.as_ref()
}

fn selection<'a>(
    ctx: &Context<'a>,
    page: &'a Page,
    slicer: &'a Visual,
    target: &'a Visual,
    predicate: &'a Predicate,
) -> Result<Option<(Field<'a>, Test<'a>)>, Limit> {
    for edge in ctx.b.visits(page.interactions.iter()) {
        let edge = edge?;
        if slicer.name.as_ref() == Some(&edge.source) && target.name.as_ref() == Some(&edge.target)
        {
            return Ok(None);
        }
    }
    let Predicate::In { field, .. } = predicate else {
        return Ok(None);
    };
    if field.kind != FieldKind::Column {
        return Ok(None);
    }
    let Ok((field, Test::In(values))) = test(ctx, predicate) else {
        return Ok(None);
    };
    if let Some(peers) = slicer
        .sync
        .as_ref()
        .and_then(|sync| ctx.slicers.get(sync.name.as_str()))
    {
        let keys = values.iter().copied().map(key).collect::<BTreeSet<_>>();
        for peer in ctx.b.visits(peers.iter().copied()) {
            let peer = peer?;
            if std::ptr::eq(slicer, peer) {
                continue;
            }
            let Some(other) = readable_selection(peer) else {
                continue;
            };
            let Predicate::In {
                field: other_field,
                values,
            } = other
            else {
                return Ok(None);
            };
            if ctx.resolve(other_field) != Some(field) || other_field.aggregate.is_some() {
                return Ok(None);
            }
            if !same_selection(ctx, field, values, &keys)? {
                return Ok(None);
            }
        }
    }
    Ok(Some((field, Test::In(values))))
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key<'a> {
    Null,
    Text(&'a str),
    Boolean(bool),
    Number(String),
    Date(&'a str, &'a str),
}

fn key(value: Literal<'_>) -> Key<'_> {
    match value {
        Literal::Null => Key::Null,
        Literal::Text(s) => Key::Text(s),
        Literal::Boolean(b) => Key::Boolean(b),
        Literal::Integer(n) => Key::Number(number_key(&format!("{n}")).unwrap_or_default()),
        Literal::Decimal(s) => Key::Number(number_key(s).unwrap_or_default()),
        Literal::DateTime(s) => Key::Date(&s[..10], &s[11..]),
    }
}

fn same_selection<'a>(
    ctx: &Context<'a>,
    field: Field<'a>,
    values: &'a List<Scalar>,
    keys: &BTreeSet<Key<'a>>,
) -> Result<bool, Limit> {
    let mut other = BTreeSet::new();
    for value in ctx.b.visits(values.iter()) {
        let value = value?;
        charge_literal(ctx, value)?;
        let Ok(value) = literal(field, value) else {
            return Ok(false);
        };
        let value = key(value);
        if !keys.contains(&value) {
            return Ok(false);
        }
        other.insert(value);
    }
    Ok(other.len() == keys.len())
}

// Use a decimal significand and exponent, not f64: rounded integers could hide a conflict.
fn number_key(s: &str) -> Option<String> {
    let (mantissa, exponent) = match s.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i64>().ok()?),
        None => (s, 0),
    };
    let mantissa = mantissa.trim_start_matches(['-', '+']);
    let (whole, fractional) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fractional}");
    let significant = digits.trim_start_matches('0').trim_end_matches('0');
    if significant.is_empty() {
        return Some(super::owned("0"));
    }
    let exponent = exponent
        .checked_sub(i64::try_from(fractional.len()).ok()?)?
        .checked_add(i64::try_from(digits.len() - digits.trim_end_matches('0').len()).ok()?)?;
    let sign = if s.starts_with('-') { "-" } else { "" };
    Some(format!("{sign}{significant}e{exponent}"))
}
