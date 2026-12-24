//! A generated read-only datasheet over an export's rows. It reads no Fabric.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use rfm_ir::app::AppIdentity;
use rfm_ir::data_app::*;
use rfm_ir::{Diagnostics, NodeId};
use serde::Serialize;
use serde_json::{json, value::RawValue};

use super::super::{Bundle, Cell, Limits, Oracle, RowSource, TableId, visit_rows};
use super::{Error, Proof, SqlType, TablePlan, check_out, publish, write_project_and_page};
use crate::{codes, kind};

const CAPTION: &str = "Generated read-only datasheet: reads exported rows, not Fabric";
const MAX_ROWS: u64 = 500;
const WIDTHS: [i64; 2] = [1440, 3600];

const SOURCE: Error = Error::Datasheet(codes::DATASHEET_SOURCE, "not a visible, carried table");
const PROJECTION: Error = Error::Datasheet(codes::DATASHEET_PROJECTION, "unsupported key or field");
const LIMIT: Error = Error::Datasheet(codes::DATASHEET_LIMIT, "more than 500 exported rows");
const PROOF: Error = Error::Datasheet(codes::DATASHEET_PROOF, "no matching row evidence");

/// Write the v2 plan and coverage for a page reading exported rows, not Fabric.
/// The ordinal is one-based in the full schema. Returns the exported row count.
///
/// # Errors
///
/// Returns an error for an invalid export, unproved or unsupported selection, or I/O.
pub fn write(bundle: &Path, table: &str, field: usize, out: &Path) -> Result<u64, Error> {
    if table.len() > "t32768".len() {
        return Err(SOURCE);
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a bounded command-line ordinal, not document text"
    )]
    let table = TableId::try_from(table.to_owned()).map_err(|_| SOURCE)?;
    check_out(out)?;
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::Builder::new()
        .prefix(".access-datasheet-")
        .tempdir_in(parent)?;
    let page = stage.path().join("page");
    fs::create_dir(&page)?;
    let mut count = 0;
    write_project_and_page(
        bundle,
        &stage.path().join("sql-proof"),
        |_, _| {},
        Some(Request {
            table,
            field,
            out: &page,
            count: &mut count,
        }),
    )
    .map_err(|error| match error {
        Error::ChangedBundle => PROOF,
        other => other,
    })?;
    publish(&page, out)?;
    Ok(count)
}

pub(super) struct Request<'a> {
    table: TableId,
    field: usize,
    out: &'a Path,
    count: &'a mut u64,
}

