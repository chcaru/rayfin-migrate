//! Access tokens.
//!
//! The client asks a [`TokenProvider`] for a bearer token per [`Audience`] before every request,
//! so a provider can cache and refresh as it sees fit. Tokens are wrapped in [`AccessToken`],
//! whose `Debug` output is redacted; no code in this crate prints or logs one.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::Error;

/// The resource a token is issued for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Audience {
    /// The Fabric REST API (`https://api.fabric.microsoft.com`).
    Fabric,
    /// OneLake through its ADLS Gen2-compatible endpoint (`https://storage.azure.com`).
    Storage,
    /// The Power BI REST API (`https://analysis.windows.net/powerbi/api`).
    PowerBi,
}

impl Audience {
    /// The resource identifier to request a token for.
    #[must_use]
    pub fn resource(self) -> &'static str {
        match self {
            Self::Fabric => "https://api.fabric.microsoft.com",
            Self::Storage => "https://storage.azure.com",
            Self::PowerBi => "https://analysis.windows.net/powerbi/api",
        }
    }

    /// The environment variable [`EnvTokenProvider`] reads for this audience.
    #[must_use]
    pub fn env_var(self) -> &'static str {
        match self {
            Self::Fabric => "RFM_FABRIC_TOKEN",
            Self::Storage => "RFM_ONELAKE_TOKEN",
            Self::PowerBi => "RFM_POWERBI_TOKEN",
        }
    }
}

/// A bearer token. Its `Debug` output never shows the value.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(String);

impl AccessToken {
    /// Wraps a token value.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The token value, for the `Authorization` header only.
    #[must_use]
    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

/// Supplies bearer tokens.
pub trait TokenProvider: Send + Sync {
    /// A currently valid token for `audience`.
    ///
    /// # Errors
    ///
    /// [`Error::Token`] when no token can be obtained.
    fn token(&self, audience: Audience) -> Result<AccessToken, Error>;
}

pub(crate) mod readiness;

type Lookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Reads tokens from environment variables ([`Audience::env_var`]), for CI.
pub struct EnvTokenProvider {
    lookup: Lookup,
}

impl EnvTokenProvider {
    /// Reads the process environment.
    #[must_use]
    pub fn new() -> Self {
        Self::with_lookup(|name| std::env::var(name).ok())
    }

    /// Reads variables through `lookup` instead of the process environment.
    #[must_use]
    pub fn with_lookup(lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        Self {
            lookup: Box::new(lookup),
        }
    }

    /// Whether the variable for the Fabric audience is set, which is how callers decide to use
    /// this provider rather than the Azure CLI.
    #[must_use]
    pub fn is_configured(&self) -> bool {
        (self.lookup)(Audience::Fabric.env_var()).is_some_and(|v| !v.trim().is_empty())
    }
}

impl Default for EnvTokenProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for EnvTokenProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EnvTokenProvider")
    }
}

impl TokenProvider for EnvTokenProvider {
    fn token(&self, audience: Audience) -> Result<AccessToken, Error> {
        match (self.lookup)(audience.env_var()) {
            Some(value) if !value.trim().is_empty() => Ok(AccessToken::new(value.trim())),
            _ => Err(Error::Token {
                audience: audience.resource().to_owned(),
                message: format!("the environment variable {} is not set", audience.env_var()),
            }),
        }
    }
}

/// How the Azure CLI is invoked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AzureCliCommand {
    /// Run the CLI's bundled Python directly (`python.exe -IBm azure.cli ...`). Used on Windows,
    /// where `az` is a batch file and would otherwise be run through `cmd.exe`.
    BundledPython(PathBuf),
    /// Run the `az` executable.
    Executable(PathBuf),
}

