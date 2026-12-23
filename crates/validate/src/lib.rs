//! Oracle capture harness and validation gates.
//!
//! The [`oracle`] module drives the source tool to capture its own rendering of a view (the
//! "oracle": values, formatted strings, layout and timings, in the format defined in
//! [`rfm_ir::oracle`]). The [`gates`] module holds the pass/fail gates that compare the migrated
//! app against those captures.

pub mod gates;
pub mod oracle;
pub mod reference;
