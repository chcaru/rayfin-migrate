//! Identifiers and file names derived from Tableau's names.
//!
//! A name is split into ASCII words (letters and digits, with accented Latin letters folded to their
//! base letter; anything else separates words, and a lowercase-to-uppercase change starts a new
//! word). From the words:
//!
//! - components are PascalCase (`Sales by region` → `SalesByRegion`; an all-capitals word keeps
//!   only its first capital, `YTD sales` → `YtdSales`);
//! - field keys and exports are camelCase (`salesByRegion`);
//! - files, query names and DOM ids are kebab-case (`sales-by-region`).
//!
//! A name with no ASCII word falls back to the caller's default word; one that starts with a
//! digit gets the default word in front. Collisions with reserved names and with each other are
//! resolved by [`Namespace`], deterministically in the order names are claimed.

use std::collections::BTreeSet;

/// Splits a name into lowercase ASCII words.
#[must_use]
pub fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut previous: Option<char> = None;
    for c in name.chars().flat_map(fold) {
        if c.is_ascii_alphanumeric() {
            let boundary = previous
                .is_some_and(|p| p.is_ascii_lowercase() && c.is_ascii_uppercase())
                || previous.is_some_and(|p| p.is_ascii_digit() != c.is_ascii_digit());
            if boundary && !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            current.push(c.to_ascii_lowercase());
            previous = Some(c);
        } else {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            previous = None;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// An accented Latin letter as its base letter(s) (Ü → U, ß → ss); other characters as they
/// are.
fn fold(c: char) -> Vec<char> {
    let base = match c {
        'À'..='Å' => "A",
        'à'..='å' => "a",
        'Æ' => "AE",
        'æ' => "ae",
        'Ç' => "C",
        'ç' => "c",
        'È'..='Ë' => "E",
        'è'..='ë' => "e",
        'Ì'..='Ï' => "I",
        'ì'..='ï' => "i",
        'Ñ' => "N",
        'ñ' => "n",
        'Ò'..='Ö' | 'Ø' => "O",
        'ò'..='ö' | 'ø' => "o",
        'Ù'..='Ü' => "U",
        'ù'..='ü' => "u",
        'Ý' => "Y",
        'ý' | 'ÿ' => "y",
        'ß' => "ss",
        'Œ' => "OE",
        'œ' => "oe",
        _ => return vec![c],
    };
    base.chars().collect()
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_ascii_uppercase().to_string() + chars.as_str()
    })
}

/// The words of `name`, or `fallback` when it has none; `fallback` also goes in front of a name
/// that starts with a digit, so the result is a valid identifier.
fn words_or(name: &str, fallback: &str) -> Vec<String> {
    let mut list = words(name);
    if list.is_empty() {
        list = words(fallback);
    }
    if list
        .first()
        .and_then(|w| w.chars().next())
        .is_some_and(|c| c.is_ascii_digit())
    {
        list.splice(0..0, words(fallback));
    }
    list
}

/// PascalCase identifier.
#[must_use]
pub fn pascal(name: &str, fallback: &str) -> String {
    words_or(name, fallback)
        .iter()
        .map(|w| capitalized(w))
        .collect()
}

/// camelCase identifier.
#[must_use]
pub fn camel(name: &str, fallback: &str) -> String {
    let list = words_or(name, fallback);
    let mut out = String::new();
    for (i, w) in list.iter().enumerate() {
        if i == 0 {
            out.push_str(w);
        } else {
            out.push_str(&capitalized(w));
        }
    }
    out
}

/// kebab-case name for files, queries and DOM ids.
#[must_use]
pub fn kebab(name: &str, fallback: &str) -> String {
    let list = words(name);
    if list.is_empty() {
        return fallback.to_owned();
    }
    list.join("-")
}

