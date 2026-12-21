//! The remainder of a blocked worksheet as a document (`queries/<name>.remainder.md` of a
//! generated app): what blocked it, and its hand-off ([`Finishing`]) written for whoever writes
//! its query by hand. Everything in it is the plan's; nothing is inferred.

use std::fmt::Write as _;

use rfm_ir::plan::{Finishing, FinishingKey, WorksheetPlan};
use serde::Serialize;

use crate::dax::column_ref;

/// The remainder document of a worksheet; `None` when it has no hand-off (it is planned, or
/// the plan keeps no finishing columns).
#[must_use]
pub fn render(worksheet: &WorksheetPlan) -> Option<String> {
    let finishing = worksheet.finishing.as_ref()?;
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", one_line(&worksheet.name));
    // The third line says whether the worksheet can be finished against this model at all, and
    // why not, before anything else.
    let _ = writeln!(out, "{}\n", status(finishing));
    out.push_str("The data path planned no query for this worksheet:\n\n");
    for b in &worksheet.blockers {
        let _ = writeln!(
            out,
            "- `{}` ({}): {}",
            b.construct,
            b.code,
            one_line(&b.message)
        );
    }
    data(&mut out, finishing);
    derived(&mut out, finishing);
    parameters(&mut out, finishing);
    joins(&mut out, finishing);
    filters(&mut out, finishing);
    shelves(&mut out, finishing);
    Some(out)
}

/// One line: whether the model holds every column of data the worksheet reads, and when it
/// does not, each missing field with the reason.
fn status(finishing: &Finishing) -> String {
    if finishing.complete {
        return "**Data: complete.** The model holds every column of data this worksheet reads; \
                those no converted worksheet reads are hidden, in the display folder \
                `Finishing`."
            .to_owned();
    }
    let missing: Vec<String> = finishing
        .reads
        .iter()
        .filter(|r| r.column.is_none())
        .map(|r| {
            let why = r.absent.as_deref().unwrap_or("not in the model");
            format!("{} ({})", one_line(&r.caption), one_line(why))
        })
        .collect();
    format!(
        "**Data: incomplete.** The model lacks {} of the {} columns of data this worksheet \
         reads, so it cannot be finished against this model alone: {}.",
        missing.len(),
        finishing.reads.len(),
        missing.join("; ")
    )
}

fn data(out: &mut String, finishing: &Finishing) {
    if finishing.reads.is_empty() {
        return;
    }
    out.push_str("\n## Data\n\n| Field | Model column | Type |\n| --- | --- | --- |\n");
    for read in &finishing.reads {
        let column = match (&read.column, &read.absent) {
            (Some(c), _) => format!("`{}`", cell(&column_ref(c))),
            (None, Some(why)) => format!("not in the model: {}", cell(why)),
            (None, None) => "not in the model".to_owned(),
        };
        let value_type = read.value_type.map(|t| compact(&t)).unwrap_or_default();
        let _ = writeln!(out, "| {} | {column} | {value_type} |", cell(&read.caption));
    }
    for read in &finishing.reads {
        if let (Some(column), Some(exact)) = (&read.column, &read.exact) {
            let _ = writeln!(
                out,
                "\n`{}` holds values finer than the model's date-time type keeps: values below \
                 3.33 ms are rounded in this column; truncate or compare on `{}`, its \
                 microseconds since 1970-01-01 00:00:00 as a whole number.",
                code(&column_ref(column)),
                code(&column_ref(exact))
            );
        }
    }
}

fn derived(out: &mut String, finishing: &Finishing) {
    if finishing.derived.is_empty() {
        return;
    }
    out.push_str(
        "\n## Calculations\n\nNot model columns unless a column is named: each is to be \
         computed in the query from what it reads.\n",
    );
    for d in &finishing.derived {
        let mut about = vec![compact(&d.kind)];
        if let Some(level) = &d.level {
            about.push(compact(level));
        }
        let _ = writeln!(
            out,
            "\n### {} ({})\n",
            one_line(&d.caption),
            about.join(", ")
        );
        if let Some(formula) = &d.formula {
            let fence = fence(formula);
            let _ = writeln!(out, "{fence}\n{formula}\n{fence}\n");
        }
        if let Some(grouping) = &d.grouping {
            let _ = writeln!(out, "- Definition: `{}`", code(&compact(grouping)));
        }
        if let Some(set) = &d.set {
            let _ = writeln!(out, "- Members: `{}`", code(&compact(set)));
        }
        if d.formula.is_none() && d.grouping.is_none() && d.set.is_none() {
            // A condition, top-N or range set, a combined field: the tool does not read its
            // definition, so the hand-off says so instead of leaving it out silently.
            out.push_str(
                "- Definition: not read by the tool; take it from the workbook (the field's \
                 dialog in Tableau's data pane)\n",
            );
        }
        if !d.depends_on.is_empty() {
            let reads: Vec<String> = d
                .depends_on
                .iter()
                .map(|id| format!("`{}`", code(id.as_str())))
                .collect();
            let _ = writeln!(out, "- Reads: {}", reads.join(", "));
        }
        if let Some(column) = &d.column {
            let _ = writeln!(out, "- Model column: `{}`", code(&column_ref(column)));
        }
    }
}

