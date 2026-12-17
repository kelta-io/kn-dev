//! Kn-dev spec p6/10 on the core process: approved hosts, APIs and their derived tools through the
//! record routes and the config engine, and flows whose tasks call an operation, run by the
//! process's own job workers against a local HTTPS API.
//!
//! The API serves the test-only certificate, whose names are `localhost` and `stand-in.test`; the
//! process's resolver seam (`Wiring.module_lookup`, which the api tools share) answers
//! [`HOST`] with `127.0.0.1`, and the platform's `apis.call.private-hosts` lists `HOST:<port>`, as
//! the test stacks list their stand-in. Every other name resolves to [`PRIVATE`]. The `api_calls`
//! cases' bodies are here (`bodies`); `api_calls::tests` names them as the spec's test map does.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::time::Instant;

use futures::future::BoxFuture;
use kn_egress::Lookup;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// The API's host: a name of the test certificate, approved and listed as a private host.
pub(crate) const HOST: &str = "stand-in.test";
/// A host approved by the tenant, in no private-host list, that resolves to [`PRIVATE`].
pub(crate) const BLOCKED: &str = "blocked.stand-in.test";
/// Where every name but [`HOST`] resolves.
pub(crate) const PRIVATE: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));

const EGRESS: &str = "egress-hosts";
const APIS: &str = "apis";

/// One answer of the API.
#[derive(Clone, Debug)]
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) content_type: &'static str,
    pub(crate) body: Vec<u8>,
    pub(crate) delay: Duration,
}

impl Answer {
    pub(crate) fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: body.to_string().into_bytes(),
            delay: Duration::ZERO,
        }
    }

    pub(crate) fn after(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

/// A request the API read: its head (request line and headers) and its body.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    pub(crate) head: String,
    pub(crate) body: String,
}

impl Seen {
    /// The value of header `name` (case-insensitive).
    pub(crate) fn header(&self, name: &str) -> Option<String> {
        self.head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim().eq_ignore_ascii_case(name).then(|| value.trim().to_owned())
        })
    }

    /// The request target (path and query).
    pub(crate) fn target(&self) -> String {
        self.head.split_whitespace().nth(1).unwrap_or_default().to_owned()
    }
}

