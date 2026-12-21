use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use rfm_ir::data_app::{DataAppInput, FormModule, Permissions, WindowKind};
use rfm_ir::gates::PixelRect;
use rfm_ir::reference::{ExactValue, RectUnit, Reference, Scenario, Step};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::gates::g4::Tab;
use crate::oracle::Browser;

pub(super) const PROBE_VERSION: u32 = 19;
const SETTLE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(40);
const SNAPSHOT: &str = r"(() => {
    const probe = globalThis.__rfmProbe;
    if (!probe || document.fonts.status !== 'loaded') return null;
    const forms = probe.forms;
    if (typeof forms?.open !== 'function' || typeof forms?.goTo !== 'function') {
        const version = probe.version;
        return {
            driver: 'missing',
            version: Number.isInteger(version) && version >= 0 && version <= 0xffffffff
                ? version : null,
        };
    }
    return { driver: 'ready', snapshot: probe.snapshot() };
})()";

type Record = BTreeMap<String, ExactValue>;
type Instance = u64;
type Address = (String, Option<String>);

#[derive(Debug)]
pub(super) enum ReadError {
    MissingProbeDriver { version: Option<u32> },
    ProbeVersion { found: u32 },
    Other(String),
}

impl ReadError {
    fn message(&self) -> Cow<'_, str> {
        match self {
            Self::MissingProbeDriver {
                version: Some(version),
            } if *version < PROBE_VERSION => format!(
                "The app's probe version {version} is older than {PROBE_VERSION} and has no forms driver; regenerate the app with the current kit"
            )
            .into(),
            Self::MissingProbeDriver { .. } => {
                "The app's probe has no forms driver; regenerate the app with the current kit".into()
            }
            Self::ProbeVersion { found } => format!(
                "Unexpected form probe version {found} (expected {PROBE_VERSION}); regenerate the app with the current kit"
            )
            .into(),
            Self::Other(message) => Cow::Borrowed(message),
        }
    }

    pub(super) fn observation(&self) -> Value {
        let reason = match self {
            Self::MissingProbeDriver { .. } => "missingProbeDriver",
            Self::ProbeVersion { .. } => "probeVersionMismatch",
            Self::Other(message) => return json!(message),
        };
        json!({ "reason": reason, "probeDiagnostic": self.message() })
    }
}

impl From<String> for ReadError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for ReadError {
    fn from(message: &str) -> Self {
        Self::Other(message.into())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "driver", rename_all = "camelCase")]
enum ProbeState {
    Missing { version: Option<u32> },
    Ready { snapshot: Value },
}

