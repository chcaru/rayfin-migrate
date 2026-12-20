//! The function table: every function in Tableau's public function reference.
//!
//! Built from the category pages of the reference at
//! <https://help.tableau.com/current/pro/desktop/en-us/functions_all_categories.htm> (number,
//! string, date, type conversion, logical, aggregate, user, table calculation, spatial,
//! pass-through and additional functions) and the alphabetical list at
//! <https://help.tableau.com/current/pro/desktop/en-us/functions_all_alphabetical.htm>.
//!
//! A function with several meanings depending on its argument count has one row per overload:
//! `MAX(x)` aggregates while `MAX(a, b)` compares two values row by row, and the window
//! functions take either no window bounds or both. Calls resolve with [`resolve`]; a name that
//! is not in the table is never mapped to another function.

use rfm_ir::calc::{FunctionCategory, ResolvedFunction};

use FunctionCategory as C;

/// One overload of a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FunctionSpec {
    /// The canonical, upper-case name.
    pub name: &'static str,
    /// The documentation category.
    pub category: FunctionCategory,
    /// The minimum number of arguments.
    pub min_args: u8,
    /// The maximum number of arguments; `None` when the function is variadic.
    pub max_args: Option<u8>,
    /// Whether a call aggregates rows.
    pub aggregate: bool,
    /// Whether a call is a table calculation.
    pub table_calculation: bool,
    /// Whether the result depends on the clock.
    pub clock: bool,
    /// Whether the result depends on the signed-in user.
    pub user: bool,
}

impl FunctionSpec {
    const fn new(name: &'static str, category: FunctionCategory, min: u8, max: u8) -> Self {
        Self {
            name,
            category,
            min_args: min,
            max_args: Some(max),
            aggregate: matches!(category, C::Aggregate),
            table_calculation: matches!(category, C::TableCalculation),
            clock: false,
            user: matches!(category, C::User),
        }
    }

    const fn variadic(mut self) -> Self {
        self.max_args = None;
        self
    }

    const fn aggregate(mut self) -> Self {
        self.aggregate = true;
        self
    }

    const fn table_calculation(mut self) -> Self {
        self.table_calculation = true;
        self
    }

    const fn clock(mut self) -> Self {
        self.clock = true;
        self
    }

    /// Whether the overload accepts `count` arguments.
    #[must_use]
    pub fn accepts(&self, count: usize) -> bool {
        count >= usize::from(self.min_args)
            && self.max_args.is_none_or(|max| count <= usize::from(max))
    }

    /// The table entry as recorded in the syntax tree.
    #[must_use]
    pub fn resolved(&self) -> ResolvedFunction {
        ResolvedFunction {
            name: self.name.to_owned(),
            category: self.category,
            aggregate: self.aggregate,
            table_calculation: self.table_calculation,
            clock: self.clock,
            user: self.user,
        }
    }
}

const fn f(name: &'static str, category: FunctionCategory, min: u8, max: u8) -> FunctionSpec {
    FunctionSpec::new(name, category, min, max)
}

