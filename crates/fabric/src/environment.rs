//! The developer environment a program finds the workspace and its tokens in, shared by the
//! command-line tool and `cargo xtask` so that both resolve them the same way.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{AzureCliTokenProvider, EnvTokenProvider, Error, TokenProvider};

/// The environment variable naming the workspace.
pub const WORKSPACE_VAR: &str = "RFM_FABRIC_WORKSPACE_ID";

/// The workspace id: `flag` when given, otherwise [`WORKSPACE_VAR`], otherwise the `workspaceId`
/// of `~/.rayfin-migrate/dev-environment.json`.
///
/// # Errors
///
/// [`Error::InvalidArgument`] when none of them names a workspace.
pub fn workspace_id(flag: Option<&str>) -> Result<String, Error> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    resolve(
        flag,
        std::env::var(WORKSPACE_VAR).ok().as_deref(),
        home.as_deref(),
    )
}

fn resolve(flag: Option<&str>, var: Option<&str>, home: Option<&Path>) -> Result<String, Error> {
    if let Some(id) = flag {
        return Ok(id.to_owned());
    }
    if let Some(id) = var.filter(|v| !v.trim().is_empty()) {
        return Ok(id.to_owned());
    }
    let home = home.ok_or_else(|| {
        Error::InvalidArgument(format!(
            "no workspace: pass --workspace or set {WORKSPACE_VAR}"
        ))
    })?;
    let path = home.join(".rayfin-migrate").join("dev-environment.json");
    let text = std::fs::read_to_string(&path).map_err(|_| {
        Error::InvalidArgument(format!(
            "no workspace: pass --workspace, set {WORKSPACE_VAR}, or create {}",
            path.display()
        ))
    })?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| Error::InvalidArgument(format!("{} is not JSON: {e}", path.display())))?;
    value["workspaceId"]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| Error::InvalidArgument(format!("{} has no workspaceId", path.display())))
}

/// Tokens from the environment when `RFM_FABRIC_TOKEN` is set, otherwise from the Azure CLI.
///
/// # Errors
///
/// [`Error::Token`] when the environment has no token and the Azure CLI cannot be found.
pub fn token_provider() -> Result<Arc<dyn TokenProvider>, Error> {
    token_provider_handed(None)
}

/// As [`token_provider`], the Azure CLI's cache first taking the tokens another process handed
/// over ([`AzureCliTokenProvider::handoff`]).
///
/// # Errors
///
/// [`Error::Token`] when the environment has no token and the Azure CLI cannot be found, or the
/// handoff cannot be read.
pub fn token_provider_handed(handoff: Option<&str>) -> Result<Arc<dyn TokenProvider>, Error> {
    let env = EnvTokenProvider::new();
    if env.is_configured() {
        return Ok(Arc::new(env));
    }
    let cli = AzureCliTokenProvider::new()?;
    if let Some(text) = handoff.filter(|t| !t.trim().is_empty()) {
        cli.accept_handoff(text)?;
    }
    Ok(Arc::new(cli))
}

/// The provider a batch fetches its runs' tokens with, once for all of them: `None` when the
/// environment carries tokens (the runs inherit them) or the Azure CLI cannot be found (each
/// run then says so itself).
#[must_use]
pub fn batch_token_provider() -> Option<AzureCliTokenProvider> {
    if EnvTokenProvider::new().is_configured() {
        return None;
    }
    AzureCliTokenProvider::new().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_then_the_variable_then_the_file_name_the_workspace() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(resolve(Some("f"), Some("v"), None).unwrap(), "f");
        assert_eq!(resolve(None, Some("v"), None).unwrap(), "v");
        assert!(resolve(None, Some(" "), None).is_err());
        assert!(resolve(None, None, Some(home.path())).is_err());
        let dir = home.path().join(".rayfin-migrate");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("dev-environment.json"), r#"{"workspaceId":"w"}"#).unwrap();
        assert_eq!(resolve(None, None, Some(home.path())).unwrap(), "w");
        std::fs::write(dir.join("dev-environment.json"), r#"{"workspaceId":""}"#).unwrap();
        assert!(resolve(None, None, Some(home.path())).is_err());
    }
}
