//! The planner: from the semantic IR and the staged names to the data plan
//! ([`rfm_ir::plan::DataPlan`]), and from the plan to Spark SQL and DAX.
//!
//! - [`plan`] builds the physical design of each data source (copied and derived model
//!   columns) and one query plan per visible worksheet, or the typed reasons why a worksheet
//!   cannot be planned yet.
//! - [`sql`] emits the Spark SQL that writes the model tables (the derive step).
//! - [`dax`] emits one DAX query per planned worksheet.
//! - [`functions`] is the single table of function mappings both emitters follow.
//! - [`blockers`] is the registry of constructs the planner does not support yet: the stable
//!   names `migrate plan` reports, and where support for each would be implemented.
//! - [`codes`] lists the planner's diagnostic codes (`PLN`).
//! - [`template`] reads a worksheet's query module by state: the variant that serves a state,
//!   its query, and the states a module is checked under.
//! - [`requests`] combines a dashboard's queries into the statements of as few requests as
//!   their definitions allow, and reads a request by state.
//! - [`domains`] checks each filter control's domain module against the planner, state by
//!   state.
//!
//! The planner follows the order of operations of the architecture document, section 6.
//! Nothing in it depends on a particular workbook.

pub mod blockers;
pub mod codes;
pub mod conformance;
mod dateparse;
pub mod dax;
pub mod domains;
mod expr;
mod fiscal;
pub mod functions;
mod literal;
pub mod names;
mod planner;
pub mod remainder;
pub mod requests;
pub mod sql;
pub mod template;
pub mod tooltips;
#[doc(hidden)]
pub mod work;

pub use names::{NameMap, StagedColumn, StagedTable};
pub use planner::{
    Clock, Deviation, Driver, Experiments, FinishingColumns, FusedUnder, GroupingLimits, KeyValues,
    NoFilterInput, PlanOptions, Planning, RelationshipKeyValues, UNSERVED_ACTION_INPUT, Zone,
    add_finishing_jointly, fused_under, is_unserved_action_input, measure_names_driver,
    no_filter_input, parameter_input, plan, plan_under, plan_with, plan_without_modules,
    relationship_key_values, sharing_names, total_under, unfuse, unserved_action_input,
    with_action_filters,
};
