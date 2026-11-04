//! The `iterm-orchestrator hook` relay must exit well inside Codex's 2s hook budget even when the
//! caller holds its stdin open and the daemon never answers (issue #20).

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn relay_exits_fast_with_stdin_held_open_and_a_silent_daemon() {
    // A "daemon" that accepts, reads the request, and never replies.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (seen_tx, seen_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { break };
            conn.set_read_timeout(Some(Duration::from_millis(200))).ok();
            let mut req = Vec::new();
            let mut buf = [0u8; 8192];
            while let Ok(n) = conn.read(&mut buf) {
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                if String::from_utf8_lossy(&req).contains("issue-20-marker") {
                    break;
                }
            }
            let _ = seen_tx.send(String::from_utf8_lossy(&req).into_owned());
            held.push(conn);
        }
    });

    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("config.toml"),
        format!("[server]\nport = {port}\ntoken = \"t\"\n"),
    )
    .unwrap();

    // macOS scans a freshly linked binary on its first launch (~1s). The installed relay is an
    // old binary, so warm it up and time only the relay.
    let bin = env!("CARGO_BIN_EXE_iterm-orchestrator");
    Command::new(bin)
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();

    let mut child = Command::new(bin)
        .args(["hook", "claude"])
        .env("ITERM_ORCHESTRATOR_HOME", home.path())
        .env("ITERM_SESSION_ID", "w0t0p0:ABCD")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(b"{\"hook_event_name\":\"PostToolUse\",\"session_id\":\"issue-20-marker\"}\n")
        .unwrap();
    stdin.flush().unwrap();
    // `stdin` stays open until the end of the test.

    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            panic!("relay still running after 3s with stdin held open");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let took = start.elapsed();
    assert!(status.success(), "relay must never fail the hook: {status}");
    assert!(took < Duration::from_millis(1500), "relay took {took:?}");

    let req = seen_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("relay posted to the daemon");
    assert!(req.starts_with("POST /hook/claude"), "{req}");
    assert!(req.contains("issue-20-marker"), "{req}");
    drop(stdin);
}
