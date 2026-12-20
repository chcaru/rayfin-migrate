//! The generator's guesses about what Tableau requires of a workbook file, each a named option
//! with the value the committed files use and the one to try next if Tableau refuses them.
//!
//! The generated workbooks were never saved by Tableau Desktop, so their form is copied from
//! the corpus where the corpus shows it and guessed where it does not. When a publish fails,
//! flip one option and rebuild: `cargo xtask conformance write --out <dir> --option <name>`
//! takes the next value, `--option <name>=<value>` any value. The committed files are always
//! written with the defaults.

use std::collections::BTreeMap;
use std::fmt;
use std::fmt::Write as _;

/// One guess: its name, the value the committed files use, the next value to try, the values
/// it accepts (`None`: any text) and what it guesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatOption {
    /// The option's name, as `--option` takes it.
    pub name: &'static str,
    /// The value the committed files use.
    pub default: &'static str,
    /// The value to try next.
    pub next: &'static str,
    /// The values it accepts, or `None` for any text.
    pub values: Option<&'static [&'static str]>,
    /// What the option guesses, and where the default comes from.
    pub guess: &'static str,
}

const YES_NO: &[&str] = &["yes", "no"];

/// Every option, in the order the README lists them.
pub const OPTIONS: &[FormatOption] = &[
    FormatOption {
        name: "source-build",
        default: "0.0.0 (synthetic)",
        next: "2024.2.0 (20242.24.0613.0919)",
        values: None,
        guess: "the workbook's `source-build`; Desktop may refuse a build it does not know. The \
                next value has a released build's form: use the build of the Desktop that opens it",
    },
    FormatOption {
        name: "version",
        default: "18.1",
        next: "10.5",
        values: None,
        guess: "the workbook's and data sources' `version` and the workbook's \
                `original-version`, as every corpus workbook has them",
    },
    FormatOption {
        name: "connection",
        default: "textscan",
        next: "hyper",
        values: Some(&["textscan", "hyper"]),
        guess: "the live connection under the extract: a text file connection to the CSV files \
                (the extract is what is queried), or the `.hyper` file itself with no \
                `<extract>` element",
    },
    FormatOption {
        name: "package-csv",
        default: "no",
        next: "yes",
        values: Some(YES_NO),
        guess: "whether the `.twbx` also holds the CSV files the text file connection names, \
                under `Data/conformance/`; an extract should not need them",
    },
    FormatOption {
        name: "extract-attributes",
        default: "yes",
        next: "no",
        values: Some(YES_NO),
        guess: "`default-settings` and `update-time` on the extract's connection, as the corpus \
                writes them",
    },
    FormatOption {
        name: "remote-types",
        default: "yes",
        next: "no",
        values: Some(YES_NO),
        guess: "`remote-type` codes in the column metadata records (20, 5, 133, 135, 11, 129: \
                the codes the corpus uses for each type)",
    },
    FormatOption {
        name: "capability-record",
        default: "yes",
        next: "no",
        values: Some(YES_NO),
        guess: "the text file connection's `capability` metadata record",
    },
    FormatOption {
        name: "table-calc-ordering",
        default: "Columns",
        next: "Rows",
        values: Some(&["Columns", "Rows"]),
        guess: "the `ordering-type` that is Tableau's Table (down) when the addressing field is \
                on Rows",
    },
    FormatOption {
        name: "table-calc-placement",
        default: "both",
        next: "instance",
        values: Some(&["both", "instance"]),
        guess: "where a table calculation's `<table-calc>` is written: in the calculation and \
                in the column instance, or in the column instance only",
    },
    FormatOption {
        name: "date-options-position",
        default: "after-layout",
        next: "before-extract",
        values: Some(&["after-layout", "before-extract"]),
        guess: "where a data source's `<date-options>` (start of week, fiscal year) goes",
    },
    FormatOption {
        name: "fiscal-year-start",
        default: "name",
        next: "number",
        values: Some(&["name", "number"]),
        guess: "how a data source's `<date-options fiscal-year-start>` names the month: \
                `april` or `4`. A field's own start is written as a number \
                (`fiscal-year-start='7'` on the `<column>`) either way",
    },
    FormatOption {
        name: "selection-relaxation",
        default: "yes",
        next: "no",
        values: Some(YES_NO),
        guess: "`selection-relaxation-option` on each pane",
    },
    FormatOption {
        name: "dashboard-layout",
        default: "layout-basic",
        next: "layout-flow",
        values: Some(&["layout-basic", "layout-flow"]),
        guess: "the `type-v2` of the zone that holds the worksheets",
    },
    FormatOption {
        name: "extract-collation",
        default: "binary",
        next: "en_US_CI",
        values: None,
        guess: "the collation of the extracts' text columns, which `build_twbx.py` passes to \
                the Hyper API (`binary`: the API's default). What Tableau writes is not known; \
                the `Collation` worksheets see the effect",
    },
    FormatOption {
        name: "object-ids",
        default: "suffixed",
        next: "plain",
        values: Some(&["suffixed", "plain"]),
        guess: "a logical table's object id and extract table name: the caption and a \
                32-digit hexadecimal suffix, as the corpus has them, or the caption alone",
    },
    FormatOption {
        name: "dual-axis",
        default: "fold",
        next: "panes",
        values: Some(&["fold", "panes"]),
        guess: "how a dual axis is written: the panes and a `fold='true'` axis encoding in the \
                worksheet's style, or the panes alone. No corpus fixture has the XML of a dual \
                axis on the same measure twice",
    },
    FormatOption {
        name: "relative-date-field",
        default: "none:qk",
        next: "tmn:ok",
        values: Some(&["none:qk", "tmn:ok"]),
        guess: "the column instance a relative-date filter names: the exact date, continuous, \
                or the month, discrete, as one fixture has it",
    },
    FormatOption {
        name: "relative-date-anchor",
        default: "period-anchor",
        next: "hash",
        values: Some(&["period-anchor", "iso", "hash"]),
        guess: "how a relative-date filter's anchor is written: `period-anchor='#2024-03-15 \
                00:00:00#'`, as every anchored filter of the census of public workbooks has it, \
                or the earlier guesses `anchor='2024-03-15'` and `anchor='#2024-03-15#'`",
    },
    FormatOption {
        name: "relative-date-period",
        default: "v2",
        next: "both",
        values: Some(&["v2", "both", "v1"]),
        guess: "how a relative-date filter's period is written: `period-type-v2` alone (the \
                census' version 18.1 workbooks, and the only form it has for months), both it \
                and `period-type`, or `period-type` alone (older workbooks)",
    },
];

