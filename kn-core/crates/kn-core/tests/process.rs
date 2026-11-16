//! The real `kn-core` binary as a child process: exit codes and SIGTERM handling end to end
//! (spec p1/01, lifecycle contract; C1, C8, R13), and the migrate job (spec p1/02, R14–R16,
//! C15; spec p1/05, C15), and the optional issuer base (spec p1/10 Q7).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

fn kn_core() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kn-core"));
    command.env_clear();
    command
}

fn valid_env(command: &mut Command, port: u16) -> &mut Command {
    // Well-formed only: nothing answers on these.
    command
        .env("DATABASE_URL", "postgres://kelta:url-secret@127.0.0.1:1/kelta")
        .env("NATS_URL", "nats://127.0.0.1:1")
        .env("KELTA_ENCRYPTION_KEY", KEY)
        .env("KN_INTERNAL_TOKEN", "process-test-internal-token-0123456789")
        .env(
            "KN_ASSERTION_PUBLIC_KEYS",
            kn_service::assertion::testing::TestSigner::new().public_key_pem(),
        )
        .env("SERVER_PORT", port.to_string())
        .env("KN_LOG", "warn")
        .env("KELTA_AUTH_ISSUER_URI", "http://localhost:1/auth")
        .env("KN_IDENTITY_INTERNAL_URL", "http://127.0.0.1:1")
}

/// The app role's `DATABASE_URL` for a test database.
fn database_url(tdb: &TestDatabase) -> String {
    tdb.database().connect_url().expose().to_string()
}

/// `kn-core migrate` with nothing but `DATABASE_URL` and `NATS_URL` (C15).
fn migrate(url: &str, nats: &NatsServer) -> Output {
    kn_core()
        .arg("migrate")
        .env("DATABASE_URL", url)
        .env("NATS_URL", nats.url())
        .output()
        .unwrap()
}

/// Listening TCP sockets the process `pid` holds (Linux `/proc`).
fn listening_sockets(pid: u32) -> usize {
    let mut listening = std::collections::BTreeSet::new();
    for table in ["tcp", "tcp6"] {
        let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/net/{table}")) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // st 0A = LISTEN; field 9 is the inode.
            if fields.get(3) == Some(&"0A")
                && let Some(inode) = fields.get(9)
            {
                listening.insert(format!("socket:[{inode}]"));
            }
        }
    }
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter(|target| listening.contains(target.to_string_lossy().as_ref()))
        .count()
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
        .env("KELTA_AUTH_ISSUER_URI", "http://sekrit.example.test/auth")
        .output()
        .unwrap();
    let stderr = String::from_utf8(stderr).unwrap();
    assert_eq!(status.code(), Some(78), "{stderr}");
    for variable in [
        "DATABASE_URL",
        "NATS_URL",
        "KELTA_ENCRYPTION_KEY",
        "KN_ASSERTION_PUBLIC_KEYS",
        "KN_LOOG",
        "KELTA_AUTH_ISSUER_URI",
    ] {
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

/// R14, R16: migrate exits 0, and a second run on the migrated database changes nothing.
#[sqlx::test(migrations = false)]
async fn migrate_exits_0_and_a_second_run_changes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let nats = NatsServer::start();
    let url = database_url(&tdb);
    let first = migrate(&url, &nats);
    assert_eq!(
        first.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&first.stdout)
    );
    let mut admin = tdb.admin().await;
    let history = "SELECT count(*) FROM _kn_migrations_core";
    let applied: i64 = sqlx::query_scalar(history).fetch_one(&mut admin).await.unwrap();
    assert!(applied > 0);
    let second = migrate(&url, &nats);
    assert_eq!(
        second.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&second.stdout)
    );
    let again: i64 = sqlx::query_scalar(history).fetch_one(&mut admin).await.unwrap();
    assert_eq!(again, applied);
}

/// Spec p1/10 Q7: a malformed optional issuer base alone refuses to start, naming the variable
/// and never the value.
#[test]
fn a_malformed_issuer_base_alone_exits_78() {
    let mut command = kn_core();
    valid_env(&mut command, free_port()).env("KELTA_AUTH_ISSUER_URI", "https://sekrit.example.test/auth/");
    let Output { status, stderr, .. } = command.output().unwrap();
    let stderr = String::from_utf8(stderr).unwrap();
    assert_eq!(status.code(), Some(78), "{stderr}");
    assert_eq!(
        stderr
            .lines()
            .filter(|l| l.starts_with("config error: "))
            .collect::<Vec<_>>(),
        ["config error: KELTA_AUTH_ISSUER_URI: must not end with a slash"],
        "{stderr}"
    );
    assert!(!stderr.contains("sekrit"), "printed a value:\n{stderr}");
}

