//! The page-side scripts on synthetic pages: the evidence reader (`assets/evidence.js`) on pages
//! that reproduce the DOM Tableau renders, one fixture per shape it has to tell apart, and the
//! page script (`assets/oracle.js`) against a stand-in for the Embedding API's objects. They need
//! a browser, not the network: run them with
//! `cargo test -p rfm-validate --lib reader_fixtures -- --ignored`.

use std::time::Duration;

use rfm_ir::oracle::{
    DomainCapture, FailureReason, FilterCapture, FilterDomains, Scenario, Size, Step,
};
use serde_json::{Value, json};

use super::evidence::{EVIDENCE_JS, Frame, restore_on_a_fixture};
use super::host::{HostServer, ORACLE_JS};
use super::payload;
use super::session::{Applied, Session, Tab, VIEW_ERROR_JS};
use super::{Browser, CaptureOptions, LaunchOptions};

const TIMEOUT: Duration = Duration::from_secs(20);

/// Serves `page`, then evaluates each expression in turn (awaiting promises) and returns the
/// last one's value.
fn evaluate_in(page: String, expressions: &[&str]) -> Value {
    let browser = Browser::launch(&LaunchOptions::default()).expect("a browser");
    let server = HostServer::start(page).expect("the host server");
    let tab = Tab::open(browser.cdp(), &CaptureOptions::default()).expect("a tab");
    tab.navigate(&server.url(), TIMEOUT)
        .expect("navigation")
        .expect("the page loads");
    let mut last = Value::Null;
    for expression in expressions {
        let result = tab
            .call(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": true, "awaitPromise": true }),
                TIMEOUT,
            )
            .expect("Runtime.evaluate");
        assert!(
            result.get("exceptionDetails").is_none(),
            "{expression}: {result}"
        );
        last = result["result"]["value"].clone();
    }
    last
}

/// Serves `body` in a page, loads the reader into it and returns what `read()` gives for
/// `section` (its `value`, after checking that it was captured).
fn read_section(body: &str, section: &str) -> Value {
    let page = format!(
        "<!doctype html><html><head><style>body {{ margin: 0; font: 12px sans-serif }} \
         .tab-zone {{ position: absolute; width: 240px; height: 90px; overflow: hidden }}\
         </style></head><body>{body}</body></html>"
    );
    let read = evaluate_in(
        page,
        &[
            EVIDENCE_JS,
            &format!("window.__rfmEvidence.read()[{}]", json!(section)),
        ],
    );
    assert_eq!(read["status"], "captured", "{read}");
    read["value"].clone()
}

fn zone(id: u32, kind: &str, top: u32, inner: &str) -> String {
    format!(
        r#"<div class="tab-zone tabZone-{kind}" id="tabZoneId{id}" style="left: 0; top: {top}px">{inner}</div>"#
    )
}

/// One fixture per control shape: a drop-down whose search box is in the DOM unopened, a list
/// whose search is switched off, a single-value slider, a range of numbers whose bounds have
/// hidden edit boxes, a parameter whose title is switched off, a type-in parameter (whose text
/// box Tableau marks as a search box) and two relative-date filters, one with its picker shown.
fn controls_page() -> String {
    [
        zone(
            1,
            "filter",
            0,
            r#"<div class="CategoricalFilter"><h3 class="FilterTitle">Basin</h3>
               <div class="tabComboBox"><span class="tabComboBoxName">(All)</span></div>
               <span class="CFSearchButton">search</span>
               <div class="SmallSearch"><input type="text" role="searchbox" value=""></div></div>"#,
        ),
        zone(
            2,
            "filter",
            100,
            r#"<div class="CategoricalFilter"><h3 class="FilterTitle">Segment</h3>
               <span class="CFSearchButton CFButtonHide"></span>
               <div class="SmallSearch"><input type="text" role="searchbox"></div>
               <div class="FIList" style="height: 60px; overflow: auto">
                 <div class="FIItem"><input type="checkbox" checked><span class="FIText">(All)</span></div>
                 <div class="FIItem"><input type="checkbox" checked><span class="FIText">Alpha</span></div>
                 <div class="FIItem"><input type="checkbox"><span class="FIText">Beta</span></div>
               </div></div>"#,
        ),
        zone(
            3,
            "filter",
            200,
            r#"<div class="CategoricalFilter"><h3 class="FilterTitle">Quarter</h3>
               <div class="sliderText">Q2</div>
               <div class="tableauSlider"><span role="slider" style="display: inline-block; width: 8px; height: 8px"></span></div></div>"#,
        ),
        zone(
            4,
            "filter",
            300,
            r#"<div class="QuantitativeFilter"><h3 class="QFTitle">Amount</h3>
               <div class="QFReadout QFLowerBound"><span class="readoutText">1.5</span><input type="text" style="display: none" value="1.5"></div>
               <div class="QFReadout QFUpperBound"><span class="readoutText">10.25</span><input type="text" style="display: none" value="10.25"></div>
               <div class="tableauSlider"><span role="slider" style="display: inline-block; width: 8px; height: 8px"></span>
                 <span role="slider" style="display: inline-block; width: 8px; height: 8px"></span></div></div>"#,
        ),
        zone(
            5,
            "paramctrl",
            400,
            r#"<div class="ParameterControl"><h3 class="ParamTitle" title="Choose a measure"></h3>
               <div class="tabComboBox"><span class="tabComboBoxName">Profit</span></div></div>"#,
        ),
        zone(
            6,
            "paramctrl",
            500,
            r#"<div class="ParameterControl"><h3 class="ParamTitle">Top N</h3>
               <div class="TypeInDiv"><span class="TypeInQuerySpan"><textarea class="QueryBox" role="searchbox">5</textarea></span></div></div>"#,
        ),
        zone(
            7,
            "filter",
            600,
            r#"<div class="RelativeDateFilter"><div class="RelativeDateFilterBox"><div class="TitleAndControls">
               <h3 class="FilterTitle">Order Date</h3></div><span class="dijitDropDownButton"><button type="button">
               <span class="dijitButtonText">Last 3 months</span></button></span></div></div>"#,
        ),
        zone(
            8,
            "filter",
            700,
            r#"<div class="RelativeDateFilter"><h3 class="FilterTitle">Ship Date</h3>
               <span class="dijitDropDownButton"><button type="button"><span class="dijitButtonText">Next 2 weeks</span></button></span>
               <div class="RelativeDateFilterDialog"><div class="preview"><span>1/4/2026 to 1/17/2026</span></div></div></div>"#,
        ),
    ]
    .concat()
}

#[test]
#[ignore = "needs a browser"]
fn the_control_reader_tells_each_shape_apart() {
    let controls = read_section(&controls_page(), "controls");
    let by_zone = |zone: u32| {
        controls
            .as_array()
            .expect("a list")
            .iter()
            .find(|c| c["zone"] == zone)
            .unwrap_or_else(|| panic!("zone {zone} in {controls}"))
            .clone()
    };
    let fields = |zone: u32| {
        let c = by_zone(zone);
        json!([
            c["kind"],
            c["title"],
            c["mode"],
            c["shownValue"],
            c["readouts"],
            c["search"]
        ])
    };
    // The unopened search box is not a text box, and the search button says search is offered.
    assert_eq!(
        fields(1),
        json!(["filter", "Basin", "dropdown", "(All)", [], true])
    );
    assert_eq!(
        fields(2),
        json!(["filter", "Segment", "list", null, [], false])
    );
    assert_eq!(
        by_zone(2)["members"],
        json!([
            { "label": "(All)", "selected": true },
            { "label": "Alpha", "selected": true },
            { "label": "Beta", "selected": false },
        ])
    );
    assert_eq!(by_zone(2)["multiple"], true);
    assert_eq!(
        fields(3),
        json!(["filter", "Quarter", "slider", null, ["Q2"], null])
    );
    // A range's title is `.QFTitle`; its readouts are the displayed bounds, not the edit boxes.
    assert_eq!(
        fields(4),
        json!(["filter", "Amount", "slider", null, ["1.5", "10.25"], null])
    );
    // A title switched off is no title, though the caption is in its `title` attribute.
    assert_eq!(
        fields(5),
        json!(["parameter", null, "dropdown", "Profit", [], null])
    );
    assert_eq!(
        fields(6),
        json!(["parameter", "Top N", "typeIn", "5", [], null])
    );
    // A relative-date filter names its period; the dates it spans are read only when its picker
    // is on the page.
    assert_eq!(
        fields(7),
        json!([
            "filter",
            "Order Date",
            "dropdown",
            "Last 3 months",
            [],
            null
        ])
    );
    assert_eq!(
        fields(8),
        json!([
            "filter",
            "Ship Date",
            "dropdown",
            "Next 2 weeks",
            ["1/4/2026 to 1/17/2026"],
            null
        ])
    );
}

/// A drop-down that, as Tableau's does, appends its list (in tiles, the later tile first in the
/// DOM, in a scrolling box shorter than the list) and a glass to the body when pressed, and
/// removes both on Escape; and a slider over a filter whose widget's domain has one stop fewer
/// than the handle's range, the first being "(All)".
fn opening_page() -> String {
    let drop_down = zone(
        1,
        "filter",
        0,
        r#"<div class="CategoricalFilter"><h3 class="FilterTitle">Basin</h3>
           <div class="tabComboBox"><span class="tabComboBoxName">(All)</span></div></div>"#,
    );
    let slider = zone(
        2,
        "filter",
        100,
        r#"<div class="CategoricalFilter" widgetid="w2"><h3 class="FilterTitle">Year</h3>
           <div class="sliderText">(All)</div>
           <div class="tableauSlider"><span role="slider" tabindex="0" aria-valuemin="0" aria-valuemax="3" aria-valuenow="0"
             aria-valuetext="(All)" style="display: inline-block; width: 8px; height: 8px"></span></div></div>"#,
    );
    let script = r#"<script>
      const item = (label, selected, all) => `<div class="FIItem FISimpleDropdownItem${all ? ' all-item' : ''}"
        role="option" aria-selected="${selected}" style="height: 20px"><span class="FIText">${label}</span></div>`;
      document.querySelector('.tabComboBox').addEventListener('mousedown', () => {
        const glass = document.createElement('div');
        glass.className = 'tab-glass';
        const list = document.createElement('div');
        list.className = 'CFOuterContainer';
        list.setAttribute('role', 'listbox');
        list.innerHTML = `<div class="CFInnerContainer" style="height: 40px; overflow: auto">
          <div class="tileContainer" style="position: relative; height: 100px">
            <div class="tile" style="position: absolute; top: 60px">${item('Mesa', false)}${item('Null', false)}</div>
            <div class="tile" style="position: absolute; top: 0px">${item('(All)', true, true)}${item('Dune', false)}${item('Cove', false)}</div>
          </div></div>`;
        document.body.append(glass, list);
      });
      document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape') document.querySelectorAll('.tab-glass, .CFOuterContainer').forEach((e) => e.remove());
      });
      window.dijit = { byId: (id) => id === 'w2' ? { oFilter: { table: { tuples: [
        { s: true, t: [{ t: 'i', v: 2014 }] }, { s: true, t: [{ t: 'i', v: 2015 }] }, { s: true, t: [{ t: 'i', v: null }] },
      ] } } } : undefined };
    </script>"#;
    format!(
        "<!doctype html><html><head><style>body {{ margin: 0; font: 12px sans-serif }} \
         .tab-zone {{ position: absolute; width: 240px; height: 90px; overflow: hidden }}\
         </style></head><body>{drop_down}{slider}{script}</body></html>"
    )
}

