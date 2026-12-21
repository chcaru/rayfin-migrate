//! Assemble a data application from an inventoried template and engine metadata.

mod defaults;
mod entities;
mod expression;
mod locality;
mod navigation;
mod projection;
mod sources;
mod visuals;

pub use sources::{SourceColumn, Sources, ViewSource};

use std::cell::RefCell;

use rfm_bounded::budget::{Budget, KeptMap};
use rfm_ir::app::{AppAsset, AppIdentity};
use rfm_ir::data_app::{
    DATA_APP_INPUT_VERSION, DataAppInput, FormModule, ListModule, NavItem, ResidueItem, Slot,
};
use rfm_ir::names::{kebab, pascal, upper_snake};
use rfm_ir::{
    Diagnostic, DiagnosticCode, Diagnostics, DocumentPath, NodeId, Severity, SourceLocation,
};

use crate::inventory::{Design, Inventory, InventoryEntry, Query};
use crate::working::{BTreeMap, BTreeSet, String, Vec};
use crate::{Limits, Spent, kind};

/// Why a form's assembly input could not be built.
#[derive(Debug, thiserror::Error)]
pub enum AssemblyError {
    /// No such form was read from the package.
    #[error("form {0:?} was not found in the inventory")]
    UnknownForm(String),
    /// The engine file or package is missing required metadata.
    #[error("missing {0}")]
    Missing(&'static str),
    /// A construct cannot be represented by this input.
    #[error("{0}")]
    Unsupported(String),
    /// The inventory and projection exceeded their shared resource limit.
    #[error("forms projection {0}")]
    Budget(#[from] Spent),
}

struct Site<'a> {
    budget: &'a Budget,
    node: NodeId,
    location: SourceLocation,
}

impl<'a> Site<'a> {
    #[expect(
        clippy::disallowed_methods,
        reason = "forms output, not retained inventory"
    )]
    fn form(budget: &'a Budget, design: &Design) -> Result<Self, AssemblyError> {
        budget.charge_text(design.document.as_str().len())?;
        let document = DocumentPath::new(design.document.as_str()).map_err(|_| {
            AssemblyError::Unsupported(format!(
                "form {:?} has no valid document",
                design.name.as_str()
            ))
        })?;
        Ok(Self {
            budget,
            node: output_id(budget, kind::FORM, design.name.as_str())?,
            location: SourceLocation::whole_document(document),
        })
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "forms output, not retained inventory"
    )]
    fn control(&self, name: &str) -> Result<Self, Spent> {
        self.budget.charge_text(
            self.node
                .as_str()
                .len()
                .saturating_add(name.len().saturating_mul(3))
                .saturating_add(16),
        )?;
        Ok(Self {
            budget: self.budget,
            node: self.node.child(kind::CONTROL, name),
            location: self.keep_location()?,
        })
    }

    fn keep_location(&self) -> Result<SourceLocation, Spent> {
        if let Some(document) = &self.location.document {
            self.budget.charge_text(document.as_str().len())?;
        }
        Ok(self.location.clone())
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "forms output, not retained inventory"
    )]
    fn report(
        &self,
        diagnostics: &mut Diagnostics,
        code: DiagnosticCode,
        severity: Severity,
        text: String,
    ) {
        if self
            .budget
            .output_records::<Diagnostic>(1)
            .and_then(|()| self.budget.charge_text(text.len()))
            .and_then(|()| self.budget.charge_text(self.node.as_str().len()))
            .is_err()
        {
            return;
        }
        let Ok(location) = self.keep_location() else {
            return;
        };
        diagnostics.push(
            Diagnostic::new(code, severity, text)
                .with_node(self.node.clone())
                .with_location(location),
        );
    }
}

struct FormNames<'a> {
    id: String,
    component: String,
    design: &'a Design,
}

struct Build<'a> {
    budget: &'a Budget,
    inventory: &'a Inventory,
    names: BTreeMap<String, FormNames<'a>>,
    entities: entities::Entities<'a>,
    proven_query_depths: RefCell<KeptMap<*const Query, usize>>,
    lists: Vec<ListModule>,
    slots: Vec<Slot>,
    navigation: Vec<NavItem>,
    residue: Vec<ResidueItem>,
    assets: BTreeMap<String, AppAsset>,
    diagnostics: Diagnostics,
}

impl<'a> Build<'a> {
    fn form(&self, name: &str) -> Option<&'a Design> {
        self.named_form(name).map(|form| form.design)
    }

    fn named_form(&self, name: &str) -> Option<&FormNames<'a>> {
        let name = projection::folded(self.budget, name).ok()?;
        self.budget
            .ordered_probe(self.names.len(), name.len())
            .ok()?;
        self.names.get(&name)
    }
}

