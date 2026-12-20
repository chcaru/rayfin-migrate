//! Column-instance names (`[sum:Sales:qk]`) and derivations.

use rfm_ir::semantic::{AggregateFunction, DatePart, InstanceDerivation};
use rfm_ir::workbook::Derivation;
use rfm_ir::workbook::reference::{bracket, split_bracketed, unbracket};

/// A column-instance name taken apart: `[pcto:sum:Sales:qk]` is the quick table calc `pcto` of
/// the derivation `sum` of `[Sales]`, quantitative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstanceName {
    /// The derivation prefix (`sum`, `none`, `tmn`, …).
    pub(crate) prefix: String,
    /// The quick-table-calc prefix in front of the derivation (`pcto`, `cum`, …), if any.
    pub(crate) quick: Option<String>,
    /// The base column, bracketed.
    pub(crate) base: String,
    /// The type suffix: `qk` (quantitative), `nk` (nominal), `ok` (ordinal).
    pub(crate) suffix: String,
}

impl InstanceName {
    /// Whether the suffix marks a continuous (quantitative) pill.
    pub(crate) fn continuous(&self) -> Option<bool> {
        match self.suffix.as_str() {
            "qk" => Some(true),
            "nk" | "ok" => Some(false),
            _ => None,
        }
    }
}

/// Parses a column-instance name; `None` when `name` does not have the instance form.
pub(crate) fn parse_instance_name(name: &str) -> Option<InstanceName> {
    let parts = split_bracketed(name)?;
    if parts.len() != 1 {
        return None;
    }
    let inner = unbracket(name);
    let mut pieces: Vec<&str> = inner.split(':').collect();
    // Tableau appends `:<n>` to tell apart instances that would otherwise share a name.
    if pieces.len() > 3
        && pieces
            .last()
            .is_some_and(|last| !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()))
    {
        pieces.pop();
    }
    if pieces.len() < 3 {
        return None;
    }
    let suffix = pieces.pop()?;
    if !matches!(suffix, "qk" | "nk" | "ok") {
        return None;
    }
    let mut prefix = pieces.first().copied()?;
    let mut rest = pieces.get(1..)?;
    let mut quick = None;
    if prefix_derivation(prefix).is_none()
        && rest.len() > 1
        && rest
            .first()
            .is_some_and(|next| prefix_derivation(next).is_some())
    {
        quick = Some(prefix.to_owned());
        prefix = rest.first().copied()?;
        rest = rest.get(1..)?;
    }
    if prefix.is_empty() || rest.is_empty() {
        return None;
    }
    Some(InstanceName {
        prefix: prefix.to_owned(),
        quick,
        base: bracket(&rest.join(":")),
        suffix: suffix.to_owned(),
    })
}

/// The derivation a name prefix stands for; `None` for prefixes outside the vocabulary.
pub(crate) fn prefix_derivation(prefix: &str) -> Option<InstanceDerivation> {
    use AggregateFunction as A;
    use DatePart as P;
    let aggregate = |function| Some(InstanceDerivation::Aggregate { function });
    let part = |part| Some(InstanceDerivation::DatePart { part });
    let trunc = |part| Some(InstanceDerivation::DateTrunc { part });
    match prefix {
        "none" => Some(InstanceDerivation::None),
        "usr" => Some(InstanceDerivation::UserAggregate),
        "io" => Some(InstanceDerivation::SetMembership),
        "sum" => aggregate(A::Sum),
        "avg" => aggregate(A::Avg),
        "min" => aggregate(A::Min),
        "max" => aggregate(A::Max),
        "cnt" => aggregate(A::Count),
        "ctd" => aggregate(A::CountD),
        "med" => aggregate(A::Median),
        "attr" => aggregate(A::Attribute),
        "clct" => aggregate(A::Collect),
        "stdev" => aggregate(A::Stdev),
        "stdevp" => aggregate(A::StdevP),
        "var" => aggregate(A::Var),
        "varp" => aggregate(A::VarP),
        "yr" => part(P::Year),
        "qr" => part(P::Quarter),
        "mn" => part(P::Month),
        "wk" => part(P::Week),
        "wd" => part(P::Weekday),
        "dy" => part(P::Day),
        "hr" => part(P::Hour),
        "mi" => part(P::Minute),
        "sc" => part(P::Second),
        "my" => part(P::My),
        "md" => part(P::Mdy),
        "tyr" => trunc(P::Year),
        "tqr" => trunc(P::Quarter),
        "tmn" => trunc(P::Month),
        "twk" => trunc(P::Week),
        "tdy" => trunc(P::Day),
        "thr" => trunc(P::Hour),
        "tmi" => trunc(P::Minute),
        "tsc" => trunc(P::Second),
        _ => None,
    }
}

