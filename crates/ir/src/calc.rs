//! Syntax tree of Tableau calculation formulas.
//!
//! `rfm-calc` parses the text of a calculated field into an [`Expr`]. The tree is purely
//! syntactic: references are kept as written (with a normalized name next to the raw text) and
//! are not resolved against a workbook, and no types are inferred.
//!
//! Every node carries a [`Span`]: a half-open byte range into the formula text it was parsed
//! from (not into the workbook XML, where the formula is an escaped attribute value).
//! [`source_location`] turns a span into a line and column. Nodes built by hand, rather than by
//! the parser, may use any span; [`Expr::clear_spans`] sets them all to `0..0` so that trees can
//! be compared by structure alone.
//!
//! The tree keeps enough of the source to print it back (see `rfm_calc::print`): the spelling of
//! operators that have two spellings (`=` and `==`, `!=` and `<>`), the raw text of literals and
//! references, explicit parentheses ([`Expr::Paren`]), and whether a level-of-detail expression
//! was written with a keyword. Keyword case is not kept: keywords are case-insensitive.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{SourceLocation, Span};

/// An expression of the calculation language.
///
/// Serialized as an object whose `type` field names the variant.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Expr {
    /// An integer or real number, such as `42`, `0.5` or `1.5E-3`.
    Number(NumberLiteral),
    /// A string in single or double quotes.
    String(StringLiteral),
    /// `TRUE` or `FALSE`.
    Boolean(BooleanLiteral),
    /// `NULL`.
    Null(NullLiteral),
    /// A date or date-time between `#` signs, such as `#2024-01-31#`.
    Date(DateLiteral),
    /// A field, written `[Name]` or as a bare identifier.
    Field(FieldRef),
    /// A field qualified by its data source, `[Data Source].[Field]`.
    Qualified(QualifiedRef),
    /// A parameter, `[Parameters].[Name]`.
    Parameter(ParameterRef),
    /// A prefix operator: `-x` or `NOT x`.
    Unary(UnaryExpr),
    /// A binary operator.
    Binary(BinaryExpr),
    /// `x IN (a, b, …)` or `x IN [Set]`.
    In(InExpr),
    /// `IF … THEN … [ELSEIF … THEN …]… [ELSE …] END`.
    If(IfExpr),
    /// `CASE … WHEN … THEN … [ELSE …] END`.
    Case(CaseExpr),
    /// A function call, including `IIF`.
    Call(CallExpr),
    /// A level-of-detail expression, `{ FIXED [a] : SUM([b]) }`.
    Lod(LodExpr),
    /// An expression in explicit parentheses.
    Paren(ParenExpr),
    /// A placeholder for input that could not be parsed. Only present in trees whose parse
    /// reported errors.
    Invalid(InvalidExpr),
}

/// Whether a number literal is an integer or a real.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum NumberKind {
    /// Digits only, such as `42`.
    Integer,
    /// With a decimal point or an exponent, such as `4.2`, `.5` or `1e3`.
    Real,
}

/// A number literal. The value is kept as text so that no precision is lost before translation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NumberLiteral {
    /// Byte range in the formula.
    pub span: Span,
    /// The literal exactly as written (never signed: `-1` is a negation of `1`).
    pub raw: String,
    /// Integer or real.
    pub kind: NumberKind,
}

impl NumberLiteral {
    /// The value as a 64-bit integer, when the literal is an integer that fits.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self.kind {
            NumberKind::Integer => self.raw.parse().ok(),
            NumberKind::Real => None,
        }
    }

    /// The value as the nearest 64-bit float.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        self.raw.parse().ok()
    }
}

/// The quote character of a string literal.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Quote {
    /// `'…'`.
    Single,
    /// `"…"`.
    Double,
}

/// A string literal.
///
/// The only escape is a doubled quote character: `'it''s'` is `it's`. Backslashes are ordinary
/// characters, and the string may span lines.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StringLiteral {
    /// Byte range in the formula, including the quotes.
    pub span: Span,
    /// The literal exactly as written, including the quotes.
    pub raw: String,
    /// The decoded value.
    pub value: String,
    /// The quote character.
    pub quote: Quote,
}

