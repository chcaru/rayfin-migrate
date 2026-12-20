//! What the tool has put in a workspace, and cleaning it.
//!
//! A Fabric workspace holds at most [`ITEM_LIMIT`] items. Every item the tool creates has a
//! name its own naming scheme produces, and only such names are ever recognised here:
//!
//! | type | name | belongs to |
//! |---|---|---|
//! | `Lakehouse` | `rfm_<scope>_<name>` | every staged copy of the scope (never cleaned) |
//! | `Notebook` | `rfm_<scope>_stage_<staging id>` | a staged copy |
//! | `Notebook` | `rfm_<scope>_stats_<staging id>` | a staged copy's statistics |
//! | `Notebook` | `rfm_<scope>_derive_<model id>` | a model's derived columns |
//! | `SemanticModel` | `rfm_<scope>_model_<model id>` | a model |
//! | `AppBackend` | `rfm-ws-<app>` | a deployed app |
//! | `UserDataFunction` | `rfm_ws_<app>_connector` | a deployed app's connector |
//!
//! Deleting an item the service's default way only deletes it *softly* when its type has item
//! recovery (notebooks and an app's items do; semantic models do not): it becomes a
//! recoverable item, and recoverable items count toward the workspace's limit until the
//! tenant's retention period (3 to 90 days) ends. So the inventory counts them, lists the tool's
//! with their expiry, and every delete of the tool's is permanent.
//!
//! [`plan_clean`] decides, item by item, what a clean deletes and why it keeps the rest; it
//! never deletes a lakehouse, an item a given manifest or run still names, an item with a Spark
//! session in progress, or (with an age limit) an item whose age it cannot tell. A recoverable
//! item of the tool's is already deleted: a clean deletes it for good whatever its age or name.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::error::Error;
use crate::fabric::FabricClient;
use crate::powerbi::PowerBiClient;
use crate::stage::{scope_prefix, validate_staging_id};

/// The most items a Fabric workspace holds.
pub const ITEM_LIMIT: usize = 1000;

/// What an item of the tool's is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    /// The lakehouse of a scope: every staged copy and model table of the scope is in it.
    Lakehouse,
    /// The notebook of a staging job.
    StageNotebook,
    /// The notebook of a statistics job.
    StatisticsNotebook,
    /// The notebook of a derive job.
    DeriveNotebook,
    /// The notebook of a bind job (`docs/user/binding.md`); its staging id is the binding id.
    BindNotebook,
    /// The notebook of a statistics job on a binding's tables; its staging id is the binding
    /// id.
    BindStatisticsNotebook,
    /// A semantic model.
    Model,
    /// A deployed app's backend.
    AppBackend,
    /// A deployed app's connector function.
    AppConnector,
    /// An item of the tool's already deleted softly: still recoverable, and still counted
    /// toward the workspace's limit (its name gives what it was).
    Recoverable,
}

/// What an item's name says it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner {
    /// What it is for.
    pub role: Role,
    /// The item prefix of its scope, `rfm_<scope>_`; none for an app's items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// The staging id (a staging or statistics notebook).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staging_id: Option<String>,
    /// The model id (a model or a derive notebook).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// The app's package name as the item's name carries it (an app's items).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

impl Owner {
    /// The ids the item belongs to: its staging id, model id or app.
    fn ids(&self) -> impl Iterator<Item = &str> {
        [&self.staging_id, &self.model_id, &self.app]
            .into_iter()
            .filter_map(|id| id.as_deref())
    }
}