#[test]
#[ignore = "needs a browser"]
fn a_drop_down_lists_its_members_when_opened_and_a_slider_counts_its_stops() {
    let read = evaluate_in(
        opening_page(),
        &[
            EVIDENCE_JS,
            "(async () => ({ list: await window.__rfmEvidence.listMembers({ zone: 1 }), \
              none: await window.__rfmEvidence.listMembers({ zone: 2 }), \
              open: document.querySelectorAll('.CFOuterContainer, .tab-glass').length, \
              slider: window.__rfmEvidence.sliderAt({ zone: 2, focus: true }), \
              noSlider: window.__rfmEvidence.sliderAt({ zone: 1, focus: true }), \
              controls: window.__rfmEvidence.read().controls }))()",
        ],
    );
    // The slider's stop, label and readout as stepping reads them, its handle focused.
    assert_eq!(
        read["slider"],
        json!({ "now": 0, "min": 0, "max": 3, "label": "(All)", "readout": "(All)", "focused": true, "busy": false })
    );
    assert_eq!(read["noSlider"], Value::Null);
    // In displayed order across tiles, "(All)" flagged; closed again afterwards.
    assert_eq!(
        read["list"],
        json!({ "members": [
            { "label": "(All)", "selected": true, "all": true },
            { "label": "Dune", "selected": false },
            { "label": "Cove", "selected": false },
            { "label": "Mesa", "selected": false },
            { "label": "Null", "selected": false },
        ], "complete": true })
    );
    assert_eq!(read["none"], json!({}));
    assert_eq!(read["open"], 0);
    assert_eq!(read["controls"]["status"], "captured", "{read}");
    let slider = read["controls"]["value"]
        .as_array()
        .expect("a list")
        .iter()
        .find(|c| c["zone"] == 2)
        .expect("the slider")
        .clone();
    assert_eq!(
        json!([slider["mode"], slider["domain"], slider["allStop"]]),
        json!([
            "slider",
            [
                { "value": 2014, "selected": true },
                { "value": 2015, "selected": true },
                { "value": null, "selected": true },
            ],
            true
        ])
    );
}

/// A dashboard of four worksheets whose selection and filter reads each take 400 ms: every
/// call is well within its own timeout, but together they outlast the state's deadline.
const SLOW_WORKBOOK: &str = r"
const slow = (value) => new Promise((resolve) => setTimeout(() => resolve(value), 400));
const worksheet = (name) => ({
  name,
  sheetType: 'worksheet',
  getSelectedMarksAsync: () => slow({ data: [] }),
  getFiltersAsync: () => slow([]),
});
document.getElementById('viz').workbook = {
  activeSheet: { name: 'Overview', sheetType: 'dashboard', worksheets: ['A', 'B', 'C', 'D'].map(worksheet) },
  getParametersAsync: async () => [],
};
";

#[test]
#[ignore = "needs a browser"]
fn the_state_keeps_to_its_deadline_and_says_which_worksheets_it_did_not_read() {
    let page = format!(
        "<!doctype html><html><body><div id=\"viz\"></div><script>{ORACLE_JS}</script>\
         <script>{SLOW_WORKBOOK}</script></body></html>"
    );
    let result = evaluate_in(
        page,
        &["window.rfmOracle.run('state', { timeoutMs: 5000, deadlineMs: 1000 })"],
    );
    assert_eq!(result["ok"], true, "{result}");
    // Measured in the page, so that a slow browser start on a loaded machine does not count.
    let ms = result["ms"].as_u64().expect("ms");
    assert!((1000..1600).contains(&ms), "state took {ms} ms");
    let state = &result["value"];
    // A is read whole; B's selection read runs into the deadline; C and D are not started.
    assert_eq!(
        state["filters"][0],
        json!({ "worksheet": "A", "filters": [] })
    );
    let codes = |list: &str| {
        state[list]
            .as_array()
            .expect("a list")
            .iter()
            .map(|entry| json!([entry["worksheet"], entry["error"]["code"]]))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        codes("selections"),
        [
            json!(["B", "timeout"]),
            json!(["C", "timeout"]),
            json!(["D", "timeout"])
        ]
    );
    assert_eq!(
        codes("filters")[1..],
        [
            json!(["B", "timeout"]),
            json!(["C", "timeout"]),
            json!(["D", "timeout"])
        ]
    );
}

/// A dashboard of three worksheets, each with one categorical filter whose domains list one
/// member, and one whose filter read fails.
const FILTERED_DASHBOARD: &str = r"
const member = (value) => ({ value, formattedValue: String(value) });
const worksheet = (name) => ({
  name,
  sheetType: 'worksheet',
  getFiltersAsync: async () => {
    if (name === 'D') throw new Error('the worksheet is gone');
    return [{
      fieldName: `${name} field`,
      filterType: 'categorical',
      isAllSelected: true,
      appliedValues: [member(1)],
      getDomainAsync: async () => ({ values: [member(1)] }),
    }];
  },
});
document.getElementById('viz').workbook = {
  activeSheet: { name: 'Overview', sheetType: 'dashboard', worksheets: ['A', 'B', 'C', 'D'].map(worksheet) },
};
";

#[test]
#[ignore = "needs a browser"]
fn a_visited_sheet_reads_the_filters_of_the_worksheets_the_state_has_not_read() {
    let page = format!(
        "<!doctype html><html><body><div id=\"viz\"></div><script>{ORACLE_JS}</script>\
         <script>{FILTERED_DASHBOARD}</script></body></html>"
    );
    let result = evaluate_in(
        page,
        &["window.rfmOracle.run('sheetFilters', \
           { timeoutMs: 5000, deadlineMs: 5000, domains: true, skip: ['A', 'C'] })"],
    );
    assert_eq!(result["ok"], true, "{result}");
    let filters = payload::sheet_filters(result["value"].clone()).expect("decodes");
    let read: Vec<_> = filters
        .iter()
        .map(|entry| match &entry.filters {
            FilterCapture::Captured { filters } => {
                let domains = filters.iter().map(|f| {
                    matches!(
                        f.domains,
                        Some(FilterDomains {
                            database: DomainCapture::Captured { .. },
                            ..
                        })
                    )
                });
                (entry.worksheet.as_str(), domains.collect::<Vec<_>>(), None)
            }
            FilterCapture::Failed(failure) => {
                (entry.worksheet.as_str(), Vec::new(), Some(failure.reason))
            }
        })
        .collect();
    assert_eq!(
        read,
        [
            ("B", vec![true], None),
            ("D", vec![], Some(FailureReason::ApiError))
        ]
    );
}
/// A story point that holds only its caption: Tableau reports a contained sheet without a name.
const CAPTION_ONLY_STORY: &str = r"
document.getElementById('viz').workbook = {
  activeSheet: {
    name: 'Story', sheetType: 'story',
    storyPointsInfo: [{ index: 0, caption: 'Only a caption' }, { index: 1, caption: 'A sheet' }],
    activeStoryPoint: {
      index: 0,
      containedSheet: { name: null, sheetType: 'worksheet', worksheets: [], size: { behavior: 'automatic' } },
    },
  },
};
";

#[test]
#[ignore = "needs a browser"]
fn a_story_point_that_holds_no_sheet_reads_as_a_point_without_a_sheet() {
    let page = format!(
        "<!doctype html><html><body><div id=\"viz\"></div><script>{ORACLE_JS}</script>\
         <script>{CAPTION_ONLY_STORY}</script></body></html>"
    );
    let result = evaluate_in(page, &["window.rfmOracle.run('layout', {})"]);
    assert_eq!(result["ok"], true, "{result}");
    let layout = &result["value"];
    assert_eq!(layout["sheet"], Value::Null, "{layout}");
    assert_eq!(layout["story"]["points"][0]["caption"], "Only a caption");
    let decoded: super::payload::WireLayout =
        super::payload::decode("layout", layout.clone()).expect("decodes");
    assert!(decoded.sheet.is_none());
}

/// A worksheet of two marks on a true/false field whose members are shown by aliases, with a
/// stand-in for `selectMarksByValueAsync` that, like Tableau's, matches a value against the
/// shown text and ignores a value that matches nothing.
const ALIASED_FLAG: &str = r"
const marks = [false, true].map((v) => ({ value: v, nativeValue: v, formattedValue: v ? 'On' : 'Off' }));
let selected = [];
const worksheet = {
  name: 'Flags',
  sheetType: 'worksheet',
  selectMarksByValueAsync: async (criteria) => {
    const wanted = criteria[0].value.map(String);
    selected = marks.filter((m) => wanted.includes(m.formattedValue));
  },
  getSelectedMarksAsync: async () => ({
    data: [{ columns: [{ fieldName: 'Flag', dataType: 'bool', index: 0 }], data: selected.map((m) => [m]) }],
  }),
};
document.getElementById('viz').workbook = { activeSheet: worksheet, getParametersAsync: async () => [] };
";

