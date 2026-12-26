use super::{Disposition, Scan, definition};
use crate::{
    Limits,
    budget::{At, Budget},
    tmdl,
};

#[allow(
    clippy::disallowed_types,
    reason = "The definition decoder already bounded this map"
)]
pub(crate) fn no_roles(parts: &std::collections::BTreeMap<String, Vec<u8>>) -> bool {
    let limits = Limits::default();
    let budget = Budget::new(limits);
    parts
        .iter()
        .filter(|(path, _)| path.ends_with(".tmdl"))
        .all(|(_, bytes)| {
            tmdl::parse(bytes, &budget, limits).is_ok_and(|rows| {
                rows.iter().all(|row| match row.kind {
                    tmdl::Kind::Declaration { key, .. } | tmdl::Kind::Property { key, .. } => {
                        !key.eq_ignore_ascii_case("role")
                    }
                    tmdl::Kind::Description => true,
                })
            })
        })
}

#[allow(
    clippy::disallowed_types,
    reason = "The definition decoder already bounded this map"
)]
pub(crate) fn import_only(parts: &std::collections::BTreeMap<String, Vec<u8>>) -> Option<()> {
    let b = Budget::new(Limits::default());
    let path = "definition/model.tmdl";
    let model = read(&b, path, parts.get(path)?, definition::definition)?;
    let mut tables = parts
        .iter()
        .filter(|(p, _)| p.starts_with("definition/tables/"))
        .peekable();
    tables.peek()?;
    tables
        .all(|(path, bytes)| {
            read(&b, path, bytes, definition::table).is_some_and(|table| {
                !table.partitions.is_empty()
                    && table.partitions.iter().all(|p| {
                        let mode = p
                            .mode
                            .as_deref()
                            .filter(|m| !m.eq_ignore_ascii_case("default"))
                            .or(model.default_mode.as_deref());
                        p.status.read && mode.is_some_and(|m| m.eq_ignore_ascii_case("import"))
                    })
            })
        })
        .then_some(())
}

fn read<T>(
    b: &Budget,
    path: &str,
    bytes: &[u8],
    parse: impl FnOnce(
        &mut definition::Decoder<'_>,
        &[tmdl::Row<'_>],
        &mut Disposition,
    ) -> Result<T, crate::Error>,
) -> Option<T> {
    let doc = b.document(path).ok()??;
    let mut status = Disposition {
        read: true,
        refused_by: None,
        position: b.location(&doc, At::START, "").ok()?,
    };
    let rows = tmdl::parse(bytes, b, Limits::default()).ok()?;
    // The admitted projects have one partition declaration per table, and it is decoded.
    // Wider coverage needs to reconcile decoded partitions against the parsed rows before
    // trusting Scan omissions.
    let out = parse(
        &mut definition::Decoder {
            b,
            scan: &mut Scan::default(),
            doc: &doc,
        },
        &rows,
        &mut status,
    )
    .ok()?;
    status.read.then_some(out)
}
