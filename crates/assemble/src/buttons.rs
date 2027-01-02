//! Dashboard buttons: navigation between dashboards, and show/hide buttons over floating zones.
//!
//! A navigation button becomes a link to its dashboard. A show/hide button becomes a state of the
//! dashboard ([`ToggleState`]) and a button that switches it; the zones it toggles are drawn only
//! while the state is on. Tableau draws a button with the visual state its
//! `active-visual-state-index` names (the first when absent) and switches to the other state on
//! a click, so the face the dashboard opens with is that state and the face after a click the
//! other one; nothing is assumed about what each index means.
//!
//! What the app cannot do the same way stays a placeholder with the reason: a target that is not
//! a dashboard of the app, an image that is not packaged, and a show/hide button over a tiled zone
//! (hiding a tiled zone lays the dashboard out again, which the layout plan does not give), over
//! zones that open in different states or over a zone that another button toggles too. A button
//! that is itself hidden when the dashboard opens is left out (`ASM0003`), or stands as a
//! placeholder in a panel that a parameter's value opens.

use std::collections::BTreeMap;

use rfm_ir::app::{ButtonFace, Construct, Run, ToggleState, ZoneModule, ZoneRender};
use rfm_ir::layout::{ButtonStatePlan, DashboardPlan, Rect, ZoneContent, ZoneKind, ZonePlan};
use rfm_ir::workbook::dashboard::Zone;
use rfm_ir::{Diagnostic, NodeId, SupportLevel};

use crate::names::{camel, pascal};
use crate::zone_visibility::path;
use crate::{Builder, codes, object_label, zone_label};

/// The caption font attributes a face carries.
const FONT_ATTRIBUTES: &[&str] = &[
    "bold",
    "fontcolor",
    "fontname",
    "fontsize",
    "italic",
    "underline",
];

/// The show/hide states of one dashboard.
#[derive(Default)]
pub(crate) struct Toggles {
    /// The buttons the app draws, by the button's zone.
    drawn: BTreeMap<NodeId, Toggle>,
    /// The buttons drawn as placeholders, with the reason.
    refused: BTreeMap<NodeId, String>,
    /// The states that follow a parameter, by the zone it drives.
    pub(crate) followed: BTreeMap<NodeId, ToggleState>,
    /// The box the app draws each of those zones in.
    pub(crate) boxes: BTreeMap<NodeId, Rect>,
}

struct Toggle {
    state: ToggleState,
    when_shown: ButtonFace,
    when_hidden: ButtonFace,
}

impl Toggles {
    /// The states of the drawn buttons, and those that follow a parameter and show a zone of
    /// `drawn`, in drawing order of the buttons and the driven zones.
    pub(crate) fn states(&self, plan: &DashboardPlan, drawn: &[ZoneModule]) -> Vec<ToggleState> {
        let mut zones: Vec<&ZonePlan> = plan.zones.iter().collect();
        zones.sort_by_key(|z| z.z);
        let used = |s: &&ToggleState| drawn.iter().any(|z| z.shown_by.as_ref() == Some(&s.name));
        zones
            .iter()
            .flat_map(|z| {
                let button = self.drawn.get(&z.id).map(|t| &t.state);
                button
                    .into_iter()
                    .chain(self.followed.get(&z.id).filter(used))
            })
            .cloned()
            .collect()
    }

    /// The state that shows `zone`, when a drawn show/hide button toggles it and nothing else
    /// hides it. Tableau marks every zone under a hidden target as hidden too, so a zone that
    /// hides itself is accounted for when the button toggles it and its state opens hidden;
    /// one outside the button's zones, or hidden under a state that opens shown, hides for
    /// another reason.
    pub(crate) fn shown_by(&self, plan: &DashboardPlan, zone: &ZonePlan) -> Option<String> {
        let zones: Vec<&ZonePlan> = path(plan, zone).collect();
        let followed = |(at, z): (usize, &&ZonePlan)| Some((at, self.followed.get(&z.id)?));
        if let Some((at, state)) = zones.iter().enumerate().find_map(followed) {
            // A closed zone is marked as hidden with all that is in it. What is around it is open:
            // the zone it takes turns with stands open there, or it floats outside every container.
            let around = if state.initially_shown { 0 } else { at + 1 };
            let hidden = zones[around..].iter().any(|z| z.visibility.hidden);
            return (!hidden).then(|| state.name.clone());
        }
        let [button] = zone.visibility.toggled_by.as_slice() else {
            return None;
        };
        let toggle = self.drawn.get(button)?;
        let mut current = Some(zone);
        while let Some(z) = current {
            if z.visibility.hidden
                && (toggle.state.initially_shown || !z.visibility.toggled_by.contains(button))
            {
                return None;
            }
            current = z
                .parent
                .as_ref()
                .and_then(|p| plan.zones.iter().find(|other| &other.id == p));
        }
        Some(toggle.state.name.clone())
    }
}