/// What the tool's naming scheme says an item is, or `None` when the scheme does not produce
/// its name.
#[must_use]
pub fn classify(item_type: &str, name: &str) -> Option<Owner> {
    let scoped = |role: Role, tag: &str| -> Option<Owner> {
        let scope = scope_prefix(name)?;
        let id = name[scope.len()..].strip_prefix(tag)?;
        validate_staging_id(id).ok()?;
        let id = Some(id.to_owned());
        let (staging_id, model_id) = match role {
            Role::StageNotebook
            | Role::StatisticsNotebook
            | Role::BindNotebook
            | Role::BindStatisticsNotebook => (id, None),
            _ => (None, id),
        };
        Some(Owner {
            role,
            scope: Some(scope),
            staging_id,
            model_id,
            app: None,
        })
    };
    let app = |role: Role, id: &str| -> Option<Owner> {
        let valid = !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        valid.then(|| Owner {
            role,
            scope: None,
            staging_id: None,
            model_id: None,
            app: Some(id.to_owned()),
        })
    };
    match item_type {
        "Lakehouse" => scope_prefix(name).map(|scope| Owner {
            role: Role::Lakehouse,
            scope: Some(scope),
            staging_id: None,
            model_id: None,
            app: None,
        }),
        "Notebook" => scoped(Role::StageNotebook, "stage_")
            .or_else(|| scoped(Role::StatisticsNotebook, "stats_"))
            .or_else(|| scoped(Role::DeriveNotebook, "derive_"))
            .or_else(|| scoped(Role::BindNotebook, "bind_"))
            .or_else(|| scoped(Role::BindStatisticsNotebook, "bindstats_")),
        "SemanticModel" => scoped(Role::Model, "model_"),
        "AppBackend" => app(Role::AppBackend, name.strip_prefix("rfm-ws-")?),
        "UserDataFunction" => app(
            Role::AppConnector,
            name.strip_prefix("rfm_ws_")?.strip_suffix("_connector")?,
        ),
        _ => None,
    }
}

/// An item of the tool's in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedItem {
    /// The item id.
    pub id: String,
    /// The item type.
    #[serde(rename = "type")]
    pub item_type: String,
    /// The display name.
    pub name: String,
    /// What the name says it belongs to.
    #[serde(flatten)]
    pub owner: Owner,
    /// When it was created, when the service says (semantic models).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// When a Spark session last started for it (notebooks that ran).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_session_at: Option<String>,
    /// A Spark session of its is still running.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub session_in_progress: bool,
    /// The manifests and run directories given that still name it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub named_by: Vec<String>,
    /// For a recoverable item (deleted softly), when the service deletes it for good; until
    /// then it holds a slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recoverable_until: Option<String>,
}

impl OwnedItem {
    /// When it was last made or used, as far as the service says: a model's creation, a
    /// notebook's last session.
    #[must_use]
    pub fn age_from(&self) -> Option<jiff::Timestamp> {
        let text = self
            .last_session_at
            .as_deref()
            .or(self.created_at.as_deref())?;
        text.parse().ok()
    }

    /// Whether it was deleted softly and is still recoverable.
    #[must_use]
    pub fn is_recoverable(&self) -> bool {
        self.recoverable_until.is_some()
    }

    /// Whether `prefix` selects it: its name or one of its ids starts with it.
    #[must_use]
    pub fn matches(&self, prefix: &str) -> bool {
        self.name.starts_with(prefix) || self.owner.ids().any(|id| id.starts_with(prefix))
    }
}

/// A workspace's items: the tool's, and how many others.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    /// The items that count toward the workspace's limit: live and recoverable, of every kind.
    pub total: usize,
    /// The workspace's limit.
    pub limit: usize,
    /// The live items, of every kind.
    pub live: usize,
    /// The recoverable items (deleted softly, retention not ended), of every kind.
    pub recoverable: usize,
    /// Every live item in the workspace by type.
    pub by_type: BTreeMap<String, usize>,
    /// Every recoverable item in the workspace by type.
    pub recoverable_by_type: BTreeMap<String, usize>,
    /// The tool's items, selected by the prefix when one was given.
    pub items: Vec<OwnedItem>,
}

impl Inventory {
    /// The tool's items by role, its recoverable ones under [`Role::Recoverable`].
    #[must_use]
    pub fn by_role(&self) -> BTreeMap<Role, usize> {
        let mut out = BTreeMap::new();
        for item in &self.items {
            let role = if item.is_recoverable() {
                Role::Recoverable
            } else {
                item.owner.role
            };
            *out.entry(role).or_default() += 1;
        }
        out
    }
}

