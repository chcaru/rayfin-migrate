use rfm_ir::{DiagnosticCode, Diagnostics, DocumentPath, SourceLocation, coverage::Counts};

use crate::budget::{At, Budget};
use crate::error::Reason;
use crate::inventory::{
    Coverage, DiagnosticCounts, Disposition, ExcludedPart, Ignore, LimitRefusal,
};
use crate::json::{Failure, Json, Value};
use crate::limits::JSON_DEPTH;
use crate::project::{Document, Reader};
use crate::{Error, Limit, List, Text};

#[derive(Clone, Copy)]
pub(crate) enum Use {
    Read,
    Generic,
    Ignore(Ignore),
    Unhandled,
}

fn tally(counts: &mut Counts, how: Use, n: u64) {
    counts.total += n;
    match how {
        Use::Read => counts.consumed += n,
        Use::Generic => {
            counts.consumed += n;
            counts.generic += n;
        }
        Use::Ignore(_) => counts.ignored += n,
        Use::Unhandled => counts.unhandled += n,
    }
}

#[derive(Default)]
pub(crate) struct Scan {
    pub(crate) coverage: Coverage,
    pub(crate) diagnostics: Diagnostics,
    pub(crate) counts: DiagnosticCounts,
    pub(crate) limits: List<LimitRefusal>,
    pub(crate) excluded: List<ExcludedPart>,
    #[cfg(test)]
    #[allow(
        clippy::disallowed_types,
        reason = "per-part unit counts are recorded only for tests"
    )]
    pub(crate) part_units: Option<std::collections::BTreeMap<String, u64>>,
}

