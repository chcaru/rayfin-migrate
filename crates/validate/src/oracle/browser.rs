//! Finding, launching and always cleaning up a headless Chromium-family browser.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rfm_ir::oracle::BrowserInfo;
use serde_json::json;

use super::OracleError;
use super::cdp::Cdp;

/// Environment variable that overrides browser discovery with the path (or the name, looked up
/// on `PATH`) of a Chromium-family browser: Edge, Chrome or Chromium.
pub const BROWSER_ENV: &str = "RFM_BROWSER";

/// Environment variable with extra command line flags for the browser, separated by
/// whitespace (for example `--no-sandbox` in a container running as root).
pub const BROWSER_ARGS_ENV: &str = "RFM_BROWSER_ARGS";

/// Prefix of the temporary profile directories, so leftovers are easy to spot.
pub const PROFILE_PREFIX: &str = "rfm-oracle-";

/// Prefix of the temporary profile directories this process creates: [`PROFILE_PREFIX`]
/// followed by the process id, so a leftover names the process that left it and a check for
/// leftovers can ignore the profiles of captures running in other processes.
#[must_use]
pub fn process_profile_prefix() -> String {
    format!("{PROFILE_PREFIX}{}-", std::process::id())
}

/// The operating system families whose install locations discovery knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    /// Windows.
    Windows,
    /// macOS.
    Mac,
    /// Linux and other Unix-likes.
    Linux,
}

impl Os {
    /// The family of the running system.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Linux
        }
    }
}

/// Finds a browser on this machine: the `RFM_BROWSER` override when set, otherwise the first
/// installed Edge, Chrome or Chromium in the usual locations.
///
/// # Errors
///
/// Returns [`OracleError::BrowserNotFound`] when the override does not exist or nothing is
/// installed in the searched locations.
pub fn find_browser() -> Result<PathBuf, OracleError> {
    discover(Os::current(), &|key| std::env::var_os(key), &|path| {
        path.is_file()
    })
}

/// Browser discovery with the environment and the file system injected, for tests.
pub(crate) fn discover(
    os: Os,
    env: &dyn Fn(&str) -> Option<OsString>,
    exists: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, OracleError> {
    if let Some(value) = env(BROWSER_ENV).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(&value);
        if path.components().count() > 1 || path.is_absolute() {
            if exists(&path) {
                return Ok(path);
            }
            return Err(OracleError::BrowserNotFound(format!(
                "{BROWSER_ENV} is set to `{}`, which does not exist",
                path.display()
            )));
        }
        let names = [value.clone(), with_exe(os, &value)];
        return path_search(env, os, &names, exists).ok_or_else(|| {
            OracleError::BrowserNotFound(format!(
                "{BROWSER_ENV} is set to `{}`, which is not on PATH",
                path.display()
            ))
        });
    }
    let candidates = candidates(os, env);
    if let Some(found) = candidates.iter().find(|path| exists(path)) {
        return Ok(found.clone());
    }
    let names: Vec<OsString> = LINUX_NAMES.iter().map(OsString::from).collect();
    if os == Os::Linux
        && let Some(found) = path_search(env, os, &names, exists)
    {
        return Ok(found);
    }
    Err(OracleError::BrowserNotFound(format!(
        "no Edge, Chrome or Chromium found (searched {} locations{}); set {BROWSER_ENV} to the browser's path",
        candidates.len(),
        if os == Os::Linux { " and PATH" } else { "" }
    )))
}

const LINUX_NAMES: [&str; 6] = [
    "microsoft-edge-stable",
    "microsoft-edge",
    "google-chrome-stable",
    "google-chrome",
    "chromium",
    "chromium-browser",
];

fn with_exe(os: Os, name: &OsString) -> OsString {
    let mut name = name.clone();
    if os == Os::Windows && Path::new(&name).extension().is_none() {
        name.push(".exe");
    }
    name
}

