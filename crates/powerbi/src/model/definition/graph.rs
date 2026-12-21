use crate::decode::Use;
use crate::error::Reason;
use crate::inventory::{
    Disposition, ModelColumnRef, ModelHierarchy, ModelLevel, ModelRelationship,
};
use crate::tmdl::{self, Expression, Kind, Row, Value};
use crate::{Error, List};

use super::{Block, Blocks, Decoder, boolean, choice, declared_name};

pub(super) fn hierarchy(
    d: &mut Decoder<'_>,
    root: Block<'_>,
    name: &str,
    expression: Option<Expression<'_>>,
) -> Result<ModelHierarchy, Error> {
    const PATH: &str = "/table/hierarchy";
    let mut out = ModelHierarchy {
        status: d.status(root.row.at, PATH)?,
        name: declared_name(d.b, name)?,
        hidden: None,
        levels: List::default(),
    };
    d.declaration(root, &mut out.status, PATH, expression)?;
    let mut blocks = Blocks(root.children);
    while let Some(block) = blocks.next(d.b)? {
        match block.row.kind {
            Kind::Declaration {
                key,
                name: Some(name),
                expression,
                reference: false,
            } if key.eq_ignore_ascii_case("level") => {
                let level = level(d, block, name, expression)?;
                d.b.list_push(&mut out.levels, level)?;
            }
            _ if block.has_property("isHidden") => {
                d.property(
                    block,
                    "/table/hierarchy/isHidden",
                    &mut out.status,
                    &mut out.hidden,
                    boolean,
                )?;
            }
            _ => d.unmapped(block, PATH)?,
        }
    }
    if out.levels.is_empty() && out.status.read {
        d.refuse(Reason::Invalid, &mut out.status, root.row.at, PATH)?;
    }
    Ok(out)
}

fn level(
    d: &mut Decoder<'_>,
    root: Block<'_>,
    name: &str,
    expression: Option<Expression<'_>>,
) -> Result<ModelLevel, Error> {
    const PATH: &str = "/table/hierarchy/level";
    const COLUMN: &str = "/table/hierarchy/level/column";
    let mut out = ModelLevel {
        status: d.status(root.row.at, PATH)?,
        name: declared_name(d.b, name)?,
        column: None,
    };
    d.declaration(root, &mut out.status, PATH, expression)?;
    let mut blocks = Blocks(root.children);
    while let Some(block) = blocks.next(d.b)? {
        if block.has_property("column") {
            d.column_reference(block, COLUMN, &mut out.status, &mut out.column, false)?;
        } else {
            d.unmapped(block, PATH)?;
        }
    }
    if out.column.is_none() && out.status.read {
        d.refuse(Reason::Invalid, &mut out.status, root.row.at, COLUMN)?;
    }
    Ok(out)
}

pub(in crate::model) fn relationships(
    d: &mut Decoder<'_>,
    rows: &[Row<'_>],
    _: &mut Disposition,
) -> Result<List<ModelRelationship>, Error> {
    let mut out = List::default();
    let mut blocks = Blocks(rows);
    while let Some(block) = blocks.next(d.b)? {
        match block.row.kind {
            Kind::Declaration {
                key,
                name: Some(name),
                expression,
                reference: false,
            } if key.eq_ignore_ascii_case("relationship") => {
                let relation = relationship(d, block, name, expression)?;
                d.b.list_push(&mut out, relation)?;
            }
            _ => d.unmapped(block, "")?,
        }
    }
    Ok(out)
}

fn relationship(
    d: &mut Decoder<'_>,
    root: Block<'_>,
    name: &str,
    expression: Option<Expression<'_>>,
) -> Result<ModelRelationship, Error> {
    const PATH: &str = "/relationship";
    const FROM: &str = "/relationship/fromColumn";
    const TO: &str = "/relationship/toColumn";
    const CARDINALITIES: &[&str] = &["one", "many"];
    const DIRECTIONS: &[&str] = &["oneDirection", "bothDirections", "automatic"];
    let mut out = ModelRelationship {
        status: d.status(root.row.at, PATH)?,
        name: declared_name(d.b, name)?,
        from_column: None,
        to_column: None,
        from_cardinality: None,
        to_cardinality: None,
        active: None,
        cross_filtering_behavior: None,
    };
    d.declaration(root, &mut out.status, PATH, expression)?;
    let mut blocks = Blocks(root.children);
    while let Some(block) = blocks.next(d.b)? {
        let status = &mut out.status;
        if block.has_property("fromColumn") {
            d.column_reference(block, FROM, status, &mut out.from_column, true)?;
        } else if block.has_property("toColumn") {
            d.column_reference(block, TO, status, &mut out.to_column, true)?;
        } else if block.has_property("fromCardinality") {
            d.property(
                block,
                "/relationship/fromCardinality",
                status,
                &mut out.from_cardinality,
                |b, v| choice(b, v, CARDINALITIES),
            )?;
        } else if block.has_property("toCardinality") {
            d.property(
                block,
                "/relationship/toCardinality",
                status,
                &mut out.to_cardinality,
                |b, v| choice(b, v, CARDINALITIES),
            )?;
        } else if block.has_property("isActive") {
            d.property(
                block,
                "/relationship/isActive",
                status,
                &mut out.active,
                boolean,
            )?;
        } else if block.has_property("crossFilteringBehavior") {
            d.property(
                block,
                "/relationship/crossFilteringBehavior",
                status,
                &mut out.cross_filtering_behavior,
                |b, v| choice(b, v, DIRECTIONS),
            )?;
        } else {
            d.unmapped(block, PATH)?;
        }
    }
    let check_missing = out.status.read;
    for (column, path) in [(&out.from_column, FROM), (&out.to_column, TO)] {
        if check_missing && column.is_none() {
            d.refuse(Reason::Invalid, &mut out.status, root.row.at, path)?;
        }
    }
    Ok(out)
}

impl Decoder<'_> {
    pub(super) fn declaration(
        &mut self,
        root: Block<'_>,
        status: &mut Disposition,
        path: &'static str,
        expression: Option<Expression<'_>>,
    ) -> Result<(), Error> {
        self.scan.tmdl(Use::Read, 1);
        if expression.is_some() {
            self.scan.tmdl(Use::Unhandled, 1);
            self.refuse(Reason::Unsupported, status, root.row.at, path)?;
        }
        Ok(())
    }

    fn column_reference(
        &mut self,
        node: Block<'_>,
        path: &'static str,
        status: &mut Disposition,
        target: &mut Option<ModelColumnRef>,
        require_table: bool,
    ) -> Result<(), Error> {
        let invalid = if target.is_some() {
            Reason::Duplicate
        } else if let Kind::Property {
            value: Value::Scalar(raw),
            ..
        } = node.row.kind
            && node.children.is_empty()
        {
            self.b.work(raw.len().saturating_mul(2))?;
            if let Some((table, column)) = tmdl::qualified_name(raw)
                && (!require_table || table.is_some())
            {
                *target = Some(ModelColumnRef {
                    table: table.map(|name| declared_name(self.b, name)).transpose()?,
                    column: declared_name(self.b, column)?,
                    position: self.b.location(self.doc, node.row.at, path)?,
                });
                self.scan.tmdl(Use::Read, 1);
                return Ok(());
            }
            Reason::Invalid
        } else {
            Reason::Invalid
        };
        self.note(node, Use::Unhandled)?;
        self.refuse(invalid, status, node.row.at, path)
    }
}