/// The local HTTPS API: answers by path (without the query), `200 {}` for any other path, one
/// request per connection; records every request.
#[derive(Clone)]
pub(crate) struct Api {
    pub(crate) port: u16,
    answers: Arc<Mutex<HashMap<String, Answer>>>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Api {
    async fn start() -> Self {
        let acceptor = crate::testing::localhost_acceptor();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let api = Self {
            port,
            answers: Arc::default(),
            seen: Arc::default(),
        };
        let served = api.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let (acceptor, served) = (acceptor.clone(), served.clone());
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut bytes = Vec::new();
                    let mut buf = [0u8; 4096];
                    let end = loop {
                        if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                            break at + 4;
                        }
                        match tls.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => bytes.extend_from_slice(&buf[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
                    let mut seen = Seen {
                        head,
                        body: String::new(),
                    };
                    let length: usize = seen.header("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
                    while bytes.len() < end + length {
                        match tls.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => bytes.extend_from_slice(&buf[..n]),
                        }
                    }
                    seen.body = String::from_utf8_lossy(&bytes[end..]).into_owned();
                    let target = seen.target();
                    let path = target.split('?').next().unwrap_or_default().to_owned();
                    served.seen.lock().unwrap().push(seen);
                    let answer = served
                        .answers
                        .lock()
                        .unwrap()
                        .get(&path)
                        .cloned()
                        .unwrap_or_else(|| Answer::json(200, json!({})));
                    tokio::time::sleep(answer.delay).await;
                    let head = format!(
                        "HTTP/1.1 {} X\r\ncontent-type: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        answer.status,
                        answer.content_type,
                        answer.body.len()
                    );
                    let _ = tls.write_all(head.as_bytes()).await;
                    let _ = tls.write_all(&answer.body).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        api
    }

    pub(crate) fn answer(&self, path: &str, answer: Answer) {
        self.answers.lock().unwrap().insert(path.to_owned(), answer);
    }

    pub(crate) fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// The requests once there are at least `n`.
    pub(crate) async fn seen_at_least(&self, n: usize) -> Vec<Seen> {
        for _ in 0..300 {
            let seen = self.seen();
            if seen.len() >= n {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the API never saw {n} requests: {:?}", self.seen());
    }
}

/// [`HOST`] is `127.0.0.1`; every other name is [`PRIVATE`].
#[derive(Clone)]
struct Resolves;

impl Lookup for Resolves {
    fn lookup(&self, host: String, _port: u16) -> BoxFuture<'static, io::Result<Vec<IpAddr>>> {
        let ip = if host == HOST {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            PRIVATE
        };
        Box::pin(async move { Ok(vec![ip]) })
    }
}

/// A request to `path` signed with `amr` (`oidc`: a session; `pat`).
pub(crate) async fn as_amr(
    h: &Harness,
    method: Method,
    path: &str,
    tenant: &T,
    user: Uuid,
    amr: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let now = jiff::Timestamp::now().as_second();
    let assertion = h.running.sign_bound(&json!({
        "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
        "tid": tenant.uuid().to_string(), "sub": user.to_string(), "amr": amr,
        "htm": method.as_str(), "htu": path,
    }));
    let mut request = h
        .http
        .request(method, h.running.url(path))
        .header(kn_service::assertion::HEADER, assertion);
    if let Some(body) = body {
        request = request
            .header("content-type", "application/vnd.api+json")
            .body(body.to_string());
    }
    read(request.send().await.unwrap()).await
}

impl Harness {
    /// With platform settings and `lookup` as the resolver of module and api calls.
    async fn with_lookup(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        settings: &[(&str, &str)],
        lookup: core_modules::call::SharedLookup,
    ) -> Self {
        let tdb = provisioned(pool, connect, settings).await;
        let db = tdb.db();
        let outbound = crate::testing::outbound(core_modules::native::NativeAddresses::none());
        Self::on(tdb, db, false, outbound, Some(lookup)).await
    }
}

/// A harness whose API is up, with its host approvable and listed.
pub(crate) struct Fixture {
    pub(crate) h: Harness,
    pub(crate) api: Api,
}

/// One operation: `GET /items/{id}` with an optional query `tag` and header `X-Tag`.
pub(crate) fn get_item() -> Value {
    json!({"key": "get-item", "displayName": "Get item", "method": "GET", "path": "/items/{id}",
        "parameters": {
            "path": {"type": "object", "required": ["id"], "properties": {"id": {"type": "string"}}},
            "query": {"type": "object", "properties": {"tag": {"type": "string"}}},
            "headers": {"type": "object", "properties": {"X-Tag": {"type": "string"}}}},
        "response": {"schema": {"type": "object"}}})
}

/// One operation: `POST /items` with a JSON body.
pub(crate) fn create_item() -> Value {
    json!({"key": "create-item", "displayName": "Create item", "method": "POST", "path": "/items",
        "body": {"type": "object"}, "response": {"schema": {"type": "object"}}})
}

/// One task state calling `tool` with `parameters`, its result at `$.result`, plus `task`'s members.
pub(crate) fn call(tool: &str, parameters: Value, task: Value) -> Value {
    let mut state = json!({"type": "task", "tool": tool, "parameters": parameters,
        "resultPath": "$.result", "end": true});
    if let (Some(state), Value::Object(task)) = (state.as_object_mut(), task) {
        state.extend(task);
    }
    json!({"startAt": "Call", "states": {"Call": state}})
}

impl Fixture {
    /// The fixture, with platform settings `extra` besides the API's.
    pub(crate) async fn new(pool: PgPoolOptions, connect: PgConnectOptions, extra: &[(&str, &str)]) -> Self {
        Self::build(pool, connect, extra, false).await
    }

    /// [`Self::new`]; with `allow_blocked`, `net.egress.allowed-hosts` lists `BLOCKED:<port>`.
    pub(crate) async fn build(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        extra: &[(&str, &str)],
        allow_blocked: bool,
    ) -> Self {
        let api = Api::start().await;
        let ports = format!("[443, {}]", api.port);
        let private = format!("[\"{HOST}:{}\"]", api.port);
        let allowed = format!("[\"{BLOCKED}:{}\"]", api.port);
        let mut settings = vec![
            ("net.egress.allowed-ports", ports.as_str()),
            ("apis.call.private-hosts", private.as_str()),
        ];
        if allow_blocked {
            settings.push(("net.egress.allowed-hosts", allowed.as_str()));
        }
        settings.extend_from_slice(extra);
        let lookup = core_modules::call::SharedLookup(Arc::new(Resolves));
        let h = Harness::with_lookup(pool, connect, &settings, lookup).await;
        Self { h, api }
    }

    pub(crate) fn tenant(&self) -> &T {
        &self.h.a
    }

    /// `https://<host>:<port>/v1`.
    pub(crate) fn base(&self, host: &str) -> String {
        format!("https://{host}:{}/v1", self.api.port)
    }

    /// Approves `host` on the API's port as the admin, in a session: the item's id.
    pub(crate) async fn approve(&self, host: &str) -> String {
        let t = self.tenant();
        let body = create_body(
            EGRESS,
            json!({"host": host, "port": self.api.port, "description": "Test API"}),
        );
        let (status, body) = as_amr(
            &self.h,
            Method::POST,
            &api_path(t, EGRESS),
            t,
            t.admin,
            "oidc",
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// A credential `name` of `kind` bound to `base`, with `properties` and `secret`.
    pub(crate) async fn credential(
        &self,
        name: &str,
        kind: &str,
        base: &str,
        properties: Value,
        secret: Value,
    ) -> String {
        let t = self.tenant();
        let mut properties = properties;
        properties["baseUrl"] = json!(base);
        let (status, body) = self
            .h
            .post(
                t,
                t.admin,
                "credentials",
                json!({"name": name, "credentialType": kind, "properties": properties, "secret": secret}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// An API `name` at `base` with `operations` and `credential`: its id.
    pub(crate) async fn api_item(&self, name: &str, base: &str, credential: Option<&str>, operations: Value) -> String {
        let t = self.tenant();
        let mut attributes = json!({"name": name, "displayName": name, "baseUrl": base, "operations": operations});
        if let Some(credential) = credential {
            attributes["credential"] = json!(credential);
        }
        let (status, body) = self.h.post(t, t.admin, APIS, attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// An active manual flow `name` with `definition`: its id.
    pub(crate) async fn flow(&self, name: &str, definition: Value) -> String {
        let t = self.tenant();
        let body = json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
            "definition": definition, "active": true});
        let (status, body) = self.h.post(t, t.admin, "flows", body).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// Launches `flow` as the admin with `input`: the run's id.
    pub(crate) async fn launch(&self, flow: &str, input: Value) -> String {
        let t = self.tenant();
        let body = json!({"data": {"type": "flow-runs", "attributes": {"input": input},
            "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
        let (status, body) = self
            .h
            .call(Method::POST, &api_path(t, "flow-runs"), t, Some(t.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// Run `id`'s attributes.
    pub(crate) async fn run(&self, id: &str) -> Value {
        let t = self.tenant();
        let (status, body) = self.h.get(&api_path(t, &format!("flow-runs/{id}")), t, t.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"].clone()
    }

    /// Run `id`'s attributes once it ended.
    pub(crate) async fn ended(&self, id: &str) -> Value {
        for _ in 0..400 {
            let run = self.run(id).await;
            if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&run["status"].as_str().unwrap_or_default()) {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the run {id} did not end");
    }

    /// Run `id`'s step log, as its admin reads it.
    pub(crate) async fn steps(&self, id: &str) -> Value {
        let t = self.tenant();
        let (status, body) = self
            .h
            .get(&api_path(t, &format!("flow-runs/{id}/steps")), t, t.admin)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// The approved host, an API `name` on it with `operations` and `credential`, and a flow
    /// calling `tool_op` with `parameters`: the flow's id.
    pub(crate) async fn calling(&self, name: &str, credential: Option<&str>, parameters: Value, task: Value) -> String {
        let base = self.base(HOST);
        self.api_item(name, &base, credential, json!([get_item(), create_item()]))
            .await;
        let operation = if parameters.get("body").is_some() {
            "create-item"
        } else {
            "get-item"
        };
        let tool = core_metadata::apis::tool_key(name, operation);
        self.flow(&format!("{name}-flow"), call(&tool, parameters, task)).await
    }

    async fn admin_sql(&self, sql: &'static str) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query(sql).execute(&mut admin).await.unwrap();
    }

    async fn deferrals(&self, run: &str) -> i32 {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_scalar("SELECT deferrals FROM flow_run WHERE id = $1::uuid")
            .bind(run)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// Makes the run's pending step job due now (not its deadline job).
    async fn due_now(&self, run: &str) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query(
            "UPDATE job_queue SET run_at = now() WHERE payload->>'runId' = $1 AND payload ? 'token' AND lease IS NULL",
        )
        .bind(run)
        .execute(&mut admin)
        .await
        .unwrap();
    }

    /// The `attempts` of the run's pending step jobs (not its deadline job).
    async fn job_attempts(&self, run: &str) -> Vec<i32> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_scalar("SELECT attempts FROM job_queue WHERE payload->>'runId' = $1 AND payload ? 'token'")
            .bind(run)
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }

    /// Waits until the run was deferred at least once.
    async fn deferred(&self, run: &str) {
        for _ in 0..200 {
            if self.deferrals(run).await > 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the run {run} was never deferred: {}", self.run(run).await);
    }
}

fn error_name(run: &Value) -> &str {
    run["error"]["name"].as_str().unwrap_or_default()
}

/// A profile of `a` named `name` holding `permissions`, and a user on it.
async fn user_with(h: &Harness, name: &str, email: &str, permissions: &[&str]) -> Uuid {
    let admin = h.a.admin;
    let (status, body) = h.post(&h.a, admin, "profiles", json!({"name": name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for permission in permissions {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.a, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    h.user(&h.a, email, name).await
}

/// Enables `config.apply.destructive-by-pat` for `tenant` (spec p2/31 R49).
pub(crate) async fn pat_consent(h: &Harness, tenant: &T) {
    let body = json!({"data": {"type": "setting-values", "attributes": {
        "key": "config.apply.destructive-by-pat", "scope": "tenant", "value": true}}});
    let (status, body) = as_amr(
        h,
        Method::POST,
        &format!("/{}/api/admin/setting-values", tenant.slug),
        tenant,
        tenant.admin,
        "oidc",
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

pub(crate) async fn audited(h: &Harness, tenant: &T, event_type: &str, expected: usize) -> Vec<Value> {
    let mut last = Vec::new();
    for _ in 0..100 {
        let mut admin = h.tdb.admin().await;
        last = sqlx::query_scalar(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 ORDER BY occurred_at, id",
        )
        .bind(tenant.uuid())
        .bind(event_type)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if last.len() >= expected {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{event_type}: {} of {expected}: {last:?}", last.len());
}

// --- Approved hosts (C2, C15, C17) ---

/// C15: approving a host needs `MANAGE_EGRESS`; `MANAGE_WORKFLOWS` alone does not.
#[sqlx::test(migrations = false)]
async fn egress_hosts_need_manage_egress(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    let author = user_with(
        h,
        "Flow Author",
        "author@tenant-a.example.com",
        &["API_ACCESS", "MANAGE_WORKFLOWS"],
    )
    .await;
    let body = create_body(EGRESS, json!({"host": HOST, "port": f.api.port}));
    let (status, body) = as_amr(
        h,
        Method::POST,
        &api_path(&h.a, EGRESS),
        &h.a,
        author,
        "oidc",
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_ne!(code(&body), "DESTRUCTIVE_NEEDS_SESSION", "{body}");
    f.approve(HOST).await;
}

/// C15: each of the three roles writes its part with its own permission only. A credential
/// manager writes a credential an API names, and an egress manager edits a host an API uses,
/// without the workflow permission (the closure of spec p2/24 must not lock them out).
#[sqlx::test(migrations = false)]
async fn three_roles_each_write_their_own_part(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    let egress = user_with(
        h,
        "Egress",
        "egress@tenant-a.example.com",
        &["API_ACCESS", "MANAGE_EGRESS"],
    )
    .await;
    // The keeper of the webhook suites: reading flows and users is what any credential write
    // asks (a webhook secret's run-as check, spec p3/05 C4), not the API's part.
    let keeper = h
        .on_profile(
            &h.a,
            "Keeper",
            &["API_ACCESS", "VIEW_CREDENTIALS", "MANAGE_CREDENTIALS"],
        )
        .await;
    let profile = h.profile(&h.a, "Keeper").await;
    for collection in ["users", "flows"] {
        let id = h.collection_id(&h.a, collection).await;
        let read = json!({"profileId": profile, "collectionId": id, "canRead": true});
        let (status, body) = h.post(&h.a, h.a.admin, "profile-object-permissions", read).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let author = user_with(
        h,
        "Author",
        "writer@tenant-a.example.com",
        &["API_ACCESS", "MANAGE_WORKFLOWS"],
    )
    .await;
    // Naming a credential reads it (its type and binding, never its secret), so the author who
    // names one also holds `VIEW_CREDENTIALS`, as an `oidc-providers` writer does.
    let namer = user_with(
        h,
        "Namer",
        "namer@tenant-a.example.com",
        &["API_ACCESS", "MANAGE_WORKFLOWS", "VIEW_CREDENTIALS"],
    )
    .await;
    let body = create_body(EGRESS, json!({"host": HOST, "port": f.api.port}));
    let (status, approved) = as_amr(
        h,
        Method::POST,
        &api_path(&h.a, EGRESS),
        &h.a,
        egress,
        "oidc",
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{approved}");
    let host = resource_id(&approved);
    let base = f.base(HOST);
    let credential = json!({"name": "shop-token", "credentialType": "bearer-token",
        "properties": {"baseUrl": base}, "secret": {"token": "keeper-token-value"}});
    let (status, created) = h.post(&h.a, keeper, "credentials", credential).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let credential = resource_id(&created);
    let open = json!({"name": "open", "displayName": "Open", "baseUrl": base, "operations": [get_item()]});
    let (status, body) = h.post(&h.a, author, APIS, open).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let api = json!({"name": "shop", "displayName": "Shop", "baseUrl": base, "credential": "shop-token",
        "operations": [get_item()]});
    let (status, body) = h.post(&h.a, author, APIS, api.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h.post(&h.a, namer, APIS, api).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .patch(
            &h.a,
            keeper,
            "credentials",
            &credential,
            json!({"secret": {"token": "next-token-value"}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path = api_path(&h.a, &format!("{EGRESS}/{host}"));
    let described = json!({"data": {"type": EGRESS, "id": host, "attributes": {"description": "The shop."}}});
    let (status, body) = as_amr(h, Method::PATCH, &path, &h.a, egress, "oidc", Some(described)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// C15: a PAT approves a host only with the tenant's consent to destructive PAT writes.
#[sqlx::test(migrations = false)]
async fn a_pat_adds_a_host_only_with_consent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    let body = create_body(EGRESS, json!({"host": HOST, "port": f.api.port}));
    let path = api_path(&h.a, EGRESS);
    let (status, refused) = as_amr(h, Method::POST, &path, &h.a, h.a.admin, "pat", Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(code(&refused), "DESTRUCTIVE_NEEDS_SESSION", "{refused}");
    pat_consent(h, &h.a).await;
    let (status, created) = as_amr(h, Method::POST, &path, &h.a, h.a.admin, "pat", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
}

/// C15, as built: a PAT's delete of an approved host keeps the consent every config delete asks
/// (spec p2/31 R49), and passes with it.
#[sqlx::test(migrations = false)]
async fn a_pat_may_delete_a_host(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    let id = f.approve(HOST).await;
    let path = api_path(&h.a, &format!("{EGRESS}/{id}"));
    let (status, refused) = as_amr(h, Method::DELETE, &path, &h.a, h.a.admin, "pat", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(code(&refused), "DESTRUCTIVE_NEEDS_SESSION", "{refused}");
    pat_consent(h, &h.a).await;
    let (status, body) = as_amr(h, Method::DELETE, &path, &h.a, h.a.admin, "pat", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// C17: an approval and a removal are each one audit entry with the host and port.
#[sqlx::test(migrations = false)]
async fn approving_and_removing_a_host_are_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    let id = f.approve(HOST).await;
    let expected = json!({"host": HOST, "port": f.api.port});
    assert_eq!(
        audited(h, &h.a, "egress-host.approved", 1).await,
        vec![expected.clone()]
    );
    let path = api_path(&h.a, &format!("{EGRESS}/{id}"));
    let (status, body) = as_amr(h, Method::DELETE, &path, &h.a, h.a.admin, "oidc", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(audited(h, &h.a, "egress-host.removed", 1).await, vec![expected]);
}

// --- Derived tools (C3) ---

/// C3: an API's derived `flow-tools` rows refuse a create, an update and a delete.
#[sqlx::test(migrations = false)]
async fn derived_rows_refuse_every_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    f.approve(HOST).await;
    f.api_item("shop", &f.base(HOST), None, json!([get_item()])).await;
    let key = core_metadata::apis::tool_key("shop", "get-item");
    let (status, body) = h
        .get(
            &api_path(&h.a, &format!("flow-tools?filter[key][eq]={key}")),
            &h.a,
            h.a.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = body["data"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"))
        .to_owned();
    let (status, body) = h
        .patch(&h.a, h.a.admin, "flow-tools", &id, json!({"displayName": "Changed"}))
        .await;
    assert!(status.is_client_error(), "{status} {body}");
    let (status, body) = h.delete(&h.a, h.a.admin, "flow-tools", &id).await;
    assert!(status.is_client_error(), "{status} {body}");
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "flow-tools",
            json!({"key": "api.shop.other", "displayName": "Other", "kind": "api-operation"}),
        )
        .await;
    assert!(status.is_client_error(), "{status} {body}");
}

/// A second core process on the harness's database and NATS.
async fn second_pod(h: &Harness) -> Running {
    let timeouts = core_settings::SettingsTimeouts::new(DbOptions::default());
    let served = h.tdb.db().with_timeouts(Arc::new(timeouts.clone()));
    let tenants = TenantRegistry::new(served.clone());
    let settings = crate::settings::over(&served, &tenants);
    timeouts.bind(settings.clone());
    let outbound = crate::testing::outbound(core_modules::native::NativeAddresses::none());
    let lookup = core_modules::call::SharedLookup(Arc::new(Resolves));
    let running = Running::start_with_lookup(served, h.nats.clone(), settings, tenants, outbound, Some(lookup)).await;
    running.wait_ready().await;
    running
}

/// A signed request to `pod`.
async fn on_pod(pod: &Running, method: Method, path: &str, tenant: &T, body: Option<Value>) -> (StatusCode, Value) {
    let assertion = pod.assertion(tenant.uuid(), Some(tenant.admin), method.as_str(), path);
    let mut request = reqwest::Client::new()
        .request(method, pod.url(path))
        .header(kn_service::assertion::HEADER, assertion);
    if let Some(body) = body {
        request = request
            .header("content-type", "application/vnd.api+json")
            .body(body.to_string());
    }
    read(request.send().await.unwrap()).await
}

/// C3, rule 3: an operation one pod adds is a tool another pod resolves once its `ConfigChanged`
/// arrived: a flow saved there names it.
#[sqlx::test(migrations = false)]
async fn a_second_pod_sees_a_new_operation_after_config_changed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    let pod = second_pod(h).await;
    f.approve(HOST).await;
    let id = f.api_item("shop", &f.base(HOST), None, json!([get_item()])).await;
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            APIS,
            &id,
            json!({"operations": [get_item(), create_item()]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tool = core_metadata::apis::tool_key("shop", "create-item");
    let flow = json!({"name": "on-pod-two", "displayName": "On pod two", "trigger": {"type": "manual", "config": {}},
        "definition": call(&tool, json!({"body": {"a": 1}}), json!({})), "active": true});
    let mut last = Value::Null;
    for _ in 0..100 {
        let (status, body) = on_pod(
            &pod,
            Method::POST,
            &api_path(&h.a, "flows"),
            &h.a,
            Some(create_body("flows", flow.clone())),
        )
        .await;
        if status == StatusCode::CREATED {
            return;
        }
        last = body;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the second pod never resolved {tool}: {last}");
}

/// C3, C7, rule 3: a host removed behind every pod's back is refused at call time on a second pod:
/// no pod holds an approval in memory.
#[sqlx::test(migrations = false)]
async fn a_second_pod_refuses_a_removed_host_after_config_changed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    let pod = second_pod(h).await;
    f.approve(HOST).await;
    let flow = f.calling("shop", None, json!({"path": {"id": "1"}}), json!({})).await;
    f.admin_sql("DELETE FROM egress_host").await;
    let body = json!({"data": {"type": "flow-runs", "attributes": {"input": {}},
        "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
    let (status, body) = on_pod(&pod, Method::POST, &api_path(&h.a, "flow-runs"), &h.a, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = f.ended(&resource_id(&body)).await;
    assert_eq!(error_name(&run), "Api.DestinationBlocked", "{run}");
    assert!(f.api.seen().is_empty(), "nothing was sent");
}

// --- Plans (C3, C15) ---

fn items_plan(items: Value) -> Value {
    json!({"data": {"type": "config-plans", "attributes": {"items": items}}})
}

/// C3, C15 (amending spec p2/31 R18): a plan step that creates an approved host is destructive.
#[sqlx::test(migrations = false)]
async fn a_plan_adding_an_egress_host_is_destructive(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    let items = json!([{"configType": EGRESS, "content": {"host": HOST, "port": f.api.port}}]);
    let path = format!("/{}/api/admin/config/plans", h.a.slug);
    let (status, plan) = as_amr(h, Method::POST, &path, &h.a, h.a.admin, "oidc", Some(items_plan(items))).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let steps = plan["data"]["attributes"]["steps"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let step = steps
        .iter()
        .find(|s| s.to_string().contains(EGRESS))
        .unwrap_or_else(|| panic!("{plan}"));
    assert_eq!(step["destructive"], true, "{plan}");
}

/// Plans `items` in a session and applies them with `amr`: the apply's answer.
async fn apply_items(f: &Fixture, items: Value, amr: &str) -> (StatusCode, Value) {
    let h = &f.h;
    let plans = format!("/{}/api/admin/config/plans", h.a.slug);
    let (status, plan) = as_amr(
        h,
        Method::POST,
        &plans,
        &h.a,
        h.a.admin,
        "oidc",
        Some(items_plan(items.clone())),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let plan = &plan["data"]["attributes"];
    let apply = json!({"data": {"type": "config-applies", "attributes": {"items": items,
        "planDigest": plan["digest"], "touchesAdministrators": plan["touchesAdministrators"],
        "allowDestructive": true}}});
    let applies = format!("/{}/api/admin/config/applies", h.a.slug);
    as_amr(h, Method::POST, &applies, &h.a, h.a.admin, amr, Some(apply)).await
}

/// C3, C15: a PAT's apply that adds an approved host needs the tenant's consent.
#[sqlx::test(migrations = false)]
async fn a_pat_apply_adding_a_host_needs_consent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let items = json!([{"configType": EGRESS, "content": {"host": HOST, "port": f.api.port}}]);
    let (status, body) = apply_items(&f, items.clone(), "pat").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "DESTRUCTIVE_NEEDS_SESSION", "{body}");
    pat_consent(&f.h, &f.h.a).await;
    let (status, body) = apply_items(&f, items, "pat").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C3: a tree holding an approved host, an API and a flow that calls it applies in one plan.
#[sqlx::test(migrations = false)]
async fn a_tree_with_an_api_and_its_flow_applies_in_one_plan(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let tool = core_metadata::apis::tool_key("shop", "get-item");
    let items = json!([
        {"configType": EGRESS, "content": {"host": HOST, "port": f.api.port}},
        {"configType": APIS, "content": {"name": "shop", "displayName": "Shop", "baseUrl": f.base(HOST),
            "operations": [get_item()]}},
        {"configType": "flows", "content": {"name": "shop-flow", "displayName": "Shop flow",
            "trigger": {"type": "manual", "config": {}}, "active": true,
            "definition": call(&tool, json!({"path": {"id": "1"}}), json!({}))}},
    ]);
    let (status, body) = apply_items(&f, items, "oidc").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let h = &f.h;
    let (status, flows) = h
        .get(&api_path(&h.a, "flows?filter[name][eq]=shop-flow"), &h.a, h.a.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{flows}");
    let flow = flows["data"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{flows}"))
        .to_owned();
    let run = f.ended(&f.launch(&flow, json!({})).await).await;
    assert_eq!(run["status"], "SUCCEEDED", "{run}");
}

// --- The budget (C13) and the page (C16) ---

/// C13: two workers share one budget: of two calls in one window with a budget of one, one is sent
/// and the other deferred.
#[sqlx::test(migrations = false)]
async fn the_budget_holds_across_two_workers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("apis.call.max-per-minute", "1")]).await;
    f.approve(HOST).await;
    let flow = f.calling("shop", None, json!({"path": {"id": "1"}}), json!({})).await;
    let (one, two) = tokio::join!(f.launch(&flow, json!({})), f.launch(&flow, json!({})));
    f.api.seen_at_least(1).await;
    let mut deferred = 0;
    for _ in 0..100 {
        deferred = f.deferrals(&one).await + f.deferrals(&two).await;
        if deferred > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(deferred, 1, "one call was deferred");
    assert_eq!(f.api.seen().len(), 1, "one call was sent");
}

/// C16: the APIs page is a setup view: a member without the setup bit is refused, the admin
/// renders it, and writing an API from it needs `MANAGE_WORKFLOWS`.
#[sqlx::test(migrations = false)]
async fn the_apis_view_needs_manage_workflows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let path = format!("/{}/api/ui-views/core.apis/render", h.a.slug);
    let (status, body) = h.get(&path, &h.a, member).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(code(&body), "VIEW_NOT_FOUND", "{body}");
    let (status, body) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .get(
            &api_path(&h.a, "ui-routes?filter[name][eq]=core.apis.new"),
            &h.a,
            h.a.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"][0]["attributes"]["permissions"],
        json!(["MANAGE_WORKFLOWS"]),
        "{body}"
    );
    let (status, body) = h
        .post(
            &h.a,
            member,
            APIS,
            json!({"name": "shop", "displayName": "Shop", "baseUrl": "https://api.example.test", "operations": []}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

// --- The `api_calls::tests` bodies (C2, C6–C9, C12, C13) ---

pub(crate) mod bodies {
    use super::*;

    /// C7: a host the tenant approved that resolves to a private address is refused before any
    /// connection, whatever its approval.
    pub(crate) async fn private_addresses_stay_blocked_under_an_approved_host(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let f = Fixture::new(pool, connect, &[]).await;
        blocked(&f).await;
    }

    async fn blocked(f: &Fixture) {
        f.approve(BLOCKED).await;
        f.api_item("internal", &f.base(BLOCKED), None, json!([get_item()]))
            .await;
        let tool = core_metadata::apis::tool_key("internal", "get-item");
        let flow = f
            .flow("internal-flow", call(&tool, json!({"path": {"id": "1"}}), json!({})))
            .await;
        let run = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(run["status"], "FAILED", "{run}");
        assert_eq!(error_name(&run), "Api.DestinationBlocked", "{run}");
        assert!(f.api.seen().is_empty(), "nothing was sent");
    }

    /// C2, C7: `net.egress.allowed-hosts` (a credential test's or a module's allowance) opens no
    /// API call: only `apis.call.private-hosts` does.
    pub(crate) async fn net_egress_allowed_hosts_do_not_open_api_calls(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::build(pool, connect, &[], true).await;
        blocked(&f).await;
    }

    /// C7: the approval is read again when the call runs: a host removed after the API was saved
    /// is `Api.DestinationBlocked` and nothing is sent.
    pub(crate) async fn the_host_is_checked_again_at_call_time(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(pool, connect, &[]).await;
        f.approve(HOST).await;
        let flow = f.calling("shop", None, json!({"path": {"id": "1"}}), json!({})).await;
        let first = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(first["status"], "SUCCEEDED", "{first}");
        f.admin_sql("DELETE FROM egress_host").await;
        let run = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(error_name(&run), "Api.DestinationBlocked", "{run}");
        assert_eq!(f.api.seen().len(), 1, "the second call was not sent");
    }

    /// C6: the credential is opened for each call: a new secret reaches the next call, and no
    /// secret reaches the run's output or step log.
    pub(crate) async fn credential_is_read_per_call_and_dropped(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(pool, connect, &[]).await;
        f.approve(HOST).await;
        let base = f.base(HOST);
        let id = f
            .credential(
                "shop-token",
                "bearer-token",
                &base,
                json!({}),
                json!({"token": "first-token-value"}),
            )
            .await;
        let flow = f
            .calling("shop", Some("shop-token"), json!({"path": {"id": "1"}}), json!({}))
            .await;
        let run = f.launch(&flow, json!({})).await;
        let first = f.ended(&run).await;
        assert_eq!(first["status"], "SUCCEEDED", "{first}");
        let h = &f.h;
        let (status, body) = h
            .patch(
                &h.a,
                h.a.admin,
                "credentials",
                &id,
                json!({"secret": {"token": "second-token-value"}}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let second = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(second["status"], "SUCCEEDED", "{second}");
        let seen = f.api.seen();
        let tokens: Vec<_> = seen.iter().map(|s| s.header("authorization")).collect();
        assert_eq!(
            tokens,
            vec![
                Some("Bearer first-token-value".to_owned()),
                Some("Bearer second-token-value".to_owned())
            ]
        );
        let shown = format!("{first}{second}{}", f.steps(&run).await);
        assert!(!shown.contains("token-value"), "no secret in a run: {shown}");
        let (status, body) = h
            .get(&api_path(&h.a, &format!("credentials/{id}")), &h.a, h.a.admin)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(!body["data"]["attributes"]["lastUsedAt"].is_null(), "{body}");
    }

    /// C8: the engine's own timer ends a call whose answer never comes, at the task's timeout.
    pub(crate) async fn outer_timer_fires_when_egress_hangs(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(pool, connect, &[]).await;
        f.approve(HOST).await;
        f.api.answer(
            "/v1/items/1",
            Answer::json(200, json!({})).after(Duration::from_secs(120)),
        );
        let flow = f
            .calling("shop", None, json!({"path": {"id": "1"}}), json!({"timeoutSeconds": 2}))
            .await;
        let started = Instant::now();
        let run = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(error_name(&run), "States.Timeout", "{run}");
        assert!(started.elapsed() < Duration::from_secs(30), "{:?}", started.elapsed());
    }

    /// Every log record's and span's fields, written as text.
    #[derive(Clone, Default)]
    struct Recorded(Arc<Mutex<Vec<String>>>);

    struct Text(String);

    impl Visit for Text {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0.push_str(&format!(" {}={value:?}", field.name()));
        }
    }

    impl<S: tracing::Subscriber> Layer<S> for Recorded {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            let mut text = Text(event.metadata().target().to_owned());
            event.record(&mut text);
            self.0.lock().unwrap().push(text.0);
        }

        fn on_new_span(&self, attrs: &tracing::span::Attributes<'_>, _: &tracing::span::Id, _: Context<'_, S>) {
            let mut text = Text(attrs.metadata().name().to_owned());
            attrs.record(&mut text);
            self.0.lock().unwrap().push(text.0);
        }

        fn on_record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>, _: Context<'_, S>) {
            let mut text = Text(String::new());
            values.record(&mut text);
            self.0.lock().unwrap().push(text.0);
        }
    }

    /// The HTTP client targets kn-telemetry pins at `warn` (spec p6/10 C12).
    fn pinned(target: &str) -> bool {
        ["hyper", "hyper_util", "reqwest", "h2", "rustls"].iter().any(|p| {
            target
                .strip_prefix(p)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
        })
    }

    /// C12: the URL (and the key in its query) is in no log record, span or error, at every level.
    pub(crate) async fn the_url_is_in_no_log_span_or_error(pool: PgPoolOptions, connect: PgConnectOptions) {
        let recorded = Recorded::default();
        let filter =
            tracing_subscriber::filter::filter_fn(|m| !pinned(m.target()) || *m.level() <= tracing::Level::WARN);
        // `sqlx::test` runs on a current-thread runtime: the process's tasks run on this thread.
        let _guard =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(recorded.clone().with_filter(filter)));
        let f = Fixture::new(pool, connect, &[]).await;
        f.approve(HOST).await;
        f.credential(
            "shop-key",
            "api-key",
            &f.base(HOST),
            json!({"in": "query", "name": "api_key"}),
            json!({"value": "query-secret-value"}),
        )
        .await;
        f.api
            .answer("/v1/items/sec-path-value", Answer::json(404, json!({"error": "no"})));
        let flow = f
            .calling(
                "shop",
                Some("shop-key"),
                json!({"path": {"id.$": "$.input.id"}, "query": {"tag": "sec-query-tag"}}),
                json!({}),
            )
            .await;
        let run = f.launch(&flow, json!({"id": "sec-path-value"})).await;
        let ended = f.ended(&run).await;
        assert_eq!(error_name(&ended), "Api.ClientError", "{ended}");
        let seen = f.api.seen();
        assert!(
            seen[0].target().contains("api_key=query-secret-value"),
            "the key was sent"
        );
        let error = ended["error"].to_string();
        assert!(
            !error.contains("query-secret-value") && !error.contains("/items/"),
            "{error}"
        );
        let lines = recorded.0.lock().unwrap().clone();
        for line in &lines {
            assert!(!line.contains("query-secret-value"), "the key in a record: {line}");
            assert!(!line.contains("items/sec-path-value"), "the URL in a record: {line}");
            // The tag is a literal of the flow's definition, so only its URL form is checked.
            assert!(!line.contains("tag=sec-query-tag"), "the query in a record: {line}");
        }
        assert!(
            lines.iter().any(|l| l.starts_with("api.call")),
            "the call's span was recorded"
        );
    }

    /// C13: a call over the tenant's budget is deferred without an attempt: nothing is sent.
    pub(crate) async fn over_budget_defers_without_an_attempt(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(pool, connect, &[("apis.call.max-per-minute", "1")]).await;
        f.approve(HOST).await;
        let flow = f.calling("shop", None, json!({"path": {"id": "1"}}), json!({})).await;
        let first = f.ended(&f.launch(&flow, json!({})).await).await;
        assert_eq!(first["status"], "SUCCEEDED", "{first}");
        let second = f.launch(&flow, json!({})).await;
        f.deferred(&second).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(f.api.seen().len(), 1, "the deferred call was not sent");
        let run = f.run(&second).await;
        assert!(
            !["SUCCEEDED", "FAILED"].contains(&run["status"].as_str().unwrap_or_default()),
            "{run}"
        );
    }

    /// C13: the deferral after `apis.call.max-deferrals` fails the step `Api.BudgetExceeded`.
    pub(crate) async fn too_many_deferrals_fail_budget_exceeded(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(
            pool,
            connect,
            &[("apis.call.max-per-minute", "1"), ("apis.call.max-deferrals", "1")],
        )
        .await;
        f.approve(HOST).await;
        let flow = f.calling("shop", None, json!({"path": {"id": "1"}}), json!({})).await;
        f.ended(&f.launch(&flow, json!({})).await).await;
        let run = f.launch(&flow, json!({})).await;
        f.deferred(&run).await;
        f.due_now(&run).await;
        let ended = f.ended(&run).await;
        assert_eq!(error_name(&ended), "Api.BudgetExceeded", "{ended}");
        assert_eq!(f.api.seen().len(), 1, "no deferred call was sent");
    }

    /// C13: a deferral spends no job attempt and no retry: the re-queued job starts at zero
    /// attempts, and once the window passed the run succeeds on its first attempt.
    pub(crate) async fn a_deferral_spends_no_job_attempt(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(pool, connect, &[("apis.call.max-per-minute", "1")]).await;
        f.approve(HOST).await;
        let flow = f.calling("shop", None, json!({"path": {"id": "1"}}), json!({})).await;
        f.ended(&f.launch(&flow, json!({})).await).await;
        let run = f.launch(&flow, json!({})).await;
        f.deferred(&run).await;
        let mut attempts = Vec::new();
        for _ in 0..100 {
            attempts = f.job_attempts(&run).await;
            if !attempts.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(attempts, vec![0], "the re-queued job spent no attempt");
        f.admin_sql("UPDATE api_call_budget SET window_started_at = now() - interval '61 seconds'")
            .await;
        f.due_now(&run).await;
        let ended = f.ended(&run).await;
        assert_eq!(ended["status"], "SUCCEEDED", "{ended}");
        assert_eq!(f.api.seen().len(), 2);
        let steps = f.steps(&run).await;
        let attempts: Vec<_> = steps["data"]
            .as_array()
            .unwrap_or_else(|| panic!("{steps}"))
            .iter()
            .filter_map(|s| s["attributes"]["attempt"].as_i64())
            .collect();
        assert!(attempts.iter().all(|a| *a == 1), "no retry was spent: {steps}");
    }

    /// C9: a step job taken over after its worker's lease ran out (a crash) sends the same call
    /// again with the same `Idempotency-Key`.
    pub(crate) async fn a_crash_resume_sends_the_same_key(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(pool, connect, &[]).await;
        f.approve(HOST).await;
        f.api.answer(
            "/v1/items",
            Answer::json(201, json!({"id": "1"})).after(Duration::from_secs(3)),
        );
        let flow = f.calling("shop", None, json!({"body": {"name": "x"}}), json!({})).await;
        f.launch(&flow, json!({})).await;
        f.api.seen_at_least(1).await;
        f.admin_sql(
            "UPDATE job_queue SET leased_until = now() - interval '1 second' WHERE kind = 'core.flow-step' AND lease IS NOT NULL",
        )
        .await;
        let seen = f.api.seen_at_least(2).await;
        let keys: Vec<_> = seen.iter().map(|s| s.header("idempotency-key")).collect();
        assert!(keys[0].is_some(), "a POST carries a key: {seen:?}");
        assert_eq!(keys[0], keys[1], "the resumed attempt kept its key");
    }
}