impl Request<'_> {
    pub(super) fn emit(
        self,
        path: &Path,
        inspected: &Bundle,
        plans: &BTreeMap<TableId, TablePlan<'_>>,
        proof: Option<&Proof>,
    ) -> Result<(), Error> {
        let plan = plans.get(&self.table).ok_or(SOURCE)?;
        let table = plan.table;
        if table.hidden != Some(false) {
            return Err(SOURCE);
        }
        let exported = table.rows.as_ref().ok_or(PROOF)?;
        if !plan.reasons.is_empty() {
            return Err(SOURCE);
        }
        let [key, text] = projection(plan, self.field).ok_or(PROJECTION)?;
        if exported.count > MAX_ROWS {
            return Err(LIMIT);
        }
        if proof.and_then(|p| p.rows_proved.get(&table.id)) != Some(&exported.count) {
            return Err(PROOF);
        }

        let [key_cell, text_cell] =
            [key, text].map(|i| table.fields[..i].iter().filter(|f| f.in_row).count());
        let mut rows = BTreeMap::new();
        let mut valid = true;
        let visited = visit_rows(path, &Limits::default(), |source, row| {
            if let RowSource::Table { table, .. } = source
                && table.id == self.table
                && valid
            {
                valid = rows.len() < MAX_ROWS as usize
                    && project_row(row, key_cell, text_cell)
                        .is_some_and(|(key, text)| rows.insert(key, text).is_none());
            }
        })?;
        if let Some((_, error)) = visited.attachment_errors.into_iter().next() {
            return Err(error.into());
        }
        if !valid || visited.oracle != inspected.oracle || rows.len() as u64 != exported.count {
            return Err(PROOF);
        }

        let input = page(&inspected.oracle, plan, [key, text])?;
        let id = table.id.to_string();
        let names = [key, text].map(|i| &table.fields[i].name);
        write_json(self.out, "data-app-input.json", &input)?;
        let rows = rows
            .into_iter()
            .map(|(key, text)| {
                Ok((
                    Literal::Number {
                        decimal: key.to_string(),
                        scale: 0,
                    },
                    literal(text)?,
                ))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        write_json(
            self.out,
            "engine.json",
            &Engine {
                version: 1,
                complete: true,
                aggregates: [],
                entities: BTreeMap::from([(
                    id.as_str(),
                    Recorded {
                        columns: names.map(|name| json!({"name": name})),
                        rows,
                    },
                )]),
            },
        )?;
        write_json(
            self.out,
            "coverage.json",
            &json!({
                "scope": CAPTION, "table": id, "document": format!("oracle/{}", exported.file),
                "selectedOrdinals": [key + 1, text + 1], "rows": exported.count,
                "otherFieldOrdinals": (0..table.fields.len()).filter(|i| *i != key && *i != text).map(|i| i + 1).collect::<Vec<_>>(),
                "inventoryCounts": &inspected.package.inventory.counts
            }),
        )?;
        *self.count = exported.count;
        Ok(())
    }
}

#[derive(Serialize)]
struct Engine<'a> {
    version: u8,
    complete: bool,
    entities: BTreeMap<&'a str, Recorded>,
    aggregates: [(); 0],
}

#[derive(Serialize)]
struct Recorded {
    columns: [serde_json::Value; 2],
    rows: Vec<(Literal, Box<RawValue>)>,
}

fn projection(plan: &TablePlan<'_>, ordinal: usize) -> Option<[usize; 2]> {
    let &[(key, _)] = plan.key.as_slice() else {
        return None;
    };
    let text = ordinal.checked_sub(1)?;
    if !matches!(plan.kinds[key], Some(SqlType::Int | SqlType::Identity))
        || !matches!(
            plan.kinds.get(text),
            Some(Some(SqlType::ShortText(1..=255)))
        )
    {
        return None;
    }
    [key, text]
        .iter()
        .all(|&i| {
            let field = &plan.table.fields[i];
            field.in_row && field.expression.is_none() && field.complex.is_none()
        })
        .then_some([key, text])
}

fn project_row(row: &[Cell], key: usize, text: usize) -> Option<(i32, Option<Vec<u16>>)> {
    let Cell::Text(key) = row.get(key)? else {
        return None;
    };
    let key = crate::number::parse_integer(&String::from_utf16(key).ok()?)?;
    Some((
        key,
        match row.get(text)? {
            Cell::Null => None,
            Cell::Text(text) => Some(text.clone()),
            Cell::Binary(_) => return None,
        },
    ))
}

