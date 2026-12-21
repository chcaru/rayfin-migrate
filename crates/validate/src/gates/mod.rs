//! The validation gates: checks that decide whether a migrated app reproduces the source.
//!
//! Each gate compares one aspect of the migrated app against the oracle (see
//! `docs/validation.md`) and reports a [`rfm_ir::gates::GateOutcome`] with a precise diagnosis.
//! The report types live in [`rfm_ir::gates`] so that the CLI, the scorecard and other tools
//! share them.
//!
//! - [`evidence`]: comparisons of what the app renders against Tableau's rendered evidence (text
//!   styles, legends, controls, tooltips, mark colours) and the reviewers' similarity score. Not
//!   wired into a gate yet.
//! - [`forms`]: text (G2), bindings (G4a), and layout (G4b) against an independent form reference.
//! - [`g1`]: values. The candidate's rows equal Tableau's summary data as a multiset.
//! - [`g2`]: formats. The app's format for each field writes every cell of Tableau's summary data
//!   as Tableau wrote it.
//! - [`g3`]: G1 after an interaction. The app driven into each captured scenario through its own
//!   state, on what it sent: the planner's text, Tableau's rows, and nothing from sheets that do
//!   not read a changed input.
//! - [`g4`]: render and layout (G4b) and bindings (G4a) of a generated app, rendered in a
//!   headless browser in fixture mode, or in live mode against the deployed model (with the
//!   live-data check of each query's fields).
//! - [`g5`]: speed. Navigation to all visuals drawn, cold and warm, against Tableau's time.
//! - [`modules`]: conformance in the app gates. The app's own query modules, rendered by the
//!   library in every conformance state, answer as the plan's modules.
//! - [`g6`]: code health of a generated app. It type-checks, lints, is formatted, passes its tests
//!   and builds, with no error or warning.

pub mod evidence;
pub mod forms;
pub mod g1;
pub mod g2;
pub mod g3;
pub mod g4;
pub mod g5;
pub mod g6;
pub mod modules;
pub mod toolchain;
