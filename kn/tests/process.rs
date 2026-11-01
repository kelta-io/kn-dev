//! The real `kn` binary as a child process: `kn migrate` is the all-in-one schema, stream and
//! bucket writer, and `kn serve` stays not ready, naming `kn migrate`, until it has run (spec
//! p1/02, C15, C16, R16; spec p1/05, C15; spec p1/09a), `KN_REVOCATIONS` included (spec p1/09b,
//! C10). `kn bootstrap` is kn-identity's (spec p1/09a → Bootstrap); kn-identity tests what it
//! does, these tests that `kn` wires it. Compose runs the same two commands as the `kn-migrate`
//! and `kn` services. The operator commands `kn outbox dead` and `kn streams sync` are kn-core's,
//! run as `kn` (spec p1/05, C12, C15, C23); kn-core tests what they do, these tests that `kn`
//! wires them. kn-identity's own outbox and relay run in `kn serve` next to core's: a revocation
//! reaches `KN_REVOCATIONS` (spec p1/09b, C18).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use kn_db::migrate::check_schema;
use kn_db::testing::TestDatabase;
use kn_nats::buckets::KN_REVOCATIONS;
use kn_nats::testing::NatsServer;
use kn_service::Service;
use kn_service::assertion::testing::TestSigner;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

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

/// Every value `kn serve` needs on `port`, trusting `signer`'s assertions: the issuer base is
/// the listener's own origin.
fn serve_vars(url: &str, nats: &NatsServer, port: u16, signer: &TestSigner) -> Vec<(&'static str, String)> {
    vec![
        ("DATABASE_URL", url.to_owned()),
        ("NATS_URL", nats.url()),
        ("KELTA_ENCRYPTION_KEY", KEY.to_owned()),
        ("KN_INTERNAL_TOKEN", INTERNAL_TOKEN.to_owned()),
        ("KN_ASSERTION_PUBLIC_KEYS", signer.public_key_pem()),
        ("KELTA_AUTH_ISSUER_URI", format!("http://localhost:{port}")),
        ("JWK_SET", kn_identity::keys::testing::jwk_set()),
        ("KN_IDENTITY_HASH_KEY", HASH_KEY.to_owned()),
        ("SERVER_PORT", port.to_string()),
    ]
}

/// A `kn serve` child process; its stdout (the log) is read line by line. Dropping it kills a
/// child that is still running, so a failed test leaves no process behind.
struct Serve {
    child: Option<Child>,
    logged: mpsc::Receiver<String>,
    seen: Vec<String>,
}

impl Serve {
    /// `kn serve` with [`serve_vars`] and the log filter `log`.
    fn start(url: &str, nats: &NatsServer, port: u16, signer: &TestSigner, log: &str) -> Self {
        let mut child = kn()
            .arg("serve")
            .envs(serve_vars(url, nats, port, signer))
            .env("KN_LOG", log)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (lines, logged) = mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if lines.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child: Some(child),
            logged,
            seen: Vec::new(),
        }
    }

    /// Reads the log until `done` holds for every line logged so far.
    fn wait_for_log(&mut self, what: &str, timeout: Duration, done: impl Fn(&[String]) -> bool) {
        let started = Instant::now();
        while !done(&self.seen) {
            match self.logged.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => self.seen.push(line),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("serve exited before {what}:\n{}", self.seen.join("\n"))
                }
            }
            assert!(
                started.elapsed() < timeout,
                "timed out waiting for {what}; serve logged:\n{}",
                self.seen.join("\n")
            );
        }
    }

    /// SIGTERM: serve shuts down and exits `0`.
    fn stop(mut self) {
        let mut child = self.child.take().unwrap();
        let ok = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap()
            .success();
        assert!(ok, "kill -TERM failed");
        assert_eq!(child.wait().unwrap().code(), Some(0));
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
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
    let mut serve = Serve::start(&url, &nats, port, &TestSigner::new(), "warn");

    let behind = "schema behind: run `kn migrate` (missing 0001, 0002, 0003, 0004, 0005, 0006, 0007, 0008)";
    serve.wait_for_log("a schema check failure", Duration::from_secs(10), |lines| {
        lines.iter().any(|line| line.contains(behind))
    });
    wait_for("the listener", Duration::from_secs(10), || {
        status(port, "/actuator/health/liveness").is_some()
    });
    assert_eq!(status(port, "/actuator/health/readiness"), Some(503));

    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    wait_for("readiness after kn migrate", Duration::from_secs(60), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    serve.stop();
}

/// `kn outbox dead` reads only the `DATABASE_*` values: `list` prints the header of the empty
/// dead tables (core's and kn-identity's), an unknown id exits `1`, kn-identity's declared `KN_*`
/// values are accepted while an undeclared one exits `78`, and no `DATABASE_URL` exits `78`.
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
        "id\tschema\tqueue\ttenant\tsubject\tbytes\tdead_at\treason\n"
    );

    let id = "019a3f6e-0000-7000-8000-000000000001";
    let Output { status, stdout, .. } = dead(&["discard", id]);
    assert_eq!(status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&stdout), format!("no dead row {id}\n"));

    // In the `kn` container, which also holds kn-identity's `KN_*` values (its declared
    // variables): accepted, while an undeclared `KN_*` name is still refused.
    let in_kn_container = kn()
        .args(["outbox", "dead", "list"])
        .env("DATABASE_URL", &url)
        .env("KN_IDENTITY_HASH_KEY", HASH_KEY)
        .output()
        .unwrap();
    assert!(
        in_kn_container.status.success(),
        "{}\n{}",
        in_kn_container.status,
        String::from_utf8_lossy(&in_kn_container.stderr)
    );
    let undeclared = kn()
        .args(["outbox", "dead", "list"])
        .env("DATABASE_URL", &url)
        .env("KN_NOT_A_VARIABLE", "x")
        .output()
        .unwrap();
    assert_eq!(undeclared.status.code(), Some(78));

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

