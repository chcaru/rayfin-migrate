//! Coverage of the XML and block text parsed by the inventory reader.

mod rules;
mod text_gaps;
mod xml_scan;

use rfm_ir::Severity;

use crate::diagnose::{Reports, report};
use crate::text::{Block, BlockKind, PropertyClass, TextLocation, Tree};
use crate::working::{BTreeMap, Vec};
use crate::{Part, codes, kind, objects};
use rfm_bounded::budget::{Budget, Kept, KeptList, Spent};
use text_gaps::{GapPath, GapRows};

pub use crate::model::{IgnoredText, InventoryCoverage, TextCoverage, UnhandledText, XmlCoverage};
pub(crate) use xml_scan::XmlScan;

type IgnoreRules = BTreeMap<&'static str, (&'static str, u64)>;

#[derive(Default)]
pub(crate) struct TextScan {
    counts: TextCoverage,
    ignored: IgnoreRules,
    ignored_binary: IgnoreRules,
    unhandled: GapRows,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextUse {
    Omitted,
    Inventory,
    QueryFromEngine,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockClass {
    Read,
    Designer(&'static str),
    IgnoredBinary,
    Unhandled,
}

#[derive(Default)]
struct TextGaps {
    first: Option<TextLocation>,
    blocks: u64,
    properties: u64,
}

impl TextGaps {
    fn at(&mut self, location: TextLocation) {
        if self
            .first
            .is_none_or(|first| location.span.start < first.span.start)
        {
            self.first = Some(location);
        }
    }
}

const DESIGNER_REASON: &str = "the query's SQL comes from the engine instead of its designer tree";

impl TextScan {
    pub(crate) fn read(
        &mut self,
        part: &Part,
        tree: &Tree,
        use_: TextUse,
        diagnostics: &mut Reports<'_>,
    ) -> Result<(), Spent> {
        let budget = diagnostics.budget();
        self.counts.parts += 1;
        self.counts.continuation_lines += tree.continuation_lines;
        self.counts.code_lines += tree.code_lines;
        let mut classes = Vec::with_capacity(tree.blocks.len());
        let mut gaps = TextGaps::default();
        let mut path = GapPath::new(
            objects::node_kind(part.kind)
                .unwrap_or(kind::OBJECT)
                .as_str(),
        );
        for (id, block) in tree.blocks.iter().enumerate() {
            budget.step(1)?;
            path.visit(budget, id, block.parent, &block.kind)?;
            let binary = matches!(block.kind, BlockKind::Value { .. }) && block.entries.is_empty();
            match &block.kind {
                BlockKind::Root => {}
                BlockKind::Typed(_) => self.counts.blocks += 1,
                BlockKind::Anonymous => self.counts.anonymous_blocks += 1,
                BlockKind::Value { hex_lines, .. } => {
                    self.counts.hex_lines += hex_lines;
                    if binary {
                        self.counts.binary_blocks += 1;
                    } else {
                        self.counts.embedded_blocks += 1;
                    }
                }
            }
            let parent = block.parent.and_then(|id| classes.get(id).copied());
            let class = self.block_class(budget, block, parent, use_)?;
            classes.push(class);
            if binary {
                self.counts.read_binary_blocks += u64::from(class == BlockClass::Read);
                self.counts.unhandled_binary_blocks += u64::from(class == BlockClass::Unhandled);
            }
            let unhandled_block = if class == BlockClass::Unhandled
                && let Some(location) = block.location
            {
                gaps.blocks += 1;
                gaps.at(location);
                1
            } else {
                0
            };
            let mut unhandled_properties = 0;
            for property in block.properties(budget)? {
                let counts = &mut self.counts.properties;
                counts.total += 1;
                let property_class = property.class.get();
                if class != BlockClass::Unhandled
                    && property_class != PropertyClass::Unhandled
                    && property.name == "Checksum"
                {
                    counts.ignored += 1;
                    add_rule(
                        budget,
                        &mut self.ignored,
                        "Checksum",
                        "a checksum of the object's text as Access wrote it",
                        1,
                    )?;
                    continue;
                }
                match (class, property_class) {
                    (BlockClass::Designer(rule), _)
                        if property_class != PropertyClass::Unhandled =>
                    {
                        counts.ignored += 1;
                        add_rule(budget, &mut self.ignored, rule, DESIGNER_REASON, 1)?;
                    }
                    (BlockClass::Read, PropertyClass::Interpreted) => counts.consumed += 1,
                    (BlockClass::Read, PropertyClass::Kept) => {
                        counts.consumed += 1;
                        counts.generic += 1;
                    }
                    _ => {
                        counts.unhandled += 1;
                        unhandled_properties += 1;
                        gaps.at(property.location);
                    }
                }
            }
            gaps.properties += unhandled_properties;
            self.unhandled.record(
                budget,
                &path,
                unhandled_block,
                unhandled_properties,
                class == BlockClass::Read,
            )?;
        }
        self.counts.unhandled_blocks += gaps.blocks;
        if let Some(first) = gaps.first {
            report(
                diagnostics,
                &part.name,
                codes::UNHANDLED_TEXT,
                Severity::Warning,
                || {
                    (
                        Some(first.position()),
                        None,
                        format!(
                            "The inventory does not handle {} text properties and {} blocks in this part.",
                            gaps.properties, gaps.blocks,
                        ),
                    )
                },
            )?;
        }
        Ok(())
    }

    fn block_class(
        &mut self,
        budget: &Budget,
        block: &Block,
        parent: Option<BlockClass>,
        use_: TextUse,
    ) -> Result<BlockClass, Spent> {
        if use_ == TextUse::Omitted || parent == Some(BlockClass::Unhandled) {
            return Ok(BlockClass::Unhandled);
        }
        if block.represented.get() || matches!(block.kind, BlockKind::Root) {
            return Ok(BlockClass::Read);
        }
        if let BlockKind::Value { name, .. } = &block.kind
            && block.entries.is_empty()
            && let Some((rule, reason)) = binary_rule(name)
        {
            add_rule(budget, &mut self.ignored_binary, rule, reason, 1)?;
            return Ok(BlockClass::IgnoredBinary);
        }
        if use_ == TextUse::QueryFromEngine {
            let rule = match (&block.kind, parent) {
                (BlockKind::Typed(kind), _) => Self::designer_rule(kind),
                (BlockKind::Anonymous, Some(BlockClass::Designer(rule))) => Some(rule),
                _ => None,
            };
            if let Some(rule) = rule {
                add_rule(budget, &mut self.ignored, rule, DESIGNER_REASON, 0)?;
                return Ok(BlockClass::Designer(rule));
            }
        }
        Ok(BlockClass::Unhandled)
    }

    fn designer_rule(kind: &str) -> Option<&'static str> {
        Some(match kind {
            "InputTables" => "InputTables",
            "OutputColumns" => "OutputColumns",
            "Joins" => "Joins",
            "OrderBy" => "OrderBy",
            "Groups" => "Groups",
            _ => return None,
        })
    }

    pub(crate) fn finish(mut self, budget: &Budget) -> Result<TextCoverage, Spent> {
        self.counts.ignored = finish_rules(budget, self.ignored)?;
        self.counts.ignored_binary = finish_rules(budget, self.ignored_binary)?;
        self.counts.unhandled = self.unhandled.finish(budget)?;
        Ok(self.counts)
    }
}

fn add_rule(
    budget: &Budget,
    rules: &mut IgnoreRules,
    rule: &'static str,
    reason: &'static str,
    add: u64,
) -> Result<(), Spent> {
    let entry = budget.entry(rules, rule)?;
    *entry = (reason, entry.1 + add);
    Ok(())
}

fn finish_rules(budget: &Budget, rules: IgnoreRules) -> Result<KeptList<IgnoredText>, Spent> {
    let mut rows = KeptList::default();
    for (rule, (reason, occurrences)) in rules {
        budget.step(1)?;
        budget.push(
            &mut rows,
            IgnoredText {
                rule: budget.keep(rule)?,
                reason: if reason == DESIGNER_REASON {
                    Kept::fixed(DESIGNER_REASON)
                } else {
                    budget.keep(reason)?
                },
                occurrences,
            },
        )?;
    }
    Ok(rows)
}

fn binary_rule(name: &str) -> Option<(&'static str, &'static str)> {
    const PRINTER: &str = "printer device names of the machine that saved the object";
    Some(match name {
        "GUID" => ("GUID", "an identifier Access assigns"),
        "NameMap" => (
            "NameMap",
            "the name cache of Access's name autocorrect feature",
        ),
        "RecSrcDt" => ("RecSrcDt", "when the record source was last changed"),
        "PrtDevNames" => ("PrtDevNames", PRINTER),
        "PrtDevNamesW" => ("PrtDevNamesW", PRINTER),
        _ => return None,
    })
}
