use rfm_ir::DiagnosticCode;

use crate::budget::{Budget, Index};
use crate::decode::{Decoder, Parsed, Use};
use crate::error::Reason;
use crate::inventory::{AdvancedSlicer, Ignore, Page, SlicerSelection, SyncGroup, Visual};
use crate::json::{Json, Value};
use crate::{Error, List, Text, predicate};

const GENERAL: &str = "/visual/objects/general";
const FILTER_WRAPPER: &str = "/visual/objects/general/properties/filter";
const SELECTOR: &str = "/visual/objects/general/selector";
const SYNC_GROUP: &str = "/visual/syncGroup";

pub(crate) fn header(
    d: &mut Decoder<'_>,
    container: &Json,
    node: &Json,
    kind: &Text,
    out: &mut Visual,
) -> Parsed<()> {
    match kind.as_str() {
        "slicer" => {
            if let Some(sync) = d.get(node, "syncGroup")? {
                d.classify(
                    sync,
                    SYNC_GROUP,
                    &["groupName", "fieldChanges", "filterChanges"],
                    &[],
                    &[],
                )?;
                out.sync = Some(sync_fields(d, sync)?);
            }
        }
        "advancedSlicerVisual" => advanced(d, node, &mut out.advanced_slicer)?,
        _ => other(d, container, node, kind, &mut out.advanced_slicer)?,
    }
    Ok(())
}

pub(crate) fn selection(d: &mut Decoder<'_>, general: &Json) -> Parsed<Option<SlicerSelection>> {
    let (selection, reason) =
        d.independent(|d| d.blocking_child(general, GENERAL, |d| general_entries(d, general)))?;
    Ok(if let Some(reason) = reason {
        Some(SlicerSelection {
            predicate: None,
            refused_by: Some(reason.code()),
            binding_blocker: None,
        })
    } else {
        selection.flatten()
    })
}

fn general_entries(d: &mut Decoder<'_>, general: &Json) -> Parsed<Option<SlicerSelection>> {
    let mut result = None;
    for item in d.b.visits(d.items(general)?.iter()) {
        let item = d.next(item, general)?;
        let props = d.req(item, "properties")?;
        let wrapper = d.get(props, "filter")?;
        let selector = if wrapper.is_some() {
            d.get(item, "selector")?
        } else {
            None
        };
        if selector.is_some() {
            d.classify(item, GENERAL, &["properties", "selector"], &[], &[])?;
        } else {
            d.classify(
                item,
                GENERAL,
                &["properties"],
                &[("selector", Ignore::EditorOrPanePresentation)],
                &[],
            )?;
        }
        d.classify(props, GENERAL, &["filter"], &[], &[])?;
        if let Some(wrapper) = wrapper {
            let (predicate, reason) = if let Some(selector) = selector {
                d.replace_read(wrapper, FILTER_WRAPPER, Use::Read)?;
                d.independent(|d| d.diagnose_child(selector, SELECTOR, Reason::Unsupported))?;
                (None, Some(Reason::Unsupported))
            } else {
                d.independent(|d| {
                    d.data(|d| {
                        d.retaining_child(wrapper, FILTER_WRAPPER, |d| {
                            if result.is_some() {
                                return Err(wrapper.fail(Reason::Unsupported));
                            }
                            d.classify(wrapper, FILTER_WRAPPER, &["filter"], &[], &[])?;
                            predicate::selection(d, d.req(wrapper, "filter")?)
                        })
                    })
                })?
            };
            result = Some(SlicerSelection {
                predicate: predicate.flatten().filter(|_| reason.is_none()),
                refused_by: reason.map(Reason::code),
                binding_blocker: None,
            });
        }
    }
    Ok(result)
}

fn sync_fields(d: &Decoder<'_>, node: &Json) -> Parsed<SyncGroup> {
    Ok(SyncGroup {
        name: d
            .get(node, "groupName")?
            .ok_or_else(|| node.invalid().at_path(SYNC_GROUP))?
            .text()?
            .clone(),
        field_changes: d.opt_bool(node, "fieldChanges")?,
        filter_changes: d.opt_bool(node, "filterChanges")?,
    })
}

fn readable<T>(value: Parsed<T>) -> Parsed<Option<T>> {
    match value {
        Err(failure) if failure.reason == Reason::Invalid => Ok(None),
        value => value.map(Some),
    }
}

fn advanced(d: &Decoder<'_>, node: &Json, out: &mut Option<AdvancedSlicer>) -> Parsed<()> {
    // The body is still refused. Inspect only the selection's presence and sync reach.
    let advanced = out.insert(AdvancedSlicer {
        has_selection: None,
        sync: None,
    });
    if let Some(group) = d.get(node, "syncGroup")? {
        advanced.sync = readable(sync_fields(d, group))?;
    }
    advanced.has_selection = readable(has_selection(d, node))?;
    Ok(())
}

