//! Legends: entries, their order and swatch colours; colour ramps.
//!
//! [`compare_legend`] takes a legend Tableau rendered and the app's legend for the same zone.
//!
//! - Categorical: the labels (whitespace-normalised) must be the same and in the same order.
//!   When Tableau's legend scrolls, the reader may hold only the entries it rendered, so the
//!   expected labels must then appear in the app in the same relative order (extra app entries
//!   are accepted). For every label both sides draw with a colour swatch, the colours must be
//!   within [`Tolerances::colour_delta_e`]; a swatch Tableau colours and the app does not is a
//!   difference. This is ground truth for palette colours, including Tableau's built-in
//!   palettes whose colours are not in the workbook. An entry of Tableau's with neither a label
//!   nor a colour (a spare item element earlier evidence read as an entry) is not compared.
//! - Quantitative: the end labels must be equal; the end stops within
//!   [`Tolerances::colour_delta_e`], the interior stops within the looser
//!   [`Tolerances::ramp_interior_delta_e`] (interpolation spaces differ). Stops are sampled at
//!   0, 25, 50, 75 and 100 % along the ramp on both sides. No stops on Tableau's side: the
//!   colours are not evaluable, labels are still compared.
//! - A legend Tableau's reader did not recognise is not evaluable.

use rfm_ir::oracle::{Legend, LegendContent, LegendEntry};

use super::{
    Difference, DifferenceKind, NotEvaluableReason, Outcome, Tolerances, colours_match,
    normalize_space,
};

/// Compares a legend Tableau rendered with the app's.
#[must_use]
pub fn compare_legend(expected: &Legend, actual: &Legend, tolerances: &Tolerances) -> Outcome {
    match (&expected.content, &actual.content) {
        (LegendContent::Unknown { .. }, _) => Outcome::not_evaluable(
            NotEvaluableReason::EvidenceInsufficient,
            "the reader did not recognise Tableau's legend",
        ),
        (
            LegendContent::Categorical {
                entries: want,
                scrollable,
            },
            LegendContent::Categorical { entries: got, .. },
        ) => Outcome::from_differences(categorical(want, *scrollable, got, tolerances)),
        (
            LegendContent::Quantitative {
                min_label: want_min,
                max_label: want_max,
                stops: want_stops,
                ..
            },
            LegendContent::Quantitative {
                min_label: got_min,
                max_label: got_max,
                stops: got_stops,
                ..
            },
        ) => {
            let mut out = Vec::new();
            for (at, want, got) in [
                ("min label", want_min, got_min),
                ("max label", want_max, got_max),
            ] {
                let norm = |label: &Option<String>| label.as_deref().map(normalize_space);
                if want.is_some() && norm(want) != norm(got) {
                    out.push(
                        Difference::new(
                            DifferenceKind::RampLabel,
                            at,
                            want.clone().unwrap_or_default(),
                            got.clone().unwrap_or_else(|| "(none)".to_owned()),
                        )
                        .sides(true, got.is_some()),
                    );
                }
            }
            ramp(want_stops, got_stops, tolerances, &mut out);
            Outcome::from_differences(out)
        }
        (want, got) => Outcome::Fail(vec![Difference::new(
            DifferenceKind::LegendKind,
            "legend",
            kind(want),
            kind(got),
        )]),
    }
}

fn kind(content: &LegendContent) -> &'static str {
    match content {
        LegendContent::Categorical { .. } => "categorical",
        LegendContent::Quantitative { .. } => "quantitative",
        LegendContent::Unknown { .. } => "unknown",
    }
}

/// Whether an entry shows nothing: no label, no colour and no image. Evidence read before
/// `oracle evidence` dropped them holds such entries, spare item elements Tableau keeps in a
/// legend; they are not compared.
fn blank(entry: &LegendEntry) -> bool {
    normalize_space(&entry.label).is_empty() && entry.color.is_none() && !entry.image
}

