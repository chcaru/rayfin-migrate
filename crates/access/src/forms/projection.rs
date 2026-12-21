use rfm_bounded::budget::{Budget, Spent};
use rfm_ir::names::{Namespace, RESERVED};

use crate::resources::case_key;
use crate::working::String;

pub(super) fn folded(budget: &Budget, name: &str) -> Result<String, Spent> {
    budget.work(name.len())?;
    Ok(case_key(name))
}

pub(super) fn same(budget: &Budget, left: &str, right: &str) -> Option<bool> {
    Some(folded(budget, left).ok()? == folded(budget, right).ok()?)
}

pub(super) fn find<'a, T>(
    budget: &Budget,
    items: impl IntoIterator<Item = &'a T>,
    wanted: &str,
    name: impl Fn(&T) -> &str,
) -> Option<&'a T> {
    let wanted = folded(budget, wanted).ok()?;
    for item in items {
        budget.step(1).ok()?;
        if folded(budget, name(item)).ok()? == wanted {
            return Some(item);
        }
    }
    None
}

pub(super) fn name_bound(name: &str) -> usize {
    name.len().saturating_mul(2).saturating_add(32)
}

pub(super) fn derived(
    budget: &Budget,
    name: &str,
    build: impl FnOnce() -> String,
) -> Result<String, Spent> {
    budget.step(name.len() as u64)?;
    budget.charge_text(name_bound(name))?;
    Ok(build())
}

pub(super) struct Names {
    inner: Namespace,
    taken: usize,
}

impl Names {
    pub(super) fn new(budget: &Budget, reserved: bool) -> Result<Self, Spent> {
        let taken = if reserved { RESERVED.len() } else { 0 };
        budget.output_records::<String>(taken)?;
        if reserved {
            for name in RESERVED {
                budget.charge_text(name.len())?;
            }
        }
        Ok(Self {
            inner: if reserved {
                Namespace::new()
            } else {
                Namespace::open()
            },
            taken,
        })
    }

    pub(super) fn claim(
        &mut self,
        budget: &Budget,
        name: &str,
        suffix: &str,
        separator: &str,
    ) -> Result<String, Spent> {
        let width = name
            .len()
            .saturating_add(suffix.len())
            .saturating_add(separator.len() + 10);
        // Each failed candidate is already taken, and each probes the namespace at most once.
        let levels = self.taken.checked_ilog2().map_or(0, |height| height + 1);
        let comparisons = self.taken.min(16 * levels as usize);
        budget.repeated_work(
            self.taken.saturating_add(2).saturating_mul(comparisons + 1),
            width,
        )?;
        budget.charge_text(width)?;
        budget.charge_text(width)?;
        budget.output_records::<String>(1)?;
        self.taken += 1;
        Ok(self.inner.claim(name, suffix, separator))
    }
}
