//! The real `kn-core` binary as a child process: exit codes and SIGTERM handling end to end
//! (spec p1/01, lifecycle contract; C1, C8, R13).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

fn kn_core() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kn-core"));
    command.env_clear();
    command
}

fn valid_env(command: &mut Command, port: u16) -> &mut Command {
    // Nothing connects to these in this slice; they only have to be well-formed.
    command
        .env("DATABASE_URL", "postgres://kelta:url-secret@127.0.0.1:1/kelta")
        .env("NATS_URL", "nats://127.0.0.1:1")
        .env("KELTA_ENCRYPTION_KEY", KEY)
        .env("SERVER_PORT", port.to_string())
        .env("KN_LOG", "warn")
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// `GET path` over a fresh connection; the status code, or `None` when nothing answers.
fn status(port: u16, path: &str) -> Option<u16> {
    let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    response.split_whitespace().nth(1)?.parse().ok()
}

fn wait_for(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < timeout, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn sigterm(child: &Child) {
    let ok = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap()
        .success();
    assert!(ok, "kill -TERM failed");
}

#[test]
fn bad_config_exits_78_names_every_variable_and_prints_no_value() {
    let Output { status, stderr, .. } = kn_core()
        .env("DATABASE_URL", "jdbc:postgresql://db/sekrit-database")
        .env("KELTA_ENCRYPTION_KEY", "sekrit-key")
        .env("KN_LOOG", "debug")
        .output()
        .unwrap();
    let stderr = String::from_utf8(stderr).unwrap();
    assert_eq!(status.code(), Some(78), "{stderr}");
    for variable in ["DATABASE_URL", "NATS_URL", "KELTA_ENCRYPTION_KEY", "KN_LOOG"] {
        assert!(
            stderr
                .lines()
                .any(|l| l.starts_with(&format!("config error: {variable}: "))),
            "{variable} missing from:\n{stderr}"
        );
    }
    assert!(!stderr.contains("sekrit"), "printed a value:\n{stderr}");
}

#[test]
fn usage_error_exits_2() {
    let output = kn_core().arg("bogus").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn migrate_has_nothing_to_do_yet() {
    let output = valid_env(&mut kn_core(), free_port()).arg("migrate").output().unwrap();
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn sigterm_drains_then_exits_0() {
    let port = free_port();
    let mut child = valid_env(&mut kn_core(), port)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    wait_for("readiness", Duration::from_secs(10), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    assert_eq!(status(port, "/actuator/health/liveness"), Some(200));
    assert_eq!(status(port, "/actuator/health"), Some(200));
    assert_eq!(status(port, "/actuator/info"), Some(200));
    assert_eq!(status(port, "/actuator/metrics"), Some(404));

    let signalled = Instant::now();
    sigterm(&child);
    // R13: readiness stops answering 200 within 2 s; during the drain it answers 503 (C7).
    wait_for("readiness 503", Duration::from_secs(2), || {
        status(port, "/actuator/health/readiness") == Some(503)
    });
    assert_eq!(status(port, "/actuator/health/liveness"), Some(200));

    wait_for("exit", Duration::from_secs(35), || child.try_wait().unwrap().is_some());
    let exit = child.wait().unwrap();
    assert_eq!(exit.code(), Some(0));
    // The default drain delay is 5 s; the deadline is 30 s.
    let took = signalled.elapsed();
    assert!(
        took >= Duration::from_secs(5) && took < Duration::from_secs(30),
        "{took:?}"
    );
}