#[test]
#[ignore = "needs a browser"]
fn a_selection_step_fails_when_a_value_it_names_matches_no_mark() {
    let page = format!(
        "<!doctype html><html><body><div id=\"viz\"></div><script>{ORACLE_JS}</script>\
         <script>{ALIASED_FLAG}</script></body></html>"
    );
    let results = evaluate_in(
        page,
        &["(async () => { const out = []; \
           for (const [field, values] of [['Flag', ['On', false]], ['Flag', [true, false]], \
                                          ['Flag', ['On', 'Off']], ['Flag', ['On', true]], ['Other', ['On']]]) { \
             out.push(await window.rfmOracle.run('applyStep', { timeoutMs: 5000, \
               step: { op: 'selectMarks', worksheet: 'Flags', field, values } })); \
           } return out; })()"],
    );
    let outcome = |i: usize| {
        let r = &results[i];
        if r["ok"] == true {
            Ok(r["value"]["selectedMarks"].clone())
        } else {
            Err((
                r["code"].clone(),
                r["message"].as_str().unwrap_or("").to_owned(),
            ))
        }
    };
    // Mixed: the shown value selects its mark, the native one selects nothing and is named.
    let (code, message) = outcome(0).expect_err("a mixed step fails");
    assert_eq!(code, "noMatch");
    assert!(
        message.contains("selected 1 mark(s), none of which matches false")
            && message.contains("text Tableau shows"),
        "{message}"
    );
    // All native: nothing is selected.
    let (code, message) = outcome(1).expect_err("an all-native step fails");
    assert_eq!(code, "noMatch");
    assert!(
        message.contains("selected no mark") && message.contains("text Tableau shows"),
        "{message}"
    );
    // All shown: both marks.
    assert_eq!(outcome(2), Ok(json!(2)));
    // A native value naming a mark its shown value selected matches it.
    assert_eq!(outcome(3), Ok(json!(1)));
    // The selected marks do not hold the step's field: the values cannot be checked.
    let (code, message) = outcome(4).expect_err("an uncheckable step fails");
    assert_eq!(code, "stepFailed");
    assert!(message.contains("no column \"Other\""), "{message}");
}

#[test]
#[ignore = "needs a browser"]
fn an_error_tableau_shows_in_place_of_the_view_is_read_and_a_hidden_one_is_not() {
    let body = format!(
        "{}<div id=\"auth-overlay\"><div class=\"tb-data-source-error-container\" role=\"alert\">\
         <div>Unable to proceed because of an error.</div>  <div>Try again.</div></div></div>",
        zone(
            1,
            "viz",
            0,
            "<div class=\"tab-tvView\" style=\"width: 200px; height: 80px\"></div>"
        )
    );
    let page = format!("<!doctype html><html><body>{body}</body></html>");
    let read = evaluate_in(
        page,
        &[
            EVIDENCE_JS,
            "(() => { const shown = window.__rfmEvidence.read().viewError; \
             document.getElementById('auth-overlay').style.display = 'none'; \
             return [shown, window.__rfmEvidence.read().viewError]; })()",
        ],
    );
    assert_eq!(
        read,
        json!(["Unable to proceed because of an error. Try again.", null])
    );
    // The data capture's check reads the same alert, and not once it is hidden.
    let check = format!(
        "(() => {{ const read = ({VIEW_ERROR_JS}); const shown = read(); \
         document.getElementById('auth-overlay').style.display = 'none'; \
         return [shown, read()]; }})()"
    );
    let page = format!("<!doctype html><html><body>{body}</body></html>");
    assert_eq!(evaluate_in(page, &[&check]), read);
}
#[test]
#[ignore = "needs a browser"]
fn headers_tableau_thins_out_are_read_as_the_labels_it_shows() {
    let skipped = "<div class=\"tab-tvBottomAxis\"><div class=\"tab-vizHeaderWrapper\"></div>\
        <div class=\"tab-vizHeaderWrapper\"></div><div class=\"tab-vizHeaderWrapper\"></div>\
        <div class=\"tab-vizHeaderWrapper\"></div>\
        <div class=\"tab-vizHeaderNonSkippedWrapper\"><div class=\"tab-vizHeaderNonSkippedLabelContainer\">J</div></div>\
        <div class=\"tab-vizHeaderNonSkippedWrapper\"><div class=\"tab-vizHeaderNonSkippedLabelContainer\">M</div></div></div>";
    let whole = "<div class=\"tab-tvYLabel\"><div class=\"tab-vizHeader\">Dune</div>\
        <div class=\"tab-vizHeader\">Mesa</div></div>";
    let page = zone(1, "viz", 0, skipped) + &zone(2, "viz", 100, whole);
    let axes = read_section(&page, "axes");
    let headers = |zone: u32| {
        axes.as_array()
            .expect("a list")
            .iter()
            .find(|a| a["zone"] == zone)
            .map(|a| a["headers"].clone())
    };
    assert_eq!(
        headers(1),
        Some(json!([{ "position": "bottom", "labels": ["J", "M"] }]))
    );
    assert_eq!(
        headers(2),
        Some(json!([{ "position": "left", "labels": ["Dune", "Mesa"] }]))
    );
}
/// Header bands are read per side with their levels, outer level first, and each cell with its
/// label's box and line count; the field labels with their row; and a zone's content box inside
/// its outer padding, border and inner padding.
#[test]
#[ignore = "needs a browser"]
fn header_bands_field_labels_and_a_zones_content_box_are_read_where_tableau_draws_them() {
    let cell = |left: u32, top: u32, width: u32, height: u32, text: &str| {
        format!(
            "<div class=\"tab-vizHeaderWrapper\" style=\"position: absolute; left: {left}px; \
             top: {top}px; width: {width}px; height: {height}px\">\
             <div class=\"tab-vizHeader\" style=\"width: {width}px; line-height: 14px\">{text}</div></div>"
        )
    };
    let columns = format!(
        "<div class=\"tab-tvXLabel\" style=\"position: absolute; left: 40px; top: 0; width: 180px; height: 72px\">\
         <div class=\"tab-fieldLabelContainer\" style=\"position: absolute; top: 0; width: 180px; height: 20px\">\
         <span class=\"tab-vizHeaderFieldLabel\">F</span></div>\
         <div class=\"tab-vizHeaderHolderWrapper\" style=\"position: absolute; top: 20px; width: 180px; height: 52px\">\
         {}{}{}</div></div>",
        cell(0, 0, 180, 20, "A"),
        cell(0, 20, 90, 32, "B"),
        cell(90, 20, 90, 32, "wrapped wrapped wrapped"),
    );
    let rows = format!(
        "<div class=\"tab-tvYLabel\" style=\"position: absolute; left: 0; top: 72px; width: 40px; height: 60px\">\
         <div class=\"tab-vizHeaderHolderWrapper\" style=\"position: absolute; width: 40px; height: 60px\">\
         {}{}</div></div>",
        cell(0, 30, 40, 30, "Y"),
        cell(0, 0, 40, 30, "X"),
    );
    let pane = "<div class=\"tab-tvView\" style=\"position: absolute; left: 40px; top: 72px; width: 180px; height: 60px\"></div>";
    let body = format!(
        "<div class=\"tab-zone tabZone-viz\" id=\"tabZoneId1\" style=\"left: 0; top: 0; width: 260px; height: 170px\">\
         <div class=\"tab-zone-margin\" style=\"position: absolute; inset: 10px 4px 4px 4px; border: 2px solid black\">\
         <div class=\"tab-zone-padding\" style=\"position: absolute; inset: 0; padding: 3px\">\
         <div style=\"position: relative\">{columns}{rows}{pane}</div></div></div></div>"
    );
    let page = format!(
        "<!doctype html><html><head><style>body {{ margin: 0; font: 12px sans-serif }} \
         .tab-zone {{ position: absolute; overflow: hidden }}</style></head><body>{body}</body></html>"
    );
    let read = evaluate_in(page, &[EVIDENCE_JS, "window.__rfmEvidence.read()"]);
    // The zone's rect is the sheet's origin; the content box is inside the 10/4 px margin, the
    // 2 px border and the 3 px padding.
    assert_eq!(
        read["zones"][0]["content"],
        json!({ "x": 9, "y": 15, "width": 242, "height": 146 })
    );
    let axes = &read["axes"]["value"][0];
    let band = |position: &str| {
        axes["headerBands"]
            .as_array()
            .expect("a list")
            .iter()
            .find(|b| b["position"] == position)
            .cloned()
            .expect("the band")
    };
    let top = band("top");
    assert_eq!(
        top["rect"],
        json!({ "x": 49, "y": 35, "width": 180, "height": 52 })
    );
    let levels = top["levels"].as_array().expect("levels");
    assert_eq!(levels.len(), 2);
    assert_eq!(
        levels[0]["rect"],
        json!({ "x": 49, "y": 35, "width": 180, "height": 20 })
    );
    assert_eq!(
        levels[1]["rect"],
        json!({ "x": 49, "y": 55, "width": 180, "height": 32 })
    );
    assert_eq!(levels[1]["cells"][0]["label"]["text"], "B");
    assert_eq!(levels[1]["cells"][0]["label"]["lines"], 1);
    assert!(
        levels[1]["cells"][1]["label"]["lines"].as_u64() > Some(1),
        "{}",
        levels[1]["cells"][1]
    );
    let left = band("left");
    let cells = &left["levels"][0]["cells"];
    assert_eq!(
        (
            cells[0]["label"]["text"].clone(),
            cells[1]["label"]["text"].clone()
        ),
        (json!("X"), json!("Y")),
        "cells in screen order"
    );
    assert_eq!(
        axes["fieldLabelBoxes"][0]["row"],
        json!({ "x": 49, "y": 15, "width": 180, "height": 20 })
    );
    assert_eq!(axes["fieldLabelBoxes"][0]["text"], "F");
}
#[test]
#[ignore = "needs a browser"]
fn custom_shapes_are_read_from_the_model_for_the_zones_on_screen() {
    // Tableau's application model as observed, with minified property names in the path: the
    // reader must find the data by its own names. Zone 9 is not on screen.
    let scene = |images: &[&str]| {
        let list: Vec<Value> = images
            .iter()
            .enumerate()
            .map(|(i, image)| json!({ "shapeId": 8_388_608 + i, "image": image }))
            .collect();
        json!({ "$x": { "$t": { "pm": { "markShapeList": list, "bgColor": "rgb(255,255,255)" } } } })
    };
    let model = json!({ "$2$7": { "$2$11": { "zonesModel": { "$a": {
        "z_4": scene(&["AAAA", "BBBB"]),
        "z_7": scene(&[]),
        "z_9": scene(&["CCCC"]),
    } } } } });
    let viz = "<div class=\"tab-tvView\" style=\"width: 200px; height: 80px\"></div>";
    let body = [
        zone(4, "viz", 0, viz),
        zone(7, "viz", 100, viz),
        zone(9, "viz", 200, viz).replace("top: 200px", "top: 200px; display: none"),
    ]
    .concat();
    let page = format!("<!doctype html><html><body>{body}</body></html>");
    // The shape manager holds every image sent in the session, those of other sheets too.
    let manager =
        "get_shapeManager: () => ({ get_imageKeys: () => ['8388608', '8388609', '8388610'] })";
    let read = evaluate_in(
        page.clone(),
        &[
            EVIDENCE_JS,
            &format!(
                "window.tab = {{ ApplicationModel: {{ get_instance: () => \
                 Object.assign({model}, {{ {manager} }}) }} }}; \
                 window.__rfmEvidence.read().customShapes"
            ),
        ],
    );
    assert_eq!(
        read,
        json!({ "status": "captured", "value": { "zones": [
            { "zone": 4, "shapes": [{ "image": "AAAA" }, { "image": "BBBB" }] },
        ], "loaded": 3 } })
    );
    // Without the model, or without its shape manager, the section fails; it never reads as
    // "no custom shapes".
    for setup in [
        String::new(),
        format!("window.tab = {{ ApplicationModel: {{ get_instance: () => ({model}) }} }};"),
    ] {
        let read = evaluate_in(
            page.clone(),
            &[
                EVIDENCE_JS,
                &format!("{setup} window.__rfmEvidence.read().customShapes"),
            ],
        );
        assert_eq!(read["status"], "failed", "{read}");
    }
}
#[test]
#[ignore = "needs a browser"]
fn a_map_reads_its_basemap_and_scale_and_its_tiles_are_not_the_viz() {
    let tile = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
    let mapbox = format!(
        "<div class=\"tab-tvView\"><div class=\"tvBackgroundContainer\">\
         <div class=\"mapboxgl-map\" style=\"width: 200px; height: 80px\"></div>\
         <img src=\"{tile}\" style=\"width: 20px; height: 20px\"></div></div>\
         <div class=\"tab-MapScale\" title=\"Map scale accuracy: ±2 mi\" style=\"width: 120px\">\
         <label class=\"tab-MapScaleReadout\">~20 mi</label></div>"
    );
    // A map whose background is switched off, its scale bar too: still a map (its attribution).
    let bare = "<div class=\"tab-tvView\"><div class=\"tvBackgroundContainer\"></div></div>\
        <div class=\"tabMapAttribution\"></div>";
    let chart = "<div class=\"tab-tvView\"><canvas class=\"tabCanvas\"></canvas></div>";
    // A server-rendered map: its basemap is in the tiles, and its credit is printed.
    let tiled = format!(
        "<div class=\"tab-tvView\"><div class=\"tvBackgroundContainer\"></div>\
         <img src=\"{tile}\" style=\"width: 200px; height: 80px\"></div>\
         <div class=\"tabMapAttribution\" style=\"width: 120px; height: 12px\"></div>"
    );
    let page = zone(1, "viz", 0, &mapbox)
        + &zone(2, "viz", 100, bare)
        + &zone(3, "viz", 200, chart)
        + &zone(4, "viz", 300, &tiled);
    let axes = read_section(&page, "axes");
    let of = |zone: u32| {
        axes.as_array()
            .expect("a list")
            .iter()
            .find(|a| a["zone"] == zone)
            .cloned()
            .expect("the zone")
    };
    assert_eq!(
        of(1)["map"],
        json!({ "basemap": true, "scale": { "readout": "~20 mi", "length": 120, "accuracy": "±2 mi" } })
    );
    assert_eq!(of(1).get("imageTiles"), Some(&json!(false)));
    assert_eq!(of(2)["map"], json!({ "basemap": false }));
    assert_eq!(of(3)["map"], Value::Null);
    assert_eq!(of(4).get("imageTiles"), Some(&json!(true)));
    assert_eq!(of(4)["map"], json!({ "basemap": true }));
}
/// A pane Tableau paints dark (or tinted) on its canvas is not one mark: hover points go to the
/// marks drawn over the fill. A chart of one colour that fills its pane still gets a point.
#[test]
#[ignore = "needs a browser"]
fn marks_on_a_dark_pane_are_hovered_and_the_pane_is_not() {
    let canvas = |id: &str| {
        format!(
            "<div class=\"tab-tvView\"><canvas class=\"tabCanvas\" id=\"{id}\" width=\"200\" height=\"80\"></canvas></div>"
        )
    };
    let page = format!(
        "<!doctype html><html><head><style>body {{ margin: 0 }} \
         .tab-zone {{ position: absolute; width: 240px; height: 90px }}</style></head><body>{}{}</body></html>",
        zone(1, "viz", 0, &canvas("dark")),
        zone(2, "viz", 100, &canvas("full")),
    );
    let points = evaluate_in(
        page,
        &[
            EVIDENCE_JS,
            r##"(() => {
                const dark = document.getElementById('dark').getContext('2d');
                dark.fillStyle = '#2d2f3e';
                dark.fillRect(0, 0, 200, 80);
                dark.fillStyle = '#5bc0de';
                for (const x of [20, 70, 120, 170]) dark.fillRect(x - 5, 35, 10, 10);
                const full = document.getElementById('full').getContext('2d');
                full.fillStyle = '#4e79a7';
                full.fillRect(0, 0, 200, 80);
                return true;
            })()"##,
            "[1, 2].map((zone) => window.__rfmEvidence.markPoints({ zone, budget: 6 }))",
        ],
    );
    let dark = points[0].as_array().expect("points");
    assert_eq!(dark.len(), 4, "{points}");
    for point in dark {
        let (x, y) = (point["x"].as_f64().unwrap(), point["y"].as_f64().unwrap());
        assert!(
            [20.0, 70.0, 120.0, 170.0]
                .iter()
                .any(|dot| (x - dot).abs() <= 5.0)
                && (35.0..=45.0).contains(&y),
            "{point} is not on a dot"
        );
    }
    assert_eq!(points[1].as_array().expect("points").len(), 1, "{points}");
}

