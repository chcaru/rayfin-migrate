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
        ])
        .env("RFM_TOKEN_TEST_PORT", port.to_string())
        .env("RFM_TOKEN_DESC", u8::from(descendant).to_string())
        .creation_flags(CREATE_NO_WINDOW);
    command
}

#[test]
#[ignore = "started by the containment test"]
fn token_lookup_helper() {
    let port = std::env::var("RFM_TOKEN_TEST_PORT").unwrap();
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
        assert!(helper_command(port, true).status().unwrap().success());
    }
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
                    || closed.is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionReset)),
            "descendant was not stopped"
        );
    });
}
