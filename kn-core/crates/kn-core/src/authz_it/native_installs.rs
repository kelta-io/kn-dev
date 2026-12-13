//! Kn-dev spec p5/14 C1, C2 and C10 on the core process as `serve` wires it: an installed
//! tenant-tier native version (the generic fixture `testing::tenant_native_module`, registered by
//! its own seeder) is planned and applied like a registry version, gets no lifecycle notice and
//! no health probe, and its route calls go to the native address a stand-in module listens on,
//! signed for `kn-native://<id>` with the install's claims and an access token. A stand-in of
//! kn-identity's grant route issues the principal and delegated tokens. The bodies are here;
//! `modules_it::native_installs` names them as the spec's test map does.

use std::sync::atomic::{AtomicU16, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::module_calls::{Seen, StandIn, identity, token_answer};
use super::module_installs::{install_of, uninstall_of, upgrade_of};
use super::*;
use crate::testing::{TENANT_NATIVE_MODULE as MODULE, TENANT_NATIVE_MODULE_PERMISSION as PERMISSION};

const PRINCIPAL_CANARY: &str = "p514-principal-token-canary";
const DELEGATED_CANARY: &str = "p514-delegated-token-canary";
const PUBLIC_BASE: &str = "https://platform.example.test";

/// The stand-in native module: records each request (method, path and query, headers, body);
/// answers `/stream` with an event stream and every other path with `{"ok": true}` at `status`.
struct Module {
    address: String,
    seen: Arc<Mutex<Vec<Value>>>,
    status: Arc<AtomicU16>,
}

impl Module {
    async fn start() -> Self {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let status = Arc::new(AtomicU16::new(200));
        let (kept, answer) = (seen.clone(), status.clone());
        let app = axum::Router::new().fallback(
            move |method: axum::http::Method, uri: axum::http::Uri, headers: axum::http::HeaderMap, body: String| {
                let (kept, answer) = (kept.clone(), answer.clone());
                async move {
                    let names: serde_json::Map<String, Value> = headers
                        .iter()
                        .map(|(name, value)| (name.as_str().to_owned(), json!(value.to_str().unwrap_or_default())))
                        .collect();
                    kept.lock().unwrap().push(json!({
                        "method": method.as_str(),
                        "target": uri.path_and_query().map(|p| p.as_str().to_owned()),
                        "headers": names,
                        "body": body,
                    }));
                    let status = axum::http::StatusCode::from_u16(answer.load(Ordering::SeqCst)).unwrap();
                    if uri.path().contains("/actions/") {
                        // Kn-dev spec p5/16 C5: a direct action's answer.
                        let answer = json!({"output": {"summary": "short"}});
                        return axum::response::IntoResponse::into_response((status, axum::Json(answer)));
                    }
                    if uri.path().ends_with("/stream") {
                        return axum::response::IntoResponse::into_response((
                            status,
                            [("content-type", "text/event-stream")],
                            "data: hello\n\n",
                        ));
                    }
                    axum::response::IntoResponse::into_response((status, axum::Json(json!({"ok": true}))))
                }
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            address: format!("http://{addr}/modules/{MODULE}"),
            seen,
            status,
        }
    }

    fn requests(&self) -> Vec<Value> {
        self.seen.lock().unwrap().clone()
    }
}

/// Whether `seen` is a delegation grant request (`typ` `kn-delegation-grant+jwt`).
fn is_delegation(seen: &Seen) -> bool {
    url::form_urlencoded::parse(&seen.body)
        .find(|(name, _)| name == "assertion")
        .and_then(|(_, assertion)| kn_jose::jws::decode(&assertion, 16_384).ok())
        .is_some_and(|decoded| decoded.header["typ"] == kn_jose::grant::DELEGATION_TYP)
}

/// Both tenants on a stack where kn-notify and the tenant native module `1.0.0` ran their migrate
/// steps, this process loaded the set as serve does, the module call client is on, and, when
/// `deployed`, the module's native address is the stand-in's.
struct Native {
    h: Harness,
    module: Module,
    identity: StandIn,
}

impl Native {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::build(pool, connect, true, &[]).await
    }

    async fn build(pool: PgPoolOptions, connect: PgConnectOptions, deployed: bool, settings: &[(&str, &str)]) -> Self {
        let module = Module::start().await;
        let identity = identity(token_answer(PRINCIPAL_CANARY, 900)).await;
        *identity.respond.lock().unwrap() = Some(Arc::new(|seen: &Seen| {
            is_delegation(seen).then(|| token_answer(DELEGATED_CANARY, 300))
        }));
        crate::testing::load_with_tenant_native_module();
        let tdb = migrated(pool, connect).await;
        crate::testing::register_kn_notify(&tdb.db()).await;
        crate::testing::register_tenant_native_module(&tdb.db(), &["1.0.0"]).await;
        let public = format!("\"{PUBLIC_BASE}\"");
        let mut all = vec![(core_modules::call::PUBLIC_BASE_URL, public.as_str())];
        all.extend_from_slice(settings);
        for (key, value) in all {
            tdb.run_as_platform(&format!(
                "DELETE FROM setting_platform_value WHERE key = '{key}'; \
                 INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
                 VALUES (gen_random_uuid(), 'platform', '{key}', '{value}', now())"
            ))
            .await;
        }
        provision_both(&tdb).await;
        let mut configuration = tdb.database();
        configuration.pool_max = 30;
        let db = tdb.db_for(&configuration);
        let native = if deployed {
            core_modules::native::NativeAddresses::of([(MODULE, module.address.as_str())]).unwrap()
        } else {
            core_modules::native::NativeAddresses::none()
        };
        let mut outbound = crate::testing::outbound(native);
        outbound.principal_tokens = Some(crate::config::PrincipalTokens {
            identity_internal_url: url::Url::parse(&format!("http://127.0.0.1:{}", identity.port)).unwrap(),
            issuer_base: super::module_calls::ISSUER_BASE.to_owned(),
        });
        let h = Harness::on(tdb, db, false, outbound, None).await;
        Self { h, module, identity }
    }

    /// The registry id of the distribution version `version` of the module.
    async fn version(&self, version: &str) -> Uuid {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM module_version WHERE module_id = $1 AND version = $2")
            .bind(MODULE)
            .bind(version)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// Plans and applies `planned` as tenant `b`'s admin with an `oidc` session; the apply.
    async fn applied(&self, planned: &Value, destructive: bool) -> Value {
        let plan = body("tenant-module-plans", planned, None, false);
        let path = api_path(&self.h.b, "tenant-module-plans");
        let (status, answer) = self
            .h
            .call(Method::POST, &path, &self.h.b, Some(self.h.b.admin), Some(plan))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["data"]["attributes"]["blockers"], json!([]), "{answer}");
        let digest = answer["data"]["id"].as_str().unwrap().to_owned();
        let apply = body("tenant-module-applies", planned, Some(&digest), destructive);
        let path = api_path(&self.h.b, "tenant-module-applies");
        let (status, answer) = self
            .h
            .call(Method::POST, &path, &self.h.b, Some(self.h.b.admin), Some(apply))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        self.settled().await;
        answer
    }

    /// Installs version `1.0.0` in tenant `b`; the install and a caller who holds its permission:
    /// a module package cannot write `profile-system-permissions` and a built-in profile's grants
    /// are fixed, so the caller is a user on a profile of its own that grants it.
    async fn install(&self) -> (Uuid, Uuid) {
        let version = self.version("1.0.0").await;
        let applied = self.applied(&install_of(&version.to_string()), false).await;
        let install = applied["data"]["relationships"]["tenantModule"]["data"]["id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let (h, admin) = (&self.h, self.h.b.admin);
        let (status, body) = h
            .post(&h.b, admin, "profiles", json!({"name": "Assistant Users"}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        for permission in ["API_ACCESS", PERMISSION] {
            let grant = json!({"profileId": profile, "permissionName": permission});
            let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let caller = h.user(&h.b, "assistant@tenant-b.example.com", "Assistant Users").await;
        self.settled().await;
        (install, caller)
    }

    /// Waits for tenant `b`'s authorization bundle after an apply: a call before it is `503`.
    async fn settled(&self) {
        assert!(
            self.h
                .running
                .authorization
                .settled(self.h.b.id, Duration::from_secs(30))
                .await,
            "the tenant's authorization bundle never became usable after the apply"
        );
    }

    /// `(status, version, notice_sequence, last_error)` of the install.
    async fn row(&self, install: Uuid) -> Option<(String, String, i32, Option<Value>)> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as("SELECT status, version, notice_sequence, last_error FROM tenant_module WHERE id = $1")
            .bind(install)
            .fetch_optional(&mut admin)
            .await
            .unwrap()
    }

    /// A route call to `target` below the module's prefix in tenant `b`, the assertion's claims
    /// laid over the edge's usual ones (`extra`: `sub`, `amr`, `cexp`, `cjti`, `act`).
    async fn send(&self, method: Method, target: &str, extra: Value, body: Option<&str>) -> reqwest::Response {
        let path = format!("/{}/modules/{MODULE}{target}", self.h.b.slug);
        let now = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": self.h.b.uuid(), "htm": method.as_str(), "htu": path,
        });
        for (name, value) in extra.as_object().into_iter().flatten() {
            claims[name] = value.clone();
        }
        let mut request = self
            .h
            .http
            .request(method, self.h.running.url(&path))
            .header(kn_service::assertion::HEADER, self.h.running.sign_bound(&claims));
        if let Some(body) = body {
            request = request.header("content-type", "application/json").body(body.to_owned());
        }
        request.send().await.unwrap()
    }

    /// [`Self::send`] of `user`'s `oidc` session.
    async fn call(&self, method: Method, target: &str, user: Uuid, body: Option<&str>) -> (StatusCode, Value) {
        read(
            self.send(method, target, json!({"sub": user, "amr": "oidc"}), body)
                .await,
        )
        .await
    }

    /// [`Self::send`] of `user`'s `oidc` session on the acting `sse` route, with the access
    /// token's `cexp` and `cjti` the edge signs there (kn-dev spec p5/01 C13).
    async fn stream(&self, user: Uuid, cexp: i64) -> reqwest::Response {
        let jti = Uuid::now_v7().to_string();
        let extra = json!({"sub": user, "amr": "oidc", "cexp": cexp, "cjti": jti});
        self.send(Method::GET, "/stream", extra, None).await
    }
}

/// Annex A's request body of `kind` for `planned`.
fn body(kind: &str, planned: &Value, digest: Option<&str>, destructive: bool) -> Value {
    let mut attributes = json!({ "operation": planned["operation"] });
    if let Some(remove) = planned.get("removeData") {
        attributes["removeData"] = remove.clone();
    }
    if let Some(digest) = digest {
        attributes["planDigest"] = json!(digest);
        attributes["allowDestructive"] = json!(destructive);
    }
    let mut relationships = serde_json::Map::new();
    if let Some(version) = planned.get("moduleVersion") {
        relationships.insert(
            "moduleVersion".into(),
            json!({ "data": { "type": "module-versions", "id": version } }),
        );
    }
    if let Some(install) = planned.get("tenantModule") {
        relationships.insert(
            "tenantModule".into(),
            json!({ "data": { "type": "tenant-modules", "id": install } }),
        );
    }
    json!({ "data": { "type": kind, "attributes": attributes, "relationships": relationships } })
}

fn claims_of(request: &Value) -> Value {
    let token = request["headers"]["authorization"]
        .as_str()
        .unwrap()
        .strip_prefix("Bearer ")
        .unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap()).unwrap()
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// C1 (spec p4/03 C21's no-`baseUrl` path): the apply queues no lifecycle notice, and the module
/// receives no `/lifecycle` request.
pub(crate) async fn installs_with_no_notice(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (install, _) = n.install().await;
    let (_, _, sequence, _) = n.row(install).await.unwrap();
    assert_eq!(sequence, 0, "no notice is numbered");
    let notices =
        n.h.count("SELECT count(*) FROM tenant_module_notice WHERE tenant_id = $1", &n.h.b)
            .await;
    let jobs =
        n.h.count(
            "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'modules.lifecycle-notice'",
            &n.h.b,
        )
        .await;
    assert_eq!((notices, jobs), (0, 0));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let seen = n.module.requests();
    assert!(
        seen.iter()
            .all(|r| !r["target"].as_str().unwrap_or_default().contains("lifecycle")),
        "{seen:?}"
    );
    assert!(seen.is_empty(), "an install calls nothing: {seen:?}");
}

/// C1: the install is `active` right after the apply, with no error.
pub(crate) async fn active_at_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (install, caller) = n.install().await;
    let (status, version, _, error) = n.row(install).await.unwrap();
    assert_eq!((status.as_str(), version.as_str()), ("active", "1.0.0"));
    assert_eq!(error, None);
    let (status, body) = n.call(Method::GET, "/ask/now", caller, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// C1 (spec p4/07 C17): no health probe and no breaker. Failed route calls past
/// `modules.breaker.failure-threshold` still reach the module, and nothing is queued or recorded.
pub(crate) async fn no_health_probe(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::build(pool, connect, true, &[("modules.breaker.failure-threshold", "1")]).await;
    let (install, caller) = n.install().await;
    let probes = "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'modules.health-probe'";
    assert_eq!(n.h.count(probes, &n.h.b).await, 0);
    n.module.status.store(503, Ordering::SeqCst);
    for _ in 0..3 {
        let (status, body) = n.call(Method::GET, "/ask/now", caller, None).await;
        assert!(status.is_server_error(), "{status} {body}");
    }
    assert_eq!(n.module.requests().len(), 3, "no breaker refused a call");
    assert_eq!(n.h.count(probes, &n.h.b).await, 0, "no health probe is queued");
    assert_eq!(
        n.h.count("SELECT count(*) FROM tenant_module_health WHERE tenant_id = $1", &n.h.b)
            .await,
        0,
        "no breaker state is written"
    );
    n.module.status.store(200, Ordering::SeqCst);
    let (status, body) = n.call(Method::GET, "/ask/now", caller, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        n.module
            .requests()
            .iter()
            .all(|r| !r["target"].as_str().unwrap_or_default().ends_with("/health")),
        "the module is never probed"
    );
    assert_eq!(n.row(install).await.unwrap().0, "active");
}

/// C1 (spec p4/03 C26): a seed without the installed version withdraws it, and the install on it
/// keeps serving.
pub(crate) async fn a_withdrawn_installed_version_keeps_serving(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (install, caller) = n.install().await;
    crate::testing::register_tenant_native_module(&n.h.db, &["1.1.0"]).await;
    let mut admin = n.h.tdb.admin().await;
    let withdrawn: bool =
        sqlx::query_scalar("SELECT withdrawn FROM module_version WHERE module_id = $1 AND version = '1.0.0'")
            .bind(MODULE)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(withdrawn, "the seed withdrew 1.0.0");
    assert_eq!(n.row(install).await.unwrap().1, "1.0.0");
    let (status, body) = n.call(Method::GET, "/ask/after", caller, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let [seen] = n.module.requests().try_into().unwrap();
    assert_eq!(claims_of(&seen)["sub"], json!(install.to_string()));
}

/// C1 (spec p4/03 C25, C26): a newer seeded version changes no install; the admin's upgrade moves
/// it, and its routes still answer.
pub(crate) async fn a_newer_version_reaches_an_install_only_by_upgrade(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (install, caller) = n.install().await;
    crate::testing::register_tenant_native_module(&n.h.db, &["1.0.0", "1.1.0"]).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(n.row(install).await.unwrap().1, "1.0.0", "nothing upgrades on its own");
    let (status, body) = n.call(Method::GET, "/ask/before", caller, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let newer = n.version("1.1.0").await;
    n.applied(&upgrade_of(install, &newer.to_string()), false).await;
    let (status, version, _, _) = n.row(install).await.unwrap();
    assert_eq!((status.as_str(), version.as_str()), ("active", "1.1.0"));
    let (status, body) = n.call(Method::GET, "/ask/after", caller, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(n.module.requests().len(), 2);
}

/// C2: the call goes to `{native address}/routes{rest}?{raw query}` with the body byte for byte,
/// signed for `kn-native://<id>` (`htu` that base, the path and the raw query), `sub` the install,
/// the tenant's claims and the `route` claim, with the principal token and its `ath`.
pub(crate) async fn route_call_reaches_the_native_address(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (install, caller) = n.install().await;
    let sent = r#"{"text":"hi", "n": 1}"#;
    let (status, body) = n
        .call(Method::POST, "/ask/q1?range=7d&x=a%20b", caller, Some(sent))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"ok": true}));
    let [seen] = n.module.requests().try_into().unwrap();
    assert_eq!(seen["method"], json!("POST"));
    assert_eq!(
        seen["target"],
        json!(format!("/modules/{MODULE}/routes/ask/q1?range=7d&x=a%20b"))
    );
    assert_eq!(seen["body"], json!(sent));
    let token = seen["headers"]["kn-access-token"].as_str().unwrap();
    assert_eq!(token, PRINCIPAL_CANARY, "the install's principal token");
    let claims = claims_of(&seen);
    assert_eq!(claims["aud"], json!(format!("kn-native://{MODULE}")), "{claims}");
    assert_eq!(
        claims["htu"],
        json!(format!("kn-native://{MODULE}/routes/ask/q1?range=7d&x=a%20b")),
        "{claims}"
    );
    assert_eq!(claims["sub"], json!(install.to_string()), "{claims}");
    assert_eq!(claims["tenant_id"], json!(n.h.b.uuid().to_string()), "{claims}");
    assert_eq!(claims["tenant_slug"], json!(n.h.b.slug), "{claims}");
    assert_eq!(claims["ath"], json!(kn_jose::sha256_b64url(token)), "{claims}");
    assert_eq!(claims["route"]["key"], json!("ask"), "{claims}");
    assert!(claims["route"]["deadline"].is_number(), "{claims}");
    assert!(claims["route"].get("actsFor").is_none(), "{claims}");
    assert_eq!(claims["caller"]["sub"], json!(caller.to_string()), "{claims}");
}

/// C2 (spec p5/01 C10): on the acting `sse` route the access token is the caller's delegated
/// token, bound by `ath`, never the principal's.
pub(crate) async fn acting_route_carries_the_delegated_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (install, caller) = n.install().await;
    let response = n.stream(caller, now() + 3600).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"].to_str().unwrap(),
        "text/event-stream"
    );
    assert_eq!(&response.bytes().await.unwrap()[..], b"data: hello\n\n");
    let [seen] = n.module.requests().try_into().unwrap();
    assert_eq!(seen["target"], json!(format!("/modules/{MODULE}/routes/stream")));
    let token = seen["headers"]["kn-access-token"].as_str().unwrap();
    assert_eq!(token, DELEGATED_CANARY);
    assert_ne!(token, PRINCIPAL_CANARY, "never the principal token");
    let claims = claims_of(&seen);
    assert_eq!(claims["ath"], json!(kn_jose::sha256_b64url(token)), "{claims}");
    assert_eq!(claims["sub"], json!(install.to_string()), "{claims}");
    assert_eq!(claims["route"]["key"], json!("stream"), "{claims}");
    assert_eq!(claims["route"]["actsFor"], json!("caller"), "{claims}");
    assert_eq!(claims["caller"]["sub"], json!(caller.to_string()), "{claims}");
    let grants = n.identity.requests().into_iter().filter(is_delegation).count();
    assert_eq!(grants, 1, "core asked kn-identity for one delegated token");
}

/// C2: without the module's native address in this process the call is `502 MODULE_UNREACHABLE`,
/// `meta.reason` `NOT_DEPLOYED`, and nothing is called.
pub(crate) async fn not_deployed_is_502(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::build(pool, connect, false, &[]).await;
    let (install, caller) = n.install().await;
    assert_eq!(n.row(install).await.unwrap().0, "active");
    let (status, body) = n.call(Method::GET, "/ask/now", caller, None).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(code(&body), "MODULE_UNREACHABLE", "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], json!("NOT_DEPLOYED"), "{body}");
    let (status, body) = read(n.stream(caller, now() + 3600).await).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], json!("NOT_DEPLOYED"), "{body}");
    assert!(n.module.requests().is_empty());
}