/// A donut's hole is found at its pie's centre, with its radius; a pie with no hole and a lone
/// disk are not holes.
#[test]
#[ignore = "needs a browser"]
fn a_donuts_hole_is_found_and_a_pie_or_a_disk_is_not() {
    let page = format!(
        "<!doctype html><html><head><style>body {{ margin: 0 }} \
         .tab-zone {{ position: absolute; width: 340px; height: 110px }}</style></head><body>{}</body></html>",
        zone(
            1,
            "viz",
            0,
            "<div class=\"tab-tvView\"><canvas class=\"tabCanvas\" id=\"pies\" width=\"300\" height=\"100\"></canvas></div>"
        ),
    );
    let found = evaluate_in(
        page,
        &[
            EVIDENCE_JS,
            r##"(() => {
                const c = document.getElementById('pies').getContext('2d');
                const pie = (x, slices) => {
                    let from = -Math.PI / 2;
                    for (const [share, colour] of slices) {
                        c.fillStyle = colour;
                        c.beginPath();
                        c.moveTo(x, 50);
                        c.arc(x, 50, 40, from, from + share * 2 * Math.PI);
                        c.closePath();
                        c.fill();
                        from += share * 2 * Math.PI;
                    }
                };
                const slices = [[0.6, '#4e79a7'], [0.3, '#f28e2b'], [0.1, '#e15759']];
                // A donut: the pie, and a grey disk of another layer over its centre.
                pie(50, slices);
                c.fillStyle = '#d9d9d9';
                c.beginPath();
                c.arc(50, 50, 22, 0, 2 * Math.PI);
                c.fill();
                pie(150, slices);
                c.fillStyle = '#76b7b2';
                c.beginPath();
                c.arc(250, 50, 30, 0, 2 * Math.PI);
                c.fill();
                return true;
            })()"##,
            "(() => { const r = document.getElementById('pies').getBoundingClientRect(); \
             return window.__rfmEvidence.holes({ zone: 1, centres: [50, 150, 250] \
             .map((x) => ({ x: r.left + x, y: r.top + 50 })) }); })()",
        ],
    );
    let holes = found.as_array().expect("holes");
    assert_eq!(holes.len(), 1, "{found}");
    let radius = holes[0]["radius"].as_f64().expect("radius");
    assert!((20.0..=23.0).contains(&radius), "{found}");
    assert!(
        (holes[0]["x"].as_f64().unwrap() - 50.0).abs() < 1.0,
        "{found}"
    );
}

/// A forced time zone reaches a frame from another site, which runs in its own process (as the
/// view does inside the host page), and the capture's clock says so.
#[test]
#[ignore = "needs a browser"]
fn a_forced_time_zone_reaches_a_frame_from_another_site() {
    // The page loads itself from `localhost`, another site than `127.0.0.1`, once.
    let page = "<!doctype html><html><body><script>\
                if (location.hostname !== 'localhost') document.write(\
                '<iframe src=\"http://localhost:' + location.port + '/\"></iframe>');\
                </script></body></html>"
        .to_owned();
    let browser = Browser::launch(&LaunchOptions::default()).expect("a browser");
    let server = HostServer::start(page).expect("the host server");
    let options = CaptureOptions {
        time_zone: Some("Pacific/Kiritimati".to_owned()),
        ..CaptureOptions::default()
    };
    let tab = Tab::open(browser.cdp(), &options).expect("a tab");
    tab.navigate(&server.url(), TIMEOUT)
        .expect("navigation")
        .expect("the page loads");
    let clock = tab.clock().expect("every frame runs in the forced zone");
    assert_eq!(clock.time_zone, "Pacific/Kiritimati");
    assert!(clock.forced);
}

