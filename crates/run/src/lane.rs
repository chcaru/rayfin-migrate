//! The query lane: no run queries Fabric while another times a series against it.
//!
//! The validation endpoint answers every concurrent run under one identity, and Power BI
//! limits that identity to 120 requests a minute. Two runs of a batch, each sending a query
//! about every second, reached the limit by themselves, and a batch once measured four answers of
//! G1 as failures that a run on its own passes. The client now paces every `executeQueries`
//! request of the identity, across processes, below that limit (`rfm_fabric::quota`), so the
//! runs of a batch may query at once: the data path, G3 and the gates on live data hold the lane
//! shared ([`enter_shared`]). What the quota cannot do is keep a measurement clean: a timed
//! series through the validation endpoint (G5 without a deploy) holds the lane alone
//! ([`enter`]), so that no other run's queries share the model, the capacity or the quota's
//! minute with the queries being timed. A batch hands each run the same lock file.
//!
//! The quiet lane is the same kind of lock for the machine rather than the model. A timed series
//! (Tableau's timing, G5 through the endpoint, G5's idle load and series through the deployed
//! connector) holds it alone ([`enter`]); the steps that load the machine (installing, building,
//! the checks in a browser, the deploy) hold it shared ([`enter_shared`]), so that they overlap
//! with each other but never with a series: a build beside a series was measured to move a warm
//! median by tens of milliseconds. One series at a time also keeps two runs' series from sharing
//! the signed-in person's query allowance. A run takes the query lane before the
//! quiet lane, never the other way round, and waits (for the connector to idle) holding neither.
//!
//! A third lane, for the capacity's Spark, lives in the data path
//! (`rfm_pipeline::MigrateOptions::spark_lane`), which cannot depend on this crate: staging,
//! derived columns and statistics each hold it alone. It is taken last, inside the data path's
//! shared hold of the query lane, and nothing is taken while holding it.
//! Markers beside the Spark lane lock let the next run settle jobs or sessions left behind.

use std::fs::File;
use std::path::Path;
use std::time::Instant;

use crate::Error;

/// The lane, held until dropped.
#[derive(Debug)]
pub struct Held {
    _file: File,
    /// How long the run waited for another run to leave the lane, in seconds.
    pub waited: f64,
}

/// Waits for the lane at `path` and holds it.
///
/// # Errors
///
/// When the lock file cannot be created or locked.
pub fn enter(path: &Path) -> Result<Held, Error> {
    let file = open(path)?;
    let started = Instant::now();
    file.lock().map_err(Error::io("lock", path))?;
    Ok(Held {
        _file: file,
        waited: started.elapsed().as_secs_f64(),
    })
}

/// Waits until no run holds the lane at `path` alone, and holds it beside any other run that
/// holds it shared.
///
/// # Errors
///
/// When the lock file cannot be opened or locked.
pub fn enter_shared(path: &Path) -> Result<Held, Error> {
    let file = open(path)?;
    let started = Instant::now();
    file.lock_shared().map_err(Error::io("lock", path))?;
    Ok(Held {
        _file: file,
        waited: started.elapsed().as_secs_f64(),
    })
}

/// Opens the lock file, without truncating it: another run may hold it.
fn open(path: &Path) -> Result<File, Error> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(Error::io("create", parent))?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(Error::io("create", path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_second_run_waits_until_the_first_leaves_the_lane() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lanes").join("query.lock");
        let first = enter(&path).unwrap();
        let (tx, rx) = mpsc::channel();
        let (started_tx, started) = mpsc::channel();
        let waiter = {
            let path = path.clone();
            std::thread::spawn(move || {
                started_tx.send(()).unwrap();
                let _held = enter(&path).unwrap();
                tx.send(()).unwrap();
                std::time::Instant::now()
            })
        };
        // On a loaded machine the thread can start late, and its own wait can be short: what
        // must hold is that it enters only after the first has left.
        started.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "the second run entered while the first held the lane"
        );
        let left = std::time::Instant::now();
        drop(first);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(waiter.join().unwrap() >= left);
    }

    #[test]
    fn shared_holders_overlap_and_a_series_waits_for_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quiet.lock");
        let build = enter_shared(&path).unwrap();
        let other_build = enter_shared(&path).unwrap();
        assert!(other_build.waited < 0.25, "two shared holders overlap");
        let (tx, rx) = mpsc::channel();
        let series = {
            let path = path.clone();
            std::thread::spawn(move || {
                let held = enter(&path).unwrap();
                tx.send(()).unwrap();
                drop(held);
            })
        };
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "a series started while builds ran"
        );
        drop(build);
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "a series started while a build ran"
        );
        drop(other_build);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        series.join().unwrap();
    }
}