impl AzureCliCommand {
    /// Finds the Azure CLI on `PATH`.
    ///
    /// # Errors
    ///
    /// [`Error::Token`] when `az` is not on `PATH`.
    pub fn locate() -> Result<Self, Error> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        Self::locate_in(&path, cfg!(windows))
    }

    /// Finds the Azure CLI on the given `PATH` value. With `windows`, `az.cmd` is looked for and
    /// the bundled `python.exe` one directory up from it is preferred.
    ///
    /// # Errors
    ///
    /// [`Error::Token`] when `az` is not found.
    pub fn locate_in(path: &OsString, windows: bool) -> Result<Self, Error> {
        for dir in std::env::split_paths(path) {
            if windows {
                let az = dir.join("az.cmd");
                if az.is_file() {
                    if let Some(python) = bundled_python(&az) {
                        return Ok(Self::BundledPython(python));
                    }
                    return Ok(Self::Executable(az));
                }
            } else {
                let az = dir.join("az");
                if az.is_file() {
                    return Ok(Self::Executable(az));
                }
            }
        }
        Err(Error::Token {
            audience: "any".to_owned(),
            message: "the Azure CLI (az) is not on PATH".to_owned(),
        })
    }

    fn command(&self) -> Command {
        match self {
            Self::BundledPython(python) => {
                let mut command = Command::new(python);
                command.args(["-IBm", "azure.cli"]);
                command
            }
            Self::Executable(az) => Command::new(az),
        }
    }
}

/// `<CLI2>\wbin\az.cmd` comes with `<CLI2>\python.exe`.
fn bundled_python(az_cmd: &Path) -> Option<PathBuf> {
    let python = az_cmd.parent()?.parent()?.join("python.exe");
    python.is_file().then_some(python)
}

/// Gets tokens from the signed-in Azure CLI (`az account get-access-token`), caching each until
/// five minutes before it expires.
#[derive(Debug)]
pub struct AzureCliTokenProvider {
    command: AzureCliCommand,
    cache: Mutex<BTreeMap<Audience, (AccessToken, SystemTime)>>,
}

/// Tokens are refreshed this long before they expire.
const REFRESH_MARGIN: Duration = Duration::from_secs(300);

impl AzureCliTokenProvider {
    /// Locates the Azure CLI on `PATH`.
    ///
    /// # Errors
    ///
    /// [`Error::Token`] when `az` is not on `PATH`.
    pub fn new() -> Result<Self, Error> {
        Ok(Self::with_command(AzureCliCommand::locate()?))
    }

    /// Uses the given command.
    #[must_use]
    pub fn with_command(command: AzureCliCommand) -> Self {
        Self {
            command,
            cache: Mutex::new(BTreeMap::new()),
        }
    }

    fn fetch(&self, audience: Audience) -> Result<(AccessToken, SystemTime), Error> {
        let error = |message: String| Error::Token {
            audience: audience.resource().to_owned(),
            message,
        };
        let output = self
            .command
            .command()
            .args([
                "account",
                "get-access-token",
                "--resource",
                audience.resource(),
                "--output",
                "json",
            ])
            .output()
            .map_err(|e| error(format!("cannot run the Azure CLI: {e}")))?;
        if !output.status.success() {
            // stderr carries the CLI's explanation (for example "run az login"), never a token.
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(error(format!(
                "the Azure CLI failed ({}): {}",
                output.status,
                stderr.trim()
            )));
        }
        parse_cli_token(&output.stdout).map_err(error)
    }
}

impl TokenProvider for AzureCliTokenProvider {
    fn token(&self, audience: Audience) -> Result<AccessToken, Error> {
        self.token_until(audience).map(|(token, _)| token)
    }
}

/// The audiences a run uses, in the order a handoff lists them.
const AUDIENCES: [Audience; 3] = [Audience::Fabric, Audience::Storage, Audience::PowerBi];

/// Tokens handed from one process to another (a batch to its runs), with their expiries.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Handoff {
    tokens: Vec<Handed>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Handed {
    /// [`Audience::resource`].
    resource: String,
    token: String,
    /// Seconds since the Unix epoch.
    expires_on: u64,
}