/// One fixture at two loopback origins: the host owns the API flags and the frame draws the
/// zones. They can agree, disagree, or agree briefly, without changing the resettable state.
const BUTTON_PAGE: &str = r#"<!doctype html><meta charset="utf-8">
<style>
body { margin: 0; overflow: hidden }
iframe { position: absolute; left: 31px; top: 27px; width: 469px; height: 360px; border: 0 }
.tab-zone { position: absolute; width: 80px; height: 40px }
#tabZoneId17 { left: 80px; top: 60px }
#tabZoneId21 { left: 180px; top: 120px; background: green }
#tabZoneId33 { left: 180px; top: 180px; background: blue }
#tabZoneId27 { left: 113px; top: 73px; width: 14px; height: 14px; background: red }
</style>
<div id="viz"></div>
<script>/* ORACLE */</script>
<script>
const mode = location.hash.slice(1);
const coords = (e) => [e.clientX, e.clientY, e.isTrusted];
if (location.hostname === 'localhost') {
  document.body.insertAdjacentHTML('beforeend', `
    <button class="tab-zone" id="tabZoneId17">Toggle</button>
    <div class="tab-zone" id="tabZoneId21" hidden></div>
    <div class="tab-zone" id="tabZoneId33" hidden></div>
    <div class="tab-zone" id="tabZoneId27" hidden></div>`);
  const button = document.getElementById('tabZoneId17');
  const panel = document.getElementById('tabZoneId21');
  const other = document.getElementById('tabZoneId33');
  if (mode === 'outside') button.style.left = '418px';
  if (mode === 'covered') document.getElementById('tabZoneId27').hidden = false;
  if (mode === 'already') panel.hidden = false;
  if (mode === 'missing') panel.remove();
  if (mode === 'late') {
    button.hidden = true;
    setTimeout(() => { button.hidden = false; }, 3000);
  }
  document.addEventListener('click', (e) => {
    parent.postMessage({ click: coords(e), pressed: e.target === button }, '*');
  }, true);
  addEventListener('message', ({ source, data }) => {
    if (source !== parent) return;
    panel.hidden = !data.panel;
    other.hidden = !data.other;
  });
} else {
  const viz = document.getElementById('viz');
  const panel = { id: 21, type: 'blank', isVisible: mode === 'already' };
  const other = { id: 33, type: 'blank', isVisible: false };
  const objects = mode === 'missing' ? [other] : [panel, other];
  const book = { activeSheet: { name: 'Board', sheetType: 'dashboard', objects },
    getParametersAsync: async () => [], revertAllAsync: async () => {
      if (mode !== 'revert-closes') return;
      panel.isVisible = false;
      frame.contentWindow.postMessage({ panel: false, other: false }, '*');
    } };
  viz.workbook = book;
  // HostServer serves only fixed paths. The fragment selects the case; a different path
  // ensures that navigating to the original address again loads a document.
  history.replaceState(null, '', '/index.html' + location.hash);
  const loads = Number(sessionStorage.loads || 0) + 1;
  sessionStorage.loads = loads;
  const clicks = [];
  window.pressLog = { loads, clicks };
  document.addEventListener('click', (e) => clicks.push(coords(e)), true);
  document.addEventListener('mousemove', (e) => { pressLog.mouse = coords(e); });
  const frame = document.createElement('iframe');
  frame.src = 'http://localhost:' + location.port + '/' + location.hash;
  frame.onload = () => viz.dispatchEvent(new Event('firstinteractive'));
  let pageOnlyShown = false;
  addEventListener('message', ({ source, data }) => {
    if (source !== frame.contentWindow || !data.click) return;
    clicks.push(data.click);
    if (!data.pressed || mode === 'nothing') return;
    const draw = (panel, other) => frame.contentWindow.postMessage({ panel, other }, '*');
    const show = !panel.isVisible;
    switch (mode) {
      case 'other-zone': other.isVisible = true; draw(false, true); break;
      case 'flag-only': panel.isVisible = true; break;
      case 'page-only':
        pageOnlyShown = !pageOnlyShown;
        draw(pageOnlyShown, false);
        break;
      case 'another-sheet':
        book.activeSheet = { ...book.activeSheet, name: 'Other board' };
        panel.isVisible = true;
        draw(true, false);
        break;
      case 'slow':
        setTimeout(() => { panel.isVisible = show; draw(show, false); }, 1000);
        break;
      case 'unlisted':
        book.activeSheet = { ...book.activeSheet, objects: [other] };
        draw(true, false);
        break;
      case 'on-leave':
        // The mouse leaves the button only when the wait for the panel is over.
        document.addEventListener('mousemove', (e) => {
          if (e.clientX || e.clientY) return;
          panel.isVisible = true;
          draw(true, false);
        });
        break;
      case 'briefly':
        panel.isVisible = true;
        draw(true, false);
        setTimeout(() => { panel.isVisible = false; draw(false, false); }, 250);
        break;
      default: panel.isVisible = show; draw(show, false);
    }
  });
  document.body.append(frame);
}
</script>"#;

fn button_fixture() -> (HostServer, Browser, CaptureOptions) {
    let server =
        HostServer::start(BUTTON_PAGE.replace("/* ORACLE */", ORACLE_JS)).expect("fixture server");
    let mut launch = LaunchOptions::default();
    launch
        .extra_args
        .push("--force-device-scale-factor=1".into());
    let browser = Browser::launch(&launch).expect("a browser for the press fixture");
    let options = CaptureOptions {
        viewport: Size {
            width: 500,
            height: 400,
        },
        activation_timeout: Duration::from_secs(2),
        load_retries: 0,
        ..CaptureOptions::default()
    };
    (server, browser, options)
}

fn button_session<'a>(
    server: &HostServer,
    browser: &Browser,
    options: &'a CaptureOptions,
    case: &str,
) -> Session<'a> {
    let mut session = Session {
        tab: Tab::open(browser.cdp(), options).expect("fixture tab"),
        options,
        page_url: format!("{}#{case}", server.url()),
        diagnostics: rfm_ir::Diagnostics::new(),
        findings: payload::Findings::default(),
    };
    session
        .load()
        .unwrap_or_else(|e| panic!("{case}: fixture load: {e}"));
    session
}

fn apply_presses(session: &Session<'_>, shown: &[bool]) -> Applied {
    session
        .apply_steps(&Scenario {
            id: "presses".into(),
            steps: shown
                .iter()
                .map(|&shown| Step::PressButton {
                    button: 17,
                    zone: 21,
                    shown,
                })
                .collect(),
        })
        .expect("drive the press through the session")
}

fn press_log(session: &Session<'_>) -> Value {
    let read = session
        .tab
        .call(
            "Runtime.evaluate",
            json!({ "expression": "pressLog", "returnByValue": true }),
            TIMEOUT,
        )
        .expect("fixture click and load counts");
    assert!(read.get("exceptionDetails").is_none(), "{read}");
    read["result"]["value"].clone()
}

fn press_readings(session: &Session<'_>, zone: i64) -> (Option<bool>, bool) {
    let sheet = session
        .layout()
        .expect("layout call")
        .expect("layout")
        .sheet
        .expect("a sheet");
    let by_api = sheet
        .layout()
        .1
        .iter()
        .find(|o| o.id == zone)
        .map(|o| o.visible);
    let frame = Frame::attach_bare(&session.tab).expect("observe the fixture frame");
    let rendered = frame
        .evaluate(
            &format!("(document.getElementById('tabZoneId{zone}')?.offsetWidth ?? 0) > 0"),
            TIMEOUT,
        )
        .expect("fixture DOM visibility");
    (
        by_api,
        rendered.as_bool().expect("DOM visibility is boolean"),
    )
}

#[test]
#[ignore = "needs a browser"]
fn a_press_opens_and_a_second_press_closes() {
    let (server, browser, options) = button_fixture();
    for (case, flag) in [
        ("toggle", true),
        ("page-only", false),
        ("slow", true),
        ("late", true),
    ] {
        let session = button_session(&server, &browser, &options, case);
        let opening = apply_presses(&session, &[true]);
        assert!(
            opening.failure.is_none(),
            "{case}: opening: {:?}",
            opening.failure
        );
        assert_eq!(press_readings(&session, 21), (Some(flag), true), "{case}");
        let log = press_log(&session);
        assert_eq!(log["clicks"], json!([[120, 80, true]]), "{case}");
        assert_eq!(
            log["mouse"],
            json!([0, 0, true]),
            "{case}: the mouse stayed on the button"
        );
        drop(session);

        let session = button_session(&server, &browser, &options, case);
        let both = apply_presses(&session, &[true, false]);
        assert!(
            both.failure.is_none(),
            "{case}: open and close: {:?}",
            both.failure
        );
        assert_eq!(both.steps_ms.len(), 2, "{case}");
        assert_eq!(press_readings(&session, 21), (Some(false), false), "{case}");
        assert_eq!(
            press_log(&session)["clicks"],
            json!([[120, 80, true], [120, 80, true]]),
            "{case}"
        );
    }
}

#[test]
#[ignore = "needs a browser"]
fn a_press_that_does_something_else_fails() {
    let (server, browser, options) = button_fixture();
    for (case, sheet, flag, page) in [
        ("nothing", "Board", Some(false), false),
        ("other-zone", "Board", Some(false), false),
        ("flag-only", "Board", Some(true), false),
        ("briefly", "Board", Some(false), false),
        ("on-leave", "Board", Some(false), false),
        ("unlisted", "Board", None, true),
        ("another-sheet", "Other board", Some(true), true),
    ] {
        let session = button_session(&server, &browser, &options, case);
        let outcome = apply_presses(&session, &[true]);
        let failure = outcome
            .failure
            .unwrap_or_else(|| panic!("{case}: a wrong press held"));
        assert_eq!(
            failure.reason,
            FailureReason::StepFailed,
            "{case}: {failure}"
        );
        let reading =
            format!("zone 21 is Seen {{ sheet: {sheet:?}, by_api: {flag:?}, on_page: {page} }}");
        assert!(
            failure.message.starts_with("pressButton: "),
            "{case}: {failure}"
        );
        assert!(failure.message.contains(&reading), "{case}: {failure}");
        assert_eq!(
            press_log(&session)["clicks"],
            json!([[120, 80, true]]),
            "{case}"
        );
        if case == "other-zone" {
            assert_eq!(press_readings(&session, 33), (Some(true), true));
        }
        if case == "on-leave" {
            assert_eq!(press_readings(&session, 21), (Some(true), true));
        }
    }
}

