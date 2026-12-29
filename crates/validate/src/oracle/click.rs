//! Selection steps made by a click on a mark in the page ([`Step::SelectByClick`]).
//!
//! Tableau's selection calls (`selectMarksByValueAsync` and its kin) refuse to select a mark by
//! a null value; a viewer selects it by clicking it. The harness does the same: it finds the
//! marks drawn on the worksheet's canvases (as it does to hover them for tooltips, here one blob
//! per colour), clicks them with DevTools mouse events, which reach Tableau as trusted input,
//! and reads the marks Tableau announces as selected in its `markselectionchanged` event. For a
//! mark named by its values it clicks until the selection is exactly that mark; Tableau's own
//! hit-testing decides what a click selects, so a selection is never assumed from a position.
//!
//! A press on a button that shows or hides a zone ([`Step::PressButton`]) is a click of the same
//! kind: the Embedding API has no call for it.
//!
//! [`Step::SelectByClick`]: rfm_ir::oracle::Step::SelectByClick
//! [`Step::PressButton`]: rfm_ir::oracle::Step::PressButton

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use rfm_ir::oracle::{ClickTarget, Failure, FailureReason, NativeValue, Point, Rect, Size};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::OracleError;
use super::evidence::Frame;
use super::payload::{Outcome, WireLayout};
use super::session::{Session, millis, timeout_ms};

/// How many marks a click step tries at most, largest first.
const CLICK_BUDGET: usize = 40;

/// How long to wait for Tableau to announce a selection after a click.
const CLICK_WAIT: Duration = Duration::from_secs(4);

/// How long an announced selection that holds no mark is read again for a parameter change.
const ACTION_WAIT: Duration = Duration::from_millis(1500);

/// How long the mouse rests on a mark before pressing. Observed on a public map: right after a
/// page-script call to Tableau (`clickArm` reads the parameters), a press 50 ms after the move
/// selected nothing and announced nothing, 6 clicks of 6; resting 300 ms, the same clicks acted
/// as without the call.
const CLICK_DWELL: Duration = Duration::from_millis(300);

/// How often to look for the announcement.
const POLL: Duration = Duration::from_millis(100);

/// How many of the clicked selections a failure message describes.
const HELD_SHOWN: usize = 6;

/// What a press on a button is judged by, read at one moment.
#[derive(Debug)]
struct Seen {
    /// The sheet on screen: another sheet can hold a zone of the same id.
    sheet: String,
    /// What the Embedding API says of the zone; `None` when the sheet has no such zone. Its flag is
    /// reported, never judged by: it can stay as it was when the sheet was opened.
    by_api: Option<bool>,
    /// Whether the page shows the zone.
    on_page: bool,
}

/// Why a click step stopped: a failure of the step, recorded in the capture, or of the harness.
enum Stop {
    Step(Failure),
    Harness(OracleError),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Step(failure)
    }
}