#[derive(Debug, Deserialize)]
struct Snapshot {
    #[serde(default)]
    forms: Vec<BrowserForm>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct BrowserForm {
    pub id: String,
    pub view: String,
    pub window: WindowKind,
    pub position: u32,
    pub count: u32,
    pub size: Size,
    pub controls: Vec<BrowserControl>,
    pub status: String,
    pub error: Option<String>,
    pub permissions: Permissions,
    pub updatable: bool,
    pub navigation_buttons: bool,
    pub record_selectors: bool,
    pub pages_read: u64,
    pub host_control: Option<String>,
    pub instance: Option<Instance>,
    pub datasheet: Option<BrowserDatasheet>,
    records: RecordWindow,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub(super) struct BrowserDatasheet {
    pub columns: Vec<BrowserColumn>,
    rows: Vec<BrowserRowHeight>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub(super) struct BrowserColumn {
    pub id: String,
    pub width: f64,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct BrowserRowHeight {
    record: u32,
    height: f64,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub(super) struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct RecordWindow {
    first: u32,
    rows: Vec<Record>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct BrowserControl {
    pub id: String,
    pub kind: String,
    pub record: Option<u32>,
    pub rect: Option<PixelRect>,
    pub text: Option<String>,
    pub value: Option<String>,
    pub value_status: Option<String>,
    pub visible: bool,
    pub enabled: bool,
    pub locked: bool,
    pub field: Option<String>,
    pub list: Option<String>,
    pub list_entity: Option<String>,
    pub bound_column: Option<u8>,
    pub column_count: Option<u8>,
    pub tab_stop: Option<bool>,
    pub decimals: Option<u8>,
    pub limit_to_list: Option<bool>,
    pub link_master: Option<String>,
    pub link_child: Option<String>,
    pub option_value: Option<String>,
    pub rows: Option<Vec<Vec<ExactValue>>>,
}

pub(super) struct FormRead {
    pub state: BrowserForm,
    pub pages: u64,
    pub controls: BTreeMap<(String, Option<u32>), BrowserControl>,
    pub rows: BTreeMap<u32, Record>,
    pub row_heights: BTreeMap<u32, f64>,
}

impl FormRead {
    fn new(state: BrowserForm) -> Self {
        Self {
            pages: state.pages_read,
            state,
            controls: BTreeMap::new(),
            rows: BTreeMap::new(),
            row_heights: BTreeMap::new(),
        }
    }

    fn retain(&mut self, form: BrowserForm) {
        self.pages = self.pages.max(form.pages_read);
        for control in form.controls {
            self.controls
                .insert((control.id.clone(), control.record), control);
        }
        let mut previous = form.records.first;
        for row in form.records.rows {
            let Some(index) = previous.checked_add(1) else {
                break;
            };
            self.rows.insert(index, row);
            previous = index;
        }
        if let Some(sheet) = form.datasheet {
            self.row_heights
                .extend(sheet.rows.into_iter().map(|row| (row.record, row.height)));
        }
    }
}

pub(super) struct Read {
    pub target: FormRead,
    forms: BTreeMap<Address, FormRead>,
}

impl Read {
    pub fn child(&self, control: &str) -> Option<&FormRead> {
        let mut children = self
            .forms
            .values()
            .filter(|form| form.state.host_control.as_deref() == Some(control));
        let first = children.next()?;
        children.next().is_none().then_some(first)
    }
}

pub(super) fn module<'a>(input: &'a DataAppInput, name: &str) -> Option<&'a FormModule> {
    input
        .forms
        .iter()
        .find(|form| form.source.segments().eq(std::iter::once(name)))
}

fn eval(tab: &Tab, expression: String) -> Result<Value, String> {
    let reply = tab
        .call(
            "Runtime.evaluate",
            json!({ "expression": expression, "awaitPromise": true, "returnByValue": true }),
        )
        .map_err(|error| error.to_string())?;
    if let Some(exception) = reply.get("exceptionDetails") {
        return Err(exception["exception"]["description"]
            .as_str()
            .unwrap_or("The form probe raised an exception")
            .to_owned());
    }
    Ok(reply["result"]["value"].clone())
}

fn probe_snapshot(value: Value) -> Result<Option<Snapshot>, ReadError> {
    if value.is_null() {
        return Ok(None);
    }
    let state = serde_json::from_value(value).map_err(|error| error.to_string())?;
    let snapshot = match state {
        ProbeState::Missing { version } => return Err(ReadError::MissingProbeDriver { version }),
        ProbeState::Ready { snapshot } => snapshot,
    };
    let found = snapshot
        .get("version")
        .and_then(Value::as_u64)
        .and_then(|version| u32::try_from(version).ok())
        .ok_or("The form probe snapshot has no valid version")?;
    if found != PROBE_VERSION {
        return Err(ReadError::ProbeVersion { found });
    }
    serde_json::from_value(snapshot)
        .map(Some)
        .map_err(|error| error.to_string().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_forms_driver_only_claims_age_with_an_observed_old_version() {
        let older = probe_snapshot(json!({ "driver": "missing", "version": 18 })).unwrap_err();
        assert_eq!(
            older.message(),
            "The app's probe version 18 is older than 19 and has no forms driver; regenerate the app with the current kit"
        );
        for version in [None, Some(PROBE_VERSION), Some(PROBE_VERSION + 1)] {
            let unknown_or_current =
                probe_snapshot(json!({ "driver": "missing", "version": version })).unwrap_err();
            assert_eq!(
                unknown_or_current.message(),
                "The app's probe has no forms driver; regenerate the app with the current kit"
            );
        }
    }

    #[test]
    fn a_mismatched_forms_probe_names_both_versions() {
        let error = probe_snapshot(json!({ "driver": "ready", "snapshot": { "version": 20 } }))
            .unwrap_err();
        assert_eq!(
            error.message(),
            "Unexpected form probe version 20 (expected 19); regenerate the app with the current kit"
        );
    }

    #[test]
    fn retaining_record_rows_does_not_wrap_the_record_index() {
        let form: BrowserForm = serde_json::from_value(json!({
            "id": "example", "view": "continuous", "window": "page", "position": 0,
            "count": u32::MAX, "size": {"width": 200.0, "height": 100.0}, "status": "ready",
            "controls": [], "permissions": {"edits": false, "additions": false, "deletions": false},
            "updatable": false, "navigationButtons": false, "recordSelectors": false, "pagesRead": 0,
            "records": {"first": u32::MAX-1, "rows": [{}, {}]}
        }))
        .unwrap();
        let mut read = FormRead::new(form.clone());
        read.retain(form);
        assert_eq!(read.rows.keys().copied().collect::<Vec<_>>(), [u32::MAX]);
    }
}

#[cfg(test)]
pub(super) fn missing_probe_read() -> Result<Read, ReadError> {
    probe_snapshot(json!({ "driver": "missing" }))?;
    unreachable!("a missing driver must fail before the snapshot is read")
}

fn settled(
    tab: &Tab,
    instance: Option<Instance>,
    at: Option<(&Address, u32)>,
) -> Result<Vec<BrowserForm>, ReadError> {
    let began = Instant::now();
    let mut previous = Vec::new();
    loop {
        if let Some(snapshot) = probe_snapshot(eval(tab, SNAPSHOT.to_owned())?)? {
            let forms: Vec<_> = snapshot
                .forms
                .into_iter()
                .filter(|form| instance.is_none() || form.instance == instance)
                .collect();
            let position_seen = at.is_none_or(|(address, position)| {
                forms.iter().any(|form| {
                    form.id == address.0
                        && form.host_control == address.1
                        && form.position == position
                })
            });
            if !forms.is_empty()
                && position_seen
                && forms.iter().all(|form| form.status != "loading")
                && forms == previous
            {
                return Ok(forms);
            }
            previous = forms;
        }
        if began.elapsed() >= SETTLE {
            return Err("The form did not settle".into());
        }
        std::thread::sleep(POLL);
    }
}

fn address(form: &BrowserForm) -> Address {
    (form.id.clone(), form.host_control.clone())
}

fn identified(forms: &[BrowserForm], id: &str) -> Result<Address, String> {
    let mut matches = forms.iter().filter(|form| form.id == id);
    let Some(form) = matches.next() else {
        return Err("The scenario's form was not rendered".into());
    };
    if matches.next().is_some() {
        return Err("The scenario's form has more than one rendered instance".into());
    }
    Ok(address(form))
}

fn goto(
    tab: &Tab,
    id: Instance,
    at: &Address,
    position: u32,
) -> Result<Vec<BrowserForm>, ReadError> {
    let args = json!([at.0, position, at.1, id]);
    eval(tab, format!("globalThis.__rfmProbe.forms.goTo(...{args})"))?;
    settled(tab, Some(id), Some((at, position)))
}

fn retain(out: &mut BTreeMap<Address, FormRead>, forms: Vec<BrowserForm>) {
    for form in forms {
        out.entry(address(&form))
            .or_insert_with(|| FormRead::new(form.clone()))
            .retain(form);
    }
}

#[cfg(test)]
pub(super) fn observed_read(target: BrowserForm, children: Vec<BrowserForm>) -> Read {
    let target_address = address(&target);
    let mut forms = BTreeMap::new();
    retain(
        &mut forms,
        std::iter::once(target).chain(children).collect(),
    );
    Read {
        target: forms.remove(&target_address).unwrap(),
        forms,
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(super) struct WindowSize {
    pub width: i64,
    pub height: i64,
}

pub(super) type WindowSizes = BTreeMap<String, WindowSize>;

pub(super) fn window_sizes(
    input: &DataAppInput,
    reference: &Reference,
    scenario: &Scenario,
) -> WindowSizes {
    let mut sizes = BTreeMap::new();
    for page in &reference.pages {
        let Some(form) = module(input, &page.page) else {
            continue;
        };
        let visit = page
            .scenarios
            .iter()
            .find(|other| std::ptr::eq(*other, scenario))
            .or_else(|| {
                page.scenarios
                    .iter()
                    .find(|other| other.steps == scenario.steps)
            });
        if let Some(rect) = visit.and_then(|other| other.window) {
            let factor = if rect.unit == RectUnit::Px { 15 } else { 1 };
            if let (Some(width), Some(height)) = (
                rect.width.checked_mul(factor),
                rect.height.checked_mul(factor),
            ) {
                sizes.insert(form.id.clone(), WindowSize { width, height });
            }
        }
    }
    sizes
}

fn opens(sizes: &WindowSizes, scenario: &Scenario) -> Value {
    let mode = match scenario.state.get("DataMode").map(String::as_str) {
        Some("Edit") => "edit",
        Some("ReadOnly") => "readOnly",
        _ => "propertySettings",
    };
    json!({ "sizes": sizes, "dataMode": mode })
}

pub(super) fn read(
    browser: &Browser,
    url: &str,
    input: &DataAppInput,
    reference: &Reference,
    target: &FormModule,
    scenario: &Scenario,
    supplied_sizes: &mut WindowSizes,
) -> Result<Read, ReadError> {
    let sizes = window_sizes(input, reference, scenario);
    let tab = Tab::open(browser.cdp()).map_err(|error| error.to_string())?;
    tab.navigate(url, (1440, 900))
        .map_err(|error| error.to_string())?;
    settled(&tab, None, None)?;
    let mut instance = None;
    let mut initial = Vec::new();
    for step in &scenario.steps {
        match step {
            Step::Open { page, at } => {
                let form = module(input, page).ok_or("The scenario opens an unknown form")?;
                let args = json!([form.id, at, opens(&sizes, scenario)]);
                let opened = eval(&tab, format!("globalThis.__rfmProbe.forms.open(...{args})"))?;
                supplied_sizes.clone_from(&sizes);
                instance = opened.as_u64();
                let id = instance.ok_or("The form probe did not open a window")?;
                initial = settled(&tab, Some(id), None)?;
            }
            Step::GoTo { page, position } => {
                let id = instance.ok_or("The scenario moves a record before opening a form")?;
                let form =
                    module(input, page).ok_or("The scenario moves through an unknown form")?;
                initial = goto(&tab, id, &identified(&initial, &form.id)?, *position)?;
            }
        }
    }
    let id = instance.ok_or("The scenario has no open step")?;
    let address = identified(&initial, &target.id)?;
    let mut forms = BTreeMap::new();
    retain(&mut forms, initial);

    let positions: BTreeSet<_> = scenario
        .items
        .iter()
        .filter_map(|item| item.record.and_then(|position| position.checked_add(1)))
        .collect();
    for position in positions {
        if position <= forms[&address].state.count && forms[&address].state.status == "ready" {
            retain(&mut forms, goto(&tab, id, &address, position)?);
        }
    }

    for item in scenario.items.iter().filter(|item| item.rows.is_some()) {
        let Some(control) = target
            .controls
            .iter()
            .find(|control| control.name == item.item)
        else {
            continue;
        };
        let children: Vec<_> = forms
            .keys()
            .filter(|key| key.1.as_deref() == Some(&control.dom_id))
            .cloned()
            .collect();
        if let [child] = children.as_slice() {
            // Only read enough rows to check the reference, with one extra to detect a surplus.
            let limit = u32::try_from(item.rows.as_ref().map_or(0, Vec::len))
                .unwrap_or(u32::MAX)
                .saturating_add(1);
            for position in 1..=forms[child].state.count.min(limit) {
                if forms[child].state.status == "ready"
                    && !forms[child].rows.contains_key(&position)
                {
                    retain(&mut forms, goto(&tab, id, child, position)?);
                }
            }
        }
    }
    let target = forms
        .remove(&address)
        .ok_or("The scenario's form was not read")?;
    Ok(Read { target, forms })
}