/// `TRUE` or `FALSE`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BooleanLiteral {
    /// Byte range in the formula.
    pub span: Span,
    /// The value.
    pub value: bool,
}

/// `NULL`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NullLiteral {
    /// Byte range in the formula.
    pub span: Span,
}

/// A date or date-time literal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DateLiteral {
    /// Byte range in the formula, including the `#` signs.
    pub span: Span,
    /// The literal exactly as written, including the `#` signs.
    pub raw: String,
    /// The value, when the text has a locale-independent reading: ISO `YYYY-MM-DD` or an
    /// English month name (`January 31, 2024`), optionally followed by a time. Absent for other
    /// forms, such as `#3/4/2024#`, whose meaning depends on the locale of the author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<DateValue>,
}

/// A calendar date with an optional time of day, as read from a [`DateLiteral`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct DateValue {
    /// Year.
    pub year: i32,
    /// Month, 1-12.
    pub month: u8,
    /// Day of the month, 1-31.
    pub day: u8,
    /// Time of day, when the literal has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<TimeOfDay>,
}

/// A time of day on the 24-hour clock.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct TimeOfDay {
    /// Hour, 0-23.
    pub hour: u8,
    /// Minute, 0-59.
    pub minute: u8,
    /// Second, 0-59.
    pub second: u8,
}

/// A reference to a field of the calculation's data source.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FieldRef {
    /// Byte range in the formula.
    pub span: Span,
    /// The reference exactly as written: `[Sales]`, `[a]]b]` or `Sales`.
    pub raw: String,
    /// The field name, without brackets and with `]]` decoded to `]`.
    pub name: String,
    /// Whether the reference was written as a bare identifier, without brackets.
    #[serde(default, skip_serializing_if = "is_false")]
    pub bare: bool,
}

/// A reference to a field qualified by a data source other than `Parameters`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QualifiedRef {
    /// Byte range in the formula.
    pub span: Span,
    /// The reference exactly as written, such as `[Orders].[Sales]`.
    pub raw: String,
    /// The qualifier (normally a data source name), without brackets and with `]]` decoded.
    pub qualifier: String,
    /// The field name, without brackets and with `]]` decoded.
    pub name: String,
}

/// A reference to a parameter: a qualified reference whose qualifier is exactly `Parameters`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParameterRef {
    /// Byte range in the formula.
    pub span: Span,
    /// The reference exactly as written, such as `[Parameters].[Top N]`.
    pub raw: String,
    /// The parameter name, without brackets and with `]]` decoded.
    pub name: String,
}

/// A prefix operator.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum UnaryOp {
    /// `-x`.
    Neg,
    /// `NOT x`.
    Not,
}

impl UnaryOp {
    /// The operator as printed.
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Neg => "-",
            Self::Not => "NOT",
        }
    }
}

/// A prefix operation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnaryExpr {
    /// Byte range in the formula, from the operator to the end of the operand.
    pub span: Span,
    /// The operator.
    pub op: UnaryOp,
    /// The operand.
    pub operand: Box<Expr>,
}

/// A binary operator. Operators with two spellings keep the one that was written; use
/// [`BinaryOp::normalized`] to compare meaning.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum BinaryOp {
    /// `OR`.
    Or,
    /// `AND`.
    And,
    /// `=`.
    Eq,
    /// `==`, a synonym of `=`.
    EqEq,
    /// `!=`.
    Ne,
    /// `<>`, a synonym of `!=`.
    LtGt,
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
    /// `+` (addition, string concatenation or date arithmetic).
    Add,
    /// `-`.
    Sub,
    /// `*`.
    Mul,
    /// `/`.
    Div,
    /// `%` (modulo).
    Mod,
    /// `^` (power).
    Pow,
}