/// Build the forms reachable from the given hosts. The reference is not an input.
///
/// # Errors
///
/// Returns an error if a host is absent, metadata is missing, a construct would be lost,
/// or the default resource limits are exhausted.
pub fn assemble(
    inventory: &Inventory,
    sources: &Sources,
    hosts: &[impl AsRef<str>],
) -> Result<DataAppInput, AssemblyError> {
    assemble_with_limits(inventory, sources, hosts, &Limits::default())
}

/// Build the forms using the same limits as the inventory reader.
///
/// # Errors
///
/// Returns an error if an input cannot be built, including when the combined inventory and
/// projection charges exhaust the given limits.
pub fn assemble_with_limits(
    inventory: &Inventory,
    sources: &Sources,
    hosts: &[impl AsRef<str>],
    limits: &Limits,
) -> Result<DataAppInput, AssemblyError> {
    let budget = limits.budget();
    budget.charge(inventory.budget_used.bytes)?;
    budget.step(inventory.budget_used.steps)?;
    let result = assemble_in(&budget, inventory, sources, hosts);
    budget.check()?;
    result
}

fn assemble_in(
    budget: &Budget,
    inventory: &Inventory,
    sources: &Sources,
    hosts: &[impl AsRef<str>],
) -> Result<DataAppInput, AssemblyError> {
    if hosts.is_empty() {
        return Err(AssemblyError::Missing("a host form"));
    }
    if sources.package.is_empty() {
        return Err(AssemblyError::Missing("the package name"));
    }
    let regional = sources
        .regional_in(budget)?
        .ok_or(AssemblyError::Missing("regional settings"))?;
    let mut build = Build {
        budget,
        inventory,
        names: form_names(budget, inventory)?,
        entities: entities::Entities::new(budget, inventory, sources),
        proven_query_depths: RefCell::default(),
        lists: Vec::new(),
        slots: Vec::new(),
        navigation: Vec::new(),
        residue: Vec::new(),
        assets: BTreeMap::new(),
        diagnostics: sources.diagnostics_in(budget)?,
    };
    let mut pending = BTreeSet::new();
    for host in hosts {
        let host = host.as_ref();
        if build.form(host).is_none() {
            budget.check()?;
            return Err(AssemblyError::UnknownForm(budget.own(host)?));
        }
        budget.charge_text(host.len().saturating_mul(4))?;
        let name = projection::folded(budget, host)?;
        budget.output_records::<String>(1)?;
        budget.ordered_probe(pending.len(), name.len())?;
        pending.insert(name);
    }
    let mut seen = BTreeSet::new();
    let mut forms = Vec::new();
    while let Some(name) = pending.pop_first() {
        budget.ordered_probe(seen.len(), name.len())?;
        if seen.contains(&name) {
            continue;
        }
        let form = build
            .form(&name)
            .ok_or_else(|| AssemblyError::UnknownForm(name.clone()))?;
        budget.output_records::<String>(1)?;
        seen.insert(name);
        budget.output_records::<FormModule>(1)?;
        let (module, reached) = build.module(form)?;
        forms.push(module);
        for name in reached {
            budget.ordered_probe(pending.len(), name.len())?;
            pending.insert(name);
        }
    }
    budget.sorting(forms.iter().map(|form| form.id.len()))?;
    budget.sorting(build.lists.iter().map(|list| list.id.len()))?;
    budget.sorting(build.slots.iter().map(|slot| slot.id.len()))?;
    budget.sorting(build.navigation.iter().map(|item| item.slot.len()))?;
    budget.sorting(build.residue.iter().map(|item| item.id.len()))?;
    forms.sort_by(|left, right| left.id.cmp(&right.id));
    build.lists.sort_by(|left, right| left.id.cmp(&right.id));
    build.slots.sort_by(|left, right| left.id.cmp(&right.id));
    build
        .navigation
        .sort_by(|left, right| left.slot.cmp(&right.slot));
    for slot in &mut build.slots {
        budget.step(1)?;
        budget.ordered_probe(build.navigation.len(), slot.id.len())?;
        slot.navigation = build
            .navigation
            .binary_search_by(|item| item.slot.cmp(&slot.id))
            .ok()
            .map(index);
    }
    build.residue.sort_by(|left, right| left.id.cmp(&right.id));
    let package = projection::derived(budget, &sources.package, || {
        kebab(&sources.package, "database")
    })?;
    budget.charge_text(package.len())?;
    Ok(DataAppInput {
        version: DATA_APP_INPUT_VERSION,
        database: output_id(budget, kind::DATABASE, &sources.package)?,
        app: AppIdentity {
            title: budget.own(&sources.package)?,
            connector: package.replace('-', ""),
            env_prefix: projection::derived(budget, &sources.package, || {
                upper_snake(&sources.package, "database")
            })?,
            package,
        },
        regional,
        entities: build.entities.finish()?,
        forms,
        lists: build.lists,
        navigation: build.navigation,
        slots: build.slots,
        residue: build.residue,
        assets: {
            budget.output_records::<AppAsset>(build.assets.len())?;
            build.assets.into_values().collect()
        },
        diagnostics: build.diagnostics,
    })
}

