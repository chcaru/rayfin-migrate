//! `rayfin-migrate inspect`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context as _, bail};
use serde::Serialize;

/// Arguments of `inspect`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Path of the workbook (.twb or .twbx; the format is detected from the content).
    pub workbook: PathBuf,
}

/// What `inspect` prints.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// File name, without any directory.
    file_name: String,
    /// Lowercase hexadecimal SHA-256 of the file.
    sha256: String,
    /// Digest of the entry names and contents, independent of archive metadata such as entry
    /// timestamps (see `rfm_tableau::content_sha256`). Equals `sha256` for a plain workbook.
    content_sha256: String,
    /// Whether the file is a packaged workbook (.twbx).
    packaged: bool,
    /// Size in bytes of the workbook XML as stored.
    twb_bytes: u64,
    /// Attributes of the root `<workbook>` element.
    workbook: RootAttributes,
    /// Packaged assets.
    assets: AssetSummary,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RootAttributes {
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_build: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AssetSummary {
    count: usize,
    /// Asset count per lowercase file extension; `""` for names without one.
    by_extension: BTreeMap<String, usize>,
}

/// Reads the workbook and summarizes it.
pub fn run(args: &Args) -> anyhow::Result<Report> {
    let workbook = rfm_tableau::open(&args.workbook)
        .with_context(|| format!("cannot read workbook {}", args.workbook.display()))?;

    let document = parse(
        &workbook.xml,
        rfm_tableau::ExtractOptions::default().max_nodes,
    )?;
    let root = document.root_element();
    if root.tag_name().name() != "workbook" {
        bail!(
            "the root element is <{}>, expected <workbook>",
            root.tag_name().name()
        );
    }

    let mut by_extension = BTreeMap::new();
    for asset in &workbook.assets {
        let extension = asset.extension().unwrap_or_default().to_ascii_lowercase();
        *by_extension.entry(extension).or_insert(0) += 1;
    }

    let file = std::fs::File::open(&args.workbook)
        .with_context(|| format!("cannot reopen {}", args.workbook.display()))?;
    let content_sha256 = rfm_tableau::content_sha256(
        std::io::BufReader::new(file),
        &workbook.source.file_name,
        &rfm_tableau::Limits::default(),
    )
    .context("cannot compute the content digest")?;

    Ok(Report {
        file_name: workbook.source.file_name,
        sha256: workbook.source.sha256,
        content_sha256,
        packaged: workbook.source.packaged,
        twb_bytes: workbook.source.twb_bytes,
        workbook: RootAttributes {
            version: root.attribute("version").map(str::to_owned),
            source_build: root.attribute("source-build").map(str::to_owned),
        },
        assets: AssetSummary {
            count: workbook.assets.len(),
            by_extension,
        },
    })
}

/// Parses the workbook XML under the limit on nodes that `extract` holds a workbook to, so that
/// a file one of the two refuses for its size is refused by the other, in the same words.
fn parse(xml: &str, max_nodes: u32) -> anyhow::Result<roxmltree::Document<'_>> {
    let options = roxmltree::ParsingOptions {
        nodes_limit: max_nodes,
        ..roxmltree::ParsingOptions::default()
    };
    roxmltree::Document::parse_with_options(xml, options).map_err(|error| match error {
        roxmltree::Error::NodesLimitReached => {
            rfm_tableau::ExtractError::TooManyNodes { limit: max_nodes }.into()
        }
        other => anyhow::Error::new(other).context("the workbook XML is not well-formed"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `extract` says of the same document under the same limit.
    fn extracted(xml: &str, max_nodes: u32) -> Result<(), String> {
        let raw = rfm_tableau::read(
            std::io::Cursor::new(xml.as_bytes()),
            "book.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        let options = rfm_tableau::ExtractOptions {
            max_nodes,
            ..rfm_tableau::ExtractOptions::default()
        };
        rfm_tableau::extract_with(&raw, &options)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    #[test]
    fn a_workbook_over_the_node_limit_is_refused_as_extract_refuses_it() {
        // Around the limit, one node at a time: `inspect` takes a document exactly when
        // `extract` does, and refuses it with the same words.
        let mut refused = 0;
        for elements in 40..=60 {
            let xml = format!("<workbook>{}</workbook>", "<a/>".repeat(elements));
            match (parse(&xml, 50), extracted(&xml, 50)) {
                (Ok(_), Ok(())) => assert_eq!(refused, 0, "{elements}"),
                (Err(inspect), Err(extract)) => {
                    assert_eq!(inspect.to_string(), extract, "{elements}");
                    assert_eq!(extract, "the workbook has more than 50 XML nodes");
                    refused += 1;
                }
                (inspect, extract) => panic!("{elements}: {inspect:?} but {extract:?}"),
            }
        }
        assert!(
            (1..=20).contains(&refused),
            "the limit is crossed in the range: {refused}"
        );

        // What follows the limit is never reached, so it cannot change the refusal.
        let broken = format!("<workbook>{}<<< not XML", "<a/>".repeat(60));
        assert_eq!(
            parse(&broken, 50).unwrap_err().to_string(),
            "the workbook has more than 50 XML nodes"
        );
        // A document that is not well formed keeps its own error.
        let error = parse("<workbook><a></b></workbook>", 50).unwrap_err();
        assert_eq!(error.to_string(), "the workbook XML is not well-formed");
    }
}