/// Every function overload, sorted by name and then by minimum argument count.
pub static FUNCTIONS: &[FunctionSpec] = &[
    f("ABS", C::Number, 1, 1),
    f("ACOS", C::Number, 1, 1),
    f("AREA", C::Spatial, 2, 2),
    f("ASCII", C::String, 1, 1),
    f("ASIN", C::Number, 1, 1),
    f("ATAN", C::Number, 1, 1),
    f("ATAN2", C::Number, 2, 2),
    f("ATTR", C::Aggregate, 1, 1),
    f("AVG", C::Aggregate, 1, 1),
    f("BUFFER", C::Spatial, 3, 3),
    f("CEILING", C::Number, 1, 1),
    f("CHAR", C::String, 1, 1),
    f("COLLECT", C::Aggregate, 1, 1),
    f("CONTAINS", C::String, 2, 2),
    f("CORR", C::Aggregate, 2, 2),
    f("COS", C::Number, 1, 1),
    f("COT", C::Number, 1, 1),
    f("COUNT", C::Aggregate, 1, 1),
    f("COUNTD", C::Aggregate, 1, 1),
    f("COVAR", C::Aggregate, 2, 2),
    f("COVARP", C::Aggregate, 2, 2),
    f("DATE", C::TypeConversion, 1, 1),
    f("DATEADD", C::Date, 3, 3),
    f("DATEDIFF", C::Date, 3, 4),
    f("DATENAME", C::Date, 2, 3),
    f("DATEPARSE", C::Date, 2, 2),
    f("DATEPART", C::Date, 2, 3),
    f("DATETIME", C::TypeConversion, 1, 1),
    f("DATETRUNC", C::Date, 2, 3),
    f("DAY", C::Date, 1, 1),
    f("DEGREES", C::Number, 1, 1),
    f("DIFFERENCE", C::Spatial, 2, 2),
    f("DISTANCE", C::Spatial, 3, 3),
    f("DIV", C::Number, 2, 2),
    f("DOMAIN", C::Other, 1, 1),
    f("ENDSWITH", C::String, 2, 2),
    f("EXP", C::Number, 1, 1),
    f("FIND", C::String, 2, 3),
    f("FINDNTH", C::String, 3, 3),
    f("FIRST", C::TableCalculation, 0, 0),
    f("FLOAT", C::TypeConversion, 1, 1),
    f("FLOOR", C::Number, 1, 1),
    f("FULLNAME", C::User, 0, 0),
    f("GET_JSON_OBJECT", C::Other, 2, 2),
    f("GROUP_CONCAT", C::Other, 1, 1).aggregate(),
    f("HEXBINX", C::Number, 2, 2),
    f("HEXBINY", C::Number, 2, 2),
    f("HOST", C::Other, 1, 1),
    f("IFNULL", C::Logical, 2, 2),
    f("IIF", C::Logical, 3, 4),
    f("INDEX", C::TableCalculation, 0, 0),
    f("INT", C::TypeConversion, 1, 1),
    f("INTERSECTION", C::Spatial, 2, 2),
    f("INTERSECTS", C::Spatial, 2, 2),
    f("ISDATE", C::Logical, 1, 1),
    f("ISFULLNAME", C::User, 1, 1),
    f("ISMEMBEROF", C::User, 1, 1),
    f("ISNULL", C::Logical, 1, 1),
    f("ISOQUARTER", C::Date, 1, 1),
    f("ISOWEEK", C::Date, 1, 1),
    f("ISOWEEKDAY", C::Date, 1, 1),
    f("ISOYEAR", C::Date, 1, 1),
    f("ISUSERNAME", C::User, 1, 1),
    f("LAST", C::TableCalculation, 0, 0),
    f("LEFT", C::String, 2, 2),
    f("LEN", C::String, 1, 1),
    f("LENGTH", C::Spatial, 2, 2),
    f("LN", C::Number, 1, 1),
    f("LOG", C::Number, 1, 2),
    f("LOG2", C::Other, 1, 1),
    f("LOOKUP", C::TableCalculation, 1, 2),
    f("LOWER", C::String, 1, 1),
    f("LTRIM", C::String, 1, 1),
    f("LTRIM_THIS", C::Other, 2, 2),
    f("MAKEDATE", C::Date, 3, 3),
    f("MAKEDATETIME", C::Date, 2, 2),
    f("MAKELINE", C::Spatial, 2, 2),
    f("MAKEPOINT", C::Spatial, 2, 3),
    f("MAKETIME", C::Date, 3, 3),
    f("MAX", C::Aggregate, 1, 1),
    f("MAX", C::Number, 2, 2),
    f("MEDIAN", C::Aggregate, 1, 1),
    f("MID", C::String, 2, 3),
    f("MIN", C::Aggregate, 1, 1),
    f("MIN", C::Number, 2, 2),
    f("MODEL_EXTENSION_BOOL", C::PassThrough, 1, 1)
        .variadic()
        .table_calculation(),
    f("MODEL_EXTENSION_INT", C::PassThrough, 1, 1)
        .variadic()
        .table_calculation(),
    f("MODEL_EXTENSION_REAL", C::PassThrough, 1, 1)
        .variadic()
        .table_calculation(),
    f("MODEL_EXTENSION_STR", C::PassThrough, 1, 1)
        .variadic()
        .table_calculation(),
    f("MODEL_PERCENTILE", C::TableCalculation, 2, 2).variadic(),
    f("MODEL_QUANTILE", C::TableCalculation, 3, 3).variadic(),
    f("MONTH", C::Date, 1, 1),
    f("NOW", C::Date, 0, 0).clock(),
    f("NO_CUTOUTS", C::Spatial, 1, 1),
    f("OUTLINE", C::Spatial, 1, 1),
    f("PARSE_URL", C::Other, 2, 2),
    f("PARSE_URL_QUERY", C::Other, 2, 2),
    f("PARSE_WKT", C::Spatial, 1, 1),
    f("PERCENTILE", C::Aggregate, 2, 2),
    f("PI", C::Number, 0, 0),
    f("POWER", C::Number, 2, 2),
    f("PREVIOUS_VALUE", C::TableCalculation, 1, 1),
    f("PROPER", C::String, 1, 1),
    f("QUARTER", C::Date, 1, 1),
    f("RADIANS", C::Number, 1, 1),
    f("RANK", C::TableCalculation, 1, 2),
    f("RANK_DENSE", C::TableCalculation, 1, 2),
    f("RANK_MODIFIED", C::TableCalculation, 1, 2),
    f("RANK_PERCENTILE", C::TableCalculation, 1, 2),
    f("RANK_UNIQUE", C::TableCalculation, 1, 2),
    f("RAWSQLAGG_BOOL", C::PassThrough, 1, 1)
        .variadic()
        .aggregate(),
    f("RAWSQLAGG_DATE", C::PassThrough, 1, 1)
        .variadic()
        .aggregate(),
    f("RAWSQLAGG_DATETIME", C::PassThrough, 1, 1)
        .variadic()
        .aggregate(),
    f("RAWSQLAGG_INT", C::PassThrough, 1, 1)
        .variadic()
        .aggregate(),
    f("RAWSQLAGG_REAL", C::PassThrough, 1, 1)
        .variadic()
        .aggregate(),
    f("RAWSQLAGG_STR", C::PassThrough, 1, 1)
        .variadic()
        .aggregate(),
    f("RAWSQL_BOOL", C::PassThrough, 1, 1).variadic(),
    f("RAWSQL_DATE", C::PassThrough, 1, 1).variadic(),
    f("RAWSQL_DATETIME", C::PassThrough, 1, 1).variadic(),
    f("RAWSQL_INT", C::PassThrough, 1, 1).variadic(),
    f("RAWSQL_REAL", C::PassThrough, 1, 1).variadic(),
    f("RAWSQL_SPATIAL", C::PassThrough, 1, 1).variadic(),
    f("RAWSQL_STR", C::PassThrough, 1, 1).variadic(),
    f("REGEXP_EXTRACT", C::String, 2, 2),
    f("REGEXP_EXTRACT_NTH", C::String, 3, 3),
    f("REGEXP_MATCH", C::String, 2, 2),
    f("REGEXP_REPLACE", C::String, 3, 3),
    f("REPLACE", C::String, 3, 3),
    f("RIGHT", C::String, 2, 2),
    f("ROUND", C::Number, 1, 2),
    f("RTRIM", C::String, 1, 1),
    f("RTRIM_THIS", C::Other, 2, 2),
    f("RUNNING_AVG", C::TableCalculation, 1, 1),
    f("RUNNING_COUNT", C::TableCalculation, 1, 1),
    f("RUNNING_MAX", C::TableCalculation, 1, 1),
    f("RUNNING_MIN", C::TableCalculation, 1, 1),
    f("RUNNING_SUM", C::TableCalculation, 1, 1),
    f("SCRIPT_BOOL", C::PassThrough, 1, 1)
        .variadic()
        .table_calculation(),
    f("SCRIPT_INT", C::PassThrough, 1, 1)
        .variadic()
        .table_calculation(),
    f("SCRIPT_REAL", C::PassThrough, 1, 1)
        .variadic()
        .table_calculation(),
    f("SCRIPT_STR", C::PassThrough, 1, 1)
        .variadic()
        .table_calculation(),
    f("SHAPETYPE", C::Spatial, 1, 1),
    f("SIGN", C::Number, 1, 1),
    f("SIN", C::Number, 1, 1),
    f("SIZE", C::TableCalculation, 0, 0),
    f("SPACE", C::String, 1, 1),
    f("SPLIT", C::String, 3, 3),
    f("SQRT", C::Number, 1, 1),
    f("SQUARE", C::Number, 1, 1),
    f("STARTSWITH", C::String, 2, 2),
    f("STDEV", C::Aggregate, 1, 1),
    f("STDEVP", C::Aggregate, 1, 1),
    f("STR", C::TypeConversion, 1, 1),
    f("SUM", C::Aggregate, 1, 1),
    f("SYMDIFFERENCE", C::Spatial, 2, 2),
    f("TAN", C::Number, 1, 1),
    f("TIMESTAMP_TO_USEC", C::Other, 1, 1),
    f("TLD", C::Other, 1, 1),
    f("TODAY", C::Date, 0, 0).clock(),
    f("TOTAL", C::TableCalculation, 1, 1),
    f("TRIM", C::String, 1, 1),
    f("UNION", C::Spatial, 1, 1).aggregate(),
    f("UNION", C::Spatial, 2, 2),
    f("UPPER", C::String, 1, 1),
    f("USEC_TO_TIMESTAMP", C::Other, 1, 1),
    f("USERATTRIBUTE", C::User, 1, 1),
    f("USERATTRIBUTEINCLUDES", C::User, 2, 2),
    f("USERDOMAIN", C::User, 0, 0),
    f("USERNAME", C::User, 0, 0),
    f("VALIDATE", C::Spatial, 1, 1),
    f("VAR", C::Aggregate, 1, 1),
    f("VARP", C::Aggregate, 1, 1),
    f("WEEK", C::Date, 1, 1),
    f("WINDOW_AVG", C::TableCalculation, 1, 1),
    f("WINDOW_AVG", C::TableCalculation, 3, 3),
    f("WINDOW_CORR", C::TableCalculation, 2, 2),
    f("WINDOW_CORR", C::TableCalculation, 4, 4),
    f("WINDOW_COUNT", C::TableCalculation, 1, 1),
    f("WINDOW_COUNT", C::TableCalculation, 3, 3),
    f("WINDOW_COVAR", C::TableCalculation, 2, 2),
    f("WINDOW_COVAR", C::TableCalculation, 4, 4),
    f("WINDOW_COVARP", C::TableCalculation, 2, 2),
    f("WINDOW_COVARP", C::TableCalculation, 4, 4),
    f("WINDOW_MAX", C::TableCalculation, 1, 1),
    f("WINDOW_MAX", C::TableCalculation, 3, 3),
    f("WINDOW_MEDIAN", C::TableCalculation, 1, 1),
    f("WINDOW_MEDIAN", C::TableCalculation, 3, 3),
    f("WINDOW_MIN", C::TableCalculation, 1, 1),
    f("WINDOW_MIN", C::TableCalculation, 3, 3),
    f("WINDOW_PERCENTILE", C::TableCalculation, 2, 2),
    f("WINDOW_PERCENTILE", C::TableCalculation, 4, 4),
    f("WINDOW_STDEV", C::TableCalculation, 1, 1),
    f("WINDOW_STDEV", C::TableCalculation, 3, 3),
    f("WINDOW_STDEVP", C::TableCalculation, 1, 1),
    f("WINDOW_STDEVP", C::TableCalculation, 3, 3),
    f("WINDOW_SUM", C::TableCalculation, 1, 1),
    f("WINDOW_SUM", C::TableCalculation, 3, 3),
    f("WINDOW_VAR", C::TableCalculation, 1, 1),
    f("WINDOW_VAR", C::TableCalculation, 3, 3),
    f("WINDOW_VARP", C::TableCalculation, 1, 1),
    f("WINDOW_VARP", C::TableCalculation, 3, 3),
    f("XPATH_BOOLEAN", C::Other, 2, 2),
    f("XPATH_DOUBLE", C::Other, 2, 2),
    f("XPATH_FLOAT", C::Other, 2, 2),
    f("XPATH_INT", C::Other, 2, 2),
    f("XPATH_LONG", C::Other, 2, 2),
    f("XPATH_SHORT", C::Other, 2, 2),
    f("XPATH_STRING", C::Other, 2, 2),
    f("YEAR", C::Date, 1, 1),
    f("ZN", C::Number, 1, 1),
];