fn literal(text: Option<Vec<u16>>) -> Result<Box<RawValue>, Error> {
    let Some(text) = text else {
        return RawValue::from_string(r#"{"kind":"null"}"#.into()).map_err(io_json);
    };
    // JSON's escapes preserve individual UTF-16 code units, even an unpaired surrogate.
    let mut json = String::from(r#"{"kind":"text","value":""#);
    for unit in text {
        let _ = write!(json, "\\u{unit:04x}");
    }
    json.push_str("\"}");
    RawValue::from_string(json).map_err(io_json)
}

fn io_json(error: serde_json::Error) -> Error {
    std::io::Error::from(error).into()
}

fn write_json(out: &Path, name: &str, value: &impl Serialize) -> Result<(), Error> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(io_json)?;
    bytes.push(b'\n');
    Ok(fs::write(out.join(name), bytes)?)
}

#[allow(
    clippy::disallowed_methods,
    reason = "one verified SQL name and one fixed-size digest"
)]
fn page(
    oracle: &Oracle,
    plan: &TablePlan<'_>,
    positions: [usize; 2],
) -> Result<DataAppInput, Error> {
    let table = plan.table;
    let id = table.id.to_string();
    let source = NodeId::root(kind::TABLE, &table.name);
    let page_id = format!("export-{id}");
    let [key, text] = positions;
    let key_name = table.fields[key].name.clone();
    let fields = positions.map(|i| EntityField {
        name: table.fields[i].name.clone(),
        access_type: if i == text {
            AccessType::ShortText {
                size: table.fields[i].size as u16,
            }
        } else if table.fields[i].auto_number {
            AccessType::AutoNumber
        } else {
            AccessType::LongInteger
        },
        server_filled: table.fields[i].auto_number,
        required: plan.not_null[i],
        default: None,
        exact: false,
        computed: None,
    });
    Ok(DataAppInput {
        version: DATA_APP_INPUT_VERSION,
        database: NodeId::root(kind::DATABASE, &oracle.database.sha256.to_string()),
        app: AppIdentity {
            title: CAPTION.into(),
            package: format!("access-{page_id}"),
            connector: "no-connector".into(),
            env_prefix: "ACCESS_EXPORT".into(),
        },
        regional: serde_json::from_str(REGIONAL).map_err(io_json)?,
        forms: vec![FormModule {
            id: page_id.clone(),
            source: source.clone(),
            component: "ExportDatasheet".into(),
            file: format!("forms/{page_id}.tsx"),
            dom_id: format!("form-{page_id}"),
            caption: Some(CAPTION.into()),
            view: FormView::Datasheet,
            window: WindowKind::Page,
            permissions: Permissions {
                edits: false,
                additions: false,
                deletions: false,
                data_entry: false,
            },
            record_selectors: false,
            navigation_buttons: true,
            width: WIDTHS.iter().sum(),
            record_source: Some(RecordSource {
                read: id.clone(),
                write: None,
                filter: None,
                order: vec![OrderTerm {
                    field: key_name.clone(),
                    descending: false,
                }],
            }),
            sections: vec![Section {
                kind: SectionKind::Detail,
                height: 3600,
                visible: true,
                can_grow: false,
                back: None,
                alternate_back: None,
            }],
            controls: positions
                .into_iter()
                .zip(WIDTHS)
                .enumerate()
                .map(|(index, (position, width))| {
                    control(
                        index as u32,
                        &table.fields[position].name,
                        &source.child(kind::FIELD, &table.fields[position].name),
                        width,
                        &page_id,
                    )
                })
                .collect(),
        }],
        entities: vec![Entity {
            id,
            source,
            source_text: None,
            source_order: None,
            kind: EntityKind::Table,
            key: vec![key_name],
            row_version: None,
            fields: Vec::from(fields),
        }],
        lists: vec![],
        navigation: vec![],
        slots: vec![],
        residue: vec![],
        assets: vec![],
        diagnostics: Diagnostics::default(),
    })
}

fn control(index: u32, name: &str, source: &NodeId, width: i64, page: &str) -> Control {
    Control {
        index,
        name: name.into(),
        dom_id: format!("{page}-column-{index}"),
        source: source.clone(),
        section: SectionKind::Detail,
        rect: TwipsRect {
            left: if index == 0 { 0 } else { WIDTHS[0] },
            top: 0,
            width,
            height: 360,
        },
        parent: None,
        anchor: Anchor {
            horizontal: HorizontalAnchor::Left,
            vertical: VerticalAnchor::Top,
        },
        visible: true,
        enabled: true,
        locked: true,
        tab: None,
        tip: None,
        style: ControlStyle {
            font: None,
            fore: None,
            back: None,
            transparent: false,
            border: None,
            margins: None,
            align: None,
            effect: None,
        },
        kind: ControlKind::TextBox {
            binding: Binding::Field { name: name.into() },
            display: Display {
                format: None,
                decimals: None,
                input_mask: None,
                rich_text: false,
                hyperlink: false,
                date_picker: false,
                scroll_bar: false,
            },
            column: Some(DatasheetColumn {
                order: Some(index + 1),
                tab_index: None,
                width: Some(width),
                hidden: false,
                caption: Some(name.into()),
            }),
        },
    }
}

