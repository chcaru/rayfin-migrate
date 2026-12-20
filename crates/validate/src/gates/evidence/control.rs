//! Filter and parameter controls: what the DOM adds beyond the Embedding API's domains.
//!
//! [`compare_control`] takes a control Tableau rendered and the app's control for the same
//! zone. The filter domain itself (which values exist) comes from the API capture and is
//! compared elsewhere; this checks how the control presents it:
//!
//! - the mode (drop-down, list, slider, type-in) must be the same; a mode Tableau's reader did
//!   not recognise makes the control not evaluable;
//! - for lists, single against multiple selection;
//! - the members as displayed (including `(All)`), in order: equal when both sides hold every
//!   member, otherwise Tableau's members must appear in the app in the same relative order;
//!   and each common member's selection state;
//! - the value a closed drop-down or text box shows (for example `(All)` or
//!   `(Multiple values)`), and the title, both whitespace-normalised, when Tableau shows them;
//! - filter against parameter;
//! - a slider's readouts (the value it is on, or a range's lower and upper bound) as displayed,
//!   whitespace-normalised and in order, when Tableau shows them; when the author hides a
//!   single-value slider's readout, an app that prints one differs;
//! - a single-value slider's value as its handle names it, against the app's handle value or,
//!   failing that, its one readout;
//! - whether a search box is offered, when both sides say.

use rfm_ir::oracle::{Control, ControlKind, ControlMode};

use super::{Difference, DifferenceKind, NotEvaluableReason, Outcome, normalize_space};

/// Compares a control Tableau rendered with the app's.
#[must_use]
pub fn compare_control(expected: &Control, actual: &Control) -> Outcome {
    if expected.mode == ControlMode::Unknown {
        return Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            "the reader did not recognise Tableau's control",
        );
    }
    let mut out = Vec::new();
    if expected.kind != actual.kind {
        let kind = |kind: ControlKind| match kind {
            ControlKind::Filter => "filter",
            ControlKind::Parameter => "parameter",
        };
        out.push(Difference::new(
            DifferenceKind::ControlKind,
            "kind",
            kind(expected.kind),
            kind(actual.kind),
        ));
    }
    // Tableau reports a hidden title as empty; an app reports it as empty or absent.
    if let Some(title) = &expected.title {
        let want = normalize_space(title);
        let got = actual
            .title
            .as_deref()
            .map(normalize_space)
            .unwrap_or_default();
        if got != want {
            let shown = |t: String| if t.is_empty() { "(none)".to_owned() } else { t };
            let sides = (!want.is_empty(), !got.is_empty());
            out.push(
                Difference::new(
                    DifferenceKind::ControlTitle,
                    "title",
                    shown(want),
                    shown(got),
                )
                .sides(sides.0, sides.1),
            );
        }
    }
    if expected.mode != actual.mode {
        out.push(Difference::new(
            DifferenceKind::ControlMode,
            "mode",
            mode(expected.mode),
            mode(actual.mode),
        ));
        return Outcome::from_differences(out);
    }
    if let (Some(want), Some(got)) = (expected.multiple, actual.multiple)
        && want != got
    {
        let selection = |multiple: bool| if multiple { "multiple" } else { "single" };
        out.push(Difference::new(
            DifferenceKind::ControlMultiple,
            "selection",
            selection(want),
            selection(got),
        ));
    }
    if let Some(value) = &expected.shown_value {
        let got = actual.shown_value.as_deref().map(normalize_space);
        if got.as_deref() != Some(normalize_space(value).as_str()) {
            out.push(
                Difference::new(
                    DifferenceKind::ControlValue,
                    "shown value",
                    normalize_space(value),
                    got.clone().unwrap_or_else(|| "(none)".to_owned()),
                )
                .sides(true, got.is_some()),
            );
        }
    }
    if !expected.readouts.is_empty() {
        let readouts = |control: &Control| -> Vec<String> {
            control
                .readouts
                .iter()
                .map(|r| normalize_space(r))
                .collect()
        };
        let (want, got) = (readouts(expected), readouts(actual));
        if want != got {
            out.push(
                Difference::new(
                    DifferenceKind::ControlReadouts,
                    "readouts",
                    want.join(" | "),
                    if got.is_empty() {
                        "(none)".to_owned()
                    } else {
                        got.join(" | ")
                    },
                )
                .sides(true, !got.is_empty()),
            );
        }
    } else if expected.slider_value.is_some() && !actual.readouts.is_empty() {
        // The reader saw the slider's handle and no readout: the author hid it.
        out.push(
            Difference::new(
                DifferenceKind::ControlReadouts,
                "readouts",
                "(none)",
                actual
                    .readouts
                    .iter()
                    .map(|r| normalize_space(r))
                    .collect::<Vec<_>>()
                    .join(" | "),
            )
            .sides(false, true),
        );
    }
    if let Some(value) = &expected.slider_value {
        let want = normalize_space(value);
        // An app that does not name its handle's value is read by its one readout, if any.
        let got = actual
            .slider_value
            .as_deref()
            .or(match actual.readouts.as_slice() {
                [one] => Some(one.as_str()),
                _ => None,
            });
        let got = got.map(normalize_space);
        if got.as_deref() != Some(want.as_str()) {
            out.push(
                Difference::new(
                    DifferenceKind::ControlValue,
                    "slider value",
                    want,
                    got.clone().unwrap_or_else(|| "(none)".to_owned()),
                )
                .sides(true, got.is_some()),
            );
        }
    }
    if let (Some(want), Some(got)) = (expected.search, actual.search)
        && want != got
    {
        let offered = |search: bool| if search { "offered" } else { "not offered" };
        out.push(
            Difference::new(
                DifferenceKind::ControlSearch,
                "search",
                offered(want),
                offered(got),
            )
            .sides(want, got),
        );
    }
    members(expected, actual, &mut out);
    Outcome::from_differences(out)
}