fn categorical(
    want: &[LegendEntry],
    scrollable: bool,
    got: &[LegendEntry],
    tolerances: &Tolerances,
) -> Vec<Difference> {
    let want: Vec<LegendEntry> = want.iter().filter(|e| !blank(e)).cloned().collect();
    let want = want.as_slice();
    let labels = |entries: &[LegendEntry]| -> Vec<String> {
        entries
            .iter()
            .map(|entry| normalize_space(&entry.label))
            .collect()
    };
    let (want_labels, got_labels) = (labels(want), labels(got));
    let mut out = Vec::new();
    let missing: Vec<&String> = want_labels
        .iter()
        .filter(|label| !got_labels.contains(label))
        .collect();
    let extra: Vec<&String> = got_labels
        .iter()
        .filter(|label| !want_labels.contains(label))
        .collect();
    let join = |labels: &[&String]| {
        labels
            .iter()
            .map(|label| label.as_str())
            .collect::<Vec<_>>()
            .join(" | ")
    };
    if !missing.is_empty() {
        out.push(
            Difference::new(
                DifferenceKind::LegendEntries,
                "entries missing from the app",
                join(&missing),
                "",
            )
            .sides(true, false),
        );
    }
    if !extra.is_empty() && !scrollable {
        out.push(
            Difference::new(
                DifferenceKind::LegendEntries,
                "entries the app adds",
                "",
                join(&extra),
            )
            .sides(false, true),
        );
    }
    // Order of the labels both sides have.
    let common_want: Vec<&String> = want_labels
        .iter()
        .filter(|label| got_labels.contains(label))
        .collect();
    let common_got: Vec<&String> = got_labels
        .iter()
        .filter(|label| want_labels.contains(label))
        .collect();
    if common_want != common_got {
        out.push(Difference::new(
            DifferenceKind::LegendOrder,
            "entry order",
            join(&common_want),
            join(&common_got),
        ));
    }
    for entry in want {
        let label = normalize_space(&entry.label);
        let Some(app) = got.iter().find(|app| normalize_space(&app.label) == label) else {
            continue;
        };
        match (&entry.color, &app.color) {
            (Some(want_colour), Some(got_colour))
                if !colours_match(want_colour, got_colour, tolerances.colour_delta_e) =>
            {
                out.push(Difference::new(
                    DifferenceKind::SwatchColour,
                    format!("entry \"{label}\""),
                    want_colour.clone(),
                    got_colour.clone(),
                ));
            }
            (Some(want_colour), None) => out.push(
                Difference::new(
                    DifferenceKind::SwatchColour,
                    format!("entry \"{label}\""),
                    want_colour.clone(),
                    "(no colour swatch)",
                )
                .sides(true, false),
            ),
            _ => {}
        }
    }
    out
}

