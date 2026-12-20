//! The apps a change to the component library affects (architecture, section 11): the selection
//! that re-gates exactly them.
//!
//! A library change is two builds of the kit, each a fleet revision's `packages/kit` (copy mode) or
//! a directory holding one (a package as published, unpacked). The change is read at the level
//! generated code relies on, the library's exports: an export is changed when the source modules
//! it is defined in, with everything they import inside the library, differ, or when it was added
//! or removed. Some changes reach every export: the package's manifest (its dependencies), and a
//! build (`dist`) that differs from the same sources (a toolchain change). An app is affected when
//! its code, generated or written by hand, imports a changed export; the catalog's record of the
//! components its worksheets use is reported beside it, as the reason a person reads.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_ir::catalog::{StoredEntry, parse_entry};
use serde::Serialize;

use crate::git::Git;
use crate::library::KIT;
use crate::{Error, util};

/// A build of the library, as files by path from the package root.
#[derive(Debug, Clone, Default)]
pub struct Kit {
    files: BTreeMap<String, Vec<u8>>,
}

impl Kit {
    /// The kit under `path` at `rev` of the repository `git`.
    ///
    /// # Errors
    ///
    /// [`Error::Usage`] when `rev` has no such directory; git errors.
    pub fn at(git: &Git, rev: &str, path: &str) -> Result<Self, Error> {
        let tree = git.tree_at(rev, path)?.ok_or_else(|| {
            Error::Usage(format!(
                "{rev} has no {path}: name a fleet revision in copy mode, or a directory holding \
                 the package"
            ))
        })?;
        let entries: Vec<_> = git
            .ls_tree(&tree, true)?
            .into_iter()
            .filter(|e| e.kind == "blob" && Self::keep(&e.name))
            .collect();
        let ids: Vec<String> = entries.iter().map(|e| e.oid.clone()).collect();
        let files = entries
            .into_iter()
            .map(|e| e.name)
            .zip(git.blobs(&ids)?)
            .collect();
        Ok(Self { files })
    }

    /// The kit in a directory (a package root: `package.json`, `src/`, `dist/`).
    ///
    /// # Errors
    ///
    /// [`Error::Usage`] when the directory holds no package; I/O errors.
    pub fn dir(dir: &Path) -> Result<Self, Error> {
        if !dir.join("package.json").is_file() {
            return Err(Error::Usage(format!(
                "{} holds no package.json: name a fleet revision or a package directory",
                dir.display()
            )));
        }
        let mut files = BTreeMap::new();
        for file in util::files(dir, &|path, is_dir| {
            if is_dir {
                path != "node_modules"
            } else {
                Self::keep(path)
            }
        })? {
            let bytes = crate::git::normalize(util::read(&util::join(dir, &file))?);
            files.insert(file, bytes);
        }
        Ok(Self { files })
    }

    fn keep(path: &str) -> bool {
        path == "package.json" || path.starts_with("src/") || path.starts_with("dist/")
    }

    fn manifest_without_version(&self) -> Option<serde_json::Value> {
        let mut manifest: serde_json::Value =
            serde_json::from_slice(self.files.get("package.json")?).ok()?;
        if let Some(object) = manifest.as_object_mut() {
            object.remove("version");
        }
        Some(manifest)
    }

    fn version(&self) -> Option<String> {
        let manifest: serde_json::Value =
            serde_json::from_slice(self.files.get("package.json")?).ok()?;
        manifest.get("version")?.as_str().map(str::to_owned)
    }

    fn part(&self, prefix: &str) -> BTreeMap<&str, &[u8]> {
        self.files
            .iter()
            .filter(|(path, _)| path.starts_with(prefix))
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
            .collect()
    }

    /// The source modules: `src/**/*.ts(x)`, without tests.
    fn modules(&self) -> BTreeMap<&str, &[u8]> {
        self.part("src/")
            .into_iter()
            .filter(|(path, _)| {
                (path.ends_with(".ts") || path.ends_with(".tsx"))
                    && !path.contains(".test.")
                    && !path.contains("/__tests__/")
                    && !path.contains("/__snapshots__/")
            })
            .collect()
    }

    /// Each export of `src/index.ts`, with the module it comes from.
    fn exports(&self) -> BTreeMap<String, String> {
        let Some(index) = self.files.get("src/index.ts") else {
            return BTreeMap::new();
        };
        let modules = self.modules();
        let mut out = BTreeMap::new();
        for (names, from) in reexports(&String::from_utf8_lossy(index)) {
            let Some(module) = resolve(&modules, "src/index.ts", &from) else {
                continue;
            };
            for name in names {
                out.insert(name, module.clone());
            }
        }
        out
    }

