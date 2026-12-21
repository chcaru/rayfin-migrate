use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;

use rfm_ir::Span;

use crate::diagnose::Position;
use crate::number::{parse_integer, saturating_u32};
use crate::working::{String, Vec};
use rfm_bounded::budget::{Budget, Spent};

/// An index allocated by `Tree::open`, or `ROOT`; it is never taken from the part's text.
pub(crate) type BlockId = usize;
pub(crate) const ROOT: BlockId = 0;

pub(crate) const PATH_DEPTH_LIMIT: usize = 8;
const LABEL_LIMIT: usize = 64;
const LABEL_CUT: char = '…';

// Measured up to 1,501 entries in a part. Access allows 754 controls and sections over a
// form's lifetime; at about 80 properties each, the limit allows more than three times that.
const MAX_PART_ENTRIES: usize = 200_000;

#[derive(Debug)]
pub(crate) struct Tree {
    pub(crate) blocks: Vec<Block>,
    pub(crate) continuation_lines: u64,
    pub(crate) code_lines: u64,
}

#[derive(Debug)]
pub(crate) struct Block {
    pub(crate) kind: BlockKind,
    pub(crate) entries: Vec<Entry>,
    pub(crate) parent: Option<BlockId>,
    pub(crate) location: Option<TextLocation>,
    pub(crate) represented: Cell<bool>,
    redact: bool,
}

#[derive(Debug)]
pub(crate) enum BlockKind {
    Root,
    Anonymous,
    Typed(String),
    Value {
        name: String,
        hex_bytes: u64,
        hex_lines: u64,
    },
}

#[derive(Debug)]
pub(crate) enum Entry {
    Property(Property),
    Block(BlockId),
}

#[derive(Debug)]
pub(crate) struct Property {
    pub(crate) name: String,
    value: Value,
    quoted: bool,
    pub(crate) class: Cell<PropertyClass>,
    pub(crate) statement_visited: Cell<bool>,
    pub(crate) location: TextLocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PropertyClass {
    Unread,
    Interpreted,
    Kept,
    Unhandled,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TextLocation {
    pub(crate) span: Span,
    line: u32,
    column: u32,
}

impl TextLocation {
    pub(crate) fn position(self) -> Position {
        (self.span, self.line, self.column, String::new())
    }
}

#[derive(Debug)]
enum Value {
    Text(String),
    Presence(bool),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum TextError {
    #[error("{message}")]
    Syntax {
        position: Position,
        message: &'static str,
    },
    #[error("The part exceeds the text entry limit and was not read.")]
    PartEntries,
    #[error(transparent)]
    Budget(#[from] Spent),
}

struct EntryBudget<'a> {
    part_remaining: usize,
    package: &'a Budget,
}

impl EntryBudget<'_> {
    fn admit(&mut self) -> Result<(), TextError> {
        if self.part_remaining == 0 {
            return Err(TextError::PartEntries);
        }
        self.part_remaining -= 1;
        self.package.step(1)?;
        Ok(())
    }
}

impl Block {
    pub(crate) fn children<'a>(
        &'a self,
        budget: &Budget,
    ) -> Result<impl Iterator<Item = BlockId> + use<'a>, Spent> {
        budget.step(self.entries.len() as u64)?;
        Ok(self.entries.iter().filter_map(|entry| match entry {
            Entry::Block(id) => Some(*id),
            Entry::Property(_) => None,
        }))
    }