/// Spec p1/09b C10 (finding 4): kn-identity's relay has nowhere to put its markers without
/// `KN_REVOCATIONS`, so `kn serve` stays not ready while the bucket is missing, with the schema
/// at head and every other stream and bucket present: every other startup task finishes, the
/// revocations check keeps failing and names `kn migrate`, and readiness answers `503`. Once
/// `kn migrate` provisions the bucket again, serve is ready without a restart.
#[sqlx::test(migrations = false)]
async fn missing_revocations_bucket_is_not_ready(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let client = kn_nats::Nats::connect(&nats.config(), "kn-test", kn_nats::NatsOptions::default()).unwrap();
    client.wait_connected(Duration::from_secs(10)).await.unwrap();
    client.jetstream().delete_key_value(KN_REVOCATIONS.name).await.unwrap();

    let port = free_port();
    let signer = TestSigner::new();
    // Every startup task of the process but the revocations check.
    let others = {
        let vars = serve_vars(&url, &nats, port, &signer);
        let (bootstrap, identity) = kn::config_from(vars).unwrap();
        let tasks: Vec<&str> = kn::services(&bootstrap, &identity)
            .unwrap()
            .iter()
            .flat_map(Service::startup_task_names)
            .collect();
        let check = kn_identity::wiring::REVOCATIONS_CHECK;
        assert_eq!(tasks.iter().filter(|t| **t == check).count(), 1, "{tasks:?}");
        tasks.len() - 1
    };
    let mut serve = Serve::start(&url, &nats, port, &signer, "info");
    let field = |line: &str, name: &str| -> Option<String> {
        let json: Value = serde_json::from_str(line).ok()?;
        let fields = json.get("fields").unwrap_or(&json);
        fields.get(name)?.as_str().map(str::to_owned)
    };
    serve.wait_for_log(
        "every other startup task done, the revocations check failed twice",
        Duration::from_secs(60),
        |lines| {
            let done = lines
                .iter()
                .filter(|l| field(l, "message").as_deref() == Some("startup task done"))
                .count();
            let failed = lines
                .iter()
                .filter(|l| {
                    field(l, "message").as_deref() == Some("startup task failed")
                        && field(l, "task").as_deref() == Some(kn_identity::wiring::REVOCATIONS_CHECK)
                })
                .collect::<Vec<_>>();
            done == others
                && failed.len() >= 2
                && failed.iter().all(|l| {
                    field(l, "error").is_some_and(|e| e.contains("KN_REVOCATIONS") && e.contains("run `kn migrate`"))
                })
        },
    );
    assert_eq!(status(port, "/actuator/health/readiness"), Some(503));

    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    wait_for("readiness once KN_REVOCATIONS exists", Duration::from_secs(60), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    serve.stop();
}

/// The seeded platform SPA client and a callback it accepts for the tenant `acme` (spec p1/09a →
/// Clients), with RFC 7636's example PKCE pair.
const SLUG: &str = "acme";
const CLIENT: &str = "kelta-platform";
const REDIRECT: &str = "http://localhost:5173/acme/auth/callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const ADMIN_EMAIL: &str = "admin@example.test";
const ADMIN_PASSWORD: &str = "orbit lantern meadow cobalt 42";

/// One answer of [`Edge::send`].
struct Answer {
    status: u16,
    location: Option<String>,
    cookies: Vec<String>,
    body: String,
}

impl Answer {
    /// A query parameter of the `Location` header.
    fn location_param(&self, name: &str) -> String {
        let location = self
            .location
            .as_deref()
            .unwrap_or_else(|| panic!("no Location: {}", self.body));
        let query = location.split_once('?').map_or("", |(_, q)| q);
        form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == name)
            .unwrap_or_else(|| panic!("no {name} in {location}"))
            .1
            .into_owned()
    }
}

