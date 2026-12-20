use std::collections::hash_map::Entry;

use super::{PathId, XmlScan};
use crate::model::XmlCoverage;
use crate::working::HashMap;
use rfm_bounded::budget::{Budget, Kept, Spent};

impl XmlScan {
    #[expect(clippy::disallowed_types, reason = "charged shared XML coverage rows")]
    pub(crate) fn finish(mut self, budget: &Budget) -> Result<XmlCoverage, Spent> {
        use rfm_ir::coverage::{
            GenericPath, IgnoredAttribute, IgnoredPath, UnhandledAttribute, UnhandledElement,
        };

        let mut rendered = HashMap::new();
        let mut path = |id: PathId| {
            let text = match rendered.entry(id) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    budget.record::<(PathId, Kept)>()?;
                    let segment = &self.paths.segments[id.0];
                    budget.step(3 * (segment.depth as u64 + 1))?;
                    entry.insert(budget.keep_with(segment.len, || self.paths.render(id).into())?)
                }
            };
            Ok::<_, Spent>(budget.keep(text)?.as_str().to_owned())
        };
        let coverage = &mut self.result.coverage;
        for ((id, reason), count) in self.ignored {
            budget.step(1)?;
            budget.record::<IgnoredPath>()?;
            coverage.ignored.push(IgnoredPath {
                rule: path(id)?,
                reason: budget.keep(reason)?.as_str().to_owned(),
                occurrences: count.occurrences,
                elements: count.elements,
            });
        }
        budget.sorting(
            coverage
                .ignored
                .iter()
                .map(|row| row.rule.len() + row.reason.len()),
        )?;
        coverage
            .ignored
            .sort_unstable_by(|a, b| (&a.rule, &a.reason).cmp(&(&b.rule, &b.reason)));
        for (id, count) in self.generic {
            budget.step(1)?;
            budget.record::<GenericPath>()?;
            coverage.generic_elements.push(GenericPath {
                path: path(id)?,
                occurrences: count.occurrences,
                elements: count.elements,
            });
        }
        budget.sorting(coverage.generic_elements.iter().map(|row| row.path.len()))?;
        coverage
            .generic_elements
            .sort_unstable_by(|a, b| a.path.cmp(&b.path));
        for (id, count) in self.unhandled {
            budget.step(1)?;
            budget.record::<UnhandledElement>()?;
            coverage.unhandled_elements.push(UnhandledElement {
                path: path(id)?,
                occurrences: count.occurrences,
                elements: count.elements,
            });
        }
        budget.sorting(coverage.unhandled_elements.iter().map(|row| row.path.len()))?;
        coverage
            .unhandled_elements
            .sort_unstable_by(|a, b| a.path.cmp(&b.path));
        for ((id, name), (reason, occurrences)) in self.ignored_attributes {
            budget.step(1)?;
            budget.record::<IgnoredAttribute>()?;
            coverage.ignored_attributes.push(IgnoredAttribute {
                path: path(id)?,
                attribute: budget.keep(self.paths.name(name))?.as_str().to_owned(),
                reason: budget.keep(reason)?.as_str().to_owned(),
                occurrences,
            });
        }
        budget.sorting(
            coverage
                .ignored_attributes
                .iter()
                .map(|row| row.path.len() + row.attribute.len()),
        )?;
        coverage
            .ignored_attributes
            .sort_unstable_by(|a, b| (&a.path, &a.attribute).cmp(&(&b.path, &b.attribute)));
        for ((id, name), occurrences) in self.unhandled_attributes {
            budget.step(1)?;
            budget.record::<UnhandledAttribute>()?;
            coverage.unhandled_attributes.push(UnhandledAttribute {
                path: path(id)?,
                attribute: budget.keep(self.paths.name(name))?.as_str().to_owned(),
                occurrences,
            });
        }
        budget.sorting(
            coverage
                .unhandled_attributes
                .iter()
                .map(|row| row.path.len() + row.attribute.len()),
        )?;
        coverage
            .unhandled_attributes
            .sort_unstable_by(|a, b| (&a.path, &a.attribute).cmp(&(&b.path, &b.attribute)));
        Ok(self.result)
    }
}