impl AzureCliTokenProvider {
    /// A token and its expiry, from the cache while it is more than five minutes from expiring.
    fn token_until(&self, audience: Audience) -> Result<(AccessToken, SystemTime), Error> {
        let now = SystemTime::now();
        if let Ok(cache) = self.cache.lock()
            && let Some((token, expires)) = cache.get(&audience)
            && now + REFRESH_MARGIN < *expires
        {
            return Ok((token.clone(), *expires));
        }
        let (token, expires) = self.fetch(audience)?;
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(audience, (token.clone(), expires));
        }
        Ok((token, expires))
    }

    /// Every audience's token with its expiry, as a document for [`Self::accept_handoff`] in
    /// another process: a batch fetches each token once and hands it to its runs (each `az` call
    /// costs a process 3 to 15 s). The text holds tokens: write it only to a child's stdin.
    ///
    /// # Errors
    ///
    /// [`Error::Token`] when a token cannot be obtained.
    pub fn handoff(&self) -> Result<String, Error> {
        let mut tokens = Vec::new();
        for audience in AUDIENCES {
            let (token, expires) = self.token_until(audience)?;
            tokens.push(Handed {
                resource: audience.resource().to_owned(),
                token: token.secret().to_owned(),
                expires_on: expires
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
            });
        }
        serde_json::to_string(&Handoff { tokens }).map_err(|e| Error::Token {
            audience: "any".to_owned(),
            message: format!("cannot write the handoff: {e}"),
        })
    }

    /// Takes the tokens of a [`Self::handoff`] into the cache: each is used until five minutes
    /// before it expires, then the Azure CLI is asked as usual. Returns how many were taken.
    ///
    /// # Errors
    ///
    /// [`Error::Token`] when the text is not a handoff (the message never quotes it).
    pub fn accept_handoff(&self, text: &str) -> Result<usize, Error> {
        let handoff: Handoff = serde_json::from_str(text).map_err(|_| Error::Token {
            audience: "any".to_owned(),
            message: "the handed tokens are not a handoff document".to_owned(),
        })?;
        let mut taken = 0;
        if let Ok(mut cache) = self.cache.lock() {
            for handed in handoff.tokens {
                let Some(audience) = AUDIENCES
                    .into_iter()
                    .find(|a| a.resource() == handed.resource)
                else {
                    continue;
                };
                if handed.token.trim().is_empty() {
                    continue;
                }
                let expires = UNIX_EPOCH + Duration::from_secs(handed.expires_on);
                cache.insert(audience, (AccessToken::new(handed.token.trim()), expires));
                taken += 1;
            }
        }
        Ok(taken)
    }
}