impl BinaryOp {
    /// The operator as written.
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Or => "OR",
            Self::And => "AND",
            Self::Eq => "=",
            Self::EqEq => "==",
            Self::Ne => "!=",
            Self::LtGt => "<>",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Mod => "%",
            Self::Pow => "^",
        }
    }

    /// The operator with synonyms merged: `==` becomes `=` and `<>` becomes `!=`.
    #[must_use]
    pub const fn normalized(self) -> Self {
        match self {
            Self::EqEq => Self::Eq,
            Self::LtGt => Self::Ne,
            other => other,
        }
    }

    /// Whether the operator is one of the comparisons.
    #[must_use]
    pub const fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Eq
                | Self::EqEq
                | Self::Ne
                | Self::LtGt
                | Self::Lt
                | Self::Le
                | Self::Gt
                | Self::Ge
        )
    }
}

/// A binary operation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BinaryExpr {
    /// Byte range in the formula, from the start of the left operand to the end of the right.
    pub span: Span,
    /// The operator.
    pub op: BinaryOp,
    /// The left operand.
    pub left: Box<Expr>,
    /// The right operand.
    pub right: Box<Expr>,
}

/// A membership test.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InExpr {
    /// Byte range in the formula.
    pub span: Span,
    /// The value tested.
    pub value: Box<Expr>,
    /// What it is tested against.
    pub target: InTarget,
}

/// The right-hand side of `IN`, also used by `CASE … WHEN IN …`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum InTarget {
    /// A parenthesized list, even of one element: `IN (1, 2, 3)`.
    List(InList),
    /// Any other operand, normally a set or a combined field: `IN [My Set]`.
    Expr(Box<Expr>),
}

/// A parenthesized list of values.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InList {
    /// Byte range in the formula, including the parentheses.
    pub span: Span,
    /// The values.
    pub items: Vec<Expr>,
}

/// `IF … THEN … [ELSEIF … THEN …]… [ELSE …] END`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IfExpr {
    /// Byte range in the formula, from `IF` to `END`.
    pub span: Span,
    /// The `IF` branch followed by the `ELSEIF` branches, in order. Never empty in a parsed
    /// tree.
    pub branches: Vec<IfBranch>,
    /// The `ELSE` value.
    #[serde(rename = "else", default, skip_serializing_if = "Option::is_none")]
    pub otherwise: Option<Box<Expr>>,
}

/// One `IF` or `ELSEIF` branch.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IfBranch {
    /// Byte range in the formula, from `IF` or `ELSEIF` to the end of the value.
    pub span: Span,
    /// The condition.
    pub condition: Expr,
    /// The value when the condition is true.
    pub then: Expr,
}

/// `CASE subject WHEN … THEN … [ELSE …] END`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaseExpr {
    /// Byte range in the formula, from `CASE` to `END`.
    pub span: Span,
    /// The value compared.
    pub subject: Box<Expr>,
    /// The `WHEN` arms, in order.
    pub arms: Vec<CaseArm>,
    /// The `ELSE` value.
    #[serde(rename = "else", default, skip_serializing_if = "Option::is_none")]
    pub otherwise: Option<Box<Expr>>,
}

/// One `WHEN … THEN …` arm.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaseArm {
    /// Byte range in the formula, from `WHEN` to the end of the result.
    pub span: Span,
    /// What the subject is compared with.
    pub test: CaseTest,
    /// The value when the test matches.
    pub result: Expr,
}

/// The test of a [`CaseArm`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CaseTest {
    /// `WHEN value`: the subject equals the value.
    Value(Box<Expr>),
    /// `WHEN IN …`: the subject is a member of the list or set.
    In(InTarget),
}

/// A function call.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallExpr {
    /// Byte range in the formula, from the name to the closing parenthesis.
    pub span: Span,
    /// The function name exactly as written (function names are case-insensitive).
    pub name: String,
    /// The entry of the function table that the name and argument count resolve to. Absent for
    /// names that are not in the table; such names are never mapped to another function.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<ResolvedFunction>,
    /// The arguments.
    pub args: Vec<Expr>,
}