/// The fixed install locations to try, in preference order.
fn candidates(os: Os, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    match os {
        Os::Windows => {
            let bases: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
                .iter()
                .filter_map(|key| env(key))
                .map(PathBuf::from)
                .collect();
            for relative in [
                r"Microsoft\Edge\Application\msedge.exe",
                r"Google\Chrome\Application\chrome.exe",
                r"Chromium\Application\chrome.exe",
            ] {
                out.extend(bases.iter().map(|base| base.join(relative)));
            }
        }
        Os::Mac => {
            let mut roots = vec![PathBuf::from("/Applications")];
            if let Some(home) = env("HOME") {
                roots.push(PathBuf::from(home).join("Applications"));
            }
            for relative in [
                "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                "Google Chrome.app/Contents/MacOS/Google Chrome",
                "Chromium.app/Contents/MacOS/Chromium",
            ] {
                out.extend(roots.iter().map(|root| root.join(relative)));
            }
        }
        Os::Linux => {
            for name in LINUX_NAMES {
                for dir in ["/usr/bin", "/usr/local/bin", "/snap/bin"] {
                    out.push(Path::new(dir).join(name));
                }
            }
        }
    }
    out
}

fn path_search(
    env: &dyn Fn(&str) -> Option<OsString>,
    os: Os,
    names: &[OsString],
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let path = env("PATH")?;
    let separator = if os == Os::Windows { ';' } else { ':' };
    let path = path.to_string_lossy().into_owned();
    for dir in path.split(separator).filter(|dir| !dir.is_empty()) {
        for name in names {
            let candidate = Path::new(dir).join(name);
            if exists(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// How to launch the browser.
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// The browser executable; discovered with [`find_browser`] when absent.
    pub executable: Option<PathBuf>,
    /// How long the browser may take to open its DevTools endpoint.
    pub start_timeout: Duration,
    /// Extra command line flags.
    pub extra_args: Vec<String>,
    /// Whether the browser runs without a window (the default). A window is needed only when a
    /// person has to interact, for example to sign in.
    pub headless: bool,
    /// A profile directory to use and keep, for example one a person signed in with; a fresh
    /// temporary profile, deleted on drop, when absent.
    pub profile: Option<PathBuf>,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            executable: None,
            start_timeout: Duration::from_secs(30),
            extra_args: std::env::var(BROWSER_ARGS_ENV)
                .map(|args| args.split_whitespace().map(str::to_owned).collect())
                .unwrap_or_default(),
            headless: true,
            profile: None,
        }
    }
}

/// A running headless browser with a fresh temporary profile, connected over the DevTools
/// protocol.
///
/// Dropping it closes the browser, kills it if it does not exit in time, and deletes the
/// profile, also when the owning thread unwinds from a panic. It can be shared between threads
/// (each capture opens its own tab), so several captures may run against one browser.
///
/// On Windows the browser runs in a job object that ends its whole process tree when the job's
/// handle closes, so the browser goes with this process however it ends (Ctrl+C, a killed
/// process, an abort), not only when it is dropped. Elsewhere, a signal handler can call
/// [`stop_all_browsers`].
#[derive(Debug)]
pub struct Browser {
    cdp: Arc<Cdp>,
    info: BrowserInfo,
    child: Mutex<Option<Child>>,
    pid: Option<u32>,
    // Field order is drop order: whatever `drop` left of the process tree ends with the job,
    // before the profile is removed.
    _job: KillOnClose,
    profile: ProfileDir,
}

impl Browser {
    /// Launches a headless browser.
    ///
    /// # Errors
    ///
    /// Returns an error when no browser is found, the profile cannot be created, the browser
    /// does not start or does not open its DevTools endpoint in time.
    pub fn launch(options: &LaunchOptions) -> Result<Self, OracleError> {
        let executable = match &options.executable {
            Some(path) => path.clone(),
            None => find_browser()?,
        };
        let profile = match &options.profile {
            Some(dir) => {
                std::fs::create_dir_all(dir).map_err(OracleError::Profile)?;
                ProfileDir::kept(dir.clone())
            }
            None => ProfileDir::create()?,
        };
        let mut command = Command::new(&executable);
        if options.headless {
            command.arg("--headless=new");
        }
        command
            .arg("--remote-debugging-port=0")
            .arg("--remote-debugging-address=127.0.0.1")
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-extensions",
                "--disable-sync",
                "--disable-background-networking",
                "--disable-component-update",
                "--disable-default-apps",
                "--disable-features=Translate,MediaRouter,OptimizationHints",
                "--mute-audio",
                "--window-size=1700,1200",
            ])
            .args(&options.extra_args)
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The job exists before the process, so that a failed start below still ends the tree.
        let job = KillOnClose::new();
        let child = command
            .spawn()
            .map_err(|source| OracleError::BrowserLaunch {
                path: executable.clone(),
                source,
            })?;
        // Assigned right after the start: the browser's helpers, started later, inherit the job.
        job.assign(&child);
        // From here on the guard owns the process and the profile.
        let mut guard = LaunchGuard {
            child: Some(child),
            profile: Some(profile),
        };
        let endpoint = wait_for_endpoint(&mut guard, options.start_timeout)?;
        let cdp = Cdp::connect(&endpoint, Duration::from_secs(10))?;
        let version = cdp.call(
            None,
            "Browser.getVersion",
            json!({}),
            Duration::from_secs(10),
        )?;
        let info = browser_info(&version);
        let (child, profile) = guard.disarm();
        let pid = child.as_ref().map(Child::id);
        if let Some(pid) = pid {
            live().push(Live {
                pid,
                profile: profile.temporary().map(Path::to_owned),
            });
        }
        Ok(Self {
            cdp: Arc::new(cdp),
            info,
            child: Mutex::new(child),
            pid,
            _job: job,
            profile,
        })
    }

    /// The DevTools connection.
    pub(crate) fn cdp(&self) -> &Arc<Cdp> {
        &self.cdp
    }

    /// The browser's name and version.
    #[must_use]
    pub const fn info(&self) -> &BrowserInfo {
        &self.info
    }

    /// The temporary profile directory (deleted on drop).
    #[must_use]
    pub fn profile_dir(&self) -> &Path {
        self.profile.path()
    }

    /// The browser's process id.
    #[must_use]
    pub const fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Stops the browser's process tree now, from any thread, without waiting for it: every
    /// DevTools call pending or to come then fails on the closed connection. The rest of the
    /// cleanup (waiting for the process, removing the profile) is left to `drop`.
    pub(crate) fn terminate(&self) {
        if cfg!(windows)
            && let Some(pid) = self.pid
        {
            kill_tree(pid);
        }
        if let Some(child) = lock(&self.child).as_mut() {
            let _ = child.kill();
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // Elsewhere, ask politely first so the browser closes its renderers, then make sure. On
        // Windows a graceful close can make Edge relaunch itself (observed with a staged update
        // when the close comes soon after start), and the relaunched copy is not our child, so
        // the process tree is killed instead (see `stop_child`).
        if !cfg!(windows) {
            let _ = self
                .cdp
                .call(None, "Browser.close", json!({}), Duration::from_secs(3));
        }
        self.cdp.shutdown();
        if let Some(child) = lock(&self.child).take() {
            stop_child(child, Duration::from_secs(5));
        }
        if let Some(pid) = self.pid {
            live().retain(|entry| entry.pid != pid);
        }
        // The job and then `self.profile` are dropped after this, once the process is gone.
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A browser this process started and has not stopped yet.
struct Live {
    pid: u32,
    /// Its temporary profile (`None` for a profile the caller keeps).
    profile: Option<PathBuf>,
}

static LIVE: Mutex<Vec<Live>> = Mutex::new(Vec::new());

fn live() -> std::sync::MutexGuard<'static, Vec<Live>> {
    lock(&LIVE)
}

/// Stops every browser this process started and has not dropped yet, with its process tree,
/// and removes their temporary profiles. For a handler of Ctrl+C or of a termination signal,
/// which ends the process without running the browsers' own cleanup.
pub fn stop_all_browsers() {
    let stopped = std::mem::take(&mut *live());
    for entry in &stopped {
        kill_tree(entry.pid);
    }
    for entry in stopped {
        if let Some(profile) = entry.profile {
            remove_profile(&profile, 12);
        }
    }
}

/// A Windows job object that ends every process in it when its handle closes: when it is
/// dropped, or when this process ends in any way. Best effort: when the job cannot be created
/// or the process cannot join it (an enclosing job that forbids it), the browser is still
/// stopped on every path that runs code. Nothing elsewhere.
struct KillOnClose {
    #[cfg(windows)]
    job: Option<win32job::Job>,
}

impl std::fmt::Debug for KillOnClose {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KillOnClose")
    }
}

