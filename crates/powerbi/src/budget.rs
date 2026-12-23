//! Charged boundaries for working storage and retained values.

#![allow(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "sealed allocation boundary"
)]

use std::borrow::Borrow;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use rfm_ir::{Diagnostic, Diagnostics, DocumentPath, NodeId, NodeKind, SourceLocation, Span};
use serde::{Serialize, Serializer};
use serde_json::Number;

use crate::error::Reason;
use crate::{Bound, Limit, Limits};

pub(crate) struct Budget {
    limits: Limits,
    kept: Cell<u64>,
    steps: Cell<u64>,
}

impl Budget {
    pub(crate) const fn new(limits: Limits) -> Self {
        Self {
            limits,
            kept: Cell::new(0),
            steps: Cell::new(0),
        }
    }

    #[cfg(test)]
    pub(crate) fn spent(&self) -> (u64, u64) {
        (self.kept.get(), self.steps.get())
    }

    pub(crate) fn reserve(&self, bytes: u64) -> Result<(), Limit> {
        self.step(1)?;
        take(
            &self.kept,
            bytes,
            Bound::KeptBytes,
            self.limits.max_kept_bytes,
        )
    }

    pub(crate) fn step(&self, steps: u64) -> Result<(), Limit> {
        take(&self.steps, steps, Bound::Steps, self.limits.max_steps)
    }

    pub(crate) fn work(&self, len: usize) -> Result<(), Limit> {
        self.step((len as u64).div_ceil(64))
    }

    pub(crate) const fn keeps_diagnostic_detail(&self, retained: usize, forced: bool) -> bool {
        forced || (retained as u64) < self.limits.max_diagnostic_details
    }

    pub(crate) fn visits<I: IntoIterator>(
        &self,
        items: I,
    ) -> impl Iterator<Item = Result<I::Item, Limit>> {
        items.into_iter().map(|item| {
            self.step(1)?;
            Ok(item)
        })
    }

    pub(crate) fn text(&self, text: &str) -> Result<Text, Limit> {
        self.make_text(text.len(), || Arc::from(text))
    }

    pub(crate) fn member_pointer(&self, parent: &str, member: &str) -> Result<Text, Limit> {
        let max = member
            .len()
            .saturating_mul(2)
            .saturating_add(parent.len() + 1);
        self.work(member.len())?;
        self.reserve(max as u64)?;
        let mut path = String::with_capacity(max);
        path.push_str(parent);
        path.push('/');
        pointer_segment(&mut path, member);
        self.make_text(path.len(), || Arc::from(path))
    }

    pub(crate) fn projection_pointer(&self, role: &str, index: usize) -> Result<Text, Limit> {
        const PREFIX: &str = "/visual/query/queryState/";
        const ARRAY: &str = "/projections/";
        const FIELD: &str = "/field";
        let max = role.len().saturating_mul(2).saturating_add(
            PREFIX.len() + ARRAY.len() + FIELD.len() + usize::MAX.ilog10() as usize + 1,
        );
        self.work(role.len())?;
        self.reserve(max as u64)?;
        let mut path = String::with_capacity(max);
        path.push_str(PREFIX);
        pointer_segment(&mut path, role);
        let _ = write!(path, "{ARRAY}{index}{FIELD}");
        self.make_text(path.len(), || Arc::from(path))
    }

    pub(crate) fn folded_name(&self, name: &str) -> Result<Text, Limit> {
        let folded = || {
            name.chars()
                .flat_map(char::to_lowercase)
                .map(|c| if c == 'ς' { 'σ' } else { c })
        };
        self.work(name.len())?;
        let len = folded().map(char::len_utf8).sum();
        self.reserve(len as u64 + 32)?;
        self.make_text(len, || {
            let mut text = String::with_capacity(len);
            text.extend(folded());
            Arc::from(text)
        })
    }

