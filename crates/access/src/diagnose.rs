use std::borrow::Borrow;

use rfm_ir::{
    Diagnostic, DiagnosticCode, Diagnostics, DocumentPath, NodeId, NodeKind, Severity,
    SeverityCounts, SourceLocation, Span,
};
use serde::{Serialize, Serializer};

use crate::codes;
use crate::working::{BTreeMap, String, Vec};
use rfm_bounded::budget::{Budget, Kept, KeptMap, Spent, TEXT_TAG};

pub(crate) type Position = (Span, u32, u32, String);

/// A diagnostic code retained by the budgeted reader.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DiagnosticKey(DiagnosticCode);

impl DiagnosticKey {
    pub(crate) const fn new(code: DiagnosticCode) -> Self {
        Self(code)
    }

    /// The retained diagnostic code.
    #[must_use]
    pub fn code(&self) -> &DiagnosticCode {
        &self.0
    }
}

impl Borrow<DiagnosticCode> for DiagnosticKey {
    fn borrow(&self) -> &DiagnosticCode {
        &self.0
    }
}

impl Serialize for DiagnosticKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct(TEXT_TAG, self.0.as_str())
    }
}

const MAX_PER_PART_AND_CODE: usize = 100;
const MAX_CAPPED_DIAGNOSTICS: usize = 10_000;

pub(crate) struct Reports<'a> {
    budget: &'a Budget,
    listed: Vec<Diagnostic>,
    part_counts: BTreeMap<DiagnosticCode, PartCount>,
    capped_records: usize,
    by_code: KeptMap<DiagnosticKey, usize>,
    by_severity: SeverityCounts,
    unrepresented: SeverityCounts,
}

#[derive(Default)]
struct PartCount {
    individual: usize,
    refusal_exempted: bool,
    aggregate: Option<(Severity, usize)>,
}

pub(crate) struct Reported {
    pub(crate) listed: Diagnostics,
    pub(crate) by_code: KeptMap<DiagnosticKey, usize>,
    pub(crate) by_severity: SeverityCounts,
}

impl<'a> Reports<'a> {
    pub(crate) fn new(budget: &'a Budget) -> Self {
        Self {
            budget,
            listed: Vec::new(),
            part_counts: BTreeMap::new(),
            capped_records: 0,
            by_code: KeptMap::default(),
            by_severity: SeverityCounts::default(),
            unrepresented: SeverityCounts::default(),
        }
    }

    pub(crate) fn budget(&self) -> &'a Budget {
        self.budget
    }

    pub(crate) fn count_code(&self, code: &DiagnosticCode) -> Result<usize, Spent> {
        self.budget
            .ordered_probe(self.by_code.len(), code.as_str().len())?;
        Ok(self.by_code.get(code).copied().unwrap_or_default())
    }

    #[expect(clippy::disallowed_methods, reason = "charged diagnostic boundary")]
    pub(crate) fn finish_part(&mut self, part: &DocumentPath) -> Result<(), Spent> {
        for (code, count) in std::mem::take(&mut self.part_counts) {
            self.budget.step(1)?;
            if let Some((severity, occurrences)) = count.aggregate {
                self.budget.record::<Diagnostic>()?;
                self.budget.charge_text(part.as_str().len())?;
                let message = self.budget.keep(&format!(
                    "{occurrences} more findings of this code were not listed individually in this part."
                ))?;
                self.listed.push(
                    Diagnostic::new(code, severity, message.as_str())
                        .with_location(SourceLocation::whole_document(part.clone())),
                );
            }
        }
        Ok(())
    }

    #[expect(clippy::disallowed_methods, reason = "charged diagnostic boundary")]
    pub(crate) fn finish(mut self) -> Result<Reported, Spent> {
        if self.unrepresented.total() != 0 {
            self.count(codes::DIAGNOSTIC_LIMIT, Severity::Warning)?;
            self.budget.record::<Diagnostic>()?;
            let message = self.budget.keep(&format!(
                "The package diagnostic limit was reached. Not listed by severity: errors={}, warnings={}, infos={}.",
                self.unrepresented.error, self.unrepresented.warning, self.unrepresented.info,
            ))?;
            self.listed.push(Diagnostic::warning(
                codes::DIAGNOSTIC_LIMIT,
                message.as_str(),
            ));
        }
        self.budget.sorting(self.listed.iter().map(|diagnostic| {
            let location = diagnostic.location.as_ref().map_or(0, |location| {
                location.path.len()
                    + location
                        .document
                        .as_ref()
                        .map_or(0, |path| path.as_str().len())
            });
            diagnostic.code.as_str().len()
                + location
                + diagnostic.node.as_ref().map_or(0, |id| id.as_str().len())
                + diagnostic.message.len()
        }))?;
        Ok(Reported {
            listed: self.listed.into(),
            by_code: self.by_code,
            by_severity: self.by_severity,
        })
    }

    fn count(&mut self, code: DiagnosticCode, severity: Severity) -> Result<(), Spent> {
        self.budget.step(1)?;
        if let Some(count) = self.by_code.get_mut(&code) {
            *count += 1;
        } else {
            self.budget.charge_text(code.as_str().len())?;
            self.budget
                .insert(&mut self.by_code, DiagnosticKey(code), 1)?;
        }
        count_severity(&mut self.by_severity, severity);
        Ok(())
    }

    fn admit(&mut self, code: DiagnosticCode, severity: Severity) -> Result<bool, Spent> {
        self.count(code.clone(), severity)?;
        let refusal = [
            codes::UNREADABLE_PART,
            codes::PART_TOO_LARGE,
            codes::NAME_TOO_LONG,
            codes::UNKNOWN_PART,
            codes::OBJECT_METADATA,
            codes::NAVIGATION_PANE_MISSING,
            codes::NAVIGATION_PANE_UNCHECKED,
        ]
        .contains(&code);
        let count = self.budget.entry(&mut self.part_counts, code)?;
        if refusal && !count.refusal_exempted {
            count.refusal_exempted = true;
            return Ok(true);
        }
        if let Some((_, occurrences)) = &mut count.aggregate {
            *occurrences += 1;
            return Ok(false);
        }
        if self.capped_records >= MAX_CAPPED_DIAGNOSTICS {
            count_severity(&mut self.unrepresented, severity);
            return Ok(false);
        }
        self.capped_records += 1;
        if count.individual == MAX_PER_PART_AND_CODE {
            // Reserve the aggregate before another code can take its place.
            count.aggregate = Some((severity, 1));
            return Ok(false);
        }
        count.individual += 1;
        Ok(true)
    }
}

