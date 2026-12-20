//! What kind of change a worksheet's fused or request texts went through.
//!
//! A text is cut into statements: each definition of its `DEFINE` block (a measure, table,
//! column or function) is one, and each `EVALUATE` with its `ORDER BY` is one, together with the
//! variables the `DEFINE` block declares (an evaluation reads them). The statements of all of a
//! worksheet's texts of one part are compared as a multiset, so that neither their order, nor
//! the request a statement moved to, nor where a measure definition stands counts.

use serde::Serialize;

/// How the fused or request texts of a worksheet whose query text changed differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Change {
    /// Every statement of the base is still there, byte for byte: the texts only gained
    /// statements (or their statements moved).
    GainedStatements,
    /// The worksheet's other texts are unchanged, and each statement of the base that is not
    /// there byte for byte has a counterpart that gained one or more grains: the counterpart has
    /// every grain the base statement has, in their order, and apart from the grains it gained
    /// only slot numbers (`__grainN`, `"@grain", N`, `@gN`, `@mN`, each base number become one
    /// new number, no two the same), blank filler columns
    /// (`"<name>", CONVERT(BLANK(), <type>)`) and the result's columns for the gained grains
    /// (a slot projected under a name, and its key in the `ORDER BY`) differ.
    GainedGrain,
    /// A statement changed otherwise, or was removed.
    Other,
}

impl Change {
    /// How the Markdown report names it.
    pub const fn label(self) -> &'static str {
        match self {
            Self::GainedStatements => "gained statements",
            Self::GainedGrain => "a shared statement gained a grain",
            Self::Other => "changed",
        }
    }
}

/// How the texts `base` became `new`. `others_unchanged` says whether the worksheet's other
/// texts are unchanged, without which no change is [`Change::GainedGrain`].
pub fn classify(base: &[String], new: &[String], others_unchanged: bool) -> Change {
    let mut remaining: Vec<String> = new.iter().flat_map(|t| statements(t)).collect();
    let mut missing = Vec::new();
    for statement in base.iter().flat_map(|t| statements(t)) {
        match remaining.iter().position(|s| *s == statement) {
            Some(i) => {
                remaining.swap_remove(i);
            }
            None => missing.push(statement),
        }
    }
    if missing.is_empty() {
        return Change::GainedStatements;
    }
    if !others_unchanged {
        return Change::Other;
    }
    for statement in &missing {
        match remaining.iter().position(|s| gained_grain(statement, s)) {
            Some(i) => {
                remaining.swap_remove(i);
            }
            None => return Change::Other,
        }
    }
    Change::GainedGrain
}

/// The statements of one DAX text, as described in the module's documentation.
fn statements(text: &str) -> Vec<String> {
    const DEFINITIONS: [&str; 4] = ["MEASURE ", "TABLE ", "COLUMN ", "FUNCTION "];
    // Lines outside any definition or evaluation, kept so that no change goes unseen.
    let mut loose = String::new();
    let mut definitions = Vec::new();
    let mut variables = String::new();
    let mut evaluations = Vec::new();
    // What the current line belongs to.
    enum Part {
        Nothing,
        Definition,
        Variable,
        Evaluation,
    }
    let mut into = Part::Nothing;
    for line in text.lines() {
        if line.trim_end() == "DEFINE" {
            into = Part::Nothing;
            continue;
        }
        if line.starts_with("EVALUATE") {
            evaluations.push(String::new());
            into = Part::Evaluation;
        } else if !matches!(into, Part::Evaluation)
            && let Some(rest) = line.strip_prefix("    ")
            && !rest.starts_with(' ')
        {
            if DEFINITIONS.iter().any(|d| rest.starts_with(d)) {
                definitions.push(String::new());
                into = Part::Definition;
            } else if rest.starts_with("VAR ") {
                into = Part::Variable;
            }
        }
        let target = match into {
            Part::Nothing => Some(&mut loose),
            Part::Definition => definitions.last_mut(),
            Part::Variable => Some(&mut variables),
            Part::Evaluation => evaluations.last_mut(),
        };
        if let Some(target) = target {
            target.push_str(line);
            target.push('\n');
        }
    }
    let loose = (!loose.is_empty()).then_some(loose);
    loose
        .into_iter()
        .chain(definitions)
        .chain(evaluations.into_iter().map(|e| format!("{variables}{e}")))
        .collect()
}

