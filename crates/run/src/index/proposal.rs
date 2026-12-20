//! A promotion proposal (architecture section 11): what a person reads before deciding that a
//! cluster becomes a shared component. It holds the cluster and its instances, what every
//! instance shares and what varies (the variation is the component's props), a name, and the
//! generated code of two instances as the fleet holds them today, side by side. The decision
//! itself stays `fleet decide`'s; a proposal decides nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use rfm_ir::catalog::{Decision, PatternDecision, PatternKind};
use serde::{Deserialize, Serialize};

use super::{Cluster, Instance, PatternIndex, backlog, decisions, refresh};
use crate::{Error, util};

/// Version of the proposal's format.
pub const PROPOSAL_VERSION: u32 = 1;

/// Where proposals are written in a fleet by default.
pub const PROPOSALS_DIR: &str = "patterns/proposals";

/// One instance of the cluster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    /// The app's slug.
    pub app: String,
    /// The worksheet, calculation or object.
    pub item: String,
    /// Its structural text, for a worksheet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structural: Option<String>,
    /// The composite that draws it today, when one does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
}

/// A prop of the proposed component: one structural feature that differs between instances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prop {
    /// The prop's name.
    pub name: String,
    /// The feature it carries (`L0.labelText`).
    pub feature: String,
    /// The values the instances have, with their counts (`-`: the instance has no such feature).
    pub values: BTreeMap<String, usize>,
    /// Some instance does without it.
    pub optional: bool,
}

/// The generated code of one instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Example {
    /// The app's slug.
    pub app: String,
    /// The worksheet.
    pub item: String,
    /// The module's path in the fleet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The library layer that draws it (`composite`, `grammar`, `placeholder`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    /// The module's source, as the fleet's working tree holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Why there is no code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing: Option<String>,
}

/// A promotion proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    /// The format's version, [`PROPOSAL_VERSION`].
    pub version: u32,
    /// The kind of fingerprint.
    pub kind: PatternKind,
    /// The fingerprint.
    pub fingerprint: String,
    /// Its canonical text.
    pub text: String,
    /// The proposed component's name.
    pub name: String,
    /// Instances.
    pub instances: usize,
    /// Distinct apps.
    pub apps: usize,
    /// The backlog's score.
    pub score: usize,
    /// The instances.
    pub members: Vec<Member>,
    /// What every instance shares.
    pub constant: BTreeMap<String, String>,
    /// What varies: the component's props.
    pub props: Vec<Prop>,
    /// The decision already recorded on the cluster, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<PatternDecision>,
    /// Two instances' generated code, from two apps when the cluster spans two.
    pub examples: Vec<Example>,
}

/// The name of a prop for a structural feature: the marks card's index dropped for the first
/// card, shelves and reference lines spelled out.
#[must_use]
pub fn prop_name(feature: &str) -> String {
    let (layer, rest) = match feature.split_once('.') {
        Some((layer, rest)) if layer.starts_with('L') => (layer.get(1..), rest),
        _ => (None, feature),
    };
    let base = match rest {
        "cols" => "columns",
        "refs" => "references",
        other => other,
    };
    match layer {
        None | Some("0") => base.to_owned(),
        Some(n) => {
            let mut chars = base.chars();
            let capital: String = chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default();
            format!("layer{n}{capital}")
        }
    }
}

/// Builds the proposal for one cluster of a fleet's index.
///
/// # Errors
///
/// When the catalog or the decisions cannot be read, or the fingerprint is not a cluster of two
/// or more instances.
pub fn propose(
    fleet: &Path,
    cache: Option<&Path>,
    kind: PatternKind,
    fingerprint: &str,
    name: Option<&str>,
) -> Result<Proposal, Error> {
    let refreshed = refresh(fleet, cache)?;
    let decisions = decisions(fleet)?;
    let backlog = backlog(&refreshed.index, &decisions);
    let cluster = backlog
        .candidates
        .iter()
        .chain(backlog.decided.iter().map(|d| &d.cluster))
        .find(|c| c.kind == kind && c.fingerprint == fingerprint)
        .ok_or_else(|| {
            Error::Usage(format!(
                "{} {fingerprint} is not a cluster of the index of {}",
                kind.as_str(),
                fleet.display()
            ))
        })?;
    let decision = decisions.get(&(kind, fingerprint.to_owned())).cloned();
    Ok(of(fleet, &refreshed.index, cluster, decision, name))
}