    pub(crate) fn rejected_name(&self, name: &[u8]) -> Result<Text, Limit> {
        self.work(name.len())?;
        let max = name.len().saturating_mul(3).saturating_add(1);
        self.reserve(max as u64 + 32)?;
        self.make_text(max, || {
            let mut text = String::with_capacity(max);
            // `?` cannot start a portable name, so the label cannot alias a selected part.
            text.push('?');
            for &byte in name {
                if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_') {
                    text.push(char::from(byte));
                } else {
                    let _ = write!(text, "%{byte:02X}");
                }
            }
            Arc::from(text)
        })
    }

    pub(crate) fn escaped_text(&self, json: &str) -> Result<Option<Text>, Limit> {
        // Only a single JSON string token reaches serde. Its decoded length is no
        // greater than the encoded length, including the deserializer's scratch.
        self.reserve((json.len() as u64).saturating_mul(5).saturating_add(64))?;
        self.work(json.len())?;
        Ok(serde_json::from_str::<String>(json)
            .ok()
            .map(|s| Text(Arc::from(s))))
    }

    pub(crate) fn quoted_literal(&self, value: &str) -> Result<Option<Text>, Limit> {
        self.doubled_quote(value, '\'')
    }

    pub(crate) fn doubled_quote(&self, value: &str, quote: char) -> Result<Option<Text>, Limit> {
        let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|s| s.strip_suffix(quote))
        else {
            return Ok(None);
        };
        self.work(inner.len())?;
        self.reserve(inner.len() as u64 + 32)?;
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == quote && chars.next() != Some(quote) {
                return Ok(None);
            }
            out.push(c);
        }
        self.text(&out).map(Some)
    }

    pub(crate) fn expression_block(
        &self,
        raw: &str,
        margin: &str,
        fenced: bool,
    ) -> Result<Text, Limit> {
        self.work(raw.len().saturating_mul(3))?;
        self.reserve(raw.len() as u64 + 32)?;
        let mut out = String::with_capacity(raw.len());
        for (i, line) in self.visits(raw.split_terminator('\n')).enumerate() {
            let line = line?;
            let line = line.strip_suffix('\r').unwrap_or(line);
            let line = line.strip_prefix(margin).unwrap_or(line);
            if i != 0 {
                out.push('\n');
            }
            if fenced || !line.trim_ascii().is_empty() {
                out.push_str(line);
            }
        }
        self.text(if fenced { &out } else { out.trim_ascii_end() })
    }

    pub(crate) fn unsigned_integer(&self, raw: &str) -> Result<Option<u64>, Limit> {
        self.work(raw.len())?;
        Ok(raw.parse().ok())
    }

    pub(crate) fn copy_location(&self, position: &SourceLocation) -> Result<SourceLocation, Limit> {
        let width =
            position.document.as_ref().map_or(0, |p| p.as_str().len()) + position.path.len();
        self.reserve(width as u64 + 128)?;
        self.work(width)?;
        Ok(position.clone())
    }

    pub(crate) fn numeric_literal(&self, value: &str) -> Result<Option<NumericLiteral>, Limit> {
        self.work(value.len())?;
        if let Some(integer) = value.strip_suffix('L') {
            return Ok(integer.parse().ok().map(NumericLiteral::Integer));
        }
        if let Some(decimal) = value.strip_suffix(['D', 'M'])
            && decimal.parse::<f64>().is_ok_and(f64::is_finite)
        {
            return self
                .text(decimal)
                .map(|value| Some(NumericLiteral::Decimal(value)));
        }
        Ok(None)
    }

    pub(crate) fn json_number(&self, token: &str) -> Result<Option<Number>, Limit> {
        self.work(token.len())?;
        let number = if token.contains(['.', 'e', 'E']) || token == "-0" {
            serde_json::from_str(token).ok()
        } else if token.starts_with('-') {
            token.parse::<i64>().ok().map(Number::from)
        } else {
            token.parse::<u64>().ok().map(Number::from)
        };
        Ok(number)
    }

    pub(crate) fn joined(&self, segments: &[&str]) -> Result<Text, Limit> {
        self.joined_by(segments, "/")
    }

    pub(crate) fn joined_by(&self, segments: &[&str], separator: &str) -> Result<Text, Limit> {
        let len = segments
            .iter()
            .map(|s| s.len())
            .sum::<usize>()
            .saturating_add(
                segments
                    .len()
                    .saturating_sub(1)
                    .saturating_mul(separator.len()),
            );
        self.step(segments.len() as u64)?;
        // The join's temporary string needs only a byte buffer; the retained Arc adds a header.
        self.reserve((len as u64).saturating_mul(2).saturating_add(32))?;
        self.work(len)?;
        Ok(Text(Arc::from(segments.join(separator))))
    }

    fn make_text(&self, len: usize, make: impl FnOnce() -> Arc<str>) -> Result<Text, Limit> {
        self.reserve((len as u64).saturating_add(32))?;
        self.work(len)?;
        Ok(Text(make()))
    }

    pub(crate) fn document(&self, path: &str) -> Result<Option<DocumentPath>, Limit> {
        self.reserve((path.len() as u64).saturating_add(32))?;
        self.work(path.len())?;
        Ok(DocumentPath::new(path).ok())
    }

    pub(crate) fn location(
        &self,
        part: &DocumentPath,
        at: At,
        path: &str,
    ) -> Result<SourceLocation, Limit> {
        self.reserve((part.as_str().len() + path.len()) as u64 + 128)?;
        self.work(part.as_str().len())?;
        Ok(SourceLocation {
            document: Some(part.clone()),
            span: Span::new(at.start as u64, at.end as u64),
            line: at.line,
            column: at.column,
            path: path.to_owned(),
        })
    }

    pub(crate) fn list_push<T>(&self, list: &mut List<T>, item: T) -> Result<(), Limit> {
        self.reserve(64 + (size_of::<T>() as u64).saturating_mul(2))?;
        list.0.push(item);
        Ok(())
    }

    pub(crate) fn boxed<T>(&self, item: T) -> Result<Boxed<T>, Limit> {
        self.reserve(size_of::<T>() as u64 + 64)?;
        Ok(Boxed(Box::new(item)))
    }

    pub(crate) fn sort<T>(
        &self,
        list: &mut List<T>,
        width: impl Fn(&T) -> usize,
        cmp: impl FnMut(&T, &T) -> std::cmp::Ordering,
    ) -> Result<(), Limit> {
        let len = list.len();
        if len < 2 {
            return Ok(());
        }
        let mut max = 0;
        for item in self.visits(list.iter()) {
            max = max.max(width(item?));
        }
        let comparisons = (len as u64)
            .saturating_mul(u64::from(len.ilog2() + 1))
            .saturating_mul(4);
        self.step(comparisons.saturating_mul(1 + (max as u64).div_ceil(64)))?;
        list.0.sort_unstable_by(cmp);
        Ok(())
    }

    pub(crate) fn node(&self, kind: NodeKind, segments: &[&str]) -> Result<Option<NodeId>, Limit> {
        let len = segments.iter().map(|s| s.len()).sum::<usize>();
        self.reserve((len as u64).saturating_mul(6).saturating_add(128))?;
        self.work(len)?;
        Ok(NodeId::new(kind, segments).ok())
    }

    pub(crate) fn finding(
        &self,
        diagnostics: &mut Diagnostics,
        reason: Reason,
        location: &SourceLocation,
        files: &[Text],
    ) -> Result<(), Limit> {
        const PREFIX: &str = " Unread files:";
        let mut detail = 0;
        if !files.is_empty() {
            detail = PREFIX.len();
            for file in self.visits(files) {
                detail = detail.saturating_add(file?.len()).saturating_add(3);
            }
        }
        let width =
            location.document.as_ref().map_or(0, |p| p.as_str().len()) + location.path.len();
        let width = width.saturating_add(detail);
        self.reserve((width as u64).saturating_add(768))?;
        self.step((diagnostics.len() as u64).saturating_add(1 + (width as u64).div_ceil(64) * 32))?;
        let mut message = reason.to_string();
        if !files.is_empty() {
            message.reserve_exact(detail);
            message.push_str(PREFIX);
            for file in files {
                message.push_str(" \"");
                message.push_str(file);
                message.push('"');
            }
        }
        let mut diagnostic = Diagnostic::new(reason.code(), reason.severity(), message)
            .with_location(location.clone());
        diagnostic.support = reason.support();
        diagnostics.push(diagnostic);
        Ok(())
    }

    pub(crate) fn output_note(
        &self,
        diagnostics: &mut Diagnostics,
        code: rfm_ir::DiagnosticCode,
        message: &str,
        location: &SourceLocation,
    ) -> Result<(), Limit> {
        let position = self.copy_location(location)?;
        self.reserve(message.len() as u64 + 512)?;
        self.step(diagnostics.len() as u64 + 1)?;
        diagnostics.push(
            Diagnostic::new(code, rfm_ir::Severity::Warning, message).with_location(position),
        );
        Ok(())
    }
}

