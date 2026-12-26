use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use rfm_fabric::{
    ItemDefinition,
    arrow::BoundedTable,
    attestation::{Cause, Guid, RevisionMismatch},
    dax::{DaxType, DaxValue},
    powerbi::RefreshEntry,
};
use rfm_powerbi::{
    comparison::join::ComparisonProject,
    revision::{DefinitionEntry, DefinitionEvidence, DefinitionParts, Error},
};

use super::{Hold, Notes, Service};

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
        || !table.fields.iter().map(|f| f.data_type).eq([
            DaxType::DateTime,
            DaxType::DateTime,
            DaxType::DateTime,
            DaxType::String,
        ])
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

pub(super) fn covers(refresh: &Refresh, observed: Timestamp) -> Option<()> {
    (refresh.2 < observed.checked_sub(MARGIN).ok()?).then_some(())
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
        entry: &DefinitionEntry,
        notes: &Notes,
        closing: bool,
    ) -> Option<[DefinitionEvidence; 2]> {
        let (mut saved, mut model) = (BTreeMap::new(), BTreeMap::new());
        let [report_prefix, model_prefix] = entry.prefixes();
        for (path, bytes) in project.definition_parts() {
            if let Some(path) = path.strip_prefix(report_prefix) {
                saved.insert(path, bytes);
            } else {
                model.insert(path.strip_prefix(model_prefix)?, bytes);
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
        let mismatch = |error| {
            match error {
                Error::Changed | Error::Addition if closing => notes.keep(Hold::Changed),
                Error::Changed | Error::Addition => notes.keep(Hold::LocalProject),
                Error::Mode => notes.keep(Hold::Unsupported),
                _ => {}
            }
            BAD_DEFINITION
        };
        notes.read(self.fabric.readiness_definition_pair(
            self.pbi,
            self.session,
            self.target,
            |r, m, w, name| {
                let connection = |c: &str| self.target.matches_connection(c, w, name);
                let report = decode(&r)?
                    .match_report(entry, &saved, connection)
                    .map_err(mismatch)?;
                let model = decode(&m)?.match_model(entry, &model).map_err(mismatch)?;
                if !model.declares_no_roles() {
                    notes.keep(Hold::Unsupported);
                    return Err(BAD_DEFINITION);
                }
                Ok([report, model])
            },
        ))
    }
}

const BAD_DEFINITION: RevisionMismatch = RevisionMismatch {
    read: Some("comparison definition"),
    cause: Cause::Evidence,
};
