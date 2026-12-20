//! Node constructors and type rules: what type and nullability each node has.

use rfm_ir::plan::{DayOfWeek, ExprNode, Literal, ScalarFunction, ScalarType, TypedExpr};
use rfm_ir::semantic::{AggregateFunction, DataSourceInfo, DatePart};

use super::Lowered;
pub(crate) fn typed(value_type: ScalarType, nullable: bool, node: ExprNode) -> TypedExpr {
    TypedExpr {
        value_type,
        nullable,
        node,
    }
}

/// The type of `function(arg)`.
pub(crate) const fn aggregate_type(function: AggregateFunction, arg: ScalarType) -> ScalarType {
    match function {
        AggregateFunction::Count | AggregateFunction::CountD => ScalarType::Integer,
        AggregateFunction::Avg
        | AggregateFunction::Median
        | AggregateFunction::Stdev
        | AggregateFunction::StdevP
        | AggregateFunction::Var
        | AggregateFunction::VarP => ScalarType::Real,
        AggregateFunction::Sum
        | AggregateFunction::Min
        | AggregateFunction::Max
        | AggregateFunction::Attribute
        | AggregateFunction::Collect => arg,
    }
}

pub(crate) fn aggregate_node(function: AggregateFunction, arg: TypedExpr) -> TypedExpr {
    let value_type = aggregate_type(function, arg.value_type);
    let nullable = !matches!(
        function,
        AggregateFunction::Count | AggregateFunction::CountD
    );
    typed(
        value_type,
        nullable,
        ExprNode::Aggregate {
            function,
            arg: Box::new(arg),
            percentile: None,
        },
    )
}

/// The first month of a fiscal year, as the planner reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FiscalStart {
    /// A month, 1 (the calendar year) to 12.
    Month(u8),
    /// A value the planner cannot read.
    Unknown,
}

impl FiscalStart {
    /// The start a data source or a field writes: a month number, 1 to 12, or an English
    /// month name (Tableau writes `april` on a data source and `4` on a field). Absent is
    /// January.
    pub(crate) fn parse(text: Option<&str>) -> Self {
        const MONTHS: [&str; 12] = [
            "january",
            "february",
            "march",
            "april",
            "may",
            "june",
            "july",
            "august",
            "september",
            "october",
            "november",
            "december",
        ];
        let Some(text) = text.map(str::trim) else {
            return Self::Month(1);
        };
        if let Ok(n) = text.parse::<u8>() {
            return if (1..=12).contains(&n) {
                Self::Month(n)
            } else {
                Self::Unknown
            };
        }
        let lower = text.to_ascii_lowercase();
        MONTHS
            .iter()
            .position(|m| *m == lower || (lower.len() == 3 && m.starts_with(&lower)))
            .and_then(|i| u8::try_from(i + 1).ok())
            .map_or(Self::Unknown, Self::Month)
    }

    /// The first month when the fiscal year is not the calendar year.
    pub(crate) const fn fiscal(self) -> Option<u8> {
        match self {
            Self::Month(m) if m > 1 => Some(m),
            _ => None,
        }
    }
}

/// The date settings of a data source that date parts depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DateSettings {
    /// The first day of the week; `None` when the data source names a day the planner does
    /// not know.
    pub week_start: Option<DayOfWeek>,
    /// The first month of the fiscal year.
    pub fiscal: FiscalStart,
    /// The date part reads a field that sets a fiscal year start other than [`Self::fiscal`]:
    /// which of the two a calculation's date part uses is not known, so its fiscal parts
    /// block. [`Self::of`] sets it when any field of the data source does; a calculation's
    /// call narrows it to the fields its date arguments name (`expr/calls.rs`,
    /// `fiscal_settings`). A date part on a shelf reads the field's own (see
    /// [`Self::for_field`]).
    pub fiscal_per_field: bool,
}

impl DateSettings {
    /// No date options: weeks start on Sunday and the fiscal year is the calendar year. Sunday
    /// is what the oracle shows for data sources that set no start of week.
    pub const DEFAULT: Self = Self {
        week_start: Some(DayOfWeek::Sunday),
        fiscal: FiscalStart::Month(1),
        fiscal_per_field: false,
    };

    /// The settings of a data source.
    pub(crate) fn of(info: &DataSourceInfo) -> Self {
        let week_start = match &info.start_of_week {
            None => Some(DayOfWeek::Sunday),
            Some(day) => DayOfWeek::from_name(day),
        };
        let fiscal = FiscalStart::parse(info.fiscal_year_start.as_deref());
        let fiscal_per_field = info
            .field_fiscal_year_starts
            .values()
            .any(|m| FiscalStart::parse(Some(m)) != fiscal);
        Self {
            week_start,
            fiscal,
            fiscal_per_field,
        }
    }

    /// The settings of a date part of the field `name` of the data source on a shelf: the
    /// field's own fiscal year start when it sets one.
    pub(crate) fn for_field(self, info: Option<&DataSourceInfo>, name: &str) -> Self {
        let own = info.and_then(|i| i.field_fiscal_year_starts.get(name));
        Self {
            fiscal: own.map_or(self.fiscal, |m| FiscalStart::parse(Some(m))),
            fiscal_per_field: false,
            ..self
        }
    }

    /// The first day of the week. Read only for the week parts, which [`Self::blocks`] refuses
    /// when the day is unknown.
    pub(crate) fn start(self) -> DayOfWeek {
        self.week_start.unwrap_or(DayOfWeek::Sunday)
    }