fn ramp(want: &[String], got: &[String], tolerances: &Tolerances, out: &mut Vec<Difference>) {
    if want.is_empty() {
        return;
    }
    if want.len() != got.len() {
        out.push(Difference::new(
            DifferenceKind::RampEnd,
            "stops",
            format!("{} stops", want.len()),
            format!("{} stops", got.len()),
        ));
        return;
    }
    let last = want.len() - 1;
    for (index, (want_colour, got_colour)) in want.iter().zip(got).enumerate() {
        let end = index == 0 || index == last;
        let (kind, limit) = if end {
            (DifferenceKind::RampEnd, tolerances.colour_delta_e)
        } else {
            (
                DifferenceKind::RampInterior,
                tolerances.ramp_interior_delta_e,
            )
        };
        if !colours_match(want_colour, got_colour, limit) {
            out.push(Difference::new(
                kind,
                format!("stop {} of {}", index + 1, want.len()),
                want_colour.clone(),
                got_colour.clone(),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::gates::DifferenceDirection;

    fn entry(label: &str, color: Option<&str>) -> LegendEntry {
        LegendEntry {
            label: label.to_owned(),
            color: color.map(str::to_owned),
            image: false,
            selected: false,
        }
    }

    fn legend(content: LegendContent) -> Legend {
        Legend {
            zone: 7,
            kind: "color".to_owned(),
            source_id: None,
            title: Some("Segment".to_owned()),
            content,
        }
    }

    fn categorical(entries: Vec<LegendEntry>, scrollable: bool) -> Legend {
        legend(LegendContent::Categorical {
            entries,
            scrollable,
        })
    }

    fn ramp(min: &str, max: &str, stops: &[&str]) -> Legend {
        legend(LegendContent::Quantitative {
            min_label: Some(min.to_owned()),
            max_label: Some(max.to_owned()),
            center_mark: false,
            description: None,
            stops: stops.iter().map(|stop| (*stop).to_owned()).collect(),
        })
    }

    fn tableau() -> Legend {
        categorical(
            vec![
                entry("Alpha", Some("#4e79a7")),
                entry("Beta", Some("#f28e2b")),
                entry("Gamma", Some("#e15759")),
            ],
            false,
        )
    }

    #[test]
    fn same_entries_and_colours_pass() {
        let app = categorical(
            vec![
                entry("Alpha", Some("#4E79A7")),
                entry(" Beta ", Some("#f28f2b")),
                entry("Gamma", Some("#e15759")),
            ],
            false,
        );
        assert!(compare_legend(&tableau(), &app, &Tolerances::default()).is_pass());
    }

    #[test]
    fn order_missing_extra_and_colour_are_reported() {
        let app = categorical(
            vec![
                entry("Gamma", Some("#e15759")),
                entry("Alpha", Some("#1f77b4")),
                entry("Delta", Some("#000000")),
            ],
            false,
        );
        let outcome = compare_legend(&tableau(), &app, &Tolerances::default());
        let kinds: Vec<_> = outcome.differences().iter().map(|d| d.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DifferenceKind::LegendEntries,
                DifferenceKind::LegendEntries,
                DifferenceKind::LegendOrder,
                DifferenceKind::SwatchColour,
            ]
        );
        assert_eq!(outcome.differences()[0].expected, "Beta");
        assert_eq!(outcome.differences()[1].actual, "Delta");
        assert_eq!(outcome.differences()[2].expected, "Alpha | Gamma");
        let directions: Vec<_> = outcome.differences().iter().map(|d| d.direction).collect();
        assert_eq!(
            directions,
            vec![
                DifferenceDirection::MissingFromApp,
                DifferenceDirection::NotInTableau,
                DifferenceDirection::Differs,
                DifferenceDirection::Differs,
            ]
        );
    }

    #[test]
    fn a_scrolling_legend_accepts_extra_app_entries_and_a_missing_swatch_fails() {
        let mut expected = tableau();
        if let LegendContent::Categorical { scrollable, .. } = &mut expected.content {
            *scrollable = true;
        }
        let app = categorical(
            vec![
                entry("Alpha", Some("#4e79a7")),
                entry("Beta", Some("#f28e2b")),
                entry("Gamma", None),
                entry("Delta", Some("#000000")),
            ],
            false,
        );
        let outcome = compare_legend(&expected, &app, &Tolerances::default());
        assert_eq!(outcome.differences().len(), 1);
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::SwatchColour);
        assert_eq!(outcome.differences()[0].actual, "(no colour swatch)");
    }

    #[test]
    fn entries_with_neither_label_nor_colour_are_not_compared() {
        // Shaped on an earlier capture's colour legend of years: five labelled entries, then
        // three spare items with no label and no colour.
        let mut entries: Vec<LegendEntry> = (0..5)
            .map(|i: u32| entry(&(2001 + i).to_string(), Some("#4e79a7")))
            .collect();
        let app = categorical(entries.clone(), false);
        entries.push(entry("", None));
        entries.push(entry(" ", None));
        entries.push(entry("", None));
        let expected = categorical(entries, false);
        assert!(compare_legend(&expected, &app, &Tolerances::default()).is_pass());
        // An entry with a colour but no label is still compared.
        let mut coloured = expected.clone();
        if let LegendContent::Categorical { entries, .. } = &mut coloured.content {
            entries.push(entry("", Some("#e15759")));
        }
        let outcome = compare_legend(&coloured, &app, &Tolerances::default());
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::LegendEntries);
    }

    #[test]
    fn ramps_compare_labels_ends_and_interior() {
        let tableau = ramp(
            "0",
            "100",
            &["#ffffff", "#c0d0e0", "#8090a0", "#405060", "#000000"],
        );
        let close = ramp(
            "0",
            "100",
            &["#fefefe", "#c4d2e2", "#8494a4", "#405060", "#010101"],
        );
        assert!(compare_legend(&tableau, &close, &Tolerances::default()).is_pass());
        let off = ramp(
            "0",
            "1",
            &["#ffffff", "#ff0000", "#8090a0", "#405060", "#202020"],
        );
        let outcome = compare_legend(&tableau, &off, &Tolerances::default());
        let kinds: Vec<_> = outcome.differences().iter().map(|d| d.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DifferenceKind::RampLabel,
                DifferenceKind::RampInterior,
                DifferenceKind::RampEnd,
            ]
        );
        let unread = ramp("0", "100", &[]);
        assert!(
            compare_legend(&unread, &off, &Tolerances::default())
                .differences()
                .iter()
                .all(|d| d.kind == DifferenceKind::RampLabel)
        );
    }

    #[test]
    fn kinds_must_agree_and_unknown_is_not_evaluable() {
        let outcome = compare_legend(&tableau(), &ramp("0", "1", &[]), &Tolerances::default());
        assert_eq!(outcome.differences()[0].kind, DifferenceKind::LegendKind);
        let unknown = legend(LegendContent::Unknown {
            classes: Vec::new(),
        });
        assert!(matches!(
            compare_legend(&unknown, &tableau(), &Tolerances::default()),
            Outcome::NotEvaluable(_)
        ));
    }
}