/// UPPER_SNAKE_CASE name for environment variables.
#[must_use]
pub fn upper_snake(name: &str, fallback: &str) -> String {
    words_or(name, fallback)
        .iter()
        .map(|w| w.to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join("_")
}

/// TypeScript reserved words and the names generated modules import or declare, which a derived
/// identifier must not shadow.
pub const RESERVED: &[&str] = &[
    // TypeScript and JavaScript.
    "abstract",
    "any",
    "arguments",
    "as",
    "async",
    "await",
    "boolean",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "constructor",
    "continue",
    "debugger",
    "declare",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "eval",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "function",
    "get",
    "if",
    "implements",
    "import",
    "in",
    "infer",
    "instanceof",
    "interface",
    "is",
    "keyof",
    "let",
    "module",
    "namespace",
    "never",
    "new",
    "null",
    "number",
    "object",
    "of",
    "package",
    "private",
    "protected",
    "public",
    "readonly",
    "require",
    "return",
    "set",
    "static",
    "string",
    "super",
    "switch",
    "symbol",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "typeof",
    "undefined",
    "unique",
    "unknown",
    "var",
    "void",
    "while",
    "with",
    "yield",
    // Globals a module may use.
    "Array",
    "Date",
    "Error",
    "JSON",
    "Map",
    "Math",
    "Number",
    "Object",
    "Promise",
    "Set",
    "String",
    "Symbol",
    "document",
    "globalThis",
    "window",
    // Names generated modules import or declare.
    "App",
    "Axis",
    "Chart",
    "ColorLegend",
    "Dashboard",
    "Dashboards",
    "ErrorFallback",
    "Header",
    "ImageZone",
    "KpiCard",
    "Layer",
    "QueryProvider",
    "ReactElement",
    "Root",
    "Selection",
    "SelectionScope", // Provider imported by dashboard modules.
    "SheetLegend",
    "SheetPlaceholder",
    "SheetProps",
    "SheetStatus",
    "ShapeLegend",
    "SizeLegend",
    "TextBlock",
    "Unsupported",
    "ValueCard",
    "Workbook",
    "Zone",
    "colorScale",
    "defineQuery",
    "dualAxis",
    "enableProbe",
    "executeSemanticModelQuery",
    "field",
    "fields",
    "fixtureExecutor",
    "formats",
    "highlight",
    "measures",
    "onSelect",
    "parameters",
    "row",
    "rows",
    "selected", // Controlled selection binding in generated sheet modules.
    "setHighlight",
    "state",
    "text",
    "unpivotedMeasures",
    "useQuery",
    "useSelectOn", // Selection hook imported by sheet modules.
    "useState",
];

/// A set of names in one scope: each claim returns a name not yet taken and not reserved.
#[derive(Debug, Clone, Default)]
pub struct Namespace {
    taken: BTreeSet<String>,
    fold_case: bool,
}

impl Namespace {
    /// An empty namespace of identifiers that also refuses the [`RESERVED`] names.
    #[must_use]
    pub fn new() -> Self {
        Self {
            taken: RESERVED.iter().map(|s| (*s).to_owned()).collect(),
            fold_case: false,
        }
    }

    /// An empty namespace of paths or DOM ids: no reserved names, and names that differ only in
    /// ASCII case collide (file systems that ignore case would confuse them).
    #[must_use]
    pub fn open() -> Self {
        Self {
            taken: BTreeSet::new(),
            fold_case: true,
        }
    }

    fn take(&mut self, name: &str) -> bool {
        if self.fold_case {
            self.taken.insert(name.to_ascii_lowercase())
        } else {
            self.taken.insert(name.to_owned())
        }
    }

    /// Claims `name`; when taken, tries `name` + `suffix`, then numbered variants (`name2`, …),
    /// joined with `separator`.
    pub fn claim(&mut self, name: &str, suffix: &str, separator: &str) -> String {
        if self.take(name) {
            return name.to_owned();
        }
        if !suffix.is_empty() && !name.ends_with(suffix) {
            let with_suffix = format!("{name}{suffix}");
            if self.take(&with_suffix) {
                return with_suffix;
            }
        }
        let mut n = 2_u32;
        loop {
            let candidate = format!("{name}{separator}{n}");
            if self.take(&candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Claims the registration a source sheet imports from the actions module.
    pub fn claim_selection(&mut self, sheet: &str) -> String {
        self.claim(
            &format!("{}Selection", camel(sheet, "sheet")),
            "Selection",
            "",
        )
    }

    /// Marks `name` as taken.
    pub fn reserve(&mut self, name: &str) {
        self.take(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_words_on_separators_case_changes_and_digits() {
        assert_eq!(words("YTD sales"), ["ytd", "sales"]);
        assert_eq!(words("salesByRegion"), ["sales", "by", "region"]);
        assert_eq!(words("Profit Ratio (%)"), ["profit", "ratio"]);
        assert_eq!(words("Top10 Ünits"), ["top", "10", "units"]);
        assert!(words("—").is_empty());
    }

    #[test]
    fn derives_each_case() {
        assert_eq!(pascal("YTD sales", "sheet"), "YtdSales");
        assert_eq!(camel("Sales by region", "field"), "salesByRegion");
        assert_eq!(kebab("Sales by region", "sheet"), "sales-by-region");
        assert_eq!(upper_snake("lod sample", "app"), "LOD_SAMPLE");
        assert_eq!(pascal("2024 sales", "sheet"), "Sheet2024Sales");
        assert_eq!(
            camel("1 table shown", "panel shown"),
            "panelShown1TableShown"
        );
        assert_eq!(camel("%", "field"), "field");
    }

    #[test]
    fn namespace_avoids_reserved_names_and_collisions() {
        let mut names = Namespace::new();
        assert_eq!(names.claim("Dashboard", "Page", ""), "DashboardPage");
        assert_eq!(names.claim("Sales", "Sheet", ""), "Sales");
        assert_eq!(names.claim("Sales", "Sheet", ""), "SalesSheet");
        assert_eq!(names.claim("Sales", "Sheet", ""), "Sales2");
        assert_eq!(names.claim("state", "Field", ""), "stateField");
        let mut files = Namespace::open();
        assert_eq!(files.claim("chart", "", "-"), "chart");
        assert_eq!(files.claim("chart", "", "-"), "chart-2");
        assert_eq!(files.claim("Chart", "", "-"), "Chart-3");
    }

    #[test]
    fn a_selection_registration_avoids_an_existing_export() {
        let mut names = Namespace::new();
        names.reserve("salesByRegionSelection");
        assert_eq!(
            names.claim_selection("Sales by Region"),
            "salesByRegionSelection2"
        );
    }
}
