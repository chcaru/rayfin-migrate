use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::data_app::{DataAppInput, FormModule};
use rfm_ir::form_gates::FormNotJudged;
use rfm_ir::reference::{ExactValue, KeyTerm, Scenario};

use super::cell_key;
use crate::gates::forms::browser::FormRead;

type Pair = Result<u32, FormNotJudged>;
type Identity<'a> = Vec<(u8, &'a str)>;

#[derive(Default)]
pub(super) struct Positions {
    pub(super) reference: Vec<Option<Vec<KeyTerm>>>,
    pub(super) pairs: Vec<Pair>,
}

fn identity<'a>(
    fields: &[&str],
    declared: bool,
    mut value: impl FnMut(&str) -> Option<&'a ExactValue>,
) -> Option<Identity<'a>> {
    fields
        .iter()
        .map(|field| {
            let value = value(field)?;
            if declared && *value == ExactValue::Null {
                return None;
            }
            Some(cell_key(value))
        })
        .collect()
}

fn pair_rows(
    key: &[String],
    reference: &[Option<Vec<KeyTerm>>],
    observed: &BTreeMap<u32, BTreeMap<String, ExactValue>>,
) -> Vec<Pair> {
    let declared = !key.is_empty();
    // A view without a declared key needs a unique match on its whole observed record.
    let fields: Vec<_> = if declared {
        key.iter().map(String::as_str).collect()
    } else {
        reference
            .iter()
            .flatten()
            .next()
            .into_iter()
            .flatten()
            .map(|term| term.field.as_str())
            .collect()
    };
    let unavailable = FormNotJudged::RecordIdentityUnavailable;
    if fields.is_empty() || fields.iter().collect::<BTreeSet<_>>().len() != fields.len() {
        return vec![Err(unavailable); reference.len()];
    }
    let source: Vec<_> = reference
        .iter()
        .map(|terms| {
            let terms = terms.as_ref()?;
            let cells: BTreeMap<_, _> = terms
                .iter()
                .map(|term| (term.field.as_str(), &term.value))
                .collect();
            if terms.len() != cells.len() || (!declared && cells.len() != fields.len()) {
                return None;
            }
            identity(&fields, declared, |field| cells.get(field).copied())
        })
        .collect();
    if !declared && source.iter().any(Option::is_none) {
        return vec![Err(unavailable); reference.len()];
    }
    let mut counts = BTreeMap::new();
    for key in source.iter().flatten() {
        *counts.entry(key).or_insert(0) += 1;
    }
    let mut positions = BTreeMap::<_, Vec<_>>::new();
    for (at, row) in observed {
        if let Some(key) = identity(&fields, declared, |field| row.get(field)) {
            positions.entry(key).or_default().push(*at);
        }
    }
    source
        .iter()
        .map(|key| {
            let key = key.as_ref().ok_or(unavailable)?;
            if counts[key] != 1 {
                return Err(FormNotJudged::RecordIdentityAmbiguous);
            }
            match positions.get(key).map(Vec::as_slice).unwrap_or_default() {
                [position] => Ok(*position),
                [] => Err(FormNotJudged::RecordIdentityUnpaired),
                _ => Err(FormNotJudged::RecordIdentityAmbiguous),
            }
        })
        .collect()
}

pub(super) fn declared_key<'a>(input: &'a DataAppInput, form: Option<&FormModule>) -> &'a [String] {
    form.and_then(|form| form.record_source.as_ref())
        .and_then(|source| {
            input
                .entities
                .iter()
                .find(|entity| entity.id == source.read)
        })
        .map_or(&[], |entity| entity.key.as_slice())
}

pub(super) fn positions(
    key: &[String],
    scenario: &Scenario,
    read: Option<&FormRead>,
) -> Result<Positions, &'static str> {
    let Some(evidence) = scenario.state.get("RecordKeys") else {
        return if scenario.items.iter().any(|item| item.record.is_some())
            || scenario
                .state
                .get("CurrentView")
                .is_some_and(|view| view == "2")
            || scenario
                .state
                .get("DefaultView")
                .is_some_and(|view| matches!(view.as_str(), "1" | "2"))
        {
            Err("missingRecordKeys")
        } else {
            Ok(Positions::default())
        };
    };
    let reference = serde_json::from_str::<Vec<Option<Vec<KeyTerm>>>>(evidence)
        .map_err(|_| "malformedRecordKeys")?;
    if scenario
        .items
        .iter()
        .filter_map(|item| item.record)
        .any(|record| usize::try_from(record).map_or(true, |record| record >= reference.len()))
    {
        return Err("malformedRecordKeys");
    }
    let pairs = read.map_or_else(Vec::new, |read| pair_rows(key, &reference, &read.rows));
    Ok(Positions { reference, pairs })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(text: &str) -> ExactValue {
        ExactValue::Number {
            decimal: text.into(),
            scale: 0,
        }
    }

    fn evidence(key: &str, text: &str) -> Vec<KeyTerm> {
        vec![
            KeyTerm {
                field: "id".into(),
                value: number(key),
            },
            KeyTerm {
                field: "text".into(),
                value: ExactValue::Text { value: text.into() },
            },
        ]
    }

    fn row(key: &str, text: &str) -> BTreeMap<String, ExactValue> {
        evidence(key, text)
            .into_iter()
            .map(|term| (term.field, term.value))
            .collect()
    }

    #[test]
    fn pairs_reordered_repeated_items_by_declared_key_not_by_shown_text() {
        let reference = [
            Some(evidence("9007199254740993", "former")),
            Some(evidence("2", "second")),
        ];
        let observed = BTreeMap::from([
            (1, row("2", "second")),
            (2, row("9007199254740993", "changed")),
        ]);
        assert_eq!(
            pair_rows(&["id".into()], &reference, &observed),
            [Ok(2), Ok(1)]
        );
    }

    #[test]
    fn only_pairs_unique_observed_records_of_a_keyless_view() {
        let reference = [
            Some(evidence("1", "same")),
            Some(evidence("2", "same")),
            Some(evidence("3", "same")),
            Some(evidence("4", "same")),
        ];
        let observed = BTreeMap::from([
            (1, row("3", "same")),
            (2, row("1", "same")),
            (3, row("2", "same")),
            (4, row("2", "same")),
        ]);
        assert_eq!(
            pair_rows(&[], &reference, &observed),
            [
                Ok(2),
                Err(FormNotJudged::RecordIdentityAmbiguous),
                Ok(1),
                Err(FormNotJudged::RecordIdentityUnpaired),
            ]
        );
    }
}