/// The overloads of a function, looked up case-insensitively; empty when the name is unknown.
#[must_use]
pub fn overloads(name: &str) -> &'static [FunctionSpec] {
    let start = FUNCTIONS.partition_point(|spec| cmp_name(spec.name, name).is_lt());
    let end = start
        + FUNCTIONS[start..]
            .iter()
            .take_while(|spec| cmp_name(spec.name, name).is_eq())
            .count();
    &FUNCTIONS[start..end]
}

/// Compares a canonical name with a name as written, ignoring ASCII case.
fn cmp_name(canonical: &str, written: &str) -> std::cmp::Ordering {
    canonical
        .bytes()
        .cmp(written.bytes().map(|b| b.to_ascii_uppercase()))
}

/// How a call resolves against the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Resolution {
    /// The overload that accepts the argument count.
    Exact(&'static FunctionSpec),
    /// The name is known but no overload accepts the argument count; holds the first overload.
    WrongArity(&'static FunctionSpec),
    /// The name is not in the table.
    Unknown,
}

/// Resolves a call by name (case-insensitively) and argument count.
#[must_use]
pub fn resolve(name: &str, arg_count: usize) -> Resolution {
    let overloads = overloads(name);
    match overloads.iter().find(|spec| spec.accepts(arg_count)) {
        Some(spec) => Resolution::Exact(spec),
        None => overloads
            .first()
            .map_or(Resolution::Unknown, Resolution::WrongArity),
    }
}

/// Describes the argument counts a function accepts, such as `1 or 3 arguments`.
#[must_use]
pub fn describe_arity(name: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for spec in overloads(name) {
        let part = match spec.max_args {
            Some(max) if max == spec.min_args => max.to_string(),
            Some(max) if max == spec.min_args + 1 => format!("{} or {max}", spec.min_args),
            Some(max) => format!("{} to {max}", spec.min_args),
            None => format!("{} or more", spec.min_args),
        };
        parts.push(part);
    }
    let plural = !(parts.len() == 1 && parts[0] == "1");
    format!(
        "{} argument{}",
        parts.join(" or "),
        if plural { "s" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted_and_overloads_do_not_overlap() {
        for pair in FUNCTIONS.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            assert!(
                (a.name, a.min_args) < (b.name, b.min_args),
                "{} must sort before {}",
                a.name,
                b.name
            );
            if a.name == b.name {
                assert!(a.max_args.is_some_and(|max| max < b.min_args), "{}", a.name);
            }
        }
        for spec in FUNCTIONS {
            assert_eq!(spec.name, spec.name.to_ascii_uppercase());
            assert!(spec.max_args.is_none_or(|max| max >= spec.min_args));
        }
    }

    #[test]
    fn resolves_case_insensitively_by_arity() {
        let Resolution::Exact(max1) = resolve("max", 1) else {
            panic!("MAX/1 must resolve")
        };
        assert!(max1.aggregate);
        let Resolution::Exact(max2) = resolve("Max", 2) else {
            panic!("MAX/2 must resolve")
        };
        assert!(!max2.aggregate);
        assert_eq!(max2.category, FunctionCategory::Number);
        assert!(matches!(
            resolve("WINDOW_SUM", 2),
            Resolution::WrongArity(_)
        ));
        assert!(matches!(resolve("WINDOW_SUM", 3), Resolution::Exact(_)));
        assert!(matches!(resolve("SCRIPT_REAL", 9), Resolution::Exact(_)));
        assert_eq!(resolve("SUMX", 1), Resolution::Unknown);
        assert_eq!(resolve("", 0), Resolution::Unknown);
        assert_eq!(
            resolve("ſum", 1),
            Resolution::Unknown,
            "no Unicode case folding"
        );
    }

    #[test]
    fn flags_follow_the_reference() {
        let flags = |name: &str, args| match resolve(name, args) {
            Resolution::Exact(spec) => (
                spec.aggregate,
                spec.table_calculation,
                spec.clock,
                spec.user,
            ),
            other => panic!("{name}: {other:?}"),
        };
        assert_eq!(flags("TODAY", 0), (false, false, true, false));
        assert_eq!(flags("NOW", 0), (false, false, true, false));
        assert_eq!(flags("USERNAME", 0), (false, false, false, true));
        assert_eq!(flags("RAWSQLAGG_REAL", 2), (true, false, false, false));
        assert_eq!(flags("SCRIPT_INT", 2), (false, true, false, false));
        assert_eq!(flags("UNION", 1), (true, false, false, false));
        assert_eq!(flags("UNION", 2), (false, false, false, false));
        assert_eq!(flags("COUNTD", 1), (true, false, false, false));
        assert_eq!(flags("RANK_UNIQUE", 2), (false, true, false, false));
    }

    #[test]
    fn describes_arity() {
        assert_eq!(describe_arity("SUM"), "1 argument");
        assert_eq!(describe_arity("LEFT"), "2 arguments");
        assert_eq!(describe_arity("IIF"), "3 or 4 arguments");
        assert_eq!(describe_arity("WINDOW_SUM"), "1 or 3 arguments");
        assert_eq!(describe_arity("NOW"), "0 arguments");
        assert_eq!(describe_arity("SCRIPT_STR"), "1 or more arguments");
        assert_eq!(describe_arity("DATEDIFF"), "3 or 4 arguments");
    }
}
