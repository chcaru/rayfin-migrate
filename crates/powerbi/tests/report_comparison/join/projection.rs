use super::*;
use rfm_powerbi::comparison::ColumnRole;

#[test]
fn unexpected_alias_precedes_unread_type_in_either_order() {
    let columns = [
        binding("[group0]", "K", "group"),
        binding("[value0]", "M", "measure"),
    ];
    for reverse in [false, true] {
        let mut answer = TypedResult {
            columns: vec![
                column("[value0]", NativeType::Unread),
                column("[other]", NativeType::I64),
            ],
            rows: vec![],
        };
        if reverse {
            answer.columns.reverse();
        }
        assert_eq!(
            project_result(&columns, answer).err(),
            Some(Reason::Mismatch(G1Class::ColumnMapping)),
            "reverse={reverse}"
        );
    }
}

#[test]
fn malformed_own_binding_is_held_without_blame() {
    let answer = || TypedResult {
        columns: vec![column("v", NativeType::I64)],
        rows: vec![],
    };
    let mut invalid = binding("v", "V", "aggregate");
    invalid.aggregate = Some("UNSUPPORTED");
    for own in [binding("v", "V", "role"), invalid] {
        assert_eq!(
            project_result(&[own], answer()).err(),
            Some(Reason::UnknownShape)
        );
    }
    assert_eq!(
        project_result(
            &[binding("v", "V", "measure"), binding("v", "K", "group")],
            answer()
        )
        .err(),
        Some(Reason::AmbiguousResult)
    );
}

#[test]
fn projection_requires_the_declared_atoms_and_even_omitted_sort_aliases() {
    let cols = [binding("v", "V", "measure"), binding("s", "S", "sort")];
    let answer = |ty, atom| TypedResult {
        columns: vec![column("v", ty), column("s", NativeType::I64)],
        rows: vec![ResultRow {
            band: Band::Detail,
            cells: vec![atom, Atom::Integer(1)],
        }],
    };
    for (ty, wrong) in [
        (NativeType::Decimal4, Atom::Integer(12)),
        (
            NativeType::I64,
            Atom::Decimal {
                coefficient: 12,
                scale: 4,
            },
        ),
        (
            NativeType::Decimal4,
            Atom::Decimal {
                coefficient: 12,
                scale: 5,
            },
        ),
        (NativeType::Date, Atom::Date("2026-02-30".into())),
        (
            NativeType::DateTime,
            Atom::DateTime("2026-01-02T03:04:05.001Z".into()),
        ),
        (
            NativeType::DateTime,
            Atom::DateTime("2026-01-02T03:04:05.01".into()),
        ),
    ] {
        assert_eq!(
            project_result(&cols, answer(ty, wrong)).err(),
            Some(Reason::UnsupportedType),
            "{ty:?}"
        );
    }
    for (ty, atom, expected) in [
        (
            NativeType::Date,
            Atom::Date("2026-01-02".into()),
            rfm_ir::gates::Cell::Date {
                date: "2026-01-02".into(),
            },
        ),
        (
            NativeType::DateTime,
            Atom::DateTime("2026-01-02T03:04:05".into()),
            rfm_ir::gates::Cell::DateTime {
                date_time: "2026-01-02T03:04:05".into(),
            },
        ),
        (
            NativeType::DateTime,
            Atom::DateTime("2026-01-02T03:04:05.123".into()),
            rfm_ir::gates::Cell::DateTime {
                date_time: "2026-01-02T03:04:05.123".into(),
            },
        ),
    ] {
        assert_eq!(
            project_result(&cols, answer(ty, atom)).unwrap().rows()[0].cells,
            [expected]
        );
    }
    let mut missing_sort = answer(NativeType::I64, Atom::Integer(1));
    missing_sort.columns.pop();
    missing_sort.rows[0].cells.pop();
    assert_eq!(
        project_result(&cols, missing_sort).err(),
        Some(Reason::Mismatch(G1Class::ColumnMapping))
    );
}

#[test]
fn typed_columns_bands_and_atoms_are_not_inferred() {
    let answer = TypedResult {
        columns: vec![
            column("group", NativeType::I64),
            column("m", NativeType::Decimal4),
        ],
        rows: vec![
            ResultRow {
                band: Band::Detail,
                cells: vec![
                    Atom::Blank,
                    Atom::Decimal {
                        coefficient: 90071992547409930,
                        scale: 5,
                    },
                ],
            },
            ResultRow {
                band: Band::GrandTotal,
                cells: vec![Atom::Blank, Atom::Blank],
            },
        ],
    };
    let mut aggregate = binding("m", "K", "aggregate");
    aggregate.aggregate = Some("SUM");
    let table = project_result(&[binding("group", "K", "group"), aggregate], answer).unwrap();
    assert_eq!(
        table
            .columns()
            .iter()
            .map(|c| (c.id.clone(), c.ty, c.role))
            .collect::<Vec<_>>(),
        [
            (
                projection_id("T", "K", Projection::Group),
                NativeType::I64,
                ColumnRole::Key
            ),
            (
                projection_id("T", "K", Projection::Aggregate("SUM")),
                NativeType::Decimal4,
                ColumnRole::Measure
            ),
        ]
    );
    assert_eq!(table.rows()[0].role, RowRole::Detail);
    assert_eq!(table.rows()[1].role, RowRole::GrandTotal);
    assert_eq!(
        table.rows()[0].cells[1],
        rfm_ir::gates::Cell::Integer(9007199254740993)
    );
    assert!(table.rows()[1].level == BTreeSet::new());

    let fields = [
        binding("k", "K", "group"),
        binding("g", "G", "group"),
        binding("v", "V", "measure"),
        binding("s", "S", "sort"),
    ];
    let answer = |cells, band| TypedResult {
        columns: vec![
            column("v", NativeType::Text),
            column("g", NativeType::I64),
            column("s", NativeType::I64),
            column("k", NativeType::I64),
        ],
        rows: vec![ResultRow { band, cells }],
    };
    let subtotal = || Band::Subtotal(["k".into()].into());
    let cells = || {
        vec![
            Atom::Text("".into()),
            Atom::Blank,
            Atom::Integer(99),
            Atom::Integer(5),
        ]
    };
    let table = project_result(&fields, answer(cells(), subtotal())).unwrap();
    assert_eq!(table.rows()[0].role, RowRole::Subtotal);
    assert_eq!(
        table.rows()[0].level,
        [projection_id("T", "K", Projection::Group)].into()
    );
    assert_eq!(
        table.rows()[0].cells,
        [
            rfm_ir::gates::Cell::Text("".into()),
            rfm_ir::gates::Cell::Null,
            rfm_ir::gates::Cell::Integer(5)
        ]
    );
    assert_eq!(
        project_result(&fields, answer(vec![Atom::Blank], subtotal())).err(),
        Some(Reason::UnknownShape)
    );
    assert_eq!(
        project_result(&fields, answer(cells(), Band::Uncertified)).err(),
        Some(Reason::UnknownShape)
    );
}