const REGIONAL: &str = r#"{
  "localeName":"en-US","decimal":".","groupingSymbol":",","grouping":"3;0","digits":2,
  "leadingZero":true,"negativeNumber":1,"negativeSign":"-","currencySymbol":"$",
  "currencyPositive":0,"currencyNegative":0,"currencyDigits":2,"currencyDecimal":".","currencyGroupingSymbol":",","currencyGrouping":"3;0",
  "dateSeparator":"/","shortDate":"M/d/yyyy","longDate":"dddd, MMMM d, yyyy",
  "timeSeparator":":","longTime":"h:mm:ss tt","shortTime":"h:mm tt","am":"AM","pm":"PM",
  "months":["January","February","March","April","May","June","July","August","September","October","November","December"],
  "monthsShort":["Jan","Feb","Mar","Apr","May","Jun","Jul","Aug","Sep","Oct","Nov","Dec"],
  "days":["Sunday","Monday","Tuesday","Wednesday","Thursday","Friday","Saturday"],"daysShort":["Sun","Mon","Tue","Wed","Thu","Fri","Sat"]
}"#;

#[cfg(test)]
mod tests {
    use super::super::super::{
        BundleFile, Error as BundleError, Sha256Digest, ValueType, rows::hash_row,
    };
    use super::super::{ReadBoundary, SCRIPT, plan::plan, write_project};
    use super::*;
    use rfm_testkit::{Fixture, access::bundle};
    use serde::Deserialize;
    use serde_json::Value;

    fn oracle(source: &Fixture) -> Oracle {
        super::super::super::open(source.dir()).unwrap().oracle
    }

    fn save(source: &Fixture, oracle: &Oracle) {
        let json = serde_json::to_string_pretty(oracle).unwrap();
        fs::write(source.dir().join("oracle/oracle.json"), json + "\n").unwrap();
    }

    fn destination() -> Fixture {
        Fixture::new("sentinel", b"")
    }

    fn refused(source: &Fixture, id: &str, ordinal: usize, code: rfm_ir::DiagnosticCode) {
        let scratch = destination();
        let out = scratch.dir().join("page");
        let result = write(source.dir(), id, ordinal, &out);
        assert!(
            matches!(&result, Err(Error::Datasheet(actual, _)) if actual == &code),
            "{result:?}"
        );
        assert_eq!(fs::read_dir(scratch.dir()).unwrap().count(), 1);
    }

    fn number(key: i32) -> Value {
        json!({"kind":"number","decimal":key.to_string(),"scale":0})
    }

    fn text(value: &str) -> Value {
        json!({"kind":"text","value":value})
    }

    fn projected(source: &Fixture, ordinal: usize, expected: &[Value]) -> Value {
        let scratch = destination();
        let out = scratch.dir().join("page");
        assert_eq!(
            write(source.dir(), "t0001", ordinal, &out).unwrap(),
            expected.len() as u64
        );
        let engine: Value =
            serde_json::from_slice(&fs::read(out.join("engine.json")).unwrap()).unwrap();
        assert_eq!(engine["entities"]["t0001"]["rows"], json!(expected));
        serde_json::from_slice(&fs::read(out.join("data-app-input.json")).unwrap()).unwrap()
    }