pub(crate) fn report<M: AsRef<str>>(
    diagnostics: &mut Reports<'_>,
    part: &DocumentPath,
    code: DiagnosticCode,
    severity: Severity,
    details: impl FnOnce() -> (Option<Position>, Option<NodeId>, M),
) -> Result<(), Spent> {
    try_report(diagnostics, part, code, severity, || Ok(details()))
}

pub(crate) fn try_report<M: AsRef<str>>(
    diagnostics: &mut Reports<'_>,
    part: &DocumentPath,
    code: DiagnosticCode,
    severity: Severity,
    details: impl FnOnce() -> Result<(Option<Position>, Option<NodeId>, M), Spent>,
) -> Result<(), Spent> {
    try_report_individually(diagnostics, part, code, severity, details).map(|_| ())
}

#[expect(clippy::disallowed_methods, reason = "charged diagnostic boundary")]
pub(crate) fn try_report_individually<M: AsRef<str>>(
    diagnostics: &mut Reports<'_>,
    part: &DocumentPath,
    code: DiagnosticCode,
    severity: Severity,
    details: impl FnOnce() -> Result<(Option<Position>, Option<NodeId>, M), Spent>,
) -> Result<bool, Spent> {
    if diagnostics.admit(code.clone(), severity)? {
        diagnostics.budget.record::<Diagnostic>()?;
        let (position, node, message) = details()?;
        if let Some(node) = &node {
            diagnostics.budget.charge_text(node.as_str().len())?;
        }
        let message = diagnostics.budget.keep(message.as_ref())?;
        let mut diagnostic = Diagnostic::new(code, severity, message.as_str())
            .with_location(location(diagnostics.budget, part, position)?);
        diagnostic.node = node;
        diagnostics.listed.push(diagnostic);
        Ok(true)
    } else {
        Ok(false)
    }
}

