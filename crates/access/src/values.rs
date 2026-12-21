use std::fmt;

use rfm_ir::{DiagnosticCode, DocumentPath, NodeId, Severity};

use crate::codes;
use crate::diagnose::{Position, Reports, report, try_report};
use crate::inventory::ExternalSource;
use crate::statement::external_source;
use crate::text::{BlockId, Tree};
use rfm_bounded::budget::{Budget, Kept, KeptList, Spent};

#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum UndecidedCause {
    EngineSql,
    SqlCase,
    ConnectCase,
    RecordSourceCase,
    RowSourceCase,
    RowSourceTypeCase,
    RowSourceTypeIntCase,
    MissingDesignRoot,
    QuotedRowSourceTypeInt,
    InvalidRowSourceTypeInt,
    UnresolvedRowSourceType,
    AmbiguousSql,
    AmbiguousRecordSource,
    AmbiguousRowSource,
    UncheckedStatement,
}

impl UndecidedCause {
    const fn warning(self) -> Option<&'static str> {
        Some(match self {
            Self::EngineSql => return None,
            Self::SqlCase => "The SQL property has noncanonical letter case.",
            Self::ConnectCase => "The Connect property has noncanonical letter case.",
            Self::RecordSourceCase => "The RecordSource property has noncanonical letter case.",
            Self::RowSourceCase => "The RowSource property has noncanonical letter case.",
            Self::RowSourceTypeCase => "The RowSourceType property has noncanonical letter case.",
            Self::RowSourceTypeIntCase => {
                "The RowSourceTypeInt property has noncanonical letter case."
            }
            Self::MissingDesignRoot => "No recognised design root was found.",
            Self::QuotedRowSourceTypeInt => "The RowSourceTypeInt property was written in quotes.",
            Self::InvalidRowSourceTypeInt => "The RowSourceTypeInt values are invalid or disagree.",
            Self::UnresolvedRowSourceType => {
                "The row source type text or list does not establish how to read the row source."
            }
            Self::AmbiguousSql => {
                "Whether this statement reads an external source was not decided (SQL)."
            }
            Self::AmbiguousRecordSource => {
                "Whether this statement reads an external source was not decided (record source)."
            }
            Self::AmbiguousRowSource => {
                "Whether this statement reads an external source was not decided (row source)."
            }
            Self::UncheckedStatement => {
                "A statement in a block the reader does not read was not checked."
            }
        })
    }
}

pub(crate) struct Values<'a, 'b> {
    part: &'a DocumentPath,
    object: &'a NodeId,
    diagnostics: &'a mut Reports<'b>,
    text: Option<&'a str>,
    undecided_causes: u32,
    external_source: ExternalSource,
}

impl<'a, 'b> Values<'a, 'b> {
    pub(crate) fn new(
        part: &'a DocumentPath,
        object: &'a NodeId,
        diagnostics: &'a mut Reports<'b>,
    ) -> Self {
        Self {
            part,
            object,
            diagnostics,
            text: None,
            undecided_causes: 0,
            external_source: ExternalSource::Local,
        }
    }

    pub(crate) fn budget(&self) -> &'b Budget {
        self.diagnostics.budget()
    }

    pub(crate) fn part(&self) -> &'a str {
        self.part.as_str()
    }

    pub(crate) fn with_text(mut self, text: &'a str) -> Self {
        self.text = Some(text);
        self
    }

    pub(crate) fn text(&self) -> Option<&'a str> {
        self.text
    }

    pub(crate) fn report<M: AsRef<str>>(
        &mut self,
        code: DiagnosticCode,
        severity: Severity,
        details: impl FnOnce() -> (Option<Position>, Option<NodeId>, M),
    ) -> Result<(), Spent> {
        report(self.diagnostics, self.part, code, severity, details)
    }

    pub(crate) fn try_report<M: AsRef<str>>(
        &mut self,
        code: DiagnosticCode,
        severity: Severity,
        details: impl FnOnce() -> Result<(Option<Position>, Option<NodeId>, M), Spent>,
    ) -> Result<(), Spent> {
        try_report(self.diagnostics, self.part, code, severity, details)
    }

    pub(crate) fn optional(
        &mut self,
        value: Option<impl AsRef<str>>,
        label: &'static str,
    ) -> Result<Option<Kept>, Spent> {
        value
            .map(|value| self.keep(value.as_ref(), label))
            .transpose()
    }

    pub(crate) fn check_statement(
        &mut self,
        value: &str,
        ambiguous: UndecidedCause,
    ) -> Result<(), Spent> {
        match external_source(self.budget(), value)? {
            ExternalSource::Undecided => self.observe_undecided(ambiguous),
            ExternalSource::External => {
                self.observe_external();
                Ok(())
            }
            ExternalSource::Local => Ok(()),
        }
    }

    fn observe(&mut self, source: ExternalSource) {
        self.external_source = self.external_source.combine(source);
    }

    pub(crate) fn observe_external(&mut self) {
        self.observe(ExternalSource::External);
    }

    pub(crate) fn external_source(&self) -> ExternalSource {
        self.external_source
    }

    pub(crate) fn observe_undecided(&mut self, cause: UndecidedCause) -> Result<(), Spent> {
        let bit = 1 << cause as u8;
        if self.undecided_causes & bit != 0 {
            return Ok(());
        }
        self.undecided_causes |= bit;
        self.observe(ExternalSource::Undecided);
        let (code, severity, message) = match cause.warning() {
            Some(message) => (codes::EXTERNAL_SOURCE_UNDECIDED, Severity::Warning, message),
            None => (
                codes::QUERY_NEEDS_ENGINE,
                Severity::Info,
                "The query's SQL is not in the package. Its SQL must come from the engine.",
            ),
        };
        let object = self.object;
        self.report(code, severity, || (None, Some(object.clone()), message))
    }

    pub(crate) fn property(
        &mut self,
        value: &str,
        ordinal: usize,
        position: impl FnOnce() -> Result<Position, Spent>,
    ) -> Result<Kept, Spent> {
        self.advise(value, format_args!("property {ordinal}"), || {
            position().map(Some)
        })?;
        self.budget().keep(value)
    }

    pub(crate) fn actions(&mut self, tree: &Tree, id: BlockId) -> Result<KeptList<Kept>, Spent> {
        let budget = self.budget();
        let mut kept = KeptList::default();
        tree.actions(budget, id, |value| {
            budget.push(&mut kept, self.keep(value, "action")?)
        })?;
        Ok(kept)
    }

    pub(crate) fn keep(&mut self, value: &str, label: &'static str) -> Result<Kept, Spent> {
        self.advise(value, label, || Ok(None))?;
        self.budget().keep(value)
    }

    fn advise(
        &mut self,
        value: &str,
        label: impl fmt::Display,
        position: impl FnOnce() -> Result<Option<Position>, Spent>,
    ) -> Result<(), Spent> {
        if may_hold_connection(self.budget(), value)? {
            let object = self.object;
            self.try_report(codes::CONNECTION_ADVISORY, Severity::Warning, || {
                Ok((
                    position()?,
                    Some(object.clone()),
                    format!("This value may hold a connection or a credential ({label})."),
                ))
            })?;
        }
        Ok(())
    }
}

