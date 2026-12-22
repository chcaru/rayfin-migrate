use std::collections::BTreeMap;

use rfm_ir::{DiagnosticCode, SourceLocation};
use rfm_powerbi::{
    List, ModelBinding,
    inventory::{
        ActionKind, BookmarkOrder, Content, Disposition, Field, Filter, Inventory, Predicate,
        Scalar, UndecidedValue, Visual,
    },
};
use serde_json::{Map, Value, json};

mod findings;
mod model;

use findings::{Finding, findings};

pub(super) const FORMAT: &str = "pbi-reference-expected/4";
pub(super) const MODEL_KINDS: &[&str] = &[
    "model",
    "table",
    "column",
    "modelMeasure",
    "hierarchy",
    "partition",
    "relationship",
    "role",
    "culture",
    "perspective",
    "namedExpression",
    "dataSource",
];

pub(super) fn project(fixture: &str, out: &Inventory) -> Value {
    let findings = findings(out);
    let walker = Objects {
        findings: &findings,
        orders: BTreeMap::new(),
        rows: Vec::new(),
    };
    let objects = walker.project(out);
    let diagnostics: Vec<_> = findings.iter().map(Finding::as_json).collect();

    json!({
        "format": FORMAT,
        "fixture": fixture,
        "objects": objects,
        "diagnostics": diagnostics,
        "modelParts": model::parts(out),
        "summary": {
            "counts": out.counts,
            "modelCounts": model::counts(&objects),
            "diagnostics": {"byCode":out.diagnostic_counts},
            "parts": {"ignored":out.coverage.parts.ignored},
            "jsonUnits": {
                "total":out.coverage.json.total,
                "consumed":out.coverage.json.consumed,
                "ignored":out.coverage.json.ignored,
                "unhandled":out.coverage.json.unhandled
            },
            "tmdlUnits": out.coverage.tmdl,
            "ignoredByRule": out.coverage.ignored_by_rule
        }
    })
}

fn part(location: &SourceLocation) -> &str {
    location
        .document
        .as_ref()
        .map_or("", rfm_ir::DocumentPath::as_str)
}

type Id = Vec<Value>;

fn identity(name: &str) -> Id {
    vec![json!(name)]
}

fn child(parent: &[Value], collection: &str, name: Value) -> Id {
    parent
        .iter()
        .cloned()
        .chain([json!(collection), name])
        .collect()
}

struct Objects<'a> {
    findings: &'a [Finding<'a>],
    orders: BTreeMap<(String, &'static str), usize>,
    rows: Vec<Value>,
}

struct State {
    read: bool,
    refusal: Option<DiagnosticCode>,
    codes: Option<Vec<String>>,
}

impl State {
    fn from_refusal(refusal: Option<DiagnosticCode>) -> Self {
        Self {
            read: refusal.is_none(),
            refusal,
            codes: None,
        }
    }

    fn from_status(status: &Disposition, mut codes: Vec<String>) -> Self {
        if let Some(code) = &status.refused_by
            && !codes.iter().any(|value| value == code.as_str())
        {
            codes.push(code.as_str().to_owned());
            codes.sort_unstable();
        }
        Self {
            read: status.read,
            refusal: status.refused_by.clone(),
            codes: Some(codes),
        }
    }
}

