use roxmltree::{Attribute, Node};

use crate::names::decode_name;
use crate::objects::{self, DATA_MACROS, METADATA, TABLE_DATA};
use crate::tables::{MAX_SUB_FIELD_DEPTH, table_element};
use crate::xml::{self, APPLICATION, DATA_MACROS as MACRO_NS, OD, PACKAGE_REL, TEMPLATE, XSD};
use crate::{Part, PartKind, document_path};
use rfm_bounded::budget::{Budget, Spent};

#[derive(Clone, Copy)]
pub(super) enum Shape {
    Schema(Option<roxmltree::NodeId>),
    Table,
    Field(u8),
    ComplexType(u8),
    FieldSequence(u8),
    TableAnnotation,
    FieldAnnotation,
    TableAppInfo,
    FieldAppInfo,
    SimpleType,
    Restriction,
    Facet,
    Index,
    RowsRoot,
    RowsData,
    Row,
    NavRoot,
    NavData,
    NavObject,
    Template,
    Relationships,
    RelationshipRow,
    Metadata,
    Link,
    DataMacros,
    DataMacro,
    ObjectRelationships,
    ObjectRelationship,
    Leaf,
}

pub(super) enum Element {
    Typed(Shape),
    Generic,
    Ignore(&'static str),
    Unhandled,
}

pub(super) enum Attr {
    Typed,
    Generic,
    Ignore(&'static str),
    Unhandled,
}

const NAME_MAP: &str = "the name cache of Access's name autocorrect feature";
const SAVED_AT: &str =
    "the time of saving: the only content that differs between two saves of one database";
const ROW_VALUES: &str = "later: row values are read by the data slice";

type Name<'a> = (Option<&'a str>, &'a str);

fn tag<'a>(node: Node<'a, '_>) -> Name<'a> {
    let tag = node.tag_name();
    (tag.namespace(), tag.name())
}

pub(super) fn root(budget: &Budget, part: &Part, node: Node<'_, '_>) -> Result<Element, Spent> {
    use Element::{Ignore, Typed, Unhandled};
    use Shape as S;

    let name = part.name.as_str();
    budget.work(name.len())?;
    Ok(match (part.kind, tag(node)) {
        (PartKind::Table, (Some(XSD), "schema")) => Typed(S::Schema(
            table_element(budget, node)?.map(|table| table.id()),
        )),
        (PartKind::TableRows, (None, "root")) => Typed(S::RowsRoot),
        (PartKind::NavigationPane, (None, "root")) => Typed(S::NavRoot),
        (PartKind::Template, (Some(TEMPLATE), "Template")) => Typed(S::Template),
        (PartKind::Relationships, (None, "dataroot")) => Typed(S::Relationships),
        (PartKind::ObjectProperties, (Some(METADATA), "AccessObject"))
            if objects::is_metadata(part) =>
        {
            Typed(S::Metadata)
        }
        (PartKind::ObjectProperties, _) if name.ends_with("_Properties.axl") => Ignore(
            "later: properties of a form or report as an object (theme, publishing flags, identifiers)",
        ),
        (PartKind::LinkedTable, (Some(APPLICATION), "LinkedTable")) => Typed(S::Link),
        (PartKind::DataMacro, (Some(MACRO_NS), "DataMacros")) => Typed(S::DataMacros),
        (PartKind::DatabaseProperties, _) => Ignore(
            "later: properties of the database file (version, navigation pane settings, theme, project name)",
        ),
        (PartKind::CodeReferences, _) => Ignore(
            "later: the libraries the database's code refers to, for the code and macros slice",
        ),
        (PartKind::Packaging, (Some(PACKAGE_REL), "Relationships"))
            if objects::relationship_owner(name).is_some() =>
        {
            Typed(S::ObjectRelationships)
        }
        (PartKind::Packaging, _) if objects::relationship_owner(name).is_none() => Ignore(
            "packaging of the archive: content types, relationships between parts, document properties",
        ),
        _ => Unhandled,
    })
}

pub(super) fn child(
    budget: &Budget,
    parent: Shape,
    node: Node<'_, '_>,
    row_name: Option<&str>,
) -> Result<Element, Spent> {
    use Element::{Generic, Ignore, Typed, Unhandled};
    use Shape as S;

    Ok(match (parent, tag(node)) {
        (S::Schema(_), (Some(XSD), "element"))
            if xml::attr(budget, node, "name")? == Some("dataroot") =>
        {
            Ignore("declares the element that wraps the rows in the rows part")
        }
        (S::Schema(Some(table)), (Some(XSD), "element")) if node.id() == table => Typed(S::Table),
        (S::Table, (Some(XSD), "annotation")) => Typed(S::TableAnnotation),
        (S::Field(_), (Some(XSD), "annotation")) => Typed(S::FieldAnnotation),
        (S::TableAnnotation, (Some(XSD), "appinfo")) => Typed(S::TableAppInfo),
        (S::FieldAnnotation, (Some(XSD), "appinfo")) => Typed(S::FieldAppInfo),
        (S::TableAppInfo, (Some(OD), "index")) => Typed(S::Index),
        (S::TableAppInfo, (Some(OD), "tableProperty"))
        | (S::FieldAppInfo, (Some(OD), "fieldProperty")) => {
            if xml::attr(budget, node, "name")? == Some("GUID") {
                Ignore("an identifier Access assigns to the object")
            } else {
                Generic
            }
        }
        (S::Table, (Some(XSD), "complexType")) => Typed(S::ComplexType(0)),
        (S::Field(depth), (Some(XSD), "complexType")) => Typed(S::ComplexType(depth + 1)),
        (S::ComplexType(depth), (Some(XSD), "sequence")) => Typed(S::FieldSequence(depth)),
        (S::FieldSequence(depth), (Some(XSD), "element")) if depth <= MAX_SUB_FIELD_DEPTH => {
            Typed(S::Field(depth))
        }
        (S::FieldSequence(_), (Some(XSD), "element")) => {
            Ignore("sub-fields deeper than the inventory limit")
        }
        (S::Field(_), (Some(XSD), "simpleType")) => Typed(S::SimpleType),
        (S::SimpleType, (Some(XSD), "restriction")) => Typed(S::Restriction),
        (S::Restriction, (Some(XSD), "maxLength" | "totalDigits" | "fractionDigits")) => {
            Typed(S::Facet)
        }
        (S::RowsRoot, (Some(XSD), "schema")) => {
            Ignore("a copy of the table's schema; the schema is read from the table's schema part")
        }
        (S::RowsRoot, (None, "dataroot")) => Typed(S::RowsData),
        (S::RowsData, (None, name)) => {
            if let Some(row_name) = row_name {
                let name = decode_name(budget, name)?;
                budget.work(name.len())?;
                if name == row_name {
                    return Ok(Typed(S::Row));
                }
            }
            Unhandled
        }
        (S::Row, _) => Ignore(ROW_VALUES),
        (S::NavRoot, (Some(XSD), "schema")) => Ignore("declares the navigation pane's own tables"),
        (S::NavRoot, (None, "dataroot")) => Typed(S::NavData),
        (S::NavData, (None, "MSysNavPaneObjectIDs")) => Typed(S::NavObject),
        (S::NavData, _) => Ignore("later: how the navigation pane groups objects"),
        (S::NavObject, (None, "Id")) => {
            Ignore("later: joins the navigation pane's groups to objects")
        }
        (S::NavObject, (None, "Name" | "Type")) => Typed(S::Leaf),
        (S::Template, (Some(TEMPLATE), "TemplateFormat")) => Typed(S::Leaf),
        (S::Template, _) => Ignore(
            "later: locales and collating order, for the data slice; the other settings describe the template, not the database",
        ),
        (S::Relationships, (None, "MSysRelationships")) => Typed(S::RelationshipRow),
        (
            S::RelationshipRow,
            (
                None,
                "ccolumn" | "grbit" | "icolumn" | "szColumn" | "szObject" | "szReferencedColumn"
                | "szReferencedObject" | "szRelationship",
            ),
        ) => Typed(S::Leaf),
        (S::Metadata, (Some(METADATA), "Type" | "Name")) => Typed(S::Leaf),
        (S::Metadata, (Some(METADATA), "NameMap")) => Ignore(NAME_MAP),
        (S::Link, (Some(APPLICATION), "ForeignName" | "DataSourceName")) => Typed(S::Leaf),
        (S::DataMacros, (Some(MACRO_NS), "DataMacro")) => Typed(S::DataMacro),
        (S::DataMacro, (Some(MACRO_NS), "Statements")) => {
            Ignore("later: the statements of a data macro, for the code and macros slice")
        }
        (S::ObjectRelationships, (Some(PACKAGE_REL), "Relationship")) => {
            match xml::attr(budget, node, "Type")? {
                Some(DATA_MACROS) => {
                    if let Some(target) = xml::attr(budget, node, "Target")?
                        && document_path(budget, target)?.is_some()
                    {
                        Typed(S::ObjectRelationship)
                    } else {
                        Unhandled
                    }
                }
                Some(METADATA | TABLE_DATA) => Typed(S::ObjectRelationship),
                _ => Ignore(
                    "a relationship to a part this slice does not read (object properties, shared images)",
                ),
            }
        }
        _ => Unhandled,
    })
}

pub(super) fn attribute(element: Option<Shape>, attribute: Attribute<'_, '_>) -> Attr {
    use Attr::{Generic, Ignore, Typed, Unhandled};
    use Shape as S;

    match (element, attribute.namespace(), attribute.name()) {
        (None, None, "name" | "value") => Generic,
        (None, None, "type") => Ignore("the property's data type code; the value is kept as text"),
        (Some(S::Table | S::Field(_)), None, "name") => Typed,
        (Some(S::Index), None, "index-name" | "index-key" | "order" | "primary" | "unique") => {
            Typed
        }
        (Some(S::Index), None, "clustered") => Ignore(
            "no on every index of every package measured; the primary key is stated by primary",
        ),
        (Some(S::Field(_)), None, "type") => Typed,
        (
            Some(S::Field(_)),
            Some(OD),
            "jetType" | "sqlSType" | "jetComplexType" | "expression" | "nonNullable" | "autoUnique"
            | "hyperlink",
        ) => Typed,
        (Some(S::Field(_)), None, "minOccurs" | "maxOccurs") => Ignore(
            "occurrence bounds of the XML element; whether a value is required is read from od:nonNullable (minOccurs is 1 exactly when it is yes, on all 145 fields measured)",
        ),
        (Some(S::Field(_)), Some(OD), "textFormat") => {
            Ignore("the same value is kept from the field property TextFormat (3 of 3 measured)")
        }
        (Some(S::Restriction), None, "base") | (Some(S::Facet), None, "value") => Typed,
        (Some(S::RowsData | S::NavData), None, "generated") => Ignore(SAVED_AT),
        (Some(S::DataMacro), None, "Event") => Typed,
        (Some(S::ObjectRelationship), None, "Type" | "Target") => Typed,
        (Some(S::ObjectRelationship), None, "Id") => {
            Ignore("an identifier within the relationships part")
        }
        _ => Unhandled,
    }
}
