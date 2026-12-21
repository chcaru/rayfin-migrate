use rfm_ir::Severity;
use roxmltree::Node;

use crate::diagnose::Position;
use crate::inventory::{EventHandler, MacroArgument, MacroStep};
use crate::text::{BlockId, BlockKind, Entry, Property, PropertyClass, Tree, property_position};
use crate::values::Values;
use crate::working::{String, Vec};
use crate::{codes, xml};
use rfm_bounded::budget::{Budget, Kept, KeptList, Spent};

const PREFIX: &str = "_AXL:";
const BRANCH: &str = "The embedded macro's alternate or nested branch was not kept.";
const SHAPE: &str = "The embedded macro's XML shape was not kept.";
const MALFORMED: &str = "The embedded macro's XML could not be read.";

#[derive(Default)]
struct Axl<'a> {
    text: String,
    fragments: Vec<(usize, &'a Property)>,
}

impl<'a> Axl<'a> {
    fn comment(&mut self, budget: &Budget, property: &'a Property) -> Result<(), Spent> {
        if property.name == "Comment"
            && let Some(value) = property
                .value()
                .and_then(|value| value.strip_prefix(PREFIX))
        {
            budget.work(value.len())?;
            budget.record::<(usize, &Property)>()?;
            self.fragments.push((self.text.len(), property));
            self.text.push_str(value);
        }
        Ok(())
    }

    fn position(
        &self,
        budget: &Budget,
        source: Option<&str>,
        offset: usize,
    ) -> Result<Option<Position>, Spent> {
        budget.ordered_probe(self.fragments.len(), 1)?;
        let index = self
            .fragments
            .partition_point(|&(start, _)| start <= offset)
            .saturating_sub(1);
        self.fragments
            .get(index)
            .map(|&(start, prop)| match source {
                Some(source) => {
                    property_position(source, budget, prop, PREFIX.len() + offset - start)
                }
                None => Ok(prop.location.position()),
            })
            .transpose()
    }
}

pub(crate) fn handler(
    tree: &Tree,
    id: BlockId,
    values: &mut Values<'_, '_>,
) -> Result<EventHandler, Spent> {
    let budget = values.budget();
    let actions = values.actions(tree, id)?;
    let block = &tree.blocks[id];
    let mut axl = Axl::default();
    for entry in budget.visits(&block.entries) {
        match entry? {
            Entry::Property(property) => axl.comment(budget, property)?,
            Entry::Block(child) if matches!(tree.blocks[*child].kind, BlockKind::Anonymous) => {
                for property in tree.blocks[*child].properties(budget)? {
                    axl.comment(budget, property)?;
                }
            }
            _ => {}
        }
    }
    let mut steps = KeptList::default();
    if !axl.fragments.is_empty() {
        for property in block.properties(budget)? {
            if matches!(property.name.as_str(), "Version" | "ColumnsShown") {
                property.class.set(PropertyClass::Interpreted);
            }
        }
        for candidate in budget.visits(tree.blocks[id..].iter().enumerate()) {
            let (offset, candidate) = candidate?;
            if offset > 0 && candidate.parent.is_some_and(|parent| parent < id) {
                break;
            }
            if candidate.represented.get() {
                for property in candidate.properties(budget)? {
                    if matches!(property.name.as_str(), "Argument" | "Condition" | "Comment") {
                        property.class.set(PropertyClass::Interpreted);
                    }
                }
            }
        }
        match read_axl(&axl.text, values) {
            Ok(read) => steps = read,
            Err(Refused::Budget(spent)) => return Err(spent),
            Err(Refused::At { offset, message }) => {
                let source = values.text();
                values.try_report(codes::UNHANDLED_TEXT, Severity::Warning, || {
                    Ok((axl.position(budget, source, offset)?, None, message))
                })?;
            }
        }
    }
    Ok(EventHandler::EmbeddedMacro { actions, steps })
}

enum Refused {
    Budget(Spent),
    At {
        offset: usize,
        message: &'static str,
    },
}

impl From<Spent> for Refused {
    fn from(spent: Spent) -> Self {
        Self::Budget(spent)
    }
}

fn at(node: Node<'_, '_>, message: &'static str) -> Refused {
    Refused::At {
        offset: node.range().start,
        message,
    }
}

fn read_axl(source: &str, values: &mut Values<'_, '_>) -> Result<KeptList<MacroStep>, Refused> {
    let budget = values.budget();
    let doc = xml::parse(source, budget).map_err(|error| match error {
        xml::ParseError::Budget(spent) => Refused::Budget(spent),
        xml::ParseError::Malformed((span, _, _, _)) => Refused::At {
            offset: span.start as usize,
            message: MALFORMED,
        },
        _ => Refused::At {
            offset: 0,
            message: MALFORMED,
        },
    })?;
    let root = doc.root_element();
    expect(budget, root, "UserInterfaceMacro", &["For", "Event"])?;
    let mut nodes = xml::children(budget, Some(root));
    let statements = next(&mut nodes, root)?;
    let mut steps = KeptList::default();
    read_statements(statements, None, &mut steps, values)?;
    no_more(&mut nodes)?;
    Ok(steps)
}