impl Objects<'_> {
    fn project(mut self, out: &Inventory) -> Vec<Value> {
        let report = out.source.report.as_str();
        let report_part = part(&out.report_status.position);
        let report_id = identity("report");
        let mut theme = json!({"base":null,"custom":null});
        for t in out.report.themes.iter() {
            if t.custom {
                theme["custom"] = json!({
                    "name": t.name, "type": t.kind, "themeName": t.display_name, "palette": t.palette
                });
            } else {
                theme["base"] = json!({"name":t.name,"type":t.kind});
            }
        }
        let explicit_order: Vec<_> = out
            .pages
            .iter()
            .filter(|p| p.listed)
            .map(|p| &p.name)
            .collect();
        self.object(
            "report",
            &report_id,
            None,
            Some(report),
            Some(State::from_status(
                &out.report_status,
                self.codes(report_part, |f| !f.is_report_child()),
            )),
            json!({
                "theme": theme,
                "pages": {"explicitOrder":explicit_order, "opening":out.opening_page}
            }),
        );

        let (mode, path, external) = match &out.source.model {
            ModelBinding::Local { path, .. } => ("byPath", json!(path), false),
            ModelBinding::External { .. } => ("byConnection", Value::Null, true),
            _ => unreachable!("unexpected model binding kind"),
        };
        self.object(
            "modelBinding",
            &identity("modelBinding"),
            Some(&report_id),
            None,
            None,
            // A catalog records a scan attempt even when one of its required parts refuses.
            json!({"mode":mode,"path":path,"external":external,"scanned":out.model.is_some()}),
        );
        if let Some(model) = &out.model {
            self.model(model);
        }
        self.filters(&out.report.filters, &report_id, report_part);
        for r in out.report.resources.iter() {
            let id = vec![json!("resource"), json!(r.package), json!(r.name)];
            let mut data = json!({"package":r.package,"resourceType":r.kind,"path":r.path});
            if r.status.read && r.kind.as_deref() == Some("Image") {
                data["bytes"] = json!(r.payload.map(|p| p.bytes));
                data["mediaType"] = json!(r.payload.map(|p| p.media_type));
            }
            self.object(
                "resource",
                &id,
                Some(&report_id),
                None,
                Some(State {
                    read: r.status.read,
                    refusal: r.status.refused_by.clone(),
                    codes: None,
                }),
                data,
            );
        }
        for t in out.report.themes.iter().filter(|t| !t.status.read) {
            let slot = if t.custom { "custom" } else { "base" };
            let id = child(&[], "themeReference", json!(slot));
            let location = part(&t.status.position);
            self.object(
                "themeReference",
                &id,
                Some(&report_id),
                Some(location),
                Some(State {
                    read: t.status.read,
                    refusal: t.status.refused_by.clone(),
                    codes: Some(self.codes(location, |f| f.pointer == t.status.position.path)),
                }),
                json!({"name":t.name, "type":t.kind}),
            );
        }

        for p in out.pages.iter() {
            let id = child(&[], "page", json!(p.name));
            let location = part(&p.status.position);
            let binding = p.binding.as_ref().map(|b| {
                let parameters: Vec<_> = b
                    .parameters
                    .iter()
                    .map(|p| json!({"name":p.name,"field":p.field.as_ref().map(field)}))
                    .collect();
                json!({"name":b.name,"type":b.kind,"parameters":parameters})
            });
            let interactions = if p.interactions.is_empty() {
                Value::Null
            } else {
                json!(
                    p.interactions
                        .iter()
                        .map(|i| json!({
                            "source":i.source,"target":i.target,"type":i.kind
                        }))
                        .collect::<Vec<_>>()
                )
            };
            self.object(
                "page",
                &id,
                Some(&report_id),
                Some(location),
                Some(State::from_status(
                    &p.status,
                    self.codes(location, |f| !f.is_filter()),
                )),
                json!({
                    "displayName":p.display_name, "displayOption":p.display_option,
                    "canvas":{"width":p.width,"height":p.height},
                    "hidden":p.visibility.as_deref() == Some("HiddenInViewMode"),
                    "pageType":p.kind,"binding":binding,"interactions":interactions
                }),
            );
            self.filters(&p.filters, &id, location);
            for v in p.visuals.iter() {
                self.visual(v, &id);
            }
        }

        let mut parents = BTreeMap::new();
        self.bookmark_parents(&out.bookmark_order, &report_id, &mut parents);
        for b in out.bookmarks.iter() {
            let id = child(&[], "bookmark", json!(b.name));
            let location = part(&b.status.position);
            let parent = b
                .name
                .as_deref()
                .and_then(|name| parents.get(name))
                .unwrap_or(&report_id);
            let options = b.options.apply_only_to_targets;
            let mut saved = Map::new();
            for (key, choice) in [
                ("applyOnlyToTargetVisuals", options),
                ("suppressActiveSection", b.options.suppress_active_section),
                ("suppressData", b.options.suppress_data),
                ("suppressDisplay", b.options.suppress_display),
            ] {
                if let Some(choice) = choice {
                    saved.insert(key.to_owned(), json!(choice));
                }
            }
            if !b.options.targets.is_empty() {
                saved.insert("targetVisualNames".to_owned(), json!(b.options.targets));
            }
            let options = (!saved.is_empty()).then_some(saved);
            self.object(
                "bookmark",
                &id,
                Some(parent),
                Some(location),
                Some(State::from_status(
                    &b.status,
                    self.codes(location, |_| true),
                )),
                json!({
                    "displayName":b.display_name,"activePage":b.page,"options":options
                }),
            );
        }
        for m in out.extensions.iter() {
            let id = vec![json!("measure"), json!(m.entity), json!(m.name)];
            self.object(
                "measure",
                &id,
                Some(&report_id),
                None,
                None,
                json!({
                    "extension":m.extension,"expression":m.expression,"dataType":m.data_type,
                    "formatString":m.format,"hidden":m.hidden
                }),
            );
        }
        self.rows
    }

    fn codes(&self, file: &str, include: impl Fn(&Finding<'_>) -> bool) -> Vec<String> {
        let mut codes: Vec<_> = self
            .findings
            .iter()
            .filter(|f| f.part == file && include(f))
            .map(|f| f.code().to_owned())
            .collect();
        codes.sort_unstable();
        codes
    }

    fn object(
        &mut self,
        kind: &'static str,
        id: &[Value],
        parent: Option<&[Value]>,
        location: Option<&str>,
        state: Option<State>,
        data: Value,
    ) {
        let collection = match kind {
            "group" => "visual",
            "bookmarkGroup" => "bookmark",
            other => other,
        };
        let order = self
            .orders
            .entry((json!(parent).to_string(), collection))
            .or_default();
        let mut row = json!({"kind":kind,"id":id,"parent":parent,"order":*order});
        *order += 1;
        if let Some(location) = location {
            row["location"] = json!(location);
        }
        if let Some(state) = state {
            row["read"] = json!(state.read);
            row["refusedBy"] = json!(state.refusal);
            if let Some(codes) = state.codes {
                row["codes"] = json!(codes);
            }
        }
        row.as_object_mut()
            .unwrap()
            .extend(data.as_object().unwrap().clone());
        self.rows.push(row);
    }

    fn visual(&mut self, v: &Visual, page: &[Value]) {
        let id = child(page, "visual", json!(v.name));
        let group = v.group_mode.is_some();
        let parent = v
            .parent
            .as_ref()
            .map_or_else(|| page.to_vec(), |p| child(page, "visual", json!(p)));
        let location = part(&v.status.position);
        let data = if group {
            json!({"rect":v.rectangle,"hidden":v.hidden.unwrap_or(false),
                   "displayName":v.group_label,"groupMode":v.group_mode})
        } else if v.name.is_some() || v.visual_type.is_some() {
            visual_data(v)
        } else {
            json!({})
        };
        self.object(
            if group { "group" } else { "visual" },
            &id,
            Some(&parent),
            Some(location),
            Some(State::from_status(
                &v.status,
                self.codes(location, |f| !f.is_filter()),
            )),
            data,
        );
        self.filters(&v.filters, &id, location);
    }

    fn filters(&mut self, filters: &List<Filter>, parent: &[Value], location: &str) {
        for f in filters.iter() {
            let id = child(parent, "filter", json!(f.name));
            self.object(
                "filter",
                &id,
                Some(parent),
                Some(location),
                Some(State::from_refusal(f.refused_by.clone())),
                json!({
                    "filterType":f.kind, "field":f.field.as_ref().map(field),
                    "predicate":f.predicate.as_ref().map(predicate)
                }),
            );
        }
    }

    fn bookmark_parents<'a>(
        &mut self,
        entries: &'a List<BookmarkOrder>,
        parent: &[Value],
        parents: &mut BTreeMap<&'a str, Id>,
    ) {
        for entry in entries.iter() {
            if entry.display_name.is_some() || !entry.children.is_empty() {
                let id = child(&[], "bookmarkGroup", json!(entry.name));
                self.object(
                    "bookmarkGroup",
                    &id,
                    Some(parent),
                    None,
                    None,
                    json!({"displayName":entry.display_name}),
                );
                self.bookmark_parents(&entry.children, &id, parents);
            } else {
                parents.insert(entry.name.as_str(), parent.to_vec());
            }
        }
    }
}