#[cfg(windows)]
impl KillOnClose {
    fn new() -> Self {
        let mut limits = win32job::ExtendedLimitInfo::new();
        limits.limit_kill_on_job_close();
        Self {
            job: win32job::Job::create_with_limit_info(&limits).ok(),
        }
    }

    fn assign(&self, child: &Child) {
        use std::os::windows::io::AsRawHandle as _;
        if let Some(job) = &self.job {
            // The handle stays owned by `child`; the job only reads it.
            let _ = job.assign_process(child.as_raw_handle() as isize);
        }
    }
}

#[cfg(not(windows))]
impl KillOnClose {
    const fn new() -> Self {
        Self {}
    }

    #[allow(clippy::unused_self, reason = "the Windows version uses it")]
    const fn assign(&self, _child: &Child) {}
}

/// Owns the process and profile while the browser starts, so a failed start cleans up too.
struct LaunchGuard {
    child: Option<Child>,
    profile: Option<ProfileDir>,
}

impl LaunchGuard {
    fn disarm(&mut self) -> (Option<Child>, ProfileDir) {
        let child = self.child.take();
        let profile = self.profile.take().unwrap_or_else(ProfileDir::empty);
        (child, profile)
    }
}

impl Drop for LaunchGuard {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            stop_child(child, Duration::from_millis(0));
        }
        // The profile is removed by its own drop, after the process is gone.
        drop(self.profile.take());
    }
}