#[test]
#[ignore = "needs a browser"]
fn a_press_that_cannot_be_made_is_not_made() {
    let (server, browser, options) = button_fixture();
    for (case, shown, message) in [
        (
            "covered",
            true,
            "button 17 is covered at its middle by zone 27",
        ),
        ("outside", true, "button 17 is not wholly on screen"),
        ("already", true, "by_api: Some(true), on_page: true"),
        ("nothing", false, "by_api: Some(false), on_page: false"),
        ("missing", true, "by_api: None, on_page: false"),
    ] {
        let session = button_session(&server, &browser, &options, case);
        let outcome = apply_presses(&session, &[shown]);
        assert_eq!(press_log(&session)["clicks"], json!([]), "{case}: clicked");
        let failure = outcome
            .failure
            .unwrap_or_else(|| panic!("{case}: an impossible press held"));
        assert_eq!(
            failure.reason,
            FailureReason::StepFailed,
            "{case}: {failure}"
        );
        assert!(failure.message.contains(message), "{case}: {failure}");
    }
}

#[test]
#[ignore = "needs a browser"]
fn the_view_reloads_after_a_successful_or_failed_press() {
    let (server, browser, options) = button_fixture();
    for (case, succeeded) in [("toggle", true), ("other-zone", false)] {
        let mut session = button_session(&server, &browser, &options, case);
        let baseline = session
            .read_state()
            .expect("state call")
            .expect("opening state");
        assert_eq!(press_readings(&session, 21), (Some(false), false), "{case}");
        assert_eq!(press_log(&session)["loads"], 1, "{case}");
        let outcome = apply_presses(&session, &[true]);
        assert_eq!(
            outcome.failure.is_none(),
            succeeded,
            "{case}: {:?}",
            outcome.failure
        );
        assert_eq!(
            (
                press_readings(&session, 21).1,
                press_readings(&session, 33).1
            ),
            (succeeded, !succeeded),
            "{case}: the fired click left a panel on the page"
        );
        session
            .reset(&baseline)
            .expect("reset call")
            .expect("reset after a press");
        assert_eq!(
            press_log(&session)["loads"],
            2,
            "{case}: expected exactly one reload after the press"
        );
        assert_eq!(press_readings(&session, 21), (Some(false), false), "{case}");
        assert_eq!(press_readings(&session, 33), (Some(false), false), "{case}");
        session
            .reset(&baseline)
            .expect("reset call")
            .expect("reset without a press");
        assert_eq!(
            press_log(&session)["loads"],
            2,
            "{case}: reset without a press must not reload"
        );
    }
}

/// At two device pixels to the CSS pixel the click lands on the same middle.
#[test]
#[ignore = "needs a browser"]
fn a_press_lands_on_the_middle_at_two_device_pixels() {
    let (server, _, options) = button_fixture();
    let mut launch = LaunchOptions::default();
    launch
        .extra_args
        .push("--force-device-scale-factor=2".into());
    let browser = Browser::launch(&launch).expect("a browser at two device pixels");
    let options = CaptureOptions {
        device_scale_factor: 2.0,
        ..options
    };
    let session = button_session(&server, &browser, &options, "toggle");
    let applied = apply_presses(&session, &[true]);
    assert_eq!(press_log(&session)["clicks"], json!([[120, 80, true]]));
    assert!(applied.failure.is_none(), "{:?}", applied.failure);
}

/// Tableau's revert closes the panel; evidence's restore of the sheet opens it again. Whether
/// the restore then succeeds is not judged here.
#[test]
#[ignore = "needs a browser"]
fn evidence_presses_again_when_it_restores_a_sheet() {
    let (server, browser, options) = button_fixture();
    let session = button_session(&server, &browser, &options, "revert-closes");
    let scenario = Scenario {
        id: "open".into(),
        steps: vec![Step::PressButton {
            button: 17,
            zone: 21,
            shown: true,
        }],
    };
    let applied = session.apply_steps(&scenario).expect("steps");
    assert!(applied.failure.is_none(), "{:?}", applied.failure);
    let (restored, session) = restore_on_a_fixture(&browser, session, &scenario, "Board");
    assert_eq!(
        press_log(&session)["clicks"],
        json!([[120, 80, true], [120, 80, true]]),
        "{restored:?}"
    );
    assert_eq!(press_readings(&session, 21), (Some(true), true));
}

/// A stand-in for Tableau's application model, with minified names around the data's own:
/// zone 7 highlights tuple 1 in a pane with two dimensions and a measure, and tuple 3 in a second
/// pane with one dimension reached through an alias index; zone 8 has no selection model.
/// The first pane's descriptor names its axes' fields (one entry not a name); the second has none.
/// The dictionary's segments are listed out of order.
const HIGHLIGHT_MODEL: &str = r"
const pane0 = { vizPaneColumns: [
  { tupleIds: [1, 2] },
  { valueIndices: [1, 2], aliasIndices: [] },
  { valueIndices: [0, 0], aliasIndices: [] },
  { valueIndices: [0, 1], aliasIndices: [] },
], paneDescriptor: { xFields: ['[ds].[none:Y:ok]'], yFields: ['[ds].[sum:M:qk]', null] } };
const pane1 = { vizPaneColumns: [{ tupleIds: [3, 4] }, { valueIndices: [], aliasIndices: [2, -1] }] };
const columns = [
  { fn: '[system:visual].[tuple_id]', fieldRole: 'unknown', paneIndices: [0, 1], columnIndices: [0, 0] },
  { fn: '[ds].[none:A:nk]', fieldCaption: 'A', dataType: 'cstring', fieldRole: 'dimension', paneIndices: [0, 1], columnIndices: [1, 1] },
  { fn: '[ds].[none:Y:ok]', fieldCaption: 'Y', dataType: 'integer', fieldRole: 'dimension', paneIndices: [0], columnIndices: [2] },
  { fn: '[ds].[sum:M:qk]', fieldCaption: 'SUM(M)', dataType: 'real', fieldRole: 'measure', paneIndices: [0], columnIndices: [3] },
];
const root = {
  pm: { dataDictionary: { dataSegments: {
    1: { dataColumns: [{ dataType: 'cstring', dataValues: ['x', 'y'] }] },
    0: { dataColumns: [{ dataType: 'cstring', dataValues: ['a'] }, { dataType: 'integer', dataValues: [2020] }, { dataType: 'real', dataValues: [1.5, 2.5] }] },
  } } },
  $q: { $r: { zonesModel: { $a: {
    z_7: {
      $x: { $s: { brushingSelectionList: [
        { selectionType: 'tuples', objectIds: [1, 3] },
        { selectionType: 'nodes', objectIds: [], selectedNodes: [{ nodeHash: 1 }] },
      ] } },
      $y: { vizData: { paneColumnsData: { vizDataColumns: columns, paneColumnsList: [pane0, pane1] } } },
    },
    z_8: { $x: {} },
  } } } },
};
window.tab = { ApplicationModel: { get_instance: () => root } };
";

#[test]
#[ignore = "needs a browser"]
fn the_highlight_reader_extracts_highlighted_tuples_from_the_model() {
    use super::highlights::{HIGHLIGHTS_JS, decode};
    let page =
        format!("<!doctype html><html><body><script>{HIGHLIGHT_MODEL}</script></body></html>");
    let call = format!("({HIGHLIGHTS_JS})({{ zones: [7, 8, 9] }})");
    let read = evaluate_in(page, &[&call]);
    // No element of the page is zone 7, so it shows no image tiles from Tableau's server.
    assert_eq!(
        read["zones"]["7"],
        json!({
            "serverRendered": false,
            "tuples": [1, 3],
            "others": ["nodes"],
            "columns": [
                { "fn": "[ds].[none:A:nk]", "caption": "A", "dataType": "cstring" },
                { "fn": "[ds].[none:Y:ok]", "caption": "Y", "dataType": "integer" },
            ],
            "panes": [
                {
                    "columns": [0, 1], "ids": [1, 2], "axes": ["[ds].[none:Y:ok]", "[ds].[sum:M:qk]"],
                    "rows": [{ "tupleId": 1, "cells": [["v", "x"], ["v", 2020]] }],
                },
                {
                    "columns": [0], "ids": [3, 4], "axes": [],
                    "rows": [{ "tupleId": 3, "cells": [["a", "y"]] }],
                },
            ],
        }),
        "{read}"
    );
    assert_eq!(read["zones"]["8"], Value::Null, "{read}");
    assert_eq!(read["zones"]["9"], Value::Null, "{read}");
    let worksheets = [(7, "W".to_owned()), (8, "V".to_owned())];
    let decoded = decode(&worksheets, Ok(read), |_| None);
    assert_eq!(decoded.len(), 2, "{decoded:?}");
    assert!(decoded[0].failure.is_some(), "{decoded:?}");
    assert_eq!(decoded[1].worksheet, "W");
    assert_eq!(decoded[1].panes.len(), 2);
    assert_eq!(
        (decoded[1].tuple_ids_seen, decoded[1].tuple_ids_decoded),
        (2, 2)
    );

    let empty = evaluate_in(
        "<!doctype html><html><body></body></html>".into(),
        &[&format!("({HIGHLIGHTS_JS})({{ zones: [7] }})")],
    );
    assert!(empty["missing"].is_string(), "{empty}");
}