/// What the function table says about a called function.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedFunction {
    /// The canonical (upper-case) name.
    pub name: String,
    /// The documentation category of the overload called.
    pub category: FunctionCategory,
    /// Whether the call aggregates rows (`SUM(x)`, but not `MAX(a, b)`).
    pub aggregate: bool,
    /// Whether the call is a table calculation, computed over the rows of the view.
    pub table_calculation: bool,
    /// Whether the result depends on the clock (`NOW()`, `TODAY()`).
    pub clock: bool,
    /// Whether the result depends on the signed-in user (`USERNAME()`, `ISMEMBEROF(…)`).
    pub user: bool,
}

/// The category of a function in Tableau's function reference.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum FunctionCategory {
    /// Aggregates rows: `SUM`, `COUNTD`, `ATTR`, …
    Aggregate,
    /// Computed over the rows of the view: `WINDOW_SUM`, `RANK`, `INDEX`, …
    TableCalculation,
    /// Dates and times: `DATEADD`, `DATETRUNC`, `TODAY`, …
    Date,
    /// Strings, including regular expressions: `LEFT`, `CONTAINS`, `REGEXP_MATCH`, …
    String,
    /// Numbers: `ABS`, `ROUND`, `ZN`, …
    Number,
    /// Logic: `IIF`, `IFNULL`, `ISNULL`, …
    Logical,
    /// Type conversion: `INT`, `STR`, `DATE`, …
    TypeConversion,
    /// The signed-in user: `USERNAME`, `ISMEMBEROF`, …
    User,
    /// Spatial: `MAKEPOINT`, `DISTANCE`, `BUFFER`, …
    Spatial,
    /// Passed to the database or to an external service: `RAWSQL_*`, `SCRIPT_*`,
    /// `MODEL_EXTENSION_*`.
    PassThrough,
    /// Specific to one kind of data source, such as Hive or Google BigQuery.
    Other,
}

/// The kind of a level-of-detail expression.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum LodKind {
    /// `{ FIXED … : … }`.
    Fixed,
    /// `{ INCLUDE … : … }`.
    Include,
    /// `{ EXCLUDE … : … }`.
    Exclude,
    /// `{ … }` without a keyword: computed at the level of the whole table, like `FIXED` with no
    /// dimensions.
    Table,
}

/// A level-of-detail expression.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LodExpr {
    /// Byte range in the formula, from `{` to `}`.
    pub span: Span,
    /// The keyword, or [`LodKind::Table`] when there is none.
    pub kind: LodKind,
    /// The dimension expressions between the keyword and the colon; empty for
    /// `{ FIXED : … }` and always empty for [`LodKind::Table`].
    pub dimensions: Vec<Expr>,
    /// The aggregate expression after the colon.
    pub body: Box<Expr>,
}

/// An expression in explicit parentheses.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParenExpr {
    /// Byte range in the formula, including the parentheses.
    pub span: Span,
    /// The expression inside.
    pub inner: Box<Expr>,
}

/// Input that could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InvalidExpr {
    /// Byte range of the input skipped (possibly empty).
    pub span: Span,
}

/// A comment, kept beside the tree so that a printer can keep it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    /// Byte range in the formula, including the delimiters.
    pub span: Span,
    /// Line or block comment.
    pub kind: CommentKind,
    /// The comment exactly as written, including `//` or `/*` and `*/`. A line comment does
    /// not include the line break that ends it.
    pub text: String,
}

/// The form of a [`Comment`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum CommentKind {
    /// `// …` up to the end of the line.
    Line,
    /// `/* … */`, not nested.
    Block,
}

