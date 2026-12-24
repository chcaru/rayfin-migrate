use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use rfm_fabric::{
    ItemDefinition,
    arrow::BoundedTable,
    attestation::{Cause, Guid, RevisionMismatch},
    dax::DaxValue,
    powerbi::RefreshEntry,
};
use rfm_powerbi::{
    comparison::{Capture, join::ComparisonProject},
    revision::{DefinitionEvidence, DefinitionParts},
};
use serde::Deserialize;

use super::Service;

#[cfg(test)]
mod tests;

const MARGIN: SignedDuration = SignedDuration::from_secs(10);
pub(super) const CHANGE: &str = r#"EVALUATE ROW("r", MAXX(INFO.PARTITIONS(), [RefreshedTime]), "m", MAXX(INFO.MODEL(), [ModifiedTime]), "s", MAXX(INFO.MODEL(), [StructureModifiedTime]), "v", MAXX(INFO.MODEL(), [VersionMarker]))"#;
pub(super) const NO_ROLES: &str = "no-model-roles-v1";

#[derive(PartialEq, Eq)]
pub(super) struct Refresh(Guid, Timestamp, Timestamp);

pub(super) fn newest(mut history: Vec<RefreshEntry>) -> Option<Refresh> {
    history.sort_unstable_by_key(|r| r.start);
    let r = history.last()?;
    let end = r.end?;
    if r.status != "Completed"
        || history.windows(2).any(|p| p[0].start == p[1].start)
        || history.iter().any(|r| {
            r.end
                .map_or(r.status != "Cancelled", |t| t < r.start || t > end)
        })
    {
        return None;
    }
    let r = history.pop()?;
    Some(Refresh(r.request_id, r.start, end))
}

pub(super) fn epoch(refresh: &Refresh, reply: BoundedTable) -> Option<String> {
    let table = reply.table;
    if !table.complete
        || !table
            .fields
            .iter()
            .map(|f| f.name.as_str())
            .eq(["[r]", "[m]", "[s]", "[v]"])
        || reply.date32_columns.iter().take(3).any(|date| *date)
    {
        return None;
    }
    let [row] = table.rows.as_slice() else {
        return None;
    };
    let [
        DaxValue::DateTime(r),
        DaxValue::DateTime(m),
        DaxValue::DateTime(s),
        marker,
    ] = row.as_slice()
    else {
        return None;
    };
    let (rt, r) = milliseconds(r)?;
    let (_, m) = milliseconds(m)?;
    let (_, s) = milliseconds(s)?;
    if rt < refresh.1.checked_sub(MARGIN).ok()? || rt > refresh.2.checked_add(MARGIN).ok()? {
        return None;
    }
    let marker = match marker {
        DaxValue::Blank => "-",
        DaxValue::String(text) if text != "-" && !text.trim().is_empty() => text,
        _ => return None,
    };
    let value = format!("{}/{r}/{m}/{s}/{marker}", refresh.0.as_str());
    (value.len() <= 512 && !value.chars().any(char::is_control)).then_some(value)
}

fn milliseconds(text: &str) -> Option<(Timestamp, String)> {
    // The strict Arrow decoder has already checked the wall-clock representation.
    let ms = match text.as_bytes().get(19..)? {
        [] => format!("{text}.000"),
        [b'.', a, b, c] if [a, b, c].into_iter().all(u8::is_ascii_digit) => text.to_owned(),
        _ => return None,
    };
    Some((format!("{ms}Z").parse().ok()?, ms))
}

pub(super) fn covers(refresh: &Refresh, capture: &Capture, bytes: &[u8]) -> Option<()> {
    #[derive(Deserialize)]
    struct Record {
        pages: Vec<Page>,
    }
    #[derive(Deserialize)]
    struct Page {
        visuals: Vec<Visual>,
    }
    #[derive(Deserialize)]
    struct Visual {
        provenance: Provenance,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Provenance {
        binding: String,
        observed_at: Option<String>,
    }

    if capture.is_fixture() {
        return None;
    }
    // The mapper has already validated these same immutable bytes; project only the clock.
    let record: Record = serde_json::from_slice(bytes).ok()?;
    let mut earliest = None;
    for visual in record.pages.into_iter().flat_map(|p| p.visuals) {
        let p = visual.provenance;
        if p.binding == "exactOwner" {
            let observed: Timestamp = p.observed_at?.parse().ok()?;
            earliest = Some(earliest.map_or(observed, |prior: Timestamp| prior.min(observed)));
        }
    }
    (refresh.2 < earliest?.checked_sub(MARGIN).ok()?).then_some(())
}

pub(super) fn presentation<'a>(checked: &'a str, observed: &'a str) -> &'a str {
    if Guid::parse(observed).is_ok_and(|id| id.as_str() == checked) {
        observed
    } else {
        checked
    }
}

impl Service<'_> {
    pub(super) fn definitions(
        &self,
        project: &ComparisonProject,
    ) -> Option<[DefinitionEvidence; 2]> {
        let (mut saved, mut model) = (BTreeMap::new(), BTreeMap::new());
        for (path, bytes) in project.definition_parts() {
            if let Some(path) = path.strip_prefix("Invented.Report/") {
                saved.insert(path, bytes);
            } else {
                model.insert(path.strip_prefix("Invented.SemanticModel/")?, bytes);
            }
        }
        fn decode(item: &ItemDefinition) -> Result<DefinitionParts, RevisionMismatch> {
            DefinitionParts::decode(
                item.parts
                    .iter()
                    .map(|p| (p.path.as_str(), p.payload_type.as_str(), p.payload.as_str())),
            )
            .map_err(|_| BAD_DEFINITION)
        }
        self.fabric
            .read_definition_pair(self.pbi, self.target, self.deadline, |r, m, w, name| {
                let connection = |c: &str| self.target.matches_connection(c, w, name);
                let report = decode(&r)?
                    .match_report(&saved, connection)
                    .map_err(|_| BAD_DEFINITION)?;
                let model = decode(&m)?
                    .match_model(&model)
                    .map_err(|_| BAD_DEFINITION)?;
                if !model.declares_no_roles() {
                    return Err(BAD_DEFINITION);
                }
                Ok([report, model])
            })
            .ok()
    }
}

const BAD_DEFINITION: RevisionMismatch = RevisionMismatch {
    read: Some("comparison definition"),
    cause: Cause::Evidence,
};