fn count_severity(counts: &mut SeverityCounts, severity: Severity) {
    match severity {
        Severity::Error => counts.error += 1,
        Severity::Warning => counts.warning += 1,
        Severity::Info => counts.info += 1,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "charged diagnostic location boundary"
)]
fn location(
    budget: &Budget,
    part: &DocumentPath,
    position: Option<Position>,
) -> Result<SourceLocation, Spent> {
    budget.charge_text(part.as_str().len())?;
    let Some((span, line, column, path)) = position else {
        return Ok(SourceLocation::whole_document(part.clone()));
    };
    budget.charge_text(path.len())?;
    Ok(SourceLocation {
        document: Some(part.clone()),
        span,
        line,
        column,
        path,
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "shared node ID from a charged name"
)]
pub(crate) fn root_id(budget: &Budget, kind: NodeKind, name: &Kept) -> Result<NodeId, Spent> {
    budget.work(name.len())?;
    Ok(NodeId::root(kind, name.as_str()))
}

#[expect(
    clippy::disallowed_methods,
    reason = "shared node ID from a charged name"
)]
pub(crate) fn child_id(
    budget: &Budget,
    parent: &NodeId,
    kind: NodeKind,
    name: &Kept,
) -> Result<NodeId, Spent> {
    budget.work(parent.as_str().len() + name.len())?;
    Ok(parent.child(kind, name.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_cap_keeps_first_refusals_and_aggregates_but_counts_unlisted_findings() {
        let budget = Budget::new(u64::MAX, u64::MAX);
        let mut reports = Reports::new(&budget);
        #[expect(clippy::disallowed_methods, reason = "synthetic test path")]
        let early = DocumentPath::new("early.xml").unwrap();
        report(
            &mut reports,
            &early,
            codes::UNREADABLE_PART,
            Severity::Error,
            || (None, None, "Unreadable."),
        )
        .unwrap();
        reports.finish_part(&early).unwrap();
        let ordinary_parts = MAX_CAPPED_DIAGNOSTICS / MAX_PER_PART_AND_CODE - 1;
        for index in 0..ordinary_parts {
            #[expect(clippy::disallowed_methods, reason = "synthetic test path")]
            let part = DocumentPath::new(format!("part{index:03}.xml")).unwrap();
            let count = MAX_PER_PART_AND_CODE - usize::from(index == ordinary_parts - 1);
            for _ in 0..count {
                report(
                    &mut reports,
                    &part,
                    codes::UNHANDLED_TEXT,
                    Severity::Warning,
                    || (None, None, "Unhandled text."),
                )
                .unwrap();
            }
            reports.finish_part(&part).unwrap();
        }
        #[expect(clippy::disallowed_methods, reason = "synthetic test path")]
        let part = DocumentPath::new("repeated.xml").unwrap();
        let mut built = 0;
        for _ in 0..MAX_PER_PART_AND_CODE + 3 {
            report(
                &mut reports,
                &part,
                codes::UNHANDLED_TEXT,
                Severity::Warning,
                || {
                    built += 1;
                    (None, None, "Unhandled text.")
                },
            )
            .unwrap();
        }
        assert_eq!(built, MAX_PER_PART_AND_CODE);
        reports.finish_part(&part).unwrap();
        assert_eq!(reports.capped_records, MAX_CAPPED_DIAGNOSTICS);

        let late = [
            ("unreadable.xml", codes::UNREADABLE_PART, Severity::Error),
            ("oversized.xml", codes::PART_TOO_LARGE, Severity::Warning),
            ("overlong.xml", codes::NAME_TOO_LONG, Severity::Warning),
            ("unknown.bin", codes::UNKNOWN_PART, Severity::Warning),
            ("metadata.xml", codes::OBJECT_METADATA, Severity::Warning),
        ];
        let mut built = 0;
        for (name, code, severity) in &late {
            #[expect(clippy::disallowed_methods, reason = "synthetic test path")]
            let part = DocumentPath::new(*name).unwrap();
            for _ in 0..2 {
                report(&mut reports, &part, code.clone(), *severity, || {
                    built += 1;
                    (None, None, "The part was not read.")
                })
                .unwrap();
            }
            reports.finish_part(&part).unwrap();
        }
        assert_eq!(built, late.len());

        #[expect(clippy::disallowed_methods, reason = "synthetic test path")]
        let part = DocumentPath::new("other.xml").unwrap();
        for (code, severity) in [
            (codes::UNHANDLED_ELEMENT, Severity::Error),
            (codes::UNHANDLED_ATTRIBUTE, Severity::Warning),
            (codes::RELATIONSHIP_NOT_ENFORCED, Severity::Info),
        ] {
            report(&mut reports, &part, code, severity, || {
                built += 1;
                (None, None, "omitted")
            })
            .unwrap();
        }
        assert_eq!(built, late.len());
        reports.finish_part(&part).unwrap();
        let report = reports.finish().unwrap();
        assert_eq!(report.listed.len(), MAX_CAPPED_DIAGNOSTICS + late.len() + 2);
        assert_eq!(report.listed.count(Severity::Error), 2);
        for (name, code, severity) in late {
            let mut findings = report.listed.iter().filter(|diagnostic| {
                diagnostic.code == code
                    && diagnostic
                        .location
                        .as_ref()
                        .and_then(|location| location.document.as_ref())
                        .map(DocumentPath::as_str)
                        == Some(name)
            });
            assert_eq!(findings.next().unwrap().severity, severity);
            assert!(findings.next().is_none());
            assert_eq!(
                report.by_code[&code],
                2 + usize::from(code == codes::UNREADABLE_PART)
            );
        }
        let cap = report
            .listed
            .iter()
            .find(|diagnostic| diagnostic.code == codes::DIAGNOSTIC_LIMIT)
            .unwrap();
        assert!(cap.location.is_none());
        assert!(cap.message.contains("errors=2, warnings=5, infos=1"));
        assert!(report.listed.iter().any(|diagnostic| {
            diagnostic.code == codes::UNHANDLED_TEXT
                && diagnostic.message.starts_with("3 more findings")
        }));
        assert_eq!(
            report.by_code[&codes::UNHANDLED_TEXT],
            MAX_CAPPED_DIAGNOSTICS + 2
        );
        assert_eq!(report.by_severity.error, 4);
        assert_eq!(report.by_severity.warning, MAX_CAPPED_DIAGNOSTICS + 12);
        assert_eq!(report.by_severity.info, 1);
    }
}
