use super::*;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, mpsc};

const LIMIT: Duration = Duration::from_secs(20);
const MARKER: &str = "t_o.endpoints.executeDaxQueries.pending";
const WINDOW: &str = "t_o.endpoints.json";

fn wall_age(clock: &dyn Clock) -> Duration {
    clock.wall().duration_since(std::time::UNIX_EPOCH).unwrap()
}

struct SleepClock<F>(FakeClock, F);

impl<F: Fn() + Send + Sync> Clock for SleepClock<F> {
    fn now(&self) -> Instant {
        self.0.now()
    }

    fn wall(&self) -> std::time::SystemTime {
        self.0.wall()
    }

    fn sleep(&self, duration: Duration) {
        (self.1)();
        self.0.sleep(duration);
    }
}

fn helper(path: &Path) -> Command {
    let mut child = Command::new(std::env::current_exe().unwrap());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(0x0800_0000);
    }
    child
        .args([
            "--exact",
            "http::readiness::tests::quota_process::process",
            "--ignored",
            "--nocapture",
        ])
        .env("RFM_QUOTA_TEST_PATH", path);
    child
}

pub(super) fn lock(path: &Path) -> Child {
    let mut child = helper(path)
        .env_remove("RFM_QUOTA_TEST_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    assert!(
        BufReader::new(child.stdout.as_mut().unwrap())
            .lines()
            .map_while(Result::ok)
            .any(|line| line.ends_with("locked"))
    );
    child
}

pub(super) fn release(mut child: Child) {
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
}

#[test]
#[ignore = "started by the quota process tests"]
fn process() {
    let Some(path) = std::env::var_os("RFM_QUOTA_TEST_PATH").map(std::path::PathBuf::from) else {
        return;
    };
    let Ok(url) = std::env::var("RFM_QUOTA_TEST_URL") else {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        file.try_lock().unwrap();
        println!("locked");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(std::io::stdin().read(&mut [0]));
        });
        let _ = rx.recv_timeout(LIMIT);
        file.unlock().unwrap();
        return;
    };
    let mut start = [0];
    std::io::stdin().read_exact(&mut start).unwrap();
    let (endpoint, token) = match start[0] {
        b'E' => (Endpoint::ExecuteQueries, TOKEN),
        b'I' => (
            Endpoint::ExecuteDaxQueries,
            "e30.eyJ0aWQiOiJ0Iiwib2lkIjoicCJ9.sig",
        ),
        _ => (Endpoint::ExecuteDaxQueries, TOKEN),
    };
    let quota = Arc::new(RequestQuota::shared_in(0, &path).for_endpoint(endpoint));
    let tx = ReadSession::new(
        Arc::new(SleepClock(FakeClock::new(), || {
            std::thread::sleep(Duration::from_millis(1));
        })),
        ReadTokens::stand_in(move |_, clock, _| {
            let mut grant = grant(clock, 300);
            grant.token = AccessToken::new(token);
            Ok(grant)
        }),
    );
    let req = Request::new(Method::Get, url, Audience::Fabric).quota(quota);
    let end = tx.clock().now()
        + if start[0] == b'C' {
            LIMIT * 2
        } else {
            Duration::from_secs(9)
        };
    let result = tx.send(&req, end, 8, false);
    let kind = match result {
        Ok(_) => {
            assert_eq!(tx.traffic().0, 1);
            "sent"
        }
        Err(NotRun) => {
            assert_eq!(tx.traffic().0, 0);
            "paused"
        }
        Err(ReadFailure::PendingQuota {
            path: marker,
            already_sent: false,
        }) => {
            assert_eq!(marker, std::path::absolute(path.join(MARKER)).unwrap());
            assert_eq!(tx.traffic().0, 0);
            "pending"
        }
        Err(other) => panic!("unexpected evidence: {other}"),
    };
    println!("result={kind}");
}

