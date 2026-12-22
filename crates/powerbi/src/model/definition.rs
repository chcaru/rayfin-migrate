use rfm_ir::DocumentPath;

use crate::budget::{At, Budget};
use crate::decode::{Scan, Use};
use crate::error::Reason;
use crate::inventory::{
    Disposition, Ignore, ModelColumn, ModelHierarchy, ModelMeasure, ModelPartition, ModelTableRef,
};
use crate::tmdl::{self, Expression, Kind, Row, Value};
use crate::{Error, Limit, List, Text};

mod context;
mod graph;
pub(super) use self::{context::context, graph::relationships};

const DATA_TYPES: &[&str] = &[
    "automatic",
    "string",
    "int64",
    "double",
    "dateTime",
    "decimal",
    "boolean",
    "binary",
    "unknown",
    "variant",
];
const MODES: &[&str] = &["import", "directQuery", "dual", "directLake"];
const AGGREGATES: &[&str] = &[
    "default",
    "none",
    "sum",
    "min",
    "max",
    "count",
    "average",
    "distinctCount",
];

pub(super) struct Decoder<'a> {
    pub(super) b: &'a Budget,
    pub(super) scan: &'a mut Scan,
    pub(super) doc: &'a DocumentPath,
}

#[derive(Default)]
pub(super) struct Database {
    pub(super) name: Option<Text>,
    pub(super) compatibility_level: Option<u64>,
}

#[derive(Default)]
pub(super) struct Definition {
    pub(super) name: Option<Text>,
    pub(super) culture: Option<Text>,
    pub(super) default_mode: Option<Text>,
    pub(super) table_order: List<ModelTableRef>,
}

#[derive(Default)]
pub(super) struct Table {
    pub(super) name: Option<Text>,
    pub(super) hidden: Option<bool>,
    pub(super) calculation_group: bool,
    pub(super) columns: List<ModelColumn>,
    pub(super) measures: List<ModelMeasure>,
    pub(super) hierarchies: List<ModelHierarchy>,
    pub(super) partitions: List<ModelPartition>,
}