/// Whether the statement `new` is `base` with one or more grains gained. The base's grains must
/// be found among the new ones in their order, the lines outside the grains must be the base's
/// with only result columns gained (see [`Slots::extends`]), and every slot number of the base
/// must have become one number of the new statement, no two the same.
fn gained_grain(base: &str, new: &str) -> bool {
    let (base_rest, base_grains) = grains(base);
    let (new_rest, new_grains) = grains(new);
    if base_grains.len() < 2 || new_grains.len() <= base_grains.len() {
        return false;
    }
    let mut slots = Slots::default();
    let mut candidates = new_grains.iter();
    for grain in &base_grains {
        let Some(found) = candidates.find(|g| same_lines(g, grain)) else {
            return false;
        };
        for (b, n) in grain.iter().zip(found) {
            slots.pair(b, n);
        }
    }
    slots.extends(&base_rest, &new_rest) && slots.consistent()
}

/// Whether two runs of lines read the same but for their slot numbers.
fn same_lines(a: &[Line], b: &[Line]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.erased == y.erased)
}

/// One normalized line: its slot numbers replaced by `#`, and the numbers it had, by kind.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    erased: String,
    numbers: Vec<(&'static str, String)>,
}

/// The slot numbers of a base statement and what each became, by kind.
#[derive(Default)]
struct Slots {
    pairs: Vec<(&'static str, String, String)>,
}

impl Slots {
    /// Records what the numbers of `base` became in `new`, a line that reads the same.
    fn pair(&mut self, base: &Line, new: &Line) {
        for ((kind, b), (_, n)) in base.numbers.iter().zip(&new.numbers) {
            self.pairs.push((kind, b.clone(), n.clone()));
        }
    }

    /// Whether every number of a kind became one number, and no two the same one.
    fn consistent(&self) -> bool {
        self.pairs.iter().all(|(kind, b, n)| {
            self.pairs
                .iter()
                .all(|(k, b2, n2)| k != kind || (b == b2) == (n == n2))
        })
    }

