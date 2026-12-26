use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use rfm_ir::gates::{G1Class, ReportVisualOutcome as Outcome, ReportVisualReason as Reason};
use rfm_powerbi::{
    Entry,
    comparison::{
        Direction, NativeType, Projection, RowRole, SortKey, State, WindowCheck, join::*,
        projection_id,
    },
    produce::ColumnBinding,
};
use serde_json::{Value, json};

use super::record;

#[path = "join/default_sort.rs"]
mod default_sort;
#[path = "join/evidence.rs"]
mod evidence;
#[path = "join/judgments.rs"]
mod judgments;
#[path = "join/projection.rs"]
mod projection;
#[path = "join/scope.rs"]
mod scope;

const PAGE: &str = "e2000000000000000000";
const CARD: &str = "e2000000000000000001";
const BAR: &str = "e2000000000000000002";
const LINE: &str = "e2000000000000000003";
const TABLE: &str = "e2000000000000000004";

fn fixture() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/invented_comparison"
    ))
}

fn project() -> ComparisonProject {
    ComparisonProject::open(fixture(), Entry::Project).unwrap()
}

struct ProjectVariant(PathBuf);

impl ProjectVariant {
    fn new(name: &str) -> Self {
        fn copy(source: &Path, target: &Path) {
            fs::create_dir_all(target).unwrap();
            for entry in fs::read_dir(source).unwrap() {
                let entry = entry.unwrap();
                let dest = target.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    copy(&entry.path(), &dest);
                } else {
                    fs::copy(entry.path(), dest).unwrap();
                }
            }
        }
        let target = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/comparison-join")
            .join(format!(
                "{name}-{:x}",
                std::time::SystemTime::UNIX_EPOCH
                    .elapsed()
                    .unwrap()
                    .as_nanos()
            ));
        copy(fixture(), &target);
        Self(target)
    }

    fn visual(&self, id: &str) -> PathBuf {
        self.0.join(format!(
            "Invented.Report/definition/pages/{PAGE}/visuals/{id}/visual.json"
        ))
    }

    fn open(&self) -> ComparisonProject {
        ComparisonProject::open(&self.0, Entry::Project).unwrap()
    }
}

impl Drop for ProjectVariant {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn capture() -> Value {
    let mut doc: Value =
        serde_json::from_str(include_str!("../fixtures/invented_comparison/capture.json")).unwrap();
    for (row, value) in doc["pages"][0]["visuals"][2]["rows"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip([10, 20, 30])
    {
        row["cells"][1] = json!(value.to_string());
    }
    doc
}

fn settings() -> Settings<'static> {
    Settings {
        report_id: "Invented.Report",
        report_revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        model_id: "Invented.SemanticModel",
        model_revision: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        data_epoch: "invented-fixture-no-live-refresh",
        locale: "en-US",
        viewport: [1280, 720],
        security_context: "invented-fixture-owner",
        revision: Revision::Verified,
        no_reduction: &[],
    }
}

#[derive(Default)]
struct Fake {
    calls: Vec<(String, String, String)>,
    counts: Vec<String>,
    swap: bool,
    changed_value: bool,
    app_revision: Option<Revision>,
    count_revision: Option<Revision>,
    failure: Option<QueryFailure>,
    count: Option<i64>,
    count_failure: Option<QueryFailure>,
    count_shape: Option<CountShape>,
    card_count: Option<i64>,
    empty: bool,
    extra: bool,
    wrong_schema: bool,
    totals: bool,
    blank: bool,
    order: Vec<SortKey>,
    visual_filter: bool,
    distinct_line: bool,
    budget_rows: bool,
    bar_sort_column: bool,
}

#[derive(Clone, Copy, Debug)]
enum CountShape {
    WrongName,
    WrongType,
    ExtraRow,
    ExtraColumn,
    Total,
}

fn column(name: &str, ty: NativeType) -> ResultColumn {
    ResultColumn {
        name: name.into(),
        ty,
    }
}

fn row(key: i64, measure: f64) -> ResultRow {
    ResultRow {
        band: Band::Detail,
        cells: vec![Atom::Real(measure), Atom::Integer(key)],
    }
}

impl QueryBoundary for Fake {
    fn app(&mut self, request: AppRequest<'_>) -> Reply {
        assert_eq!(request.page(), PAGE);
        self.calls.push((
            request.visual().into(),
            request.module().into(),
            request.dax().into(),
        ));
        let revision = self.app_revision.unwrap_or(Revision::Verified);
        let result = if let Some(error) = self.failure {
            Err(error)
        } else if request.visual() == CARD {
            Ok(TypedResult {
                columns: vec![column("[value0]", NativeType::F64)],
                rows: vec![ResultRow {
                    band: Band::Detail,
                    cells: vec![Atom::Real(5197.681)],
                }],
            })
        } else {
            let bar = (request.visual() == BAR) != self.swap;
            let values = if bar {
                [1730.991, 1732., 1734.69]
            } else {
                [10., 20., 30.]
            };
            let mut rows: Vec<_> = (0..)
                .zip(values)
                .map(|(key, value)| row(key, value))
                .collect();
            if self.changed_value && request.visual() == BAR {
                rows[1] = row(1, 0.);
            }
            if self.extra {
                rows.push(row(3, 5.));
            }
            if self.empty {
                rows.clear();
            }
            if self.totals && request.visual() == BAR {
                rows[0].band = Band::GrandTotal;
                rows[0].cells[1] = Atom::Blank;
            }
            if self.blank && request.visual() == BAR {
                rows.iter_mut().for_each(|row| row.cells[0] = Atom::Blank);
            }
            if self.budget_rows && request.visual() == BAR {
                rows = (0..401).rev().map(|i| row(0, f64::from(i))).collect();
                rows[0] = row(0, 900.);
                if self.extra {
                    rows.push(row(1, 0.));
                }
            }
            let mut columns = vec![
                column("[value0]", NativeType::F64),
                column(
                    if self.wrong_schema {
                        "[other]"
                    } else {
                        "[group0]"
                    },
                    NativeType::I64,
                ),
            ];
            if self.bar_sort_column && request.visual() == BAR {
                columns.push(column("[sort0]", NativeType::I64));
                for (rank, row) in (0..).zip(&mut rows) {
                    row.cells.push(Atom::Integer(rank));
                }
            }
            Ok(TypedResult { columns, rows })
        };
        Reply { revision, result }
    }