fn of(
    fleet: &Path,
    index: &PatternIndex,
    cluster: &Cluster,
    decision: Option<PatternDecision>,
    name: Option<&str>,
) -> Proposal {
    let worksheet = matches!(cluster.kind, PatternKind::Coarse | PatternKind::Structural);
    let structural: BTreeMap<(&str, &str), &str> = index
        .patterns
        .get(&PatternKind::Structural)
        .into_iter()
        .flatten()
        .flat_map(|(_, p)| {
            p.instances
                .iter()
                .map(move |i| ((i.app.as_str(), i.item.as_str()), p.text.as_str()))
        })
        .collect();
    let members: Vec<Member> = cluster
        .members
        .iter()
        .map(|i| Member {
            app: i.app.clone(),
            item: i.item.clone(),
            structural: if worksheet {
                structural
                    .get(&(i.app.as_str(), i.item.as_str()))
                    .map(|t| (*t).to_owned())
            } else {
                None
            },
            component: i.component.clone(),
        })
        .collect();
    let (constant, props) = cluster.variation.as_ref().map_or_else(
        || (BTreeMap::new(), Vec::new()),
        |v| {
            let props = v
                .varies
                .iter()
                .map(|(feature, values)| Prop {
                    name: prop_name(feature),
                    feature: feature.clone(),
                    values: values.clone(),
                    optional: values.contains_key("-"),
                })
                .collect();
            (v.constant.clone(), props)
        },
    );
    let examples = if worksheet {
        pick(&cluster.members)
            .into_iter()
            .map(|i| example(fleet, i))
            .collect()
    } else {
        Vec::new()
    };
    let promoted = decision.as_ref().and_then(|d| match &d.decision {
        Decision::Promoted { component, .. } => Some(component.clone()),
        _ => None,
    });
    let name = name.map(str::to_owned).or(promoted).unwrap_or_else(|| {
        format!(
            "Pattern{}",
            cluster.fingerprint.get(..8).unwrap_or(&cluster.fingerprint)
        )
    });
    Proposal {
        version: PROPOSAL_VERSION,
        kind: cluster.kind,
        fingerprint: cluster.fingerprint.clone(),
        text: cluster.text.clone(),
        name,
        instances: cluster.instances,
        apps: cluster.apps,
        score: cluster.score,
        members,
        constant,
        props,
        decision,
        examples,
    }
}

/// Two instances to show: the first of two different apps when the cluster spans two, else the
/// first two.
fn pick(members: &[Instance]) -> Vec<&Instance> {
    let mut apps = BTreeSet::new();
    let out: Vec<&Instance> = members
        .iter()
        .filter(|i| apps.insert(&i.app))
        .take(2)
        .collect();
    if out.len() < 2 {
        return members.iter().take(2).collect();
    }
    out
}

#[derive(Deserialize)]
struct SourceMap {
    sheets: Vec<SheetReport>,
    files: Vec<SourceFile>,
}

#[derive(Deserialize)]
struct SheetReport {
    sheet: String,
    name: String,
    layer: String,
}

#[derive(Deserialize)]
struct SourceFile {
    path: String,
    #[serde(default)]
    nodes: Vec<String>,
}

/// The module that draws a worksheet in a landed app, found through the app's source map.
fn example(fleet: &Path, instance: &Instance) -> Example {
    let mut out = Example {
        app: instance.app.clone(),
        item: instance.item.clone(),
        path: None,
        layer: None,
        code: None,
        missing: None,
    };
    let app = format!("apps/{}", instance.app);
    let Ok(text) = util::read_text(&util::join(
        fleet,
        &format!("{app}/migration/source-map.json"),
    )) else {
        out.missing = Some(format!("{app} is not generated in this checkout"));
        return out;
    };
    let Ok(map) = serde_json::from_str::<SourceMap>(&text) else {
        out.missing = Some(format!("{app}/migration/source-map.json cannot be read"));
        return out;
    };
    let Some(sheet) = map.sheets.iter().find(|s| s.name == instance.item) else {
        out.missing = Some(format!("{app} draws no worksheet `{}`", instance.item));
        return out;
    };
    out.layer = Some(sheet.layer.clone());
    let module = map.files.iter().find(|f| {
        Path::new(&f.path)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("tsx"))
            && !f.path.contains("__tests__")
            && f.nodes == [sheet.sheet.clone()]
    });
    let Some(module) = module else {
        out.missing = Some(format!(
            "{app}'s source map names no module for `{}`",
            instance.item
        ));
        return out;
    };
    let path = format!("{app}/{}", module.path);
    match util::read_text(&util::join(fleet, &path)) {
        Ok(code) => out.code = Some(code.replace("\r\n", "\n")),
        Err(_) => out.missing = Some(format!("{path} is not in this checkout")),
    }
    out.path = Some(path);
    out
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