impl From<OracleError> for Stop {
    fn from(error: OracleError) -> Self {
        Self::Harness(error)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Armed {
    since: u64,
    active_sheet: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Announced {
    event: bool,
    active_sheet: String,
    #[serde(default)]
    marks: u64,
    #[serde(default)]
    one_mark: bool,
    #[serde(default)]
    matches: Option<bool>,
    #[serde(default)]
    missing: Vec<String>,
    #[serde(default)]
    held: Vec<String>,
    #[serde(default)]
    parameters_changed: Vec<String>,
    #[serde(default)]
    parameter_matches: bool,
    /// The announced selection's marks, as `table` gives them.
    #[serde(default)]
    tables: Value,
}

impl Announced {
    /// Whether the click acted on the wanted mark: it selected exactly that mark, or a
    /// parameter action of the mark took the selection (no mark held, a parameter changed) and,
    /// for a mark named by its values, set a parameter to one of them.
    fn acted(&self, by_values: bool) -> bool {
        let taken = self.marks == 0 && !self.parameters_changed.is_empty();
        if by_values {
            self.matches == Some(true) || (taken && self.parameter_matches)
        } else {
            self.one_mark || taken
        }
    }
}

/// What a click step did: Tableau's time from the click to its announcement, the marks the
/// announced selection held, and the parameters a parameter action of the mark changed.
pub(super) struct Clicked {
    pub(super) ms: u64,
    pub(super) selected_marks: u64,
    pub(super) parameters_changed: Vec<String>,
    /// The marks of the announced selection, as the page script's `table` gives them.
    pub(super) tables: Value,
}

impl Session<'_> {
    /// Applies a [`ClickTarget`] selection on `worksheet`: what the click that acted on the mark
    /// did, or the step's failure.
    pub(super) fn select_by_click(
        &self,
        worksheet: &str,
        mark: &ClickTarget,
    ) -> Result<Result<Clicked, Failure>, OracleError> {
        match self.click(worksheet, mark) {
            Ok(clicked) => Ok(Ok(clicked)),
            Err(Stop::Step(failure)) => Ok(Err(failure)),
            Err(Stop::Harness(error)) => Err(error),
        }
    }

    fn click(&self, worksheet: &str, mark: &ClickTarget) -> Result<Clicked, Stop> {
        let armed: Armed = self.arm(worksheet)?;
        let mut frame = Frame::attach(&self.tab, self.options.device_scale_factor)?;
        frame.wait_rendered()?;
        let zone = self.click_zone(&frame, worksheet)?;
        let rect = self.zone_rect(&frame, "zoneRect", zone, worksheet)?;
        if fits(frame.offset, rect, self.options.viewport) {
            return self.click_marks(&frame, &armed, worksheet, zone, rect, mark);
        }
        // A zone below or beside the screen is scrolled into view for the clicks, and the page
        // scrolled back afterwards, so that what follows sees the page as it was.
        let scroll = self.evaluate("[scrollX, scrollY]")?;
        let clicked = self
            .zone_rect(&frame, "reveal", zone, worksheet)
            .and_then(|rect| {
                frame.relocate()?;
                frame.wait_rendered()?;
                self.click_marks(&frame, &armed, worksheet, zone, rect, mark)
            });
        let restored = frame
            .call("unreveal", &json!({}), self.options.call_timeout)
            .map_err(Stop::from)
            .and_then(|_| self.evaluate(&format!("scrollTo({}, {})", scroll[0], scroll[1])));
        let clicked = clicked?;
        restored?;
        Ok(clicked)
    }

    /// Presses a button that shows or hides `zone` (`Step::PressButton`): how long the zone took
    /// to be as `shown` says, or the step's failure.
    pub(super) fn press_button(
        &self,
        button: i64,
        zone: i64,
        shown: bool,
    ) -> Result<Result<u64, Failure>, OracleError> {
        match self.press(button, zone, shown) {
            Ok(ms) => Ok(Ok(ms)),
            Err(Stop::Step(failure)) => Ok(Err(failure)),
            Err(Stop::Harness(error)) => Err(error),
        }
    }

    fn press(&self, button: i64, zone: i64, shown: bool) -> Result<u64, Stop> {
        let failed = |message: String| Stop::from(Failure::new(FailureReason::StepFailed, message));
        let frame = Frame::attach(&self.tab, self.options.device_scale_factor)?;
        frame.wait_rendered()?;
        let before = self.seen(&frame, zone)?;
        let held = |seen: &Seen, shown: bool| {
            seen.by_api.is_some() && seen.sheet == before.sheet && seen.on_page == shown
        };
        if !held(&before, !shown) {
            return Err(failed(format!(
                "not pressed: zone {zone} is {before:?}, and `shown` is {shown}"
            )));
        }
        let rect = self
            .page_rect(&frame, button)?
            .filter(|rect| fits(frame.offset, *rect, self.options.viewport))
            .ok_or_else(|| failed(format!("button {button} is not wholly on screen")))?;
        let (x, y) = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        let args = json!({ "x": x, "y": y });
        let top = frame.call("cursorAt", &args, self.options.call_timeout)?;
        if top["zone"] != button {
            return Err(failed(format!(
                "button {button} is covered at its middle by zone {}",
                top["zone"]
            )));
        }
        self.tab.pressed.set(true);
        self.mouse_click(Point {
            x: frame.offset.x + x,
            y: frame.offset.y + y,
        })?;
        let (clicked, limit) = (Instant::now(), self.options.activation_timeout);
        let mut after = self.seen(&frame, zone)?;
        while !held(&after, shown) && clicked.elapsed() < limit {
            std::thread::sleep(POLL);
            after = self.seen(&frame, zone)?;
        }
        let ms = millis(clicked.elapsed());
        self.mouse_away()?;
        frame.wait_rendered()?;
        // Read again at least 300 ms later: a zone shown for an instant is not shown. One that was
        // not as asked when the time ran out has failed, whatever comes later.
        if held(&after, shown) {
            after = self.seen(&frame, zone)?;
        }
        if !held(&after, shown) {
            return Err(failed(format!(
                "{ms} ms after the press, zone {zone} is {after:?}, and `shown` is {shown}"
            )));
        }
        Ok(ms)
    }

    fn seen(&self, frame: &Frame<'_>, zone: i64) -> Result<Seen, Stop> {
        let layout: WireLayout = self.layout()??;
        let sheet = layout
            .sheet
            .ok_or_else(|| Failure::new(FailureReason::SheetNotFound, "no sheet is on screen"))?;
        let objects = sheet.layout().1;
        Ok(Seen {
            by_api: objects.iter().find(|o| o.id == zone).map(|o| o.visible),
            on_page: self.page_rect(frame, zone)?.is_some(),
            sheet: sheet.name,
        })
    }

    /// The zone's rectangle in the view's frame; `None` when the page does not show the zone.
    fn page_rect(&self, frame: &Frame<'_>, zone: i64) -> Result<Option<Rect>, Stop> {
        let args = json!({ "zone": zone });
        let rect = frame.call("zoneRect", &args, self.options.call_timeout)?;
        Ok(decode("zoneRect", rect)?)
    }

    /// Arms a click on `worksheet` (`clickArm`).
    fn arm(&self, worksheet: &str) -> Result<Armed, Stop> {
        let args = json!({
            "worksheet": worksheet,
            "timeoutMs": timeout_ms(self.options.call_timeout),
        });
        self.page("clickArm", args)
    }

    /// The zone's rectangle from `function` (`zoneRect`, or `reveal`, which scrolls it into
    /// view first).
    fn zone_rect(
        &self,
        frame: &Frame<'_>,
        function: &str,
        zone: i64,
        worksheet: &str,
    ) -> Result<Rect, Stop> {
        let rect: Option<Rect> = decode(
            function,
            frame.call(
                function,
                &json!({ "zone": zone }),
                self.options.call_timeout,
            )?,
        )?;
        Ok(rect.ok_or_else(|| {
            Failure::new(
                FailureReason::StepFailed,
                format!("the zone of `{worksheet}` is not on screen"),
            )
        })?)
    }

    /// Clicks marks of the zone until Tableau announces the wanted selection.
    fn click_marks(
        &self,
        frame: &Frame<'_>,
        armed: &Armed,
        worksheet: &str,
        zone: i64,
        rect: Rect,
        mark: &ClickTarget,
    ) -> Result<Clicked, Stop> {
        let timeout = self.options.call_timeout;
        let (points, values) = match mark {
            ClickTarget::Point(point) => {
                let at = point_in_zone(rect, *point).ok_or_else(|| {
                    Failure::new(
                        FailureReason::InvalidResult,
                        format!(
                            "the point ({}, {}) is outside the zone of `{worksheet}` ({} x {})",
                            point.x, point.y, rect.width, rect.height
                        ),
                    )
                })?;
                (vec![at], None)
            }
            ClickTarget::Values(values) => {
                let args = json!({
                    "zone": zone, "budget": CLICK_BUDGET, "split": true, "interior": true,
                });
                let points: Vec<Point> =
                    decode("markPoints", frame.call("markPoints", &args, timeout)?)?;
                (points, Some(values))
            }
        };
        let (targets, off_screen) = on_page(frame.offset, &points, self.options.viewport);
        if targets.is_empty() {
            return Err(Failure::new(
                FailureReason::NoMatch,
                format!(
                    "no mark of `{worksheet}` to click: {} drawn, {off_screen} off screen",
                    points.len()
                ),
            )
            .into());
        }
        let mut announced = 0;
        let mut held = BTreeSet::new();
        for at in &targets {
            let since = self.arm(worksheet)?;
            self.mouse_click(*at)?;
            let clicked = Instant::now();
            let Some(selection) = self.announcement(worksheet, since.since, values)? else {
                continue;
            };
            let ms = millis(clicked.elapsed());
            announced += 1;
            if selection.active_sheet != armed.active_sheet {
                return Err(Failure::new(
                    FailureReason::StepFailed,
                    format!(
                        "the click on `{worksheet}` made `{}` the active sheet (an action of the mark)",
                        selection.active_sheet
                    ),
                )
                .into());
            }
            if !selection.missing.is_empty() {
                return Err(Failure::new(
                    FailureReason::NoMatch,
                    format!(
                        "the marks of `{worksheet}` carry no field {}",
                        selection.missing.join(", ")
                    ),
                )
                .into());
            }
            if selection.acted(values.is_some()) {
                self.mouse_away()?;
                frame.wait_rendered()?;
                return Ok(Clicked {
                    ms,
                    selected_marks: selection.marks,
                    parameters_changed: selection.parameters_changed,
                    tables: selection.tables,
                });
            }
            // A parameter action of another mark changed the view: it is set back before the
            // next click, which would otherwise meet a different view.
            self.progress(&format!(
                "    click at ({:.0}, {:.0}): {} marks{}{}",
                at.x,
                at.y,
                selection.marks,
                if selection.held.is_empty() {
                    String::new()
                } else {
                    format!(" holding {}", selection.held.join("; "))
                },
                if selection.parameters_changed.is_empty() {
                    String::new()
                } else {
                    format!(", changed {}", selection.parameters_changed.join(", "))
                },
            ));
            if !selection.parameters_changed.is_empty() {
                let _: Value = self.page(
                    "clickRestore",
                    json!({ "timeoutMs": timeout_ms(self.options.call_timeout) }),
                )?;
                frame.wait_rendered()?;
            }
            if values.is_none() {
                return Err(Failure::new(
                    FailureReason::NoMatch,
                    format!(
                        "the click selected {} marks of `{worksheet}`, not one",
                        selection.marks
                    ),
                )
                .into());
            }
            held.extend(selection.held);
        }
        self.mouse_away()?;
        let wanted = values.map_or_else(String::new, describe);
        Err(Failure::new(
            FailureReason::NoMatch,
            format!(
                "none of the {} marks clicked on `{worksheet}` selected {wanted} ({announced} \
                 selections announced{}; {off_screen} marks off screen; at most {CLICK_BUDGET} \
                 are tried)",
                targets.len(),
                selected_instead(&held),
            ),
        )
        .into())
    }

    /// The zone of the worksheet on the active sheet: the dashboard object showing it, or for a
    /// worksheet shown alone its one viz zone.
    fn click_zone(&self, frame: &Frame<'_>, worksheet: &str) -> Result<i64, Stop> {
        let layout: WireLayout = self.layout()??;
        let sheet = layout
            .sheet
            .ok_or_else(|| Failure::new(FailureReason::SheetNotFound, "no sheet is on screen"))?;
        if let Some(object) = sheet
            .layout()
            .1
            .iter()
            .find(|object| object.worksheet.as_deref() == Some(worksheet))
        {
            return Ok(object.id);
        }
        if sheet.sheet_type == "worksheet" && sheet.name == worksheet {
            let zones: Vec<i64> = decode(
                "vizZones",
                frame.call("vizZones", &json!({}), self.options.call_timeout)?,
            )?;
            if let [zone] = zones[..] {
                return Ok(zone);
            }
            return Err(Failure::new(
                FailureReason::InvalidResult,
                format!(
                    "the worksheet `{worksheet}` renders {} viz zones, not one",
                    zones.len()
                ),
            )
            .into());
        }
        Err(Failure::new(
            FailureReason::SheetNotFound,
            format!("no zone of `{}` shows `{worksheet}`", sheet.name),
        )
        .into())
    }

    /// Waits for Tableau to announce a selection on `worksheet` after `since`.
    fn announcement(
        &self,
        worksheet: &str,
        since: u64,
        values: Option<&BTreeMap<String, NativeValue>>,
    ) -> Result<Option<Announced>, Stop> {
        let args = json!({
            "worksheet": worksheet,
            "since": since,
            "values": values,
            "timeoutMs": timeout_ms(self.options.call_timeout),
        });
        let deadline = Instant::now() + CLICK_WAIT;
        let mut taken_by = None;
        loop {
            std::thread::sleep(POLL);
            let announced: Announced = self.page("clickSelection", args.clone())?;
            // A selection a parameter action takes is announced before the parameter changes:
            // an empty one is read again for a while for the change.
            if announced.event
                && announced.marks == 0
                && announced.parameters_changed.is_empty()
                && taken_by.is_none()
            {
                taken_by = Some(Instant::now() + ACTION_WAIT);
            }
            let waited = taken_by.is_some_and(|until| Instant::now() < until);
            if announced.event && !(waited && announced.parameters_changed.is_empty()) {
                return Ok(Some(announced));
            }
            if Instant::now() >= deadline && !waited {
                return Ok(announced.event.then_some(announced));
            }
        }
    }

    /// Runs a page script function and decodes its value.
    fn page<T: DeserializeOwned>(&self, function: &str, args: Value) -> Result<T, Stop> {
        match self
            .tab
            .run(function, args, self.options.call_timeout * 2)?
        {
            Outcome::Ok { value, .. } => Ok(decode(function, value)?),
            Outcome::Failed(failure) => Err(failure.into()),
        }
    }

    fn mouse_click(&self, at: Point) -> Result<(), Stop> {
        self.mouse(json!({ "type": "mouseMoved", "x": at.x, "y": at.y }))?;
        std::thread::sleep(CLICK_DWELL);
        for (kind, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
            self.mouse(json!({
                "type": kind, "x": at.x, "y": at.y,
                "button": "left", "buttons": buttons, "clickCount": 1,
            }))?;
        }
        Ok(())
    }

    /// Moves the mouse where it hovers nothing, so no hover highlight stays.
    fn mouse_away(&self) -> Result<(), Stop> {
        self.mouse(json!({ "type": "mouseMoved", "x": 0, "y": 0 }))
    }

    /// Evaluates an expression in the host page.
    fn evaluate(&self, expression: &str) -> Result<Value, Stop> {
        let params = json!({ "expression": expression, "returnByValue": true });
        let result = self
            .tab
            .call("Runtime.evaluate", params, self.options.call_timeout)
            .map_err(|error| Failure::new(FailureReason::ApiError, error.to_string()))?;
        Ok(result["result"]["value"].clone())
    }

    fn mouse(&self, params: Value) -> Result<(), Stop> {
        self.tab
            .call(
                "Input.dispatchMouseEvent",
                params,
                self.options.call_timeout,
            )
            .map(|_| ())
            .map_err(|error| Failure::new(FailureReason::ApiError, error.to_string()).into())
    }
}

fn decode<T: DeserializeOwned>(function: &str, value: Value) -> Result<T, Failure> {
    serde_json::from_value(value).map_err(|error| {
        Failure::new(
            FailureReason::InvalidResult,
            format!("unexpected result from `{function}`: {error}"),
        )
    })
}

/// A point given relative to a zone, in frame coordinates; `None` when it is outside the zone.
fn point_in_zone(zone: Rect, point: Point) -> Option<Point> {
    let inside = point.x.is_finite()
        && point.y.is_finite()
        && (0.0..zone.width).contains(&point.x)
        && (0.0..zone.height).contains(&point.y);
    inside.then_some(Point {
        x: zone.x + point.x,
        y: zone.y + point.y,
    })
}

/// Whether a zone (in frame coordinates) lies wholly inside the page's viewport.
fn fits(offset: Point, zone: Rect, viewport: Size) -> bool {
    #[allow(
        clippy::cast_precision_loss,
        reason = "viewport sizes are small integers"
    )]
    let (width, height) = (viewport.width as f64, viewport.height as f64);
    let (x, y) = (offset.x + zone.x, offset.y + zone.y);
    x >= 0.0 && y >= 0.0 && x + zone.width <= width && y + zone.height <= height
}