impl Scan {
    #[cfg(test)]
    #[allow(
        clippy::disallowed_methods,
        reason = "per-part unit counts are recorded only for tests"
    )]
    pub(crate) fn record_part_units(&mut self, path: &str, units: u64) {
        if let Some(parts) = &mut self.part_units {
            *parts.entry(path.to_owned()).or_default() += units;
        }
    }

    pub(crate) fn part(&mut self, how: Use) {
        tally(&mut self.coverage.parts, how, 1);
        if let Use::Ignore(rule) = how {
            self.coverage.ignored_by_rule.add(rule, 1);
        }
    }

    pub(crate) fn json(&mut self, how: Use, count: u64) {
        tally(&mut self.coverage.json, how, count);
        if let Use::Ignore(rule) = how {
            self.coverage.ignored_by_rule.add(rule, count);
        }
    }

    pub(crate) fn tmdl(&mut self, how: Use, count: u64) {
        tally(&mut self.coverage.tmdl, how, count);
        if let Use::Ignore(rule) = how {
            self.coverage.ignored_by_rule.add(rule, count);
        }
    }

    pub(crate) fn issue(
        &mut self,
        b: &Budget,
        reason: Reason,
        pos: &SourceLocation,
        force: bool,
    ) -> Result<(), Limit> {
        self.issue_with_files(b, reason, pos, force, &[])
    }

    pub(crate) fn issue_with_files(
        &mut self,
        b: &Budget,
        reason: Reason,
        pos: &SourceLocation,
        force: bool,
        files: &[Text],
    ) -> Result<(), Limit> {
        self.counts.0[reason.index()] += 1;
        if let Reason::Limit(limit) = reason {
            let document = pos.document.as_ref().map_or(0, |p| p.as_str().len());
            b.reserve(document as u64 + pos.path.len() as u64 + 64)?;
            b.list_push(
                &mut self.limits,
                LimitRefusal {
                    limit,
                    position: Some(pos.clone()),
                },
            )?;
        }
        if b.keeps_diagnostic_detail(self.diagnostics.len(), force) {
            b.finding(&mut self.diagnostics, reason, pos, files)?;
        } else {
            self.coverage.suppressed_diagnostics += 1;
        }
        Ok(())
    }

    pub(crate) fn reject(
        &mut self,
        b: &Budget,
        disp: &mut Disposition,
        reason: Reason,
    ) -> Result<(), Error> {
        let parts = self.refused_part_counts(disp)?;
        self.refuse_entry(b, disp, reason)?;
        self.coverage.parts = parts;
        Ok(())
    }

    pub(crate) fn inherit_part_refusal(
        &mut self,
        disp: &mut Disposition,
        code: DiagnosticCode,
    ) -> Result<(), Error> {
        self.coverage.parts = self.refused_part_counts(disp)?;
        disp.refuse(code);
        Ok(())
    }

    fn refused_part_counts(&self, disp: &Disposition) -> Result<Counts, Error> {
        let mut parts = self.coverage.parts;
        if disp.read {
            parts.consumed = parts
                .consumed
                .checked_sub(1)
                .ok_or(Reason::CoverageInvariant)?;
            parts.unhandled = parts
                .unhandled
                .checked_add(1)
                .ok_or(Reason::CoverageInvariant)?;
        }
        Ok(parts)
    }

    pub(crate) fn refuse_entry(
        &mut self,
        b: &Budget,
        disp: &mut Disposition,
        reason: Reason,
    ) -> Result<(), Error> {
        self.issue(b, reason, &disp.position, disp.refused_by.is_none())?;
        disp.refuse(reason.code());
        Ok(())
    }

    pub(crate) fn unopened(
        &mut self,
        reader: &Reader<'_>,
        part: &str,
        error: Error,
    ) -> Result<Disposition, Error> {
        let reason = error.reason();
        if reason == Reason::CoverageInvariant {
            return Err(error);
        }
        self.part(Use::Unhandled);
        self.coverage.unscanned += 1;
        let position = match error.location {
            Some(location) => location,
            None => location(&reader.budget, part)?,
        };
        self.issue(&reader.budget, reason, &position, true)?;
        Ok(Disposition {
            read: false,
            refused_by: Some(reason.code()),
            position,
        })
    }

    pub(crate) fn exclude(
        &mut self,
        b: &Budget,
        path: &str,
        ignore: Option<Ignore>,
        reason: Option<Reason>,
    ) -> Result<(), Error> {
        self.part(ignore.map_or(Use::Unhandled, Use::Ignore));
        let position = location(b, path)?;
        if let Some(reason) = reason {
            self.issue(b, reason, &position, true)?;
        }
        b.list_push(
            &mut self.excluded,
            ExcludedPart {
                position,
                ignored_by: ignore,
                refused_by: reason.map(Reason::code),
            },
        )?;
        Ok(())
    }

    pub(crate) fn list_refusal(&mut self, b: &Budget, status: &Disposition) -> Result<(), Error> {
        if !status.read {
            b.list_push(
                &mut self.excluded,
                ExcludedPart {
                    position: b.copy_location(&status.position)?,
                    ignored_by: None,
                    refused_by: status.refused_by.clone(),
                },
            )?;
        }
        Ok(())
    }

    pub(crate) fn exclude_inheriting(
        &mut self,
        b: &Budget,
        path: &str,
        owner: &Disposition,
    ) -> Result<(), Error> {
        let code = owner.refused_by.clone().ok_or(Reason::CoverageInvariant)?;
        let position = location(b, path)?;
        self.part(Use::Unhandled);
        self.coverage.unscanned += 1;
        b.list_push(
            &mut self.excluded,
            ExcludedPart {
                position,
                ignored_by: None,
                refused_by: Some(code),
            },
        )?;
        Ok(())
    }
}

pub(crate) fn is_authoring_metadata(key: &str) -> bool {
    matches!(
        key,
        "annotations" | "Annotations" | "howCreated" | "reportSource"
    )
}

pub(crate) fn location(b: &Budget, path: &str) -> Result<SourceLocation, Error> {
    let doc = b.document(path)?.ok_or(Reason::UnsafePath)?;
    Ok(b.location(&doc, At::START, "")?)
}