impl Builder<'_> {
    /// Decides, per show/hide button of the dashboard, whether the app draws it.
    pub(crate) fn toggles(&mut self, plan: &DashboardPlan) -> Toggles {
        let mut out = Toggles::default();
        let mut buttons: Vec<&ZonePlan> = plan
            .zones
            .iter()
            .filter(|z| z.kind == ZoneKind::ShowHideButton)
            .collect();
        buttons.sort_by_key(|z| z.z);
        for button in buttons {
            match self.toggle(plan, button) {
                Ok(toggle) => {
                    out.drawn.insert(button.id.clone(), toggle);
                }
                Err(reason) => {
                    out.refused.insert(button.id.clone(), reason);
                }
            }
        }
        out
    }

    fn toggle(&mut self, plan: &DashboardPlan, button: &ZonePlan) -> Result<Toggle, String> {
        let Some(ZoneContent::Button {
            toggles,
            states,
            active_state,
            ..
        }) = &button.content
        else {
            return Err("the workbook gives no button for it".to_owned());
        };
        if toggles.is_empty() {
            return Err("it toggles no zone".to_owned());
        }
        if !button.visibility.initially_visible || !button.visibility.toggled_by.is_empty() {
            return Err("the button is itself hidden or toggled".to_owned());
        }
        let targets: Vec<&ZonePlan> = plan
            .zones
            .iter()
            .filter(|z| toggles.contains(&z.id))
            .collect();
        if targets.iter().any(|z| !z.floating) {
            return Err(
                "it shows and hides a tiled zone, and the layout plan gives the dashboard's tiled \
                 layout for one state only"
                    .to_owned(),
            );
        }
        let initially_shown = !targets.first().is_some_and(|z| z.visibility.hidden);
        if targets
            .iter()
            .any(|z| z.visibility.hidden == initially_shown)
        {
            return Err("the zones it toggles do not open in the same state".to_owned());
        }
        for zone in plan
            .zones
            .iter()
            .filter(|z| z.visibility.toggled_by.contains(&button.id))
        {
            if zone.visibility.toggled_by.len() > 1 {
                return Err(format!(
                    "zone {} is toggled by another button as well",
                    zone_label(zone)
                ));
            }
        }
        let active = active_state.unwrap_or(0);
        if states.len() != 2 || active > 1 {
            return Err(format!(
                "it has {} visual states and opens with state {active}; a show/hide button has two",
                states.len()
            ));
        }
        self.packaged(states)?;
        let (opening, other) = (&states[active], &states[1 - active]);
        let (shown, hidden) = if initially_shown {
            (opening, other)
        } else {
            (other, opening)
        };
        let mut deviations = Vec::new();
        let when_shown = self.face(button, shown, "×", &mut deviations);
        let when_hidden = self.face(button, hidden, "☰", &mut deviations);
        self.deviations(button, &deviations);
        let name = self.toggle_name(plan, &targets);
        Ok(Toggle {
            state: ToggleState {
                name,
                button: Some(button.id.clone()),
                follows: None,
                initially_shown,
            },

            when_shown,
            when_hidden,
        })
    }

    /// A readable state name: the toggled zone's name in the workbook, else `panel<zone id>`,
    /// then `Shown`. The setter's name (`set…`) is reserved with it.
    pub(crate) fn toggle_name(&mut self, plan: &DashboardPlan, targets: &[&ZonePlan]) -> String {
        let named = match targets {
            [only] => self
                .workbook_zone(plan, &only.id)
                .and_then(|z| z.name.clone()),
            _ => None,
        };
        let base = named.unwrap_or_else(|| {
            targets
                .first()
                .and_then(|z| z.zone_id)
                .map_or_else(|| "panel".to_owned(), |id| format!("panel {id}"))
        });
        let name = self
            .values
            .claim(&camel(&format!("{base} shown"), "panel shown"), "", "");
        self.values
            .reserve(&format!("set{}", pascal(&name, "panel")));
        name
    }

    /// A zone of the plan's dashboard as the workbook declares it.
    pub(crate) fn workbook_zone(&self, plan: &DashboardPlan, id: &NodeId) -> Option<&Zone> {
        fn find<'z>(zones: &'z [Zone], id: &NodeId) -> Option<&'z Zone> {
            zones
                .iter()
                .find_map(|z| (&z.id == id).then_some(z).or_else(|| find(&z.children, id)))
        }
        let dashboard = self
            .inputs
            .workbook
            .dashboards
            .iter()
            .find(|d| d.id == plan.id)?;
        find(&dashboard.zones, id)
    }

    /// What a show/hide button zone draws: the button, or a placeholder with the reason.
    pub(crate) fn show_hide_button(&mut self, zone: &ZonePlan, toggles: &Toggles) -> ZoneRender {
        if let Some(toggle) = toggles.drawn.get(&zone.id) {
            return ZoneRender::ShowHideButton {
                toggle: toggle.state.name.clone(),
                when_shown: Box::new(toggle.when_shown.clone()),
                when_hidden: Box::new(toggle.when_hidden.clone()),
            };
        }
        let reason = toggles
            .refused
            .get(&zone.id)
            .cloned()
            .unwrap_or_else(|| "the workbook gives no button for it".to_owned());
        self.placeholder(
            zone,
            Construct::DashboardObject,
            object_label(&zone.kind),
            &reason,
        )
    }

    /// What a navigation button zone draws: a link to its dashboard, or a placeholder with the
    /// reason.
    pub(crate) fn navigation_button(&mut self, zone: &ZonePlan) -> ZoneRender {
        let refuse = |this: &mut Self, reason: &str| {
            this.placeholder(
                zone,
                Construct::DashboardObject,
                object_label(&zone.kind),
                reason,
            )
        };
        let Some(ZoneContent::Button {
            target,
            states,
            active_state,
            ..
        }) = &zone.content
        else {
            return refuse(self, "the workbook gives no button for it");
        };
        let Some(target) = target else {
            return refuse(self, "its target does not resolve");
        };
        if !self
            .inputs
            .layout
            .dashboards
            .iter()
            .any(|d| &d.id == target)
        {
            return refuse(
                self,
                "it goes to a worksheet or story, which the app does not show on its own",
            );
        }
        let active = active_state.unwrap_or(0);
        let state = states.get(active).cloned().unwrap_or_default();
        if states.len() > 1 {
            self.warn(
                Diagnostic::warning(
                    codes::ZONE_SETTING,
                    format!(
                        "zone {} is drawn with its state {active} only: a navigation button has \
                         one state, this one has {}",
                        zone_label(zone),
                        states.len()
                    ),
                )
                .with_support(SupportLevel::Approximate)
                .with_node(zone.id.clone()),
            );
        }
        if let Err(reason) = self.packaged(std::slice::from_ref(&state)) {
            return refuse(self, &reason);
        }
        let mut deviations = Vec::new();
        let face = self.face(zone, &state, "→", &mut deviations);
        self.deviations(zone, &deviations);
        ZoneRender::NavigationButton {
            dashboard: target.clone(),
            face,
        }
    }

    /// Every image the states show is packaged and readable.
    fn packaged(&self, states: &[ButtonStatePlan]) -> Result<(), String> {
        for state in states {
            if let Some(path) = &state.image
                && !state
                    .asset
                    .as_ref()
                    .is_some_and(|a| self.inputs.assets.contains_key(a))
            {
                let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
                return Err(format!(
                    "its image {file} is not packaged with the workbook, or could not be read"
                ));
            }
        }
        Ok(())
    }

    /// A face, from a visual state; what the library draws in its own style is added to
    /// `deviations`.
    fn face(
        &mut self,
        zone: &ZonePlan,
        state: &ButtonStatePlan,
        glyph: &str,
        deviations: &mut Vec<String>,
    ) -> ButtonFace {
        let image = state.asset.as_deref().and_then(|a| self.asset(a));
        let caption = state
            .caption
            .as_ref()
            .filter(|c| !c.is_empty())
            .map(|text| self.caption(zone, text, &state.font, deviations));
        if image.is_some() {
            deviations.push("its image is scaled to fit the button and centred".to_owned());
        } else if caption.is_none() {
            deviations.push(format!(
                "a face with neither caption nor image shows the library's glyph '{glyph}', not \
                 Tableau's built-in icon"
            ));
        }
        ButtonFace {
            caption,
            image,
            tooltip: state.tooltip.clone().filter(|t| !t.is_empty()),
        }
    }

    fn caption(
        &mut self,
        zone: &ZonePlan,
        text: &str,
        font: &BTreeMap<String, String>,
        deviations: &mut Vec<String>,
    ) -> Run {
        let flag = |name: &str| font.get(name).is_some_and(|v| v == "true");
        let font_size = font.get("fontsize").and_then(|s| s.parse::<f64>().ok());
        if font_size.is_none() {
            deviations.push("its caption is in the library's font size (10 pt)".to_owned());
        }
        if !font.contains_key("fontcolor") {
            deviations.push("its caption is in the library's text color (#333333)".to_owned());
        }
        deviations.push("its caption is centred".to_owned());
        for (name, value) in font {
            if !FONT_ATTRIBUTES.contains(&name.as_str()) {
                self.zone_setting(
                    zone,
                    &format!("the caption font attribute `{name}={value}`"),
                );
            }
        }
        Run {
            text: text.to_owned(),
            bold: flag("bold"),
            italic: flag("italic"),
            underline: flag("underline"),
            font_family: font.get("fontname").cloned(),
            font_size,
            color: font.get("fontcolor").map(|c| c.to_ascii_lowercase()),
            ..Run::default()
        }
    }

    fn deviations(&mut self, zone: &ZonePlan, deviations: &[String]) {
        let mut deviations = deviations.to_vec();
        deviations.sort();
        deviations.dedup();
        if deviations.is_empty() {
            return;
        }
        self.warn(
            Diagnostic::info(
                codes::BUTTON_FACE,
                format!(
                    "button zone {} is drawn in the library's style where Tableau uses its own: {}",
                    zone_label(zone),
                    deviations.join("; ")
                ),
            )
            .with_support(SupportLevel::Approximate)
            .with_node(zone.id.clone()),
        );
    }
}
