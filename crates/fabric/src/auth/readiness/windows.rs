use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use super::{AccessToken, Audience, Clock, Grant, Lookup};
use crate::{Error, auth::AzureCliCommand};

const OUTPUT_CAP: u64 = 64 * 1024;
const POLL: Duration = Duration::from_millis(10);
const CLEANUP: Duration = Duration::from_millis(250);

// The installed Python's ._pth enables site (including .pth files) before job assignment, even with -S.
const BOOTSTRAP: &str = "import sys\n\
    if sys.stdin.buffer.read(1) != b'1': sys.exit(1)\n\
    import site, runpy\n\
    site.main()\n\
    runpy.run_module('azure.cli', run_name='__main__', alter_sys=True)";

pub(super) fn fetch(
    audience: Audience,
    clock: &dyn Clock,
    deadline: Instant,
) -> Result<Grant, Lookup> {
    let python = bundled(AzureCliCommand::locate())?;
    let mut command = Command::new(python);
    // Only Azure CLI code waits for the start byte.
    command.args([
        "-ISB",
        "-c",
        BOOTSTRAP,
        "account",
        "get-access-token",
        "--resource",
        audience.resource(),
        "--output",
        "json",
    ]);
    parse(&capture(&mut command, clock, deadline)?)
}

fn bundled(command: Result<AzureCliCommand, Error>) -> Result<std::path::PathBuf, Lookup> {
    command
        .map_err(|_| Lookup::Unavailable)
        .and_then(|command| match command {
            AzureCliCommand::BundledPython(path) => Ok(path),
            AzureCliCommand::Executable(_) => Err(Lookup::Unavailable),
        })
}

fn capture(command: &mut Command, clock: &dyn Clock, deadline: Instant) -> Result<Vec<u8>, Lookup> {
    let cutoff = deadline.checked_sub(CLEANUP).ok_or(Lookup::Deadline)?;
    if clock.now() >= cutoff {
        return Err(Lookup::Deadline);
    }
    let mut limits = win32job::ExtendedLimitInfo::new();
    limits.limit_kill_on_job_close();
    let job = win32job::Job::create_with_limit_info(&limits).map_err(|_| Lookup::Unavailable)?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Lookup::Unavailable)?;
    let result = (|| {
        job.assign_process(child.as_raw_handle() as isize)
            .map_err(|_| Lookup::Unavailable)?;
        if clock.now() >= cutoff {
            return Err(Lookup::Deadline);
        }
        let stdout = child.stdout.take().ok_or(Lookup::Unavailable)?;
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .spawn(move || {
                let mut bytes = Vec::new();
                let result = stdout
                    .take(OUTPUT_CAP + 1)
                    .read_to_end(&mut bytes)
                    .ok()
                    .filter(|&n| n as u64 <= OUTPUT_CAP)
                    .map(|_| bytes);
                let _ = tx.send(result);
            })
            .map_err(|_| Lookup::Unavailable)?;
        child
            .stdin
            .take()
            .ok_or(Lookup::Unavailable)?
            .write_all(b"1")
            .map_err(|_| Lookup::Unavailable)?;
        let success = poll(&mut child, clock, cutoff)?.success();
        Ok((success, rx))
    })();

    // Close the job even on success: descendants must not keep stdout open or outlive the lookup.
    // Kill also covers the child that was never admitted to a job and never received the start byte.
    drop(job);
    if result.is_err() {
        let _ = child.kill();
        poll(&mut child, clock, deadline)?;
    }
    let (success, rx) = result?;
    if !success {
        return Err(Lookup::Failed);
    }
    let remaining = deadline.saturating_duration_since(clock.now());
    rx.recv_timeout(remaining)
        .map_err(|err| match err {
            mpsc::RecvTimeoutError::Timeout => Lookup::Deadline,
            mpsc::RecvTimeoutError::Disconnected => Lookup::Unavailable,
        })?
        .ok_or(Lookup::Failed)
}

fn poll(
    child: &mut Child,
    clock: &dyn Clock,
    deadline: Instant,
) -> Result<std::process::ExitStatus, Lookup> {
    loop {
        if let Some(status) = child.try_wait().map_err(|_| Lookup::Unavailable)? {
            return Ok(status);
        }
        let left = deadline.saturating_duration_since(clock.now());
        if left.is_zero() {
            return Err(Lookup::Deadline);
        }
        clock.sleep(left.min(POLL));
    }
}

/// A session needs `expires_on` to tell whether the token outlives a bounded lookup and wait.
fn parse(bytes: &[u8]) -> Result<Grant, Lookup> {
    #[derive(serde::Deserialize)]
    struct Wire {
        #[serde(rename = "accessToken")]
        token: String,
        expires_on: serde_json::Value,
    }

    let wire: Wire = serde_json::from_slice(bytes).map_err(|_| Lookup::Failed)?;
    let seconds = wire
        .expires_on
        .as_u64()
        .or_else(|| wire.expires_on.as_str()?.parse().ok());
    let expires = UNIX_EPOCH
        .checked_add(Duration::from_secs(seconds.ok_or(Lookup::Failed)?))
        .ok_or(Lookup::Failed)?;
    if wire.token.trim().is_empty() {
        return Err(Lookup::Failed);
    }
    Ok(Grant {
        token: AccessToken::new(wire.token.trim()),
        expires,
    })
}

#[cfg(test)]
mod tests;