fn visual_data(v: &Visual) -> Value {
    let mut data = json!({
        "rect":v.rectangle,"hidden":v.hidden.unwrap_or(false),"visualType":v.visual_type
    });
    if !v.status.read {
        return data;
    }
    if let Some(q) = &v.query {
        let binding = q.binding.as_ref().unwrap();
        // A decoded query always has a binding result, distinct from visual read status.
        data["queryBinding"] = json!({"ready":binding.ready,"refusedBy":binding.refused_by});
        let bindings: Map<_, _> = q
            .roles
            .iter()
            .map(|role| {
                let projections: Vec<_> = role
                    .projections
                    .iter()
                    .map(|p| {
                        let mut projection =
                            json!({"field":field(&p.field),"queryRef":p.query_ref,"active":p.active});
                        for (key, val) in [
                            ("hidden", json!(p.hidden)),
                            ("displayName", json!(p.display_name)),
                        ] {
                            if !val.is_null() {
                                projection[key] = val;
                            }
                        }
                        projection
                    })
                    .collect();
                (role.name.to_string(), json!(projections))
            })
            .collect();
        data["bindings"] = json!(bindings);
        if !q.sort.is_empty() {
            data["sort"] = json!(
                q.sort
                    .iter()
                    .map(|s| { json!({"field":field(&s.field),"direction":s.direction}) })
                    .collect::<Vec<_>>()
            );
        }
    }
    if let Some(c) = &v.content {
        let content = match c {
            Content::Text(paragraphs) => json!({"paragraphs":paragraphs}),
            Content::Shape(tile) => json!({"tileShape":tile}),
            Content::Undecided(value @ UndecidedValue::TileShape) => {
                data["undecided"] = json!([value]);
                json!({"tileShape":null})
            }
            Content::Image(asset) => json!({"image":asset}),
            Content::Slicer(mode) => slicer_content(v, Some(mode.as_str())),
        };
        data["content"] = content;
    } else if v.visual_type.as_deref() == Some("slicer") {
        data["content"] = slicer_content(v, None);
    }
    if let Some(title) = v
        .formatting
        .iter()
        .find(|p| p.object == "title" && p.property == "text")
        && let Scalar::Text(title) = &title.value
    {
        data["title"] = json!(title);
    }
    if let Some(a) = &v.action {
        let original = match a.kind {
            ActionKind::Back => Some("Back"),
            ActionKind::Page => Some("PageNavigation"),
            ActionKind::Bookmark => Some("Bookmark"),
            ActionKind::Url => Some("WebUrl"),
            ActionKind::ClearSlicers => Some("ClearAllSlicers"),
            ActionKind::Drillthrough => Some("Drillthrough"),
            ActionKind::Tooltip | ActionKind::PageNavigator | ActionKind::BookmarkNavigator => None,
        };
        data["action"] =
            json!({"type":original,"kind":a.kind,"target":a.target,"enabled":a.enabled});
    }
    data
}