pub(crate) fn scan<T>(
    b: &Budget,
    s: &mut Scan,
    part: &Document,
    run: impl FnOnce(&mut Decoder<'_>, &Json) -> Parsed<T>,
) -> Result<(Option<T>, Disposition), Error> {
    let document = b.document(&part.path)?.ok_or(Reason::UnsafePath)?;
    let (prior, ignored) = (s.coverage.json, s.coverage.ignored_by_rule);
    let position = b.location(&document, part.json.at, "")?;
    s.json(Use::Read, 1);
    let mut d = Decoder {
        b,
        s,
        document: &document,
        blocked: None,
        force_detail: true,
        reading_data: false,
    };
    let value = match run(&mut d, &part.json) {
        Ok(value) => Some(value),
        Err(f) if f.reason == Reason::CoverageInvariant => {
            let location = b.location(&document, f.at, f.path).ok();
            return Err(Error::new(f.reason, location));
        }
        Err(f) => {
            d.s.coverage.json = prior;
            d.s.coverage.ignored_by_rule = ignored;
            d.note(&part.json, "", Use::Unhandled)?;
            d.find(f.reason, f.at, f.path)?;
            None
        }
    };
    let refused_by = d.blocked.map(Reason::code);
    let read = refused_by.is_none();
    d.s.part(if read { Use::Read } else { Use::Unhandled });
    #[cfg(test)]
    {
        // The independent expectations count JSON values below the root.
        let units = d.s.coverage.json.total - prior.total - 1;
        d.s.record_part_units(&part.path, units);
    }
    Ok((
        value,
        Disposition {
            read,
            refused_by,
            position,
        },
    ))
}

pub(crate) type Parsed<T> = Result<T, Failure>;

pub(crate) struct Decoder<'a> {
    pub(crate) b: &'a Budget,
    pub(crate) s: &'a mut Scan,
    document: &'a DocumentPath,
    blocked: Option<Reason>,
    force_detail: bool,
    reading_data: bool,
}

