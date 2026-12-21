use serde::Serialize;

// Measured on 2026-12-21 across the six samples in
// corpus/power-bi/manifest.toml.
// 1,046,004 bytes, 32.1x for embedded literals and registered resources.
const PART_BYTES: u64 = 33_554_432;
// 2,598,096 bytes, 25.8x for reports with more pages and resources.
const TOTAL_BYTES: u64 = 67_108_864;
// 28,483,692 charged bytes, 37.7x for working and retained allocations.
const KEPT_BYTES: u64 = 1_073_741_824;
// 5,942,082 steps, 22.6x for more traversal, parsing and lookups.
const STEPS: u64 = 134_217_728;
// 607 directory entries, 27.0x for more visual folders and parts.
const ENTRIES: u64 = 16_384;
// 286 parts, 28.6x for more pages and visuals.
const PARTS: u64 = 8_192;
// 129 path bytes, 31.8x to allow for longer author-chosen names.
const PATH_BYTES: u64 = 4_096;
// 7 components in the report layout, 2.3x to leave room for nested resources.
const PATH_DEPTH: u64 = 16;
// 28,222 tokens, 37.2x for larger expressions and formatting objects.
const JSON_TOKENS: u64 = 1_048_576;
// 1,412 findings, 23.2x for projects with more findings.
const DIAGNOSTIC_DETAILS: u64 = 32_768;
// 29 levels, 4.4x for nested expressions; checked on a 1 MiB stack.
pub(crate) const JSON_DEPTH: u64 = 128;
// 460 syntax units per file, 35.6x for larger declarations.
const TMDL_TOKENS: u64 = 16_384;
// 6 levels, 21.3x for deeper model definitions.
const TMDL_DEPTH: u64 = 128;
// 31,304 physical lines, 33.5x for larger TMDL parts.
const TMDL_LINES: u64 = 1_048_576;
// 817,952 source bytes, 20.5x for larger expression bodies.
const TMDL_EXPRESSION_BYTES: u64 = 16_777_216;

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
    /// Declarations, properties, references, description blocks and attached expressions
    /// per TMDL file.
    pub max_tmdl_tokens: u64,
    /// Nesting of TMDL syntax rows, including the root.
    pub max_tmdl_depth: u64,
    /// Physical lines in one TMDL file, including blank and expression lines.
    pub max_tmdl_lines: u64,
    /// Source bytes in one TMDL expression body, before de-indenting or normalizing newlines.
    pub max_tmdl_expression_bytes: u64,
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
            max_tmdl_tokens: TMDL_TOKENS,
            max_tmdl_depth: TMDL_DEPTH,
            max_tmdl_lines: TMDL_LINES,
            max_tmdl_expression_bytes: TMDL_EXPRESSION_BYTES,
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
    /// TMDL declarations, properties, references, description blocks and attached expressions.
    TmdlTokens,
    /// TMDL nesting depth.
    TmdlDepth,
    /// Physical lines in a TMDL file.
    TmdlLines,
    /// Source bytes in a TMDL expression body.
    TmdlExpressionBytes,
}

/// The exhausted limit and its configured value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Limit {
    /// The exhausted bound.
    pub bound: Bound,
    /// The allowed value.
    pub max: u64,
}
