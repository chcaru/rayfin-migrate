use std::collections::{BTreeMap, BTreeSet};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json, value::RawValue};

use super::{Budget, Error, Limits, Revision, canonical_json, hex, valid_path};

const THEME: &str = "StaticResources/SharedResources/BaseThemes/CY24SU02.json";
const THEME_DIGEST: &str = "aa64cf86176ec96ef8cef9708310329a8f82cbb5ca7b85fd4fbf48c402a00ea9";

const REPORT: &[&str] = &[
    "definition.pbir",
    "definition/pages/e2000000000000000000/page.json",
    "definition/pages/e2000000000000000000/visuals/e2000000000000000001/visual.json",
    "definition/pages/e2000000000000000000/visuals/e2000000000000000002/visual.json",
    "definition/pages/e2000000000000000000/visuals/e2000000000000000003/visual.json",
    "definition/pages/e2000000000000000000/visuals/e2000000000000000004/visual.json",
    "definition/pages/pages.json",
    "definition/report.json",
    "definition/version.json",
];
#[rustfmt::skip]
const MODEL: &[&str] = &["definition.pbism", "definition/database.tmdl", "definition/model.tmdl", "definition/tables/Invented.tmdl"];

/// A fixed recipe for reading back the definitions of an admitted project.
pub struct DefinitionEntry {
    prefixes: [&'static str; 2],
    opened: Option<[&'static [&'static str]; 2]>,
    // Empty means no legacy theme exception.
    theme_pin: &'static str,
    // Empty means no required report additions.
    report_pins: &'static str,
}

impl DefinitionEntry {
    /// The recipe for the invented comparison project.
    pub const INVENTED: Self = Self {
        prefixes: ["Invented.Report/", "Invented.SemanticModel/"],
        opened: Some([REPORT, MODEL]),
        theme_pin: THEME_DIGEST,
        report_pins: "",
    };

    /// The recipe for the pinned Revenue Opportunities sample.
    pub const REVENUE_OPPORTUNITIES: Self = Self {
        prefixes: [
            "Revenue Opportunities.Report/",
            "Revenue Opportunities.SemanticModel/",
        ],
        opened: None, // Admission pins the complete opened set.
        theme_pin: "",
        report_pins: include_str!("definitions/first-sample.tsv"),
    };

    /// The exact report and model folder prefixes, in that order.
    #[must_use]
    pub fn prefixes(&self) -> [&'static str; 2] {
        self.prefixes
    }
}

/// Strictly decoded parts, before any normalization or exclusion.
pub struct DefinitionParts(BTreeMap<String, Vec<u8>>);

/// A checked definition and exact readback, not a comparison verdict.
pub struct DefinitionEvidence {
    kind: &'static str,
    /// Shared recipe digest, after the allowed rewrite and additions are accounted for.
    pub digest: String,
    /// Exact returned parts; retained in memory for drift checking only.
    pub raw: BTreeMap<String, Vec<u8>>,
    /// Privately loggable fixed labels of the allowed differences.
    pub exceptions: Vec<&'static str>,
}

impl DefinitionEvidence {
    /// Whether this matched semantic model declares no roles.
    #[must_use]
    pub fn declares_no_roles(&self) -> bool {
        self.kind == "SemanticModel" && crate::model::attested::no_roles(&self.raw)
    }

    /// The checked kind, retained alongside the raw parts.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        self.kind
    }
}

impl DefinitionParts {
    /// Decode the bounded wire parts using canonical standard base64 and the revision path rules.
    ///
    /// # Errors
    /// A part or the set violates the limits, encoding or path rules.
    pub fn decode<'a>(
        parts: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Result<Self, Error> {
        let limits = Limits::default();
        let mut pending = Vec::new();
        let mut folded = BTreeSet::new();
        let mut total = 0;
        for (path, encoding, payload) in parts {
            if path.len() as u64 > limits.max_path_bytes
                || path.split('/').count() as u64 > limits.max_path_depth
                || !valid_path(path)
                || !folded.insert(path.to_lowercase().to_uppercase())
            {
                return Err(Error::Path);
            }
            let len = (payload.len() / 4 * 3).saturating_sub(
                payload
                    .bytes()
                    .rev()
                    .take(2)
                    .take_while(|b| *b == b'=')
                    .count(),
            ) as u64;
            total += path.len() as u64 + len;
            if encoding != "InlineBase64"
                || !payload.len().is_multiple_of(4)
                || pending.len() as u64 >= limits.max_parts
                || len > limits.max_part_bytes
                || total > limits.max_total_bytes
            {
                return Err(Error::Content);
            }
            pending.push((path, payload));
        }
        let raw: BTreeMap<_, _> = pending
            .into_iter()
            .map(|(path, payload)| {
                STANDARD
                    .decode(payload)
                    .map(|bytes| (path.to_owned(), bytes))
                    .map_err(|_| Error::Content)
            })
            .collect::<Result<_, _>>()?;
        Revision::from_parts(
            raw.iter()
                .map(|(path, bytes)| (path.as_str(), bytes.as_slice())),
        )?;
        Ok(Self(raw))
    }