    /// A hash of each export's closure: its module and every module that one imports, inside the
    /// library, by path and content.
    fn closures(&self) -> BTreeMap<String, String> {
        let modules = self.modules();
        let imports: BTreeMap<&str, Vec<String>> = modules
            .iter()
            .map(|(path, bytes)| {
                let found = specifiers(&String::from_utf8_lossy(bytes))
                    .into_iter()
                    .filter_map(|s| resolve(&modules, path, &s))
                    .collect();
                (*path, found)
            })
            .collect();
        let mut out = BTreeMap::new();
        for (name, module) in self.exports() {
            let mut seen = BTreeSet::new();
            let mut stack = vec![module.clone()];
            while let Some(next) = stack.pop() {
                if seen.insert(next.clone())
                    && let Some(more) = imports.get(next.as_str())
                {
                    stack.extend(more.iter().cloned());
                }
            }
            let mut hasher = util::Hasher::new();
            for path in &seen {
                hasher.add(
                    path,
                    modules.get(path.as_str()).copied().unwrap_or_default(),
                );
            }
            out.insert(name, hasher.hex());
        }
        out
    }
}

/// `export { a, type B, c as d } from './x.js'` and `export * from './x.js'` statements: the names
/// exported (`*` for all of a module's) and the specifier.
fn reexports(text: &str) -> Vec<(Vec<String>, String)> {
    let mut out = Vec::new();
    for statement in text.split(';') {
        let statement = statement.trim();
        let Some(rest) = statement.strip_prefix("export") else {
            continue;
        };
        let Some((head, from)) = rest.rsplit_once("from") else {
            continue;
        };
        let Some(specifier) = quoted(from.trim()) else {
            continue;
        };
        let head = head.trim().trim_start_matches("type ").trim();
        let names = if let Some(inner) = head.strip_prefix('{').and_then(|h| h.strip_suffix('}')) {
            inner
                .split(',')
                .map(|n| n.trim().trim_start_matches("type ").trim())
                .filter(|n| !n.is_empty())
                .map(|n| n.rsplit_once(" as ").map_or(n, |(_, alias)| alias).trim())
                .map(str::to_owned)
                .collect()
        } else if head.starts_with('*') {
            vec![head.replace(' ', "")]
        } else {
            continue;
        };
        out.push((names, specifier));
    }
    out
}

/// The string a statement's tail starts with, quoted with `'` or `"`.
fn quoted(text: &str) -> Option<String> {
    let quote = text.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let rest = &text[1..];
    Some(rest[..rest.find(quote)?].to_owned())
}

/// Every module specifier of a source text: `from '…'`, `import '…'` and `import('…')`.
fn specifiers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for keyword in ["from", "import"] {
        let mut from = 0;
        while let Some(at) = text[from..].find(keyword) {
            let after = from + at + keyword.len();
            let before = text[..from + at].chars().next_back();
            let word_start = before.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'));
            let rest = text[after..].trim_start();
            let rest = rest.strip_prefix('(').map_or(rest, str::trim_start);
            if word_start && let Some(specifier) = quoted(rest) {
                out.push(specifier);
            }
            from = after;
        }
    }
    out
}

/// The module a relative specifier names from `importer`, when the library has it.
fn resolve(modules: &BTreeMap<&str, &[u8]>, importer: &str, specifier: &str) -> Option<String> {
    if !specifier.starts_with('.') {
        return None;
    }
    let mut parts: Vec<&str> = importer.split('/').collect();
    parts.pop();
    for part in specifier.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    let stem = joined
        .strip_suffix(".js")
        .or_else(|| joined.strip_suffix(".jsx"))
        .unwrap_or(&joined);
    [
        format!("{stem}.ts"),
        format!("{stem}.tsx"),
        format!("{stem}/index.ts"),
        format!("{stem}/index.tsx"),
    ]
    .into_iter()
    .find(|candidate| modules.contains_key(candidate.as_str()))
}

/// What changed between two builds of the library.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDiff {
    /// The version of each side, when its manifest says.
    pub versions: (Option<String>, Option<String>),
    /// The source modules that differ (added, removed or changed).
    pub modules: Vec<String>,
    /// The exports whose closure differs, or that one side lacks.
    pub exports: Vec<String>,
    /// Why every export is affected, when one is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub everything: Option<String>,
}

/// Compares two builds of the library.
pub fn diff(from: &Kit, to: &Kit) -> LibraryDiff {
    let (a, b) = (from.modules(), to.modules());
    let modules: Vec<String> = a
        .keys()
        .chain(b.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|path| a.get(*path) != b.get(*path))
        .map(|path| (*path).to_owned())
        .collect();
    let (ca, cb) = (from.closures(), to.closures());
    let exports = ca
        .keys()
        .chain(cb.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|name| ca.get(*name) != cb.get(*name))
        .cloned()
        .collect();
    let everything = if from.manifest_without_version() != to.manifest_without_version() {
        Some("the package's manifest changed (its dependencies or exports)".to_owned())
    } else if modules.is_empty() && from.part("dist/") != to.part("dist/") {
        Some("the build differs from the same sources (a toolchain change)".to_owned())
    } else {
        None
    };
    LibraryDiff {
        versions: (from.version(), to.version()),
        modules,
        exports,
        everything,
    }
}

