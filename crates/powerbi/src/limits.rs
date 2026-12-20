use serde::Serialize;

// Measured on 2026-12-20 across the 38 projects of the six samples in
// corpus/power-bi/manifest.toml.
// 1,046,004 bytes, 32.1x for embedded literals and registered resources.
const PART_BYTES: u64 = 33_554_432;
// 2,253,334 bytes, 29.8x for reports with more pages and resources.
const TOTAL_BYTES: u64 = 67_108_864;
// 25,303,467 charged bytes, 21.2x for working and retained allocations.
const KEPT_BYTES: u64 = 536_870_912;
// 4,815,355 steps, 27.9x for more traversal, parsing and lookups.
const STEPS: u64 = 134_217_728;
// 547 directory entries, 30.0x for more visual folders and parts.
const ENTRIES: u64 = 16_384;
// 300 parts, 27.3x for more pages and visuals.
const PARTS: u64 = 8_192;
// 160 path bytes, 25.6x to allow for longer author-chosen names.
const PATH_BYTES: u64 = 4_096;
// 7 components in the report layout, 2.3x to leave room for nested resources.
const PATH_DEPTH: u64 = 16;
// 28,222 tokens, 37.2x for larger expressions and formatting objects.
const JSON_TOKENS: u64 = 1_048_576;
// 930 retained details, 35.2x for projects with more findings.
const DIAGNOSTIC_DETAILS: u64 = 32_768;
// 28 levels, 4.6x for nested expressions; checked on a 1 MiB stack.
pub(crate) const JSON_DEPTH: u64 = 128;

/// Configurable bounds for this reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes read from one part.
    pub max_part_bytes: u64,
    /// Bytes read from the selected project parts together.
    pub max_total_bytes: u64,
    /// Cumulative allocation charge for working and retained storage.
    pub max_kept_bytes: u64,
    /// Cumulative work charge.
    pub max_steps: u64,
    /// Directory entries visited, including ones not selected.
    pub max_entries: u64,
    /// Input parts opened.
    pub max_parts: u64,
    /// Bytes in a project-relative path.
    pub max_path_bytes: u64,
    /// Components in a project-relative path.
    pub max_path_depth: u64,
    /// JSON values and member names in one file.
    pub max_json_tokens: u64,
    /// Nesting of JSON values, at most 128.
    pub max_json_depth: u64,
    /// Maximum ordinary diagnostic details. First refusals are kept within the budget.
    pub max_diagnostic_details: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_part_bytes: PART_BYTES,
            max_total_bytes: TOTAL_BYTES,
            max_kept_bytes: KEPT_BYTES,
            max_steps: STEPS,
            max_entries: ENTRIES,
            max_parts: PARTS,
            max_path_bytes: PATH_BYTES,
            max_path_depth: PATH_DEPTH,
            max_json_tokens: JSON_TOKENS,
            max_json_depth: JSON_DEPTH,
            max_diagnostic_details: DIAGNOSTIC_DETAILS,
        }
    }
}

/// A named resource bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum Bound {
    /// One file's contents.
    PartBytes,
    /// All files' contents.
    TotalBytes,
    /// Retention and working storage.
    KeptBytes,
    /// Traversal, parsing and lookup work.
    Steps,
    /// Directory entries.
    Entries,
    /// Opened files.
    Parts,
    /// Path length in bytes.
    PathBytes,
    /// Path component count.
    PathDepth,
    /// JSON values and member names.
    JsonTokens,
    /// JSON nesting depth.
    JsonDepth,
}

/// The exhausted limit and its configured value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Limit {
    /// The exhausted bound.
    pub bound: Bound,
    /// The allowed value.
    pub max: u64,
}