    /// Match the report and its returned additions under the selected recipe. The caller must
    /// independently prove the opened set is complete and check the connection against the scoped items.
    ///
    /// # Errors
    /// The binding, additions or exact normalized parts do not match.
    pub fn match_report(
        self,
        entry: &DefinitionEntry,
        opened: &BTreeMap<&str, &[u8]>,
        connection: impl FnOnce(&str) -> bool,
    ) -> Result<DefinitionEvidence, Error> {
        if let Some([report, _]) = entry.opened {
            Self::complete(opened, report)?;
        }
        let limits = Limits::default();
        let returned = self.0.get("definition.pbir").ok_or(Error::Binding)?;
        let canonical = canonical_json(returned, &Budget::new(limits), limits)?;
        let mut fields: BTreeMap<String, &RawValue> =
            serde_json::from_str(&canonical).map_err(|_| Error::Content)?;
        let raw = fields.get("datasetReference").ok_or(Error::Binding)?.get();
        let returned: Value = serde_json::from_str(raw).map_err(|_| Error::Content)?;
        let saved = canonical_json(
            opened.get("definition.pbir").ok_or(Error::Binding)?,
            &Budget::new(limits),
            limits,
        )?;
        let saved: BTreeMap<String, &RawValue> =
            serde_json::from_str(&saved).map_err(|_| Error::Content)?;
        let bind = returned
            .pointer("/byConnection/connectionString")
            .and_then(Value::as_str)
            .ok_or(Error::Binding)?;
        let model = entry.prefixes[1].trim_end_matches('/');
        let expected = json!({"byPath":{"path":format!("../{model}")}}).to_string();
        // Compare canonical text: Value decoding can unwrap a private RawValue marker.
        let closed = json!({"byConnection":{"connectionString":bind}}).to_string();
        if saved.get("datasetReference").map(|v| v.get()) != Some(expected.as_str())
            || raw != closed
            || !connection(bind)
        {
            return Err(Error::Binding);
        }
        fields.insert(
            "datasetReference".into(),
            serde_json::from_str(&expected).map_err(|_| Error::Content)?,
        );
        let rewritten = serde_json::to_vec(&fields).map_err(|_| Error::Content)?;
        self.match_parts(
            opened,
            "Report",
            Some(&rewritten),
            entry.theme_pin,
            entry.report_pins,
        )
    }

    /// Match the model under the selected recipe and check its partition storage.
    /// The caller must independently prove the opened part set is complete.
    ///
    /// # Errors
    /// The additions, normalized parts or partition storage cannot be established.
    pub fn match_model(
        self,
        entry: &DefinitionEntry,
        opened: &BTreeMap<&str, &[u8]>,
    ) -> Result<DefinitionEvidence, Error> {
        if let Some([_, model]) = entry.opened {
            Self::complete(opened, model)?;
        }
        // The returned model has no extra pins; an added diagramLayout.json is refused.
        let matched = self.match_parts(opened, "SemanticModel", None, "", "")?;
        crate::model::attested::import_only(&matched.raw).ok_or(Error::Mode)?;
        Ok(matched)
    }

    fn complete(opened: &BTreeMap<&str, &[u8]>, required: &[&str]) -> Result<(), Error> {
        opened
            .keys()
            .copied()
            .eq(required.iter().copied())
            .then_some(())
            .ok_or(Error::Coverage)
    }

    fn match_parts(
        self,
        opened: &BTreeMap<&str, &[u8]>,
        kind: &'static str,
        rewrite: Option<&[u8]>,
        theme_pin: &str,
        pins: &str,
    ) -> Result<DefinitionEvidence, Error> {
        let pins: BTreeMap<_, _> = pins
            .lines()
            .map(|row| row.split_once('\t').unwrap_or((row, "")))
            .collect();
        if !pins
            .iter()
            .all(|(&path, &pin)| self.0.get(path).is_some_and(|bytes| hex(bytes) == pin))
        {
            return Err(Error::Changed);
        }
        let mut exceptions = Vec::new();
        let mut parts = Vec::new();
        for (path, bytes) in &self.0 {
            if !opened.contains_key(path.as_str()) {
                let accepted = match path.as_str() {
                    ".platform"
                        if object(Some(bytes))?
                            .pointer("/metadata/type")
                            .and_then(Value::as_str)
                            == Some(kind) =>
                    {
                        "platform metadata"
                    }
                    THEME if rewrite.is_some() && theme_is_pinned(opened, bytes, theme_pin)? => {
                        "pinned base theme"
                    }
                    path if pins.contains_key(path) => "pinned returned part",
                    _ => return Err(Error::Addition),
                };
                exceptions.push(accepted);
                continue;
            }
            let content = if path == "definition.pbir" {
                rewrite.unwrap_or(bytes)
            } else {
                bytes
            };
            parts.push((path.as_str(), content));
        }
        let expected = Revision::from_parts(opened.iter().map(|(&path, &bytes)| (path, bytes)))?;
        if Revision::from_parts(parts)? != expected {
            return Err(Error::Changed);
        }
        if rewrite.is_some() {
            exceptions.push("report binding");
        }
        Ok(DefinitionEvidence {
            kind,
            digest: expected.digest()?,
            raw: self.0,
            exceptions,
        })
    }
}

fn object(bytes: Option<&[u8]>) -> Result<Value, Error> {
    let limits = Limits::default();
    let text = canonical_json(bytes.ok_or(Error::Content)?, &Budget::new(limits), limits)?;
    serde_json::from_str(&text).map_err(|_| Error::Content)
}

fn theme_is_pinned(opened: &BTreeMap<&str, &[u8]>, bytes: &[u8], pin: &str) -> Result<bool, Error> {
    Ok(hex(bytes) == pin
        && object(opened.get("definition/report.json").copied())?
            .pointer("/themeCollection/baseTheme/name")
            .and_then(Value::as_str)
            == Some("CY24SU02"))
}

#[cfg(test)]
mod tests;
