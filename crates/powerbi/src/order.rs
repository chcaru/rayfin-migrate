use std::cmp::Ordering;

use crate::budget::{Budget, Index};
use crate::decode::Scan;
use crate::error::Reason;
use crate::inventory::{Bookmark, Disposition, Interaction, Page, Visual};
use crate::{Error, List, Text};

pub(crate) type Names = Index<Option<usize>>;

pub(crate) trait Named {
    fn name(&self) -> Option<&Text>;
    fn disposition(&mut self) -> &mut Disposition;
}

macro_rules! named {
    ($($kind:ident),+) => {
        $(impl Named for $kind {
            fn name(&self) -> Option<&Text> { self.name.as_ref() }
            fn disposition(&mut self) -> &mut Disposition { &mut self.status }
        })+
    };
}

named!(Page, Visual, Bookmark);

pub(crate) fn unique<T: Named>(
    b: &Budget,
    scan: &mut Scan,
    list: &mut List<T>,
) -> Result<Names, Error> {
    let mut index = Names::default();
    for i in 0..list.len() {
        b.step(1)?;
        if let Some(name) = list.get(i).and_then(Named::name) {
            if let Some(first) = index.get(b, name)?.copied() {
                index.insert(b, name.clone(), None)?;
                if let Some(old) = first.and_then(|i| list.get_mut(i)) {
                    scan.reject(b, old.disposition(), Reason::Duplicate)?;
                }
                if let Some(new) = list.get_mut(i) {
                    scan.reject(b, new.disposition(), Reason::Duplicate)?;
                }
            } else {
                index.insert(b, name.clone(), Some(i))?;
            }
        }
    }
    Ok(index)
}

pub(crate) fn lookup(b: &Budget, index: &Names, name: &str) -> Result<Option<usize>, Error> {
    Ok(index.get(b, name)?.copied().flatten())
}

pub(crate) fn width(name: Option<&Text>) -> usize {
    name.map_or(0, |name| name.len())
}

fn where_at(pos: &Disposition) -> &str {
    pos.position
        .document
        .as_ref()
        .map_or("", rfm_ir::DocumentPath::as_str)
}

#[derive(Default)]
struct Link {
    parent: Option<usize>,
    mark: Mark,
    children: List<usize>,
}

#[derive(Clone, Copy, Default)]
enum Mark {
    #[default]
    New,
    Active,
    Settled,
    Cyclic,
    Dangling,
}

