//! A package-wide limit on retained text, records and work. Text occupies at most
//! `max_kept_bytes`; records occupy at most `max_kept_bytes / 64 * MAX_RECORD_BYTES`,
//! up to twice that while a list grows. With 64 MiB and 256-byte records that is
//! 256 MiB of records before growth, apart from allocator and map-node overhead.

use std::borrow::Borrow;
use std::cell::Cell;
use std::collections::btree_map::Entry;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use serde::{Serialize, Serializer};

use crate::working::{BTreeMap, Vec};

const TEXT_OVERHEAD: u64 = 32;
const RECORD_CHARGE: u64 = 64;
// Control is the largest retained element at 224 bytes on the measured target.
const MAX_RECORD_BYTES: usize = 256;
/// The serializer tag for charged text.
#[doc(hidden)]
pub const TEXT_TAG: &str = "$bounded::Kept";

/// How much of the retention and work limits a read used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BudgetUsed {
    /// Bytes charged for retained text, records and working state.
    pub bytes: u64,
    /// Steps charged for work, including retention.
    pub steps: u64,
}

/// The exhausted package-wide counter and its configured limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Spent {
    /// The package would keep too much text or too many records.
    #[error("keeps more than {limit} bytes")]
    Bytes {
        /// The configured byte limit.
        limit: u64,
    },
    /// The package would take too many steps to read.
    #[error("needs more than {limit} steps")]
    Steps {
        /// The configured step limit.
        limit: u64,
    },
}

/// The retained-byte and work-step limits for a single file read.
#[must_use]
pub struct Budget {
    limit: BudgetUsed,
    left: Cell<BudgetUsed>,
    spent: Cell<Option<Spent>>,
}

impl Budget {
    /// Starts a read with the given byte and step limits.
    pub const fn new(bytes: u64, steps: u64) -> Self {
        let limit = BudgetUsed { bytes, steps };
        Self {
            limit,
            left: Cell::new(limit),
            spent: Cell::new(None),
        }
    }

    /// Returns the bytes and steps charged so far.
    pub fn used(&self) -> BudgetUsed {
        let left = self.left.get();
        BudgetUsed {
            bytes: self.limit.bytes - left.bytes,
            steps: self.limit.steps - left.steps,
        }
    }

    /// Returns the first exhausted limit, including one from a discarded operation.
    pub fn check(&self) -> Result<(), Spent> {
        self.spent.get().map_or(Ok(()), Err)
    }

    /// Charges bytes against the retention limit.
    pub fn charge(&self, bytes: u64) -> Result<(), Spent> {
        self.take(bytes, 0)
    }

    /// Charges steps against the work limit.
    pub fn step(&self, steps: u64) -> Result<(), Spent> {
        self.take(0, steps)
    }

    /// Charges a work step for each started block of 64 bytes.
    pub fn work(&self, len: usize) -> Result<(), Spent> {
        self.step((len as u64).div_ceil(64))
    }

    /// Charges the work for each of `count` inputs of length `len`.
    pub fn repeated_work(&self, count: usize, len: usize) -> Result<(), Spent> {
        self.step((count as u64).saturating_mul((len as u64).div_ceil(64)))
    }

    /// Charges work for a B-tree probe at the given entry count and key width.
    pub fn ordered_probe(&self, entries: usize, width: usize) -> Result<(), Spent> {
        // A B-tree branches at least two ways below each internal node. Allow
        // sixteen comparisons at each level (std's nodes hold eleven keys).
        let levels = entries.checked_ilog2().map_or(0, |height| height + 1);
        self.repeated_work(entries.min(16 * levels as usize), width)
    }

    /// Charges a step for each item visited.
    pub fn visits<I: IntoIterator>(
        &self,
        items: I,
    ) -> impl Iterator<Item = Result<I::Item, Spent>> {
        items.into_iter().map(|item| {
            self.step(1)?;
            Ok(item)
        })
    }

    /// Charges work for sorting keys of the given widths.
    pub fn sorting(&self, widths: impl ExactSizeIterator<Item = usize>) -> Result<(), Spent> {
        let count = widths.len();
        if count < 2 {
            return Ok(());
        }
        let mut widest = 0;
        for width in self.visits(widths) {
            widest = widest.max(width?);
        }
        // Library sorts take O(n log n) comparisons. Charge four passes per
        // level, with the widest key for every comparison, before sorting.
        let comparisons = count
            .saturating_mul((count - 1).ilog2() as usize + 1)
            .saturating_mul(4);
        self.step(comparisons as u64)?;
        self.repeated_work(comparisons, widest)
    }

    /// Charges and retains a copy of the text.
    pub fn keep(&self, text: &str) -> Result<Kept, Spent> {
        self.keep_with(text.len(), || Arc::from(text))
    }

    /// Charges the estimated text length before building it, then charges any excess.
    pub fn keep_with(&self, len: usize, build: impl FnOnce() -> Arc<str>) -> Result<Kept, Spent> {
        self.charge_text(len)?;
        let text = build();
        if text.len() > len {
            self.charge((text.len() - len) as u64)?;
            self.step((text.len() as u64).div_ceil(64) - (len as u64).div_ceil(64))?;
        }
        Ok(Kept(text))
    }