fn form_names<'a>(
    budget: &Budget,
    inventory: &'a Inventory,
) -> Result<BTreeMap<String, FormNames<'a>>, AssemblyError> {
    budget.output_records::<&Design>(inventory.forms.len())?;
    let mut forms: Vec<_> = inventory
        .forms
        .iter()
        .filter_map(InventoryEntry::as_read)
        .collect();
    budget.sorting(forms.iter().map(|form| form.name.as_str().len()))?;
    forms.sort_unstable_by_key(|form| form.name.as_str());
    let mut ids = projection::Names::new(budget, false)?;
    let mut components = projection::Names::new(budget, true)?;
    let mut names: BTreeMap<_, FormNames<'_>> = BTreeMap::new();
    for design in forms {
        let name = design.name.as_str();
        budget.charge_text(name.len().saturating_mul(4))?;
        let key = projection::folded(budget, name)?;
        budget.ordered_probe(names.len(), key.len())?;
        if let Some(other) = names.get(&key) {
            let other = other.design.name.as_str();
            budget.charge_text(
                name.len()
                    .saturating_add(other.len())
                    .saturating_mul(10)
                    .saturating_add(40),
            )?;
            return Err(AssemblyError::Unsupported(format!(
                "forms {other:?} and {name:?} have the same folded name"
            )));
        }
        let kebab = projection::derived(budget, name, || kebab(name, "form"))?;
        let pascal = projection::derived(budget, name, || pascal(name, "form"))?;
        let id = ids.claim(budget, &kebab, "", "-")?;
        let component = components.claim(budget, &pascal, "Form", "")?;
        budget.output_records::<(String, FormNames<'_>)>(1)?;
        names.insert(
            key,
            FormNames {
                id,
                component,
                design,
            },
        );
    }
    Ok(names)
}

#[expect(
    clippy::disallowed_methods,
    reason = "forms output, not retained inventory"
)]
fn output_id(budget: &Budget, kind: rfm_ir::NodeKind, name: &str) -> Result<NodeId, Spent> {
    budget.charge_text(
        name.len()
            .saturating_mul(3)
            .saturating_add(kind.as_str().len() + 1),
    )?;
    Ok(NodeId::root(kind, name))
}

fn index(value: usize) -> u32 {
    crate::number::saturating_u32(value)
}

impl Build<'_> {
    fn module(&mut self, design: &Design) -> Result<(FormModule, BTreeSet<String>), AssemblyError> {
        let mut reached = BTreeSet::new();
        let budget = self.budget;
        let site = Site::form(budget, design)?;
        let names = self
            .named_form(design.name.as_str())
            .ok_or(AssemblyError::Missing("form names"))?;
        let id = budget.own(&names.id)?;
        let component = budget.own(&names.component)?;
        let properties = defaults::Properties::new(budget, &design.properties);
        let mut defaults = defaults::Defaults {
            site: &site,
            diagnostics: &mut self.diagnostics,
        };
        let view = defaults.view(properties).ok_or_else(|| {
            AssemblyError::Unsupported(format!("unsupported DefaultView on {}", site.node))
        })?;
        let modal = defaults.flag(properties, "Modal");
        let popup = defaults.flag(properties, "PopUp");
        let window = if modal {
            rfm_ir::data_app::WindowKind::Modal
        } else if popup {
            rfm_ir::data_app::WindowKind::PopUp
        } else {
            rfm_ir::data_app::WindowKind::Page
        };
        let permissions = rfm_ir::data_app::Permissions {
            edits: defaults.flag(properties, "AllowEdits"),
            additions: defaults.flag(properties, "AllowAdditions"),
            deletions: defaults.flag(properties, "AllowDeletions"),
            data_entry: defaults.flag(properties, "DataEntry"),
        };
        let record_selectors = defaults.flag(properties, "RecordSelectors");
        let navigation_buttons = defaults.flag(properties, "NavigationButtons");
        let record_source = self.record_source(design, &site, &permissions)?;
        let sections = self.sections(design, &site)?;
        let controls = self.controls(
            design,
            &site,
            &id,
            &view,
            record_source.as_ref(),
            &mut reached,
        )?;
        self.events(design, &site, &id, &mut reached)?;
        budget.charge_text(id.len().saturating_add("forms/.tsx".len()))?;
        Ok((
            FormModule {
                source: site.node,
                file: format!("forms/{id}.tsx"),
                dom_id: budget.own(&id)?,
                id,
                component,
                view,
                window,
                permissions,
                record_selectors,
                navigation_buttons,
                caption: design
                    .caption
                    .as_ref()
                    .map(|value| budget.own(value.as_str()))
                    .transpose()?,
                record_source,
                width: properties.number("Width").unwrap_or_default(),
                sections,
                controls,
            },
            reached,
        ))
    }
}