impl Expr {
    /// The byte range of the expression in the formula.
    #[must_use]
    pub const fn span(&self) -> Span {
        match self {
            Self::Number(e) => e.span,
            Self::String(e) => e.span,
            Self::Boolean(e) => e.span,
            Self::Null(e) => e.span,
            Self::Date(e) => e.span,
            Self::Field(e) => e.span,
            Self::Qualified(e) => e.span,
            Self::Parameter(e) => e.span,
            Self::Unary(e) => e.span,
            Self::Binary(e) => e.span,
            Self::In(e) => e.span,
            Self::If(e) => e.span,
            Self::Case(e) => e.span,
            Self::Call(e) => e.span,
            Self::Lod(e) => e.span,
            Self::Paren(e) => e.span,
            Self::Invalid(e) => e.span,
        }
    }

    const fn span_mut(&mut self) -> &mut Span {
        match self {
            Self::Number(e) => &mut e.span,
            Self::String(e) => &mut e.span,
            Self::Boolean(e) => &mut e.span,
            Self::Null(e) => &mut e.span,
            Self::Date(e) => &mut e.span,
            Self::Field(e) => &mut e.span,
            Self::Qualified(e) => &mut e.span,
            Self::Parameter(e) => &mut e.span,
            Self::Unary(e) => &mut e.span,
            Self::Binary(e) => &mut e.span,
            Self::In(e) => &mut e.span,
            Self::If(e) => &mut e.span,
            Self::Case(e) => &mut e.span,
            Self::Call(e) => &mut e.span,
            Self::Lod(e) => &mut e.span,
            Self::Paren(e) => &mut e.span,
            Self::Invalid(e) => &mut e.span,
        }
    }

    /// The direct sub-expressions, in source order.
    #[must_use]
    pub fn children(&self) -> Vec<&Self> {
        let mut out = Vec::new();
        match self {
            Self::Number(_)
            | Self::String(_)
            | Self::Boolean(_)
            | Self::Null(_)
            | Self::Date(_)
            | Self::Field(_)
            | Self::Qualified(_)
            | Self::Parameter(_)
            | Self::Invalid(_) => {}
            Self::Unary(e) => out.push(&*e.operand),
            Self::Binary(e) => {
                out.push(&*e.left);
                out.push(&*e.right);
            }
            Self::In(e) => {
                out.push(&*e.value);
                push_target(&mut out, &e.target);
            }
            Self::If(e) => {
                for branch in &e.branches {
                    out.push(&branch.condition);
                    out.push(&branch.then);
                }
                out.extend(e.otherwise.as_deref());
            }
            Self::Case(e) => {
                out.push(&*e.subject);
                for arm in &e.arms {
                    match &arm.test {
                        CaseTest::Value(value) => out.push(value),
                        CaseTest::In(target) => push_target(&mut out, target),
                    }
                    out.push(&arm.result);
                }
                out.extend(e.otherwise.as_deref());
            }
            Self::Call(e) => out.extend(&e.args),
            Self::Lod(e) => {
                out.extend(&e.dimensions);
                out.push(&*e.body);
            }
            Self::Paren(e) => out.push(&*e.inner),
        }
        out
    }

    /// The direct sub-expressions, mutably, in source order.
    pub fn children_mut(&mut self) -> Vec<&mut Self> {
        let mut out = Vec::new();
        match self {
            Self::Number(_)
            | Self::String(_)
            | Self::Boolean(_)
            | Self::Null(_)
            | Self::Date(_)
            | Self::Field(_)
            | Self::Qualified(_)
            | Self::Parameter(_)
            | Self::Invalid(_) => {}
            Self::Unary(e) => out.push(&mut *e.operand),
            Self::Binary(e) => {
                out.push(&mut *e.left);
                out.push(&mut *e.right);
            }
            Self::In(e) => {
                out.push(&mut *e.value);
                push_target_mut(&mut out, &mut e.target);
            }
            Self::If(e) => {
                for branch in &mut e.branches {
                    out.push(&mut branch.condition);
                    out.push(&mut branch.then);
                }
                out.extend(e.otherwise.as_deref_mut());
            }
            Self::Case(e) => {
                out.push(&mut *e.subject);
                for arm in &mut e.arms {
                    match &mut arm.test {
                        CaseTest::Value(value) => out.push(value),
                        CaseTest::In(target) => push_target_mut(&mut out, target),
                    }
                    out.push(&mut arm.result);
                }
                out.extend(e.otherwise.as_deref_mut());
            }
            Self::Call(e) => out.extend(&mut e.args),
            Self::Lod(e) => {
                out.extend(&mut e.dimensions);
                out.push(&mut *e.body);
            }
            Self::Paren(e) => out.push(&mut *e.inner),
        }
        out
    }

