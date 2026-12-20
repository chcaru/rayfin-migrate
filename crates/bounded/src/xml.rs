//! Preflight and charge work before parsing decoded XML.

use roxmltree::{Document, ParsingOptions};

use crate::budget::{Budget, Spent};

mod guard;
pub use guard::{XmlCounts, XmlLimits, XmlRefusal, check};

/// Readers use the XML parser through this public re-export.
pub use roxmltree;

/// A refusal or syntax error while reading XML.
#[derive(Debug)]
pub enum XmlError {
    /// The lexical pass exceeded a limit.
    Preflight(XmlRefusal),
    /// The parser's estimated work exceeded the available budget.
    Budget(Spent),
    /// The parser would build more nodes than allowed.
    NodeLimit,
    /// Malformed XML, located without retaining any input text.
    Malformed {
        /// The byte offset in the decoded UTF-8 text.
        offset: u64,
        /// The one-based line.
        row: u32,
        /// The one-based column.
        col: u32,
    },
}

/// Checks the XML limits and charges parser work before building the tree.
///
/// # Errors
///
/// Returns the first preflight refusal, an exhausted budget, a node-limit
/// refusal, or a syntax error with its position.
pub fn parse<'a>(
    text: &'a str,
    limits: &XmlLimits,
    budget: &Budget,
) -> Result<roxmltree::Document<'a>, XmlError> {
    let counts = check(text, limits).map_err(XmlError::Preflight)?;
    budget
        .step(counts.parser_steps())
        .map_err(XmlError::Budget)?;
    // roxmltree reads the decoded UTF-8 string and accepts an encoding declaration unchanged.
    Document::parse_with_options(text, options(limits.nodes)).map_err(|error| {
        if matches!(error, roxmltree::Error::NodesLimitReached) {
            return XmlError::NodeLimit;
        }
        let pos = error.pos();
        let start = if pos.row <= 1 {
            0
        } else {
            text.match_indices('\n')
                .nth((pos.row - 2) as usize)
                .map_or(text.len(), |(offset, _)| offset + 1)
        };
        let line = text
            .get(start..)
            .and_then(|rest| rest.split('\n').next())
            .unwrap_or_default();
        let column = line
            .char_indices()
            .nth(pos.col.saturating_sub(1) as usize)
            .map_or(line.len(), |(offset, _)| offset);
        let at = (start + column) as u64;
        XmlError::Malformed {
            offset: at,
            row: pos.row,
            col: pos.col,
        }
    })
}

fn options<'input>(nodes_limit: u32) -> ParsingOptions<'input> {
    ParsingOptions {
        allow_dtd: false,
        nodes_limit,
        ..ParsingOptions::default()
    }
}