/// A stand-in for Tableau's scenes of five viz zones, with minified names around the data's own.
/// Zone 4 has two panes side by side (domain units 10 px wide and 2 px high) whose keys come in
/// a typed array: a label in the right pane, drawn in two styles over two lines, and a text mark
/// in the left pane, in a table of its own whose style is the label's first. Its view scrolls
/// 10 px to the right. A label with no runs and one whose runs are all empty are left out.
/// Zone 5 is not in the model, zone 6 has no scene and shows image tiles, zone 7 has more marks
/// than are read, and zone 8 has a label table whose key names no pane. Zones 11 and 12 are a
/// story's: the story's own zones model holds them without a scene (11, a flipboard) or with one
/// (12), and the story point's dashboard, in a zones model nested beside it, holds both with a
/// scene, so 11 reads the nested one and 12 is ambiguous. Zone 13 is two small multiples whose
/// panes share their key, its text marks each naming their pane, and a label whose table does not
/// name panes, found through the text mark of its tuple; zone 14's mark names a pane its table
/// does not have.
const LABEL_MODEL: &str = r"
const extents = (keys) => ({ PerPaneExtents: {
  PaneKey: Uint32Array.from(keys), pane_row: [0, 0], pane_col: [0, 1], pane_layer: [0, 0],
  pane_px_left: Float64Array.of(0, 130), pane_px_right: Float64Array.of(130, 260),
  pane_px_top: [0, 0], pane_px_bottom: [100, 100],
  DomainLeft: [0, 0], DomainRight: [13, 13], DomainTop: [0, 0], DomainBottom: [50, 50],
} });
const styles = (fonts) => ({
  font: fonts, font_size: Float32Array.of(9, 12), font_weight: Uint8Array.of(0, 1),
  font_style: Uint8Array.of(0, 0), underline: [false, true], strikethrough: [false, false],
  text_style_color: Int32Array.of(-13421773, 0x7f0000ff), text_orientation: Uint8Array.of(1, 1),
});
const labels = {
  Encodings: { tuple_id: [5, 6, 8], x: [3, 0, 0], y: [20, 0, 0], width: [30, 1, 1], height: [24, 1, 1],
    text_run_offset: [0, 3, 3], text_run_count: [3, 0, 1] },
  TextRunTable: { text_run: ['-38K', 'QTD', '', ''], text_run_x: [0, 2, 30, 0],
    text_run_y: [-14, -2, -14, 0], text_style_id: [0, 1, 0, 0] },
  TextStyleTable: styles(['Tableau Book', 'Tableau Bold']),
};
const text = {
  Encodings: { tuple_id: [9], x: [6.5], y: [25], width: [40], height: [16],
    text_run_offset: [0], text_run_count: [1] },
  TextRunTable: { text_run: ['Mesa'], text_run_x: [-20], text_run_y: [4], text_style_id: [0] },
  TextStyleTable: styles(['Tableau Book', 'Tableau Book']),
};
const pane0 = { vizPaneColumns: [{ tupleIds: [9] }, { valueIndices: [0], aliasIndices: [] }] };
const pane1 = { vizPaneColumns: [{ tupleIds: [6, 5] }, { valueIndices: [], aliasIndices: [-2, -3] }] };
const columns = [
  { fn: '[system:visual].[tuple_id]', fieldRole: 'unknown', paneIndices: [0, 1], columnIndices: [0, 0] },
  { fn: '[ds].[none:Basin:nk]', fieldCaption: 'Basin', dataType: 'cstring', fieldRole: 'dimension', paneIndices: [0, 1], columnIndices: [1, 1] },
];
const many = new Array(5001).fill(0);
const multiples = (cols) => ({
  Encodings: { tuple_id: cols.map((_, i) => [9, 6][i]), x: cols.map(() => 6.5), y: cols.map(() => 25),
    width: cols.map(() => 40), height: cols.map(() => 16), pane_row: cols.map(() => 0), pane_col: cols,
    text_run_offset: cols.map(() => 0), text_run_count: cols.map(() => 1) },
  TextRunTable: { text_run: ['Mesa'], text_run_x: [-20], text_run_y: [4], text_style_id: [0] },
  TextStyleTable: styles(['Tableau Book', 'Tableau Book']),
});
const label = {
  Encodings: { tuple_id: [6], x: [6.5], y: [25], width: [30], height: [12], text_run_offset: [0], text_run_count: [1] },
  TextRunTable: { text_run: ['L'], text_run_x: [0], text_run_y: [-2], text_style_id: [0] },
  TextStyleTable: styles(['Tableau Book', 'Tableau Book']),
};
const scene = (cols, labelled) => ({
  $s: { LabelStore: { PDMarks: labelled ? { 50: label } : {} } },
  $m: { AxisOutput: {}, Viewpoint: extents([50, 50]), PDMarks: { 50: multiples(cols) } },
  $d: { vizData: { paneColumnsData: { vizDataColumns: columns, paneColumnsList: [pane0, pane1] } } },
});
const root = {
  pm: { dataDictionary: { dataSegments: { 0: { dataColumns: [{ dataType: 'cstring', dataValues: ['Mesa', 'Dune', 'Tardy'] }] } } } },
  $q: { $r: { zonesModel: { $a: {
    z_4: {
      $s: { $t: { LabelStore: { PDMarks: { 7002: labels } } } },
      $m: { AxisOutput: {}, Viewpoint: extents([7001, 7002]), PDMarks: { 7001: text, 7002: { Encodings: { tuple_id: [1] } } } },
      $d: { vizData: { paneColumnsData: { vizDataColumns: columns, paneColumnsList: [pane0, pane1] } } },
    },
    z_6: { $x: {} },
    z_7: {
      $s: { LabelStore: { PDMarks: { 1: { Encodings: { tuple_id: many } } } } },
      $m: { AxisOutput: {}, Viewpoint: extents([1, 2]), PDMarks: {} },
    },
    z_8: {
      $s: { LabelStore: { PDMarks: { 9999: labels } } },
      $m: { AxisOutput: {}, Viewpoint: extents([1, 2]), PDMarks: {} },
    },
    z_11: { $x: {} },
    z_12: { $m: { AxisOutput: {}, Viewpoint: extents([1, 2]), PDMarks: {} } },
    z_13: scene([0, 1], true),
    z_14: scene([2]),
  } }, $G: { zonesModel: { $a: {
    z_11: {
      $m: { AxisOutput: {}, Viewpoint: extents([7001, 7002]), PDMarks: { 7001: text } },
      $d: { vizData: { paneColumnsData: { vizDataColumns: columns, paneColumnsList: [pane0, pane1] } } },
    },
    z_12: { $m: { AxisOutput: {}, Viewpoint: extents([1, 2]), PDMarks: {} } },
  } } } } },
};
window.tab = { ApplicationModel: { get_instance: () => root } };
";