/// Lists the tool's items in a workspace (those `prefix` selects, when given), live and
/// recoverable, with each model's creation, each notebook's last and running Spark sessions,
/// and each recoverable item's expiry; and counts every item that holds a slot.
///
/// # Errors
///
/// Any [`Error`] from the services.
pub fn inventory(
    fabric: &FabricClient,
    powerbi: &PowerBiClient,
    workspace_id: &str,
    prefix: Option<&str>,
) -> Result<Inventory, Error> {
    let all = fabric.list_items(workspace_id, None)?;
    let recoverable = fabric.list_recoverable_items(workspace_id)?;
    let mut inventory = Inventory {
        total: all.len() + recoverable.len(),
        limit: ITEM_LIMIT,
        live: all.len(),
        recoverable: recoverable.len(),
        ..Inventory::default()
    };
    for item in recoverable {
        *inventory
            .recoverable_by_type
            .entry(item.item_type.clone())
            .or_default() += 1;
        let Some(owner) = classify(&item.item_type, &item.display_name) else {
            continue;
        };
        let owned = OwnedItem {
            id: item.id,
            item_type: item.item_type,
            name: item.display_name,
            owner,
            created_at: None,
            last_session_at: None,
            session_in_progress: false,
            named_by: Vec::new(),
            // The service always gives the expiry; an item without one still holds a slot.
            recoverable_until: Some(
                item.retention_expiration_date_time
                    .unwrap_or_else(|| "unknown".to_owned()),
            ),
        };
        if prefix.is_none_or(|p| owned.matches(p)) {
            inventory.items.push(owned);
        }
    }
    for item in all {
        *inventory.by_type.entry(item.item_type.clone()).or_default() += 1;
        let Some(owner) = classify(&item.item_type, &item.display_name) else {
            continue;
        };
        let owned = OwnedItem {
            id: item.id,
            item_type: item.item_type,
            name: item.display_name,
            owner,
            created_at: None,
            last_session_at: None,
            session_in_progress: false,
            named_by: Vec::new(),
            recoverable_until: None,
        };
        if prefix.is_none_or(|p| owned.matches(p)) {
            inventory.items.push(owned);
        }
    }
    let has = |items: &[OwnedItem], types: &[&str]| {
        items
            .iter()
            .any(|i| !i.is_recoverable() && types.contains(&i.item_type.as_str()))
    };
    // Spark sessions run for notebooks and for the lakehouse they write.
    if has(&inventory.items, &["Notebook", "Lakehouse"]) {
        let sessions = fabric.list_livy_sessions(workspace_id)?;
        for item in &mut inventory.items {
            if item.is_recoverable() {
                continue;
            }
            for session in sessions.iter().filter(|s| s.item_id() == Some(&item.id)) {
                item.session_in_progress |= session.in_progress();
                if let Some(at) = &session.submitted_date_time
                    && item.last_session_at.as_ref().is_none_or(|last| at > last)
                {
                    item.last_session_at = Some(at.clone());
                }
            }
        }
    }
    if has(&inventory.items, &["SemanticModel"]) {
        let created: BTreeMap<String, Option<String>> = powerbi
            .list_datasets(workspace_id)?
            .into_iter()
            .map(|d| (d.id, d.created_date))
            .collect();
        for item in &mut inventory.items {
            if item.item_type == "SemanticModel" && !item.is_recoverable() {
                item.created_at = created.get(&item.id).cloned().flatten();
            }
        }
    }
    inventory.items.sort_by(|a, b| {
        (a.is_recoverable(), a.owner.role, &a.name).cmp(&(
            b.is_recoverable(),
            b.owner.role,
            &b.name,
        ))
    });
    Ok(inventory)
}

/// The items a batch would add to a workspace, against what the workspace has room for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    /// Items that hold a slot now, of every kind: live, and recoverable (deleted softly).
    pub total: usize,
    /// Of which recoverable.
    pub recoverable: usize,
    /// The workspace's limit.
    pub limit: usize,
    /// Models the batch would create: its distinct model names the workspace does not have.
    pub new_models: usize,
    /// An app's backend and connector for each workbook to deploy whose app the workspace does
    /// not have yet.
    pub new_app_items: usize,
    /// Job notebooks that may exist at once while the batch runs (each is deleted for good when
    /// its job ends, so it holds no slot afterwards).
    pub transient: usize,
}