fn slicer_content(v: &Visual, mode: Option<&str>) -> Value {
    let sync = v.sync.as_ref().map(|s| {
        json!({
            "groupName":s.name,"fieldChanges":s.field_changes,"filterChanges":s.filter_changes
        })
    });
    let selection = v
        .selection
        .as_ref()
        .map(|s| json!({"predicate":s.predicate.as_ref().map(predicate),"refusedBy":s.refused_by}));
    json!({"slicer":{"mode":mode,"sync":sync,"selection":selection}})
}

fn field(f: &Field) -> Value {
    if let Some(level) = &f.level {
        return json!({"kind":"hierarchyLevel","entity":f.entity,"hierarchy":f.name,"level":level});
    }
    let base = json!({"kind":f.kind,"entity":f.entity,"name":f.name});
    f.aggregate.map_or_else(
        || base.clone(),
        |function| json!({"kind":"aggregation","function":function,"of":base}),
    )
}

fn predicate(p: &Predicate) -> Value {
    match p {
        Predicate::In { field: f, values } => json!({
            "kind":"in","field":field(f),"values":values.iter().map(literal).collect::<Vec<_>>()
        }),
        Predicate::Not { expression } => json!({"kind":"not","operand":predicate(expression)}),
        Predicate::And { left, right } => {
            json!({"kind":"and","left":predicate(left),"right":predicate(right)})
        }
        Predicate::Or { left, right } => {
            json!({"kind":"or","left":predicate(left),"right":predicate(right)})
        }
        Predicate::Comparison {
            field: f,
            operator,
            value,
        } => json!({
            "kind":"comparison","field":field(f),"comparison":operator,"value":literal(value)
        }),
        Predicate::Between {
            field: f,
            lower,
            upper,
        } => json!({
            "kind":"between","field":field(f),"lower":literal(lower),"upper":literal(upper)
        }),
        Predicate::Contains { field: f, text } => json!({
            "kind":"contains","field":field(f),"value":{"type":"string","value":text}
        }),
        Predicate::StartsWith { field: f, text } => json!({
            "kind":"startsWith","field":field(f),"value":{"type":"string","value":text}
        }),
        Predicate::TopN {
            field: f,
            order_by,
            direction,
            count,
            ..
        } => json!({
            "kind":"topN","field":field(f),"top":count,"direction":direction,"orderBy":field(order_by)
        }),
    }
}

fn literal(s: &Scalar) -> Value {
    match s {
        Scalar::Null => json!({"type":"null"}),
        Scalar::Boolean(value) => json!({"type":"boolean","value":value}),
        Scalar::Text(value) => json!({"type":"string","value":value}),
        Scalar::Integer(value) => json!({"type":"integer","value":value}),
        Scalar::Decimal(text) => {
            json!({"type":"double","value":text.as_str().parse::<f64>().unwrap()})
        }
        Scalar::DateTime(value) => json!({"type":"datetime","value":value}),
    }
}
