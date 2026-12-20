//! Counts of the expensive steps of checking a plan's modules by state, on the calling
//! thread: so that a test can bound the work of a check by a count, not by a wall-clock time.
//! Planning a portfolio checks every module of every workbook on each regeneration, so this
//! work is a product number.

use std::cell::Cell;

/// The counts since the last [`reset`] on this thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Work {
    /// Copies of the model put in a state ([`crate::template::in_state`]).
    pub states_entered: u64,
    /// Restorations of a plan's designs, as the planner holds them while planning.
    pub designs_restored: u64,
    /// Worksheets planned again in a state against a plan's designs.
    pub sheets_replanned: u64,
    /// Filters asked which input sets them (`crate::planner::filter_input`): each answer
    /// looks through the filters of the model for the filter's group.
    pub filters_tested: u64,
    /// Passes over every filter of the model to find a filter group's members or its control
    /// (`crate::planner::controlled`, `crate::planner::group_disagrees`).
    pub filter_scans: u64,
    /// A request's statements planned in a state ([`crate::requests::request_conformance`]):
    /// a statement that several requests issue in one state is planned once.
    pub statements_planned: u64,
    /// Fused queries' planners made, each building its module to read its bounds
    /// ([`crate::FusedUnder`]).
    pub fused_planners: u64,
    /// Fields lowered to decide the names of derived columns (`crate::planner` `naming`):
    /// once per settings, or per state for a field that reads a parameter.
    pub namings: u64,
}

thread_local! {
    static WORK: Cell<Work> = const { Cell::new(Work { states_entered: 0, designs_restored: 0, sheets_replanned: 0, filters_tested: 0, filter_scans: 0, statements_planned: 0, fused_planners: 0, namings: 0 }) };
}

/// The counts on this thread since the last [`reset`].
#[must_use]
pub fn get() -> Work {
    WORK.with(Cell::get)
}

/// Sets this thread's counts to zero.
pub fn reset() {
    WORK.with(|w| w.set(Work::default()));
}

pub(crate) fn count(f: impl FnOnce(&mut Work)) {
    WORK.with(|w| {
        let mut work = w.get();
        f(&mut work);
        w.set(work);
    });
}