pub(crate) fn visuals(
    b: &Budget,
    s: &mut Scan,
    vs: &mut List<Visual>,
    interactions: &mut List<Interaction>,
    page_status: &mut Disposition,
) -> Result<Names, Error> {
    b.sort(
        vs,
        |v| width(v.name.as_ref()) + where_at(&v.status).len(),
        |a, b| {
            let z = |v: &Visual| v.rectangle.as_ref().and_then(|rect| rect.z);
            let cmp = match (z(a), z(b)) {
                (Some(a), Some(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
                (a, b) => a.is_some().cmp(&b.is_some()),
            };
            cmp.then_with(|| a.name.cmp(&b.name))
                .then_with(|| where_at(&a.status).cmp(where_at(&b.status)))
        },
    )?;
    let names = unique(b, s, vs)?;
    for entry in b.visits(interactions.iter_mut()) {
        let entry = entry?;
        entry.resolved = lookup(b, &names, &entry.source)?.is_some()
            && lookup(b, &names, &entry.target)?.is_some();
        if !entry.resolved {
            s.reject(b, page_status, Reason::Reference)?;
        }
    }
    let mut links = List::default();
    for i in 0..vs.len() {
        b.step(1)?;
        let vis = vs.get(i).ok_or(Reason::Invalid)?;
        let mut link = Link::default();
        if let Some(parent) = &vis.parent {
            link.parent = lookup(b, &names, parent)?
                .filter(|p| vs.get(*p).is_some_and(|v| v.group_mode.is_some()));
            if link.parent.is_none() {
                link.mark = Mark::Dangling;
                s.reject(
                    b,
                    &mut vs.get_mut(i).ok_or(Reason::Invalid)?.status,
                    Reason::Reference,
                )?;
            }
        }
        b.list_push(&mut links, link)?;
    }

    // Walk the parent graph iteratively; each vertex enters one walk.
    for i in 0..links.len() {
        b.step(1)?;
        let mut walk = List::default();
        let mut next = Some(i);
        let mut refusal = None;
        while let Some(index) = next {
            b.step(1)?;
            let link = links.get_mut(index).ok_or(Reason::Invalid)?;
            match link.mark {
                Mark::Settled => break,
                Mark::Active | Mark::Cyclic => {
                    refusal = Some((Reason::Cycle, Mark::Cyclic));
                    break;
                }
                Mark::Dangling => {
                    refusal = Some((Reason::Reference, Mark::Dangling));
                    break;
                }
                Mark::New => {
                    link.mark = Mark::Active;
                }
            }
            b.list_push(&mut walk, index)?;
            next = link.parent;
        }
        for index in b.visits(walk) {
            let index = index?;
            let link = links.get_mut(index).ok_or(Reason::Invalid)?;
            if let Some((reason, mark)) = refusal {
                link.parent = None;
                link.mark = mark;
                s.reject(
                    b,
                    &mut vs.get_mut(index).ok_or(Reason::Invalid)?.status,
                    reason,
                )?;
            } else {
                link.mark = Mark::Settled;
            }
        }
    }
    let mut roots = List::default();
    for i in 0..links.len() {
        b.step(1)?;
        let parent = links.get(i).ok_or(Reason::Invalid)?.parent;
        let children = match parent {
            Some(parent) => &mut links.get_mut(parent).ok_or(Reason::Invalid)?.children,
            None => &mut roots,
        };
        b.list_push(children, i)?;
    }
    let mut ordered = List::default();
    let mut values = List::default();
    for vis in b.visits(std::mem::take(vs)) {
        b.list_push(&mut values, Some(vis?))?;
    }
    let mut queue = List::default();
    for child in b.visits(roots.iter().rev()) {
        b.list_push(&mut queue, *child?)?;
    }
    while let Some(index) = queue.pop() {
        b.step(1)?;
        let mut vis = values
            .get_mut(index)
            .and_then(Option::take)
            .ok_or(Reason::Invalid)?;
        let link = links.get(index).ok_or(Reason::Invalid)?;
        vis.facts.has_root_group = link.parent.is_some();
        b.list_push(&mut ordered, vis)?;
        for child in b.visits(link.children.iter().rev()) {
            b.list_push(&mut queue, *child?)?;
        }
    }
    *vs = ordered;
    Ok(names)
}

pub(crate) fn document_name(status: &Disposition) -> &str {
    where_at(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::location;
    use crate::inventory::Rectangle;
    use crate::{Limits, codes};

    fn disposition(b: &Budget, document: &str) -> Result<Disposition, Error> {
        Ok(Disposition {
            read: true,
            refused_by: None,
            position: location(b, document)?,
        })
    }

    fn container(
        b: &Budget,
        name: &str,
        document: &str,
        z: Option<f64>,
        tab_order: Option<f64>,
    ) -> Result<Visual, Error> {
        Ok(Visual {
            is_group: false,
            facts: crate::facts::VisualFacts::default(),
            slicer_objects_read: false,
            status: disposition(b, document)?,
            id: None,
            name: Some(b.text(name)?),
            parent: None,
            rectangle: Some(Rectangle {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
                z,
                tab_order,
                angle: None,
            }),
            hidden: None,
            group_label: None,
            group_mode: None,
            visual_type: None,
            query: None,
            filters: List::default(),
            filter_blocker: None,
            selection: None,
            advanced_slicer: None,
            content: None,
            sync: None,
            action: None,
            drill_filter_other_visuals: None,
            formatting: List::default(),
        })
    }

    fn arrange(b: &Budget, items: &mut List<Visual>) -> Result<Names, Error> {
        let mut scan = Scan::default();
        for _ in 0..items.len() {
            scan.part(crate::decode::Use::Read);
        }
        visuals(
            b,
            &mut scan,
            items,
            &mut List::default(),
            &mut disposition(b, "page.json")?,
        )
    }

    fn assert_documents(items: &List<Visual>, expected: &[&str]) {
        assert_eq!(items.len(), expected.len());
        for (item, path) in items.iter().zip(expected) {
            assert_eq!(document_name(&item.status), *path);
        }
    }

    #[test]
    fn siblings_sort_by_optional_z_then_internal_name_not_tab_order() {
        let b = Budget::new(Limits::default());
        let mut items = List::default();
        for (name, path, z, tab) in [
            ("alpha", "last-tie.json", Some(2.0), 4.0),
            ("a-top", "top.json", Some(10.0), 1.0),
            ("z-absent", "absent.json", None, 5.0),
            ("beta", "first-tie.json", Some(2.0), 2.0),
            ("z-back", "back.json", Some(-3.0), 3.0),
        ] {
            let item = container(&b, name, path, z, Some(tab)).unwrap();
            b.list_push(&mut items, item).unwrap();
        }
        arrange(&b, &mut items).unwrap();
        assert_documents(
            &items,
            &[
                "absent.json",
                "back.json",
                "last-tie.json",
                "first-tie.json",
                "top.json",
            ],
        );
    }

    #[test]
    fn nested_group_children_precede_the_next_sibling_and_root() {
        let b = Budget::new(Limits::default());
        let mut items = List::default();
        for (name, z, parent, is_group) in [
            ("root", 6.0, None, false),
            ("child", -4.0, Some("inner"), false),
            ("sibling", 2.0, Some("outer"), false),
            ("inner", -3.0, Some("outer"), true),
            ("outer", 5.0, None, true),
        ] {
            let mut item = container(&b, name, &format!("{name}.json"), Some(z), None).unwrap();
            item.parent = parent.map(|parent| b.text(parent).unwrap());
            if is_group {
                item.group_mode = Some(b.text("ScaleMode").unwrap());
            }
            b.list_push(&mut items, item).unwrap();
        }
        arrange(&b, &mut items).unwrap();
        assert_documents(
            &items,
            &[
                "outer.json",
                "inner.json",
                "child.json",
                "sibling.json",
                "root.json",
            ],
        );
    }

    #[test]
    fn documents_break_duplicate_name_and_z_ties_without_choosing_a_reference() {
        let b = Budget::new(Limits::default());
        let mut items = List::default();
        for path in ["second.json", "first.json"] {
            let item = container(&b, "same", path, Some(5.0), None).unwrap();
            b.list_push(&mut items, item).unwrap();
        }
        let names = arrange(&b, &mut items).unwrap();
        assert_documents(&items, &["first.json", "second.json"]);
        assert_eq!(lookup(&b, &names, "same").unwrap(), None);
        assert!(
            items
                .iter()
                .all(|item| item.status.refused_by == Some(codes::DUPLICATE_IDENTITY))
        );
    }
}
