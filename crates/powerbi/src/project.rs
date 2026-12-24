//! Project selection and scoped file access.

use std::cell::Cell;
use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::Path;
use std::rc::Rc;

use rfm_ir::DiagnosticCode;
use serde::{Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::budget::{At, Budget, Buffer, Index, List};
use crate::error::Reason;
use crate::json::{self, Failure, Json, Value};
use crate::{Bound, Error, Limit, Limits, Text, codes};

macro_rules! schema_revisions {
    ($kind:literal, $($version:literal),+ $(,)?) => {
        &[$(concat!(
            "https://developer.microsoft.com/json-schemas/fabric/item/report/definition/",
            $kind, "/", $version, "/schema.json"
        )),+]
    };
}

pub(crate) use schema_revisions;

const PBIP: &[&str] =
    &["https://developer.microsoft.com/json-schemas/fabric/pbip/pbipProperties/1.0.0/schema.json"];
const PBIR: &[&str] = &[
    "https://developer.microsoft.com/json-schemas/fabric/item/report/definitionProperties/2.0.0/schema.json",
];
const VERSION: &[&str] = schema_revisions!("versionMetadata", "1.0.0");
const REPORT: &[&str] = schema_revisions!("report", "3.3.0", "3.0.0");

/// Selects one report below the supplied project root. Relative paths use `/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry<'a> {
    /// Select the only `.pbip` shortcut in the root.
    Project,
    /// Follow this `.pbip` shortcut.
    Shortcut(&'a str),
    /// Open this explicit `definition.pbir`.
    Report(&'a str),
}

/// The model pointer carried by the report wrapper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[non_exhaustive]
pub enum ModelBinding {
    /// A local model folder, even if the folder is missing.
    Local {
        /// Normalized path within the project.
        path: Text,
        /// Whether a directory exists at the path.
        present: bool,
    },
    /// No local model. Connection string contents are not retained or hashed.
    External {
        /// The refusal code.
        code: DiagnosticCode,
    },
}

/// The selected report and the identity of the report contents that were read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    /// Normalized project-relative report directory.
    pub report: Text,
    /// The report's model binding.
    pub model: ModelBinding,
    /// Content identity, independent of the shortcut or the host directory.
    pub content_key: ContentKey,
}

/// SHA-256 over a versioned, path-sorted stream of part names and hashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentKey([u8; 32]);

impl fmt::Display for ContentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&HexDigest(&self.0), f)
    }
}

struct HexDigest<'a>(&'a [u8; 32]);

impl fmt::Display for HexDigest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for ContentKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_sha256(&self.0, serializer)
    }
}

pub(crate) fn serialize_sha256<S: Serializer>(
    digest: &[u8; 32],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_str(&HexDigest(digest))
}

/// Opens the selected local project with the default limits.
///
/// # Errors
///
/// Returns a coded error if the entry, layout, required report files or bounds
/// prevent opening the report root.
pub fn open(root: &Path, entry: Entry<'_>) -> Result<Project, Error> {
    open_with(root, entry, Limits::default())
}

/// Opens the selected local project with custom limits.
///
/// # Errors
///
/// See [`open`].
pub fn open_with(root: &Path, entry: Entry<'_>, limits: Limits) -> Result<Project, Error> {
    let mut reader = Reader::new(root, limits)?;
    let Selected { report, model, .. } = reader.select(entry)?;
    Ok(Project {
        report,
        model,
        content_key: reader.content_key()?,
    })
}

pub(crate) struct Document {
    pub(crate) path: Text,
    pub(crate) json: Json,
}

pub(crate) struct Selected {
    pub(crate) report: Text,
    pub(crate) model: ModelBinding,
    pub(crate) shortcut: Option<Document>,
    pub(crate) pointer: Document,
    pub(crate) version: Document,
    pub(crate) definition: Document,
}

#[derive(Clone, Copy)]
pub(crate) enum DirectoryParts {
    FixedNames,
    Shortcuts,
    Containers,
    Bookmarks,
}

#[derive(Default)]
pub(crate) struct Directory {
    names: Index<()>,
    rejected: Index<RejectedName>,
}

impl Directory {
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Text, &())> {
        self.names.iter()
    }
}

struct RejectedName {
    shortcut: bool,
    container: bool,
    bookmark: bool,
}