    /// Whether the lines outside the grains, `new`, are `base` with only columns of the result
    /// gained: lines `"<name>", [@<slot>]` that project a slot, and keys of the `ORDER BY` that
    /// name such a gained column, the base's keys kept in their order. The result's columns
    /// are matched by name, since a renumbering reorders them.
    fn extends(&mut self, base: &[Line], new: &[Line]) -> bool {
        let projected = |lines: &[Line]| -> Vec<(String, Line)> {
            lines
                .iter()
                .filter_map(|l| projected_slot(&l.erased).map(|n| (n.to_owned(), l.clone())))
                .collect()
        };
        let mut base_columns = projected(base);
        let mut gained: Vec<String> = Vec::new();
        for (name, line) in projected(new) {
            match base_columns.iter().position(|(n, _)| *n == name) {
                Some(i) => {
                    let (_, b) = base_columns.swap_remove(i);
                    if b.erased != line.erased {
                        return false;
                    }
                    self.pair(&b, &line);
                }
                None => gained.push(name),
            }
        }
        if !base_columns.is_empty() {
            return false;
        }
        let others = |lines: &[Line]| -> Vec<Line> {
            lines
                .iter()
                .filter(|l| projected_slot(&l.erased).is_none())
                .cloned()
                .collect()
        };
        let (base, new) = (others(base), others(new));
        if base.len() != new.len() {
            return false;
        }
        for (b, n) in base.iter().zip(&new) {
            if b.erased == n.erased {
                self.pair(b, n);
                continue;
            }
            let (Some(base_keys), Some(keys)) = (
                b.erased.strip_prefix("ORDER BY "),
                n.erased.strip_prefix("ORDER BY "),
            ) else {
                return false;
            };
            let mut base_keys = order_keys(base_keys).peekable();
            for key in order_keys(keys) {
                if base_keys.peek() == Some(&key) {
                    base_keys.next();
                } else if !gained.iter().any(|g| g == key) {
                    return false;
                }
            }
            if base_keys.next().is_some() {
                return false;
            }
        }
        true
    }
}

/// The column names of an `ORDER BY` list: `[a], [b]` gives `a` and `b`.
fn order_keys(keys: &str) -> impl Iterator<Item = &str> {
    let keys = keys.trim();
    let keys = keys
        .strip_prefix('[')
        .and_then(|k| k.strip_suffix(']'))
        .unwrap_or(keys);
    keys.split("], [")
}

/// The name of a result column that projects a slot: `"<name>", [@g#]` or `[@m#]`.
fn projected_slot(line: &str) -> Option<&str> {
    let (name, slot) = line.strip_prefix('"')?.split_once("\", [@")?;
    matches!(slot, "g#]" | "m#]").then_some(name)
}

/// A statement cut into what is outside its grains and each grain (its variable and its branch
/// of the union), every line normalized (see [`normalized`]).
fn grains(statement: &str) -> (Vec<Line>, Vec<Vec<Line>>) {
    let lines: Vec<&str> = statement.lines().collect();
    let indent = |line: &str| line.len() - line.trim_start().len();
    let grain_number = |line: &str| -> Option<String> {
        let rest = line.trim().strip_prefix("__grain")?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty() && rest[digits.len()..].trim_end_matches(',').is_empty())
            .then_some(digits)
    };
    let mut by_number: Vec<(String, Vec<&str>)> = Vec::new();
    let mut outside = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        let var = trimmed
            .strip_prefix("VAR ")
            .and_then(|v| v.strip_suffix(" ="))
            .and_then(grain_number);
        let branch = (trimmed == "SELECTCOLUMNS(")
            .then(|| lines.get(i + 1).copied().and_then(grain_number))
            .flatten();
        let is_branch = branch.is_some();
        let Some(number) = var.or(branch) else {
            outside.push(line);
            i += 1;
            continue;
        };
        // A variable runs to the next line as shallow as its own; a branch to its closing
        // parenthesis, at its own depth.
        let start = indent(line);
        let mut end = i + 1;
        while end < lines.len() {
            let next = lines[end];
            if indent(next) <= start && !next.trim().is_empty() {
                if is_branch && next.trim_start().starts_with(')') {
                    end += 1;
                }
                break;
            }
            end += 1;
        }
        let block = &lines[i..end];
        match by_number.iter_mut().find(|(n, _)| *n == number) {
            Some((_, grain)) => grain.extend_from_slice(block),
            None => by_number.push((number, block.to_vec())),
        }
        i = end;
    }
    let grains = by_number
        .into_iter()
        .map(|(_, lines)| lines.into_iter().filter_map(normalized).collect())
        .collect();
    let mut rest: Vec<Line> = outside.into_iter().filter_map(normalized).collect();
    // A union of grains reads the same as the one grain it was: its own lines are not the
    // statement's.
    if let Some(i) = rest.iter().position(|l| l.erased == "UNION(") {
        rest.remove(i);
        if rest.get(i).is_some_and(|l| l.erased == ")") {
            rest.remove(i);
        }
    }
    (rest, grains)
}

/// One line with its indentation and trailing comma removed and its slot numbers replaced by
/// `#`; nothing for a blank filler column.
fn normalized(line: &str) -> Option<Line> {
    // `__grainN` and `"@grain", N` number the same grains.
    const SLOTS: [(&str, &str); 4] = [
        ("__grain", "grain"),
        ("\"@grain\", ", "grain"),
        ("@g", "g"),
        ("@m", "m"),
    ];
    let mut erased = line.trim().trim_end_matches(',').to_owned();
    let mut numbers = Vec::new();
    for (prefix, kind) in SLOTS {
        erased = renumbered(&erased, prefix, |n| numbers.push((kind, n.to_owned())));
    }
    let filler = erased.starts_with('"')
        && erased
            .split_once("\", CONVERT(BLANK(), ")
            .is_some_and(|(name, ty)| {
                !name[1..].contains('"')
                    && ty
                        .strip_suffix(')')
                        .is_some_and(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_uppercase()))
            });
    (!filler && !erased.is_empty()).then_some(Line { erased, numbers })
}