    fn populate_thing(source: &Fixture, keys: impl IntoIterator<Item = i32>) {
        write_rows(
            source,
            0,
            keys.into_iter().map(|key| {
                let id = key.to_string();
                let caption = format!("row {key}");
                (
                    format!("{id}\t{caption}\t\\N"),
                    vec![
                        Cell::Text(id.encode_utf16().collect()),
                        Cell::Text(caption.encode_utf16().collect()),
                        Cell::Null,
                    ],
                )
            }),
        );
    }

    fn write_rows(
        source: &Fixture,
        table: usize,
        records: impl IntoIterator<Item = (String, Vec<Cell>)>,
    ) {
        let mut oracle = oracle(source);
        let mut rows = String::new();
        let mut hashes = String::new();
        let index = oracle.tables[table].rows.as_mut().unwrap();
        let mut bag: Vec<_> = records
            .into_iter()
            .map(|(line, cells)| (hash_row(&cells), line))
            .collect();
        bag.sort_unstable();
        index.count = bag.len() as u64;
        for (hash, line) in bag {
            writeln!(rows, "{line}").unwrap();
            writeln!(hashes, "{hash}").unwrap();
        }
        index.sha256 = Sha256Digest::of(rows.as_bytes());
        index.hashes_sha256 = Sha256Digest::of(hashes.as_bytes());
        let path = source.dir().join("oracle").join(&index.file);
        fs::write(path.with_extension("hashes"), hashes).unwrap();
        fs::write(path, rows).unwrap();
        save(source, &oracle);
    }

    fn proved_rows(source: &Fixture, table: TableId) -> Proof {
        let scratch = destination();
        let report = write_project(source.dir(), scratch.dir().join("sql")).unwrap();
        assert!(report.published);
        let proved = report.tables.iter().find(|r| r.id == table).unwrap();
        assert!(proved.carried && proved.rows == proved.rows_proved && proved.rows > 0);
        Proof {
            rows_proved: BTreeMap::from([(table, proved.rows_proved)]),
            ..Proof::default()
        }
    }

    #[test]
    fn preserves_text_code_units_in_the_engine_fixture() {
        #[derive(Deserialize)]
        struct Rows {
            rows: Vec<(Value, Box<RawValue>)>,
        }
        #[derive(Deserialize)]
        struct EngineRows {
            entities: BTreeMap<String, Rows>,
        }
        #[derive(Deserialize)]
        struct TextValue {
            kind: String,
            value: Box<RawValue>,
        }
        let source = bundle("synthetic6");
        write_rows(
            &source,
            0,
            [
                (1, "tail  ", "tail  ".encode_utf16().collect()),
                (2, r"A\r\n\t\u0000z", "A\r\n\t\0z".encode_utf16().collect()),
                (3, r"\uDFFF\uD800", vec![0xdfff, 0xd800]),
            ]
            .map(|(id, raw, units)| {
                (
                    format!("{id}\t{raw}\t\\N"),
                    vec![
                        Cell::Text(id.to_string().encode_utf16().collect()),
                        Cell::Text(units),
                        Cell::Null,
                    ],
                )
            }),
        );
        let scratch = destination();
        let out = scratch.dir().join("page");
        assert_eq!(write(source.dir(), "t0001", 2, &out).unwrap(), 3);
        let engine: EngineRows =
            serde_json::from_slice(&fs::read(out.join("engine.json")).unwrap()).unwrap();
        let rows = &engine.entities["t0001"].rows;
        assert_eq!(rows.len(), 3);
        for (id, (key, _)) in (1..=3).zip(rows) {
            assert_eq!(key, &number(id));
        }
        for (i, expected) in ["tail  ", "A\r\n\t\0z"].into_iter().enumerate() {
            assert_eq!(
                serde_json::from_str::<Value>(rows[i].1.get()).unwrap(),
                text(expected)
            );
        }
        let unpaired: TextValue = serde_json::from_str(rows[2].1.get()).unwrap();
        assert_eq!(unpaired.kind, "text");
        assert_eq!(
            unpaired.value.get().to_ascii_lowercase(),
            r#""\udfff\ud800""#
        );
    }

