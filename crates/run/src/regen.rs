//! Regeneration: merging the tool's new output for an app with the app as it stands on `main`.
//!
//! Three trees, each holding an app's files at its root: the *baseline* (the tool's untouched
//! output the last time, recorded in the catalog entry on `main`), the app on `main` (with any
//! hand edits) and the new output. `git merge-tree` merges them three ways: lines nobody changed
//! since the baseline take the new output, hand edits the tool did not touch are kept, and where
//! both changed the same lines the file is left with conflict markers and reported. The
//! `migration/` directory belongs to the tool and always takes the new output; the accepted
//! deviations (`accepted-deviations.yaml`) belong to people and always keep `main`'s copy.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_ir::gates::{ConflictKind, MergeConflict};

use crate::git::{EMPTY_TREE, Git, is_text};
use crate::land::CONFLICTS_FILE;
use crate::{Error, accepted, fleet, util};

/// The app's directory that belongs to the tool: always the new output, never merged.
pub const TOOL_DIR: &str = "migration";

/// The label of the app on `main` in conflict markers.
pub const MAIN_LABEL: &str = "rayfin-migrate/main";
/// The label of the baseline in conflict markers.
pub const BASELINE_LABEL: &str = "rayfin-migrate/baseline";
/// The label of the new output in conflict markers.
pub const GENERATED_LABEL: &str = "rayfin-migrate/generated";

/// The result of a merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    /// The merged app's tree, `migration/` from the new output.
    pub tree: String,
    /// The conflicts, by path.
    pub conflicts: Vec<MergeConflict>,
}

/// Merges `edited` (the app on `main`) and `generated` (the new output) from `base` (the
/// baseline; `None` for an empty base, a two-way merge). All three are app trees.
pub fn merge(
    git: &Git,
    base: Option<&str>,
    edited: &str,
    generated: &str,
) -> Result<Merged, Error> {
    let own = |tree: &str| -> Result<String, Error> {
        git.without(&git.without(tree, TOOL_DIR)?, accepted::FILE)
    };
    let merged = merge_trees(
        git,
        &own(base.unwrap_or(EMPTY_TREE))?,
        &own(edited)?,
        &own(generated)?,
    )?;
    let tree = git.graft(&merged.tree, generated, TOOL_DIR)?;
    // The accepted deviations belong to the people who wrote them: always main's.
    let tree = git.graft(&tree, edited, accepted::FILE)?;
    Ok(Merged {
        tree,
        conflicts: merged.conflicts,
    })
}

/// Merges the trees `edited` and `generated` from `base`, three ways, file by file: the merge of
/// [`merge`] without a directory set apart (the fleet's shared files, see [`crate::upgrade`]).
/// Conflicted files hold conflict markers; a file one side deleted and the other changed is
/// kept, between markers.
pub fn merge_trees(git: &Git, base: &str, edited: &str, generated: &str) -> Result<Merged, Error> {
    let trees = [
        (BASELINE_LABEL, base.to_owned()),
        (MAIN_LABEL, edited.to_owned()),
        (GENERATED_LABEL, generated.to_owned()),
    ];
    // Temporary references, so that conflict markers carry readable labels.
    let refs = Refs {
        git,
        names: Vec::new(),
    };
    let mut refs = refs;
    for (label, tree) in &trees {
        let commit = git.wrap(tree, label)?;
        let name = format!("refs/{label}");
        git.run(&["update-ref", &name, &commit])?;
        refs.names.push(name);
    }
    let base_arg = format!("--merge-base={BASELINE_LABEL}");
    let args = [
        "-c",
        "merge.conflictStyle=diff3",
        "merge-tree",
        "--write-tree",
        "-z",
        "--messages",
        &base_arg,
        MAIN_LABEL,
        GENERATED_LABEL,
    ];
    let output = git.output(&args, None, &[])?;
    drop(refs);
    let clean = match output.status.code() {
        Some(0) => true,
        Some(1) => false,
        _ => {
            return Err(Error::Step(format!(
                "git merge-tree failed ({}):\n{}",
                output.status,
                crate::util::tail(&output, 30)
            )));
        }
    };
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let parsed = parse(&text, clean)?;
    let mut tree = parsed.tree.clone();
    let mut conflicts = Vec::new();
    let mut edits = Vec::new();
    for (path, stages) in &parsed.stages {
        let stages: Vec<u8> = stages.iter().copied().collect();
        let blob = |tree: &str| git.blob(&format!("{tree}:{path}"));
        let kind = match stages.as_slice() {
            [1, 2, 3] | [2, 3] => {
                let bytes = blob(&tree)?;
                if is_text(&bytes) && has_markers(&bytes) {
                    if stages.len() == 3 {
                        ConflictKind::Content
                    } else {
                        ConflictKind::AddAdd
                    }
                } else {
                    ConflictKind::Binary
                }
            }
            [1, 2] => {
                let bytes = blob(&tree)?;
                if is_text(&bytes) {
                    let wrapped = wrap(&bytes, true);
                    edits.push((path.clone(), Some(git.write_blob(&wrapped)?)));
                }
                ConflictKind::ModifyDelete
            }
            [1, 3] => {
                let bytes = blob(&tree)?;
                if is_text(&bytes) {
                    let wrapped = wrap(&bytes, false);
                    edits.push((path.clone(), Some(git.write_blob(&wrapped)?)));
                }
                ConflictKind::DeleteModify
            }
            _ => ConflictKind::Other,
        };
        conflicts.push(MergeConflict {
            path: path.clone(),
            kind,
        });
    }
    for path in &parsed.other {
        if !parsed.stages.contains_key(path) {
            conflicts.push(MergeConflict {
                path: path.clone(),
                kind: ConflictKind::Other,
            });
        }
    }
    conflicts.sort_by(|a, b| a.path.cmp(&b.path));
    tree = git.edit_tree(&tree, &edits)?;
    Ok(Merged { tree, conflicts })
}