/// What slice p1/10's edge does for a request to kn-identity, as kn-identity's own tests do it:
/// the request goes straight to `kn serve`'s listener with a `Kn-Assertion` for the tenant.
struct Edge {
    http: reqwest::Client,
    origin: String,
    signer: TestSigner,
    tenant: Uuid,
}

impl Edge {
    /// One request with the assertion, the cookies of `jar`, and the issuer's `Origin` on a form
    /// post, as a browser on the sign-in page sends it.
    async fn send(&self, method: &str, path: &str, jar: &[String], form: Option<&[(&str, &str)]>) -> Answer {
        let assertion = self
            .signer
            .for_request(kn_identity::AUDIENCE, self.tenant, None, method, path);
        let mut request = self
            .http
            .request(method.parse().unwrap(), format!("{}{path}", self.origin))
            .header("kn-assertion", assertion);
        if !jar.is_empty() {
            request = request.header("cookie", jar.join("; "));
        }
        if let Some(pairs) = form {
            let body = form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish();
            request = request
                .header("origin", &self.origin)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(body);
        }
        let response = request.send().await.unwrap();
        let header = |name: &str| -> Vec<String> {
            response
                .headers()
                .get_all(name)
                .iter()
                .filter_map(|v| v.to_str().ok().map(str::to_owned))
                .collect()
        };
        let location = header("location").into_iter().next();
        // `name=value` of every Set-Cookie, for the next request's Cookie header.
        let cookies = header("set-cookie")
            .iter()
            .filter_map(|c| c.split(';').next().map(str::to_owned))
            .collect();
        let status = response.status().as_u16();
        let body = response.text().await.unwrap();
        Answer {
            status,
            location,
            cookies,
            body,
        }
    }
}