    #[test]
    fn refuses_same_count_replacement_after_table_proof() {
        let source = bundle("synthetic6");
        populate_thing(&source, [1]);
        let inspected = super::super::super::open(source.dir()).unwrap();
        let table = inspected.oracle.tables[0].id;
        let proof = proved_rows(&source, table);
        populate_thing(&source, [2]);

        let scratch = destination();
        let out = scratch.dir().join("page");
        fs::create_dir(&out).unwrap();
        let request = Request {
            table,
            field: 2,
            out: &out,
            count: &mut 0,
        };
        let result = request.emit(
            source.dir(),
            &inspected,
            &plan(&inspected.oracle),
            Some(&proof),
        );
        assert!(
            matches!(&result, Err(Error::Datasheet(code, _)) if code == &codes::DATASHEET_PROOF),
            "{result:?}"
        );
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    }

    #[test]
    fn refuses_attachment_damaged_after_table_proof() {
        let source = bundle("query-calculated");
        let inspected = super::super::super::open(source.dir()).unwrap();
        let table = inspected.oracle.tables[0].id;
        let proof = proved_rows(&source, table);
        let part = source.dir().join("oracle/tables/t0001-a4.jsonl");
        let mut bytes = fs::read(&part).unwrap();
        bytes.insert(1, b' ');
        fs::write(part, bytes).unwrap();

        let scratch = destination();
        let out = scratch.dir().join("page");
        fs::create_dir(&out).unwrap();
        let request = Request {
            table,
            field: 2,
            out: &out,
            count: &mut 0,
        };
        let result = request.emit(
            source.dir(),
            &inspected,
            &plan(&inspected.oracle),
            Some(&proof),
        );
        assert!(
            matches!(&result, Err(Error::Bundle(BundleError::DigestMismatch(
                BundleFile::Attachments(id, 4)
            ))) if id == &table),
            "{result:?}"
        );
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    }

    #[test]
    fn refuses_a_differing_table_proof_before_projecting() {
        let source = bundle("synthetic3");
        let table = oracle(&source).tables[0].id;
        let scratch = destination();
        let out = scratch.dir().join("page");
        let sql = scratch.dir().join("sql");
        fs::create_dir(&out).unwrap();
        let request = Request {
            table,
            field: 6,
            out: &out,
            count: &mut 0,
        };
        let result = write_project_and_page(
            source.dir(),
            &sql,
            |boundary, project| {
                if boundary == ReadBoundary::Proof {
                    let script = project.join(SCRIPT);
                    let text = fs::read_to_string(&script).unwrap();
                    assert!(text.contains("1.5000"));
                    fs::write(script, text.replacen("1.5000", "7.5000", 1)).unwrap();
                }
            },
            Some(request),
        );
        assert!(
            matches!(&result, Err(Error::Datasheet(code, _)) if code == &codes::SQL_ROW_PROOF),
            "{result:?}"
        );
        assert!(!sql.exists());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    }

    #[test]
    fn refuses_export_changed_between_sql_passes() {
        let source = bundle("synthetic6");
        populate_thing(&source, [1]);
        let mut changed = oracle(&source);
        let table = changed.tables[0].id;
        changed.database.bytes += 1;
        let scratch = destination();
        let out = scratch.dir().join("page");
        let sql = scratch.dir().join("sql");
        fs::create_dir(&out).unwrap();
        let request = Request {
            table,
            field: 2,
            out: &out,
            count: &mut 0,
        };
        let result = write_project_and_page(
            source.dir(),
            &sql,
            |boundary, _| {
                if boundary == ReadBoundary::Proof {
                    save(&source, &changed);
                }
            },
            Some(request),
        );
        assert!(matches!(result, Err(Error::ChangedBundle)), "{result:?}");
        assert!(!sql.exists());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    }