#[test]
#[ignore = "needs a browser"]
fn mark_labels_are_read_from_the_scene_placed_and_joined_to_their_values() {
    let view = |inner: &str| {
        format!(
            r#"<div class="tab-tvView" style="position: absolute; left: 20px; top: 10px; width: 260px; height: 100px">{inner}</div>"#
        )
    };
    let scroller = view(
        r#"<div class="tvScrollContainer" style="width: 260px; height: 100px; overflow: auto"><div style="width: 600px; height: 90px"></div></div>"#,
    );
    let tiles = view(
        r#"<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" style="display: block; width: 50px; height: 50px">"#,
    );
    let body = [
        zone(4, "viz", 0, &scroller),
        zone(5, "viz", 130, &view("")),
        zone(6, "viz", 260, &tiles),
        zone(7, "viz", 390, &view("")),
        zone(8, "viz", 520, &view("")),
        zone(9, "viz", 650, &view("")).replace("top: 650px", "top: 650px; display: none"),
        zone(10, "text", 780, "a title"),
        zone(11, "viz", 910, &view("")),
        zone(12, "viz", 1040, &view("")),
        zone(13, "viz", 1170, &view("")),
        zone(14, "viz", 1300, &view("")),
    ]
    .concat();
    let page = format!(
        "<!doctype html><html><head><style>body {{ margin: 0 }} .tab-zone {{ position: absolute; \
         width: 300px; height: 120px }}</style></head><body>{body}</body></html>"
    );
    let read = |setup: &str| {
        evaluate_in(
            page.clone(),
            &[
                EVIDENCE_JS,
                &format!(
                    "{setup}; document.querySelector('.tvScrollContainer').scrollLeft = 10; \
                     window.__rfmEvidence.read().labels"
                ),
            ],
        )
    };
    let mut read_all = read(LABEL_MODEL);
    assert_eq!(read_all["status"], "captured", "{read_all}");
    assert!(read_all["value"]["ms"].is_u64(), "{read_all}");
    read_all["value"]["ms"] = json!(0);
    let style = |family: &str, size: u32, weight: u32, underline: bool, color: &str, alpha: u32| {
        json!({ "fontFamily": family, "fontSizePt": size, "weight": weight, "fontStyle": 0,
                "underline": underline, "strikethrough": false, "color": color, "alpha": alpha,
                "orientation": 1 })
    };
    assert_eq!(
        read_all["value"]["zones"][0],
        json!({
            "zone": 4, "status": "captured",
            "columns": [{ "fn": "[ds].[none:Basin:nk]", "caption": "Basin", "dataType": "cstring" }],
            "styles": [
                style("Tableau Book", 9, 0, false, "#333333", 255),
                style("Tableau Bold", 12, 1, true, "#0000ff", 127),
            ],
            // The view's left edge is at 20 and it scrolls by 10: the panes start at x 10.
            "marks": [
                {
                    "layer": "label", "tuple": 5, "pane": [0, 1],
                    "rect": { "x": 170, "y": 26, "width": 30, "height": 24 },
                    "runs": [
                        { "text": "-38K", "x": 170, "y": 36, "style": 0 },
                        { "text": "QTD", "x": 172, "y": 48, "style": 1 },
                        { "text": "", "x": 200, "y": 36, "style": 0 },
                    ],
                    "cells": [{ "columns": [0], "cells": [["f", "Tardy"]] }],
                },
                {
                    "layer": "text", "tuple": 9, "pane": [0, 0],
                    "rect": { "x": 55, "y": 52, "width": 40, "height": 16 },
                    "runs": [{ "text": "Mesa", "x": 55, "y": 64, "style": 0 }],
                    "cells": [{ "columns": [0], "cells": [["v", "Mesa"]] }],
                },
            ],
        }),
        "{read_all}"
    );
    let statuses: Vec<(i64, &str)> = read_all["value"]["zones"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| (z["zone"].as_i64().unwrap(), z["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        statuses,
        vec![
            (4, "captured"),
            (5, "notFound"),
            (6, "serverRendered"),
            (7, "tooMany"),
            (8, "inconsistent"),
            (11, "captured"),
            (12, "inconsistent"),
            (13, "captured"),
            (14, "inconsistent"),
        ]
    );
    // The second pane starts 130 px to the right of the first.
    let multiples = &read_all["value"]["zones"][7]["marks"];
    assert_eq!(multiples[0]["layer"], "label", "{multiples}");
    assert_eq!(multiples[0]["pane"], json!([0, 1]), "{multiples}");
    assert_eq!(
        multiples[0]["rect"],
        json!({ "x": 215, "y": 1218, "width": 30, "height": 12 }),
        "{multiples}"
    );
    assert_eq!(
        multiples[1]["rect"],
        json!({ "x": 65, "y": 1222, "width": 40, "height": 16 }),
        "{multiples}"
    );
    assert_eq!(multiples[2]["rect"]["x"], 195, "{multiples}");
    assert_eq!(multiples[2]["pane"], json!([0, 1]), "{multiples}");
    let story = &read_all["value"]["zones"][5];
    assert_eq!(story["marks"][0]["runs"][0]["text"], "Mesa", "{story}");
    assert_eq!(story["marks"].as_array().map(Vec::len), Some(1), "{story}");

    // The harness decodes the marks' values and lines from what the page sent.
    let wire: super::labels::WireLabels =
        serde_json::from_value(read_all["value"].clone()).expect("the section's shape");
    let (zones, _) = super::labels::decode(wire);
    let set = zones[0].labels.captured().expect("zone 4");
    assert_eq!(set.marks[0].values[0].shown.as_deref(), Some("Tardy"));
    assert_eq!(
        set.marks[1].values[0].value,
        Some(rfm_ir::oracle::NativeValue::String("Mesa".into()))
    );
    assert_eq!(set.marks[0].lines.len(), 2);
    assert_eq!(
        zones[2].labels.failure().map(|f| f.reason),
        Some(FailureReason::ServerRendered)
    );

    // Without Tableau's model the whole section fails: it never reads as "no labels".
    let none = read("void 0");
    assert_eq!(none["status"], "failed", "{none}");
    assert_eq!(none["value"]["reason"], "noModel", "{none}");
}

/// A stand-in for the header trees of six viz zones' scenes. Zone 4 has two levels of row
/// headers on the left, the second one's first member shortened where it is drawn and its last
/// member blank, and one level of column headers on top that is hidden (its band is 0 px thick,
/// though its level has a style and its members have text), each of its members over an axis's
/// pane (a deeper level without a header). Zone 5 is not in the model, zone 6 has no scene and
/// shows image tiles, zone 7 has more nodes than are read, zone 8's tree skips a level, zone 9's
/// scene has no header tree, and zone 11's only header is hidden and the side has no texts.
const ORDER_MODEL: &str = r"
const margin = {
  XNodes: { Level: Int32Array.of(-1, 0, 1, 0, 1) },
  YNodes: { Level: Int32Array.of(-1, 0, 1, 1, 0, 1) },
  Layout: {
    XElementsLayout: { AlongDirectionPixelOffset: [0, 0, 0, 100, 100], AlongDirectionPixelSize: [200, 100, 100, 100, 100] },
    YElementsLayout: { AlongDirectionPixelOffset: Float64Array.of(0, 0, 0, 20.25, 40, 40), AlongDirectionPixelSize: [60, 40, 20, 20, 20, 20] },
    SceneMarginLayout: {
      FieldName: ['[ds].[none:Category:nk]', '[ds].[none:Sub:nk]', '[ds].[none:Gender:nk]', '[ds].[sum:Sales:qk]'],
      FieldNameText: ['Category', 'Sub', 'Gender', 'Sales'],
      HeaderDepth: [0, 1, 0, 0], ElementType: [2, 2, 2, 0], SceneMarginLocation: [3, 3, 0, 1],
      PixelSize: [80, 80, 0, 0],
    },
  },
  Styles: {
    YFullNodeLabels: ['', 'Technology', 'Phones', 'Copiers', 'Furniture', ''],
    ElidedYNodeLabels: ['', 'Technology', 'Pho…', 'Copiers', 'Furniture', ''],
    XFullNodeLabels: ['', 'F', '', 'M', ''],
    HeaderStyleAndShading: { XPerLevelHeaderStyles: { HeaderDepth: [0] }, YPerLevelHeaderStyles: { HeaderDepth: [0, 1] } },
  },
};
const skipping = {
  YNodes: { Level: [-1, 0, 2] },
  Layout: {
    YElementsLayout: { AlongDirectionPixelOffset: [0, 0, 0], AlongDirectionPixelSize: [20, 20, 20] },
    SceneMarginLayout: { FieldName: ['[ds].[a]'], FieldNameText: ['a'], HeaderDepth: [0], ElementType: [2], SceneMarginLocation: [3] },
  },
  Styles: { YFullNodeLabels: ['', 'x', 'y'] },
};
const hiddenOnly = {
  YNodes: { Level: [-1, 0, 0] },
  Layout: {
    YElementsLayout: { AlongDirectionPixelOffset: [0, 0, 10], AlongDirectionPixelSize: [20, 10, 10] },
    SceneMarginLayout: { FieldName: ['[ds].[d]'], FieldNameText: ['d'], HeaderDepth: [0], ElementType: [2], SceneMarginLocation: [3], PixelSize: [0] },
  },
  Styles: {},
};
const root = { $q: { zonesModel: { $a: {
  z_4: { $m: { AxisOutput: {}, SceneMargin: margin } },
  z_6: { $x: {} },
  z_7: { $m: { AxisOutput: {}, SceneMargin: { YNodes: { Level: new Array(10001).fill(0) }, Layout: {} } } },
  z_8: { $m: { AxisOutput: {}, SceneMargin: skipping } },
  z_9: { $m: { AxisOutput: {} } },
  z_11: { $m: { AxisOutput: {}, SceneMargin: hiddenOnly } },
} } } };
window.tab = { ApplicationModel: { get_instance: () => root } };
";

#[test]
#[ignore = "needs a browser"]
fn header_order_is_read_from_the_scenes_header_tree_in_display_order() {
    let view = |inner: &str| {
        format!(
            r#"<div class="tab-tvView" style="position: absolute; left: 20px; top: 10px; width: 260px; height: 100px">{inner}</div>"#
        )
    };
    let tiles = view(
        r#"<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" style="display: block; width: 50px; height: 50px">"#,
    );
    let body = [
        zone(4, "viz", 0, &view("")),
        zone(5, "viz", 130, &view("")),
        zone(6, "viz", 260, &tiles),
        zone(7, "viz", 390, &view("")),
        zone(8, "viz", 520, &view("")),
        zone(9, "viz", 650, &view("")),
        zone(10, "text", 780, "a title"),
        zone(11, "viz", 910, &view("")),
    ]
    .concat();
    let page = format!(
        "<!doctype html><html><head><style>body {{ margin: 0 }} .tab-zone {{ position: absolute; \
         width: 300px; height: 120px }}</style></head><body>{body}</body></html>"
    );
    let read = |setup: &str| {
        evaluate_in(
            page.clone(),
            &[
                EVIDENCE_JS,
                &format!("{setup}; window.__rfmEvidence.read().order"),
            ],
        )
    };
    let mut read_all = read(ORDER_MODEL);
    assert_eq!(read_all["status"], "captured", "{read_all}");
    assert!(read_all["value"]["ms"].is_u64(), "{read_all}");
    read_all["value"]["ms"] = json!(0);
    let member = |level: u32, parent: Option<u32>, text: Option<&str>, offset: Value, size: u32| json!({ "level": level, "parent": parent, "text": text, "offset": offset, "size": size });
    let mut shortened = member(1, Some(0), Some("Phones"), json!(0), 20);
    shortened["drawn"] = json!("Pho…");
    assert_eq!(
        read_all["value"]["zones"][0],
        json!({
            "zone": 4, "status": "captured",
            "rows": {
                "levels": [
                    { "field": "[ds].[none:Category:nk]", "caption": "Category", "hidden": false, "location": "left" },
                    { "field": "[ds].[none:Sub:nk]", "caption": "Sub", "hidden": false, "location": "left" },
                ],
                "members": [
                    member(0, None, Some("Technology"), json!(0), 40),
                    shortened,
                    member(1, Some(0), Some("Copiers"), json!(20.25), 20),
                    member(0, None, Some("Furniture"), json!(40), 20),
                    member(1, Some(3), Some(""), json!(40), 20),
                ],
                "extent": 60,
            },
            // The hidden level's members are there, with their text; the axis's panes are not.
            "columns": {
                "levels": [{ "field": "[ds].[none:Gender:nk]", "caption": "Gender", "hidden": true, "location": "top" }],
                "members": [member(0, None, Some("F"), json!(0), 100), member(0, None, Some("M"), json!(100), 100)],
                "extent": 200,
            },
        }),
        "{read_all}"
    );
    let statuses: Vec<(i64, &str)> = read_all["value"]["zones"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| (z["zone"].as_i64().unwrap(), z["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        statuses,
        vec![
            (4, "captured"),
            (5, "notFound"),
            (6, "serverRendered"),
            (7, "tooMany"),
            (8, "inconsistent"),
            (9, "notFound"),
            (11, "captured"),
        ]
    );

    // The harness checks the trees and keeps them as Tableau displays them.
    let wire: super::order::WireOrder =
        serde_json::from_value(read_all["value"].clone()).expect("the section's shape");
    let (zones, _) = super::order::decode(wire);
    let order = zones[0].order.captured().expect("zone 4");
    let texts: Vec<_> = order
        .rows
        .members
        .iter()
        .map(|m| m.text.as_deref())
        .collect();
    assert_eq!(
        texts,
        vec![
            Some("Technology"),
            Some("Phones"),
            Some("Copiers"),
            Some("Furniture"),
            Some("")
        ]
    );
    assert!(order.columns.levels[0].hidden);
    let hidden = &read_all["value"]["zones"][6]["rows"];
    assert_eq!(hidden["levels"][0]["hidden"], true, "{hidden}");
    assert_eq!(hidden["members"][1]["text"], Value::Null, "{hidden}");
    assert_eq!(
        zones[2].order.failure().map(|f| f.reason),
        Some(FailureReason::ServerRendered)
    );
    assert_eq!(
        zones[4].order.failure().map(|f| f.reason),
        Some(FailureReason::Inconsistent)
    );

    // Without Tableau's model the whole section fails: it never reads as "no headers".
    let none = read("void 0");
    assert_eq!(none["status"], "failed", "{none}");
    assert_eq!(none["value"]["reason"], "noModel", "{none}");
}