impl RejectedName {
    fn new(name: &[u8], container: bool) -> Self {
        Self {
            shortcut: name.ends_with(b".pbip"),
            container,
            bookmark: name.ends_with(b".bookmark.json"),
        }
    }
}

pub(crate) struct Reader<'a> {
    root: &'a Path,
    limits: Limits,
    pub(crate) budget: Budget,
    entries: Cell<u64>,
    parts: Cell<u64>,
    bytes: Cell<u64>,
    directories: Index<Rc<Directory>>,
    digests: Index<[u8; 32]>,
    pub(crate) definition: Option<Index<Buffer>>,
    pub(crate) definition_changed: bool,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(root: &'a Path, limits: Limits) -> Result<Self, Error> {
        let budget = Budget::new(limits);
        budget.step(1)?;
        let meta = fs::symlink_metadata(root).map_err(|_| Reason::Unavailable)?;
        if linked(&meta) {
            return Err(Reason::UnsafePath.into());
        }
        if !meta.is_dir() {
            return Err(Reason::Layout.into());
        }
        Ok(Self {
            root,
            limits,
            budget,
            entries: Cell::new(0),
            parts: Cell::new(0),
            bytes: Cell::new(0),
            directories: Index::default(),
            digests: Index::default(),
            definition: None,
            definition_changed: false,
        })
    }

    pub(crate) fn select(&mut self, entry: Entry<'_>) -> Result<Selected, Error> {
        let (report, shortcut) = match entry {
            Entry::Project => {
                let mut selected = None;
                let names = self.names("", DirectoryParts::Shortcuts)?;
                for name in self.budget.visits(names.iter()) {
                    let (name, ()) = name?;
                    if name.ends_with(".pbip") && selected.replace(name).is_some() {
                        return Err(Reason::Layout.into());
                    }
                }
                self.shortcut(selected.ok_or(Reason::Unavailable)?.as_str())?
            }
            Entry::Shortcut(path) => self.shortcut(path)?,
            Entry::Report(path) => {
                if basename(path) != "definition.pbir" {
                    return Err(Reason::Layout.into());
                }
                let normalized = self.resolve("", path)?;
                (self.budget.text(parent(&normalized))?, None)
            }
        };
        if !basename(&report).ends_with(".Report") {
            return Err(Reason::Layout.into());
        }
        let legacy = self.child(&report, "report.json")?;
        if self.meta(&legacy)?.is_some() {
            let enhanced = self.child(&report, "definition")?;
            let reason = if self.meta(&enhanced)?.is_some() {
                Reason::Layout
            } else {
                Reason::Legacy
            };
            return Err(self.part_error(&legacy, reason, At::START, ""));
        }

        let pbir = self.child(&report, "definition.pbir")?;
        let (model, pointer) = self.report_pointer(&pbir, &report)?;
        let version = self.child(&report, "definition/version.json")?;
        let version = self.read_pinned(version, VERSION, Some("2.0.0"))?;
        let root = self.child(&report, "definition/report.json")?;
        let definition = self.read_pinned(root, REPORT, None)?;
        Ok(Selected {
            report,
            model,
            shortcut,
            pointer,
            version,
            definition,
        })
    }

    fn shortcut(&mut self, path: &str) -> Result<(Text, Option<Document>), Error> {
        if !path.ends_with(".pbip") {
            return Err(Reason::Layout.into());
        }
        let path = self.resolve("", path)?;
        let bytes = self.read_part(&path, false)?;
        let read = || {
            let json = json::read(&bytes, &self.budget, self.limits, false)?;
            self.pin(&json, PBIP, Some("1.0"))?;
            if let Some(settings) = json
                .get(&self.budget, "settings")?
                .filter(|value| value.present())
                && let Some(auto) = settings.get(&self.budget, "enableAutoRecovery")?
            {
                auto.bool()
                    .map_err(|e| e.at_path("/settings/enableAutoRecovery"))?;
            }
            let target = json
                .required(&self.budget, "artifacts")?
                .len_is_one()?
                .required(&self.budget, "report")?
                .required(&self.budget, "path")?
                .text()
                .cloned()
                .map_err(|f| f.at_path("/artifacts/report/path"))?;
            Ok((target, json))
        };
        let (target, json) = read().map_err(|f| self.json_error(&path, f))?;
        let report = self.resolve(parent(&path), &target).map_err(|reason| {
            self.part_error(&path, reason, At::START, "/artifacts/report/path")
        })?;
        Ok((report, Some(Document { path, json })))
    }

    fn report_pointer(
        &mut self,
        path: &Text,
        report: &str,
    ) -> Result<(ModelBinding, Document), Error> {
        let bytes = self.read_bytes(path)?;
        let json = json::read(&bytes, &self.budget, self.limits, true)
            .map_err(|f| self.json_error(path, f))?;
        let binding = || {
            self.pin(&json, PBIR, Some("4.0"))?;
            let reference = json.required(&self.budget, "datasetReference")?;
            let local = reference
                .get(&self.budget, "byPath")?
                .filter(|value| value.present());
            let remote = reference
                .get(&self.budget, "byConnection")?
                .filter(|value| value.present());
            match (local, remote) {
                (Some(value), None) => value.required(&self.budget, "path")?.text().map(Some),
                (None, Some(value)) => {
                    let string = value.required(&self.budget, "connectionString")?;
                    if matches!(string.value, Value::RedactedString) {
                        Ok(None)
                    } else {
                        Err(string.invalid())
                    }
                }
                _ => Err(reference.invalid()),
            }
        };
        let Some(binding) = binding().map_err(|f| {
            self.json_error(
                path,
                if f.path.is_empty() {
                    f.at_path("/datasetReference")
                } else {
                    f
                },
            )
        })?
        else {
            self.record(path, b"external-model")?;
            return Ok((
                ModelBinding::External {
                    code: codes::EXTERNAL_MODEL,
                },
                Document {
                    path: path.clone(),
                    json,
                },
            ));
        };

        let model = self
            .resolve(report, binding)
            .map_err(|e| self.part_error(path, e, At::START, "/datasetReference/byPath/path"))?;
        if !basename(&model).ends_with(".SemanticModel") {
            return Err(self.part_error(
                path,
                Reason::Layout,
                At::START,
                "/datasetReference/byPath/path",
            ));
        }
        let present = match self.meta(&model)? {
            None => false,
            Some(meta) if meta.is_dir() => true,
            Some(_) => {
                return Err(self.part_error(
                    path,
                    Reason::Layout,
                    At::START,
                    "/datasetReference/byPath/path",
                ));
            }
        };
        self.record(path, &bytes)?;
        Ok((
            ModelBinding::Local {
                path: model,
                present,
            },
            Document {
                path: path.clone(),
                json,
            },
        ))
    }

    pub(crate) fn read_pinned(
        &mut self,
        path: Text,
        schema: &[&str],
        payload: Option<&str>,
    ) -> Result<Document, Error> {
        let part = self.read_json_part(path)?;
        self.pin(&part.json, schema, payload)
            .map_err(|f| self.json_error(&part.path, f))?;
        Ok(part)
    }

    pub(crate) fn read_visual_pinned(
        &mut self,
        path: Text,
        schema: &[&str],
        unpublished: &str,
    ) -> Result<(Document, Option<At>), Error> {
        let part = self.read_json_part(path)?;
        let label = self
            .pin_member(&part.json, "$schema", "/$schema", schema, Some(unpublished))
            .map_err(|f| self.json_error(&part.path, f))?;
        Ok((part, label))
    }

    pub(crate) fn read_theme(&mut self, path: Text) -> Result<Document, Error> {
        self.read_json_part(path)
    }

    fn read_json_part(&mut self, path: Text) -> Result<Document, Error> {
        let bytes = self.read_bytes(&path)?;
        self.record(&path, &bytes)?;
        let json = json::read(&bytes, &self.budget, self.limits, false)
            .map_err(|f| self.json_error(&path, f))?;
        Ok(Document { path, json })
    }

    pub(crate) const fn limits(&self) -> Limits {
        self.limits
    }

    fn pin(&self, json: &Json, schema: &[&str], payload: Option<&str>) -> Result<(), Failure> {
        self.pin_member(json, "$schema", "/$schema", schema, None)?;
        if let Some(payload) = payload {
            self.pin_member(json, "version", "/version", &[payload], None)?;
        }
        Ok(())
    }

    fn pin_member(
        &self,
        json: &Json,
        key: &str,
        path: &'static str,
        accepted: &[&str],
        unpublished: Option<&str>,
    ) -> Result<Option<At>, Failure> {
        let check = || {
            let value = json.required(&self.budget, key)?;
            let text = value.text()?;
            let is = |expected: &str| -> Result<bool, Failure> {
                self.budget
                    .work(text.len().min(expected.len()))
                    .map_err(|limit| value.fail(limit.into()))?;
                Ok(text.as_str() == expected)
            };
            for expected in accepted {
                if is(expected)? {
                    return Ok(None);
                }
            }
            if let Some(expected) = unpublished
                && is(expected)?
            {
                return Ok(Some(value.at));
            }
            Err(value.fail(Reason::Version))
        };
        check().map_err(|f: Failure| f.at_path(path))
    }

    pub(crate) fn json_error(&self, path: &str, failure: Failure) -> Error {
        self.part_error(path, failure.reason, failure.at, failure.path)
    }

    pub(crate) fn part_error(
        &self,
        path: &str,
        reason: Reason,
        at: At,
        structural: &'static str,
    ) -> Error {
        let location = (|| {
            self.budget
                .location(&self.budget.document(path).ok()??, at, structural)
                .ok()
        })();
        Error::new(reason, location)
    }

    pub(crate) fn child(&self, base: &str, child: &str) -> Result<Text, Error> {
        self.resolve(base, child).map_err(Error::from)
    }

    fn resolve(&self, base: &str, target: &str) -> Result<Text, Reason> {
        self.check_path_bytes(target.len())?;
        self.budget.work(base.len().saturating_add(target.len()))?;
        let mut parts = List::default();
        for part in self
            .budget
            .visits(base.split('/').filter(|part| !part.is_empty()))
        {
            self.budget.list_push(&mut parts, part?)?;
        }
        let mut prior = false;
        for part in self.budget.visits(target.split('/')) {
            let part = part?;
            if part == ".." && !prior && !parts.is_empty() {
                parts.pop();
            } else {
                if !portable(part) {
                    return Err(Reason::UnsafePath);
                }
                prior = true;
                if parts.len() as u64 >= self.limits.max_path_depth {
                    return Err(Limit {
                        bound: Bound::PathDepth,
                        max: self.limits.max_path_depth,
                    }
                    .into());
                }
                self.budget.list_push(&mut parts, part)?;
            }
        }
        if parts.is_empty() {
            return Err(Reason::UnsafePath);
        }
        let len = parts.iter().map(|part| part.len()).sum::<usize>() + parts.len() - 1;
        self.check_path_bytes(len)?;
        self.budget.joined(&parts).map_err(Reason::from)
    }

    fn check_path_bytes(&self, bytes: usize) -> Result<(), Limit> {
        let max = self.limits.max_path_bytes;
        if bytes as u64 > max {
            return Err(Limit {
                bound: Bound::PathBytes,
                max,
            });
        }
        Ok(())
    }

    #[allow(
        clippy::disallowed_types,
        reason = "project-relative path expansion pays for its buffer"
    )]
    fn host(&self, relative: &str) -> Result<std::path::PathBuf, Limit> {
        self.budget.reserve(
            (self.root.as_os_str().len().saturating_add(relative.len()) as u64)
                .saturating_mul(4)
                .saturating_add(32),
        )?;
        self.budget.work(relative.len())?;
        Ok(self.root.join(relative))
    }

    pub(crate) fn meta(&mut self, relative: &str) -> Result<Option<Metadata>, Error> {
        let Some(host) = self.selected_host(relative)? else {
            return Ok(None);
        };
        self.checked_meta(relative, &host)
    }

    /// Checks exact component names and parent types without opening siblings.
    #[allow(
        clippy::disallowed_types,
        reason = "one charged path buffer, grown below by bounded components"
    )]
    fn selected_host(&mut self, relative: &str) -> Result<Option<std::path::PathBuf>, Error> {
        let mut host = self.host("")?;
        let mut dir = "";
        let mut names = relative
            .split('/')
            .filter(|part| !part.is_empty())
            .peekable();
        while let Some(name) = names.next() {
            self.budget.step(1)?;
            let end = dir.len() + usize::from(!dir.is_empty()) + name.len();
            let part = relative.get(..end).ok_or(Reason::UnsafePath)?;
            let listing = self.list_directory(dir, &host)?;
            if listing.names.get(&self.budget, name)?.is_none() {
                if listing.rejected.get(&self.budget, part)?.is_some() {
                    return Err(self.part_error(part, Reason::UnsafePath, At::START, ""));
                }
                return Ok(None);
            }
            self.budget.reserve(name.len() as u64 * 4 + 8)?;
            host.push(name);
            if names.peek().is_none() {
                return Ok(Some(host));
            }
            if !self
                .checked_meta(relative, &host)?
                .is_some_and(|meta| meta.is_dir())
            {
                return Ok(None);
            }
            dir = part;
        }
        Ok(None)
    }

    fn checked_meta(&self, relative: &str, host: &Path) -> Result<Option<Metadata>, Error> {
        match fs::symlink_metadata(host) {
            Ok(meta) if !linked(&meta) && (meta.is_file() || meta.is_dir()) => Ok(Some(meta)),
            Ok(_) => Err(self.part_error(relative, Reason::UnsafePath, At::START, "")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(self.part_error(relative, Reason::Unavailable, At::START, "")),
        }
    }

    pub(crate) fn names(
        &mut self,
        relative: &str,
        parts: DirectoryParts,
    ) -> Result<Rc<Directory>, Error> {
        let directory = if let Some(directory) = self.directories.get(&self.budget, relative)? {
            Rc::clone(directory)
        } else {
            if !relative.is_empty() {
                match self.meta(relative)? {
                    Some(meta) if meta.is_dir() => {}
                    None => {
                        self.budget.reserve(96)?;
                        return Ok(Rc::default());
                    }
                    _ => return Err(self.part_error(relative, Reason::Invalid, At::START, "")),
                }
            }
            self.list_directory(relative, &self.host(relative)?)?
        };
        if !matches!(parts, DirectoryParts::FixedNames) {
            for entry in self.budget.visits(directory.rejected.iter()) {
                let (path, name) = entry?;
                let selected = match parts {
                    DirectoryParts::Shortcuts => name.shortcut,
                    DirectoryParts::Containers => name.container,
                    DirectoryParts::Bookmarks => name.bookmark,
                    DirectoryParts::FixedNames => false,
                };
                if selected {
                    return Err(self.part_error(path, Reason::UnsafePath, At::START, ""));
                }
            }
        }
        Ok(directory)
    }

    pub(crate) fn rejected_paths(
        &self,
        mut visit: impl FnMut(&Text) -> Result<(), Error>,
    ) -> Result<(), Error> {
        for directory in self.budget.visits(self.directories.iter()) {
            let (_, directory) = directory?;
            for result in self.budget.visits(directory.rejected.iter()) {
                visit(result?.0)?;
            }
        }
        Ok(())
    }

    fn list_directory(&mut self, relative: &str, host: &Path) -> Result<Rc<Directory>, Error> {
        if let Some(directory) = self.directories.get(&self.budget, relative)? {
            return Ok(Rc::clone(directory));
        }
        let mut listing = Directory::default();
        let mut folded = Index::<Option<Text>>::default();
        let unavailable = || self.part_error(relative, Reason::Unavailable, At::START, "");
        let directory = fs::read_dir(host).map_err(|_| unavailable())?;
        for entry in self.budget.visits(directory) {
            self.bump(&self.entries, Bound::Entries, self.limits.max_entries)?;
            // `file_name()` may allocate for the OS name. Charge before taking it.
            self.budget.reserve(1024)?;
            let file = entry?.map_err(|_| unavailable())?;
            let name = file.file_name();
            let encoded = name.as_encoded_bytes();
            self.budget.work(encoded.len())?;
            let Some(name) = name.to_str().filter(|name| portable(name)) else {
                let label = self.budget.rejected_name(encoded)?;
                let container = file.file_type().map_or(true, selected_container);
                let path = self.listed_path(relative, label)?;
                listing.rejected.insert(
                    &self.budget,
                    path,
                    RejectedName::new(encoded, container),
                )?;
                continue;
            };
            let key = self.budget.folded_name(name)?;
            let exact = self.budget.text(name)?;
            if let Some(previous) = folded.get(&self.budget, &key)?.cloned() {
                if let Some(previous) = previous {
                    let path = self.listed_path(relative, previous.clone())?;
                    let container = fs::symlink_metadata(self.host(&path)?)
                        .map_or(true, |meta| selected_container(meta.file_type()));
                    listing.rejected.insert(
                        &self.budget,
                        path,
                        RejectedName::new(previous.as_bytes(), container),
                    )?;
                    folded.insert(&self.budget, key, None)?;
                }
                let path = self.listed_path(relative, exact)?;
                let container = file.file_type().map_or(true, selected_container);
                listing.rejected.insert(
                    &self.budget,
                    path,
                    RejectedName::new(encoded, container),
                )?;
            } else {
                folded.insert(&self.budget, key, Some(exact))?;
            }
        }
        for entry in self.budget.visits(folded.iter()) {
            let (_, name) = entry?;
            if let Some(name) = name {
                listing.names.insert(&self.budget, name.clone(), ())?;
            }
        }
        self.budget.reserve(96)?;
        let directory = Rc::new(listing);
        self.directories.insert(
            &self.budget,
            self.budget.text(relative)?,
            Rc::clone(&directory),
        )?;
        Ok(directory)
    }

    fn listed_path(&self, relative: &str, label: Text) -> Result<Text, Limit> {
        if relative.is_empty() {
            Ok(label)
        } else {
            self.budget.joined(&[relative, &label])
        }
    }

    fn bump(&self, counter: &Cell<u64>, bound: Bound, max: u64) -> Result<(), Limit> {
        let count = counter.get();
        if count >= max {
            return Err(Limit { bound, max });
        }
        counter.set(count + 1);
        Ok(())
    }

    fn byte_room(&self, buffered: usize) -> (u64, u64) {
        (
            self.limits.max_part_bytes.saturating_sub(buffered as u64),
            self.limits.max_total_bytes.saturating_sub(self.bytes.get()),
        )
    }

    fn charge_bytes(&self, n: u64, part_left: u64, total_left: u64) -> Result<(), Limit> {
        self.bytes.set(self.bytes.get().saturating_add(n));
        if n > total_left {
            return Err(Limit {
                bound: Bound::TotalBytes,
                max: self.limits.max_total_bytes,
            });
        }
        if n > part_left {
            return Err(Limit {
                bound: Bound::PartBytes,
                max: self.limits.max_part_bytes,
            });
        }
        Ok(())
    }

    pub(crate) fn read_bytes(&mut self, path: &str) -> Result<Buffer, Error> {
        self.read_part(path, true)
    }

    fn read_part(&mut self, path: &str, include_in_definition: bool) -> Result<Buffer, Error> {
        let host = self.selected_host(path)?;
        let fail = |reason| self.part_error(path, reason, At::START, "");
        let host = host.ok_or_else(|| fail(Reason::Unavailable))?;
        let inspected = self
            .checked_meta(path, &host)?
            .filter(Metadata::is_file)
            .ok_or_else(|| fail(Reason::Unavailable))?;
        #[cfg(not(unix))]
        let _ = inspected;
        self.bump(&self.parts, Bound::Parts, self.limits.max_parts)
            .map_err(|limit| fail(limit.into()))?;
        let mut file = open_selected_file(&host).map_err(fail)?;
        let opened = file.metadata().map_err(|_| fail(Reason::UnsafePath))?;
        if linked(&opened) || !opened.is_file() {
            return Err(fail(Reason::UnsafePath));
        }
        self.budget.step(1)?;
        #[cfg(unix)]
        if !opened_matches(&inspected, &opened)
            || !self
                .checked_meta(path, &host)?
                .is_some_and(|current| opened_matches(&current, &opened))
        {
            return Err(fail(Reason::UnsafePath));
        }
        let mut bytes = Buffer::default();
        let mut chunk = [0; 8192];
        loop {
            let (part_left, total_left) = self.byte_room(bytes.len());
            let len =
                (part_left.min(total_left).saturating_add(1)).min(chunk.len() as u64) as usize;
            self.budget.step(1)?;
            self.budget.work(len)?;
            let n = match file.read(&mut chunk[..len]) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(fail(Reason::Unavailable)),
            };
            self.charge_bytes(n as u64, part_left, total_left)
                .map_err(|limit| fail(limit.into()))?;
            bytes.append(&self.budget, &chunk[..n])?;
        }
        // The shortcut selects the definition but is not part of the selected report/model.
        if let Some(definition) = &mut self.definition
            && include_in_definition
        {
            let mut original = Buffer::default();
            original.append(&self.budget, &bytes)?;
            self.definition_changed |= definition
                .insert(&self.budget, self.budget.text(path)?, original)?
                .is_some_and(|earlier| earlier != bytes);
        }
        Ok(bytes)
    }

    pub(crate) fn record(&mut self, path: &Text, bytes: &[u8]) -> Result<[u8; 32], Error> {
        self.budget.work(bytes.len())?;
        let digest = Sha256::digest(bytes).into();
        self.digests.insert(&self.budget, path.clone(), digest)?;
        Ok(digest)
    }

    pub(crate) fn content_key(&self) -> Result<ContentKey, Error> {
        let mut key = Sha256::new();
        key.update(b"rfm/pbir/report-parts/v1\0");
        for entry in self.budget.visits(self.digests.iter()) {
            let (path, digest) = entry?;
            self.budget.work(path.len() + digest.len())?;
            key.update((path.len() as u64).to_be_bytes());
            key.update(path.as_bytes());
            key.update(digest);
        }
        Ok(ContentKey(key.finalize().into()))
    }
}