/// C10 (spec p5/01 C12): a delegated bearer is `403` on either route, and nothing is called.
pub(crate) async fn a_delegated_bearer_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (install, caller) = n.install().await;
    let mut admin = n.h.tdb.admin().await;
    let principal: Uuid = sqlx::query_scalar("SELECT principal_id FROM tenant_module WHERE id = $1")
        .bind(install)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let user = caller;
    let delegated = json!({"sub": user, "amr": "delegated", "act": principal});
    // An assertion never carries `cexp`/`cjti` with `amr` `delegated` (kn-service refuses the
    // pair), so the acting `sse` route sees the same delegated assertion as the `http` one.
    for target in ["/ask/now", "/stream"] {
        let (status, body) = read(n.send(Method::GET, target, delegated.clone(), None).await).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::FORBIDDEN, "FORBIDDEN"),
            "{target}: {body}"
        );
    }
    assert!(n.module.requests().is_empty());
}

/// C10 (spec p4/06 C13 (5)): a caller without the route's permission is `403` on either route,
/// and nothing is called; the System Administrator, granted it, is served.
pub(crate) async fn without_kn_mcp_use_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (_, caller) = n.install().await;
    let member = n.h.user(&n.h.b, "member@tenant-b.example.com", "Standard User").await;
    n.settled().await;
    let (status, body) = n.call(Method::GET, "/ask/now", member, None).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    let (status, body) = read(n.stream(member, now() + 3600).await).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert!(n.module.requests().is_empty());
    let (status, body) = n.call(Method::GET, "/ask/now", caller, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// C10 (spec p4/06 C7, R2): a disabled install is `404` until it is enabled again, and an
/// uninstalled one is `404`; nothing is called while it is.
pub(crate) async fn an_uninstalled_install_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (install, caller) = n.install().await;
    let (status, body) = n.call(Method::GET, "/ask/now", caller, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path = format!("{}/{install}", api_path(&n.h.b, "tenant-modules"));
    let toggle = |enabled: bool| json!({ "data": { "type": "tenant-modules", "id": install, "attributes": { "enabled": enabled } } });
    let (status, body) =
        n.h.call(Method::PATCH, &path, &n.h.b, Some(n.h.b.admin), Some(toggle(false)))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = n.call(Method::GET, "/ask/now", caller, None).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");
    let (status, body) =
        n.h.call(Method::PATCH, &path, &n.h.b, Some(n.h.b.admin), Some(toggle(true)))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    n.settled().await;
    let (status, body) = n.call(Method::GET, "/ask/now", caller, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    n.applied(&uninstall_of(install, true), true).await;
    assert!(n.row(install).await.is_none());
    for target in ["/ask/now", "/stream"] {
        let (status, body) = n.call(Method::GET, target, caller, None).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            "{target}: {body}"
        );
    }
    assert_eq!(
        n.module.requests().len(),
        2,
        "only the calls while installed and enabled"
    );
}

/// Kn-dev spec p5/16 C4 (spec p4/07 C14, p5/14 C2): a direct call of an installed native version's
/// action goes to `{native address}/actions/<key>`, signed for `kn-native://<id>` with `sub` the
/// install, the install's principal token and `caller` the user; the answer is the call's outcome.
pub(crate) async fn direct_action_is_called_natively(pool: PgPoolOptions, connect: PgConnectOptions) {
    let n = Native::new(pool, connect).await;
    let (install, caller) = n.install().await;
    let path = api_path(&n.h.b, "module-actions");
    let (status, listed) = n.h.call(Method::GET, &path, &n.h.b, Some(caller), None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(
        listed["data"][0]["id"],
        json!(crate::testing::TENANT_NATIVE_MODULE_ACTION),
        "{listed}"
    );
    let document = json!({"data": {"type": "module-action-calls", "attributes": {
        "action": crate::testing::TENANT_NATIVE_MODULE_ACTION, "parameters": {"text": "a long text"}}}});
    let path = api_path(&n.h.b, "module-action-calls");
    let (status, answer) =
        n.h.call(Method::POST, &path, &n.h.b, Some(caller), Some(document))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let attributes = &answer["data"]["attributes"];
    assert_eq!(attributes["outcome"], json!("output"), "{answer}");
    assert_eq!(attributes["output"], json!({"summary": "short"}), "{answer}");
    assert_eq!(attributes["module"], json!(MODULE), "{answer}");
    let [seen] = n.module.requests().try_into().unwrap();
    assert_eq!(seen["method"], json!("POST"));
    assert_eq!(seen["target"], json!(format!("/modules/{MODULE}/actions/summarize")));
    let token = seen["headers"]["kn-access-token"].as_str().unwrap();
    assert_eq!(token, PRINCIPAL_CANARY, "the install's principal token");
    let claims = claims_of(&seen);
    assert_eq!(claims["aud"], json!(format!("kn-native://{MODULE}")), "{claims}");
    assert_eq!(claims["sub"], json!(install.to_string()), "{claims}");
    assert_eq!(claims["caller"]["sub"], json!(caller.to_string()), "{claims}");
    assert!(claims["caller"].get("via").is_none(), "{claims}");
    let body: Value = serde_json::from_str(seen["body"].as_str().unwrap()).unwrap();
    assert_eq!(body["direct"], json!(true), "{body}");
    assert_eq!(body["runId"], Value::Null, "{body}");
    assert_eq!(body["callId"], answer["data"]["id"], "{body}");
    assert_eq!(seen["headers"]["idempotency-key"], answer["data"]["id"]);
}
