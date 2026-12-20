//! How busy the machine is while a page is waited for: a page that did not settle on a loaded
//! machine is a reason to read it again, not a verdict on the app. The meter samples the share of
//! all processors in use once a second, from `typeperf` on Windows and `/proc/stat` on Linux;
//! elsewhere, or when the sampler cannot run (a non-English Windows names the counter otherwise),
//! it measures nothing.

#[cfg(not(windows))]
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
#[cfg(not(windows))]
use std::time::Duration;

use rfm_ir::gates::CpuLoad;

#[cfg(not(windows))]
const SAMPLE: Duration = Duration::from_secs(1);

/// A sampler running in the background until [`CpuMeter::finish`].
pub(crate) struct CpuMeter {
    samples: Arc<Mutex<Vec<f64>>>,
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
    #[cfg(windows)]
    child: Option<std::process::Child>,
}

impl CpuMeter {
    /// Starts sampling.
    pub(crate) fn start() -> Self {
        let samples = Arc::new(Mutex::new(Vec::new()));
        let (stop, stopped) = mpsc::channel::<()>();
        #[cfg(windows)]
        {
            let _ = &stopped;
            let (child, thread) = typeperf(Arc::clone(&samples)).unzip();
            Self {
                samples,
                stop: Some(stop),
                thread,
                child,
            }
        }
        #[cfg(not(windows))]
        {
            let sink = Arc::clone(&samples);
            let thread = std::thread::Builder::new()
                .name("rfm-cpu-meter".into())
                .spawn(move || proc_stat(&sink, &stopped))
                .ok();
            Self {
                samples,
                stop: Some(stop),
                thread,
            }
        }
    }

    /// Stops sampling and returns the load measured, if any sample was taken.
    pub(crate) fn finish(mut self) -> Option<CpuLoad> {
        self.halt();
        let samples = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
        summarize(&samples)
    }

    fn halt(&mut self) {
        self.stop.take();
        #[cfg(windows)]
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for CpuMeter {
    fn drop(&mut self) {
        self.halt();
    }
}

/// The mean and highest of `samples`, each in percent.
fn summarize(samples: &[f64]) -> Option<CpuLoad> {
    if samples.is_empty() {
        return None;
    }
    let round = |x: f64| (x * 10.0).round() / 10.0;
    #[allow(clippy::cast_precision_loss, reason = "a count of seconds")]
    let mean = samples.iter().sum::<f64>() / samples.len() as f64;
    Some(CpuLoad {
        mean: round(mean),
        max: round(samples.iter().copied().fold(0.0, f64::max)),
        samples: u32::try_from(samples.len()).unwrap_or(u32::MAX),
    })
}

/// One sample of `typeperf`'s CSV output (`"time","value"`); the header and blank lines are none.
#[cfg(any(windows, test))]
fn typeperf_sample(line: &str) -> Option<f64> {
    let value = line.rsplit(',').next()?.trim().trim_matches('"');
    value
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 100.0))
}

#[cfg(windows)]
fn typeperf(samples: Arc<Mutex<Vec<f64>>>) -> Option<(std::process::Child, JoinHandle<()>)> {
    use std::io::BufRead;
    use std::process::{Command, Stdio};

    let mut child = Command::new("typeperf")
        .args([r"\Processor(_Total)\% Processor Time", "-si", "1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let thread = std::thread::Builder::new()
        .name("rfm-cpu-meter".into())
        .spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(sample) = typeperf_sample(&line) {
                    samples
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(sample);
                }
            }
        });
    match thread {
        Ok(thread) => Some((child, thread)),
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// The busy and total jiffies of all processors, from `/proc/stat`'s `cpu` line.
#[cfg(any(not(windows), test))]
fn jiffies(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let values: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    // user nice system idle iowait irq softirq steal (guest time is already in user and nice).
    let total: u64 = values.iter().take(8).sum();
    let idle = values.get(3)? + values.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

#[cfg(not(windows))]
fn proc_stat(samples: &Mutex<Vec<f64>>, stopped: &mpsc::Receiver<()>) {
    let read = || {
        std::fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|s| jiffies(&s))
    };
    let Some(mut last) = read() else { return };
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(SAMPLE) {
        let Some(now) = read() else { return };
        let (busy, total) = (now.0 - last.0, now.1 - last.1);
        if total > 0 {
            #[allow(clippy::cast_precision_loss, reason = "jiffies in one second")]
            let share = busy as f64 * 100.0 / total as f64;
            samples
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(share);
        }
        last = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_typeperf_lines() {
        assert_eq!(typeperf_sample(""), None);
        assert_eq!(
            typeperf_sample(r#""(PDH-CSV 4.0)","\\HOST\Processor(_Total)\% Processor Time""#),
            None
        );
        assert_eq!(
            typeperf_sample(r#""12/17/2026 17:30:32.266","28.131254""#),
            Some(28.131_254)
        );
        assert_eq!(typeperf_sample(r#""12/17/2026 17:30:33.279"," ""#), None);
    }

    #[test]
    fn reads_proc_stat() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\n";
        assert_eq!(jiffies(stat), Some((150, 1000)));
        assert_eq!(jiffies("intr 1 2"), None);
    }

    #[test]
    fn summarizes_samples() {
        assert_eq!(summarize(&[]), None);
        assert_eq!(
            summarize(&[40.0, 100.0, 70.04]),
            Some(CpuLoad {
                mean: 70.0,
                max: 100.0,
                samples: 3,
            })
        );
    }
}