/// Kn-dev spec p4/02 C22: a split serve needs kn-identity's internal listener and the issuer
/// base, which the principal grant's `aud` names; without either it exits 78 and names it.
#[test]
fn serve_without_the_identity_url_or_the_issuer_exits_78() {
    for (missing, line) in [
        (
            "KN_IDENTITY_INTERNAL_URL",
            "config error: KN_IDENTITY_INTERNAL_URL: is required by serve",
        ),
        (
            "KELTA_AUTH_ISSUER_URI",
            "config error: KELTA_AUTH_ISSUER_URI: is required by serve",
        ),
    ] {
        let mut command = kn_core();
        valid_env(&mut command, free_port()).env_remove(missing);
        let Output { status, stderr, .. } = command.output().unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status.code(), Some(78), "{missing}: {stderr}");
        assert_eq!(
            stderr
                .lines()
                .filter(|l| l.starts_with("config error: "))
                .collect::<Vec<_>>(),
            [line],
            "{stderr}"
        );
    }
}

/// R15: a failure (here, a wrong password) exits non-zero; a config problem exits 78.
#[sqlx::test(migrations = false)]
async fn migrate_failure_exits_1(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let output = kn_core()
        .arg("migrate")
        .env("DATABASE_URL", database_url(&tdb))
        .env("DATABASE_PASSWORD", "wrong-password")
        .env("NATS_URL", "nats://127.0.0.1:1")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("wrong-password"));

    let output = kn_core()
        .arg("migrate")
        .env("DATABASE_POOL_MAX", "0")
        .env("KELTA_AUTH_ISSUER_URI", "ftp://sekrit.example.test")
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(78), "{stderr}");
    assert!(stderr.contains("config error: DATABASE_URL: "), "{stderr}");
    assert!(stderr.contains("config error: DATABASE_POOL_MAX: "), "{stderr}");
    assert!(stderr.contains("config error: NATS_URL: "), "{stderr}");
    assert!(stderr.contains("config error: KELTA_AUTH_ISSUER_URI: "), "{stderr}");
    assert!(!stderr.contains("sekrit"), "printed a value:\n{stderr}");

    // The issuer base alone is enough to refuse (spec p1/10 Q7).
    let output = kn_core()
        .arg("migrate")
        .env("DATABASE_URL", database_url(&tdb))
        .env("NATS_URL", "nats://127.0.0.1:1")
        .env("KELTA_AUTH_ISSUER_URI", "http://sekrit.example.test")
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(78), "{stderr}");
    assert!(stderr.contains("config error: KELTA_AUTH_ISSUER_URI: "), "{stderr}");
    assert!(!stderr.contains("sekrit"), "printed a value:\n{stderr}");
    assert!(
        !stderr.contains("KELTA_ENCRYPTION_KEY"),
        "migrate reads only DATABASE_* and NATS_*:\n{stderr}"
    );
}

/// R14: the migrate job never listens. It is held mid-run (a lock on the history table) and its
/// sockets inspected.
#[sqlx::test(migrations = false)]
async fn binds_no_listener(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let nats = NatsServer::start();
    let url = database_url(&tdb);
    assert_eq!(migrate(&url, &nats).status.code(), Some(0));

    let mut admin = tdb.admin().await;
    sqlx::raw_sql("BEGIN; LOCK TABLE _kn_migrations_core IN ACCESS EXCLUSIVE MODE")
        .execute(&mut admin)
        .await
        .unwrap();
    let mut child = kn_core()
        .arg("migrate")
        .env("DATABASE_URL", &url)
        .env("NATS_URL", nats.url())
        .env("SERVER_PORT", free_port().to_string())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut probe = tdb.admin().await;
    let started = Instant::now();
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(&mut probe)
        .await
        .unwrap();
        if waiting > 0 {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "migrate never reached the history"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(listening_sockets(child.id()), 0, "migrate listens");
    sqlx::raw_sql("COMMIT").execute(&mut admin).await.unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[sqlx::test(migrations = false)]
async fn sigterm_drains_then_exits_0(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let nats = NatsServer::start();
    let url = database_url(&tdb);
    assert_eq!(migrate(&url, &nats).status.code(), Some(0));
    let port = free_port();
    let mut child = valid_env(&mut kn_core(), port)
        .env("DATABASE_URL", &url)
        .env("NATS_URL", nats.url())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    wait_for("readiness", Duration::from_secs(10), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    assert!(
        listening_sockets(child.id()) > 0,
        "serve listens (the socket probe works)"
    );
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