/// Frame points in page coordinates, keeping those inside the page's viewport, and how many
/// were outside it (a mark scrolled out of the view cannot be clicked).
fn on_page(offset: Point, points: &[Point], viewport: Size) -> (Vec<Point>, usize) {
    #[allow(
        clippy::cast_precision_loss,
        reason = "viewport sizes are small integers"
    )]
    let (width, height) = (viewport.width as f64, viewport.height as f64);
    let page: Vec<Point> = points
        .iter()
        .map(|point| Point {
            x: offset.x + point.x,
            y: offset.y + point.y,
        })
        .collect();
    let total = page.len();
    let inside: Vec<Point> = page
        .into_iter()
        .filter(|point| (0.0..width).contains(&point.x) && (0.0..height).contains(&point.y))
        .collect();
    let outside = total - inside.len();
    (inside, outside)
}

fn describe(values: &BTreeMap<String, NativeValue>) -> String {
    let pairs: Vec<String> = values
        .iter()
        .map(|(field, value)| {
            let value = serde_json::to_string(value).unwrap_or_default();
            format!("{field} = {value}")
        })
        .collect();
    format!("the mark {}", pairs.join(", "))
}

/// What the clicks selected instead of the wanted mark, for the failure message: at most
/// [`HELD_SHOWN`] of the distinct value sets, in order.
fn selected_instead(held: &BTreeSet<String>) -> String {
    if held.is_empty() {
        return String::new();
    }
    let shown: Vec<&str> = held.iter().take(HELD_SHOWN).map(String::as_str).collect();
    let more = held.len().saturating_sub(HELD_SHOWN);
    let more = if more > 0 {
        format!("; and {more} more")
    } else {
        String::new()
    };
    format!(", holding {{{}}}{more}", shown.join("}, {"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZONE: Rect = Rect {
        x: 100.0,
        y: 50.0,
        width: 200.0,
        height: 80.0,
    };

    #[test]
    fn a_point_is_taken_from_the_zone_corner_and_must_fall_inside_it() {
        assert_eq!(
            point_in_zone(ZONE, Point { x: 10.0, y: 5.0 }),
            Some(Point { x: 110.0, y: 55.0 })
        );
        for outside in [
            Point { x: -1.0, y: 5.0 },
            Point { x: 200.0, y: 5.0 },
            Point { x: 10.0, y: 80.0 },
            Point {
                x: f64::NAN,
                y: 5.0,
            },
        ] {
            assert_eq!(point_in_zone(ZONE, outside), None, "{outside:?}");
        }
    }

    #[test]
    fn a_zone_fits_when_it_lies_wholly_on_the_page() {
        let viewport = Size {
            width: 400,
            height: 300,
        };
        let origin = Point { x: 0.0, y: 0.0 };
        assert!(fits(origin, ZONE, viewport));
        assert!(!fits(Point { x: 0.0, y: 200.0 }, ZONE, viewport));
        assert!(!fits(Point { x: -101.0, y: 0.0 }, ZONE, viewport));
    }

    #[test]
    fn marks_outside_the_viewport_are_counted_not_clicked() {
        let viewport = Size {
            width: 400,
            height: 300,
        };
        let points = [
            Point { x: 10.0, y: 10.0 },
            Point { x: 395.0, y: 10.0 },
            Point { x: 10.0, y: 296.0 },
        ];
        let (inside, outside) = on_page(Point { x: 0.0, y: 5.0 }, &points, viewport);
        assert_eq!(
            inside,
            [Point { x: 10.0, y: 15.0 }, Point { x: 395.0, y: 15.0 }]
        );
        assert_eq!(outside, 1);
    }

    #[test]
    fn a_wanted_mark_names_null_as_null() {
        let values = BTreeMap::from([
            ("Region".to_owned(), NativeValue::Null),
            ("Year".to_owned(), NativeValue::Number(2024.into())),
        ]);
        assert_eq!(describe(&values), "the mark Region = null, Year = 2024");
    }

    #[test]
    fn a_failed_click_step_says_what_the_clicks_selected() {
        assert_eq!(selected_instead(&BTreeSet::new()), "");
        let held: BTreeSet<String> = (0..8).map(|i| format!("Region = \"R{i}\"")).collect();
        assert_eq!(
            selected_instead(&held),
            ", holding {Region = \"R0\"}, {Region = \"R1\"}, {Region = \"R2\"}, \
             {Region = \"R3\"}, {Region = \"R4\"}, {Region = \"R5\"}; and 2 more"
        );
    }

    fn announced(value: Value) -> Announced {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_click_whose_parameter_action_takes_the_selection_acted_when_it_set_a_wanted_value() {
        let taken = |matches: bool| {
            announced(json!({
                "event": true, "activeSheet": "S", "marks": 0, "matches": false,
                "parametersChanged": ["Picked", "Shown"],
                "parameterMatches": matches,
            }))
        };
        assert!(taken(true).acted(true));
        assert!(!taken(false).acted(true), "another mark's action");
        assert!(taken(false).acted(false), "a click at a point");
        let nothing = announced(json!({ "event": true, "activeSheet": "S", "marks": 0 }));
        assert!(!nothing.acted(true) && !nothing.acted(false));
        let selected = announced(json!({
            "event": true, "activeSheet": "S", "marks": 1, "oneMark": true, "matches": true,
        }));
        assert!(selected.acted(true) && selected.acted(false));
    }
}