impl Proposal {
    /// The proposal as markdown, for the pull request that promotes the component.
    #[must_use]
    pub fn markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "# Promotion proposal: `{}`\n", self.name);
        let _ = writeln!(
            out,
            "Written by `rayfin-migrate fleet propose`. A proposal decides nothing: record the \
             decision with `rayfin-migrate fleet decide --kind {} --fingerprint {} --promote {}@<version>` \
             (or `--reject`, `--defer`).\n",
            self.kind.as_str(),
            self.fingerprint,
            self.name
        );
        let _ = writeln!(
            out,
            "| Kind | Fingerprint | Instances | Apps | Score |\n|---|---|---|---|---|\n| {} | `{}` | {} | {} | {} |\n",
            self.kind.as_str(),
            self.fingerprint,
            self.instances,
            self.apps,
            self.score
        );
        let _ = writeln!(out, "Shape: `{}`\n", self.text);
        if let Some(decision) = &self.decision {
            let _ = writeln!(
                out,
                "Already decided: `{}`.\n",
                serde_json::to_string(&decision.decision).unwrap_or_default()
            );
        }
        if !self.constant.is_empty() {
            let _ = writeln!(out, "## What every instance shares\n");
            for (key, value) in &self.constant {
                let _ = writeln!(out, "- `{key}={value}`");
            }
            out.push('\n');
        }
        if !self.props.is_empty() {
            let _ = writeln!(out, "## Props: what varies\n");
            let _ = writeln!(
                out,
                "| Prop | Feature | Optional | Values (instances) |\n|---|---|---|---|"
            );
            for prop in &self.props {
                let values: Vec<String> = prop
                    .values
                    .iter()
                    .map(|(v, n)| format!("`{v}` ({n})"))
                    .collect();
                let _ = writeln!(
                    out,
                    "| `{}` | `{}` | {} | {} |",
                    prop.name,
                    prop.feature,
                    if prop.optional { "yes" } else { "no" },
                    values.join(", ")
                );
            }
            out.push('\n');
        }
        let _ = writeln!(out, "## Instances\n");
        let _ = writeln!(
            out,
            "| App | Item | Drawn by | Structure |\n|---|---|---|---|"
        );
        for m in &self.members {
            let _ = writeln!(
                out,
                "| {} | {} | {} | `{}` |",
                m.app,
                m.item,
                m.component.as_deref().unwrap_or("-"),
                m.structural.as_deref().unwrap_or("-")
            );
        }
        out.push('\n');
        if !self.examples.is_empty() {
            let _ = writeln!(out, "## Two instances as generated today\n");
            out.push_str("<table><tr>");
            for e in &self.examples {
                let layer = e
                    .layer
                    .as_ref()
                    .map(|l| format!(" ({l})"))
                    .unwrap_or_default();
                let _ = write!(
                    out,
                    "<th>{} / {}{layer}</th>",
                    escape(&e.app),
                    escape(&e.item)
                );
            }
            out.push_str("</tr>\n<tr>");
            for e in &self.examples {
                let body = e
                    .code
                    .clone()
                    .or_else(|| e.missing.clone())
                    .unwrap_or_default();
                let _ = write!(
                    out,
                    "<td valign=\"top\">\n\n<pre lang=\"tsx\">{}</pre>\n\n</td>",
                    escape(&body)
                );
            }
            out.push_str("</tr></table>\n");
        }
        out
    }

    /// Writes `<dir>/<kind>-<fingerprint>.json` and `.md` and returns their paths.
    ///
    /// # Errors
    ///
    /// When a file cannot be written.
    pub fn write(&self, dir: &Path) -> Result<Vec<String>, Error> {
        let stem = format!("{}-{}", self.kind.as_str(), self.fingerprint);
        let json = serde_json::to_string_pretty(self)
            .map_err(|error| Error::Step(format!("cannot write the proposal: {error}")))?;
        let json_path = util::join(dir, &format!("{stem}.json"));
        let md_path = util::join(dir, &format!("{stem}.md"));
        util::write(&json_path, format!("{json}\n"))?;
        util::write(&md_path, self.markdown())?;
        Ok(vec![
            json_path.display().to_string(),
            md_path.display().to_string(),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn props_are_named_after_the_features_that_vary() {
        assert_eq!(prop_name("L0.labelText"), "labelText");
        assert_eq!(prop_name("L2.tooltip"), "layer2Tooltip");
        assert_eq!(prop_name("cols"), "columns");
        assert_eq!(prop_name("refs"), "references");
        assert_eq!(prop_name("title"), "title");
    }

    #[test]
    fn two_instances_are_taken_from_two_apps_when_there_are_two() {
        let i = |app: &str, item: &str| Instance {
            app: app.into(),
            item: item.into(),
            component: None,
        };
        let members = [i("a", "1"), i("a", "2"), i("b", "3")];
        let picked: Vec<_> = pick(&members)
            .into_iter()
            .map(|i| i.item.as_str())
            .collect();
        assert_eq!(picked, ["1", "3"]);
        let one = [i("a", "1"), i("a", "2")];
        let picked: Vec<_> = pick(&one).into_iter().map(|i| i.item.as_str()).collect();
        assert_eq!(picked, ["1", "2"]);
    }
}