impl Budget {
    /// Counts what a batch adds: `models` are the model names its workbooks use (repeated when
    /// shared), `apps_to_deploy` the workbooks it deploys whose app is not in the workspace.
    #[must_use]
    pub fn of(
        inventory: &Inventory,
        models: &[String],
        apps_to_deploy: usize,
        transient: usize,
    ) -> Self {
        let present: std::collections::BTreeSet<&str> = inventory
            .items
            .iter()
            .filter(|i| i.owner.role == Role::Model && !i.is_recoverable())
            .map(|i| i.name.as_str())
            .collect();
        let new_models: std::collections::BTreeSet<&str> = models
            .iter()
            .map(String::as_str)
            .filter(|m| !present.contains(m))
            .collect();
        Self {
            total: inventory.total,
            recoverable: inventory.recoverable,
            limit: inventory.limit,
            new_models: new_models.len(),
            new_app_items: apps_to_deploy * 2,
            transient,
        }
    }

    /// The items in the workspace at the batch's fullest.
    #[must_use]
    pub fn peak(&self) -> usize {
        self.total + self.new_models + self.new_app_items + self.transient
    }

    /// Whether the workspace has room for the batch.
    #[must_use]
    pub fn fits(&self) -> bool {
        self.peak() <= self.limit
    }
}

/// What a clean does with one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "action", content = "reason")]
pub enum Decision {
    /// Delete it.
    Delete,
    /// Keep it, for this reason.
    Keep(String),
}

/// Decides what a clean deletes: every item of the inventory unless it is a lakehouse, a given
/// manifest or run still names it, a Spark session of its is running, or `older_than` is given
/// and the item is younger or its age is unknown. A recoverable item (already deleted, softly)
/// is deleted for good unless it was a lakehouse: neither a name nor an age keeps what is
/// already deleted, and the service gives no time of deletion to measure an age from.
#[must_use]
pub fn plan_clean(
    inventory: &Inventory,
    older_than: Option<std::time::Duration>,
    now: jiff::Timestamp,
) -> Vec<(OwnedItem, Decision)> {
    inventory
        .items
        .iter()
        .map(|item| {
            let keep = |why: String| (item.clone(), Decision::Keep(why));
            if item.owner.role == Role::Lakehouse {
                return keep(
                    "a lakehouse holds every staged copy and model table of its scope".into(),
                );
            }
            if item.is_recoverable() {
                return (item.clone(), Decision::Delete);
            }
            if !item.named_by.is_empty() {
                return keep(format!("named by {}", item.named_by.join(", ")));
            }
            if item.session_in_progress {
                return keep("a Spark session of its is in progress".into());
            }
            if let Some(limit) = older_than {
                let Some(from) = item.age_from() else {
                    return keep("its age is unknown (the service gives no time for it)".into());
                };
                let age = now.duration_since(from);
                if age.is_negative() || age.unsigned_abs() < limit {
                    return keep(format!("younger than the limit (last made or used {from})"));
                }
            }
            (item.clone(), Decision::Delete)
        })
        .collect()
}