/// `line` with the digits that follow each `prefix` replaced by one `#`, each number given to
/// `found`.
fn renumbered(line: &str, prefix: &str, mut found: impl FnMut(&str)) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find(prefix) {
        let after = at + prefix.len();
        out.push_str(&rest[..after]);
        let digits = rest[after..]
            .chars()
            .take_while(char::is_ascii_digit)
            .count();
        if digits > 0 {
            out.push('#');
            found(&rest[after..after + digits]);
        }
        rest = &rest[after + digits..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{Change, classify, statements};

    const MEASURES: &str = "DEFINE\n    MEASURE 'T'[A] =\n        SUM('T'[x])\n    MEASURE 'T'[B] =\n        MIN('T'[y])\n";

    fn single(column: &str) -> String {
        format!(
            "EVALUATE\n    VAR __result =\n        SUMMARIZECOLUMNS(\n            'T'[{column}],\n            \"@m1\", [A]\n        )\n    RETURN\n    SELECTCOLUMNS(\n        __result,\n        \"{column}\", 'T'[{column}],\n        \"A\", [@m1]\n    )\nORDER BY [{column}]\n"
        )
    }

    /// A statement whose union has one grain per column of `grains`, every grain over the same
    /// two slot columns, in that order.
    fn shared(grains: &[&str]) -> String {
        let mut text = String::from("EVALUATE\n");
        for (k, column) in grains.iter().enumerate() {
            text.push_str(&format!(
                "    VAR __grain{} =\n        SUMMARIZECOLUMNS(\n            'T'[{column}],\n            \"@rows\", COUNTROWS('T')\n        )\n",
                k + 1
            ));
        }
        text.push_str("    VAR __result =\n        UNION(\n");
        let slots: Vec<&str> = {
            let mut s: Vec<&str> = grains.to_vec();
            s.sort_unstable();
            s.dedup();
            s
        };
        let branches: Vec<String> = grains
            .iter()
            .enumerate()
            .map(|(k, column)| {
                let mut b = format!(
                    "            SELECTCOLUMNS(\n                __grain{},\n                \"@grain\", {},\n",
                    k + 1,
                    k + 1
                );
                for (i, slot) in slots.iter().enumerate() {
                    if slot == column {
                        b.push_str(&format!("                \"@g{}\", 'T'[{slot}],\n", i + 1));
                    } else {
                        b.push_str(&format!(
                            "                \"@g{}\", CONVERT(BLANK(), STRING),\n",
                            i + 1
                        ));
                    }
                }
                b.push_str("                \"@rows\", [@rows]\n            )");
                b
            })
            .collect();
        text.push_str(&branches.join(",\n"));
        text.push_str("\n        )\n    RETURN\n    SELECTCOLUMNS(\n        __result,\n");
        for (i, slot) in slots.iter().enumerate() {
            text.push_str(&format!("        \"{slot}\", [@g{}],\n", i + 1));
        }
        text.push_str("        \"@grain\", [@grain]\n    )\nORDER BY [@grain]\n");
        text
    }

    #[test]
    fn a_text_is_cut_into_its_definitions_and_its_evaluations_with_the_variables_they_read() {
        let text = format!("{MEASURES}{}{}", single("x"), single("y"));
        let cut = statements(&text);
        assert_eq!(cut.len(), 4, "{cut:#?}");
        assert!(cut[0].starts_with("    MEASURE 'T'[A]"));
        assert!(cut[2].starts_with("EVALUATE") && cut[2].contains("ORDER BY [x]"));
        let fused = "DEFINE\n    MEASURE 'T'[A] =\n        SUM('T'[x])\n    VAR __grain1 =\n        SUMMARIZECOLUMNS('T'[x])\nEVALUATE __grain1\nORDER BY [x]\n";
        let cut = statements(fused);
        assert_eq!(
            cut,
            [
                "    MEASURE 'T'[A] =\n        SUM('T'[x])\n",
                "    VAR __grain1 =\n        SUMMARIZECOLUMNS('T'[x])\nEVALUATE __grain1\nORDER BY [x]\n"
            ]
        );
    }

    #[test]
    fn a_text_that_only_gained_statements_or_moved_a_definition_gained_statements() {
        let base = [format!("{MEASURES}{}", single("x"))];
        // A statement and a measure gained, the measures in another order, the statements
        // split over two requests.
        let moved = "DEFINE\n    MEASURE 'T'[B] =\n        MIN('T'[y])\n    MEASURE 'T'[C] =\n        MAX('T'[z])\n    MEASURE 'T'[A] =\n        SUM('T'[x])\n";
        let new = [format!("{moved}{}", single("y")), single("x")];
        assert_eq!(classify(&base, &new, false), Change::GainedStatements);
        // A statement removed.
        assert_eq!(
            classify(&base, &[format!("{MEASURES}{}", single("y"))], true),
            Change::Other
        );
        // A measure's definition changed.
        let changed = format!("{}{}", MEASURES.replace("MIN", "MAX"), single("x"));
        assert_eq!(classify(&base, &[changed], true), Change::Other);
    }

    #[test]
    fn a_shared_statement_that_gained_a_grain_is_told_apart_from_any_other_change() {
        let base = [format!("{MEASURES}{}", shared(&["x", "y"]))];
        // A grain gained at the end, and in the middle, which renumbers the grains after it.
        for grains in [["x", "y", "x"], ["x", "x", "y"]] {
            let new = [format!("{MEASURES}{}", shared(&grains))];
            assert_eq!(
                classify(&base, &new, true),
                Change::GainedGrain,
                "{grains:?}"
            );
        }
        // A grain over a new column gives every other branch a blank filler column, and the
        // result a column of its own.
        let new = [format!("{MEASURES}{}", shared(&["x", "z", "y"]))];
        assert_eq!(classify(&base, &new, true), Change::GainedGrain);
        // But a column of the result that is not a slot, or a column lost, is a change.
        let gained = shared(&["x", "z", "y"]);
        let expression = gained.replace("\"z\", [@g3]", "\"z\", [A]");
        assert_eq!(
            classify(&base, &[format!("{MEASURES}{expression}")], true),
            Change::Other
        );
        let lost = gained.replace("        \"x\", [@g1],\n", "");
        assert_eq!(
            classify(&base, &[format!("{MEASURES}{lost}")], true),
            Change::Other
        );
        // Only when the worksheet's other texts are unchanged.
        let new = [format!("{MEASURES}{}", shared(&["x", "y", "x"]))];
        assert_eq!(classify(&base, &new, false), Change::Other);
        // A grain changed rather than gained.
        let new = [format!("{MEASURES}{}", shared(&["x", "x", "x"]))];
        assert_eq!(classify(&base, &new, true), Change::Other);
        // A grain lost.
        let new = [format!("{MEASURES}{}", shared(&["x", "y", "x"]))];
        assert_eq!(classify(&new, &base, true), Change::Other);
        // A statement of a single grain that became a union is not a shared statement.
        let base = [format!("{MEASURES}{}", single("x"))];
        assert_eq!(classify(&base, &new, true), Change::Other);
    }

    /// The shape the census showed: a grain over a new column inserted before the two a request
    /// shared, which renumbers the others' measure slots, retypes their fillers and gains a key
    /// in the order, while the request gains the measures the new grain reads.
    #[test]
    fn a_grain_inserted_first_with_its_own_column_and_measures_gained_a_grain() {
        let base = "DEFINE\n    MEASURE 'T'[A] =\n        SUM('T'[a])\nEVALUATE\n    VAR __grain1 =\n        SUMMARIZECOLUMNS(\n            \"@rows\", COUNTROWS('T'),\n            \"@m1\", [A]\n        )\n    VAR __grain2 =\n        SUMMARIZECOLUMNS(\n            \"@rows\", COUNTROWS('T'),\n            \"@m2\", [B]\n        )\n    VAR __result =\n        UNION(\n            SELECTCOLUMNS(\n                __grain1,\n                \"@grain\", 1,\n                \"@rows\", [@rows],\n                \"@m1\", [@m1],\n                \"@m2\", CONVERT(BLANK(), INTEGER)\n            ),\n            SELECTCOLUMNS(\n                __grain2,\n                \"@grain\", 2,\n                \"@rows\", [@rows],\n                \"@m1\", CONVERT(BLANK(), DOUBLE),\n                \"@m2\", [@m2]\n            )\n        )\n    RETURN\n    SELECTCOLUMNS(\n        __result,\n        \"A\", [@m1],\n        \"B\", [@m2],\n        \"@grain\", [@grain]\n    )\nORDER BY [@grain]\n";
        let new = "DEFINE\n    MEASURE 'T'[C] =\n        COUNT('T'[c])\n    MEASURE 'T'[A] =\n        SUM('T'[a])\nEVALUATE\n    VAR __grain1 =\n        SUMMARIZECOLUMNS(\n            'T'[q],\n            \"@rows\", COUNTROWS('T'),\n            \"@m1\", [C]\n        )\n    VAR __grain2 =\n        SUMMARIZECOLUMNS(\n            \"@rows\", COUNTROWS('T'),\n            \"@m2\", [A]\n        )\n    VAR __grain3 =\n        SUMMARIZECOLUMNS(\n            \"@rows\", COUNTROWS('T'),\n            \"@m3\", [B]\n        )\n    VAR __result =\n        UNION(\n            SELECTCOLUMNS(\n                __grain1,\n                \"@grain\", 1,\n                \"@g1\", 'T'[q],\n                \"@rows\", [@rows],\n                \"@m1\", [@m1],\n                \"@m2\", CONVERT(BLANK(), DOUBLE),\n                \"@m3\", CONVERT(BLANK(), INTEGER)\n            ),\n            SELECTCOLUMNS(\n                __grain2,\n                \"@grain\", 2,\n                \"@g1\", CONVERT(BLANK(), STRING),\n                \"@rows\", [@rows],\n                \"@m1\", CONVERT(BLANK(), INTEGER),\n                \"@m2\", [@m2],\n                \"@m3\", CONVERT(BLANK(), INTEGER)\n            ),\n            SELECTCOLUMNS(\n                __grain3,\n                \"@grain\", 3,\n                \"@g1\", CONVERT(BLANK(), STRING),\n                \"@rows\", [@rows],\n                \"@m1\", CONVERT(BLANK(), INTEGER),\n                \"@m2\", CONVERT(BLANK(), DOUBLE),\n                \"@m3\", [@m3]\n            )\n        )\n    RETURN\n    SELECTCOLUMNS(\n        __result,\n        \"q\", [@g1],\n        \"C\", [@m1],\n        \"A\", [@m2],\n        \"B\", [@m3],\n        \"@grain\", [@grain]\n    )\nORDER BY [@grain], [q]\n";
        let (base, new) = ([base.to_owned()], [new.to_owned()]);
        assert_eq!(classify(&base, &new, true), Change::GainedGrain);
        // The order gaining a key that no gained column names, or losing one, is a change.
        let other_key = new[0].replace("ORDER BY [@grain], [q]", "ORDER BY [@grain], [A]");
        assert_eq!(classify(&base, &[other_key], true), Change::Other);
        let lost_key = new[0].replace("ORDER BY [@grain], [q]", "ORDER BY [q]");
        assert_eq!(classify(&base, &[lost_key], true), Change::Other);
        // An old grain reading another measure is a change.
        let reread = new[0].replace("\"@m2\", [A]", "\"@m2\", [C]");
        assert_eq!(classify(&base, &[reread], true), Change::Other);
        // The result's columns in another order are not; two of them swapping slots is.
        let reordered = new[0].replace(
            "        \"A\", [@m2],\n        \"B\", [@m3],\n",
            "        \"B\", [@m3],\n        \"A\", [@m2],\n",
        );
        assert_ne!(reordered, new[0]);
        assert_eq!(classify(&base, &[reordered], true), Change::GainedGrain);
        let swapped = new[0].replace(
            "        \"A\", [@m2],\n        \"B\", [@m3],\n",
            "        \"A\", [@m3],\n        \"B\", [@m2],\n",
        );
        assert_eq!(classify(&base, &[swapped], true), Change::Other);
    }
}