/// The typed form of a declared derivation.
pub(crate) fn derivation(derivation: &Derivation) -> InstanceDerivation {
    use AggregateFunction as A;
    use DatePart as P;
    let aggregate = |function| InstanceDerivation::Aggregate { function };
    let part = |part| InstanceDerivation::DatePart { part };
    let trunc = |part| InstanceDerivation::DateTrunc { part };
    match derivation {
        Derivation::None => InstanceDerivation::None,
        Derivation::User => InstanceDerivation::UserAggregate,
        Derivation::InOut => InstanceDerivation::SetMembership,
        Derivation::Sum => aggregate(A::Sum),
        Derivation::Avg => aggregate(A::Avg),
        Derivation::Min => aggregate(A::Min),
        Derivation::Max => aggregate(A::Max),
        Derivation::Count => aggregate(A::Count),
        Derivation::CountD => aggregate(A::CountD),
        Derivation::Median => aggregate(A::Median),
        Derivation::Attribute => aggregate(A::Attribute),
        Derivation::Collect => aggregate(A::Collect),
        Derivation::Stdev => aggregate(A::Stdev),
        Derivation::StdevP => aggregate(A::StdevP),
        Derivation::Var => aggregate(A::Var),
        Derivation::VarP => aggregate(A::VarP),
        Derivation::Year => part(P::Year),
        Derivation::Quarter => part(P::Quarter),
        Derivation::Month => part(P::Month),
        Derivation::Week => part(P::Week),
        Derivation::Weekday => part(P::Weekday),
        Derivation::Day => part(P::Day),
        Derivation::Hour => part(P::Hour),
        Derivation::Minute => part(P::Minute),
        Derivation::Second => part(P::Second),
        Derivation::My => part(P::My),
        Derivation::Mdy => part(P::Mdy),
        Derivation::YearTrunc => trunc(P::Year),
        Derivation::QuarterTrunc => trunc(P::Quarter),
        Derivation::MonthTrunc => trunc(P::Month),
        Derivation::WeekTrunc => trunc(P::Week),
        Derivation::DayTrunc => trunc(P::Day),
        Derivation::HourTrunc => trunc(P::Hour),
        Derivation::MinuteTrunc => trunc(P::Minute),
        Derivation::SecondTrunc => trunc(P::Second),
        Derivation::Unknown(value) => InstanceDerivation::Unknown {
            value: value.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_quick_and_numbered_names() {
        let plain = parse_instance_name("[sum:Sales:qk]").expect("instance");
        assert_eq!(plain.prefix, "sum");
        assert_eq!(plain.base, "[Sales]");
        assert_eq!(plain.quick, None);
        assert_eq!(plain.continuous(), Some(true));

        let quick = parse_instance_name("[pcto:sum:Sales:qk:2]").expect("instance");
        assert_eq!(quick.quick.as_deref(), Some("pcto"));
        assert_eq!(quick.prefix, "sum");
        assert_eq!(quick.base, "[Sales]");

        let colon = parse_instance_name("[none:a:b:nk]").expect("instance");
        assert_eq!(colon.base, "[a:b]");
        assert_eq!(colon.continuous(), Some(false));

        assert_eq!(parse_instance_name("[Sales]"), None);
        assert_eq!(parse_instance_name("[ds].[sum:Sales:qk]"), None);
        assert_eq!(parse_instance_name("[a:b:zz]"), None);
    }

    #[test]
    fn prefixes_and_declared_derivations_agree() {
        assert_eq!(
            prefix_derivation("tmn"),
            Some(derivation(&Derivation::MonthTrunc))
        );
        assert_eq!(
            prefix_derivation("ctd"),
            Some(derivation(&Derivation::CountD))
        );
        assert_eq!(
            prefix_derivation("io"),
            Some(derivation(&Derivation::InOut))
        );
        assert_eq!(prefix_derivation("zz"), None);
        assert_eq!(
            derivation(&Derivation::from_xml("Fancy")),
            InstanceDerivation::Unknown {
                value: "Fancy".to_owned()
            }
        );
    }

    #[test]
    fn month_year_is_the_same_part_from_its_name_and_derivation() {
        let part = InstanceDerivation::DatePart { part: DatePart::My };
        let name = parse_instance_name("[my:Recorded At:ok]").expect("instance");
        assert_eq!(prefix_derivation(&name.prefix), Some(part.clone()));
        assert_eq!(derivation(&Derivation::from_xml("MY")), part);
        assert_eq!(name.continuous(), Some(false));
    }
}