    /// Charges text bytes, fixed storage overhead, and work steps.
    pub fn charge_text(&self, len: usize) -> Result<(), Spent> {
        self.charge((len as u64).saturating_add(TEXT_OVERHEAD))?;
        self.step(1)?;
        self.work(len)
    }

    /// Charges one retained record, asserting that its type fits the record size cap.
    pub fn record<T>(&self) -> Result<(), Spent> {
        const { assert!(size_of::<T>() <= MAX_RECORD_BYTES) };
        self.take(RECORD_CHARGE, 1)
    }

    /// Charges for a batch of retained output records.
    pub fn output_records<T>(&self, count: usize) -> Result<(), Spent> {
        let count = count as u64;
        self.take(
            count.saturating_mul((size_of::<T>() as u64).max(RECORD_CHARGE)),
            count,
        )
    }

    /// Charges before making an owned copy of text for an output type.
    pub fn own(&self, text: &str) -> Result<crate::working::String, Spent> {
        self.charge_text(text.len())?;
        Ok(text.to_owned())
    }

    /// Charges a record before appending it to the list.
    pub fn push<T>(&self, list: &mut KeptList<T>, value: T) -> Result<(), Spent> {
        self.record::<T>()?;
        list.0.push(value);
        Ok(())
    }

    /// Charges a key-value record before inserting or replacing it in the map.
    pub fn insert<K: Ord, V>(
        &self,
        map: &mut KeptMap<K, V>,
        key: K,
        value: V,
    ) -> Result<(), Spent> {
        self.record::<(K, V)>()?;
        map.0.insert(key, value);
        Ok(())
    }

    /// Borrows the entry, charging a record before inserting a missing key.
    pub fn entry<'a, K: Ord, V: Default>(
        &self,
        map: &'a mut BTreeMap<K, V>,
        key: K,
    ) -> Result<&'a mut V, Spent> {
        Ok(match map.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                self.record::<(K, V)>()?;
                entry.insert(V::default())
            }
        })
    }

    fn take(&self, bytes: u64, steps: u64) -> Result<(), Spent> {
        if let Some(error) = self.spent.get() {
            return Err(error);
        }
        let left = self.left.get();
        let error = if bytes > left.bytes {
            Spent::Bytes {
                limit: self.limit.bytes,
            }
        } else if steps > left.steps {
            Spent::Steps {
                limit: self.limit.steps,
            }
        } else {
            self.left.set(BudgetUsed {
                bytes: left.bytes - bytes,
                steps: left.steps - steps,
            });
            return Ok(());
        };
        self.spent.set(Some(error));
        Err(error)
    }
}

/// A retained string. Clones share the storage charged at construction.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Kept(Arc<str>);

impl Kept {
    /// Keeps text written in the source without charging a file budget.
    pub fn fixed(text: &'static str) -> Self {
        Self(Arc::from(text))
    }

    /// The retained text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self
    }

    /// Whether the retained text is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Deref for Kept {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for Kept {
    fn as_ref(&self) -> &str {
        self
    }
}

impl Borrow<str> for Kept {
    fn borrow(&self) -> &str {
        self
    }
}

impl PartialEq<&str> for Kept {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl Serialize for Kept {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct(TEXT_TAG, self.as_str())
    }
}

/// A list whose entries were charged to the package budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptList<T>(Vec<T>);

impl<T> KeptList<T> {
    /// The list as a slice.
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    /// Whether there are no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<T> Default for KeptList<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Deref for KeptList<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T> DerefMut for KeptList<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.0
    }
}

impl<'a, T> IntoIterator for &'a KeptList<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: Serialize> Serialize for KeptList<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct("$bounded::KeptList", &self.0)
    }
}

/// A map whose entries were charged to the package budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptMap<K, V>(BTreeMap<K, V>);

impl<K: Ord, V> KeptMap<K, V> {
    /// Mutably borrows an existing value without inserting a record.
    pub fn get_mut<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        self.0.get_mut(key)
    }
}

impl<K, V> Default for KeptMap<K, V> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<K, V> Deref for KeptMap<K, V> {
    type Target = BTreeMap<K, V>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<K: Ord + Serialize, V: Serialize> Serialize for KeptMap<K, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct("$bounded::KeptMap", &self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_text_and_record_spend_the_exact_limit_and_a_refusal_sticks() {
        let text = "x".repeat(65);
        let budget = Budget::new(65 + 32 + 64, 4);
        let mut list = KeptList::default();
        budget.push(&mut list, budget.keep(&text).unwrap()).unwrap();
        assert_eq!(list[0].as_str(), text);
        assert_eq!(budget.used(), budget.limit);
        assert_eq!(budget.step(1), Err(Spent::Steps { limit: 4 }));
        assert_eq!(budget.charge(1), Err(Spent::Steps { limit: 4 }));
    }
}