/// Stops the browser and waits for it. On Windows the browser's helper processes survive a
/// killed parent, so the whole tree goes with `taskkill /T /F` while the parent still exists.
fn stop_child(mut child: Child, grace: Duration) {
    if cfg!(windows) {
        kill_tree(child.id());
    }
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Kills a process and all its descendants with `taskkill` on Windows; elsewhere kills the
/// process, whose helpers end when they lose it.
fn kill_tree(pid: u32) {
    let pid = pid.to_string();
    let mut command = if cfg!(windows) {
        let taskkill = std::env::var_os("SystemRoot").map_or_else(
            || PathBuf::from("taskkill.exe"),
            |root| PathBuf::from(root).join("System32").join("taskkill.exe"),
        );
        let mut command = Command::new(taskkill);
        command.args(["/T", "/F", "/PID", &pid]);
        command
    } else {
        let mut command = Command::new("kill");
        command.args(["-KILL", &pid]);
        command
    };
    let _ = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Waits for `DevToolsActivePort` in the profile: line 1 is the port, line 2 the browser
/// target's WebSocket path.
fn wait_for_endpoint(guard: &mut LaunchGuard, timeout: Duration) -> Result<String, OracleError> {
    let deadline = Instant::now() + timeout;
    let Some(port_file) = guard
        .profile
        .as_ref()
        .map(|profile| profile.path().join("DevToolsActivePort"))
    else {
        return Err(OracleError::BrowserStart("no profile".into()));
    };
    loop {
        if let Ok(text) = std::fs::read_to_string(&port_file)
            && let Some(endpoint) = parse_active_port(&text)
        {
            return Ok(endpoint);
        }
        if let Some(child) = guard.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            return Err(OracleError::BrowserStart(format!(
                "the browser exited before opening its DevTools endpoint ({status})"
            )));
        }
        if Instant::now() >= deadline {
            return Err(OracleError::BrowserStart(format!(
                "the browser did not open its DevTools endpoint within {} s",
                timeout.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Parses the contents of `DevToolsActivePort` into a WebSocket URL.
pub(crate) fn parse_active_port(text: &str) -> Option<String> {
    let mut lines = text.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    if port == 0 || !path.starts_with("/devtools/browser/") {
        return None;
    }
    Some(format!("ws://127.0.0.1:{port}{path}"))
}

/// Names the browser from `Browser.getVersion`.
pub(crate) fn browser_info(version: &serde_json::Value) -> BrowserInfo {
    let product = version["product"].as_str().unwrap_or_default();
    let user_agent = version["userAgent"].as_str().unwrap_or_default().to_owned();
    let (product_name, number) = product.split_once('/').unwrap_or((product, ""));
    let edge_version = user_agent
        .split_whitespace()
        .find_map(|token| token.strip_prefix("Edg/"));
    let (name, number) = if let Some(edge) = edge_version {
        ("Edge".to_owned(), edge.to_owned())
    } else {
        let name = product_name.trim_start_matches("Headless");
        let name = if name.is_empty() { "Chromium" } else { name };
        (name.to_owned(), number.to_owned())
    };
    BrowserInfo {
        name,
        version: number,
        user_agent,
    }
}

/// A browser profile: a temporary one is deleted on drop (retrying while the browser's helper
/// processes release their file handles); a kept one (the second field is `false`) is left alone.
#[derive(Debug)]
struct ProfileDir(Option<PathBuf>, bool);

impl ProfileDir {
    const fn kept(path: PathBuf) -> Self {
        Self(Some(path), false)
    }

    fn create() -> Result<Self, OracleError> {
        let dir = tempfile::Builder::new()
            .prefix(&process_profile_prefix())
            .tempdir()
            .map_err(OracleError::Profile)?;
        Ok(Self(Some(dir.keep()), true))
    }

    const fn empty() -> Self {
        Self(None, false)
    }

    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or_else(|| Path::new(""))
    }

    /// The directory when it is a temporary one, deleted on drop.
    fn temporary(&self) -> Option<&Path> {
        self.0.as_deref().filter(|_| self.1)
    }
}

impl Drop for ProfileDir {
    fn drop(&mut self) {
        let Some(path) = self.0.take() else { return };
        if self.1 {
            remove_profile(&path, 40);
        }
    }
}

/// Removes a profile directory, retrying every 250 ms while the browser's helper processes
/// release their file handles.
fn remove_profile(path: &Path, attempts: u32) {
    for _ in 0..attempts {
        match std::fs::remove_dir_all(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                std::thread::sleep(Duration::from_millis(250));
            }
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    struct Fake {
        env: BTreeMap<&'static str, OsString>,
        files: BTreeSet<PathBuf>,
    }

    impl Fake {
        fn new(env: &[(&'static str, &str)], files: &[&str]) -> Self {
            Self {
                env: env.iter().map(|(k, v)| (*k, OsString::from(v))).collect(),
                files: files.iter().map(PathBuf::from).collect(),
            }
        }

        fn discover(&self, os: Os) -> Result<PathBuf, OracleError> {
            discover(os, &|key| self.env.get(key).cloned(), &|path| {
                self.files.contains(path)
            })
        }
    }

    #[test]
    fn windows_prefers_edge_then_chrome_across_install_roots() {
        let env = [
            ("ProgramFiles(x86)", r"C:\PF86"),
            ("ProgramFiles", r"C:\PF"),
            ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
        ];
        let chrome = PathBuf::from(r"C:\Users\u\AppData\Local")
            .join(r"Google\Chrome\Application\chrome.exe");
        let edge = PathBuf::from(r"C:\PF").join(r"Microsoft\Edge\Application\msedge.exe");
        let fake = |files: &[&PathBuf]| Fake {
            env: env.iter().map(|(k, v)| (*k, OsString::from(v))).collect(),
            files: files.iter().map(|path| (*path).clone()).collect(),
        };
        assert_eq!(fake(&[&chrome]).discover(Os::Windows).unwrap(), chrome);
        assert_eq!(fake(&[&chrome, &edge]).discover(Os::Windows).unwrap(), edge);
    }

    #[test]
    fn macos_looks_in_both_application_folders() {
        let path = "/Users/u/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
        let fake = Fake::new(&[("HOME", "/Users/u")], &[path]);
        assert_eq!(fake.discover(Os::Mac).unwrap(), PathBuf::from(path));
    }

    #[test]
    fn linux_searches_known_dirs_then_path() {
        let fake = Fake::new(&[], &["/usr/bin/chromium"]);
        assert_eq!(
            fake.discover(Os::Linux).unwrap(),
            PathBuf::from("/usr/bin/chromium")
        );
        let fake = Fake::new(&[("PATH", "/opt/a:/opt/b")], &["/opt/b/google-chrome"]);
        assert_eq!(
            fake.discover(Os::Linux).unwrap(),
            PathBuf::from("/opt/b/google-chrome")
        );
    }

    #[test]
    fn override_wins_and_must_exist() {
        let fake = Fake::new(
            &[(BROWSER_ENV, "/opt/custom/chrome")],
            &["/opt/custom/chrome", "/usr/bin/chromium"],
        );
        assert_eq!(
            fake.discover(Os::Linux).unwrap(),
            PathBuf::from("/opt/custom/chrome")
        );
        let fake = Fake::new(&[(BROWSER_ENV, "/missing/chrome")], &["/usr/bin/chromium"]);
        let error = fake.discover(Os::Linux).unwrap_err();
        assert!(
            matches!(error, OracleError::BrowserNotFound(ref m) if m.contains("/missing/chrome"))
        );
    }

    #[test]
    fn override_by_name_is_looked_up_on_path() {
        let expected = Path::new(r"C:\tools").join("mybrowser.exe");
        let fake = Fake {
            env: [(BROWSER_ENV, "mybrowser"), ("PATH", r"C:\x;C:\tools")]
                .iter()
                .map(|(k, v)| (*k, OsString::from(v)))
                .collect(),
            files: [expected.clone()].into(),
        };
        assert_eq!(fake.discover(Os::Windows).unwrap(), expected);
    }

    #[test]
    fn nothing_found_is_a_typed_error() {
        let error = Fake::new(&[], &[]).discover(Os::Windows).unwrap_err();
        assert!(matches!(error, OracleError::BrowserNotFound(_)));
    }

    #[test]
    fn active_port_file_is_parsed() {
        assert_eq!(
            parse_active_port("51234\n/devtools/browser/abc-123\n").as_deref(),
            Some("ws://127.0.0.1:51234/devtools/browser/abc-123")
        );
        assert_eq!(parse_active_port("51234\n"), None);
        assert_eq!(parse_active_port("x\n/devtools/browser/a"), None);
        assert_eq!(parse_active_port("0\n/devtools/browser/a"), None);
    }

    #[test]
    fn browser_is_named_from_its_version() {
        let edge = browser_info(&json!({
            "product": "HeadlessChrome/140.0.0.0",
            "userAgent": "Mozilla/5.0 HeadlessChrome/140.0.0.0 Safari/537.36 Edg/140.0.1.2"
        }));
        assert_eq!(
            (edge.name.as_str(), edge.version.as_str()),
            ("Edge", "140.0.1.2")
        );
        let chrome =
            browser_info(&json!({ "product": "HeadlessChrome/139.0.1", "userAgent": "x" }));
        assert_eq!(
            (chrome.name.as_str(), chrome.version.as_str()),
            ("Chrome", "139.0.1")
        );
    }

    #[test]
    fn profile_dir_is_removed_on_drop() {
        let profile = ProfileDir::create().unwrap();
        let path = profile.path().to_path_buf();
        std::fs::write(path.join("file"), b"x").unwrap();
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&process_profile_prefix())
        );
        drop(profile);
        assert!(!path.exists());
    }
}