#[cfg(unix)]
fn open_selected_file(host: &Path) -> Result<File, Reason> {
    File::open(host).map_err(open_error)
}

#[cfg(any(unix, windows))]
fn open_error(_: io::Error) -> Reason {
    Reason::Unavailable
}

#[cfg(unix)]
fn opened_matches(checked: &Metadata, opened: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    checked.is_file()
        && opened.is_file()
        && checked.ino() != 0
        && (checked.dev(), checked.ino()) == (opened.dev(), opened.ino())
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum FirstHandleAction {
    RefuseLink,
    RefuseNonFile,
    Read,
    Reopen,
}

#[cfg(any(windows, test))]
fn first_handle_action(
    is_link: bool,
    is_file: bool,
    has_reparse_attribute: bool,
) -> FirstHandleAction {
    if is_link {
        FirstHandleAction::RefuseLink
    } else if !is_file {
        FirstHandleAction::RefuseNonFile
    } else if has_reparse_attribute {
        FirstHandleAction::Reopen
    } else {
        FirstHandleAction::Read
    }
}

#[cfg(windows)]
fn open_selected_file(host: &Path) -> Result<File, Reason> {
    use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let inspected = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(host)
        .map_err(open_error)?;
    let metadata = inspected.metadata().map_err(|_| Reason::UnsafePath)?;
    match first_handle_action(
        linked(&metadata),
        metadata.is_file(),
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0,
    ) {
        FirstHandleAction::RefuseLink | FirstHandleAction::RefuseNonFile => Err(Reason::UnsafePath),
        FirstHandleAction::Read => Ok(inspected),
        // Let the filesystem filter supply the file contents, assuming the input does not change.
        FirstHandleAction::Reopen => File::open(host).map_err(open_error),
    }
}

#[cfg(not(any(unix, windows)))]
fn open_selected_file(_host: &Path) -> Result<File, Reason> {
    Err(Reason::UnsafePath)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn basename(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn portable(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("").trim_end();
    !["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|word| stem.eq_ignore_ascii_case(word))
        && !stem.get(..3).is_some_and(|p| {
            (p.eq_ignore_ascii_case("COM") || p.eq_ignore_ascii_case("LPT"))
                && matches!(
                    stem.get(3..),
                    Some(
                        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                )
        })
}

fn linked(meta: &Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn selected_container(ty: fs::FileType) -> bool {
    ty.is_dir() || ty.is_symlink()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn checked_handle_must_belong_to_the_selected_file() {
        use rfm_testkit::powerbi::{REPORT, Tree, VERSION};

        let tree = Tree::project();
        let checked = fs::symlink_metadata(tree.root().join(REPORT)).unwrap();
        let selected = File::open(tree.root().join(REPORT)).unwrap();
        let other = File::open(tree.root().join(VERSION)).unwrap();

        assert!(opened_matches(&checked, &selected.metadata().unwrap()));
        assert!(
            !opened_matches(&checked, &other.metadata().unwrap()),
            "a different regular file must not match the checked path"
        );
    }

    #[test]
    fn chooses_what_to_do_with_the_first_handle() {
        use FirstHandleAction::{Read, RefuseLink, RefuseNonFile, Reopen};

        for (is_link, is_file, has_reparse_attribute, expected) in [
            (false, false, false, RefuseNonFile),
            (false, false, true, RefuseNonFile),
            (false, true, false, Read),
            (false, true, true, Reopen),
            (true, false, false, RefuseLink),
            (true, false, true, RefuseLink),
            (true, true, false, RefuseLink),
            (true, true, true, RefuseLink),
        ] {
            assert_eq!(
                first_handle_action(is_link, is_file, has_reparse_attribute),
                expected,
                "is_link={is_link}, is_file={is_file}, has_reparse_attribute={has_reparse_attribute}"
            );
        }
    }

    #[test]
    fn refuses_reserved_device_names_with_or_without_an_extension() {
        for stem in [
            "CON", "PrN", "AUX", "Nul", "CONIN$", "CONOUT$", "com1", "LpT9", "COM¹", "LPT²",
        ] {
            assert!(!portable(stem), "{stem}");
            assert!(!portable(&format!("{stem}.json")), "{stem}.json");
        }
    }

    #[test]
    fn refuses_ambiguous_components_without_rejecting_ordinary_names() {
        for name in ["page.", "page ", "page:stream", r"folder\page"] {
            assert!(!portable(name), "{name}");
        }
        for name in ["Résumé.json", "page name.json", "COM10.json", "page.COM¹"] {
            assert!(portable(name), "{name}");
        }
    }

    #[test]
    fn splits_normalized_part_paths_at_the_last_separator() {
        for (path, directory, file) in [
            ("Example.pbip", "", "Example.pbip"),
            (
                "Example.Report/definition/report.json",
                "Example.Report/definition",
                "report.json",
            ),
        ] {
            assert_eq!(parent(path), directory);
            assert_eq!(basename(path), file);
        }
    }

    #[test]
    fn content_key_is_independent_of_the_order_parts_are_recorded() {
        let parts = [
            ("Example.Report/definition/z.json", b"null".as_slice()),
            ("Example.Report/definition/a.json", b"{}".as_slice()),
        ];
        let key = |order: [usize; 2]| -> Result<ContentKey, Error> {
            let mut reader = Reader::new(Path::new("."), Limits::default())?;
            for index in order {
                let (name, bytes) = parts[index];
                reader.record(&reader.budget.text(name)?, bytes)?;
            }
            reader.content_key()
        };
        assert_eq!(key([0, 1]).unwrap(), key([1, 0]).unwrap());
    }

    #[test]
    fn project_path_limits_accept_the_default_and_refuse_one_more() {
        let limits = Limits::default();
        let reader = Reader::new(Path::new("."), limits).unwrap();
        let long = "x".repeat(limits.max_path_bytes as usize);
        assert_eq!(reader.resolve("", &long).unwrap().as_str(), long);
        assert_eq!(
            reader.resolve("", &format!("{long}x")),
            Err(Reason::Limit(Limit {
                bound: Bound::PathBytes,
                max: limits.max_path_bytes,
            }))
        );
        let deep = format!("{}x", "x/".repeat(limits.max_path_depth as usize - 1));
        assert_eq!(reader.resolve("", &deep).unwrap().as_str(), deep);
        assert_eq!(
            reader.resolve("", &format!("{deep}/x")),
            Err(Reason::Limit(Limit {
                bound: Bound::PathDepth,
                max: limits.max_path_depth,
            }))
        );
    }

    #[test]
    fn entries_and_parts_accept_the_default_and_refuse_the_next() {
        let limits = Limits::default();
        let reader = Reader::new(Path::new("."), limits).unwrap();
        for (counter, bound, max) in [
            (&reader.entries, Bound::Entries, limits.max_entries),
            (&reader.parts, Bound::Parts, limits.max_parts),
        ] {
            counter.set(max - 1);
            assert_eq!(reader.bump(counter, bound, max), Ok(()));
            assert_eq!(reader.bump(counter, bound, max), Err(Limit { bound, max }));
        }
    }

    #[test]
    fn part_and_project_byte_limits_accept_the_default_and_refuse_one_more() {
        let limits = Limits::default();
        let reader = Reader::new(Path::new("."), limits).unwrap();
        let read_byte = |buffered| {
            let (part_left, total_left) = reader.byte_room(buffered);
            reader.charge_bytes(1, part_left, total_left)
        };
        let max = limits.max_part_bytes;
        assert_eq!(read_byte(max as usize - 1), Ok(()));
        assert_eq!(
            read_byte(max as usize),
            Err(Limit {
                bound: Bound::PartBytes,
                max,
            })
        );
        let max = limits.max_total_bytes;
        reader.bytes.set(max - 1);
        assert_eq!(read_byte(0), Ok(()));
        assert_eq!(
            read_byte(0),
            Err(Limit {
                bound: Bound::TotalBytes,
                max,
            })
        );
    }
}
