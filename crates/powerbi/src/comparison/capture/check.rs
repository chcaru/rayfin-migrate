use std::{collections::BTreeSet, path::Path};

use rfm_ir::gates::{Cell, ReportVisualReason as Reason, temporal::parse_date_time};

use super::{
    Basis, Capture, CaptureIssue, CaptureRecord, Channel, ColumnRole, Error, Filter, NativeType,
    Owner, Page, Provenance, RowRole, State, Status, Visual, VisualRecord, Window, WindowBasis,
    WindowMode, canonical, decode, digest, hash, native_cell, read, wall_clock,
};

impl Capture {
    /// Read a bounded UTF-8 capture file.
    ///
    /// # Errors
    /// If the file is unreadable, malformed, incomplete or incoherent.
    pub fn read(path: &Path) -> Result<Self, Error> {
        Self::parse(&read(path)?)
    }

    /// Strictly validate the v1 envelope and each page's canonical state key.
    ///
    /// # Errors
    /// If the evidence is malformed, exceeds the limits, or is not complete.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let CaptureRecord {
            report,
            model,
            id_form,
            captured_at,
            adapter,
            pages,
            ..
        } = decode(bytes)?;
        if adapter.version != "1"
            || adapter.decoder != "v1"
            || !digest(&report.revision)
            || !digest(&model.revision)
            || !id(&report.id)
            || !id(&model.id)
            || !id(&model.data_epoch)
            || utc(&captured_at).is_none()
        {
            return Err(CaptureIssue::Envelope.into());
        }
        if pages.is_empty() || !unique(pages.iter().map(|p| p.page_id.as_str())) {
            return Err(CaptureIssue::Inventory.into());
        }
        let mut checked = Vec::with_capacity(pages.len());
        for (page_index, page) in pages.into_iter().enumerate() {
            if !id(&page.page_id)
                || page.sdk_visual_count != page.visuals.len()
                || !unique(page.visuals.iter().map(|v| v.sdk_visual_id.as_str()))
            {
                return Err(Error::from(CaptureIssue::Inventory).at(page_index, None));
            }
            if page
                .state
                .key()
                .map_err(|error| error.at(page_index, None))?
                != page.state_key
            {
                return Err(Error::from(CaptureIssue::StateKey).at(page_index, None));
            }
            let unsupported_state_part = page.state.unsupported_part(&page, &report.id);
            let mut visuals = Vec::with_capacity(page.visuals.len());
            for (index, record) in page.visuals.into_iter().enumerate() {
                record
                    .check(&captured_at)
                    .map_err(|error| error.at(page_index, Some(index)))?;
                visuals.push(Visual {
                    record,
                    state_certified: unsupported_state_part.is_none(),
                });
            }
            checked.push(Page {
                page_id: page.page_id,
                state_key: page.state_key,
                state: page.state,
                visuals,
                unsupported_state_part,
            });
        }
        Ok(Self {
            report,
            model,
            id_form,
            captured_at,
            pages: checked,
        })
    }

    /// Validated inventory of captured pages.
    #[must_use]
    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    /// Opaque report identity, or a wholly invented alias.
    #[must_use]
    pub fn report_id(&self) -> &str {
        &self.report.id
    }

    /// Report definition digest claimed in the capture.
    #[must_use]
    pub fn report_revision(&self) -> &str {
        &self.report.revision
    }

    /// Opaque model identity, or a wholly invented alias.
    #[must_use]
    pub fn model_id(&self) -> &str {
        &self.model.id
    }

    /// Model definition digest claimed in the capture.
    #[must_use]
    pub fn model_revision(&self) -> &str {
        &self.model.revision
    }

    /// Model refresh epoch claimed in the capture.
    #[must_use]
    pub fn data_epoch(&self) -> &str {
        &self.model.data_epoch
    }

    /// UTC capture timestamp claimed by the record.
    #[must_use]
    pub fn captured_at(&self) -> &str {
        &self.captured_at
    }

    /// Whether the record declares invented identifiers.
    #[must_use]
    pub fn is_fixture(&self) -> bool {
        matches!(self.id_form, super::IdForm::FixtureAlias)
    }
}