fn may_hold_connection(budget: &Budget, value: &str) -> Result<bool, Spent> {
    budget.work(value.len())?;
    let value = value.trim_start();
    if value
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("ODBC;"))
    {
        return Ok(true);
    }
    let mut start = 0;
    let mut item_seen = false;
    let mut connection_key_seen = false;
    for (end, separator) in value
        .match_indices([';', '\'', '"'])
        .chain(std::iter::once((value.len(), "")))
    {
        budget.step(1)?;
        budget.work(end - start)?;
        if let Some((key, _)) = value[start..end]
            .split_once('=')
            .filter(|(key, _)| !key.trim().is_empty())
        {
            let key = key.trim();
            if is_password_key(key) {
                return Ok(true);
            }
            let connection_key = [
                "dsn",
                "driver",
                "server",
                "data source",
                "provider",
                "dbq",
                "initial catalog",
                "uid",
                "user id",
                "userid",
                "user name",
                "username",
            ]
            .iter()
            .any(|candidate| key.eq_ignore_ascii_case(candidate));
            if item_seen && (connection_key_seen || connection_key) {
                return Ok(true);
            }
            item_seen = true;
            connection_key_seen |= connection_key;
        } else {
            item_seen = false;
            connection_key_seen = false;
        }
        if separator != ";" {
            item_seen = false;
            connection_key_seen = false;
        }
        start = end + separator.len();
    }
    has_url_credentials(budget, value)
}

fn is_password_key(key: &str) -> bool {
    [
        "pwd",
        "password",
        "database password",
        "jet oledb:database password",
    ]
    .iter()
    .any(|candidate| key.eq_ignore_ascii_case(candidate))
}

fn has_url_credentials(budget: &Budget, value: &str) -> Result<bool, Spent> {
    let scheme_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
    for word in value.split(|c: char| c.is_whitespace() || matches!(c, '\'' | '"')) {
        budget.step(1)?;
        budget.work(word.len())?;
        let mut segments = word.split("://");
        let mut before = segments.next().unwrap_or_default();
        for after in segments {
            budget.step(1)?;
            budget.work(before.len() + after.len())?;
            let scheme = before
                .rsplit(|c| !scheme_char(c))
                .next()
                .unwrap_or_default();
            if scheme
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
                && after
                    .split(['/', '?', '#'])
                    .next()
                    .and_then(|authority| authority.split_once('@'))
                    .is_some_and(|(userinfo, host)| {
                        !host.is_empty()
                            && userinfo.split_once(':').is_some_and(|(user, password)| {
                                !user.is_empty() && !password.is_empty()
                            })
                    })
            {
                return Ok(true);
            }
            before = after;
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advisory_sees_connection_items_and_urls_without_treating_prose_as_a_source() {
        for value in [
            "Jet OLEDB:Database Password =invented",
            "PWD=invented",
            r#"=Connect("PWD=invented;UID=nobody")"#,
            r#"=Connect("UID=nobody;PWD=invented")"#,
            "Driver={Invented Driver};Trusted_Connection=Yes",
            "folded;Extra=1; Data Source=example.invalid",
            " ODBC;invented",
            "[ODBC;DSN=Invented;PWD={a]b}]",
            "report https://nobody:invented@example.invalid/path",
            "UID=nobody;DSN=Invented",
        ] {
            let budget = Budget::new(u64::MAX, u64::MAX);
            assert!(may_hold_connection(&budget, value).unwrap(), "{value}");
        }
        for value in [
            r#"SELECT * FROM T WHERE [Status]="Checked in";"#,
            r#"Like "*in";"#,
            r#""Sign-in""#,
            r#"="Checked in""#,
            r#"SELECT [City] & " in " & [Country] AS Place FROM Customers;"#,
            "Enter the date in 'dd/mm/yyyy' format",
            "[Enter region; use ALL=every region]",
            "In 'transit';Delivered",
            "https://nobody@example.invalid",
            "SELECT * FROM Users WHERE Password = 'x'",
            r#"DLookup("Password","Users","UserName='" & [x] & "'")"#,
            "UID=5",
        ] {
            let budget = Budget::new(u64::MAX, u64::MAX);
            assert!(!may_hold_connection(&budget, value).unwrap(), "{value}");
        }
    }
}
