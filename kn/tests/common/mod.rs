//! What the integration tests that run the real `kn` binary share: the child processes, the
//! values `kn serve` needs, and a client that reaches every service only through the edge on
//! `SERVER_PORT`, as a browser or an API client does (spec p1/10). Nothing here signs a
//! `Kn-Assertion`: the edge strips a client's and signs its own.

#![allow(dead_code, unreachable_pub, clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use kn_db::testing::TestDatabase;
use kn_nats::testing::NatsServer;
use serde_json::Value;
use uuid::Uuid;

pub const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
pub const INTERNAL_TOKEN: &str = "dev-internal-token-0123456789abcdef";
pub const HASH_KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

/// Decode a public resource ID before comparing it with claims or using it in SQL.
pub fn decode_wire_id(prefix: &str, value: &Value) -> Uuid {
    kn_wire_id::decode_as(kn_wire_id::Prefix::parse(prefix).unwrap(), value.as_str().unwrap()).unwrap()
}

pub fn kn() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kn"));
    command.env_clear();
    command
}

/// The app role's `DATABASE_URL` for a test database.
pub fn database_url(tdb: &TestDatabase) -> String {
    tdb.database().connect_url().expose().to_string()
}

/// `kn migrate` with nothing but `DATABASE_URL` and `NATS_URL` (spec p1/02, C15).
pub fn migrate(url: &str, nats: &NatsServer) -> Output {
    kn().arg("migrate")
        .env("DATABASE_URL", url)
        .env("NATS_URL", nats.url())
        .output()
        .unwrap()
}

