//! Offline reader for Power BI projects. Inspect a selected report and its local
//! TMDL model without a service, executable, or schema lookup.

#![deny(clippy::disallowed_types, clippy::disallowed_methods)]

mod budget;
mod dax_token;
mod decode;
mod error;
mod facts;
mod json;
mod limits;
mod model;
mod order;
mod predicate;
mod project;
mod query;
mod read;
mod report_json;
mod slicer;
mod tmdl;
mod visual;

pub mod codes;
pub mod comparison;
pub mod inventory;
pub mod produce;
pub mod revision;

pub use budget::{Boxed, List, Text};
pub use error::Error;
pub use limits::{Bound, Limit, Limits};
pub use project::{ContentKey, Entry, ModelBinding, Project, open, open_with};
pub use read::{open_inventory, open_inventory_with};