    #[test]
    fn projects_only_the_requested_field_after_an_attachment() {
        let source = bundle("query-calculated");
        let mut manifest = oracle(&source);
        let fields = &mut manifest.tables[0].fields;
        let mut attachment = fields.remove(3);
        let part = attachment
            .complex
            .as_mut()
            .unwrap()
            .attachment
            .as_mut()
            .unwrap();
        let base = source.dir().join("oracle");
        let old = base.join(&part.file);
        part.file = "tables/t0001-a2.jsonl".into();
        fs::rename(old, base.join(&part.file)).unwrap();
        fields.insert(1, attachment);
        save(&source, &manifest);

        let nothing = json!({"kind":"null"});
        let plan = projected(
            &source,
            3,
            &[
                json!([number(1), nothing]),
                json!([number(2), text("")]),
                json!([number(3), text("")]),
                json!([number(4), nothing]),
                json!([number(5), text("文🧪")]),
                json!([number(6), text(&"a".repeat(121))]),
            ],
        );
        assert_eq!(plan["entities"][0]["fields"][1]["name"], "LeftText");
        for (i, name) in ["Id", "LeftText"].into_iter().enumerate() {
            let control = &plan["forms"][0]["controls"][i];
            assert_eq!(control["name"], name);
            assert_eq!(
                control["source"],
                format!("field:{}/{name}", manifest.tables[0].name)
            );
        }
        projected(
            &source,
            4,
            &[
                json!([number(1), nothing]),
                json!([number(2), text("")]),
                json!([number(3), nothing]),
                json!([number(4), text("")]),
                json!([number(5), text("tail  ")]),
                json!([number(6), text(&"b".repeat(122))]),
            ],
        );
    }

    #[test]
    fn projects_empty_and_orders_all_101_rows_and_the_inclusive_cap() {
        let source = bundle("synthetic6");
        projected(&source, 2, &[]);
        for count in [101, 500] {
            let source = bundle("synthetic6");
            let keys = (0..count).map(|i| 3 * i - 117);
            populate_thing(&source, keys.clone().rev());
            let expected: Vec<_> = keys
                .map(|k| json!([number(k), text(&format!("row {k}"))]))
                .collect();
            projected(&source, 2, &expected);
        }
    }

    #[test]
    fn refuses_hidden_and_unknown_visibility_separately() {
        let source = bundle("synthetic4");
        for hidden in [Some(true), None] {
            let mut manifest = oracle(&source);
            manifest.tables[0].hidden = hidden;
            save(&source, &manifest);
            refused(&source, "t0001", 2, codes::DATASHEET_SOURCE);
        }
    }

    #[test]
    fn refuses_non_tables_and_a_table_the_sql_plan_cannot_carry() {
        let source = bundle("synthetic2");
        let manifest = oracle(&source);
        refused(&source, &manifest.links[0].name, 2, codes::DATASHEET_SOURCE);
        refused(&source, "q0001", 2, codes::DATASHEET_SOURCE);
        refused(&source, "t9999", 2, codes::DATASHEET_SOURCE);
        refused(&bundle("synthetic5"), "t0001", 2, codes::DATASHEET_SOURCE);
    }

    #[test]
    fn refuses_ineligible_key_and_second_field_shapes() {
        let source = bundle("synthetic4");
        refused(&source, "t0001", 1, codes::DATASHEET_PROJECTION);
        refused(&source, "t0001", 3, codes::DATASHEET_PROJECTION);
        refused(&source, "t0001", 0, codes::DATASHEET_PROJECTION);
        let source = bundle("query-calculated");
        refused(&source, "t0001", 4, codes::DATASHEET_PROJECTION);
        refused(&source, "t0001", 5, codes::DATASHEET_PROJECTION);
    }

    #[test]
    fn refuses_a_missing_primary_key() {
        refused(
            &bundle("query-star"),
            "t0001",
            2,
            codes::DATASHEET_PROJECTION,
        );
    }