fn reader(dir: &Path, url: &str) -> Child {
    helper(dir)
        .env("RFM_QUOTA_TEST_URL", url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn outcome(child: Child) -> String {
    let result = child.wait_with_output().unwrap();
    let output = String::from_utf8(result.stdout).unwrap();
    assert!(result.status.success(), "{output}");
    output
        .lines()
        .find_map(|line| line.split_once("result=").map(|(_, kind)| kind))
        .unwrap()
        .to_owned()
}

pub(super) fn verify_pause(dir: &Path, contention: bool) {
    let server = FakeServer::start(vec![Reply::status(200); 4]);
    for (mode, expected) in [
        (b'R', if contention { "pending" } else { "paused" }),
        (b'E', "sent"),
        (b'I', "sent"),
    ] {
        let mut child = reader(dir, server.base());
        child.stdin.take().unwrap().write_all(&[mode]).unwrap();
        assert_eq!(outcome(child), expected);
    }
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn finish_waits_for_the_window_before_removing_its_marker() {
    for elapsed in [Duration::ZERO, LIMIT] {
        let dir = ReadSession::test_scratch();
        let quota =
            RequestQuota::shared_in(0, dir.path()).for_endpoint(Endpoint::ExecuteDaxQueries);
        let clock = FakeClock::new();
        let deadline = clock.now() + LIMIT;
        let lease = quota.reserve_read(TOKEN, &clock, deadline).unwrap();
        clock.sleep(elapsed);
        let held = Mutex::new(Some(lock(&dir.path().join(WINDOW))));
        let unlock = || {
            if let Some(child) = held.lock().unwrap().take() {
                release(child);
            }
        };
        lease.finish(&SleepClock(clock, unlock), deadline, None);
        unlock();
        assert!(!dir.path().join(MARKER).exists(), "finish left its marker");
    }
}

#[test]
fn expired_marker_is_not_claimed_while_the_window_is_locked() {
    let dir = ReadSession::test_scratch();
    let marker = dir.path().join(MARKER);
    let window = dir.path().join(WINDOW);
    let expired = wall_age(&FakeClock::new()) - Duration::from_secs(361);
    let created = format!("{} expired", expired.as_millis());
    std::fs::write(&marker, &created).unwrap();
    std::fs::write(&window, []).unwrap();
    let held = lock(&window);
    let server = FakeServer::start(vec![Reply::status(200)]);
    let mut child = reader(dir.path(), server.base());
    child.stdin.take().unwrap().write_all(b"R").unwrap();
    let result = outcome(child);
    release(held);
    assert_eq!(result, "pending");
    assert!(server.requests().is_empty());
    assert_eq!(std::fs::read_to_string(marker).unwrap(), created);
}

#[test]
fn pending_marker_distinguishes_first_send_from_retry() {
    for already_sent in [false, true] {
        let dir = ReadSession::test_scratch();
        let path = std::path::absolute(dir.path().join(MARKER)).unwrap();
        let marker = path.clone();
        let clock = FakeClock::new();
        let time = wall_age(&clock).as_millis().to_string();
        let mark = move || std::fs::write(&marker, &time).unwrap();
        if !already_sent {
            mark();
        }
        let tx = session(Arc::new(SleepClock(clock, mark)));
        let quota =
            RequestQuota::shared_in(0, dir.path()).for_endpoint(Endpoint::ExecuteDaxQueries);
        let server = FakeServer::start(vec![Reply::status(503), Reply::status(200)]);
        let request =
            Request::new(Method::Get, server.base(), Audience::Fabric).quota(Arc::new(quota));
        assert_eq!(
            tx.read(&request).unwrap_err(),
            ReadFailure::PendingQuota { path, already_sent }
        );
        assert_eq!(tx.traffic().0, u64::from(already_sent));
        assert_eq!(server.requests().len(), usize::from(already_sent));
    }
}

#[test]
fn marker_age_and_cross_process_takeover() {
    let dir = ReadSession::test_scratch();
    let marker = dir.path().join(MARKER);
    let now = wall_age(&FakeClock::new()).as_secs();
    let (release, wait) = mpsc::channel();
    let mut wait = Some(wait);
    let server = FakeServer::handle(move |_| {
        if let Some(wait) = wait.take() {
            let _ = wait.recv_timeout(LIMIT);
        }
        Reply::status(200)
    });
    let stamp = |text: &str, seconds| {
        let mut file = std::fs::File::create(&marker).unwrap();
        file.write_all(text.as_bytes()).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    };
    for time in [
        format!("{}000", now - 360),
        format!("{}000", now + 6),
        "unknown".into(),
    ] {
        stamp(&time, now);
        let mut child = reader(dir.path(), server.base());
        child.stdin.take().unwrap().write_all(b"R").unwrap();
        assert_eq!(outcome(child), "pending");
    }
    assert!(server.requests().is_empty());
    stamp("", now - 361);
    let contenders = [
        reader(dir.path(), server.base()),
        reader(dir.path(), server.base()),
    ];
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        for mut child in contenders {
            let tx = tx.clone();
            scope.spawn(move || {
                child.stdin.take().unwrap().write_all(b"C").unwrap();
                let _ = tx.send(outcome(child));
            });
        }
        let first = rx.recv_timeout(LIMIT);
        let _ = release.send(());
        assert_eq!(first.unwrap(), "pending");
        assert_eq!(rx.recv_timeout(LIMIT).unwrap(), "sent");
    });
    assert_eq!(server.requests().len(), 1);
    assert!(!marker.exists());
}

#[test]
fn marker_records_session_time_and_preserves_a_replacement() {
    let dir = ReadSession::test_scratch();
    let marker = dir.path().join(MARKER);
    let quota = RequestQuota::shared_in(0, dir.path()).for_endpoint(Endpoint::ExecuteDaxQueries);
    let clock = FakeClock::new();
    let reserve = || {
        let lease = quota
            .reserve_read(TOKEN, &clock, clock.now() + LIMIT)
            .unwrap();
        let text = std::fs::read_to_string(&marker).unwrap();
        let millis = wall_age(&clock).as_millis();
        assert_eq!(
            text.split_ascii_whitespace().next(),
            Some(millis.to_string().as_str())
        );
        (lease, text)
    };
    let (first, _) = reserve();
    clock.sleep(Duration::from_secs(361));
    let (next, replaced) = reserve();
    first.finish(&clock, clock.now() + LIMIT, None);
    assert_eq!(
        std::fs::read_to_string(&marker).ok().as_deref(),
        Some(replaced.as_str())
    );
    next.finish(&clock, clock.now() + LIMIT, None);
    assert!(!marker.exists());
}

#[test]
fn metadata_waits_for_a_pause_known_only_to_this_process() {
    let dir = ReadSession::test_scratch();
    let clock = Arc::new(FakeClock::new());
    let quota = Arc::new(RequestQuota::shared_in(0, dir.path()));
    quota.pause_for(&*clock, Duration::from_secs(7));
    quota.bind_identity(TOKEN);
    let server = FakeServer::start(vec![Reply::status(200)]);
    let tx = session(clock.clone());
    let result = tx
        .read(&Request::new(Method::Get, server.base(), Audience::Fabric).quota(quota))
        .unwrap();
    assert_eq!(clock.sleeps(), [Duration::from_secs(7)]);
    assert_eq!(result.quota_wait_ms, 7_000);
}
