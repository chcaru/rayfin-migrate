//! Header order: the members of a chart's discrete headers in the order Tableau displays them.
//!
//! [`compare_side`] takes one side (rows or columns) of Tableau's display order for a zone and
//! the order the app's chart lays the same side out in, and compares each level apart:
//!
//! - The sides must have the same levels (Tableau's field ids, outermost first); otherwise the
//!   app draws other headers, which the axes check reports, and the order is not evaluable.
//! - A level's members are compared per parent (the texts of the members it is nested in), as
//!   trimmed texts. Where a parent's members repeat a text and both sides list as many, they
//!   are compared as they are; otherwise only the members both sides list are, in each side's
//!   order. A parent with fewer than two common members orders nothing and is not counted.
//! - A level whose order Tableau does not show makes no check: a hidden level (Tableau sends no
//!   text for it), or one where neither side lists two members.
//! - A level is not evaluable when fewer than half the members are common (the texts are
//!   formatted differently, which the axes check reports), or when no parent has two common
//!   members.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::oracle::OrderSide;
use serde::Deserialize;

use super::{Difference, DifferenceKind, NotEvaluableReason, Outcome};

/// The order the app's chart lays one side's discrete headers out in (the probe's
/// `GrammarOrderSide`), its levels named by Tableau's field ids.
#[derive(Debug, Clone, PartialEq)]
pub struct AppSide {
    /// Tableau's id of each level's field, outermost first; `Err` holds the name the chart uses
    /// for a field that has no Tableau id.
    pub levels: Vec<Result<String, String>>,
    /// Every member, depth first.
    pub members: Vec<AppMember>,
    /// False when the chart stopped listing members at its cap.
    pub complete: bool,
}

/// One member the app lists.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AppMember {
    /// Index into [`AppSide::levels`].
    pub level: u32,
    /// Index into [`AppSide::members`] of the member it is nested in; absent at level 0.
    pub parent: Option<u32>,
    /// Its text.
    pub label: String,
}

/// How many of a level's parents with two or more common members differ, beyond which the
/// rest are counted rather than listed.
const LISTED: usize = 10;

/// How many members around the first that differs a difference shows.
const WINDOW: usize = 12;

/// Compares one side's display order, level by level: one outcome per level that shows an order,
/// each with its subject (`rows level 1`), or one for the side when its levels differ. Nothing
/// when neither side has a discrete header.
#[must_use]
pub fn compare_side(side: &str, tableau: &OrderSide, app: &AppSide) -> Vec<(String, Outcome)> {
    if tableau.levels.is_empty() && app.levels.is_empty() {
        return Vec::new();
    }
    let same = tableau.levels.len() == app.levels.len()
        && tableau
            .levels
            .iter()
            .zip(&app.levels)
            .all(|(t, a)| a.as_ref().is_ok_and(|a| *a == t.field));
    if !same {
        let name = |l: &Result<String, String>| match l {
            Ok(id) | Err(id) => id.clone(),
        };
        let want: Vec<&str> = tableau.levels.iter().map(|l| l.field.as_str()).collect();
        let got: Vec<String> = app.levels.iter().map(name).collect();
        return vec![(
            side.to_owned(),
            Outcome::not_evaluable(
                NotEvaluableReason::EvidenceInsufficient,
                format!(
                    "the app's {side} headers are of other fields than Tableau's ([{}] against \
                     [{}]; the axes check compares them), so their order is not compared",
                    got.join(", "),
                    want.join(", ")
                ),
            ),
        )];
    }
    if !app.complete {
        return vec![(
            side.to_owned(),
            Outcome::not_evaluable(
                NotEvaluableReason::EvidenceInsufficient,
                format!(
                    "the app lists only the first {} of its {side} headers",
                    app.members.len()
                ),
            ),
        )];
    }
    let tableau_paths = paths(
        tableau
            .members
            .iter()
            .map(|m| (m.level, m.parent, m.text.as_deref())),
    );
    let app_paths = paths(
        app.members
            .iter()
            .map(|m| (m.level, m.parent, Some(m.label.as_str()))),
    );
    (0..tableau.levels.len())
        .filter_map(|depth| {
            let subject = format!("{side} level {}", depth + 1);
            let outcome = compare_level(&subject, depth, &tableau_paths, &app_paths)?;
            Some((subject, outcome))
        })
        .collect()
}

