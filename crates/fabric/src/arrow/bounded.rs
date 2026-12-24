//! Opt-in Arrow decode limits; the budget is inactive without a deadline.

use std::time::Instant;

use super::{ArrowError, ArrowTable, malformed};
use crate::http::Clock;

pub(crate) const BODY: usize = 16 * 1024 * 1024;
const ALLOCATION: usize = 64 * 1024 * 1024;
const STREAMS: usize = 2;
const BATCHES: usize = 256;
const ROWS: usize = 10_000;
const COLUMNS: usize = 128;
const CELLS: usize = 500_000;

pub(super) struct Budget<'a> {
    time: Option<(&'a dyn Clock, Instant)>,
    bytes: usize,
    batches: usize,
    cells: usize,
}

impl<'a> Budget<'a> {
    pub(super) fn new(time: Option<(&'a dyn Clock, Instant)>) -> Self {
        Self {
            time,
            bytes: 0,
            batches: 0,
            cells: 0,
        }
    }

    pub(super) fn strict(&self) -> bool {
        self.time.is_some()
    }

    pub(super) fn tick(&self) -> Result<(), ArrowError> {
        if self
            .time
            .is_some_and(|(clock, deadline)| clock.now() >= deadline)
        {
            return Err(malformed("the decoding deadline elapsed"));
        }
        Ok(())
    }

    pub(super) fn stream(&self, n: usize) -> Result<(), ArrowError> {
        self.limit(n, STREAMS, "too many streams")
    }

    pub(super) fn columns(&self, n: usize) -> Result<(), ArrowError> {
        self.limit(n, COLUMNS, "too many columns")
    }

    pub(super) fn batch(&mut self, n: usize, total: usize, cols: usize) -> Result<(), ArrowError> {
        if self.strict() {
            self.batches += 1;
            self.limit(self.batches, BATCHES, "too many batches")?;
            self.limit(total, ROWS, "too many rows or dictionary entries")?;
            let cells = n
                .checked_mul(cols)
                .ok_or_else(|| malformed("cell count overflow"))?;
            // The row, column and batch caps bound the sum even before the cell check.
            self.cells += cells;
            self.limit(self.cells, CELLS, "too many cells")?;
            // Column and row vectors, dictionary copies, growth and the typed projection.
            self.charge(cells, 96)?;
            self.charge(n, 96)?;
        }
        Ok(())
    }

    pub(super) fn charge(&mut self, n: usize, size: usize) -> Result<(), ArrowError> {
        if self.strict() {
            self.bytes = n
                .checked_mul(size)
                .and_then(|b| self.bytes.checked_add(b))
                .ok_or_else(|| malformed("allocation size overflow"))?;
            self.limit(
                self.bytes,
                ALLOCATION,
                "too many inflated or allocated bytes",
            )?;
        }
        Ok(())
    }

    fn limit(&self, n: usize, cap: usize, reason: &str) -> Result<(), ArrowError> {
        if self.strict() && n > cap {
            Err(malformed(reason))
        } else {
            Ok(())
        }
    }
}

/// One complete result of the bounded decoder, including Date32 column positions.
#[derive(Debug)]
pub struct BoundedTable {
    /// Arrow schema and rows, without positional renaming.
    pub table: ArrowTable,
    /// One flag per field: Arrow Date32, as distinct from Date64 and Timestamp wall-clock values.
    pub date32_columns: Vec<bool>,
}

#[cfg(test)]
mod readiness_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeClock;
    use std::time::Duration;

    #[test]
    fn limits_are_inclusive_except_the_deadline() {
        let clock = FakeClock::new();
        let budget = || Budget::new(Some((&clock, clock.now() + Duration::from_secs(1))));
        for delta in [-1, 0, 1] {
            let ok = delta <= 0;
            let at = |n: usize| n.checked_add_signed(delta).unwrap();
            assert_eq!(budget().stream(at(STREAMS)).is_ok(), ok);
            assert_eq!(budget().columns(at(COLUMNS)).is_ok(), ok);
            assert_eq!(budget().batch(1, at(ROWS), 1).is_ok(), ok);
            assert_eq!(budget().charge(at(ALLOCATION), 1).is_ok(), ok);
            let mut cells = budget();
            cells.cells = at(CELLS) - 1;
            assert_eq!(cells.batch(1, 1, 1).is_ok(), ok);
            let mut batches = budget();
            batches.batches = at(BATCHES) - 1;
            assert_eq!(batches.batch(0, 0, 1).is_ok(), ok);
        }
        let budget = budget();
        clock.sleep(Duration::from_millis(999));
        assert!(budget.tick().is_ok());
        clock.sleep(Duration::from_millis(1));
        assert!(budget.tick().is_err());
        clock.sleep(Duration::from_millis(1));
        assert!(budget.tick().is_err());
    }
}