pub(crate) enum NumericLiteral {
    Integer(i64),
    Decimal(Text),
}

fn pointer_segment(path: &mut String, segment: &str) {
    for character in segment.chars() {
        match character {
            '~' => path.push_str("~0"),
            '/' => path.push_str("~1"),
            _ => path.push(character),
        }
    }
}

fn take(counter: &Cell<u64>, amount: u64, bound: Bound, max: u64) -> Result<(), Limit> {
    let used = counter.get();
    if amount > max - used {
        return Err(Limit { bound, max });
    }
    counter.set(used + amount);
    Ok(())
}

/// Text constructed under the reader's byte and work budget; copies share storage.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Text(Arc<str>);

impl Text {
    /// The retained text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for Text {
    fn borrow(&self) -> &str {
        self
    }
}

impl Serialize for Text {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct("$powerbi::Text", self.as_str())
    }
}

/// A list whose entries were charged before insertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List<T>(Vec<T>);

impl<T: Serialize> Serialize for List<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct("$powerbi::List", &self.0)
    }
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> List<T> {
    pub(crate) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn pop(&mut self) -> Option<T> {
        self.0.pop()
    }

    pub(crate) fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.0.get_mut(index)
    }

    pub(crate) fn iter_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut T> {
        self.0.iter_mut()
    }
}