fn has_selection(d: &Decoder<'_>, node: &Json) -> Parsed<bool> {
    let Some(objects) = d.get(node, "objects")? else {
        return Ok(false);
    };
    let Some(general) = d.get(objects, "general")? else {
        return Ok(false);
    };
    for item in d.b.visits(general.items()?.iter()) {
        let item = d.next(item, general)?;
        if let Some(props) = d.get(item, "properties")?
            && d.get(props, "filter")?.is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn other(
    d: &Decoder<'_>,
    container: &Json,
    node: &Json,
    kind: &Text,
    out: &mut Option<AdvancedSlicer>,
) -> Parsed<()> {
    d.next(d.b.step(kind.len() as u64), node)?;
    let slicer = kind
        .as_str()
        .as_bytes()
        .windows(b"slicer".len())
        .any(|part| part.eq_ignore_ascii_case(b"slicer"));
    let has_selection = readable(other_selection(
        d,
        container,
        node,
        slicer,
        kind.as_str() == "listSlicer",
    ))?;
    if slicer || has_selection != Some(false) {
        let sync = if let Some(group) = d.get(node, "syncGroup")? {
            readable(sync_fields(d, group))?
        } else {
            None
        };
        *out = Some(AdvancedSlicer {
            has_selection,
            sync,
        });
    }
    Ok(())
}

fn other_selection(
    d: &Decoder<'_>,
    container: &Json,
    node: &Json,
    slicer: bool,
    list: bool,
) -> Parsed<bool> {
    if let Some(objects) = d.get(node, "objects")? {
        for item in d.b.visits(objects.members()?.iter()) {
            let (name, value) = d.next(item, objects)?;
            if list {
                for entry in d.b.visits(value.items()?.iter()) {
                    let entry = d.next(entry, value)?;
                    if let Some(properties) = d.get(entry, "properties")? {
                        properties.members()?;
                    }
                }
            }
            if object_filter(d, value, name.as_str() == "general", false)? {
                return Ok(true);
            }
        }
    }
    if slicer
        && let Some(config) = d.get(container, "filterConfig")?
        && let Some(filters) = d.get(config, "filters")?
    {
        for entry in d.b.visits(filters.items()?.iter()) {
            if d.get(d.next(entry, filters)?, "filter")?
                .is_some_and(Json::present)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn object_filter(d: &Decoder<'_>, node: &Json, general: bool, under_filter: bool) -> Parsed<bool> {
    match &node.value {
        Value::Object(members) => {
            for entry in d.b.visits(members.iter()) {
                let (name, value) = d.next(entry, node)?;
                let key = name.as_str();
                if (general && key == "filter") || (under_filter && matches!(key, "From" | "Where"))
                {
                    return Ok(true);
                }
                if object_filter(
                    d,
                    value,
                    general,
                    under_filter || matches!(key, "filter" | "selfFilter"),
                )? {
                    return Ok(true);
                }
            }
        }
        Value::Array(values) => {
            for item in d.b.visits(values.iter()) {
                if object_filter(d, d.next(item, node)?, general, under_filter)? {
                    return Ok(true);
                }
            }
        }
        _ => {}
    }
    Ok(false)
}

fn group(visual: &Visual) -> Option<&SyncGroup> {
    visual.sync.as_ref().or_else(|| {
        visual
            .advanced_slicer
            .as_ref()
            .and_then(|v| v.sync.as_ref())
    })
}

fn refusal(visual: &Visual) -> Option<DiagnosticCode> {
    let may_hold_selection = match visual.visual_type.as_ref().map(Text::as_str) {
        Some("advancedSlicerVisual" | "listSlicer") => {
            let has_selection = visual
                .advanced_slicer
                .as_ref()
                .and_then(|v| v.has_selection);
            return (has_selection != Some(false)).then(|| {
                visual
                    .status
                    .refused_by
                    .clone()
                    .unwrap_or_else(|| Reason::Unsupported.code())
            });
        }
        Some("slicer") => true,
        None => !visual.is_group,
        Some(_) => {
            return visual.advanced_slicer.as_ref().and_then(|other| {
                (other.has_selection != Some(false) || !visual.status.read).then(|| {
                    visual
                        .status
                        .refused_by
                        .clone()
                        .unwrap_or_else(|| Reason::Unsupported.code())
                })
            });
        }
    };
    if !visual.slicer_objects_read && visual.selection.is_none() && may_hold_selection {
        visual.status.refused_by.clone()
    } else {
        let selection = visual.selection.as_ref()?;
        selection
            .refused_by
            .as_ref()
            .or(selection.binding_blocker.as_ref())
            .cloned()
    }
}

pub(crate) fn block_queries(b: &Budget, pages: &mut List<Page>) -> Result<(), Error> {
    let mut by_page = List::default();
    let mut by_group = Index::<(usize, DiagnosticCode)>::default();
    let mut order = 0;
    for page in b.visits(pages.iter()) {
        let mut local = None;
        for visual in b.visits(page?.visuals.iter()) {
            let visual = visual?;
            if let Some(code) = refusal(visual) {
                local.get_or_insert_with(|| code.clone());
                if let Some(sync) = group(visual)
                    && by_group.get(b, &sync.name)?.is_none()
                {
                    by_group.insert(b, sync.name.clone(), (order, code))?;
                    order += 1;
                }
            }
        }
        b.list_push(&mut by_page, local)?;
    }
    for entry in b.visits(pages.iter_mut().zip(by_page)) {
        let (page, local) = entry?;
        let blocker = if let Some(code) = local {
            Some(code)
        } else {
            let mut first: Option<&(usize, DiagnosticCode)> = None;
            for visual in b.visits(page.visuals.iter()) {
                if let Some(sync) = group(visual?).filter(|sync| sync.filter_changes != Some(false))
                    && let Some(candidate) = by_group.get(b, &sync.name)?
                    && first.is_none_or(|(order, _)| candidate.0 < *order)
                {
                    first = Some(candidate);
                }
            }
            first.map(|(_, code)| code.clone())
        };
        if let Some(code) = blocker {
            for visual in b.visits(page.visuals.iter_mut()) {
                if let Some(binding) = visual?.query.as_mut().and_then(|q| q.binding.as_mut())
                    && binding.ready
                {
                    binding.ready = false;
                    binding.refused_by = Some(code.clone());
                }
            }
        }
    }
    Ok(())
}