/// A `SERVER_PORT` for a `kn serve` child, free when picked. The child binds it seconds later,
/// so the port must be one the OS never hands out in between: every `kn serve` binds its
/// loopback listener on an ephemeral port (`127.0.0.1:0`), and so does every outgoing connection.
/// A port from the ephemeral range, picked with `bind(0)` and released, could go to another
/// test's loopback listener; this test's child would then fail to bind, and its readiness and
/// requests would reach the other process's loopback listener, which has no edge (core's
/// `No handler for POST /auth/acme/claim`). So the port is drawn at random from below the
/// ephemeral range (Linux's `ip_local_port_range`, 32768 by default; 49152 on macOS) and above
/// none of Kubernetes' NodePort range (30000–32767).
pub fn free_port() -> u16 {
    const LOW: u16 = 20_000;
    let ephemeral = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        .ok()
        .and_then(|range| range.split_whitespace().next()?.parse::<u16>().ok())
        .unwrap_or(32_768);
    let high = ephemeral.min(30_000);
    assert!(
        high > LOW + 1_000,
        "the ephemeral range starts at {ephemeral}: no room below it"
    );
    for _ in 0..1_000 {
        let span = u128::from(high - LOW);
        let port = LOW + u16::try_from(Uuid::new_v4().as_u128() % span).unwrap();
        // Free on both addresses `kn serve` and its clients use.
        if TcpListener::bind(("0.0.0.0", port)).is_ok() && TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free port in {LOW}..{high}");
}

/// The platform value of setting `key`, written before `kn serve` starts: every service's
/// `settings load` startup task reads it, and readiness waits for each of them. A value written
/// through the API after start reaches core at once (its own echo) but kn-identity only when the
/// config broadcast arrives, so a call made right after the write can still find it unset.
pub async fn seed_platform_setting(tdb: &TestDatabase, key: &str, value: &Value) {
    sqlx::query(
        "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
         VALUES ($1, 'platform', $2, $3::jsonb, now()) \
         ON CONFLICT (scope, tier_id, key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(Uuid::now_v7())
    .bind(key)
    .bind(value.to_string())
    .execute(&mut tdb.admin().await)
    .await
    .unwrap();
}

/// `GET path` over a fresh connection; the status code, or `None` when nothing answers.
pub fn status(port: u16, path: &str) -> Option<u16> {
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

pub fn wait_for(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < timeout, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The origin clients use: the edge's public listener on `port`.
pub fn origin(port: u16) -> String {
    format!("http://localhost:{port}")
}

/// The issuer base: the edge's origin under `/auth`, as on the dev stack. An issuer base without
/// a path would take the whole host, and core's routes would be unreachable on it (spec p1/10 →
/// Matching 1).
pub fn issuer_base(port: u16) -> String {
    format!("{}/auth", origin(port))
}

/// Every value `kn serve` needs on `port`, with a fresh edge signing key and no
/// `KN_ASSERTION_PUBLIC_KEYS`: the in-process services trust the edge's key alone.
pub fn serve_vars(url: &str, nats: &NatsServer, port: u16) -> Vec<(&'static str, String)> {
    vec![
        ("DATABASE_URL", url.to_owned()),
        ("NATS_URL", nats.url()),
        ("KELTA_ENCRYPTION_KEY", KEY.to_owned()),
        ("KN_INTERNAL_TOKEN", INTERNAL_TOKEN.to_owned()),
        ("KELTA_AUTH_ISSUER_URI", issuer_base(port)),
        ("JWK_SET", kn_identity::keys::testing::jwk_set()),
        ("KN_IDENTITY_HASH_KEY", HASH_KEY.to_owned()),
        ("SERVER_PORT", port.to_string()),
        (
            "KN_EDGE_ASSERTION_SIGNING_KEY",
            kn_edge_core::testing::signing_key_pem(),
        ),
    ]
}

/// A `kn serve` child process; its stdout (the log) is read line by line. Dropping it kills a
/// child that is still running, so a failed test leaves no process behind.
pub struct Serve {
    child: Option<Child>,
    logged: mpsc::Receiver<String>,
    pub seen: Vec<String>,
}

impl Serve {
    /// `kn serve` with [`serve_vars`] and the log filter `log`.
    pub fn start(url: &str, nats: &NatsServer, port: u16, log: &str) -> Self {
        Self::start_with_issuer(url, nats, port, port, log)
    }

    /// A replica on a distinct public port sharing another replica's advertised issuer.
    pub fn start_with_issuer(url: &str, nats: &NatsServer, port: u16, issuer_port: u16, log: &str) -> Self {
        Self::start_with_env(url, nats, port, issuer_port, log, &[])
    }

    /// [`Serve::start_with_issuer`] with `extra` values on top of [`serve_vars`].
    pub fn start_with_env(
        url: &str,
        nats: &NatsServer,
        port: u16,
        issuer_port: u16,
        log: &str,
        extra: &[(&str, String)],
    ) -> Self {
        let mut child = kn()
            .arg("serve")
            .envs(serve_vars(url, nats, port))
            .env("KELTA_AUTH_ISSUER_URI", issuer_base(issuer_port))
            .env("KN_LOG", log)
            .envs(extra.iter().map(|(name, value)| (*name, value.as_str())))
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

    /// `kn serve` on `port`, ready: every startup task of Core, Identity, Notify and the edge done.
    pub fn ready(url: &str, nats: &NatsServer, port: u16) -> Self {
        let mut serve = Self::start(url, nats, port, "warn");
        serve.wait_ready(port);
        serve
    }

    /// Waits until readiness on `port` answers `200` while this child runs. A child that exited
    /// (it could not bind `port`, say) fails the test with its log at once: whatever answers on
    /// `port` then is another process.
    pub fn wait_ready(&mut self, port: u16) {
        let started = Instant::now();
        loop {
            self.fail_if_exited(port);
            if status(port, "/actuator/health/readiness") == Some(200) {
                // The child may have lost the port just before another listener answered.
                self.fail_if_exited(port);
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(90),
                "timed out waiting for readiness on {port}; serve logged:\n{}",
                self.tail()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn fail_if_exited(&mut self, port: u16) {
        let exited = self.child.as_mut().and_then(|child| child.try_wait().unwrap());
        if let Some(code) = exited {
            panic!(
                "serve on {port} exited ({code}) before ready; its log:\n{}",
                self.tail()
            );
        }
    }

    /// The last 40 lines serve logged.
    fn tail(&mut self) -> String {
        // The reader thread may still hold the last lines: take them, for at most two seconds.
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            match self.logged.recv_timeout(Duration::from_millis(200)) {
                Ok(line) => self.seen.push(line),
                Err(_) => break,
            }
        }
        let from = self.seen.len().saturating_sub(40);
        self.seen[from..].join("\n")
    }

    /// Reads the log until `done` holds for every line logged so far.
    pub fn wait_for_log(&mut self, what: &str, timeout: Duration, done: impl Fn(&[String]) -> bool) {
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

    /// Bounded existing authorization audit diagnostics, without dumping service logs or credentials.
    pub fn authorization_diagnostics(&mut self) -> Vec<Value> {
        self.seen.extend(self.logged.try_iter());
        self.seen
            .iter()
            .filter_map(|line| {
                let value: Value = serde_json::from_str(line).ok()?;
                let fields = value.get("fields").unwrap_or(&value);
                let event = fields.get("event")?.as_str()?;
                if !matches!(event, "authz.error" | "authz.denied") {
                    return None;
                }
                let mut safe = serde_json::Map::new();
                for key in ["event", "route", "diagnostics", "permission", "forbid"] {
                    if let Some(value) = fields.get(key) {
                        safe.insert(key.to_owned(), value.clone());
                    }
                }
                Some(Value::Object(safe))
            })
            .take(20)
            .collect()
    }

    /// SIGTERM: serve shuts down and exits `0`.
    pub fn stop(mut self) {
        let mut child = self.child.take().unwrap();
        let ok = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap()
            .success();
        assert!(ok, "kill -TERM failed");
        let code = child.wait().unwrap().code();
        if code != Some(0) {
            self.seen.extend(self.logged.try_iter());
            let tail = self.seen.len().saturating_sub(40);
            panic!(
                "serve exited {code:?} on SIGTERM; its last lines:\n{}",
                self.seen[tail..].join("\n")
            );
        }
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        // A failed test shows what serve logged (`KN_LOG`; no secret reaches a log), so a flake
        // names its cause.
        if std::thread::panicking() && self.child.is_some() {
            eprintln!("serve logged, last lines:\n{}", self.tail());
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The seeded platform SPA client and a callback it accepts for the tenant `acme` (spec p1/09a →
/// Clients), with RFC 7636's example PKCE pair.
pub const SLUG: &str = "acme";
pub const CLIENT: &str = "kelta-platform";
pub const REDIRECT: &str = "http://localhost:5173/acme/auth/callback";
pub const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
pub const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
pub const ADMIN_EMAIL: &str = "admin@example.test";
pub const ADMIN_PASSWORD: &str = "orbit lantern meadow cobalt 42";

/// `kn bootstrap --claim-link-out` before `kn serve` on `port` starts: the tenant `acme`, its
/// admin (the platform admin), and the token of the admin's claim link (from its fragment).
pub fn bootstrap_with_claim_link(url: &str, port: u16) -> String {
    let link_file = std::env::temp_dir().join(format!("kn-claim-link-{}", Uuid::now_v7()));
    let bootstrapped = kn()
        .arg("bootstrap")
        .arg("--claim-link-out")
        .arg(&link_file)
        .env("DATABASE_URL", url)
        .env("KELTA_AUTH_ISSUER_URI", issuer_base(port))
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
    link.trim()
        .strip_prefix(&format!("{}/{SLUG}/claim#", issuer_base(port)))
        .expect("a claim link of the tenant issuer")
        .to_owned()
}

/// One answer of [`Client::send`].
pub struct Answer {
    pub status: u16,
    pub location: Option<String>,
    pub cookies: Vec<String>,
    pub body: String,
}

impl Answer {
    /// A query parameter of the `Location` header.
    pub fn location_param(&self, name: &str) -> String {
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

/// A browser or API client of `kn serve`: every request goes to the edge's public listener.
pub struct Client {
    http: reqwest::Client,
    pub origin: String,
}

impl Client {
    pub fn new(port: u16) -> Self {
        Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap(),
            origin: origin(port),
        }
    }

    /// `path` under the tenant issuer `acme`, as the edge serves it: `/auth/acme{rest}`.
    pub fn issuer_path(rest: &str) -> String {
        format!("/auth/{SLUG}{rest}")
    }

    /// One request with `headers`, the cookies of `jar`, and the issuer's `Origin` on a form
    /// post, as a browser on the sign-in page sends it.
    pub async fn send_with(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        jar: &[String],
        form: Option<&[(&str, &str)]>,
    ) -> Answer {
        let mut request = self
            .http
            .request(method.parse().unwrap(), format!("{}{path}", self.origin));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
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

    pub async fn send(&self, method: &str, path: &str, jar: &[String], form: Option<&[(&str, &str)]>) -> Answer {
        self.send_with(method, path, &[], jar, form).await
    }

    /// `GET path` with `Authorization: Bearer <token>`.
    pub async fn get_as(&self, token: &str, path: &str) -> Answer {
        let bearer = format!("Bearer {token}");
        self.send_with("GET", path, &[("authorization", &bearer)], &[], None)
            .await
    }

    /// First access (spec p1/09b Q9): the claim page's form, posted with the token from the link's
    /// fragment and [`ADMIN_PASSWORD`]. A `503` ("Please try again in a moment": the password
    /// hasher's limit, which a loaded CI node reaches) is retried for up to 30 seconds, as a person
    /// would.
    pub async fn claim(&self, token: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut attempt = 1;
        loop {
            let claimed = self
                .send(
                    "POST",
                    &Self::issuer_path("/claim"),
                    &[],
                    Some(&[
                        ("token", token),
                        ("newPassword", ADMIN_PASSWORD),
                        ("confirmPassword", ADMIN_PASSWORD),
                    ]),
                )
                .await;
            if claimed.status == 503 && std::time::Instant::now() < deadline {
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
            assert_eq!(claimed.status, 200, "attempt {attempt}: {}", claimed.body);
            return;
        }
    }

    /// `GET path`, asked again for up to 30 seconds while the answer is a `503` (a page that fails
    /// closed when a loaded CI node's core call times out).
    pub async fn get_when_ready(&self, path: &str, jar: &[String]) -> Answer {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let answer = self.send("GET", path, jar, None).await;
            if answer.status != 503 || std::time::Instant::now() >= deadline {
                return answer;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    /// The code flow for the admin of `acme`: authorize, the sign-in form, the code, the tokens.
    /// The access token and its claims.
    pub async fn sign_in(&self) -> (String, Value) {
        self.sign_in_at(REDIRECT).await
    }

    /// [`Client::sign_in`], returning to `redirect`.
    pub async fn sign_in_at(&self, redirect: &str) -> (String, Value) {
        let authorize = Self::issuer_path(&format!(
            "/oauth2/authorize?{}",
            form_urlencoded::Serializer::new(String::new())
                .extend_pairs([
                    ("response_type", "code"),
                    ("client_id", CLIENT),
                    ("redirect_uri", redirect),
                    ("scope", "openid profile email"),
                    ("state", "s1"),
                    ("nonce", "n1"),
                    ("code_challenge", CHALLENGE),
                    ("code_challenge_method", "S256"),
                ])
                .finish()
        ));
        let mut jar = Vec::new();
        let started = self.get_when_ready(&authorize, &jar).await;
        assert_eq!(started.status, 302, "{}", started.body);
        jar.extend(started.cookies.iter().cloned());
        let auth_request = started.location_param("auth_request");
        let login = started
            .location
            .as_deref()
            .unwrap()
            .strip_prefix(&self.origin)
            .unwrap()
            .to_owned();
        let page = self.get_when_ready(&login, &jar).await;
        assert_eq!(page.status, 200, "{}", page.body);
        jar.extend(page.cookies.iter().cloned());
        let signed_in = self
            .send(
                "POST",
                &Self::issuer_path("/login"),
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
        let redeemed = self
            .send(
                "POST",
                &Self::issuer_path("/oauth2/token"),
                &[],
                Some(&[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("redirect_uri", redirect),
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
        (access, claims)
    }
}