/// Each member's level and path (its parents' texts, then its own; `None` where a text is
/// missing), in order.
fn paths<'a>(
    members: impl Iterator<Item = (u32, Option<u32>, Option<&'a str>)>,
) -> Vec<(u32, Option<Vec<&'a str>>)> {
    let mut out: Vec<(u32, Option<Vec<&'a str>>)> = Vec::new();
    for (level, parent, text) in members {
        let above = match parent {
            None => Some(Vec::new()),
            Some(p) => out.get(p as usize).and_then(|(_, path)| path.clone()),
        };
        let path = above.zip(text).map(|(mut path, text)| {
            path.push(text.trim());
            path
        });
        out.push((level, path));
    }
    out
}

/// A level's members per parent path, parents in the order first met.
type Groups<'a> = Vec<(Vec<&'a str>, Vec<&'a str>)>;

fn groups<'a>(paths: &[(u32, Option<Vec<&'a str>>)], depth: usize) -> Option<Groups<'a>> {
    let mut out: Groups<'a> = Vec::new();
    let mut at: BTreeMap<Vec<&'a str>, usize> = BTreeMap::new();
    for (level, path) in paths {
        if *level as usize != depth {
            continue;
        }
        let path = path.as_ref()?;
        let (text, parent) = path.split_last()?;
        let index = *at.entry(parent.to_vec()).or_insert_with(|| {
            out.push((parent.to_vec(), Vec::new()));
            out.len() - 1
        });
        out[index].1.push(text);
    }
    Some(out)
}

/// One level's outcome; `None` where Tableau shows no order for it.
fn compare_level(
    subject: &str,
    depth: usize,
    tableau: &[(u32, Option<Vec<&str>>)],
    app: &[(u32, Option<Vec<&str>>)],
) -> Option<Outcome> {
    let want = groups(tableau, depth)?;
    let got = groups(app, depth).unwrap_or_default();
    let count = |g: &Groups<'_>| g.iter().map(|(_, m)| m.len()).sum::<usize>();
    let (want_count, got_count) = (count(&want), count(&got));
    let most = want_count.max(got_count);
    if most < 2 {
        return None;
    }
    let app_of: BTreeMap<&[&str], &[&str]> = got
        .iter()
        .map(|(p, m)| (p.as_slice(), m.as_slice()))
        .collect();
    let (mut compared, mut common) = (0usize, 0usize);
    let mut differing = Vec::new();
    for (parent, t) in &want {
        let Some(a) = app_of.get(parent.as_slice()) else {
            continue;
        };
        let distinct = |m: &[&str]| m.iter().collect::<BTreeSet<_>>().len() == m.len();
        let (t, a): (Vec<&str>, Vec<&str>) = if t.len() == a.len() && !(distinct(t) && distinct(a))
        {
            (t.clone(), a.to_vec())
        } else {
            let (ts, as_): (BTreeSet<&str>, BTreeSet<&str>) =
                (t.iter().copied().collect(), a.iter().copied().collect());
            (
                t.iter().copied().filter(|x| as_.contains(x)).collect(),
                a.iter().copied().filter(|x| ts.contains(x)).collect(),
            )
        };
        common += t.len();
        if t.len() < 2 {
            continue;
        }
        compared += 1;
        if t != a {
            differing.push((parent, t, a));
        }
    }
    if compared == 0 || 2 * common < most {
        let why = if compared == 0 && common >= 2 {
            "no parent holds two members both sides list"
        } else {
            "fewer than half its members have the same text on both sides (the axes check \
             compares the texts)"
        };
        return Some(Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            format!(
                "{subject}: {why}; Tableau lists {want_count}, the app {got_count}, {common} in \
                 common"
            ),
        ));
    }
    let mut differences: Vec<Difference> = differing
        .iter()
        .take(LISTED)
        .map(|(parent, t, a)| {
            let first = t.iter().zip(a).position(|(x, y)| x != y).unwrap_or(0);
            let from = first.saturating_sub(2);
            let window = |m: &[&str]| {
                let end = (from + WINDOW).min(m.len());
                let mut shown = m[from..end].join(" | ");
                if from > 0 {
                    shown = format!("… | {shown}");
                }
                if end < m.len() {
                    shown.push_str(" | …");
                }
                shown
            };
            let under = if parent.is_empty() {
                String::new()
            } else {
                format!(" under {}", parent.join(" / "))
            };
            Difference::new(
                DifferenceKind::MemberOrder,
                format!("{subject}{under}, member {} of {}", first + 1, t.len()),
                window(t),
                window(a),
            )
        })
        .collect();
    if differing.len() > LISTED {
        differences.push(Difference::new(
            DifferenceKind::MemberOrder,
            subject.to_owned(),
            format!("{compared} parents in Tableau's order"),
            format!("{} more parents in another order", differing.len() - LISTED),
        ));
    }
    Some(Outcome::from_differences(differences))
}

#[cfg(test)]
mod tests {
    use rfm_ir::oracle::{HeaderLocation, OrderLevel, OrderMember};

    use super::*;

    const REGION: &str = "[ds].[none:Region:nk]";
    const STATE: &str = "[ds].[none:State:nk]";

    fn tableau(levels: &[&str], members: &[(u32, Option<u32>, Option<&str>)]) -> OrderSide {
        OrderSide {
            levels: levels
                .iter()
                .map(|f| OrderLevel {
                    field: (*f).to_owned(),
                    caption: String::new(),
                    hidden: false,
                    location: HeaderLocation::Left,
                })
                .collect(),
            members: members
                .iter()
                .map(|(level, parent, text)| OrderMember {
                    level: *level,
                    parent: *parent,
                    text: text.map(str::to_owned),
                    drawn: None,
                    offset: 0.0,
                    size: 0.0,
                })
                .collect(),
            extent: 0.0,
        }
    }