impl Page {
    /// Case-sensitive SDK technical page name.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.page_id
    }

    /// State key, recomputed from the normalized state values by the reader.
    #[must_use]
    pub fn state_key(&self) -> &str {
        &self.state_key
    }

    /// Every SDK visual, including named refusals.
    #[must_use]
    pub fn visuals(&self) -> &[Visual] {
        &self.visuals
    }

    /// Predicates in the capture; available only for supported, internally certified state.
    /// A caller must still check them against the state it runs.
    #[must_use]
    pub fn observed_filters(&self) -> Option<&[Filter]> {
        self.certified_state()
            .map(|state| state.filters.value.as_slice())
    }

    /// Internally certified state, still to be checked against the caller's run settings.
    #[must_use]
    pub fn certified_state(&self) -> Option<&State> {
        self.unsupported_state_part.is_none().then_some(&self.state)
    }

    /// First state part that the library could not certify, if any.
    #[must_use]
    pub fn unsupported_state_part(&self) -> Option<&'static str> {
        self.unsupported_state_part
    }
}

impl State {
    fn unsupported_part(&self, page: &super::PageRecord, report_id: &str) -> Option<&'static str> {
        if self.mode.value != "savedOpen" {
            return Some("mode");
        }
        if self.filters.basis != Basis::Observed
            || !self.filters.value.iter().all(|f| {
                let owner_ok = match f.scope.as_str() {
                    "report" => f.owner_id == report_id,
                    "page" => f.owner_id == page.page_id,
                    "visual" => page.visuals.iter().any(|v| v.sdk_visual_id == f.owner_id),
                    _ => false,
                };
                owner_ok
                    && f.op == "in"
                    && !f.values.is_empty()
                    && serde_json::from_value::<NativeType>(f.ty.as_str().into()).is_ok_and(|ty| {
                        f.values
                            .iter()
                            .all(|value| super::native_cell(ty, value).is_some())
                    })
            })
        {
            return Some("filters");
        }
        if self.slicers.basis != Basis::Observed || !self.slicers.value.is_empty() {
            return Some("slicers");
        }
        if self.sort.basis != Basis::Observed
            || !self.sort.value.iter().all(|sort| {
                page.visuals
                    .iter()
                    .find(|v| v.sdk_visual_id == sort.visual_id)
                    .is_some_and(|v| {
                        !sort.keys.is_empty()
                            && sort
                                .keys
                                .iter()
                                .all(|key| v.columns.iter().any(|col| col.id == key.column_id))
                    })
            })
            || page.visuals.iter().any(|visual| {
                visual
                    .window
                    .as_ref()
                    .and_then(|window| window.sort.as_deref())
                    .is_some_and(|keys| {
                        self.sort
                            .value
                            .iter()
                            .find(|sort| sort.visual_id == visual.sdk_visual_id)
                            .map_or(&[][..], |sort| sort.keys.as_slice())
                            != keys
                    })
            })
        {
            return Some("sort");
        }
        if self.drill.basis != Basis::Observed || !self.drill.value.is_empty() {
            return Some("drill");
        }
        if !self
            .viewport
            .value
            .into_iter()
            .all(|n| (1..=16_384).contains(&n))
        {
            return Some("viewport");
        }
        if self.security_context.basis != Basis::Observed || !id(&self.security_context.value) {
            return Some("securityContext");
        }
        if !self
            .locale
            .value
            .split('-')
            .all(|tag| !tag.is_empty() && tag.bytes().all(|c| c.is_ascii_alphanumeric()))
        {
            return Some("locale");
        }
        None
    }

    /// Compute the key of these values, independently of any capture or observation basis.
    ///
    /// # Errors
    /// When predicate metadata or the ordering cannot be represented unambiguously.
    pub fn key(&self) -> Result<String, Error> {
        let mut filters = self.filters.value.clone();
        for f in &mut filters {
            if !id(&f.owner_id)
                || !id(&f.field_id)
                || !id(&f.op)
                || !id(&f.scope)
                || f.values.iter().any(|v| v.is_array() || v.is_object())
            {
                return Err(CaptureIssue::AmbiguousState.into());
            }
            let ty = serde_json::from_value::<NativeType>(f.ty.as_str().into()).ok();
            if let Some(ty @ (NativeType::F64 | NativeType::DateTime)) = ty
                && f.values
                    .iter()
                    .any(|value| super::native_cell(ty, value).is_none())
            {
                return Err(CaptureIssue::AmbiguousState.into());
            }
            if !unique(
                f.values
                    .iter()
                    .map(|value| member_id(ty, value))
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str),
            ) {
                return Err(CaptureIssue::AmbiguousState.into());
            }
            f.values.sort_by_cached_key(canonical);
        }
        filters.sort_by_cached_key(|f| canonical(&serde_json::json!(f)));
        let mut sort: Vec<_> = self.sort.value.iter().collect();
        if !unique(sort.iter().map(|s| s.visual_id.as_str()))
            || sort
                .iter()
                .any(|s| !id(&s.visual_id) || !unique(s.keys.iter().map(|k| k.column_id.as_str())))
        {
            return Err(CaptureIssue::AmbiguousState.into());
        }
        sort.sort_by(|a, b| a.visual_id.cmp(&b.visual_id));
        let value = serde_json::json!({
            "mode": self.mode.value, "filters": filters, "slicers": self.slicers.value,
            "viewport": self.viewport.value, "locale": self.locale.value, "sort": sort,
            "drill": self.drill.value, "securityContext": self.security_context.value,
        });
        Ok(hash(canonical(&value).as_bytes()))
    }
}

