//! The inventory a portfolio is organized from (`rayfin-migrate fleet organize`, architecture
//! section 12): which workbooks there are, where their files are, and what the source knows
//! about each beyond the file (owner, project, published view, usage).
//!
//! Two sources write one format, so that one `organize` reads both: a directory of workbook files
//! (an inventory is made from the files when the directory has none) and the crawl of a Tableau
//! site through its REST API, which downloads each workbook into the portfolio's directory, writes
//! the inventory there, and records what only the site knows. Every field but the file is optional: a directory knows none of them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Version of the inventory format.
pub const INVENTORY_VERSION: u32 = 1;

/// The inventory's file name, in the directory that holds the workbooks.
pub const INVENTORY_FILE: &str = "inventory.json";

/// The workbooks of a portfolio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    /// The format's version, [`INVENTORY_VERSION`].
    pub version: u32,
    /// Where the workbooks came from.
    pub origin: Origin,
    /// When the inventory was taken (RFC 3339), when known: the reference for usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_at: Option<String>,
    /// The workbooks, in a stable order (by `id`).
    pub workbooks: Vec<InventoryWorkbook>,
    /// The site's published data sources, when the origin is a site.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_sources: Vec<PublishedDataSource>,
}

/// Where an inventory's workbooks came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Origin {
    /// Files in a directory.
    Directory {
        /// How the files were gathered, in a person's words (`a download of public workbooks`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        method: Option<String>,
    },
    /// A crawl of a Tableau site through its REST API.
    Site {
        /// The server's address.
        server: String,
        /// The site's content URL (empty for the default site).
        site: String,
    },
}

/// One workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InventoryWorkbook {
    /// Stable within the origin: the site's workbook id, or the file's path.
    pub id: String,
    /// The workbook file (`.twb` or `.twbx`), relative to the portfolio's directory (the one
    /// `fleet organize` is given, where a crawl writes its files), with `/`.
    pub file: String,
    /// The workbook's name on the site.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The project it is published in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Its owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The published view a run compares against (`https://…`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// When it was first published (RFC 3339 or a date).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
    /// When it was last updated (RFC 3339 or a date).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    /// How much it is used, when the site says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// The published data sources it connects to, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_sources: Vec<String>,
    /// The SHA-256 of the file's bytes, when the crawl recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_sha256: Option<String>,
}

/// How much a workbook is used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    /// Views of the workbook's views over `windowDays` (all time when absent).
    pub views: u64,
    /// The days the count covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_days: Option<u32>,
    /// When a view was last opened (RFC 3339 or a date).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_viewed: Option<String>,
}

/// A data source published on the site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublishedDataSource {
    /// Its name, as workbooks refer to it.
    pub name: String,
    /// The project it is published in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Whether the site marks it certified.
    #[serde(default)]
    pub certified: bool,
    /// Its downloaded file (`.tds` or `.tdsx`), relative to the portfolio's directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}