/// Spec p1/09b C18 (finding 4) in the all-in-one binary: a revoked grant's access token gets its
/// marker at `$KV.KN_REVOCATIONS.j.<jti>` through kn-identity's own outbox and relay, which `kn
/// serve` runs next to core's. The admin gets first access by claim link (Q9), signs in with the
/// code flow and revokes the access token at `/oauth2/revoke`; the marker arrives with spec 10's
/// values and kn-identity's outbox drains with no dead row.
#[sqlx::test(migrations = false)]
async fn identity_markers_are_relayed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(migrated.status.success(), "{}", migrated.status);
    let port = free_port();
    let origin = format!("http://localhost:{port}");

    // `kn bootstrap --claim-link-out`: the tenant, its admin, and the admin's claim link.
    let link_file = std::env::temp_dir().join(format!("kn-claim-link-{}", Uuid::now_v7()));
    let bootstrapped = kn()
        .arg("bootstrap")
        .arg("--claim-link-out")
        .arg(&link_file)
        .env("DATABASE_URL", &url)
        .env("KELTA_AUTH_ISSUER_URI", &origin)
        .env("KN_BOOTSTRAP_TENANT_SLUG", SLUG)
        .env("KN_BOOTSTRAP_TENANT_NAME", "Acme")
        .env("KN_BOOTSTRAP_ADMIN_EMAIL", ADMIN_EMAIL)
        .output()
        .unwrap();
    assert!(
        bootstrapped.status.success(),
        "{}\n{}",
        bootstrapped.status,
        String::from_utf8_lossy(&bootstrapped.stderr)
    );
    let link = std::fs::read_to_string(&link_file).unwrap();
    std::fs::remove_file(&link_file).unwrap();
    let token = link
        .trim()
        .strip_prefix(&format!("{origin}/{SLUG}/claim#"))
        .expect("a claim link of the tenant issuer")
        .to_owned();
    let tenant: String = sqlx::query_scalar("SELECT id::text FROM tenant WHERE slug = $1")
        .bind(SLUG)
        .fetch_one(&mut tdb.admin().await)
        .await
        .unwrap();

    let signer = TestSigner::new();
    let serve = Serve::start(&url, &nats, port, &signer, "warn");
    wait_for("readiness", Duration::from_secs(60), || {
        status(port, "/actuator/health/readiness") == Some(200)
    });
    let edge = Edge {
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap(),
        origin: origin.clone(),
        signer,
        tenant: tenant.parse().unwrap(),
    };

    // First access: the claim page's form, posted with the token from the link's fragment.
    let claim = format!("/{SLUG}/claim");
    let claimed = edge
        .send(
            "POST",
            &claim,
            &[],
            Some(&[
                ("token", &token),
                ("newPassword", ADMIN_PASSWORD),
                ("confirmPassword", ADMIN_PASSWORD),
            ]),
        )
        .await;
    assert_eq!(claimed.status, 200, "{}", claimed.body);

    // The code flow: authorize, the sign-in form, the code, the tokens.
    let authorize = format!(
        "/{SLUG}/oauth2/authorize?{}",
        form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("response_type", "code"),
                ("client_id", CLIENT),
                ("redirect_uri", REDIRECT),
                ("scope", "openid profile email"),
                ("state", "s1"),
                ("nonce", "n1"),
                ("code_challenge", CHALLENGE),
                ("code_challenge_method", "S256"),
            ])
            .finish()
    );
    let mut jar = Vec::new();
    let started = edge.send("GET", &authorize, &jar, None).await;
    assert_eq!(started.status, 302, "{}", started.body);
    jar.extend(started.cookies.iter().cloned());
    let auth_request = started.location_param("auth_request");
    let login = started
        .location
        .as_deref()
        .unwrap()
        .strip_prefix(&origin)
        .unwrap()
        .to_owned();
    let page = edge.send("GET", &login, &jar, None).await;
    assert_eq!(page.status, 200, "{}", page.body);
    jar.extend(page.cookies.iter().cloned());
    let signed_in = edge
        .send(
            "POST",
            &format!("/{SLUG}/login"),
            &jar,
            Some(&[
                ("auth_request", &auth_request),
                ("authorize_url", &authorize),
                ("username", ADMIN_EMAIL),
                ("password", ADMIN_PASSWORD),
            ]),
        )
        .await;
    assert_eq!(signed_in.status, 303, "{}", signed_in.body);
    let code = signed_in.location_param("code");
    let token_path = format!("/{SLUG}/oauth2/token");
    let redeemed = edge
        .send(
            "POST",
            &token_path,
            &[],
            Some(&[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", REDIRECT),
                ("client_id", CLIENT),
                ("code_verifier", VERIFIER),
            ]),
        )
        .await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
    let tokens: Value = serde_json::from_str(&redeemed.body).unwrap();
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    let claims: Value = {
        use base64::Engine as _;
        let payload = access.split('.').nth(1).unwrap();
        serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .unwrap(),
        )
        .unwrap()
    };
    let jti = claims["jti"].as_str().unwrap().to_owned();

    // Revocation ends the grant; kn-identity's relay publishes the access token's marker.
    let revoked = edge
        .send(
            "POST",
            &format!("/{SLUG}/oauth2/revoke"),
            &[],
            Some(&[("client_id", CLIENT), ("token", &access)]),
        )
        .await;
    assert_eq!(revoked.status, 200, "{}", revoked.body);
    let client = kn_nats::Nats::connect(&nats.config(), "kn-test", kn_nats::NatsOptions::default()).unwrap();
    client.wait_connected(Duration::from_secs(10)).await.unwrap();
    let bucket = client.jetstream().get_key_value(KN_REVOCATIONS.name).await.unwrap();
    let key = format!("j.{jti}");
    let deadline = Instant::now() + Duration::from_secs(30);
    let marker = loop {
        if let Some(value) = bucket.get(&key).await.unwrap() {
            break serde_json::from_slice::<Value>(&value).unwrap();
        }
        assert!(Instant::now() < deadline, "no marker at {key}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let exp_ms = claims["exp"].as_i64().unwrap() * 1000;
    assert!(
        (marker["expiresAtMs"].as_i64().unwrap() - (exp_ms + 120_000)).abs() < 1000,
        "{marker}"
    );
    assert!(marker["revokedAtMs"].as_i64().is_some(), "{marker}");

    // kn-identity's own outbox (schema `identity`) drained, with no dead row.
    let mut admin = tdb.admin().await;
    for (table, sql) in [
        ("identity.outbox", "SELECT count(*) FROM identity.outbox"),
        ("identity.outbox_dead", "SELECT count(*) FROM identity.outbox_dead"),
    ] {
        let rows: i64 = sqlx::query_scalar(sql).fetch_one(&mut admin).await.unwrap();
        assert_eq!(rows, 0, "{table}");
    }
    serve.stop();
}