impl<T> IntoIterator for List<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<T> Deref for List<T> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// A retained tree node whose allocation was charged to the reader.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Boxed<T>(Box<T>);

impl<T> Deref for Boxed<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for Boxed<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

#[derive(Debug)]
pub(crate) struct Index<V>(BTreeMap<Text, V>);

impl<V> Default for Index<V> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<V> Index<V> {
    pub(crate) fn get(&self, budget: &Budget, key: &str) -> Result<Option<&V>, Limit> {
        self.probe(budget, key)?;
        Ok(self.0.get(key))
    }

    pub(crate) fn get_mut(&mut self, budget: &Budget, key: &str) -> Result<Option<&mut V>, Limit> {
        self.probe(budget, key)?;
        Ok(self.0.get_mut(key))
    }

    pub(crate) fn insert(
        &mut self,
        budget: &Budget,
        key: Text,
        value: V,
    ) -> Result<Option<V>, Limit> {
        self.probe(budget, &key)?;
        budget.reserve(size_of::<(Text, V)>() as u64 * 4 + 128)?;
        Ok(self.0.insert(key, value))
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Text, &V)> {
        self.0.iter()
    }

    fn probe(&self, budget: &Budget, key: &str) -> Result<(), Limit> {
        // A B-tree node holds at most eleven keys. Charge sixteen comparisons per level.
        let height = self.0.len().checked_ilog2().map_or(0, |height| height + 1);
        budget.step(1 + u64::from(height) * 16 * (1 + (key.len() as u64).div_ceil(64)))
    }
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Buffer(Vec<u8>);

impl Buffer {
    pub(crate) fn append(&mut self, budget: &Budget, bytes: &[u8]) -> Result<(), Limit> {
        budget.reserve((bytes.len() as u64).saturating_mul(2))?;
        self.0.extend_from_slice(bytes);
        Ok(())
    }
}

impl Deref for Buffer {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct At {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) line: u32,
    pub(crate) column: u32,
}

impl At {
    pub(crate) const START: Self = Self {
        start: 0,
        end: 0,
        line: 1,
        column: 1,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_literals_double_apostrophes_but_do_not_escape_backslashes() {
        let budget = Budget::new(Limits::default());
        assert_eq!(
            budget.quoted_literal(r"'a''b\c'").unwrap().as_deref(),
            Some(r"a'b\c")
        );
        assert!(budget.quoted_literal(r"'a\'b'").unwrap().is_none());
        assert!(budget.quoted_literal("Back").unwrap().is_none());
    }

    #[test]
    fn reservations_admit_the_byte_limit_without_charging_refused_bytes() {
        let max = 5;
        let budget = Budget::new(Limits {
            max_kept_bytes: max,
            ..Limits::default()
        });
        let full = Limit {
            bound: Bound::KeptBytes,
            max,
        };
        assert_eq!(budget.reserve(3), Ok(()));
        assert_eq!(budget.reserve(3), Err(full));
        assert_eq!(budget.reserve(2), Ok(()));
        assert_eq!(budget.reserve(1), Err(full));
    }

    #[test]
    fn joining_a_path_charges_the_buffers_and_only_one_header() {
        let expected = "pages/first";
        let max = expected.len() as u64 * 2 + 32;
        let limits = Limits {
            max_kept_bytes: max,
            ..Limits::default()
        };
        let budget = Budget::new(limits);
        assert_eq!(
            budget.joined(&["pages", "first"]).unwrap().as_str(),
            expected
        );
        let budget = Budget::new(Limits {
            max_kept_bytes: max - 1,
            ..limits
        });
        assert_eq!(
            budget.joined(&["pages", "first"]),
            Err(Limit {
                bound: Bound::KeptBytes,
                max: max - 1,
            })
        );
    }

    #[test]
    fn traversal_and_byte_work_charge_the_same_step_budget() {
        let max = 3;
        let budget = Budget::new(Limits {
            max_steps: max,
            ..Limits::default()
        });
        assert_eq!(budget.work(65), Ok(()));
        let mut visits = budget.visits(["first", "second"]);
        assert_eq!(visits.next(), Some(Ok("first")));
        assert_eq!(
            visits.next(),
            Some(Err(Limit {
                bound: Bound::Steps,
                max,
            }))
        );
    }

    #[test]
    fn default_allocation_and_work_budgets_refuse_the_next_charge() {
        let limits = Limits::default();
        let budget = Budget::new(limits);
        assert_eq!(budget.reserve(limits.max_kept_bytes), Ok(()));
        assert_eq!(
            budget.reserve(1),
            Err(Limit {
                bound: Bound::KeptBytes,
                max: limits.max_kept_bytes,
            })
        );
        let budget = Budget::new(limits);
        assert_eq!(budget.step(limits.max_steps), Ok(()));
        assert_eq!(
            budget.step(1),
            Err(Limit {
                bound: Bound::Steps,
                max: limits.max_steps,
            })
        );
    }

    #[test]
    fn ordinary_details_stop_at_the_default_cap_but_refusals_remain() {
        let limits = Limits::default();
        let budget = Budget::new(limits);
        let cap = limits.max_diagnostic_details as usize;
        assert!(budget.keeps_diagnostic_detail(cap - 1, false));
        assert!(!budget.keeps_diagnostic_detail(cap, false));
        assert!(budget.keeps_diagnostic_detail(cap, true));
    }

    #[test]
    fn a_retained_finding_charges_its_message_and_location() {
        let limits = Limits::default();
        let budget = Budget::new(limits);
        let document = budget.document("definition/report.json").unwrap().unwrap();
        let location = budget
            .location(&document, At::START, "/settings/locale")
            .unwrap();
        let files: [Text; 5] = std::array::from_fn(|index| {
            budget
                .text(&format!(
                    "definition/tables/{}{index}.tmdl",
                    "a".repeat(180)
                ))
                .unwrap()
        });
        let before = budget.spent().0;
        let mut findings = Diagnostics::new();
        let reason = Reason::ModelDependency;
        budget
            .finding(&mut findings, reason, &location, &files)
            .unwrap();
        let charged = budget.spent().0 - before;
        let message = &findings.as_slice()[0].message;
        assert!(message.contains(files[0].as_str()));
        assert!(charged >= (document.as_str().len() + location.path.len() + message.len()) as u64);

        let max = charged - 1;
        let limited = Budget::new(Limits {
            max_kept_bytes: max,
            ..limits
        });
        let mut refused = Diagnostics::new();
        assert_eq!(
            limited.finding(&mut refused, reason, &location, &files),
            Err(Limit {
                bound: Bound::KeptBytes,
                max
            })
        );
        assert!(refused.is_empty());
    }
}