impl Decoder<'_> {
    pub(crate) fn data<T>(&mut self, run: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        let prior = std::mem::replace(&mut self.reading_data, true);
        let result = run(self);
        self.reading_data = prior;
        result
    }

    pub(crate) fn scoped<T>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Parsed<T>,
    ) -> (Parsed<T>, Option<Reason>) {
        let outer = self.blocked.take();
        let force_detail = self.force_detail;
        self.force_detail &= outer.is_none();
        let out = run(self);
        let local = self.blocked.take();
        self.blocked = outer.or(local);
        self.force_detail = force_detail;
        (out, local)
    }

    pub(crate) fn independent<T>(&mut self, run: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        let outer = self.blocked.take();
        let force_detail = std::mem::replace(&mut self.force_detail, false);
        let result = run(self);
        self.blocked = outer;
        self.force_detail = force_detail;
        result
    }

    pub(crate) fn recover_child<T>(
        &mut self,
        node: &Json,
        path: &'static str,
        run: impl FnOnce(&mut Self) -> Parsed<T>,
    ) -> Parsed<Option<T>> {
        self.independent(|d| d.blocking_child(node, path, run).map(|(value, _)| value))
    }

    pub(crate) fn blocking_child<T>(
        &mut self,
        node: &Json,
        path: &'static str,
        run: impl FnOnce(&mut Self) -> Parsed<T>,
    ) -> Parsed<(Option<T>, Option<Reason>)> {
        self.read_child(node, path, false, run)
    }

    pub(crate) fn retaining_child<T>(
        &mut self,
        node: &Json,
        path: &'static str,
        run: impl FnOnce(&mut Self) -> Parsed<T>,
    ) -> Parsed<(Option<T>, Option<Reason>)> {
        self.read_child(node, path, true, run)
    }

    pub(crate) fn pointed_child<T>(
        &mut self,
        scope: &Json,
        definition: (&Json, &'static str),
        sibling: Option<(&Json, &'static str)>,
        deferred: Option<&Json>,
        run: impl FnOnce(&mut Self) -> Parsed<T>,
    ) -> Parsed<(Option<T>, Option<Reason>)> {
        let prior = (self.s.coverage.json, self.s.coverage.ignored_by_rule);
        let (result, blocked) = self.scoped(run);
        let failure = match result {
            Ok(value) => return Ok((Some(value), blocked)),
            Err(f) if matches!(f.reason, Reason::Limit(_) | Reason::CoverageInvariant) => {
                return Err(f);
            }
            Err(f) => f,
        };
        let (root, base) = sibling
            .filter(|(node, _)| contains(node, failure.at))
            .unwrap_or(definition);
        let Some((target, path)) =
            self.pointer(root, base, failure.at, failure.reason == Reason::Unhandled)?
        else {
            return Err(failure);
        };
        self.s.coverage.json = prior.0;
        self.s.coverage.ignored_by_rule = prior.1;
        self.recount_child(scope, target)?;
        if let Some(node) = deferred {
            // The linked subquery sits in From, outside the condition's coverage snapshot.
            self.recount_child(node, target)?;
        }
        if !contains(scope, target.at) && !deferred.is_some_and(|node| contains(node, target.at)) {
            // This member was already counted by the enclosing grammar.
            let count = self.next(subtree(self.b, target), target)?;
            let counts = &mut self.s.coverage.json;
            counts.consumed = counts
                .consumed
                .checked_sub(count)
                .ok_or_else(|| scope.fail(Reason::CoverageInvariant))?;
            counts.unhandled += count;
        }
        self.find(failure.reason, failure.at, &path)
            .map_err(|limit| scope.fail(limit.into()))?;
        Ok((None, blocked.or(Some(failure.reason))))
    }

    pub(crate) fn pointer<'a>(
        &self,
        mut node: &'a Json,
        base: &'static str,
        at: At,
        owner: bool,
    ) -> Parsed<Option<(&'a Json, Text)>> {
        if !contains(node, at) {
            return Ok(None);
        }
        let mut segments = [""; JSON_DEPTH as usize + 1];
        segments[0] = base;
        let mut len = 1;
        let mut parent_len = len;
        while node.at.start != at.start {
            parent_len = len;
            match &node.value {
                Value::Object(members) => {
                    let mut next = None;
                    for member in self.b.visits(members.iter()) {
                        let (key, child) = self.next(member, node)?;
                        if contains(child, at) {
                            next = Some((key.as_str(), child));
                            break;
                        }
                    }
                    let Some((key, child)) = next else {
                        return Ok(None);
                    };
                    *segments
                        .get_mut(len)
                        .ok_or_else(|| node.fail(Reason::CoverageInvariant))? = key;
                    len += 1;
                    node = child;
                }
                Value::Array(items) => {
                    let mut next = None;
                    for child in self.b.visits(items.iter()) {
                        let child = self.next(child, node)?;
                        if contains(child, at) {
                            next = Some(child);
                            break;
                        }
                    }
                    let Some(child) = next else {
                        return Ok(None);
                    };
                    node = child;
                }
                _ => return Ok(None),
            }
        }
        let len = if owner { parent_len } else { len };
        let path = self.next(self.b.joined(&segments[..len]), node)?;
        Ok(Some((node, path)))
    }

    fn recount_child(&mut self, node: &Json, target: &Json) -> Parsed<()> {
        if node.at.start == target.at.start {
            return self.replace_read(node, "", Use::Unhandled);
        }
        let count = self.next(subtree(self.b, node), node)?;
        let unhandled = if contains(node, target.at) {
            self.next(subtree(self.b, target), target)?
        } else {
            0
        };
        self.s.json(Use::Read, count - unhandled - 1);
        self.s.json(Use::Unhandled, unhandled);
        Ok(())
    }

    pub(crate) fn item(
        &mut self,
        node: &Json,
        path: &'static str,
        run: impl FnOnce(&mut Self) -> Parsed<()>,
    ) -> Parsed<Disposition> {
        let outer = self.blocked.take();
        let force_detail = std::mem::replace(&mut self.force_detail, true);
        let result = self.retaining_child(node, path, run);
        self.blocked = outer;
        self.force_detail = force_detail;
        let (_, refused) = result?;
        Ok(Disposition {
            read: refused.is_none(),
            refused_by: refused.map(Reason::code),
            position: self.position(node, path)?,
        })
    }

    pub(crate) fn position(&self, node: &Json, path: &'static str) -> Parsed<SourceLocation> {
        self.b
            .location(self.document, node.at, path)
            .map_err(|limit| node.fail(limit.into()).at_path(path))
    }

    fn read_child<T>(
        &mut self,
        node: &Json,
        path: &'static str,
        retain: bool,
        run: impl FnOnce(&mut Self) -> Parsed<T>,
    ) -> Parsed<(Option<T>, Option<Reason>)> {
        let (prior, ignored) = (self.s.coverage.json, self.s.coverage.ignored_by_rule);
        let (result, blocked) = self.scoped(run);
        let reason = match result {
            Ok(value) if retain || blocked.is_none() => return Ok((Some(value), blocked)),
            Ok(_) => blocked,
            Err(f) if matches!(f.reason, Reason::Limit(_) | Reason::CoverageInvariant) => {
                return Err(f);
            }
            Err(f) => {
                let issue_path = if f.path.is_empty() { path } else { f.path };
                self.find(f.reason, f.at, issue_path)
                    .map_err(|e| node.fail(e.into()).at_path(issue_path))?;
                blocked.or(Some(f.reason))
            }
        };
        self.s.coverage.json = prior;
        self.s.coverage.ignored_by_rule = ignored;
        self.replace_read(node, path, Use::Unhandled)?;
        Ok((None, reason))
    }

    pub(crate) fn find(&mut self, reason: Reason, at: At, path: &str) -> Result<(), Limit> {
        self.record(reason, at, path, true)
    }

    fn record(&mut self, reason: Reason, at: At, path: &str, blocks: bool) -> Result<(), Limit> {
        let loc = self.b.location(self.document, at, path)?;
        self.s.issue(
            self.b,
            reason,
            &loc,
            blocks && self.force_detail && self.blocked.is_none(),
        )?;
        if blocks {
            self.blocked.get_or_insert(reason);
        }
        Ok(())
    }

    pub(crate) fn classify(
        &mut self,
        node: &Json,
        path: &'static str,
        read: &[&str],
        ignore: &[(&str, Ignore)],
        unsupported: &[&str],
    ) -> Parsed<()> {
        self.classify_by(node, path, read, ignore, |key| {
            unsupported.contains(&key).then_some((true, path))
        })
    }

    pub(crate) fn classify_by(
        &mut self,
        node: &Json,
        path: &'static str,
        read: &[&str],
        ignore: &[(&str, Ignore)],
        unsupported: impl Fn(&str) -> Option<(bool, &'static str)>,
    ) -> Parsed<()> {
        for member in self.b.visits(node.members()?.iter()) {
            let (key, child) = member.map_err(|e| node.fail(e.into()).at_path(path))?;
            let key = key.as_str();
            let how = if read.contains(&key) {
                self.s.json(Use::Read, 1);
                continue;
            } else if let Some((_, rule)) = ignore.iter().find(|(name, _)| name == &key) {
                Use::Ignore(*rule)
            } else if is_authoring_metadata(key) {
                Use::Ignore(Ignore::AuthoringMetadata)
            } else {
                let (reason, blocks, location) = unsupported(key).map_or(
                    (Reason::Unhandled, self.reading_data, path),
                    |(blocks, location)| (Reason::Unsupported, blocks, location),
                );
                self.record(reason, child.at, location, blocks)
                    .map_err(|e| child.fail(e.into()).at_path(location))?;
                Use::Unhandled
            };
            self.note(child, path, how)
                .map_err(|e| child.fail(e.into()).at_path(path))?;
        }
        Ok(())
    }

    pub(crate) fn note(
        &mut self,
        value: &Json,
        _path: &'static str,
        how: Use,
    ) -> Result<(), Limit> {
        self.s.json(how, subtree(self.b, value)?);
        Ok(())
    }

    pub(crate) fn replace_read(
        &mut self,
        value: &Json,
        path: &'static str,
        how: Use,
    ) -> Parsed<()> {
        let mut prior = self.s.coverage.json;
        let missing = || value.fail(Reason::CoverageInvariant).at_path(path);
        prior.total = prior.total.checked_sub(1).ok_or_else(missing)?;
        prior.consumed = prior.consumed.checked_sub(1).ok_or_else(missing)?;
        let count = subtree(self.b, value).map_err(|e| value.fail(e.into()).at_path(path))?;
        self.s.coverage.json = prior;
        self.s.json(how, count);
        Ok(())
    }

    pub(crate) fn refuse_element(&mut self, value: &Json, path: &'static str) -> Parsed<()> {
        self.replace_read(value, path, Use::Unhandled)?;
        let on_limit = |e: Limit| value.fail(e.into()).at_path(path);
        let pos = self
            .b
            .location(self.document, value.at, path)
            .map_err(on_limit)?;
        self.s
            .issue(self.b, Reason::Invalid, &pos, false)
            .map_err(on_limit)
    }

    pub(crate) fn diagnose_child(
        &mut self,
        value: &Json,
        path: &'static str,
        reason: Reason,
    ) -> Parsed<()> {
        self.replace_read(value, path, Use::Unhandled)?;
        self.find(reason, value.at, path)
            .map_err(|limit| value.fail(limit.into()).at_path(path))
    }

    pub(crate) fn items<'a>(&mut self, node: &'a Json) -> Parsed<&'a List<Json>> {
        let values = node.items()?;
        self.s.json(Use::Read, values.len() as u64);
        Ok(values)
    }

    pub(crate) fn get<'a>(&self, node: &'a Json, key: &str) -> Parsed<Option<&'a Json>> {
        node.get(self.b, key)
    }

    pub(crate) fn req<'a>(&self, node: &'a Json, key: &str) -> Parsed<&'a Json> {
        node.required(self.b, key)
    }

    pub(crate) fn text(&self, node: &Json, key: &str) -> Parsed<Text> {
        self.req(node, key)?.text().cloned()
    }

    pub(crate) fn opt_text(&self, node: &Json, key: &str) -> Parsed<Option<Text>> {
        self.get(node, key)?
            .map(|value| value.text().cloned())
            .transpose()
    }

    pub(crate) fn opt_bool(&self, node: &Json, key: &str) -> Parsed<Option<bool>> {
        self.get(node, key)?.map(Json::bool).transpose()
    }

    pub(crate) fn opt_num(&self, node: &Json, key: &str) -> Parsed<Option<f64>> {
        self.get(node, key)?
            .map(|value| number(self.b, value))
            .transpose()
    }

    pub(crate) fn choice(&self, node: &Json, key: &str, valid: &[&str]) -> Parsed<Option<Text>> {
        self.get(node, key)?
            .map(|value| {
                let text = value.text()?;
                if valid.contains(&text.as_str()) {
                    Ok(text.clone())
                } else {
                    Err(value.fail(Reason::Unsupported))
                }
            })
            .transpose()
    }

    pub(crate) fn push<T>(&self, list: &mut List<T>, item: T, at: &Json) -> Parsed<()> {
        self.b.list_push(list, item).map_err(|e| at.fail(e.into()))
    }

    pub(crate) fn next<T>(&self, item: Result<T, Limit>, node: &Json) -> Parsed<T> {
        item.map_err(|e| node.fail(e.into()))
    }

    pub(crate) fn texts(&mut self, node: &Json) -> Parsed<List<Text>> {
        let mut out = List::default();
        for item in self.b.visits(self.items(node)?.iter()) {
            let item = self.next(item, node)?;
            self.push(&mut out, item.text()?.clone(), item)?;
        }
        Ok(out)
    }
}