fn parameters(out: &mut String, finishing: &Finishing) {
    if finishing.parameters.is_empty() {
        return;
    }
    out.push_str("\n## Parameters\n\n| Parameter | Field | Saved value |\n| --- | --- | --- |\n");
    for p in &finishing.parameters {
        let _ = writeln!(
            out,
            "| {} | `{}` | {} |",
            cell(&p.caption),
            cell(p.field.as_str()),
            p.value
                .as_deref()
                .map_or_else(String::new, |v| format!("`{}`", cell(v)))
        );
    }
}

fn joins(out: &mut String, finishing: &Finishing) {
    if finishing.joins.is_empty() {
        return;
    }
    out.push_str("\n## Relationships\n\n");
    for j in &finishing.joins {
        let end = |key: &FinishingKey| match (&key.field, &key.column) {
            (_, Some(c)) => format!("`{}`", code(&column_ref(c))),
            (Some(_), None) => format!("{} (not in the model)", one_line(&key.caption)),
            (None, None) => format!(
                "`{}` (a calculation of its table's columns)",
                code(&one_line(&key.caption))
            ),
        };
        let mut condition = format!("{} = {}", end(&j.first), end(&j.second));
        for e in &j.further {
            let _ = write!(condition, " and {} = {}", end(&e.first), end(&e.second));
        }
        let _ = writeln!(
            out,
            "- {condition}{}",
            if j.in_model {
                ""
            } else {
                ": not a relationship of the model"
            }
        );
    }
}

fn filters(out: &mut String, finishing: &Finishing) {
    if finishing.filters.is_empty() {
        return;
    }
    out.push_str("\n## Filters\n\n");
    for f in &finishing.filters {
        let mut about = vec![readable(&f.scope)];
        if let Some(stage) = &f.stage {
            about.push(compact(stage));
        }
        if f.context {
            about.push("context".to_owned());
        }
        let applied = if f.applied_in.is_empty() {
            "not applied in the model".to_owned()
        } else {
            format!("rows of {} already pass it", f.applied_in.join(", "))
        };
        let _ = writeln!(
            out,
            "- {} ({}): keeps `{}`; {applied}",
            one_line(&f.caption),
            about.join(", "),
            code(&one_line(&readable(&f.keeps)))
        );
    }
}

fn shelves(out: &mut String, finishing: &Finishing) {
    if finishing.shelves.is_empty() {
        return;
    }
    out.push_str("\n## Shelves\n\n| Place | Field | Instance |\n| --- | --- | --- |\n");
    for s in &finishing.shelves {
        let _ = writeln!(
            out,
            "| {} | {} | `{}` |",
            cell(&readable(&s.place)),
            cell(&s.caption),
            cell(&s.instance)
        );
    }
}

/// A value as text for a reader: a struct with a `kind` as the kind, then its other fields as
/// `field value` (a field named as the kind gives its value alone), nested values as compact
/// JSON; anything else as [`compact`].
fn readable(value: &impl Serialize) -> String {
    let Ok(serde_json::Value::Object(o)) = serde_json::to_value(value) else {
        return compact(value);
    };
    let Some(kind) = o.get("kind").and_then(serde_json::Value::as_str) else {
        return compact(value);
    };
    let text = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    let mut head = kind.to_owned();
    let mut rest = Vec::new();
    for (key, v) in o.iter().filter(|(key, _)| *key != "kind") {
        if key == kind {
            head = format!("{kind} {}", text(v));
        } else {
            rest.push(format!("{key} {}", text(v)));
        }
    }
    if rest.is_empty() {
        head
    } else {
        format!("{head}: {}", rest.join(", "))
    }
}