/// A choice of value for every option: the defaults, less what [`Format::set`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Format {
    changed: BTreeMap<&'static str, String>,
}

/// An option that does not exist, or a value it does not accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError(String);

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FormatError {}

fn option(name: &str) -> Option<&'static FormatOption> {
    OPTIONS.iter().find(|o| o.name == name)
}

impl Format {
    /// Sets `name` to `value`, or to its next value when `value` is `None`.
    ///
    /// # Errors
    ///
    /// When there is no option `name`, or it does not accept `value`.
    pub fn set(&mut self, name: &str, value: Option<&str>) -> Result<(), FormatError> {
        let Some(option) = option(name) else {
            let names: Vec<&str> = OPTIONS.iter().map(|o| o.name).collect();
            return Err(FormatError(format!(
                "no format option `{name}`; the options are {}",
                names.join(", ")
            )));
        };
        let value = value.unwrap_or(option.next);
        if let Some(values) = option.values
            && !values.contains(&value)
        {
            return Err(FormatError(format!(
                "`{name}` takes {}, not `{value}`",
                values.join(" or ")
            )));
        }
        if value == option.default {
            self.changed.remove(option.name);
        } else {
            self.changed.insert(option.name, value.to_owned());
        }
        Ok(())
    }

    /// Parses `name` or `name=value` and sets it ([`Format::set`]).
    ///
    /// # Errors
    ///
    /// As [`Format::set`].
    pub fn apply(&mut self, assignment: &str) -> Result<(), FormatError> {
        match assignment.split_once('=') {
            Some((name, value)) => self.set(name.trim(), Some(value.trim())),
            None => self.set(assignment.trim(), None),
        }
    }

    /// The options set to something other than their default, with their values.
    #[must_use]
    pub fn changed(&self) -> Vec<(&'static str, &str)> {
        self.changed.iter().map(|(k, v)| (*k, v.as_str())).collect()
    }

    /// The value of option `name`: what was set, or its default. An unknown name is empty.
    #[must_use]
    pub fn get(&self, name: &str) -> &str {
        self.changed
            .get(name)
            .map(String::as_str)
            .or_else(|| option(name).map(|o| o.default))
            .unwrap_or_default()
    }

    /// Whether a yes-or-no option is `yes`.
    pub(crate) fn yes(&self, name: &str) -> bool {
        self.get(name) == "yes"
    }

    /// Whether option `name` has `value`.
    pub(crate) fn is(&self, name: &str, value: &str) -> bool {
        self.get(name) == value
    }
}

/// The options as a Markdown table, for the README.
#[must_use]
pub fn options_markdown() -> String {
    let mut out =
        String::from("| Option | Default | Next | What it guesses |\n|---|---|---|---|\n");
    for o in OPTIONS {
        let _ = writeln!(
            out,
            "| `{}` | `{}` | `{}` | {} |",
            o.name, o.default, o.next, o.guess
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_option_accepts_its_default_and_its_next_value() {
        for option in OPTIONS {
            assert_ne!(option.default, option.next, "{}", option.name);
            let mut format = Format::default();
            format.set(option.name, Some(option.default)).unwrap();
            assert_eq!(format, Format::default(), "{}", option.name);
            format.set(option.name, None).unwrap();
            assert_eq!(format.get(option.name), option.next);
        }
    }

    #[test]
    fn an_unknown_option_or_value_is_refused() {
        let mut format = Format::default();
        assert!(format.apply("no-such-option").is_err());
        assert!(format.apply("connection=odbc").is_err());
        format.apply("connection=hyper").unwrap();
        assert_eq!(format.changed(), vec![("connection", "hyper")]);
    }
}