pub(super) fn database(
    d: &mut Decoder<'_>,
    rows: &[Row<'_>],
    status: &mut Disposition,
) -> Result<Database, Error> {
    const PATH: &str = "/database";
    const LEVEL: &str = "/database/compatibilityLevel";
    let mut out = Database::default();
    let mut seen = false;
    let mut roots = Blocks(rows);
    while let Some(root) = roots.next(d.b)? {
        if d.root(root, "database", PATH, &mut seen, &mut out.name, status)? {
            let mut properties = Blocks(root.children);
            while let Some(block) = properties.next(d.b)? {
                if block.has_property("compatibilityLevel") {
                    d.property(
                        block,
                        LEVEL,
                        status,
                        &mut out.compatibility_level,
                        |b, value| {
                            if let Value::Scalar(raw) = value {
                                b.unsigned_integer(raw)
                            } else {
                                Ok(None)
                            }
                        },
                    )?;
                    if out.compatibility_level.is_some_and(|level| level < 1200) {
                        d.refuse(Reason::Version, status, block.row.at, LEVEL)?;
                    }
                } else {
                    d.unmapped(block, PATH)?;
                }
            }
        }
    }
    if !seen || (out.compatibility_level.is_none() && status.read) {
        d.root_refusal(status, Reason::Invalid)?;
    }
    Ok(out)
}

pub(super) fn definition(
    d: &mut Decoder<'_>,
    rows: &[Row<'_>],
    status: &mut Disposition,
) -> Result<Definition, Error> {
    const PATH: &str = "/model";
    let mut out = Definition::default();
    let mut seen = false;
    let mut roots = Blocks(rows);
    while let Some(root) = roots.next(d.b)? {
        if d.table_ref(root, &mut out.table_order)? {
            continue;
        }
        if d.root(root, "model", PATH, &mut seen, &mut out.name, status)? {
            let mut properties = Blocks(root.children);
            while let Some(block) = properties.next(d.b)? {
                if block.has_property("culture") {
                    d.property(block, "/model/culture", status, &mut out.culture, text)?;
                } else if block.has_property("defaultMode") {
                    d.property(
                        block,
                        "/model/defaultMode",
                        status,
                        &mut out.default_mode,
                        |b, v| choice(b, v, MODES),
                    )?;
                } else if !d.table_ref(block, &mut out.table_order)? {
                    d.unmapped(block, PATH)?;
                }
            }
        }
    }
    if !seen {
        d.root_refusal(status, Reason::Invalid)?;
    }
    Ok(out)
}

pub(super) fn table(
    d: &mut Decoder<'_>,
    rows: &[Row<'_>],
    status: &mut Disposition,
) -> Result<Table, Error> {
    const PATH: &str = "/table";
    let mut out = Table::default();
    let mut seen = false;
    let mut roots = Blocks(rows);
    while let Some(root) = roots.next(d.b)? {
        if matches!(root.row.kind, Kind::Declaration { key, reference: true, .. } if key.eq_ignore_ascii_case("table"))
        {
            d.note(root, Use::Unhandled)?;
            d.refuse(Reason::Unsupported, status, root.row.at, PATH)?;
        } else if d.root(root, "table", PATH, &mut seen, &mut out.name, status)? {
            let mut children = Blocks(root.children);
            while let Some(block) = children.next(d.b)? {
                match block.row.kind {
                    Kind::Declaration { key, .. } | Kind::Property { key, .. }
                        if key.eq_ignore_ascii_case("calculationGroup") =>
                    {
                        out.calculation_group = true;
                        d.unmapped(block, PATH)?;
                    }
                    Kind::Declaration {
                        key,
                        name: Some(name),
                        expression,
                        reference: false,
                    } if key.eq_ignore_ascii_case("column") => {
                        let column = column(d, block, name, expression)?;
                        d.b.list_push(&mut out.columns, column)?;
                    }
                    Kind::Declaration {
                        key,
                        name: Some(name),
                        expression,
                        reference: false,
                    } if key.eq_ignore_ascii_case("measure") => {
                        let measure = measure(d, block, name, expression)?;
                        d.b.list_push(&mut out.measures, measure)?;
                    }
                    Kind::Declaration {
                        key,
                        name: Some(name),
                        expression,
                        reference: false,
                    } if key.eq_ignore_ascii_case("hierarchy") => {
                        let hierarchy = graph::hierarchy(d, block, name, expression)?;
                        d.b.list_push(&mut out.hierarchies, hierarchy)?;
                    }
                    Kind::Declaration {
                        key,
                        name: Some(name),
                        expression,
                        reference: false,
                    } if key.eq_ignore_ascii_case("partition") => {
                        let partition = context::partition(d, block, name, expression)?;
                        d.b.list_push(&mut out.partitions, partition)?;
                    }
                    _ if block.has_property("isHidden") => {
                        d.property(block, "/table/isHidden", status, &mut out.hidden, boolean)?;
                    }
                    _ => d.unmapped(block, PATH)?,
                }
            }
        }
    }
    if !seen && status.read {
        d.root_refusal(status, Reason::Invalid)?;
    }
    Ok(out)
}

fn column(
    d: &mut Decoder<'_>,
    root: Block<'_>,
    name: &str,
    expression: Option<Expression<'_>>,
) -> Result<ModelColumn, Error> {
    const PATH: &str = "/table/column";
    let mut out = ModelColumn {
        status: d.status(root.row.at, PATH)?,
        name: declared_name(d.b, name)?,
        expression: None,
        data_type: None,
        hidden: None,
        keep_unique_rows: false,
        field_parameter: false,
        data_category: None,
        summarize_by: None,
        sort_by_column: None,
        format_string: None,
    };
    d.scan.tmdl(Use::Read, 1);
    if let Some(expression) = expression {
        out.expression = Some(expression.retain(d.b)?);
        d.scan.tmdl(Use::Generic, 1);
    }
    let mut properties = Blocks(root.children);
    while let Some(block) = properties.next(d.b)? {
        match block.row.kind {
            Kind::Property { key, value } if key.eq_ignore_ascii_case("keepUniqueRows") => {
                out.keep_unique_rows |= boolean(d.b, value)? != Some(false);
            }
            Kind::Declaration {
                key,
                name: Some(name),
                ..
            } if key.eq_ignore_ascii_case("extendedProperty")
                && name
                    .trim_matches('\'')
                    .eq_ignore_ascii_case("ParameterMetadata") =>
            {
                out.field_parameter = true;
            }
            _ => {}
        }
        let status = &mut out.status;
        if block.has_property("dataType") {
            d.property(
                block,
                "/table/column/dataType",
                status,
                &mut out.data_type,
                |b, v| choice(b, v, DATA_TYPES),
            )?;
        } else if block.has_property("isHidden") {
            d.property(
                block,
                "/table/column/isHidden",
                status,
                &mut out.hidden,
                boolean,
            )?;
        } else if block.has_property("dataCategory") {
            d.property(
                block,
                "/table/column/dataCategory",
                status,
                &mut out.data_category,
                text,
            )?;
        } else if block.has_property("summarizeBy") {
            d.property(
                block,
                "/table/column/summarizeBy",
                status,
                &mut out.summarize_by,
                |b, v| choice(b, v, AGGREGATES),
            )?;
        } else if block.has_property("sortByColumn") {
            d.property(
                block,
                "/table/column/sortByColumn",
                status,
                &mut out.sort_by_column,
                name_value,
            )?;
        } else if block.has_property("formatString") {
            d.property(
                block,
                "/table/column/formatString",
                status,
                &mut out.format_string,
                text,
            )?;
        } else if block.has_property("expression") {
            d.property_with(
                block,
                "/table/column/expression",
                status,
                &mut out.expression,
                Use::Generic,
                expression_text,
            )?;
        } else {
            d.unmapped(block, PATH)?;
        }
    }
    Ok(out)
}

fn measure(
    d: &mut Decoder<'_>,
    root: Block<'_>,
    name: &str,
    expression: Option<Expression<'_>>,
) -> Result<ModelMeasure, Error> {
    const PATH: &str = "/table/measure";
    let mut out = ModelMeasure {
        status: d.status(root.row.at, PATH)?,
        name: declared_name(d.b, name)?,
        expression: None,
        data_type: None,
        hidden: None,
        format_string: None,
        has_dynamic_format: false,
    };
    d.scan.tmdl(Use::Read, 1);
    if let Some(expression) = expression {
        out.expression = Some(expression.retain(d.b)?);
        d.scan.tmdl(Use::Generic, 1);
    }
    let mut properties = Blocks(root.children);
    while let Some(block) = properties.next(d.b)? {
        let status = &mut out.status;
        if block.has_property("dataType") {
            d.property(
                block,
                "/table/measure/dataType",
                status,
                &mut out.data_type,
                |b, v| choice(b, v, DATA_TYPES),
            )?;
        } else if block.has_property("isHidden") {
            d.property(
                block,
                "/table/measure/isHidden",
                status,
                &mut out.hidden,
                boolean,
            )?;
        } else if block.has_property("formatString") {
            d.property(
                block,
                "/table/measure/formatString",
                status,
                &mut out.format_string,
                text,
            )?;
        } else if block.has_property("expression") {
            d.property_with(
                block,
                "/table/measure/expression",
                status,
                &mut out.expression,
                Use::Generic,
                expression_text,
            )?;
        } else {
            if matches!(block.row.kind, Kind::Property { key, .. } | Kind::Declaration { key, .. }
                if key.eq_ignore_ascii_case("formatStringDefinition"))
            {
                out.has_dynamic_format = true;
            }
            d.unmapped(block, PATH)?;
        }
    }
    if out.expression.is_none() && out.status.read {
        d.refuse(
            Reason::Invalid,
            &mut out.status,
            root.row.at,
            "/table/measure/expression",
        )?;
    }
    Ok(out)
}

#[derive(Clone, Copy)]
struct Block<'a> {
    row: &'a Row<'a>,
    children: &'a [Row<'a>],
}

impl Block<'_> {
    fn has_property(self, expected: &str) -> bool {
        matches!(self.row.kind, Kind::Property { key, .. } if key.eq_ignore_ascii_case(expected))
    }
}