/// Parses the JSON printed by `az account get-access-token --output json`. Error messages never
/// include the output, since it holds the token.
fn parse_cli_token(stdout: &[u8]) -> Result<(AccessToken, SystemTime), String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CliToken {
        access_token: String,
        #[serde(default, rename = "expires_on")]
        expires_on: Option<serde_json::Value>,
    }
    let parsed: CliToken = serde_json::from_slice(stdout)
        .map_err(|_| "the Azure CLI printed something other than a token object".to_owned())?;
    if parsed.access_token.trim().is_empty() {
        return Err("the Azure CLI returned an empty token".to_owned());
    }
    let seconds = match parsed.expires_on {
        Some(serde_json::Value::Number(n)) => n.as_u64(),
        Some(serde_json::Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    };
    // Without an expiry the token is used for this call only.
    let expires = seconds.map_or(UNIX_EPOCH, |s| UNIX_EPOCH + Duration::from_secs(s));
    Ok((AccessToken::new(parsed.access_token.trim()), expires))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_debug_is_redacted() {
        let token = AccessToken::new("secret-value");
        assert_eq!(format!("{token:?}"), "AccessToken(<redacted>)");
        assert_eq!(token.secret(), "secret-value");
    }

    #[test]
    fn env_provider_reads_one_variable_per_audience() {
        let provider = EnvTokenProvider::with_lookup(|name| match name {
            "RFM_FABRIC_TOKEN" => Some(" f \n".to_owned()),
            "RFM_ONELAKE_TOKEN" => Some(String::new()),
            _ => None,
        });
        assert!(provider.is_configured());
        assert_eq!(provider.token(Audience::Fabric).unwrap().secret(), "f");
        let error = provider.token(Audience::Storage).unwrap_err();
        assert!(error.to_string().contains("RFM_ONELAKE_TOKEN"), "{error}");
        assert!(provider.token(Audience::PowerBi).is_err());
    }

    #[test]
    fn cli_output_is_parsed_without_echoing_it() {
        let (token, expires) = parse_cli_token(
            br#"{"accessToken":"abc","expires_on":1700000000,"tokenType":"Bearer"}"#,
        )
        .unwrap();
        assert_eq!(token.secret(), "abc");
        assert_eq!(expires, UNIX_EPOCH + Duration::from_secs(1_700_000_000));

        let (_, expires) = parse_cli_token(br#"{"accessToken":"abc","expires_on":"5"}"#).unwrap();
        assert_eq!(expires, UNIX_EPOCH + Duration::from_secs(5));

        let error = parse_cli_token(br#"{"token":"leaked-secret"}"#).unwrap_err();
        assert!(!error.contains("leaked-secret"));
        assert!(parse_cli_token(br#"{"accessToken":"  "}"#).is_err());
    }

    #[test]
    fn locates_the_bundled_python_on_windows_layouts() {
        let root = tempfile::tempdir().unwrap();
        let wbin = root.path().join("CLI2").join("wbin");
        std::fs::create_dir_all(&wbin).unwrap();
        std::fs::write(wbin.join("az.cmd"), b"").unwrap();
        let path = std::env::join_paths([root.path().join("empty"), wbin.clone()]).unwrap();

        assert_eq!(
            AzureCliCommand::locate_in(&path, true).unwrap(),
            AzureCliCommand::Executable(wbin.join("az.cmd"))
        );
        let python = root.path().join("CLI2").join("python.exe");
        std::fs::write(&python, b"").unwrap();
        assert_eq!(
            AzureCliCommand::locate_in(&path, true).unwrap(),
            AzureCliCommand::BundledPython(python)
        );

        let unix = root.path().join("bin");
        std::fs::create_dir_all(&unix).unwrap();
        std::fs::write(unix.join("az"), b"").unwrap();
        let path = std::env::join_paths([unix.clone()]).unwrap();
        assert_eq!(
            AzureCliCommand::locate_in(&path, false).unwrap(),
            AzureCliCommand::Executable(unix.join("az"))
        );
        assert!(AzureCliCommand::locate_in(&OsString::new(), false).is_err());
    }

    #[test]
    fn handed_tokens_are_used_until_near_expiry_then_the_cli_is_asked() {
        // A CLI that cannot run: every fetch fails, so a token comes from the handoff or not at
        // all.
        let missing = || {
            AzureCliTokenProvider::with_command(AzureCliCommand::Executable(PathBuf::from(
                "no-such-az-here",
            )))
        };
        let in_an_hour = SystemTime::now() + Duration::from_secs(3_600);
        let in_a_minute = SystemTime::now() + Duration::from_secs(60);
        let batch = missing();
        if let Ok(mut cache) = batch.cache.lock() {
            cache.insert(Audience::Fabric, (AccessToken::new("f"), in_an_hour));
            cache.insert(Audience::Storage, (AccessToken::new("s"), in_an_hour));
            cache.insert(Audience::PowerBi, (AccessToken::new("p"), in_a_minute));
        }
        assert!(
            batch.handoff().is_err(),
            "a token about to expire is fetched again, not handed on"
        );
        if let Ok(mut cache) = batch.cache.lock() {
            cache.insert(Audience::PowerBi, (AccessToken::new("p"), in_an_hour));
        }
        let text = batch.handoff().unwrap();

        let run = missing();
        assert_eq!(run.accept_handoff(&text).unwrap(), 3);
        assert_eq!(run.token(Audience::Fabric).unwrap().secret(), "f");
        assert_eq!(run.token(Audience::PowerBi).unwrap().secret(), "p");

        let late = missing();
        let stale = text.replace(
            &in_an_hour
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                .to_string(),
            &in_a_minute
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                .to_string(),
        );
        late.accept_handoff(&stale).unwrap();
        assert!(late.token(Audience::Fabric).is_err(), "the CLI is asked");

        let error = missing().accept_handoff("leaked-secret").unwrap_err();
        assert!(!format!("{error}").contains("leaked-secret"));
    }
}