pub(crate) fn number(b: &Budget, node: &Json) -> Parsed<f64> {
    node.number(b)?
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| node.invalid())
}

fn contains(node: &Json, at: At) -> bool {
    node.at.start <= at.start && at.start < node.at.end
}

fn subtree(b: &Budget, node: &Json) -> Result<u64, Limit> {
    b.step(1)?;
    let mut count = 1;
    match &node.value {
        Value::Object(members) => {
            for (_, child) in members.iter() {
                count += subtree(b, child)?;
            }
        }
        Value::Array(items) => {
            for child in items.iter() {
                count += subtree(b, child)?;
            }
        }
        _ => {}
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Limits, codes};

    #[test]
    fn rejecting_a_part_without_a_read_count_returns_an_error() {
        let b = Budget::new(Limits::default());
        let mut s = Scan::default();
        let mut status = Disposition {
            read: true,
            refused_by: None,
            position: location(&b, "page.json").unwrap(),
        };
        let error = s.reject(&b, &mut status, Reason::Reference).unwrap_err();
        assert_eq!(error.code(), codes::INTERNAL_ERROR);
        assert!(status.read);
        assert_eq!(s.coverage.parts, Counts::default());
        assert!(s.diagnostics.is_empty());
    }

    #[test]
    fn replacing_a_json_read_requires_a_counted_element() {
        let b = Budget::new(Limits::default());
        let part = Document {
            path: b.text("visual.json").unwrap(),
            json: Json {
                at: At::START,
                value: Value::Null,
            },
        };
        for counts in [
            Counts::default(),
            Counts {
                total: 1,
                ignored: 1,
                ..Counts::default()
            },
        ] {
            let mut coverage = Scan::default();
            let error = scan(&b, &mut coverage, &part, |d, node| {
                d.s.coverage.json = counts;
                d.recover_child(node, "/knownMember", |d| {
                    d.replace_read(node, "/knownMember", Use::Unhandled)
                })
            })
            .unwrap_err();
            assert_eq!(error.code(), codes::INTERNAL_ERROR);
            assert_eq!(error.location.unwrap().path, "/knownMember");
            assert_eq!(coverage.coverage.json, counts);
            assert!(coverage.diagnostics.is_empty());
        }
    }
}