impl Visual {
    /// Case-sensitive SDK technical visual name.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.record.sdk_visual_id
    }

    /// Visual kind reported by the capture.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.record.kind
    }
}

impl VisualRecord {
    fn check(&self, captured_at: &str) -> Result<(), Error> {
        let keys: BTreeSet<_> = self
            .columns
            .iter()
            .filter(|c| c.role == ColumnRole::Key)
            .map(|c| c.id.as_str())
            .collect();
        let decoded = matches!(
            self.status,
            Status::Comparable | Status::NoData | Status::Windowed
        );
        let reason_ok = match self.status {
            Status::Comparable => self.reason.is_none(),
            Status::Windowed => self.reason == Some(Reason::Windowed),
            Status::UnknownShape => self.reason == Some(Reason::UnknownShape),
            Status::NoData => self.reason == Some(Reason::BothTablesEmpty),
            Status::Failed => matches!(
                self.reason,
                Some(
                    Reason::CaptureFailed
                        | Reason::Unbound
                        | Reason::AmbiguousResult
                        | Reason::UnsupportedType
                        | Reason::UnsupportedState
                        | Reason::UnknownShape
                )
            ),
        };
        let Provenance {
            channel: Channel::PageResult,
            binding,
            observed_at,
        } = &self.provenance;
        if !id(&self.sdk_visual_id)
            || !id(&self.kind)
            || !reason_ok
            || !unique(self.columns.iter().map(|c| c.id.as_str()))
            || !self.columns.iter().all(|c| id(&c.id))
            || !unique(self.grain_keys.iter().map(String::as_str))
            || keys != self.grain_keys.iter().map(String::as_str).collect()
            || (matches!(self.status, Status::Comparable | Status::Windowed)
                && self.columns.is_empty())
            || (!decoded && (!self.rows.is_empty() || self.window.is_some()))
            || (self.status == Status::NoData
                && (!self.rows.is_empty()
                    || self
                        .window
                        .as_ref()
                        .is_none_or(|w| w.mode != WindowMode::Complete)))
        {
            return Err(CaptureIssue::VisualShape.into());
        }
        if (*binding == Owner::ExactOwner) != observed_at.is_some()
            || observed_at
                .as_deref()
                .is_some_and(|t| utc(t).is_none() || utc(t) > utc(captured_at))
            || (decoded && *binding != Owner::ExactOwner)
            || (matches!(self.reason, Some(Reason::Unbound | Reason::AmbiguousResult))
                && *binding != Owner::None)
        {
            return Err(CaptureIssue::Provenance.into());
        }
        let mut totals = BTreeSet::new();
        let mut details = 0;
        for row in &self.rows {
            let level_ok = match (row.role, &row.level) {
                (RowRole::Subtotal, Some(level)) => {
                    !level.is_empty()
                        && level.len() < keys.len()
                        && unique(level.iter().map(String::as_str))
                        && level.iter().all(|id| keys.contains(id.as_str()))
                }
                (RowRole::Detail | RowRole::GrandTotal, None) => true,
                _ => false,
            };
            if !level_ok
                || row.cells.len() != self.columns.len()
                || self.columns.iter().zip(&row.cells).any(|(c, cell)| {
                    c.role == ColumnRole::Key
                        && row.role != RowRole::Detail
                        && row.level.as_ref().is_none_or(|l| !l.contains(&c.id))
                        && !cell.is_null()
                })
            {
                return Err(CaptureIssue::VisualShape.into());
            }
            if row.role == RowRole::Detail {
                details += 1;
                if keys.is_empty() && details > 1 {
                    return Err(CaptureIssue::VisualShape.into());
                }
            } else {
                let level: BTreeSet<_> = row.level.iter().flatten().collect();
                let identity: Vec<_> = self
                    .columns
                    .iter()
                    .zip(&row.cells)
                    .filter(|(column, _)| level.contains(&column.id))
                    .map(|(column, cell)| member_id(Some(column.ty), cell))
                    .collect();
                if !totals.insert((row.role, level, identity)) {
                    return Err(CaptureIssue::VisualShape.into());
                }
            }
        }
        if let Some(window) = &self.window {
            window.check(self)?;
        }
        Ok(())
    }
}

