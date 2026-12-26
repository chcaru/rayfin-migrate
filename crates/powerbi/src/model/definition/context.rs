use crate::decode::Use;
use crate::inventory::{Ignore, ModelContext, ModelContextKind, ModelPartition};
use crate::tmdl::{Expression, Kind, Row, Value};
use crate::{Error, List};

use super::{Block, Blocks, Decoder, MODES, choice, declared_name};

const BODY: Use = Use::Ignore(Ignore::ModelRemainsInPlace);

pub(super) fn partition(
    d: &mut Decoder<'_>,
    root: Block<'_>,
    name: &str,
    expression: Option<Expression<'_>>,
) -> Result<ModelPartition, Error> {
    const PATH: &str = "/table/partition";
    let mut out = ModelPartition {
        status: d.status(root.row.at, PATH)?,
        name: declared_name(d.b, name)?,
        mode: None,
    };
    d.scan.tmdl(Use::Read, 1);
    if expression.is_some() {
        d.scan.tmdl(BODY, 1);
    }
    let mut blocks = Blocks(root.children);
    while let Some(block) = blocks.next(d.b)? {
        if block.has_property("mode") {
            d.property(
                block,
                "/table/partition/mode",
                &mut out.status,
                &mut out.mode,
                |b, value| {
                    if let Value::Scalar(raw) = value
                        && raw.eq_ignore_ascii_case("default")
                    {
                        b.text("default").map(Some)
                    } else {
                        choice(b, value, MODES)
                    }
                },
            )?;
        } else if is_body(
            block,
            &["source", "expression", "query", "entity", "dataSource"],
        ) {
            d.note(block, BODY)?;
        } else {
            d.unmapped(block, PATH)?;
        }
    }
    Ok(out)
}

pub(in crate::model) fn context(
    d: &mut Decoder<'_>,
    rows: &[Row<'_>],
    kind: ModelContextKind,
) -> Result<List<ModelContext>, Error> {
    let (declaration, path) = match kind {
        ModelContextKind::Role => ("role", "/role"),
        ModelContextKind::Culture => ("cultureInfo", "/cultureInfo"),
        ModelContextKind::Perspective => ("perspective", "/perspective"),
        ModelContextKind::Expression => ("expression", "/expression"),
        ModelContextKind::DataSource => ("dataSource", "/dataSource"),
    };
    let mut result = List::default();
    let mut roots = Blocks(rows);
    while let Some(root) = roots.next(d.b)? {
        let Kind::Declaration {
            key,
            name: Some(name),
            expression,
            reference: false,
        } = root.row.kind
        else {
            d.unmapped(root, "")?;
            continue;
        };
        if !key.eq_ignore_ascii_case(declaration) {
            d.unmapped(root, "")?;
            continue;
        }
        let mut out = ModelContext {
            kind,
            status: d.status(root.row.at, path)?,
            name: declared_name(d.b, name)?,
            role_filters: (kind == ModelContextKind::Role).then_some(0),
            qna_only: false,
        };
        if matches!(
            kind,
            ModelContextKind::Culture | ModelContextKind::Expression | ModelContextKind::DataSource
        ) {
            d.scan.tmdl(Use::Read, 1);
            d.scan.tmdl(BODY, u64::from(expression.is_some()));
        } else {
            d.declaration(root, &mut out.status, path, expression)?;
        }
        let (mut bodies, mut qna) = (Blocks(root.children), None);
        while let Some(block) = bodies.next(d.b)? {
            if let Some(count) = &mut out.role_filters
                && let Kind::Declaration {
                    key,
                    name: Some(_),
                    expression,
                    reference: false,
                    ..
                } = block.row.kind
                && key.eq_ignore_ascii_case("tablePermission")
            {
                let mut has_filter = expression.is_some();
                d.scan.tmdl(Use::Read, 1);
                d.scan.tmdl(BODY, u64::from(expression.is_some()));
                let mut properties = Blocks(block.children);
                while let Some(property) = properties.next(d.b)? {
                    has_filter |= property.has_property("filterExpression");
                    d.note(property, BODY)?;
                }
                *count += u64::from(has_filter);
            } else if ignore_body(kind, block) {
                qna = Some(qna.is_none() && expression.is_none() && qna_metadata(block));
                d.note(block, BODY)?;
            } else {
                d.unmapped(block, path)?;
            }
        }
        out.qna_only = kind == ModelContextKind::Culture && qna == Some(true);
        d.b.list_push(&mut result, out)?;
    }
    Ok(result)
}

fn qna_metadata(block: Block<'_>) -> bool {
    let expression = match block.row.kind {
        Kind::Property { value, .. } => matches!(value, Value::Expression(_)),
        Kind::Declaration {
            name, expression, ..
        } => name.is_none() && expression.is_some(),
        Kind::Description => false,
    };
    expression
        && is_body(block, &["linguisticMetadata"])
        && match block.children {
            [] => true,
            [row] => {
                matches!(row.kind, Kind::Property { key, value } if key == "contentType" && matches!(value, Value::Scalar("json")))
            }
            _ => false,
        }
}

fn ignore_body(kind: ModelContextKind, body: Block<'_>) -> bool {
    let names: &[&str] = match kind {
        ModelContextKind::Role => &[
            "modelPermission",
            "member",
            "members",
            "roleMember",
            "windowsModelRoleMember",
            "externalModelRoleMember",
        ],
        ModelContextKind::Perspective => &["perspectiveTable"],
        ModelContextKind::Culture | ModelContextKind::Expression | ModelContextKind::DataSource => {
            return !matches!(body.row.kind, Kind::Description);
        }
    };
    is_body(body, names)
}

fn is_body(block: Block<'_>, names: &[&str]) -> bool {
    let key = match block.row.kind {
        Kind::Description => return false,
        Kind::Property { key, .. } | Kind::Declaration { key, .. } => key,
    };
    names.iter().any(|name| key.eq_ignore_ascii_case(name))
}