    fn count(&mut self, request: CountPlan<'_>) -> Reply {
        assert_eq!(request.page(), PAGE);
        assert_eq!(
            request.filters().len(),
            1 + usize::from(self.visual_filter && request.visual() == LINE)
        );
        assert_eq!(request.filters()[0].values, [json!("Keep")]);
        assert_eq!(request.filters()[0].owner_id, PAGE);
        assert_eq!(request.filters()[0].scope, "page");
        if self.visual_filter && request.visual() == LINE {
            assert_eq!(request.filters()[1].owner_id, LINE);
            assert_eq!(request.filters()[1].scope, "visual");
        }
        assert_eq!(
            request.groups().count(),
            usize::from(request.visual() != CARD)
        );
        assert_eq!(request.measures().count(), 1);
        assert!(
            request
                .groups()
                .all(|field| field.table == "Invented" && field.field == "Bucket")
        );
        let expected = if self.distinct_line && request.visual() == LINE {
            "Amount Parentheses"
        } else {
            "Amount Total"
        };
        assert!(
            request
                .measures()
                .all(|field| field.table == "Invented" && field.field == expected)
        );
        self.counts.push(request.visual().into());
        Reply {
            revision: self.count_revision.unwrap_or(Revision::Verified),
            result: self.count_failure.map_or_else(
                || {
                    self.count.map_or(Err(QueryFailure::NotRun), |n| {
                        let mut answer = TypedResult {
                            columns: vec![column("[GroupCount]", NativeType::I64)],
                            rows: vec![ResultRow {
                                band: Band::Detail,
                                cells: vec![Atom::Integer(if request.visual() == CARD {
                                    self.card_count.unwrap_or(1)
                                } else {
                                    n
                                })],
                            }],
                        };
                        match self.count_shape {
                            Some(CountShape::WrongName) => {
                                answer.columns[0].name = "[Other]".into()
                            }
                            Some(CountShape::WrongType) => answer.columns[0].ty = NativeType::Text,
                            Some(CountShape::ExtraRow) => answer.rows.push(ResultRow {
                                band: Band::Detail,
                                cells: vec![Atom::Integer(n)],
                            }),
                            Some(CountShape::ExtraColumn) => {
                                answer.columns.push(column("[Other]", NativeType::I64))
                            }
                            Some(CountShape::Total) => answer.rows[0].band = Band::GrandTotal,
                            None => {}
                        }
                        Ok(answer)
                    })
                },
                Err,
            ),
        }
    }

    fn engine_order(&self, page: &str, visual: &str) -> Option<&[SortKey]> {
        (page == PAGE && visual == BAR && !self.order.is_empty()).then_some(self.order.as_slice())
    }
}

fn visual<'a>(report: &'a ReportComparison, id: &str) -> &'a VisualResult {
    report.pages[0]
        .visuals
        .iter()
        .find(|item| item.id == id)
        .unwrap()
}

fn rekey(doc: &mut Value) {
    let state: State = serde_json::from_value(doc["pages"][0]["state"].clone()).unwrap();
    doc["pages"][0]["stateKey"] = json!(state.key().unwrap());
}

fn binding(alias: &str, field: &str, role: &'static str) -> ColumnBinding {
    ColumnBinding {
        result_column: alias.into(),
        table: "T".into(),
        field: field.into(),
        role,
        aggregate: None,
    }
}