impl Window {
    pub(in crate::comparison) fn below_request_limit(&self) -> bool {
        self.shown_detail_rows
            .zip(self.requested.as_ref().and_then(|request| request.count))
            .is_some_and(|(shown, limit)| shown < limit)
    }

    pub fn hidden(&self, detail: usize) -> bool {
        self.mode == WindowMode::Prefix
            || self.offset.is_some_and(|n| n > 0)
            || self.total_detail_rows.is_some_and(|n| n > detail)
    }

    fn check(&self, visual: &VisualRecord) -> Result<(), Error> {
        let detail = visual
            .rows
            .iter()
            .filter(|r| r.role == RowRole::Detail)
            .count();
        if matches!(
            self.basis,
            Some(WindowBasis::EngineMark | WindowBasis::BelowCount)
        ) || (self.basis == Some(WindowBasis::NoReduction) && self.requested.is_some())
        {
            return Err(CaptureIssue::UncertifiedCompleteness.into());
        }
        let mode_ok = match self.mode {
            WindowMode::Complete => {
                self.shown_detail_rows == Some(detail)
                    && (self.hidden(detail) || (self.offset == Some(0) && self.basis.is_some()))
            }
            WindowMode::Prefix => {
                self.offset == Some(0)
                    && self.basis.is_none()
                    && self.shown_detail_rows == Some(detail)
                    && self.total_detail_rows.is_none_or(|n| n > detail)
            }
            WindowMode::Unknown => self.basis.is_none(),
        };
        if !mode_ok
            || self.shown_detail_rows.is_some_and(|n| n != detail)
            || self
                .total_detail_rows
                .is_some_and(|n| n < detail || self.offset.is_some_and(|i| n - detail < i))
            || self
                .requested
                .as_ref()
                .is_some_and(|r| !id(&r.kind) || r.count == Some(0))
            || self.sort.as_ref().is_some_and(|keys| {
                !unique(keys.iter().map(|k| k.column_id.as_str()))
                    || keys
                        .iter()
                        .any(|k| !visual.columns.iter().any(|c| c.id == k.column_id))
            })
        {
            return Err(CaptureIssue::WindowMetadata.into());
        }
        Ok(())
    }
}

fn unique<'a>(items: impl IntoIterator<Item = &'a str>) -> bool {
    let mut seen = BTreeSet::new();
    items.into_iter().all(|item| seen.insert(item))
}

fn id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}

fn member_id(ty: Option<NativeType>, value: &serde_json::Value) -> String {
    match ty.and_then(|ty| native_cell(ty, value)) {
        Some(Cell::DateTime { date_time }) => wall_clock(&date_time)
            .map_or_else(|| canonical(value), |time| time.millis().to_string()),
        Some(Cell::Real(n)) => (if n == 0.0 { 0.0 } else { n }).to_string(),
        _ => canonical(value),
    }
}

fn utc(s: &str) -> Option<rfm_ir::gates::temporal::DateTimeParts> {
    (s.ends_with('Z') && s.as_bytes().get(10) == Some(&b'T'))
        .then(|| parse_date_time(s))
        .flatten()
}
