//! The real `kn` binary as a child process: `kn migrate` is the all-in-one schema, stream and
//! bucket writer, and `kn serve` stays not ready, naming `kn migrate`, until it has run (spec
//! p1/02, C15, C16, R16; spec p1/05, C15; spec p1/09a). `kn bootstrap` is kn-identity's
//! (spec p1/09a → Bootstrap); kn-identity tests what it does, these tests that `kn` wires it.
//! Compose runs the same two commands as the `kn-migrate` and `kn` services. The operator
//! commands `kn outbox dead` and `kn streams sync` are kn-core's, run as `kn` (spec p1/05, C12,
//! C15, C23); kn-core tests what they do, these tests that `kn` wires them.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kn_db::migrate::check_schema;
use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
const INTERNAL_TOKEN: &str = "dev-internal-token-0123456789abcdef";
const HASH_KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

fn kn() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kn"));
    command.env_clear();
    command
}

/// The app role's `DATABASE_URL` for a test database.
fn database_url(tdb: &TestDatabase) -> String {
    tdb.database().connect_url().expose().to_string()
}

/// `kn migrate` with nothing but `DATABASE_URL` and `NATS_URL` (C15).
fn migrate(url: &str, nats: &NatsServer) -> Output {
    kn().arg("migrate")
        .env("DATABASE_URL", url)
        .env("NATS_URL", nats.url())
        .output()
        .unwrap()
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

#[sqlx::test(migrations = false)]
async fn migrate_needs_only_database_and_nats_values_and_reaches_head(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    for run in ["first", "second"] {
        let Output { status, stdout, .. } = migrate(&url, &nats);
        let stdout = String::from_utf8_lossy(&stdout);
        assert!(status.success(), "{run} run: {status}\n{stdout}");
        // Logs go to stderr: stdout is the steps' JSON-lines report only (spec p1/03).
        assert!(
            stdout.lines().all(|line| line.starts_with("{\"kind\":")),
            "{run} run printed a non-report line:\n{stdout}"
        );
        assert!(
            stdout.lines().last().is_some_and(|line| line.contains("\"summary\"")),
            "{run} run: no summary line:\n{stdout}"
        );
    }
    for set in kn::migrations() {
        check_schema(&tdb.db(), &set, kn::MIGRATE_COMMAND).await.unwrap();
    }
}

#[sqlx::test(migrations = false)]
async fn serve_names_kn_migrate_until_migrated(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let port = free_port();
    let mut serve = kn()
        .arg("serve")
        .env("DATABASE_URL", &url)
        .env("NATS_URL", nats.url())
        .env("KELTA_ENCRYPTION_KEY", KEY)
        .env("KN_INTERNAL_TOKEN", INTERNAL_TOKEN)
        .env(
            "KN_ASSERTION_PUBLIC_KEYS",
            kn_service::assertion::testing::TestSigner::new().public_key_pem(),
        )
        .env("KELTA_AUTH_ISSUER_URI", format!("http://localhost:{port}"))
        .env("JWK_SET", kn_identity::keys::testing::jwk_set())
        .env("KN_IDENTITY_HASH_KEY", HASH_KEY)
        .env("SERVER_PORT", port.to_string())
        .env("KN_LOG", "warn")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (lines, logged) = mpsc::channel();
    let stdout = serve.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                break;
            }
        }
    });

    let behind = "schema behind: run `kn migrate` (missing 0001, 0002, 0003, 0004, 0005, 0006, 0007)";
    let started = Instant::now();
    loop {
        let line = logged
            .recv_timeout(Duration::from_secs(10).saturating_sub(started.elapsed()))
            .expect("serve logged no schema check failure");
        if line.contains(behind) {
            break;
        }
    }
    wait_for("the listener", Duration::from_secs(10), || {
        status(port, "/actuator/health/liveness").is_some()
    });
    assert_eq!(status(port, "/actuator/health/readiness"), Some(503));

    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    wait_for("readiness after kn migrate", Duration::from_secs(60), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });

    let ok = Command::new("kill")
        .args(["-TERM", &serve.id().to_string()])
        .status()
        .unwrap()
        .success();
    assert!(ok, "kill -TERM failed");
    assert_eq!(serve.wait().unwrap().code(), Some(0));
}