fn mode(mode: ControlMode) -> &'static str {
    match mode {
        ControlMode::Dropdown => "dropdown",
        ControlMode::List => "list",
        ControlMode::Slider => "slider",
        ControlMode::TypeIn => "typeIn",
        ControlMode::Unknown => "unknown",
    }
}

fn members(expected: &Control, actual: &Control, out: &mut Vec<Difference>) {
    if expected.members.is_empty() {
        return;
    }
    let labels = |control: &Control| -> Vec<String> {
        control
            .members
            .iter()
            .map(|member| normalize_space(&member.label))
            .collect()
    };
    let (want, got) = (labels(expected), labels(actual));
    let join = |labels: &[String]| labels.join(" | ");
    let complete = expected.members_complete && actual.members_complete;
    let matches = if complete {
        want == got
    } else {
        let mut rest = got.iter();
        want.iter().all(|label| rest.any(|other| other == label))
    };
    if !matches {
        out.push(Difference::new(
            DifferenceKind::ControlMembers,
            if complete {
                "members"
            } else {
                "members (Tableau's list is partial)"
            },
            join(&want),
            join(&got),
        ));
        return;
    }
    for member in &expected.members {
        let label = normalize_space(&member.label);
        if let Some(other) = actual
            .members
            .iter()
            .find(|other| normalize_space(&other.label) == label)
            && other.selected != member.selected
        {
            let state = |selected: bool| if selected { "selected" } else { "not selected" };
            out.push(Difference::new(
                DifferenceKind::ControlValue,
                format!("member \"{label}\""),
                state(member.selected),
                state(other.selected),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use rfm_ir::oracle::{ControlKind, ControlMember};

    use super::*;

    fn control(mode: ControlMode, members: &[(&str, bool)], complete: bool) -> Control {
        Control {
            zone: 4,
            kind: ControlKind::Filter,
            title: Some("Region".to_owned()),
            mode,
            multiple: Some(true),
            shown_value: None,
            members: members
                .iter()
                .map(|(label, selected)| ControlMember {
                    label: (*label).to_owned(),
                    selected: *selected,
                    all: false,
                })
                .collect(),
            members_complete: complete,
            readouts: Vec::new(),
            slider_value: None,
            domain: Vec::new(),
            all_stop: None,
            stops: None,
            opened: None,
            search: None,
            classes: Vec::new(),
        }
    }

    fn tableau() -> Control {
        control(
            ControlMode::List,
            &[("(All)", true), ("North", true), ("South", true)],
            true,
        )
    }

    #[test]
    fn the_same_list_passes() {
        let mut app = tableau();
        app.title = Some(" Region ".to_owned());
        assert!(compare_control(&tableau(), &app).is_pass());
    }

    #[test]
    fn mode_order_selection_and_title_fail() {
        let dropdown = control(ControlMode::Dropdown, &[], true);
        let outcome = compare_control(&tableau(), &dropdown);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::ControlMode);

        let mut app = control(
            ControlMode::List,
            &[("(All)", true), ("South", true), ("North", true)],
            true,
        );
        app.title = None;
        app.multiple = Some(false);
        let kinds: Vec<_> = compare_control(&tableau(), &app)
            .differences()
            .iter()
            .map(|d| d.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                DifferenceKind::ControlTitle,
                DifferenceKind::ControlMultiple,
                DifferenceKind::ControlMembers,
            ]
        );

        let unselected = control(
            ControlMode::List,
            &[("(All)", false), ("North", true), ("South", true)],
            true,
        );
        let outcome = compare_control(&tableau(), &unselected);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::ControlValue);
        assert_eq!(outcome.differences()[0].at, "member \"(All)\"");
    }

    #[test]
    fn a_hidden_title_matches_an_absent_one_and_fails_a_shown_one() {
        let mut want = tableau();
        want.title = Some(String::new());
        let mut app = tableau();
        app.title = None;
        assert!(compare_control(&want, &app).is_pass());
        app.title = Some(" ".to_owned());
        assert!(compare_control(&want, &app).is_pass());
        app.title = Some("Region".to_owned());
        let outcome = compare_control(&want, &app);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::ControlTitle);
        assert_eq!(outcome.differences()[0].expected, "(none)");
    }

    #[test]
    fn a_partial_list_must_be_a_subsequence() {
        let partial = control(
            ControlMode::List,
            &[("(All)", true), ("North", true)],
            false,
        );
        let app = control(
            ControlMode::List,
            &[
                ("(All)", true),
                ("East", true),
                ("North", true),
                ("South", true),
            ],
            true,
        );
        assert!(compare_control(&partial, &app).is_pass());
        let reversed = control(ControlMode::List, &[("North", true), ("(All)", true)], true);
        assert!(!compare_control(&partial, &reversed).is_pass());
    }

    #[test]
    fn kind_readouts_and_search() {
        let mut want = control(ControlMode::Slider, &[], true);
        want.multiple = None;
        want.readouts = vec!["117.407".to_owned(), "125.040".to_owned()];
        want.search = Some(false);
        let mut got = want.clone();
        got.readouts = vec![" 117.407 ".to_owned(), "125.040".to_owned()];
        got.search = None;
        assert!(compare_control(&want, &got).is_pass());

        got.kind = ControlKind::Parameter;
        got.readouts = vec!["117.41".to_owned(), "125.04".to_owned()];
        got.search = Some(true);
        let kinds: Vec<_> = compare_control(&want, &got)
            .differences()
            .iter()
            .map(|d| d.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                DifferenceKind::ControlKind,
                DifferenceKind::ControlReadouts,
                DifferenceKind::ControlSearch,
            ]
        );
    }

    #[test]
    fn a_slider_with_a_hidden_readout_is_judged_by_its_handle() {
        let mut want = control(ControlMode::Slider, &[], true);
        want.kind = ControlKind::Parameter;
        want.multiple = None;
        want.slider_value = Some("A1".to_owned());
        let mut got = want.clone();
        assert!(compare_control(&want, &got).is_pass());

        got.slider_value = Some("A2".to_owned());
        let outcome = compare_control(&want, &got);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::ControlValue);
        assert_eq!(outcome.differences()[0].at, "slider value");

        // An app that prints the value Tableau hides: the readout differs, the value matches.
        got.slider_value = None;
        got.readouts = vec!["A1".to_owned()];
        let kinds: Vec<_> = compare_control(&want, &got)
            .differences()
            .iter()
            .map(|d| d.kind)
            .collect();
        assert_eq!(kinds, vec![DifferenceKind::ControlReadouts]);

        got.readouts.clear();
        let outcome = compare_control(&want, &got);
        assert_eq!(outcome.differences()[0].actual, "(none)");
    }

    #[test]
    fn shown_value_and_unknown_mode() {
        let mut want = control(ControlMode::Dropdown, &[], true);
        want.shown_value = Some("(Multiple values)".to_owned());
        let mut got = want.clone();
        got.shown_value = Some("(All)".to_owned());
        let outcome = compare_control(&want, &got);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::ControlValue);
        want.mode = ControlMode::Unknown;
        assert!(matches!(
            compare_control(&want, &got),
            Outcome::NotEvaluable(_)
        ));
    }
}