/// Deletes the temporary references however the merge ends.
struct Refs<'a> {
    git: &'a Git,
    names: Vec<String>,
}

impl Drop for Refs<'_> {
    fn drop(&mut self) {
        for name in &self.names {
            let _ = self.git.delete_ref(name);
        }
    }
}

/// Whether text holds a conflict marker at the start of a line.
pub fn has_markers(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .any(|line| line.starts_with("<<<<<<< ") || line.starts_with(">>>>>>> "))
}

/// The files of the fleet at `root` that hold unresolved conflicts: in its shared files (outside
/// `apps/`, `packages/kit` and dependencies), `.rayfin-migrate/conflicts.json` or a conflict
/// marker line, which a template upgrade leaves; in the named apps (every app when none is named),
/// `migration/conflicts.json` or a conflict marker line, which a regeneration leaves. Relative
/// paths.
pub fn unresolved(root: &Path, apps: &[String]) -> Result<Vec<String>, Error> {
    let mut found = unresolved_shared(root)?;
    found.extend(unresolved_apps(root, apps)?);
    Ok(found)
}

/// The shared files of the fleet at `root` that hold unresolved conflicts of a template upgrade.
pub fn unresolved_shared(root: &Path) -> Result<Vec<String>, Error> {
    let keep = |path: &str, dir: bool| {
        let name = path.rsplit('/').next().unwrap_or(path);
        if dir {
            return !matches!(path, "apps" | "packages/kit" | ".git")
                && !matches!(
                    name,
                    "node_modules" | "dist" | "dist-fixture" | "coverage" | ".vite" | ".temp"
                );
        }
        true
    };
    let mut found = Vec::new();
    for file in util::files(root, &keep)? {
        let bytes = util::read(&util::join(root, &file))?;
        if file == fleet::SHARED_CONFLICTS_FILE || (is_text(&bytes) && has_markers(&bytes)) {
            found.push(file);
        }
    }
    Ok(found)
}

fn unresolved_apps(root: &Path, apps: &[String]) -> Result<Vec<String>, Error> {
    let apps_dir = root.join("apps");
    let apps: Vec<String> = if apps.is_empty() {
        match std::fs::read_dir(&apps_dir) {
            Ok(entries) => {
                let mut names: Vec<String> = entries
                    .filter_map(Result::ok)
                    .filter(|e| e.path().is_dir())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                names
            }
            Err(_) => Vec::new(),
        }
    } else {
        apps.to_vec()
    };
    let mut found = Vec::new();
    for app in apps {
        let dir = apps_dir.join(&app);
        if !dir.is_dir() {
            continue;
        }
        for file in util::files(&dir, &fleet::is_app_source)? {
            let bytes = util::read(&util::join(&dir, &file))?;
            if file == CONFLICTS_FILE || (is_text(&bytes) && has_markers(&bytes)) {
                found.push(format!("apps/{app}/{file}"));
            }
        }
    }
    Ok(found)
}

