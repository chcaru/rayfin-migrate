use rfm_ir::{DiagnosticCode, Severity, SourceLocation};
use rfm_powerbi::inventory::Inventory;
use serde_json::{Value, json};

use super::part;

pub(super) struct Finding<'a> {
    pub(super) part: &'a str,
    pub(super) pointer: &'a str,
    pub(super) position: &'a SourceLocation,
    code: &'a DiagnosticCode,
    severity: Severity,
}

impl Finding<'_> {
    pub(super) fn as_json(&self) -> Value {
        json!({"code":self.code,"severity":self.severity,"part":self.part,"pointer":self.pointer})
    }

    pub(super) fn code(&self) -> &str {
        self.code.as_str()
    }

    pub(super) fn is_filter(&self) -> bool {
        let root = "/filterConfig/filters";
        self.pointer == root
            || self
                .pointer
                .strip_prefix(root)
                .is_some_and(|tail| tail.starts_with('/'))
    }

    pub(super) fn is_report_child(&self) -> bool {
        self.is_filter()
            || matches!(
                self.pointer,
                "/themeCollection/baseTheme/name" | "/themeCollection/customTheme/name"
            )
            || self.pointer == "/resourcePackages/items"
            || self.pointer.starts_with("/resourcePackages/items/")
    }
}

pub(super) fn findings(out: &Inventory) -> Vec<Finding<'_>> {
    let mut findings: Vec<_> = out
        .diagnostics
        .iter()
        .map(|d| {
            let location = d.location.as_ref().unwrap();
            Finding {
                part: part(location),
                pointer: &location.path,
                position: location,
                code: &d.code,
                severity: d.severity,
            }
        })
        .collect();
    findings.sort_by_key(|f| (f.part, f.pointer, f.code));
    findings
}