/// A value as compact JSON; a string or a struct of one string `kind` as its text alone.
fn compact(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(serde_json::Value::Object(o))
            if o.len() == 1 && o.get("kind").is_some_and(serde_json::Value::is_string) =>
        {
            o["kind"].as_str().unwrap_or_default().to_owned()
        }
        Ok(v) => v.to_string(),
        Err(_) => String::new(),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text in a cell of a Markdown table, on one line.
#[must_use]
pub fn cell(text: &str) -> String {
    code(&one_line(text)).replace('|', "\\|")
}

/// Text inside an inline code span: backticks would end it.
fn code(text: &str) -> String {
    text.replace('`', "'")
}

/// A code fence longer than any run of backticks in `text`.
fn fence(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    "`".repeat((longest + 1).max(3))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::plan::ColumnRef;

    #[test]
    fn fences_outlast_the_formula() {
        assert_eq!(fence("SUM([a])"), "```");
        assert_eq!(fence("a ```` b"), "`````");
        assert_eq!(cell("a | b\nc"), "a \\| b c");
    }

    #[test]
    fn an_incomplete_hand_off_names_each_missing_column_and_why() {
        use rfm_ir::plan::FinishingRead;
        use rfm_ir::{NodeId, NodeKind};
        let read = |name: &str, column: Option<ColumnRef>, absent: Option<&str>| FinishingRead {
            field: NodeId::root(NodeKind::new("field"), name),
            caption: name.to_owned(),
            value_type: None,
            column,
            exact: None,
            absent: absent.map(str::to_owned),
        };
        let mut finishing = Finishing {
            complete: false,
            reads: vec![
                read(
                    "Amount",
                    Some(ColumnRef {
                        table: "Sales".to_owned(),
                        column: "Amount".to_owned(),
                    }),
                    None,
                ),
                read("Region", None, Some("the staged copy has no column for it")),
                read("Opened", None, Some("a time of day")),
            ],
            derived: Vec::new(),
            parameters: Vec::new(),
            joins: Vec::new(),
            filters: Vec::new(),
            shelves: Vec::new(),
        };
        assert_eq!(
            status(&finishing),
            "**Data: incomplete.** The model lacks 2 of the 3 columns of data this worksheet \
             reads, so it cannot be finished against this model alone: Region (the staged copy \
             has no column for it); Opened (a time of day)."
        );
        finishing.complete = true;
        assert!(status(&finishing).starts_with("**Data: complete.**"));
    }

    #[test]
    fn a_composite_relationship_lists_every_equality() {
        use rfm_ir::plan::{FinishingEquality, FinishingJoin};
        use rfm_ir::{NodeId, NodeKind};
        let key = |caption: &str, column: Option<(&str, &str)>, field: bool| FinishingKey {
            field: field.then(|| NodeId::root(NodeKind::new("field"), caption)),
            caption: caption.to_owned(),
            column: column.map(|(table, column)| ColumnRef {
                table: table.to_owned(),
                column: column.to_owned(),
            }),
        };
        let finishing = Finishing {
            complete: true,
            reads: Vec::new(),
            derived: Vec::new(),
            parameters: Vec::new(),
            joins: vec![FinishingJoin {
                first: key("Zone", Some(("Sales", "Zone")), true),
                second: key("Zone", Some(("Targets", "Zone")), true),
                further: vec![FinishingEquality {
                    first: key("YEAR([Sold On])", None, false),
                    second: key("Year", None, true),
                }],
                in_model: false,
            }],
            filters: Vec::new(),
            shelves: Vec::new(),
        };
        let mut out = String::new();
        joins(&mut out, &finishing);
        assert_eq!(
            out,
            "\n## Relationships\n\n- `'Sales'[Zone]` = `'Targets'[Zone]` and `YEAR([Sold On])` \
             (a calculation of its table's columns) = Year (not in the model): not a \
             relationship of the model\n"
        );
    }

    #[test]
    fn a_rounded_time_stamp_names_its_microseconds() {
        use rfm_ir::plan::{FinishingRead, ScalarType};
        use rfm_ir::{NodeId, NodeKind};
        let column = |name: &str| ColumnRef {
            table: "Log".to_owned(),
            column: name.to_owned(),
        };
        let finishing = Finishing {
            complete: true,
            reads: vec![FinishingRead {
                field: NodeId::root(NodeKind::new("field"), "Done"),
                caption: "Done".to_owned(),
                value_type: Some(ScalarType::DateTime),
                column: Some(column("Done")),
                exact: Some(column("Done (microseconds)")),
                absent: None,
            }],
            derived: Vec::new(),
            parameters: Vec::new(),
            joins: Vec::new(),
            filters: Vec::new(),
            shelves: Vec::new(),
        };
        let mut out = String::new();
        data(&mut out, &finishing);
        assert!(
            out.ends_with(
                "\n`'Log'[Done]` holds values finer than the model's date-time type keeps: \
                 values below 3.33 ms are rounded in this column; truncate or compare on \
                 `'Log'[Done (microseconds)]`, its microseconds since 1970-01-01 00:00:00 as a \
                 whole number.\n"
            ),
            "{out}"
        );
    }
}