    fn app(levels: &[&str], members: &[(u32, Option<u32>, &str)]) -> AppSide {
        AppSide {
            levels: levels.iter().map(|f| Ok((*f).to_owned())).collect(),
            members: members
                .iter()
                .map(|(level, parent, label)| AppMember {
                    level: *level,
                    parent: *parent,
                    label: (*label).to_owned(),
                })
                .collect(),
            complete: true,
        }
    }

    fn reason(outcome: &Outcome) -> Option<&str> {
        match outcome {
            Outcome::NotEvaluable(why) => Some(why.message.as_str()),
            _ => None,
        }
    }

    #[test]
    fn a_nested_level_is_compared_per_parent() {
        let want = tableau(
            &[REGION, STATE],
            &[
                (0, None, Some("East")),
                (1, Some(0), Some("Maine")),
                (1, Some(0), Some("Ohio ")),
                (0, None, Some("West")),
                (1, Some(3), Some("Utah")),
                (1, Some(3), Some("Idaho")),
            ],
        );
        let got = app(
            &[REGION, STATE],
            &[
                (0, None, "East"),
                (1, Some(0), "Maine"),
                (1, Some(0), "Ohio"),
                (0, None, "West"),
                (1, Some(3), "Idaho"),
                (1, Some(3), "Utah"),
            ],
        );
        let out = compare_side("rows", &want, &got);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], ("rows level 1".to_owned(), Outcome::Pass));
        let differences = out[1].1.differences();
        assert_eq!(differences.len(), 1, "{:?}", out[1]);
        assert_eq!(differences[0].kind, DifferenceKind::MemberOrder);
        assert_eq!(differences[0].at, "rows level 2 under West, member 1 of 2");
        assert_eq!(differences[0].expected, "Utah | Idaho");
        assert_eq!(differences[0].actual, "Idaho | Utah");
    }

    #[test]
    fn members_on_one_side_only_are_left_out() {
        let want = tableau(
            &[REGION],
            &[
                (0, None, Some("A")),
                (0, None, Some("B")),
                (0, None, Some("C")),
            ],
        );
        let got = app(&[REGION], &[(0, None, "A"), (0, None, "X"), (0, None, "C")]);
        assert_eq!(compare_side("columns", &want, &got)[0].1, Outcome::Pass);
    }

    #[test]
    fn repeated_texts_are_compared_as_they_are() {
        let want = tableau(
            &[REGION],
            &[
                (0, None, Some("Jan")),
                (0, None, Some("Feb")),
                (0, None, Some("Jan")),
            ],
        );
        let got = app(
            &[REGION],
            &[(0, None, "Jan"), (0, None, "Jan"), (0, None, "Feb")],
        );
        assert!(
            !compare_side("rows", &want, &got)[0]
                .1
                .differences()
                .is_empty()
        );
    }

    #[test]
    fn a_level_that_shows_no_order_makes_no_check() {
        let want = tableau(
            &[REGION, STATE],
            &[
                (0, None, Some("A")),
                (1, Some(0), Some("x")),
                (1, Some(0), Some("y")),
            ],
        );
        let got = app(
            &[REGION, STATE],
            &[(0, None, "A"), (1, Some(0), "x"), (1, Some(0), "y")],
        );
        assert_eq!(
            compare_side("rows", &want, &got),
            [("rows level 2".to_owned(), Outcome::Pass)]
        );

        let hidden = tableau(&[REGION], &[(0, None, None), (0, None, None)]);
        let got = app(&[REGION], &[(0, None, "A"), (0, None, "B")]);
        assert!(compare_side("rows", &hidden, &got).is_empty());
    }

    #[test]
    fn what_cannot_be_compared_says_why() {
        let texts = tableau(
            &[REGION],
            &[
                (0, None, Some("1")),
                (0, None, Some("2")),
                (0, None, Some("3")),
            ],
        );
        let other = app(
            &[REGION],
            &[(0, None, "1.0"), (0, None, "2.0"), (0, None, "3")],
        );
        assert!(
            reason(&compare_side("rows", &texts, &other)[0].1).is_some_and(|m| m.contains("half"))
        );

        let fields = compare_side("rows", &texts, &app(&[STATE], &[(0, None, "1")]));
        assert_eq!(fields.len(), 1);
        assert!(reason(&fields[0].1).is_some_and(|m| m.contains("other fields")));

        let mut capped = app(&[REGION], &[(0, None, "1"), (0, None, "2")]);
        capped.complete = false;
        assert!(
            reason(&compare_side("rows", &texts, &capped)[0].1)
                .is_some_and(|m| m.contains("only the first"))
        );

        assert!(compare_side("rows", &tableau(&[], &[]), &app(&[], &[])).is_empty());
    }
}