/// Deletes for good the items `plan` marks for deletion, one at a time: a live item with
/// `hardDelete` (the workspace Admin role), a recoverable one from the recoverable items
/// (write permission). Returns each one's error, if any, by item id. Once the identity lacks
/// the role one kind of deletion needs, the remaining items of that kind are not tried and
/// carry the same error.
pub fn clean(
    fabric: &FabricClient,
    workspace_id: &str,
    plan: &[(OwnedItem, Decision)],
    progress: &mut dyn FnMut(&str),
) -> BTreeMap<String, Option<String>> {
    let mut out = BTreeMap::new();
    // The role error of each kind of deletion that needs a role (live for good, recoverable),
    // once met.
    let mut refused: [Option<String>; 2] = [None, None];
    for (item, decision) in plan {
        if *decision != Decision::Delete {
            continue;
        }
        if !item.is_recoverable() && item.item_type == "SemanticModel" {
            // A model is never deleted softly; a hard delete would only add the Admin role.
            progress(&format!("delete {} {}", item.item_type, item.name));
            let result = fabric.delete_item(workspace_id, &item.id);
            out.insert(item.id.clone(), result.err().map(|e| e.to_string()));
            continue;
        }
        let kind = usize::from(item.is_recoverable());
        if let Some(error) = &refused[kind] {
            out.insert(item.id.clone(), Some(error.clone()));
            continue;
        }
        let result = if item.is_recoverable() {
            progress(&format!(
                "delete the recoverable {} {} for good",
                item.item_type, item.name
            ));
            fabric.purge_recoverable_item(workspace_id, &item.id)
        } else {
            progress(&format!("delete {} {} for good", item.item_type, item.name));
            fabric
                .delete_item_permanently(workspace_id, &item.id)
                .map(drop)
        };
        if let Err(error @ Error::RoleRequired { .. }) = &result {
            progress(&error.to_string());
            refused[kind] = Some(error.to_string());
        }
        out.insert(item.id.clone(), result.err().map(|e| e.to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::http::HttpClient;
    use crate::testing::{FakeClock, FakeWorkspace, StaticTokens};

    fn owned(item_type: &str, name: &str) -> OwnedItem {
        OwnedItem {
            id: format!("id-{name}"),
            item_type: item_type.to_owned(),
            name: name.to_owned(),
            owner: classify(item_type, name).unwrap(),
            created_at: None,
            last_session_at: None,
            session_in_progress: false,
            named_by: Vec::new(),
            recoverable_until: None,
        }
    }

    #[test]
    fn only_names_the_tools_scheme_produces_are_its_items() {
        let model = classify("SemanticModel", "rfm_waves_model_m1_sales").unwrap();
        assert_eq!(model.role, Role::Model);
        assert_eq!(model.scope.as_deref(), Some("rfm_waves_"));
        assert_eq!(model.model_id.as_deref(), Some("m1_sales"));
        let stage = classify("Notebook", "rfm_waves_stage_rfm_sales").unwrap();
        assert_eq!(
            (stage.role, stage.staging_id.as_deref()),
            (Role::StageNotebook, Some("rfm_sales"))
        );
        assert_eq!(
            classify("Notebook", "rfm_waves_stats_x").unwrap().role,
            Role::StatisticsNotebook
        );
        // A binding's notebooks are the binding's, under tags no staging id's notebook takes.
        for (name, role) in [
            ("rfm_waves_bind_x", Role::BindNotebook),
            ("rfm_waves_bindstats_x", Role::BindStatisticsNotebook),
        ] {
            let owner = classify("Notebook", name).unwrap();
            assert_eq!((owner.role, owner.staging_id.as_deref()), (role, Some("x")));
        }
        assert_eq!(
            classify("Notebook", "rfm_waves_derive_x")
                .unwrap()
                .model_id
                .as_deref(),
            Some("x")
        );
        assert_eq!(
            classify("AppBackend", "rfm-ws-sales-app")
                .unwrap()
                .app
                .as_deref(),
            Some("sales-app")
        );
        assert_eq!(
            classify("UserDataFunction", "rfm_ws_sales_app_connector")
                .unwrap()
                .role,
            Role::AppConnector
        );
        assert_eq!(
            classify("Lakehouse", "rfm_waves_lakehouse").unwrap().role,
            Role::Lakehouse
        );
        for (item_type, name) in [
            ("SemanticModel", "Sales model"),
            ("SemanticModel", "rfm_waves_lakehouse"),
            ("SemanticModel", "rfm_Waves_model_x"),
            ("SemanticModel", "rfm_waves_model_X"),
            ("SemanticModel", "rfm_waves_model_"),
            ("Notebook", "rfm_waves_scratch_x"),
            ("Notebook", "rfm_waves_stage_a__b"),
            ("Report", "rfm_waves_model_x"),
            ("AppBackend", "rfm-ws-"),
            ("AppBackend", "my-app"),
            ("UserDataFunction", "rfm_ws_x"),
            ("Lakehouse", "lakehouse"),
        ] {
            assert_eq!(classify(item_type, name), None, "{item_type} {name}");
        }
    }

    #[test]
    fn a_prefix_selects_by_name_or_by_id() {
        let model = owned("SemanticModel", "rfm_waves_model_m1_sales");
        assert!(model.matches("rfm_waves_"));
        assert!(model.matches("m1_"));
        assert!(!model.matches("m2_"));
    }

    #[test]
    fn a_clean_keeps_lakehouses_named_running_and_unknown_or_young_items() {
        let now: jiff::Timestamp = "2026-12-13T12:00:00Z".parse().unwrap();
        let mut old_model = owned("SemanticModel", "rfm_w_model_old");
        old_model.created_at = Some("2026-12-01T00:00:00Z".into());
        let mut young_model = owned("SemanticModel", "rfm_w_model_young");
        young_model.created_at = Some("2026-12-13T11:00:00Z".into());
        let mut named = owned("SemanticModel", "rfm_w_model_named");
        named.created_at = old_model.created_at.clone();
        named.named_by = vec!["wave.toml".into()];
        let mut running = owned("Notebook", "rfm_w_stage_busy");
        running.last_session_at = Some("2026-12-01T00:00:00Z".into());
        running.session_in_progress = true;
        let never_ran = owned("Notebook", "rfm_w_derive_idle");
        let inventory = Inventory {
            items: vec![
                owned("Lakehouse", "rfm_w_lakehouse"),
                old_model,
                young_model,
                named,
                running,
                never_ran,
            ],
            ..Inventory::default()
        };
        let decisions = |older_than| -> Vec<(String, bool)> {
            plan_clean(&inventory, older_than, now)
                .into_iter()
                .map(|(item, d)| (item.name, d == Decision::Delete))
                .collect()
        };
        let day = std::time::Duration::from_secs(86_400);
        assert_eq!(
            decisions(Some(day)),
            [
                ("rfm_w_lakehouse", false),
                ("rfm_w_model_old", true),
                ("rfm_w_model_young", false),
                ("rfm_w_model_named", false),
                ("rfm_w_stage_busy", false),
                ("rfm_w_derive_idle", false),
            ]
            .map(|(n, d)| (n.to_owned(), d))
        );
        // Without an age limit, only the lakehouse, the named and the running item stay.
        assert_eq!(
            decisions(None)
                .into_iter()
                .filter(|(_, d)| *d)
                .map(|(n, _)| n)
                .collect::<Vec<_>>(),
            ["rfm_w_model_old", "rfm_w_model_young", "rfm_w_derive_idle"]
        );
    }

    #[test]
    fn a_batch_counts_only_the_models_and_apps_the_workspace_lacks() {
        let inventory = Inventory {
            total: 990,
            limit: ITEM_LIMIT,
            items: vec![owned("SemanticModel", "rfm_w_model_a")],
            ..Inventory::default()
        };
        let models = [
            "rfm_w_model_a",
            "rfm_w_model_b",
            "rfm_w_model_b",
            "rfm_w_model_c",
        ]
        .map(str::to_owned);
        let budget = Budget::of(&inventory, &models, 3, 1);
        assert_eq!((budget.new_models, budget.new_app_items), (2, 6));
        assert_eq!(budget.peak(), 999);
        assert!(budget.fits());
        assert!(!Budget::of(&inventory, &models, 4, 1).fits());
    }

    #[test]
    fn recoverable_items_hold_slots_and_a_clean_deletes_the_tools_for_good() {
        let state = Arc::new(Mutex::new(FakeWorkspace::new(ITEM_LIMIT)));
        {
            let mut ws = state.lock().unwrap();
            ws.live = vec![("r".into(), "Report".into(), "Sales".into())];
            ws.recoverable = [
                ("n1", "rfm_w_stage_a"),
                ("n2", "rfm_w_stage_a"),
                ("x", "scratch"),
            ]
            .map(|(id, name)| (id.to_owned(), "Notebook".to_owned(), name.to_owned()))
            .to_vec();
        }
        let server = FakeWorkspace::serve(&state);
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(Arc::new(FakeClock::new()));
        let fabric = FabricClient::with_base_url(http.clone(), server.base());
        let powerbi = PowerBiClient::with_base_url(http, server.base());

        let mut inventory = inventory(&fabric, &powerbi, "w", Some("rfm_w_")).unwrap();
        assert_eq!(
            (inventory.total, inventory.live, inventory.recoverable),
            (4, 1, 3)
        );
        assert_eq!(
            inventory.by_role(),
            BTreeMap::from([(Role::Recoverable, 2)])
        );
        assert!(
            inventory
                .items
                .iter()
                .all(|i| i.recoverable_until.is_some())
        );
        let budget = Budget::of(&inventory, &[], 0, 1);
        assert_eq!((budget.total, budget.recoverable, budget.peak()), (4, 3, 5));

        // Already deleted: neither a name nor an age limit keeps it.
        inventory.items[0].named_by = vec!["wave.toml".into()];
        let now: jiff::Timestamp = "2026-12-14T00:00:00Z".parse().unwrap();
        let day = std::time::Duration::from_secs(86_400);
        let plan = plan_clean(&inventory, Some(day), now);
        assert!(plan.iter().all(|(_, d)| *d == Decision::Delete));
        let errors = clean(&fabric, "w", &plan, &mut |_| {});
        assert_eq!(errors.len(), 2);
        assert!(errors.values().all(Option::is_none), "{errors:?}");
        let left: Vec<String> = state
            .lock()
            .unwrap()
            .recoverable
            .iter()
            .map(|i| i.0.clone())
            .collect();
        assert_eq!(left, ["x"]);
    }

    #[test]
    fn a_clean_without_the_role_says_so_and_tries_no_further() {
        let state = Arc::new(Mutex::new(FakeWorkspace::new(ITEM_LIMIT)));
        {
            let mut ws = state.lock().unwrap();
            ws.not_admin = true;
            ws.cannot_write = true;
            ws.live = vec![
                ("m1".into(), "Notebook".into(), "rfm_w_derive_a".into()),
                ("m2".into(), "Notebook".into(), "rfm_w_derive_b".into()),
                ("s1".into(), "SemanticModel".into(), "rfm_w_model_a".into()),
            ];
            ws.recoverable = vec![
                ("n1".into(), "Notebook".into(), "rfm_w_stage_a".into()),
                ("n2".into(), "Notebook".into(), "rfm_w_stage_b".into()),
            ];
        }
        let server = FakeWorkspace::serve(&state);
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(Arc::new(FakeClock::new()));
        let fabric = FabricClient::with_base_url(http, server.base());
        let items = |rows: &[(&str, &str, bool)]| -> Vec<(OwnedItem, Decision)> {
            rows.iter()
                .map(|(id, name, recoverable)| {
                    let mut item = owned("Notebook", name);
                    item.id = (*id).to_owned();
                    item.recoverable_until = recoverable.then(|| "2026-12-19T00:00:00Z".into());
                    (item, Decision::Delete)
                })
                .collect()
        };
        let mut plan = items(&[
            ("m1", "rfm_w_derive_a", false),
            ("n1", "rfm_w_stage_a", true),
            ("m2", "rfm_w_derive_b", false),
            ("n2", "rfm_w_stage_b", true),
        ]);
        // A model is deleted with write permission alone, after the refusals.
        let mut model = owned("SemanticModel", "rfm_w_model_a");
        model.id = "s1".into();
        plan.push((model, Decision::Delete));
        let errors = clean(&fabric, "w", &plan, &mut |_| {});
        let error = |id: &str| errors[id].clone().unwrap();
        assert!(error("m1").contains("role Admin"), "{}", error("m1"));
        assert_eq!(error("m2"), error("m1"));
        assert!(error("n1").contains("Contributor"), "{}", error("n1"));
        assert_eq!(error("n2"), error("n1"));
        assert_eq!(errors["s1"], None);
        let deletes: Vec<String> = server
            .requests()
            .into_iter()
            .filter(|r| r.method == "DELETE")
            .map(|r| r.target)
            .collect();
        assert_eq!(
            deletes,
            [
                "/v1/workspaces/w/items/m1?hardDelete=true",
                "/v1/workspaces/w/recoverableItems/n1",
                "/v1/workspaces/w/items/s1"
            ]
        );
        let ws = state.lock().unwrap();
        assert_eq!((ws.live.len(), ws.recoverable.len()), (2, 2));
    }

    #[test]
    fn a_session_without_an_end_is_in_progress() {
        let session = |state: &str, end: Option<&str>| crate::fabric::LivySession {
            state: Some(state.to_owned()),
            item: None,
            submitted_date_time: None,
            end_date_time: end.map(str::to_owned),
        };
        assert!(session("InProgress", None).in_progress());
        assert!(session("NotStarted", None).in_progress());
        assert!(session("SomethingNew", None).in_progress());
        assert!(!session("Succeeded", None).in_progress());
        assert!(!session("SomethingNew", Some("2026-12-13T00:00:00Z")).in_progress());
    }
}