/// An app's use of the library.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppUse {
    /// The app's slug.
    pub app: String,
    /// The changed exports it imports (`*` when it imports the whole namespace).
    pub uses: Vec<String>,
    /// The components the catalog records for its worksheets.
    pub components: Vec<String>,
    /// The workbook's content hash, from the catalog: what a batch manifest's workbook is matched
    /// on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
}

/// The apps a library change affects.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Affected {
    /// What changed.
    pub library: LibraryDiff,
    /// The revision the apps were read at.
    pub apps_at: String,
    /// The affected apps.
    pub apps: Vec<AppUse>,
    /// The apps the change does not reach.
    pub unaffected: Vec<String>,
}

/// The library names each app's code imports, at `rev` of the fleet: `*` for a namespace import.
///
/// # Errors
///
/// Git errors.
pub fn imports(git: &Git, rev: &str) -> Result<BTreeMap<String, BTreeSet<String>>, Error> {
    let mut out = BTreeMap::new();
    let Some(apps) = git.tree_at(rev, "apps")? else {
        return Ok(out);
    };
    for app in git.ls_tree(&apps, false)? {
        if app.kind != "tree" {
            continue;
        }
        let code: Vec<_> = git
            .ls_tree(&app.oid, true)?
            .into_iter()
            .filter(|e| {
                e.kind == "blob"
                    && (e.name.ends_with(".ts") || e.name.ends_with(".tsx"))
                    && !e.name.contains("node_modules/")
            })
            .collect();
        let ids: Vec<String> = code.iter().map(|e| e.oid.clone()).collect();
        let mut names = BTreeSet::new();
        for bytes in git.blobs(&ids)? {
            names.extend(kit_names(&String::from_utf8_lossy(&bytes)));
        }
        out.insert(app.name, names);
    }
    Ok(out)
}

/// The names a source text imports or re-exports from the library.
fn kit_names(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for statement in text.split(';') {
        let statement = statement.trim();
        let Some((head, from)) = statement.rsplit_once("from") else {
            continue;
        };
        if quoted(from.trim()).as_deref() != Some(KIT) {
            continue;
        }
        let Some(start) = statement
            .rfind("import")
            .or_else(|| statement.rfind("export"))
        else {
            continue;
        };
        let head = head[start.min(head.len())..]
            .trim_start_matches("import")
            .trim_start_matches("export")
            .trim()
            .trim_start_matches("type ")
            .trim();
        if head.starts_with('*') {
            out.insert("*".to_owned());
            continue;
        }
        let Some(inner) = head
            .find('{')
            .and_then(|open| head.rfind('}').map(|close| &head[open + 1..close]))
        else {
            continue;
        };
        for name in inner.split(',') {
            let name = name.trim().trim_start_matches("type ").trim();
            let name = name.split_once(" as ").map_or(name, |(n, _)| n).trim();
            if !name.is_empty() {
                out.insert(name.to_owned());
            }
        }
    }
    out
}

/// The apps of the fleet at `rev` that `library` affects.
///
/// # Errors
///
/// Git errors; a catalog entry that cannot be read.
pub fn affected(git: &Git, rev: &str, library: LibraryDiff) -> Result<Affected, Error> {
    let imports = imports(git, rev)?;
    let catalog = catalog(git, rev)?;
    let changed: BTreeSet<&str> = library.exports.iter().map(String::as_str).collect();
    let mut apps = Vec::new();
    let mut unaffected = Vec::new();
    for (app, names) in imports {
        let uses: Vec<String> = if library.everything.is_some() {
            names.iter().cloned().collect()
        } else if names.contains("*") {
            if changed.is_empty() {
                Vec::new()
            } else {
                vec!["*".to_owned()]
            }
        } else {
            names
                .iter()
                .filter(|n| changed.contains(n.as_str()))
                .cloned()
                .collect()
        };
        let reached = library.everything.is_some() || !uses.is_empty();
        if reached {
            let (components, content_sha256) = catalog.get(&app).cloned().unwrap_or_default();
            apps.push(AppUse {
                app,
                uses,
                components,
                content_sha256,
            });
        } else {
            unaffected.push(app);
        }
    }
    Ok(Affected {
        library,
        apps_at: git.resolve(rev)?.unwrap_or_else(|| rev.to_owned()),
        apps,
        unaffected,
    })
}