    #[test]
    fn refuses_selecting_the_autonumber_key_as_the_text_field() {
        let source = bundle("synthetic6");
        populate_thing(&source, [1]);
        refused(&source, "t0001", 1, codes::DATASHEET_PROJECTION);
    }

    #[test]
    fn refuses_a_composite_key_even_when_its_first_parts_are_distinct() {
        let source = bundle("synthetic1");
        write_rows(
            &source,
            1,
            [("1", "light"), ("2", "home")].map(|(id, tag)| {
                (
                    format!("{id}\t{tag}"),
                    [id, tag]
                        .map(|value| Cell::Text(value.encode_utf16().collect()))
                        .into(),
                )
            }),
        );
        refused(&source, "t0002", 2, codes::DATASHEET_PROJECTION);
    }

    #[test]
    fn refuses_a_small_integer_key_even_with_row_proof() {
        let source = bundle("synthetic4");
        let mut inspected = super::super::super::open(source.dir()).unwrap();
        inspected.oracle.tables[0].fields[0].value_type = Some(ValueType::Integer);
        inspected.oracle.tables[0].fields[0].auto_number = false;
        let table = inspected.oracle.tables[0].id;
        let plans = super::super::plan::plan(&inspected.oracle);
        let mut proof = Proof::default();
        proof.rows_proved.insert(table, 2);
        let scratch = destination();
        let request = Request {
            table,
            field: 2,
            out: scratch.dir(),
            count: &mut 0,
        };
        assert!(matches!(
            request.emit(source.dir(), &inspected, &plans, Some(&proof)),
            Err(Error::Datasheet(code, _)) if code == codes::DATASHEET_PROJECTION
        ));
    }

    #[test]
    fn refuses_over_limit_and_duplicate_keys() {
        let source = bundle("synthetic6");
        populate_thing(&source, 1..=501);
        refused(&source, "t0001", 2, codes::DATASHEET_LIMIT);
        let source = bundle("synthetic6");
        populate_thing(&source, [1, 1]);
        refused(&source, "t0001", 2, codes::DATASHEET_PROOF);
    }

    #[test]
    fn refuses_absent_row_proof_or_proof_with_another_count() {
        let fixture = rfm_testkit::access::bundle("synthetic4");
        let bundle = super::super::super::open(fixture.dir()).unwrap();
        let plans = super::super::plan::plan(&bundle.oracle);
        let table = bundle.oracle.tables[0].id;
        let mut wrong = Proof::default();
        wrong.rows_proved.insert(table, 3);
        for proof in [Some(&wrong), None] {
            let request = Request {
                table,
                field: 2,
                out: fixture.dir(),
                count: &mut 0,
            };
            assert!(
                matches!(request.emit(fixture.dir(), &bundle, &plans, proof),
                Err(Error::Datasheet(code, _)) if code == codes::DATASHEET_PROOF)
            );
        }
    }

    #[test]
    fn refuses_missing_or_short_rows_instead_of_showing_empty() {
        let source = bundle("synthetic6");
        let mut manifest = oracle(&source);
        let path = source.dir().join("oracle/tables/t0001.rows");
        let index = manifest.tables[0].rows.as_mut().unwrap();
        index.count = 1;
        save(&source, &manifest);
        let scratch = destination();
        let out = scratch.dir().join("page");
        assert!(matches!(
            write(source.dir(), "t0001", 2, &out),
            Err(Error::Bundle(BundleError::RowCount { .. }))
        ));
        assert!(!out.exists());
        manifest.tables[0].rows.as_mut().unwrap().count = 0;
        save(&source, &manifest);
        fs::remove_file(&path).unwrap();
        assert!(
            write(source.dir(), "t0001", 2, &out)
                .unwrap_err()
                .to_string()
                .contains("missing")
        );
        assert!(!out.exists());
        fs::remove_file(path.with_extension("hashes")).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
        manifest.tables[0].rows = None;
        save(&source, &manifest);
        refused(&source, "t0001", 2, codes::DATASHEET_PROOF);
    }
}
