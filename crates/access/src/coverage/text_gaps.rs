use crate::model::UnhandledText;
use crate::text::{BlockId, BlockKind, PATH_DEPTH_LIMIT, ROOT, append_label};
use crate::working::{BTreeMap, String, Vec};
use rfm_bounded::budget::{Budget, KeptList, Spent};

const ROW_LIMIT: usize = 200;

impl UnhandledText {
    fn add_counts(&mut self, other: &Self) {
        self.blocks += other.blocks;
        self.properties += other.properties;
        self.properties_in_read_blocks += other.properties_in_read_blocks;
    }
}

pub(super) struct GapPath {
    ancestors: [BlockId; PATH_DEPTH_LIMIT],
    labels: [String; PATH_DEPTH_LIMIT + 1],
    depth: usize,
    truncated: bool,
}

impl GapPath {
    pub(super) fn new(part_kind: &str) -> Self {
        let mut labels: [String; PATH_DEPTH_LIMIT + 1] = Default::default();
        labels[0].push_str(part_kind);
        write_label(&BlockKind::Root, &mut labels[1]);
        Self {
            ancestors: [ROOT; PATH_DEPTH_LIMIT],
            labels,
            depth: 0,
            truncated: false,
        }
    }

    pub(super) fn visit(
        &mut self,
        budget: &Budget,
        id: BlockId,
        parent: Option<BlockId>,
        kind: &BlockKind,
    ) -> Result<(), Spent> {
        let Some(parent) = parent else {
            return Ok(());
        };
        // The flat tree is in preorder. If the parent is below the kept ancestors,
        // the first eight labels have not changed.
        let next = if parent == ROOT {
            Some(0)
        } else {
            budget.step(self.depth as u64)?;
            self.ancestors[..self.depth]
                .iter()
                .position(|&ancestor| ancestor == parent)
                .map(|index| index + 1)
                .filter(|&index| index < PATH_DEPTH_LIMIT)
        };
        self.truncated = next.is_none();
        if let Some(index) = next {
            self.ancestors[index] = id;
            self.depth = index + 1;
            match kind {
                BlockKind::Typed(name) | BlockKind::Value { name, .. } => {
                    budget.work(name.len())?
                }
                _ => {}
            }
            write_label(kind, &mut self.labels[self.depth]);
        }
        Ok(())
    }

    fn labels(&self) -> &[String] {
        &self.labels[..=self.depth.max(1)]
    }
}

fn write_label(kind: &BlockKind, label: &mut String) {
    let (name, suffix) = match kind {
        BlockKind::Root => ("(top)", ""),
        BlockKind::Anonymous => ("(unnamed)", ""),
        BlockKind::Typed(name) => (name.as_str(), ""),
        BlockKind::Value { name, .. } => (name.as_str(), "="),
    };
    label.clear();
    append_label(label, name, suffix);
}

#[derive(Default)]
pub(super) struct GapRows {
    paths: BTreeMap<Vec<String>, UnhandledText>,
    overflow: UnhandledText,
}

impl GapRows {
    pub(super) fn record(
        &mut self,
        budget: &Budget,
        path: &GapPath,
        blocks: u64,
        properties: u64,
        in_read_block: bool,
    ) -> Result<(), Spent> {
        if blocks == 0 && properties == 0 {
            return Ok(());
        }
        let row = UnhandledText {
            blocks,
            properties,
            properties_in_read_blocks: if in_read_block { properties } else { 0 },
            path_truncated: path.truncated,
            ..UnhandledText::default()
        };
        let labels = path.labels();
        let mut length = 0;
        for label in labels {
            budget.step(1)?;
            length += label.len();
        }
        let comparison_width = length + 63 * labels.len();
        budget.ordered_probe(self.paths.len(), comparison_width)?;
        if let Some(existing) = self.paths.get_mut(labels) {
            existing.add_counts(&row);
            existing.path_truncated |= row.path_truncated;
            return Ok(());
        }
        if self.paths.len() == ROW_LIMIT {
            // The first overflowing path makes one slot necessary for the aggregate.
            self.fold_last();
        }
        if self.overflow.overflow && self.paths.len() == ROW_LIMIT - 1 {
            budget.work(comparison_width)?;
            if self
                .paths
                .last_key_value()
                .is_some_and(|(last, _)| labels > last.as_slice())
            {
                self.overflow.add_counts(&row);
                return Ok(());
            }
            self.fold_last();
        }
        budget.record::<(Vec<String>, UnhandledText)>()?;
        for label in labels {
            budget.step(1)?;
            budget.record::<String>()?;
            budget.charge_text(label.len())?;
        }
        budget.ordered_probe(self.paths.len(), comparison_width)?;
        self.paths.insert(labels.to_vec(), row);
        Ok(())
    }

    fn fold_last(&mut self) {
        if let Some((_, row)) = self.paths.pop_last() {
            self.overflow.overflow = true;
            self.overflow.add_counts(&row);
        }
    }

    pub(super) fn finish(self, budget: &Budget) -> Result<KeptList<UnhandledText>, Spent> {
        let mut rows = KeptList::default();
        for (path, mut row) in self.paths {
            budget.step(1)?;
            for label in path {
                budget.step(1)?;
                budget.push(&mut row.path, budget.keep(&label)?)?;
            }
            budget.push(&mut rows, row)?;
        }
        if self.overflow.overflow {
            budget.push(&mut rows, self.overflow)?;
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_block_named_top_has_its_own_path() {
        let mut path = GapPath::new("form");
        let mut rows = GapRows::default();
        let budget = Budget::new(u64::MAX, u64::MAX);
        rows.record(&budget, &path, 0, 1, true).unwrap();
        path.visit(
            &budget,
            1,
            Some(ROOT),
            &BlockKind::Value {
                name: "(top)".into(),
                hex_bytes: 0,
                hex_lines: 0,
            },
        )
        .unwrap();
        rows.record(&budget, &path, 1, 2, false).unwrap();
        let rows = rows.finish(&budget).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].path.as_slice(), ["form", "(top)"]);
        assert_eq!((rows[0].blocks, rows[0].properties), (0, 1));
        assert_eq!(rows[1].path.as_slice(), ["form", "(top)="]);
        assert_eq!((rows[1].blocks, rows[1].properties), (1, 2));
    }
}