    /// Sets every span in the tree, including those of branches, arms and lists, to `0..0`, so
    /// that trees parsed from differently formatted text compare equal when their structure is
    /// the same.
    pub fn clear_spans(&mut self) {
        // An explicit stack keeps deep trees from exhausting the call stack.
        let mut stack = vec![self];
        while let Some(expr) = stack.pop() {
            *expr.span_mut() = Span::new(0, 0);
            match expr {
                Self::In(e) => clear_target_span(&mut e.target),
                Self::If(e) => {
                    for branch in &mut e.branches {
                        branch.span = Span::new(0, 0);
                    }
                }
                Self::Case(e) => {
                    for arm in &mut e.arms {
                        arm.span = Span::new(0, 0);
                        if let CaseTest::In(target) = &mut arm.test {
                            clear_target_span(target);
                        }
                    }
                }
                _ => {}
            }
            stack.extend(expr.children_mut());
        }
    }

    /// Returns a copy of the tree with every span cleared (see [`Expr::clear_spans`]).
    #[must_use]
    pub fn without_spans(&self) -> Self {
        let mut copy = self.clone();
        copy.clear_spans();
        copy
    }
}

fn push_target<'a>(out: &mut Vec<&'a Expr>, target: &'a InTarget) {
    match target {
        InTarget::List(list) => out.extend(&list.items),
        InTarget::Expr(expr) => out.push(expr),
    }
}

fn push_target_mut<'a>(out: &mut Vec<&'a mut Expr>, target: &'a mut InTarget) {
    match target {
        InTarget::List(list) => out.extend(&mut list.items),
        InTarget::Expr(expr) => out.push(expr),
    }
}

const fn clear_target_span(target: &mut InTarget) {
    if let InTarget::List(list) = target {
        list.span = Span::new(0, 0);
    }
}

const fn is_false(value: &bool) -> bool {
    !*value
}