    pub(crate) fn properties<'a>(
        &'a self,
        budget: &Budget,
    ) -> Result<impl DoubleEndedIterator<Item = &'a Property> + use<'a>, Spent> {
        budget.step(self.entries.len() as u64)?;
        Ok(self.entries.iter().filter_map(|entry| match entry {
            Entry::Property(property) => Some(property),
            Entry::Block(_) => None,
        }))
    }

    pub(crate) fn property(&self, budget: &Budget, name: &str) -> Result<Option<&Property>, Spent> {
        Ok(self.named_properties(budget, name)?.last())
    }

    pub(crate) fn named_properties<'a, 'b>(
        &'a self,
        budget: &Budget,
        name: &'b str,
    ) -> Result<impl Iterator<Item = &'a Property> + use<'a, 'b>, Spent> {
        Ok(self.properties(budget)?.filter(move |property| {
            if property.name == name {
                return true;
            }
            if property.class.get() == PropertyClass::Unread
                && property.name.eq_ignore_ascii_case(name)
            {
                property.class.set(PropertyClass::Unhandled);
            }
            false
        }))
    }

    /// Checks for each name's noncanonical spelling in one traversal.
    pub(crate) fn case_variants<const N: usize>(
        &self,
        budget: &Budget,
        names: [&str; N],
    ) -> Result<[bool; N], Spent> {
        let mut found = [false; N];
        for property in self.properties(budget)? {
            for (found, name) in found.iter_mut().zip(names) {
                *found =
                    *found || (property.name != name && property.name.eq_ignore_ascii_case(name));
            }
        }
        Ok(found)
    }

    pub(crate) fn text(&self, budget: &Budget, name: &str) -> Result<Option<&str>, Spent> {
        Ok(self.property(budget, name)?.and_then(Property::read))
    }

    pub(crate) fn nonempty_text(&self, budget: &Budget, name: &str) -> Result<Option<&str>, Spent> {
        Ok(self.property(budget, name)?.and_then(|property| {
            let value = property.value().filter(|s| !s.is_empty())?;
            property.class.set(PropertyClass::Interpreted);
            Some(value)
        }))
    }

    pub(crate) fn number(&self, budget: &Budget, name: &str) -> Result<Option<i64>, Spent> {
        if let Some(property) = self.property(budget, name)?
            && let Some(value) = property.value()
        {
            budget.work(value.len())?;
            if let Some(number) = parse_integer(value) {
                property.class.set(PropertyClass::Interpreted);
                return Ok(Some(number));
            }
        }
        Ok(None)
    }

    pub(crate) fn declares(&self, budget: &Budget, name: &str) -> Result<bool, Spent> {
        Ok(self.property(budget, name)?.is_some_and(|p| {
            p.class.set(PropertyClass::Interpreted);
            true
        }))
    }
}

impl Property {
    /// Whether the assignment's value was written in quotes, including continued values.
    pub(crate) fn was_quoted(&self) -> bool {
        self.quoted
    }

    pub(crate) fn value(&self) -> Option<&str> {
        match &self.value {
            Value::Text(value) => Some(value),
            Value::Presence(_) => None,
        }
    }

    pub(crate) fn read(&self) -> Option<&str> {
        let value = self.value()?;
        self.class.set(PropertyClass::Interpreted);
        Some(value)
    }

    pub(crate) fn has_text(&self) -> bool {
        self.class.set(PropertyClass::Interpreted);
        match &self.value {
            Value::Text(value) => !value.is_empty(),
            Value::Presence(present) => *present,
        }
    }
}

impl Value {
    fn new(redact: bool) -> Self {
        if redact {
            Self::Presence(false)
        } else {
            Self::Text(String::new())
        }
    }

    fn push(&mut self, c: char) {
        match self {
            Self::Text(text) => text.push(c),
            Self::Presence(present) => *present = true,
        }
    }
}

impl BlockKind {
    fn path_label(&self) -> &str {
        match self {
            Self::Typed(kind) => kind,
            Self::Root | Self::Anonymous | Self::Value { .. } => "*",
        }
    }
}