/// A catalog's facts by slug: the components its worksheets use, the workbook's content hash.
pub type CatalogFacts = BTreeMap<String, (Vec<String>, Option<String>)>;

/// Each catalog entry's worksheet components and workbook content hash, by slug, at `rev`.
///
/// # Errors
///
/// Git errors; an entry that cannot be read.
pub fn catalog(git: &Git, rev: &str) -> Result<CatalogFacts, Error> {
    let mut out = BTreeMap::new();
    let Some(tree) = git.tree_at(rev, "catalog")? else {
        return Ok(out);
    };
    let entries: Vec<_> = git
        .ls_tree(&tree, false)?
        .into_iter()
        .filter(|e| e.kind == "blob" && e.name.ends_with(".yaml"))
        .collect();
    let ids: Vec<String> = entries.iter().map(|e| e.oid.clone()).collect();
    for (file, bytes) in entries.iter().zip(git.blobs(&ids)?) {
        let text = String::from_utf8_lossy(&bytes);
        let stored = parse_entry(&text)
            .map_err(|e| Error::Step(format!("catalog/{} cannot be read: {e}", file.name)))?;
        let entry = StoredEntry::entry(&stored);
        let components: BTreeSet<String> = entry
            .fingerprints
            .worksheets
            .iter()
            .filter_map(|w| w.component.clone())
            .collect();
        let slug = file.name.trim_end_matches(".yaml").to_owned();
        out.insert(
            slug,
            (
                components.into_iter().collect(),
                entry.source.content_sha256.clone(),
            ),
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kit(files: &[(&str, &str)]) -> Kit {
        Kit {
            files: files
                .iter()
                .map(|(p, t)| ((*p).to_owned(), t.as_bytes().to_vec()))
                .collect(),
        }
    }

    const MANIFEST: (&str, &str) = ("package.json", r#"{"name":"k","version":"1.0.0"}"#);
    const INDEX: (&str, &str) = (
        "src/index.ts",
        "export { Chart, type ChartProps } from './grammar/Chart.js';\nexport {\n  Card,\n  type CardProps as Props,\n} from './Card.js';\n",
    );

    #[test]
    fn a_change_reaches_the_exports_that_import_it() {
        let before = kit(&[
            MANIFEST,
            INDEX,
            (
                "src/grammar/Chart.tsx",
                "import { probe } from '../probe.js';\nexport const Chart = 1;",
            ),
            (
                "src/Card.tsx",
                "import { Chart } from './grammar/Chart.js';\nexport const Card = 1;",
            ),
            ("src/probe.ts", "export const probe = 1;"),
            ("src/Card.test.tsx", "test"),
        ]);
        let card = kit(&[
            MANIFEST,
            INDEX,
            (
                "src/grammar/Chart.tsx",
                "import { probe } from '../probe.js';\nexport const Chart = 1;",
            ),
            (
                "src/Card.tsx",
                "import { Chart } from './grammar/Chart.js';\nexport const Card = 2;",
            ),
            ("src/probe.ts", "export const probe = 1;"),
            ("src/Card.test.tsx", "other test"),
        ]);
        let d = diff(&before, &card);
        assert_eq!(d.modules, ["src/Card.tsx"]);
        assert_eq!(d.exports, ["Card", "Props"]);
        assert_eq!(d.everything, None);

        let probe = kit(&[
            MANIFEST,
            INDEX,
            (
                "src/grammar/Chart.tsx",
                "import { probe } from '../probe.js';\nexport const Chart = 1;",
            ),
            (
                "src/Card.tsx",
                "import { Chart } from './grammar/Chart.js';\nexport const Card = 1;",
            ),
            ("src/probe.ts", "export const probe = 2;"),
        ]);
        assert_eq!(
            diff(&before, &probe).exports,
            ["Card", "Chart", "ChartProps", "Props"]
        );

        let deps = kit(&[
            (
                "package.json",
                r#"{"name":"k","version":"1.0.1","dependencies":{"vega":"6"}}"#,
            ),
            INDEX,
        ]);
        assert!(diff(&before, &deps).everything.is_some());
    }

    #[test]
    fn the_names_an_app_imports_from_the_library() {
        let text = "import { useMemo } from 'react';\nimport {\n  Chart,\n  Layer as L,\n  type ChartProps,\n} from '@rayfin-migrate/kit';\nimport type { Field } from \"@rayfin-migrate/kit\";\nexport { ValueCard } from '@rayfin-migrate/kit';\n";
        let names: Vec<String> = kit_names(text).into_iter().collect();
        assert_eq!(
            names,
            ["Chart", "ChartProps", "Field", "Layer", "ValueCard"]
        );
        assert_eq!(
            kit_names("import * as kit from '@rayfin-migrate/kit';")
                .into_iter()
                .collect::<Vec<_>>(),
            ["*"]
        );
    }
}