/// `kn outbox dead` reads only the `DATABASE_*` values: `list` prints the header of an empty
/// dead table, an unknown id exits `1`, and no `DATABASE_URL` exits `78`.
#[sqlx::test(migrations = false)]
async fn outbox_dead_needs_only_database_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let dead = |args: &[&str]| {
        kn().args(["outbox", "dead"])
            .args(args)
            .env("DATABASE_URL", &url)
            .output()
            .unwrap()
    };

    let Output { status, stdout, stderr } = dead(&["list"]);
    assert!(status.success(), "{status}\n{}", String::from_utf8_lossy(&stderr));
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        "id\tqueue\ttenant\tsubject\tbytes\tdead_at\treason\n"
    );

    let id = "019a3f6e-0000-7000-8000-000000000001";
    let Output { status, stdout, .. } = dead(&["discard", id]);
    assert_eq!(status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&stdout), format!("no dead row {id}\n"));

    let unconfigured = kn().args(["outbox", "dead", "list"]).output().unwrap();
    assert_eq!(unconfigured.status.code(), Some(78));
}

/// `kn streams sync` reads the `NATS_*` values, and the `DATABASE_*` values for the stream
/// settings (the defaults here: the database has no settings tables yet), and connects as `kn`
/// (C23): it creates the missing streams, then finds them unchanged. No `NATS_URL` exits `78`.
#[sqlx::test(migrations = false)]
async fn streams_sync_connects_as_kn(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    for outcome in ["Created", "Unchanged"] {
        let Output { status, stdout, stderr } = kn()
            .args(["streams", "sync"])
            .env("DATABASE_URL", &url)
            .env("NATS_URL", nats.url())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&stdout);
        assert!(status.success(), "{status}\n{}", String::from_utf8_lossy(&stderr));
        assert!(
            stdout.contains(&format!("{outcome}(\"KELTA_RECORDS\")"))
                && stdout.lines().all(|line| line.starts_with(outcome)),
            "expected every stream {outcome}:\n{stdout}"
        );
    }
    wait_for("both kn connections to close", Duration::from_secs(5), || {
        nats.monitor_get("/connz?state=closed")
            .is_ok_and(|connz| connz.matches("\"name\": \"kn\"").count() == 2)
    });

    let unconfigured = kn()
        .args(["streams", "sync"])
        .env("DATABASE_URL", &url)
        .output()
        .unwrap();
    assert_eq!(unconfigured.status.code(), Some(78));
}

/// `kn bootstrap` runs kn-identity's bootstrap as `kn`: it provisions the tenant and grants its
/// admin once, a rerun changes nothing, the password reaches neither stdout nor stderr, and no
/// config exits `78`.
#[sqlx::test(migrations = false)]
async fn bootstrap_provisions_once_and_prints_no_password(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let password = "kn-wiring-correct-horse-battery-0123";
    let bootstrap = || {
        kn().arg("bootstrap")
            .env("DATABASE_URL", &url)
            .env("KELTA_AUTH_ISSUER_URI", "https://auth.example.test")
            .env("KN_BOOTSTRAP_TENANT_SLUG", "acme")
            .env("KN_BOOTSTRAP_TENANT_NAME", "Acme")
            .env("KN_BOOTSTRAP_ADMIN_EMAIL", "admin@example.test")
            .env("KELTA_BOOTSTRAP_ADMIN_PASSWORD", password)
            .output()
            .unwrap()
    };
    for (run, provisioned) in [("first", true), ("second", false)] {
        let Output { status, stdout, stderr } = bootstrap();
        let (stdout, stderr) = (String::from_utf8_lossy(&stdout), String::from_utf8_lossy(&stderr));
        assert!(status.success(), "{run} run: {status}\n{stderr}");
        assert!(stdout.is_empty(), "{run} run printed to stdout:\n{stdout}");
        assert!(!stderr.contains(password), "{run} run printed the password");
        assert!(
            stderr.contains(&format!("provisioned={provisioned}"))
                || stderr.contains(&format!("\"provisioned\":{provisioned}")),
            "{run} run: expected provisioned={provisioned}:\n{stderr}"
        );
    }

    let unconfigured = kn().arg("bootstrap").env("DATABASE_URL", &url).output().unwrap();
    assert_eq!(unconfigured.status.code(), Some(78));
}