impl Tree {
    pub(crate) fn has_overlong_property_name(&self, budget: &Budget) -> Result<bool, Spent> {
        for block in &self.blocks {
            budget.step(1)?;
            if let BlockKind::Value { name, .. } = &block.kind
                && crate::names::too_long(budget, name)?
            {
                return Ok(true);
            }
            for property in block.properties(budget)? {
                if crate::names::too_long(budget, &property.name)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn new() -> Self {
        Self {
            blocks: Vec::from([Block {
                kind: BlockKind::Root,
                entries: Vec::new(),
                parent: None,
                location: None,
                represented: Cell::new(false),
                redact: false,
            }]),
            continuation_lines: 0,
            code_lines: 0,
        }
    }

    fn open(
        &mut self,
        parent: BlockId,
        kind: BlockKind,
        redact: bool,
        location: TextLocation,
    ) -> BlockId {
        let id = self.blocks.len();
        self.blocks.push(Block {
            kind,
            entries: Vec::new(),
            parent: Some(parent),
            location: Some(location),
            represented: Cell::new(false),
            redact,
        });
        self.blocks[parent].entries.push(Entry::Block(id));
        id
    }

    fn path(&self, budget: &Budget, mut id: BlockId) -> Result<String, Spent> {
        // Replace the innermost ancestors first so only the outer eight need rendering.
        let mut outer = [ROOT; PATH_DEPTH_LIMIT];
        let mut depth = 0;
        while let Some(parent) = self.blocks[id].parent {
            budget.step(1)?;
            outer[depth % PATH_DEPTH_LIMIT] = id;
            depth += 1;
            id = parent;
        }
        let mut path = String::new();
        for index in (depth.saturating_sub(PATH_DEPTH_LIMIT)..depth).rev() {
            budget.step(1)?;
            let id = outer[index % PATH_DEPTH_LIMIT];
            let Some(parent) = self.blocks[id].parent else {
                continue;
            };
            let label = self.blocks[id].kind.path_label();
            let mut matching = 0;
            let mut ordinal = None;
            for sibling in self.blocks[parent].children(budget)? {
                budget.work(label.len())?;
                if self.blocks[sibling].kind.path_label() == label {
                    matching += 1;
                    if sibling == id {
                        ordinal = Some(matching);
                    }
                    if ordinal.is_some() && matching > 1 {
                        break;
                    }
                }
            }
            let suffix = ordinal.filter(|_| matching > 1).map(|n| format!("[{n}]"));
            path.push('/');
            budget.work(label.len())?;
            append_label(&mut path, label, suffix.as_deref().unwrap_or_default());
        }
        if depth > PATH_DEPTH_LIMIT {
            path.push('/');
            path.push(LABEL_CUT);
        }
        Ok(path)
    }

    pub(crate) fn actions(
        &self,
        budget: &Budget,
        block: BlockId,
        mut action: impl FnMut(&str) -> Result<(), Spent>,
    ) -> Result<(), Spent> {
        self.blocks[block].represented.set(true);
        let mut stack = Vec::from([self.blocks[block].entries.iter()]);
        while let Some(entries) = stack.last_mut() {
            budget.step(1)?;
            match entries.next() {
                Some(Entry::Block(id)) => {
                    let block = &self.blocks[*id];
                    if matches!(block.kind, BlockKind::Anonymous)
                        || matches!(&block.kind, BlockKind::Typed(kind) if kind == "Action")
                    {
                        block.represented.set(true);
                        stack.push(block.entries.iter());
                    }
                }
                Some(Entry::Property(property)) if property.name == "Action" => {
                    if let Some(name) = property.read() {
                        action(name)?;
                    }
                }
                Some(Entry::Property(_)) => {}
                None => {
                    stack.pop();
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn property_position(
    source: &str,
    budget: &Budget,
    property: &Property,
    mut decoded_offset: usize,
) -> Result<Position, Spent> {
    let location = property.location;
    let mut start = location.span.start as usize;
    let mut line = location.line;
    for (index, raw) in source[start..].split_inclusive('\n').enumerate() {
        budget.step(1)?;
        budget.work(raw.len())?;
        let raw_line = raw.trim_end_matches([' ', '\t', '\r', '\n']);
        let trimmed = raw_line.trim_start_matches([' ', '\t', '\r']);
        let value = if index == 0 {
            let Some((_, _, value)) = assignment(trimmed) else {
                break;
            };
            value
        } else {
            trimmed
        };
        let value_start = raw_line.len() - value.len();
        let mut decoded = 0;
        let mut found = None;
        if quoted_with_ranges(value, |c, range| {
            if decoded == decoded_offset {
                found = Some(range);
            }
            decoded += c.len_utf8();
        })
        .is_none()
        {
            break;
        }
        if let Some(range) = found {
            let from = value_start + range.start;
            let to = value_start + range.end;
            let prefix = raw[..from].chars().count();
            let initial_indent = if index == 0 {
                location.column.saturating_sub(1) as usize
            } else {
                0
            };
            return Ok((
                Span::new((start + from) as u64, (start + to) as u64),
                line,
                saturating_u32(prefix + initial_indent + 1),
                String::new(),
            ));
        }
        let Some(rest) = decoded_offset.checked_sub(decoded) else {
            break;
        };
        decoded_offset = rest;
        start += raw.len();
        line = line.saturating_add(1);
    }
    Ok(location.position())
}

pub(crate) fn parse(
    text: &str,
    redact_connections: bool,
    code_marker: bool,
    package: &Budget,
) -> Result<Tree, TextError> {
    // The synthetic root and continuation or binary lines are not entries.
    let mut budget = EntryBudget {
        part_remaining: MAX_PART_ENTRIES,
        package,
    };
    let mut tree = Tree::new();
    let mut current = ROOT;
    let mut previous_quoted = None;
    let mut offset = 0;
    package.work(text.len())?;
    for (number, raw) in text.split_inclusive('\n').enumerate() {
        package.step(1)?;
        package.work(raw.len())?;
        let unindented = raw.trim_start_matches([' ', '\t', '\r']);
        let line = unindented.trim_end_matches([' ', '\t', '\r', '\n']);
        let start = offset + raw.len() - unindented.len();
        let column = start - offset + 1;
        offset += raw.len();
        if line.is_empty() {
            continue;
        }
        let previous = previous_quoted.take();
        let location = TextLocation {
            span: Span::new(start as u64, (start + line.len()) as u64),
            line: saturating_u32(number + 1),
            column: saturating_u32(column),
        };
        let failure = |tree: &Tree, message| {
            let range = start..start + line.len();
            failure(package, tree, current, range, number + 1, column, message)
        };
        let block = &mut tree.blocks[current];
        if let BlockKind::Value {
            hex_bytes,
            hex_lines,
            ..
        } = &mut block.kind
            && let Some(digits) = hex_digits(line)
        {
            *hex_bytes += digits.div_ceil(2) as u64;
            *hex_lines += 1;
            continue;
        }
        if line == "CodeBehindForm" {
            if !code_marker {
                budget.admit()?;
                block.entries.push(Entry::Property(Property {
                    name: line.to_owned(),
                    value: Value::new(false),
                    quoted: false,
                    class: Cell::new(PropertyClass::Unhandled),
                    statement_visited: Cell::new(false),
                    location,
                }));
                continue;
            }
            if current != ROOT {
                return Err(failure(&tree, "A block was still open at the code marker."));
            }
            // The lengths of the complete slices from split_inclusive sum to a UTF-8 boundary.
            tree.code_lines = package
                .visits(text[offset..].split_terminator('\n'))
                .try_fold(0, |count, line| line.map(|_| count + 1))?;
            break;
        }
        if let Some((name, typed, value)) = assignment(line) {
            budget.admit()?;
            let redact =
                block.redact || (redact_connections && name.eq_ignore_ascii_case("Connect"));
            if value == "Begin" {
                current = tree.open(
                    current,
                    BlockKind::Value {
                        name: name.into_owned(),
                        hex_bytes: 0,
                        hex_lines: 0,
                    },
                    redact,
                    location,
                );
                continue;
            }
            let mut parsed = Value::new(redact);
            let quoted = value.starts_with('"');
            if quoted {
                if unescape(value, |c| parsed.push(c)).is_none() {
                    return Err(failure(&tree, "A quoted property value is incomplete."));
                }
                previous_quoted = Some(block.entries.len());
            } else if typed {
                return Err(failure(
                    &tree,
                    "A typed property needs a quoted value or a value block.",
                ));
            } else {
                value.chars().for_each(|c| parsed.push(c));
            }
            block.entries.push(Entry::Property(Property {
                name: name.into_owned(),
                value: parsed,
                quoted,
                class: Cell::new(PropertyClass::Unread),
                statement_visited: Cell::new(false),
                location,
            }));
            continue;
        }
        if let Some(kind) = block_start(line) {
            budget.admit()?;
            let redact = block.redact;
            current = tree.open(current, kind, redact, location);
            continue;
        }
        if line == "End" {
            let Some(parent) = block.parent else {
                return Err(failure(
                    &tree,
                    "The end of a block has no matching beginning.",
                ));
            };
            if matches!(block.kind, BlockKind::Value { hex_lines, .. } if hex_lines > 0)
                && !block.entries.is_empty()
            {
                return Err(failure(
                    &tree,
                    "A value block mixes hex lines with properties or blocks.",
                ));
            }
            current = parent;
            continue;
        }
        if line.starts_with('"') {
            if let Some(index) = previous
                && let Some(Entry::Property(property)) = block.entries.get_mut(index)
                && unescape(line, |c| property.value.push(c)).is_some()
            {
                tree.continuation_lines += 1;
                previous_quoted = Some(index);
                continue;
            }
            return Err(failure(
                &tree,
                "A quoted continuation needs a preceding quoted property.",
            ));
        }
        return Err(failure(&tree, "The line does not match the block grammar."));
    }
    if current != ROOT {
        package.work(text.len())?;
        let line = text.bytes().filter(|&b| b == b'\n').count() + 1;
        let column = text.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
        return Err(failure(
            package,
            &tree,
            current,
            text.len()..text.len(),
            line,
            column,
            "A block was still open at the end of the part.",
        ));
    }
    Ok(tree)
}

fn failure(
    budget: &Budget,
    tree: &Tree,
    block: BlockId,
    range: Range<usize>,
    line: usize,
    column: usize,
    message: &'static str,
) -> TextError {
    let path = match tree.path(budget, block) {
        Ok(path) => path,
        Err(spent) => return TextError::Budget(spent),
    };
    TextError::Syntax {
        position: (
            Span::new(range.start as u64, range.end as u64),
            saturating_u32(line),
            saturating_u32(column),
            path,
        ),
        message,
    }
}

fn word(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c == '_' || c.is_alphanumeric())
}

fn block_start(line: &str) -> Option<BlockKind> {
    let rest = line.strip_prefix("Begin")?;
    if rest.is_empty() {
        return Some(BlockKind::Anonymous);
    }
    let kind = rest.trim_start_matches([' ', '\t']);
    (rest.len() != kind.len() && word(kind)).then(|| {
        let mut label = String::new();
        append_label(&mut label, kind, "");
        BlockKind::Typed(label)
    })
}

pub(crate) fn append_label(output: &mut String, name: &str, suffix: &str) {
    let mut chars = name.chars();
    let start = output.len();
    output.extend(chars.by_ref().take(LABEL_LIMIT - suffix.chars().count()));
    let truncated = chars.next().is_some();
    if truncated && output.len() > start {
        output.pop();
    }
    output.push_str(suffix);
    if truncated {
        output.push(LABEL_CUT);
    }
}

fn assignment(line: &str) -> Option<(Cow<'_, str>, bool, &str)> {
    let (first, rest) = line.split_at(line.find([' ', '\t', '='])?);
    if !word(first) {
        return None;
    }
    let rest = rest.trim_start_matches([' ', '\t']);
    let (name, typed, rest) = if rest.starts_with('"') {
        let mut name = String::new();
        let tail = quoted(rest, |c| name.push(c))?;
        (Cow::Owned(name), true, tail.trim_start_matches([' ', '\t']))
    } else {
        (Cow::Borrowed(first), false, rest)
    };
    let value = rest.strip_prefix('=')?.trim_start_matches([' ', '\t']);
    Some((name, typed, value))
}

fn hex_digits(line: &str) -> Option<usize> {
    let digits = line.strip_suffix(" ,").unwrap_or(line).strip_prefix("0x")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit())).then_some(digits.len())
}

fn unescape(text: &str, emit: impl FnMut(char)) -> Option<()> {
    quoted(text, emit)?.is_empty().then_some(())
}

fn quoted(text: &str, mut emit: impl FnMut(char)) -> Option<&str> {
    quoted_with_ranges(text, |c, _| emit(c))
}

fn quoted_with_ranges(text: &str, mut emit: impl FnMut(char, Range<usize>)) -> Option<&str> {
    let mut chars = text.strip_prefix('"')?.chars();
    loop {
        let start = text.len() - chars.as_str().len();
        let decoded = match chars.next()? {
            '"' => return Some(chars.as_str()),
            '\\' => {
                let mut look = chars.clone();
                let octal = look.next().and_then(|a| {
                    let b = look.next()?;
                    let c = look.next()?;
                    Some(64 * a.to_digit(8)? + 8 * b.to_digit(8)? + c.to_digit(8)?)
                });
                if let Some(code) = octal {
                    chars = look;
                    char::from_u32(code)?
                } else {
                    chars.next()?
                }
            }
            c => c,
        };
        emit(decoded, start..text.len() - chars.as_str().len());
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "test helpers may panic"
    )]

    use super::*;

    fn parse(text: &str, redact_connections: bool) -> Result<Tree, TextError> {
        let budget = Budget::new(u64::MAX, u64::MAX);
        super::parse(text, redact_connections, false, &budget)
    }

    #[test]
    fn a_text_budget_refusal_does_not_restore_rejected_work() {
        let text = "A=\"1\"\n\"2\"\nBegin Test\nData = Begin\n0x00\nEnd\nEnd\n";
        let probe = Budget::new(u64::MAX, u64::MAX);
        super::parse(text, false, false, &probe).unwrap();
        let first = probe.used().steps;
        let limit = first + 1;
        let budget = Budget::new(u64::MAX, limit);
        let tree = super::parse(text, false, false, &budget).unwrap();
        assert_eq!(tree.blocks.len(), 3);
        assert_eq!(budget.used().steps, first);
        assert!(matches!(
            super::parse("CodeBehindForm\nB=2\n", false, false, &budget),
            Err(TextError::Budget(Spent::Steps { limit: refused })) if refused == limit
        ));
        assert_eq!(budget.used().steps, limit);
    }

    #[test]
    fn quoted_values_unescape_and_join_and_the_last_property_wins() {
        let tree = parse(
            concat!(
                "dbMemo \"SQL\" = \"first\\015\\012\"\r\n",
                "  \"\\\"quoted\\\" \\\\tail\\q\"\n",
                "Label=  3\r\n",
                "Label = \"last\"\n",
            ),
            false,
        )
        .unwrap();
        let root = &tree.blocks[ROOT];
        let budget = Budget::new(u64::MAX, u64::MAX);
        assert_eq!(
            root.text(&budget, "SQL").unwrap(),
            Some("first\r\n\"quoted\" \\tailq")
        );
        assert_eq!(root.text(&budget, "Label").unwrap(), Some("last"));
        assert_eq!(
            root.properties(&budget)
                .unwrap()
                .filter_map(Property::value)
                .skip(1)
                .collect::<Vec<_>>(),
            ["3", "last"]
        );
        assert_eq!(tree.continuation_lines, 1);
    }

    #[test]
    fn exact_lookup_marks_case_variants_on_both_sides_of_the_match() {
        let tree = parse("sql =1\nSQL =2\nSql =3\n", false).unwrap();
        let root = &tree.blocks[ROOT];
        let budget = Budget::new(u64::MAX, u64::MAX);
        assert_eq!(root.text(&budget, "SQL").unwrap(), Some("2"));
        assert_eq!(root.case_variants(&budget, ["SQL"]).unwrap(), [true]);
        assert_eq!(
            root.properties(&budget)
                .unwrap()
                .map(|p| p.class.get())
                .collect::<Vec<_>>(),
            [
                PropertyClass::Unhandled,
                PropertyClass::Interpreted,
                PropertyClass::Unhandled,
            ]
        );
    }

    #[test]
    fn quoted_properties_read_names_as_access_writes_them() {
        // These lines were measured in a synthetic Access query.
        let text = r#"dbMemo "SQL" ="SELECT ThingId, Label\015\012FROM Thing;\015\012"
dbMemo "Connect" =""
dbBoolean "ReturnsRecords" ="-1"
dbInteger "ODBCTimeout" ="60"
dbText "My Note" ="invented"
dbText "Note-2" ="invented"
dbText "Plain" ="invented"
dbText "Say \"it\" twice" ="invented"
dbText "a=b" ="invented"
dbText "café" ="invented"
dbText "Begin" ="invented"
dbText "trail " ="invented"
dbText "LLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLL" ="invented"
dbText "back\\slash" ="invented"
dbText "semi;colon" ="invented"
Begin
End
"#;
        let tree = parse(text, false).unwrap();
        let root = &tree.blocks[ROOT];
        let budget = Budget::new(u64::MAX, u64::MAX);
        let names: Vec<_> = root
            .properties(&budget)
            .unwrap()
            .map(|property| property.name.as_str())
            .collect();
        let long = "L".repeat(64);
        assert_eq!(
            names,
            [
                "SQL",
                "Connect",
                "ReturnsRecords",
                "ODBCTimeout",
                "My Note",
                "Note-2",
                "Plain",
                "Say \"it\" twice",
                "a=b",
                "café",
                "Begin",
                "trail ",
                &long,
                r"back\slash",
                "semi;colon",
            ]
        );
        assert_eq!(
            root.text(&budget, "SQL").unwrap(),
            Some("SELECT ThingId, Label\r\nFROM Thing;\r\n")
        );
        assert_eq!(root.text(&budget, "a=b").unwrap(), Some("invented"));
    }

    #[test]
    fn value_blocks_keep_binary_lengths_or_embedded_trees() {
        let tree = parse(
            concat!(
                "Begin Form\n",
                "  Begin\n",
                "    Printer = Begin\n",
                "      0x9a00 ,\n",
                "      0x12\n",
                "    End\n",
                "    dbLongBinary \"OnOpenEmMacro\" = Begin\n",
                "      Action = \"First\"\n",
                "      Begin Action\n",
                "        Action = \"Second\"\n",
                "      End\n",
                "      Action = \"Third\"\n",
                "    End\n",
                "  End\n",
                "End\n",
            ),
            false,
        )
        .unwrap();
        let budget = Budget::new(u64::MAX, u64::MAX);
        let form = tree.blocks[ROOT].children(&budget).unwrap().next().unwrap();
        let unnamed = tree.blocks[form].children(&budget).unwrap().next().unwrap();
        let mut values = tree.blocks[unnamed].children(&budget).unwrap();
        let binary = &tree.blocks[values.next().unwrap()];
        assert!(matches!(
            &binary.kind,
            BlockKind::Value { name, hex_bytes: 3, hex_lines: 2 } if name == "Printer"
        ));
        assert!(binary.entries.is_empty());
        let embedded = values.next().unwrap();
        assert!(matches!(
            &tree.blocks[embedded].kind,
            BlockKind::Value { name, hex_bytes: 0, hex_lines: 0 } if name == "OnOpenEmMacro"
        ));
        let mut actions = Vec::new();
        tree.actions(&budget, embedded, |action| {
            actions.push(action.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(actions, ["First", "Second", "Third"]);
    }

    #[test]
    fn the_code_marker_leaves_the_rest_unparsed_and_counts_blank_code_lines() {
        let budget = Budget::new(u64::MAX, u64::MAX);
        let tree = super::parse(
            "CodeBehindForm\r\n\r\nEnd (VBA, not layout)\n",
            false,
            true,
            &budget,
        )
        .unwrap();
        assert_eq!(tree.code_lines, 2);
        assert_eq!(
            super::parse("CodeBehindForm\n", false, true, &budget)
                .unwrap()
                .code_lines,
            0
        );
    }

    #[test]
    fn a_connection_value_and_its_continuations_are_not_kept_in_the_tree() {
        let budget = Budget::new(u64::MAX, u64::MAX);
        for name in ["Connect", r"Connec\164"] {
            let tree = parse(
                &format!(
                    "dbMemo \"{name}\" = \"\"\r\n  \"ODBC;DSN=Planted;PWD=PLANTED-SECRET-1\"\r\n"
                ),
                true,
            )
            .unwrap();
            let property = tree.blocks[ROOT]
                .property(&budget, "Connect")
                .unwrap()
                .unwrap();
            assert!(property.has_text());
            assert!(property.value().is_none());
            assert!(!format!("{tree:?}").contains("PLANTED-SECRET"));
        }
    }

    #[test]
    fn grammar_rejects_mixed_values_unmatched_blocks_and_stray_lines() {
        for (text, expected) in [
            (
                "Value = Begin\n0x0102\nName = 1\nEnd\n",
                "A value block mixes hex lines with properties or blocks.",
            ),
            ("End\n", "The end of a block has no matching beginning."),
            (
                "Begin Form",
                "A block was still open at the end of the part.",
            ),
            ("???\n", "The line does not match the block grammar."),
            (
                "CodeBehindReport\n",
                "The line does not match the block grammar.",
            ),
            (
                "P = 1\n\"continued\"\n",
                "A quoted continuation needs a preceding quoted property.",
            ),
            ("P = \"unclosed", "A quoted property value is incomplete."),
        ] {
            assert_eq!(parse(text, false).unwrap_err().to_string(), expected);
        }
    }

    #[test]
    fn a_long_typed_keyword_in_a_syntax_error_fits_64_scalars() {
        let name = format!("界{}", "X".repeat(99));
        let text = format!("Begin {name}\n?\n");
        let TextError::Syntax {
            position: (_, _, _, path),
            ..
        } = parse(&text, false).unwrap_err()
        else {
            panic!("expected a located syntax error");
        };
        let segment = path.strip_prefix('/').unwrap();
        assert_eq!(segment.chars().count(), 64);
        assert_eq!(segment, format!("界{}…", "X".repeat(62)));
    }

    #[test]
    fn a_syntax_error_path_keeps_only_the_outer_eight_blocks() {
        let mut text: String = (1..=12)
            .map(|depth| format!("Begin Layer{depth}\n"))
            .collect();
        text.push('?');
        let TextError::Syntax {
            position: (_, _, _, path),
            ..
        } = parse(&text, false).unwrap_err()
        else {
            panic!("expected a located syntax error");
        };
        assert_eq!(
            path,
            "/Layer1/Layer2/Layer3/Layer4/Layer5/Layer6/Layer7/Layer8/…"
        );
    }
}