/// The location of `span` in `text`, with a 1-based line and column (counted in Unicode scalar
/// values) and an empty element path, meaning that the span is relative to the formula text.
///
/// `\n`, `\r\n` and a lone `\r` each end a line. An offset past the end of `text` is clamped to
/// the end, and an offset inside a multi-byte character counts as that character.
#[must_use]
pub fn source_location(text: &str, span: Span) -> SourceLocation {
    let offset = usize::try_from(span.start)
        .unwrap_or(usize::MAX)
        .min(text.len());
    let mut line: u32 = 1;
    let mut column: u32 = 1;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if index >= offset {
            break;
        }
        match c {
            '\r' => {
                if chars
                    .peek()
                    .is_some_and(|&(next, n)| n == '\n' && next < offset)
                {
                    chars.next();
                }
                line = line.saturating_add(1);
                column = 1;
            }
            '\n' => {
                line = line.saturating_add(1);
                column = 1;
            }
            _ => column = column.saturating_add(1),
        }
    }
    SourceLocation {
        document: None,
        span,
        line,
        column,
        path: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, start: u64) -> Expr {
        Expr::Field(FieldRef {
            span: Span::new(start, start + 3),
            raw: format!("[{name}]"),
            name: name.to_owned(),
            bare: false,
        })
    }

    #[test]
    fn serializes_with_a_type_tag_and_camel_case_fields() {
        let expr = Expr::Binary(BinaryExpr {
            span: Span::new(0, 9),
            op: BinaryOp::LtGt,
            left: Box::new(field("a", 0)),
            right: Box::new(field("b", 6)),
        });
        let json = serde_json::to_value(&expr).unwrap();
        assert_eq!(json["type"], "binary");
        assert_eq!(json["op"], "ltGt");
        assert_eq!(json["left"]["type"], "field");
        assert!(
            json["left"].get("bare").is_none(),
            "false flags are omitted"
        );
        assert_eq!(serde_json::from_value::<Expr>(json).unwrap(), expr);
    }

    #[test]
    fn else_and_table_calculation_use_their_json_names() {
        let expr = Expr::If(IfExpr {
            span: Span::new(0, 1),
            branches: vec![],
            otherwise: Some(Box::new(Expr::Call(CallExpr {
                span: Span::new(0, 1),
                name: "index".to_owned(),
                function: Some(ResolvedFunction {
                    name: "INDEX".to_owned(),
                    category: FunctionCategory::TableCalculation,
                    aggregate: false,
                    table_calculation: true,
                    clock: false,
                    user: false,
                }),
                args: vec![],
            }))),
        });
        let json = serde_json::to_value(&expr).unwrap();
        assert_eq!(json["else"]["function"]["tableCalculation"], true);
        assert_eq!(json["else"]["function"]["category"], "tableCalculation");
        assert_eq!(serde_json::from_value::<Expr>(json).unwrap(), expr);
    }

    #[test]
    fn clear_spans_reaches_every_span() {
        let mut expr = Expr::Case(CaseExpr {
            span: Span::new(1, 50),
            subject: Box::new(field("a", 6)),
            arms: vec![CaseArm {
                span: Span::new(10, 30),
                test: CaseTest::In(InTarget::List(InList {
                    span: Span::new(18, 22),
                    items: vec![field("b", 19)],
                })),
                result: field("c", 28),
            }],
            otherwise: None,
        });
        expr.clear_spans();
        let json = serde_json::to_string(&expr).unwrap();
        assert!(!json.contains(r#""start":1"#) && !json.contains(r#""end":3"#));
        let Expr::Case(case) = &expr else {
            unreachable!()
        };
        assert_eq!(case.arms[0].span, Span::new(0, 0));
        let CaseTest::In(InTarget::List(list)) = &case.arms[0].test else {
            unreachable!()
        };
        assert_eq!(list.span, Span::new(0, 0));
        assert_eq!(list.items[0].span(), Span::new(0, 0));
    }

    #[test]
    fn children_are_in_source_order() {
        let expr = Expr::In(InExpr {
            span: Span::new(0, 20),
            value: Box::new(field("a", 0)),
            target: InTarget::List(InList {
                span: Span::new(8, 20),
                items: vec![field("b", 9), field("c", 14)],
            }),
        });
        let starts: Vec<u64> = expr.children().iter().map(|c| c.span().start).collect();
        assert_eq!(starts, [0, 9, 14]);
    }

    #[test]
    fn source_location_counts_lines_and_characters() {
        let text = "a\r\nbé\rc\nd";
        let at = |offset| {
            let location = source_location(text, Span::new(offset, offset));
            (location.line, location.column)
        };
        assert_eq!(at(0), (1, 1));
        assert_eq!(at(1), (1, 2));
        assert_eq!(at(3), (2, 1));
        assert_eq!(at(6), (2, 3), "é is one column");
        assert_eq!(at(7), (3, 1), "a lone CR ends a line");
        assert_eq!(at(9), (4, 1));
        assert_eq!(at(99), (4, 2), "offsets are clamped");
    }

    #[test]
    fn binary_operator_synonyms_normalize() {
        assert_eq!(BinaryOp::EqEq.normalized(), BinaryOp::Eq);
        assert_eq!(BinaryOp::LtGt.normalized(), BinaryOp::Ne);
        assert_eq!(BinaryOp::Add.normalized(), BinaryOp::Add);
        assert!(BinaryOp::LtGt.is_comparison());
        assert!(!BinaryOp::And.is_comparison());
    }
}