/// A file one side deleted and the other changed, between conflict markers: `kept_by_main`
/// when `main` changed it and the tool no longer generates it.
fn wrap(bytes: &[u8], kept_by_main: bool) -> Vec<u8> {
    let mut content = bytes.to_vec();
    if !content.is_empty() && !content.ends_with(b"\n") {
        content.push(b'\n');
    }
    let mut out = Vec::new();
    if kept_by_main {
        out.extend_from_slice(format!("<<<<<<< {MAIN_LABEL} (edited by hand)\n").as_bytes());
        out.extend_from_slice(&content);
        out.extend_from_slice(
            format!("=======\n>>>>>>> {GENERATED_LABEL} (no longer generated)\n").as_bytes(),
        );
    } else {
        out.extend_from_slice(
            format!("<<<<<<< {MAIN_LABEL} (deleted by hand)\n=======\n").as_bytes(),
        );
        out.extend_from_slice(&content);
        out.extend_from_slice(format!(">>>>>>> {GENERATED_LABEL} (changed)\n").as_bytes());
    }
    out
}

struct Parsed {
    tree: String,
    stages: BTreeMap<String, BTreeSet<u8>>,
    /// Paths named by conflict messages.
    other: BTreeSet<String>,
}

/// Parses `git merge-tree --write-tree -z --messages` output.
fn parse(text: &str, clean: bool) -> Result<Parsed, Error> {
    let tokens: Vec<&str> = text.split('\0').collect();
    let tree = tokens
        .first()
        .filter(|t| t.len() >= 40)
        .ok_or_else(|| Error::Step(format!("unexpected git merge-tree output: {text:?}")))?
        .to_string();
    let mut at = 1;
    let mut stages: BTreeMap<String, BTreeSet<u8>> = BTreeMap::new();
    if !clean {
        while let Some(token) = tokens.get(at).filter(|t| !t.is_empty()) {
            at += 1;
            let Some((meta, path)) = token.split_once('\t') else {
                continue;
            };
            let stage = meta
                .rsplit(' ')
                .next()
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(0);
            stages.entry(path.to_owned()).or_default().insert(stage);
        }
    }
    while tokens.get(at).is_some_and(|t| t.is_empty()) {
        at += 1;
    }
    let mut other = BTreeSet::new();
    while let Some(count) = tokens.get(at).and_then(|t| t.parse::<usize>().ok()) {
        let paths = tokens.get(at + 1..at + 1 + count).unwrap_or_default();
        let kind = tokens.get(at + 1 + count).copied().unwrap_or_default();
        if kind.starts_with("CONFLICT") {
            other.extend(paths.iter().map(|p| (*p).to_owned()));
        }
        at += count + 3;
    }
    Ok(Parsed {
        tree,
        stages,
        other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_conflicted_output() {
        let tree = "t".repeat(40);
        let text = [
            tree.as_str(),
            "100644 a 1\ta.txt",
            "100644 b 2\ta.txt",
            "100644 c 3\ta.txt",
            "100644 d 2\tdel.txt",
            "100644 e 1\tdel.txt",
            "",
            "1",
            "a.txt",
            "Auto-merging",
            "Auto-merging a.txt\n",
            "1",
            "a.txt",
            "CONFLICT (contents)",
            "CONFLICT (content): Merge conflict in a.txt\n",
            "",
        ]
        .join("\0");
        let parsed = parse(&text, false).unwrap();
        assert_eq!(parsed.stages["a.txt"].len(), 3);
        assert_eq!(
            parsed.stages["del.txt"].iter().copied().collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(parsed.other.contains("a.txt"));
        let clean = parse(&format!("{tree}\0\0"), true).unwrap();
        assert!(clean.stages.is_empty());
    }

    #[test]
    fn wraps_deleted_files_in_markers() {
        let text = String::from_utf8(wrap(b"kept", true)).unwrap();
        assert!(text.starts_with("<<<<<<< rayfin-migrate/main"));
        assert!(text.contains("kept\n=======\n>>>>>>> "));
        assert!(has_markers(text.as_bytes()));
        assert!(!has_markers(b"a <<<<<<< b\n"));
    }
}