struct Blocks<'a>(&'a [Row<'a>]);

impl<'a> Blocks<'a> {
    fn next(&mut self, b: &Budget) -> Result<Option<Block<'a>>, Limit> {
        let Some((row, rest)) = self.0.split_first() else {
            return Ok(None);
        };
        b.step(1)?;
        let mut n = 0;
        for child in b.visits(rest) {
            if child?.depth <= row.depth {
                break;
            }
            n += 1;
        }
        let (children, tail) = rest.split_at(n);
        self.0 = tail;
        Ok(Some(Block { row, children }))
    }
}

impl Decoder<'_> {
    fn status(&self, at: At, path: &'static str) -> Result<Disposition, Limit> {
        Ok(Disposition {
            read: true,
            refused_by: None,
            position: self.b.location(self.doc, at, path)?,
        })
    }

    fn root(
        &mut self,
        node: Block<'_>,
        expected: &str,
        path: &'static str,
        seen: &mut bool,
        target: &mut Option<Text>,
        status: &mut Disposition,
    ) -> Result<bool, Error> {
        let (raw, assigned) = match node.row.kind {
            Kind::Declaration {
                key,
                name,
                expression,
                reference: false,
            } if key.eq_ignore_ascii_case(expected)
                && (name.is_some() || (expected != "table" && expression.is_none())) =>
            {
                (name, expression.is_some())
            }
            Kind::Property {
                key,
                value: Value::Flag,
            } if expected != "table" && key.eq_ignore_ascii_case(expected) => (None, false),
            _ => {
                self.unmapped(node, path)?;
                return Ok(false);
            }
        };
        if std::mem::replace(seen, true) {
            self.note(node, Use::Unhandled)?;
            self.refuse(Reason::Duplicate, status, node.row.at, path)?;
            return Ok(false);
        }
        status.position = self.b.location(self.doc, node.row.at, path)?;
        *target = raw.map(|name| declared_name(self.b, name)).transpose()?;
        self.scan.tmdl(Use::Read, 1);
        if assigned {
            self.scan.tmdl(Use::Unhandled, 1);
            self.refuse(Reason::Unsupported, status, node.row.at, path)?;
        }
        Ok(true)
    }

    fn table_ref(
        &mut self,
        node: Block<'_>,
        refs: &mut List<ModelTableRef>,
    ) -> Result<bool, Error> {
        const PATH: &str = "/model/ref/table";
        let Kind::Declaration {
            key,
            name: Some(name),
            reference: true,
            ..
        } = node.row.kind
        else {
            return Ok(false);
        };
        if !key.eq_ignore_ascii_case("table") {
            return Ok(false);
        }
        if !node.children.is_empty() {
            self.unhandled(node, PATH, Reason::Unsupported)?;
            return Ok(true);
        }
        let name = declared_name(self.b, name)?;
        let status = self.status(node.row.at, PATH)?;
        self.b.list_push(refs, ModelTableRef { name, status })?;
        self.scan.tmdl(Use::Read, 1);
        Ok(true)
    }

    fn property<T>(
        &mut self,
        node: Block<'_>,
        path: &'static str,
        status: &mut Disposition,
        target: &mut Option<T>,
        parse: impl FnOnce(&Budget, Value<'_>) -> Result<Option<T>, Limit>,
    ) -> Result<(), Error> {
        self.property_with(node, path, status, target, Use::Read, parse)
    }

    fn property_with<T>(
        &mut self,
        node: Block<'_>,
        path: &'static str,
        status: &mut Disposition,
        target: &mut Option<T>,
        used: Use,
        parse: impl FnOnce(&Budget, Value<'_>) -> Result<Option<T>, Limit>,
    ) -> Result<(), Error> {
        let fail = if target.is_some() {
            Reason::Duplicate
        } else if let Kind::Property { value, .. } = node.row.kind
            && node.children.is_empty()
            && let Some(parsed) = parse(self.b, value)?
        {
            *target = Some(parsed);
            self.scan.tmdl(used, 1);
            return Ok(());
        } else {
            Reason::Invalid
        };
        self.note(node, Use::Unhandled)?;
        self.refuse(fail, status, node.row.at, path)
    }

    fn root_refusal(&mut self, status: &mut Disposition, reason: Reason) -> Result<(), Error> {
        self.scan.refuse_entry(self.b, status, reason)
    }

    fn refuse(
        &mut self,
        reason: Reason,
        status: &mut Disposition,
        at: At,
        path: &'static str,
    ) -> Result<(), Error> {
        let p = self.b.location(self.doc, at, path)?;
        self.scan.issue(self.b, reason, &p, status.read)?;
        status.refuse(reason.code());
        Ok(())
    }

    fn unmapped(&mut self, node: Block<'_>, path: &'static str) -> Result<(), Error> {
        let (key, nameless) = match node.row.kind {
            Kind::Description => return self.note(node, Use::Ignore(Ignore::AuthoringMetadata)),
            Kind::Property { key, .. }
                if node.children.is_empty()
                    && [
                        "description",
                        "displayFolder",
                        "lineageTag",
                        "sourceLineageTag",
                    ]
                    .iter()
                    .any(|word| key.eq_ignore_ascii_case(word)) =>
            {
                return self.note(node, Use::Ignore(Ignore::AuthoringMetadata));
            }
            Kind::Property { key, value } => (key, !matches!(value, Value::Scalar(_))),
            Kind::Declaration { key, name, .. } => (key, name.is_none()),
        };
        let reason = if tmdl::field_or_table(key) {
            if nameless {
                Reason::Invalid
            } else {
                Reason::Unsupported
            }
        } else if [
            "hierarchy",
            "role",
            "cultureInfo",
            "perspective",
            "expression",
            "dataSource",
            "function",
            "relationship",
            "partition",
            "level",
            "ordinal",
            "securityFilteringBehavior",
            "joinOnDateBehavior",
            "relyOnReferentialIntegrity",
            "calculationGroup",
            "refreshPolicy",
            "formatStringDefinition",
            "sourceColumn",
            "annotation",
        ]
        .iter()
        .any(|word| key.eq_ignore_ascii_case(word))
        {
            Reason::Unsupported
        } else {
            Reason::Unhandled
        };
        self.unhandled(node, path, reason)
    }

    fn unhandled(
        &mut self,
        node: Block<'_>,
        path: &'static str,
        reason: Reason,
    ) -> Result<(), Error> {
        self.note(node, Use::Unhandled)?;
        let p = self.b.location(self.doc, node.row.at, path)?;
        self.scan.issue(self.b, reason, &p, false)?;
        Ok(())
    }

    fn note(&mut self, node: Block<'_>, use_as: Use) -> Result<(), Error> {
        let mut n = node.row.units();
        for child in self.b.visits(node.children) {
            n += child?.units();
        }
        self.scan.tmdl(use_as, n);
        Ok(())
    }
}

fn declared_name(b: &Budget, raw: &str) -> Result<Text, Error> {
    if raw.starts_with('\'') {
        b.quoted_literal(raw)?
            .ok_or(Reason::CoverageInvariant.into())
    } else {
        Ok(b.text(raw)?)
    }
}

fn name_value(b: &Budget, value: Value<'_>) -> Result<Option<Text>, Limit> {
    let Value::Scalar(raw) = value else {
        return Ok(None);
    };
    b.work(raw.len())?;
    match tmdl::name_token(raw) {
        Some((name, "")) if name.starts_with('\'') => b.quoted_literal(name),
        Some((name, "")) => b.text(name).map(Some),
        _ => Ok(None),
    }
}

fn boolean(_: &Budget, value: Value<'_>) -> Result<Option<bool>, Limit> {
    Ok(match value {
        Value::Flag => Some(true),
        Value::Scalar(raw) if raw.eq_ignore_ascii_case("true") => Some(true),
        Value::Scalar(raw) if raw.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    })
}

fn choice(b: &Budget, value: Value<'_>, accepted: &[&str]) -> Result<Option<Text>, Limit> {
    let Value::Scalar(raw) = value else {
        return Ok(None);
    };
    accepted
        .iter()
        .find(|word| word.eq_ignore_ascii_case(raw))
        .map(|word| b.text(word))
        .transpose()
}

fn text(b: &Budget, value: Value<'_>) -> Result<Option<Text>, Limit> {
    let Value::Scalar(raw) = value else {
        return Ok(None);
    };
    if let Some(decoded) = b.doubled_quote(raw, '"')? {
        return Ok(Some(decoded));
    }
    b.text(raw).map(Some)
}

fn expression_text(b: &Budget, value: Value<'_>) -> Result<Option<Text>, Limit> {
    if let Value::Expression(expr) = value {
        expr.retain(b).map(Some)
    } else {
        Ok(None)
    }
}
