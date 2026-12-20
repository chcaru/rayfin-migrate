//! The Node toolchain the app gates run: `node` and the `npm` that ships with it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Environment variable naming the `node` executable; `PATH` is searched when it is unset.
pub const NODE_ENV: &str = "RFM_NODE";

/// Node versions a generated app supports, as in the apps' `engines` field.
pub const SUPPORTED_NODE: &str = "^22.22.2 || ^24.15.0";

/// Why the toolchain is unusable.
#[derive(Debug, thiserror::Error)]
pub enum ToolchainError {
    /// No `node` executable was found.
    #[error("no `node` on PATH; install Node 24 or set {NODE_ENV} to the node executable")]
    NotFound,
    /// `node --version` failed.
    #[error("cannot run {path}: {message}")]
    Run {
        /// The executable.
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// The version is outside [`SUPPORTED_NODE`].
    #[error("{}", unsupported(path, version, *from_env))]
    Unsupported {
        /// The executable.
        path: PathBuf,
        /// Its version.
        version: String,
        /// It was named by [`NODE_ENV`], not found on `PATH`.
        from_env: bool,
    },
    /// npm's command line script is not next to `node`.
    #[error("no npm next to {0}: expected node_modules/npm/bin/npm-cli.js beside or below it")]
    NoNpm(PathBuf),
}

/// What [`ToolchainError::Unsupported`] says: which Node was found, how, and what to do.
fn unsupported(path: &Path, version: &str, from_env: bool) -> String {
    let path = path.display();
    if from_env {
        format!(
            "Node {version} at {path}, named by {NODE_ENV}, is not supported: generated apps need \
             {SUPPORTED_NODE}; set {NODE_ENV} to a supported node executable"
        )
    } else {
        format!(
            "Node {version} at {path}, the first `node` on PATH, is not supported: generated apps \
             need {SUPPORTED_NODE}; set {NODE_ENV} to a supported node executable (or put one \
             first on PATH)"
        )
    }
}

/// A usable `node` and its `npm`.
#[derive(Debug, Clone)]
pub struct NodeToolchain {
    /// The `node` executable.
    pub node: PathBuf,
    /// npm's command line script, run with `node` (no shell is involved).
    pub npm_cli: PathBuf,
    /// The Node version, without the leading `v`.
    pub version: String,
}

impl NodeToolchain {
    /// Finds `node` from [`NODE_ENV`] or `PATH` and checks its version.
    ///
    /// # Errors
    ///
    /// Returns an error when no node is found, it does not run, its version is unsupported or
    /// its npm is missing.
    pub fn find() -> Result<Self, ToolchainError> {
        let from_env = std::env::var_os(NODE_ENV);
        let node = match &from_env {
            Some(path) => PathBuf::from(path),
            None => on_path().ok_or(ToolchainError::NotFound)?,
        };
        let output = Command::new(&node)
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .map_err(|error| ToolchainError::Run {
                path: node.clone(),
                message: error.to_string(),
            })?;
        let version = String::from_utf8_lossy(&output.stdout)
            .trim()
            .trim_start_matches('v')
            .to_owned();
        if !supported(&version) {
            return Err(ToolchainError::Unsupported {
                path: node,
                version,
                from_env: from_env.is_some(),
            });
        }
        let npm_cli = npm_cli(&node).ok_or_else(|| ToolchainError::NoNpm(node.clone()))?;
        Ok(Self {
            node,
            npm_cli,
            version,
        })
    }

    /// A command running `npm` with the given arguments.
    #[must_use]
    pub fn npm(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.node);
        command.arg(&self.npm_cli).args(args);
        command
    }

    /// A command running a Node script.
    #[must_use]
    pub fn script(&self, script: &Path) -> Command {
        let mut command = Command::new(&self.node);
        command.arg(script);
        command
    }
}

/// Runs a command to completion with its output captured and colours off.
pub(crate) fn run_captured(mut command: Command) -> std::io::Result<Output> {
    command
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .env("RAYFIN_TELEMETRY_OPTOUT", "1")
        .stdin(Stdio::null())
        .output()
}

fn on_path() -> Option<PathBuf> {
    let name = if cfg!(windows) { "node.exe" } else { "node" };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn npm_cli(node: &Path) -> Option<PathBuf> {
    let dir = node.parent()?;
    [
        dir.join("node_modules/npm/bin/npm-cli.js"),
        dir.join("../lib/node_modules/npm/bin/npm-cli.js"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

/// Whether a version satisfies [`SUPPORTED_NODE`].
fn supported(version: &str) -> bool {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    let (Some(Some(major)), Some(Some(minor)), Some(Some(patch))) =
        (parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    match major {
        22 => (minor, patch) >= (22, 2),
        24 => minor >= 15,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{PathBuf, ToolchainError, supported};

    #[test]
    fn an_unsupported_node_says_where_it_came_from_and_names_the_variable() {
        let error = |from_env| {
            ToolchainError::Unsupported {
                path: PathBuf::from("node.exe"),
                version: "26.13.0".into(),
                from_env,
            }
            .to_string()
        };
        let on_path = error(false);
        assert!(on_path.contains("the first `node` on PATH"), "{on_path}");
        assert!(on_path.contains("set RFM_NODE"), "{on_path}");
        let named = error(true);
        assert!(named.contains("named by RFM_NODE"), "{named}");
        assert!(!named.contains("PATH"), "{named}");
    }

    #[test]
    fn versions_follow_the_engines_range() {
        for ok in ["22.22.2", "22.23.0", "24.15.0", "24.24.0"] {
            assert!(supported(ok), "{ok}");
        }
        for bad in ["22.22.1", "23.1.0", "24.14.9", "26.0.0", "", "24"] {
            assert!(!supported(bad), "{bad}");
        }
    }
}