    /// The blocker member (`datePart:<member>`) when these settings decide `part` in a way the
    /// planner does not reproduce: an unknown start of week for the week parts; a fiscal year
    /// start the planner cannot read, or that a field sets apart from its data source, for
    /// the year, quarter and week parts.
    pub(crate) const fn blocks(self, part: DatePart) -> Option<&'static str> {
        let week = matches!(part, DatePart::Week | DatePart::Weekday);
        if week && self.week_start.is_none() {
            return Some("StartOfWeek");
        }
        // Only the calendar-year encoding of the combined month/year key is established.
        if matches!(part, DatePart::My) && !matches!(self.fiscal, FiscalStart::Month(1)) {
            return Some("FiscalYear");
        }
        if matches!(part, DatePart::Year | DatePart::Quarter | DatePart::Week) {
            if matches!(self.fiscal, FiscalStart::Unknown) {
                return Some("FiscalYear");
            }
            if self.fiscal_per_field {
                return Some("FiscalYearPerField");
            }
        }
        None
    }

    /// [`Self::blocks`], and any fiscal year for the year, quarter and week parts: for the
    /// functions whose fiscal form no rule states (`DATEDIFF`, `DATENAME`).
    pub(crate) const fn blocks_fiscal(self, part: DatePart) -> Option<&'static str> {
        if let Some(member) = self.blocks(part) {
            return Some(member);
        }
        if self.fiscal.fiscal().is_some()
            && matches!(part, DatePart::Year | DatePart::Quarter | DatePart::Week)
        {
            return Some("FiscalYear");
        }
        None
    }
}

/// A date part or truncation node, or `None` when the part does not apply to the type. Week
/// parts count weeks from the settings' start of week; the year, quarter and week parts and
/// the year and quarter truncations follow the fiscal year (`docs/architecture.md`, "Dates
/// and time"). The settings must not block `part` ([`DateSettings::blocks`]).
pub(crate) fn date_node(
    is_part: bool,
    part: DatePart,
    settings: DateSettings,
    arg: TypedExpr,
) -> Option<TypedExpr> {
    let t = arg.value_type;
    if !t.is_temporal() {
        return None;
    }
    if part == DatePart::Mdy || (!is_part && part == DatePart::My) {
        return None;
    }
    let start = settings.start();
    let fiscal = settings.fiscal.fiscal();
    let time_part = matches!(part, DatePart::Hour | DatePart::Minute | DatePart::Second);
    let nullable = arg.nullable;
    if is_part {
        let function = match (part, fiscal) {
            (DatePart::Week, None) => ScalarFunction::Week { start },
            (DatePart::Week, Some(month)) => ScalarFunction::FiscalWeek {
                start: month,
                week_start: start,
            },
            // Numbered from Sunday whatever the data source's start of week, which only orders
            // the weekdays (`docs/spikes/functions.md`, "Weeks and weekdays").
            (DatePart::Weekday, _) => ScalarFunction::Weekday {
                start: DayOfWeek::Sunday,
            },
            (DatePart::Year | DatePart::Quarter, Some(month)) => {
                ScalarFunction::FiscalDatePart { part, start: month }
            }
            _ => ScalarFunction::DatePart { part },
        };
        Some(call_node(
            ScalarType::Integer,
            nullable,
            function,
            vec![arg],
        ))
    } else {
        if time_part && t == ScalarType::Date {
            return None;
        }
        let function = match (part, fiscal) {
            // Weeks are not fiscal: the start of the week is the same in either calendar.
            (DatePart::Week, _) => ScalarFunction::WeekTrunc { start },
            // Tableau truncates to the day; no mapping states it.
            (DatePart::Weekday, _) => return None,
            (DatePart::Year | DatePart::Quarter, Some(month)) => {
                ScalarFunction::FiscalDateTrunc { part, start: month }
            }
            _ => ScalarFunction::DateTrunc { part },
        };
        Some(call_node(t, nullable, function, vec![arg]))
    }
}

pub(super) fn call_node(
    value_type: ScalarType,
    nullable: bool,
    function: ScalarFunction,
    args: Vec<TypedExpr>,
) -> TypedExpr {
    typed(value_type, nullable, ExprNode::Call { function, args })
}

pub(super) fn literal(value_type: ScalarType, value: Literal) -> Lowered {
    Lowered::typed(typed(value_type, false, ExprNode::Literal { value }))
}

pub(super) fn retype(lowered: Lowered, value_type: ScalarType) -> TypedExpr {
    TypedExpr {
        value_type,
        ..lowered.expr
    }
}

/// The expression with the given result type: an untyped null takes it; an integer widened to
/// real keeps its node (both engines widen implicitly).
pub(super) fn coerce(lowered: Lowered, value_type: ScalarType) -> TypedExpr {
    if lowered.untyped_null {
        return retype(lowered, value_type);
    }
    let mut expr = lowered.expr;
    if expr.value_type == ScalarType::Integer && value_type == ScalarType::Real {
        expr.value_type = ScalarType::Real;
    }
    expr
}

pub(super) fn type_name(t: ScalarType) -> &'static str {
    match t {
        ScalarType::Boolean => "boolean",
        ScalarType::Integer => "integer",
        ScalarType::Real => "real",
        ScalarType::String => "string",
        ScalarType::Date => "date",
        ScalarType::DateTime => "datetime",
    }
}
