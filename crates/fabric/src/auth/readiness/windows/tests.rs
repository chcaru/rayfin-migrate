use super::*;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::sync::OnceLock;

const LIMIT: Duration = Duration::from_secs(12);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn helper_command(port: u16, descendant: bool) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "auth::readiness::windows::tests::token_lookup_helper",
            "--ignored",
            "--nocapture",
        ])
        .env("RFM_TOKEN_TEST_PORT", port.to_string())
        .env("RFM_TOKEN_DESC", u8::from(descendant).to_string())
        .env_remove("RFM_TOKEN_TEST_OUTPUT")
        .creation_flags(CREATE_NO_WINDOW);
    command
}

#[test]
#[ignore = "started by the containment test"]
#[allow(
    clippy::zombie_processes,
    reason = "the lookup's Job owns the test descendant"
)]
fn token_lookup_helper() {
    let Ok(port) = std::env::var("RFM_TOKEN_TEST_PORT") else {
        return;
    };
    let port = port.parse().unwrap();
    if std::env::var("RFM_TOKEN_DESC").unwrap() == "1" {
        let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        socket.set_read_timeout(Some(LIMIT)).unwrap();
        socket.write_all(b"R").unwrap();
        let _ = std::io::copy(&mut &socket, &mut &socket);
    } else {
        let mut start = [0];
        std::io::stdin().read_exact(&mut start).unwrap();
        assert_eq!(start, *b"1");
        if let Ok(output) = std::env::var("RFM_TOKEN_TEST_OUTPUT") {
            match output.as_str() {
                "exit" => std::process::exit(17),
                "holds-stdout" => {
                    let _descendant = helper_command(port, true).spawn().unwrap();
                    println!("received start byte");
                }
                _ => {
                    if let Ok(n) = output.parse() {
                        let mut stdout = std::io::stdout().lock();
                        stdout.write_all(&vec![b'x'; n]).unwrap();
                        stdout.flush().unwrap();
                        drop(stdout);
                        std::process::exit(0);
                    }
                    println!("{output}");
                }
            }
            return;
        }
        assert!(helper_command(port, true).status().unwrap().success());
    }
}

#[test]
fn bundled_lookup_refuses_a_batch_only_installation() {
    let root = crate::http::ReadSession::test_scratch();
    let bin = root.path().join("wbin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::write(bin.join("az.cmd"), b"").unwrap();
    let command = AzureCliCommand::locate_in(&bin.into_os_string(), true);
    assert_eq!(bundled(command).unwrap_err(), Lookup::Unavailable);
}

#[test]
fn stand_in_cli_output_and_exit_are_checked() {
    use crate::http::SystemClock;
    let run = |port, output: &str| {
        capture(
            helper_command(port, false).env("RFM_TOKEN_TEST_OUTPUT", output),
            &SystemClock,
            Instant::now() + LIMIT,
        )
    };
    for (json, expected) in [
        (
            r#"{"accessToken":" invented ","expires_on":1900000000}"#,
            true,
        ),
        (
            r#"{"accessToken":" invented ","expires_on":"1900000000"}"#,
            true,
        ),
        (r#"{"expires_on":1900000000}"#, false),
        (r#"{"accessToken":" ","expires_on":1900000000}"#, false),
        (r#"{"accessToken":"invented"}"#, false),
    ] {
        let output = run(0, json).unwrap();
        // The stand-in is libtest: isolate its JSON line from the harness output.
        let output = std::str::from_utf8(&output).unwrap();
        let grant = parse(
            output
                .lines()
                .find_map(|line| line.find('{').map(|start| &line[start..]))
                .unwrap()
                .as_bytes(),
        );
        if expected {
            let grant = grant.unwrap();
            assert_eq!(grant.token.secret(), "invented");
            assert_eq!(
                grant.expires,
                UNIX_EPOCH + Duration::from_secs(1_900_000_000)
            );
        } else {
            assert_eq!(grant.err(), Some(Lookup::Failed), "{json}");
        }
    }
    assert_eq!(run(0, "exit").err(), Some(Lookup::Failed));
    // Measure libtest's prefix; the byte-count mode exits before libtest writes a trailer.
    let prefix = run(0, "0").unwrap().len();
    let at_cap = OUTPUT_CAP as usize - prefix;
    assert_eq!(
        run(0, &at_cap.to_string()).unwrap().len(),
        OUTPUT_CAP as usize
    );
    assert_eq!(
        run(0, &(at_cap + 1).to_string()).map(|bytes| bytes.len()),
        Err(Lookup::Failed),
        "one byte over the stdout cap"
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = run(port, "holds-stdout");
    drop(listener);
    assert!(
        std::str::from_utf8(&answer.unwrap())
            .unwrap()
            .contains("received start byte")
    );
}

#[derive(Default)]
struct JumpClock(OnceLock<Duration>);

impl Clock for JumpClock {
    fn now(&self) -> Instant {
        Instant::now() + self.0.get().copied().unwrap_or_default()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[test]
fn contained_token_process_closes_a_running_descendant() {
    let peer = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    peer.set_nonblocking(true).unwrap();
    let port = peer.local_addr().unwrap().port();
    let clock = JumpClock::default();
    let deadline = clock.now() + LIMIT;
    std::thread::scope(|scope| {
        let process = scope.spawn(|| capture(&mut helper_command(port, false), &clock, deadline));
        let mut connection = loop {
            match peer.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
                Err(e) => panic!("descendant listener: {e}"),
            }
            assert!(
                Instant::now() < deadline,
                "descendant never entered the stand-in"
            );
            std::thread::sleep(POLL);
        };
        connection.set_read_timeout(Some(LIMIT)).unwrap();
        let mut ready = [0];
        connection.read_exact(&mut ready).unwrap();
        assert_eq!(ready, *b"R");
        let jump = (deadline - CLEANUP / 2).saturating_duration_since(Instant::now());
        clock.0.set(jump).unwrap();
        let lookup = process.join().unwrap();
        // A surviving descendant echoes the probe, then exits on EOF even in the changed build.
        let _ = connection.write_all(b"?");
        let _ = connection.shutdown(Shutdown::Write);
        let mut echo = Vec::new();
        let closed = connection.read_to_end(&mut echo);
        drop(connection);
        assert_eq!(lookup.unwrap_err(), Lookup::Deadline);
        assert!(
            echo.is_empty()
                && (closed.is_ok()
                    || closed.is_err_and(|e| matches!(
                        e.kind(),
                        std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                    ))),
            "descendant was not stopped"
        );
    });
}