fn read_statements(
    list: Node<'_, '_>,
    condition: Option<&Kept>,
    steps: &mut KeptList<MacroStep>,
    values: &mut Values<'_, '_>,
) -> Result<(), Refused> {
    let budget = values.budget();
    expect(budget, list, "Statements", &[])?;
    for statement in xml::children(budget, Some(list)) {
        let statement = statement?;
        match statement.tag_name().name() {
            "Action" => budget.push(steps, read_action(statement, condition, values)?)?,
            "Comment" => leaf(budget, statement, "Comment", &[])?,
            "ConditionalBlock" => {
                expect(budget, statement, "ConditionalBlock", &[])?;
                let mut branches = xml::children(budget, Some(statement));
                let branch = next(&mut branches, statement)?;
                if condition.is_some() {
                    return Err(at(branch, BRANCH));
                }
                expect(budget, branch, "If", &["Collapsed"])?;
                let mut children = xml::children(budget, Some(branch));
                let condition_node = next(&mut children, branch)?;
                leaf(budget, condition_node, "Condition", &[])?;
                let expression = xml::text(budget, condition_node)?;
                if expression.trim().is_empty() {
                    return Err(at(condition_node, SHAPE));
                }
                let condition = values.keep(&expression, "macro condition")?;
                read_statements(
                    next(&mut children, branch)?,
                    Some(&condition),
                    steps,
                    values,
                )?;
                no_more(&mut children)?;
                no_more(&mut branches)?;
            }
            "Else" | "ElseIf" => return Err(at(statement, BRANCH)),
            _ => return Err(at(statement, SHAPE)),
        }
    }
    Ok(())
}

fn read_action(
    action: Node<'_, '_>,
    condition: Option<&Kept>,
    values: &mut Values<'_, '_>,
) -> Result<MacroStep, Refused> {
    let budget = values.budget();
    expect(budget, action, "Action", &["Name"])?;
    let mut arguments = KeptList::default();
    for node in xml::children(budget, Some(action)) {
        let node = node?;
        leaf(budget, node, "Argument", &["Name"])?;
        let name = name(budget, node)?;
        budget.push(
            &mut arguments,
            MacroArgument {
                name: values.keep(name, "macro argument name")?,
                value: values.keep(&xml::text(budget, node)?, "macro argument value")?,
            },
        )?;
    }
    Ok(MacroStep {
        action: values.keep(name(budget, action)?, "macro action")?,
        arguments,
        condition: condition.cloned(),
    })
}

fn name<'a>(budget: &Budget, node: Node<'a, '_>) -> Result<&'a str, Refused> {
    xml::attr(budget, node, "Name")?
        .filter(|name| !name.is_empty())
        .ok_or_else(|| at(node, SHAPE))
}

fn expect(
    budget: &Budget,
    node: Node<'_, '_>,
    tag: &str,
    attributes: &[&str],
) -> Result<(), Refused> {
    if !xml::is(node, Some(xml::APPLICATION), tag) {
        return Err(at(node, SHAPE));
    }
    for attr in budget.visits(node.attributes()) {
        let attr = attr?;
        if attr.namespace().is_some() || !attributes.contains(&attr.name()) {
            return Err(at(node, SHAPE));
        }
    }
    Ok(())
}

fn leaf(
    budget: &Budget,
    node: Node<'_, '_>,
    tag: &str,
    attributes: &[&str],
) -> Result<(), Refused> {
    expect(budget, node, tag, attributes)?;
    no_more(&mut xml::children(budget, Some(node)))
}

fn next<'a, 'input>(
    nodes: &mut impl Iterator<Item = Result<Node<'a, 'input>, Spent>>,
    parent: Node<'a, 'input>,
) -> Result<Node<'a, 'input>, Refused> {
    nodes.next().transpose()?.ok_or_else(|| at(parent, SHAPE))
}

fn no_more<'a, 'input: 'a>(
    nodes: &mut impl Iterator<Item = Result<Node<'a, 'input>, Spent>>,
) -> Result<(), Refused> {
    if let Some(node) = nodes.next().transpose()? {
        let message = if matches!(node.tag_name().name(), "Else" | "ElseIf") {
            BRANCH
        } else {
            SHAPE
        };
        return Err(at(node, message));
    }
    Ok(())
}
