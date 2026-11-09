#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use axum::{
    Json, Router,
    http::{HeaderMap, Method},
    routing::get,
};
use kn_service::assertion::testing::TestSigner;
use kn_settings::{Layers, PlatformValue, Scope, Settings, testing::StaticLayers};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use tokio::net::TcpListener;

pub(crate) struct Core {
    pub(crate) a: Uuid,
    pub(crate) b: Uuid,
    pub(crate) user_a: Uuid,
    pub(crate) user_b: Uuid,
    pub(crate) active: AtomicBool,
    pub(crate) permissions: Mutex<Vec<String>>,
    pub(crate) templates: AtomicBool,
    pub(crate) template_reads: AtomicUsize,
    pub(crate) principal_reads: AtomicUsize,
    /// How long a template read waits before it answers.
    pub(crate) template_delay_ms: AtomicU64,
}
fn authorized(headers: &HeaderMap) -> bool {
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        == Some("Bearer internal-test-token")
}
async fn tenant(
    State(core): State<Arc<Core>>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let slug = if id == core.a {
        "alpha"
    } else if id == core.b {
        "beta"
    } else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Json(json!({"id":id,"slug":slug,"name":format!("{slug} Company"),"status":if core.active.load(Ordering::SeqCst){"ACTIVE"}else{"SUSPENDED"}})).into_response()
}
async fn principal(
    State(core): State<Arc<Core>>,
    Path((tenant, user)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    core.principal_reads.fetch_add(1, Ordering::SeqCst);
    if !((tenant == core.a && user == core.user_a) || (tenant == core.b && user == core.user_b)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(json!({"tenantId":tenant,"userId":user,"status":"ACTIVE","systemPermissions":core.permissions.lock().unwrap().clone()})).into_response()
}
async fn templates(
    State(core): State<Arc<Core>>,
    Path((tenant, key)): Path<(Uuid, String)>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    core.template_reads.fetch_add(1, Ordering::SeqCst);
    assert!(
        query
            .as_ref()
            .is_some_and(|query| query.contains("locales="))
    );
    assert!(tenant == core.a || tenant == core.b);
    let delay = core.template_delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    }
    if !core.templates.load(Ordering::SeqCst) {
        return StatusCode::NOT_FOUND.into_response();
    }
    // A tenant template without a secret variable, for the email step (kn-dev spec p3/10).
    if key == "case.opened" {
        return Json(json!({"key":key,"variants":[{"locale":"en","subject":"Case {{ number }}","html":"<p>Case {{ number }} for {{ recipient.email }}</p>","text":null,"variables":{"type":"object","properties":{"number":{"type":"string"}},"required":["number"],"additionalProperties":false},"version":3}]})).into_response();
    }
    if key != "user.invite" {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(json!({"key":key,"variants":[{"locale":"en","subject":"Hello {{ firstName|default('there') }}","html":"<p>{{ tenant.name }}</p><a href=\"{{ actionUrl }}\">Accept</a>","text":"{{ actionUrl }}","variables":{"type":"object","properties":{"firstName":{"type":"string"},"actionUrl":{"type":"string","x-kn-secret":true}},"required":["actionUrl"],"additionalProperties":false},"version":1}]})).into_response()
}
pub(crate) struct Served {
    pub(crate) url: String,
    stop: kn_service::SignalSender,
    task: tokio::task::JoinHandle<kn_service::Exit>,
}
impl Served {
    async fn start(api: Arc<Api>) -> Self {
        Self::start_with_limit(api, None).await
    }
    async fn start_with_limit(api: Arc<Api>, limit: Option<u64>) -> Self {
        let unrelated = Routes::new()
            .get_api("/{slug}/api/accounts", &NONE, || async {
                kn_jsonapi::render(
                    StatusCode::OK,
                    &json!({"data":[],"meta":{"sentinel":"Core"}}),
                )
                .into_response()
            })
            .get_api("/{slug}/api/{collection}/{id}", &NONE, || async {
                kn_jsonapi::render(
                    StatusCode::OK,
                    &json!({"data":[],"meta":{"sentinel":"Core generic"}}),
                )
                .into_response()
            });
        let routes = public(api.clone())
            .merge(internal(api.clone()))
            .unwrap()
            .merge(unrelated)
            .unwrap();
        let service = kn_service::Service::new(AUDIENCE, routes)
            .body_limit(
                limit
                    .map(kn_service::BodyLimit::from)
                    .unwrap_or_else(|| api.body_limit()),
            )
            .payload_too_large(payload_too_large);
        let process = kn_service::Process::new(kn_service::BuildInfo {
            name: AUDIENCE,
            version: "0.0.0",
        })
        .timings(kn_service::Timings {
            drain_delay: std::time::Duration::ZERO,
            shutdown_deadline: std::time::Duration::from_secs(5),
            ..kn_service::Timings::default()
        })
        .service(service);
        let readiness = process.readiness();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (stop, signals) = kn_service::Signals::channel();
        let task = tokio::spawn(process.run(vec![listener], signals));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !readiness.is_ready() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        Self { url, stop, task }
    }
    async fn stop(self) {
        self.stop.send();
        assert_eq!(self.task.await.unwrap(), kn_service::Exit::Clean);
    }
}
pub(crate) struct Stack {
    pub(crate) store: store::tests::Stack,
    api: Arc<Api>,
    pub(crate) core: Arc<Core>,
    core_task: tokio::task::JoinHandle<()>,
    pub(crate) served: Served,
    pub(crate) http: reqwest::Client,
    signer: TestSigner,
    admission: Arc<AtomicBool>,
}
impl Stack {
    pub(crate) async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let store = store::tests::setup(pool, connect).await;
        let user_a = Uuid::now_v7();
        let user_b = Uuid::now_v7();
        let mut admin = store.tdb.admin().await;
        for (tenant, user) in [
            (store.a.id().as_uuid(), user_a),
            (store.b.id().as_uuid(), user_b),
        ] {
            sqlx::query("INSERT INTO public.platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,'sender@example.com','INTERNAL','ACTIVE',now())").bind(user).bind(tenant).execute(&mut admin).await.unwrap();
        }
        let core = Arc::new(Core {
            a: store.a.id().as_uuid(),
            b: store.b.id().as_uuid(),
            user_a,
            user_b,
            active: AtomicBool::new(true),
            permissions: Mutex::new(vec!["SEND_EMAIL".to_owned(), "VIEW_EMAIL_LOG".to_owned()]),
            templates: AtomicBool::new(true),
            template_reads: AtomicUsize::new(0),
            principal_reads: AtomicUsize::new(0),
            template_delay_ms: AtomicU64::new(0),
        });
        let router = Router::new()
            .route("/internal/tenants/{id}", get(tenant))
            .route("/internal/principals/{tenant}/{user}", get(principal))
            .route("/internal/message-templates/{tenant}/{key}", get(templates))
            .with_state(core.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let core_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let layers = Layers {
            definitions: crate::settings::definitions(),
            values: vec![
                PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: "notify.api.max-sends-per-hour".to_owned(),
                    value: 1.into(),
                },
                PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: "notify.flows.max-sends-per-hour".to_owned(),
                    value: 2.into(),
                },
                PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: "notify.smtp.tls".to_owned(),
                    value: "none".into(),
                },
                PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: "notify.log-retention.dry-run".to_owned(),
                    value: false.into(),
                },
            ],
            ..Layers::default()
        };
        let settings = NotifySettings::new(Settings::new(
            Arc::new(StaticLayers::new(layers)),
            crate::settings::fallback_registry(),
        ));
        settings.settings().load().await.unwrap();
        let signer = TestSigner::new();
        let admission = Arc::new(AtomicBool::new(true));
        let flag = admission.clone();
        let api = Api::new_gated(
            store.db.clone(),
            store.outbox.clone(),
            core_client::Client::new(base, Secret::new("internal-test-token".to_owned())).unwrap(),
            settings,
            Verifier::new(signer.keys(), AUDIENCE),
            Secret::new("internal-test-token".to_owned()),
            Live::from_fn(move || flag.load(Ordering::Acquire)),
            crate::tls::Roots::webpki(),
        );
        let served = Served::start(api.clone()).await;
        Self {
            store,
            api,
            core,
            core_task,
            served,
            http: reqwest::Client::new(),
            signer,
            admission,
        }
    }
    pub(crate) fn request(
        &self,
        method: Method,
        path: &str,
        tenant: Uuid,
        user: Uuid,
        aud: &str,
    ) -> reqwest::RequestBuilder {
        self.http
            .request(method.clone(), format!("{}{path}", self.served.url))
            .header("accept", "application/vnd.api+json")
            .header("content-type", "application/vnd.api+json")
            .header(
                "kn-assertion",
                self.signer
                    .for_request(aud, tenant, Some(user), method.as_str(), path),
            )
    }
    pub(crate) async fn stop(self) {
        self.served.stop().await;
        self.core_task.abort();
        self.store.db.close().await;
    }
}
pub(crate) fn public_body() -> Value {
    json!({"data":{"type":"email-messages","attributes":{"to":"ada@example.com","templateKey":"user.invite","variables":{"firstName":"Ada","actionUrl":"https://example.com/#SECRET-LINK"}}}})
}
pub(crate) async fn json_response(response: reqwest::Response) -> Value {
    serde_json::from_str(&response.text().await.unwrap()).unwrap()
}
#[sqlx::test(migrations = false)]
async fn public_send_log_fresh_permissions_and_rate_limit(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let path = "/alpha/api/notify/email-messages";
    let tenant = stack.core.a;
    let user = stack.core.user_a;
    let response = stack
        .request(Method::POST, path, tenant, user, AUDIENCE)
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let location = response.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_owned();
    let doc = json_response(response).await;
    assert_eq!(doc["jsonapi"]["version"], "1.1");
    assert_eq!(doc["data"]["attributes"]["subject"], "Hello Ada");
    assert_eq!(
        doc["data"]["relationships"]["sentBy"]["data"]["id"],
        user.to_string()
    );
    assert!(!doc.to_string().contains("SECRET-LINK"));
    let response = stack
        .request(Method::POST, path, tenant, user, AUDIENCE)
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        response.headers()[header::RETRY_AFTER]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            > 0
    );
    assert_eq!(
        stack.core.template_reads.load(Ordering::SeqCst),
        1,
        "rate refusal precedes template read"
    );
    let response = stack
        .request(
            Method::GET,
            &format!("{location}?fields[email-messages]=status"),
            tenant,
            user,
            AUDIENCE,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let doc = json_response(response).await;
    assert_eq!(doc["data"]["attributes"].as_object().unwrap().len(), 1);
    assert!(doc["data"].get("relationships").is_none());
    let response = stack
        .request(
            Method::GET,
            &location,
            stack.core.b,
            stack.core.user_b,
            AUDIENCE,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "assertion tenant does not match URL slug"
    );
    let other_location = location.replacen("/alpha/", "/beta/", 1);
    let response = stack
        .request(
            Method::GET,
            &other_location,
            stack.core.b,
            stack.core.user_b,
            AUDIENCE,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    stack
        .core
        .permissions
        .lock()
        .unwrap()
        .retain(|permission| permission != "SEND_EMAIL");
    let response = stack
        .request(Method::POST, path, tenant, user, AUDIENCE)
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "principal permissions read fresh"
    );
    let mut invalid = public_body();
    invalid["data"]["attributes"]["to"] = "Display <ada@example.com>".into();
    let response = stack
        .request(Method::POST, path, tenant, user, AUDIENCE)
        .body(invalid.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "attributes validated before permission"
    );
    stack.core.active.store(false, Ordering::SeqCst);
    let response = stack
        .request(Method::GET, path, tenant, user, AUDIENCE)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(stack.core.principal_reads.load(Ordering::SeqCst) >= 4);
    stack.stop().await;
}
#[sqlx::test(migrations = false)]
async fn credential_test_route_is_token_first_no_store_and_never_connects_over_plaintext(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let url = format!("{}{CREDENTIAL_TESTS_PATH}", stack.served.url);
    // A relay that records any connection: with `notify.smtp.tls` `none` nothing may reach it.
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let body = json!({
        "credentialType": "smtp-login",
        "properties": {"host": "localhost", "username": "kelta"},
        "secret": {"password": "SECRET-PASSWORD"},
        "timeoutMs": 1000
    });
    let response = stack
        .http
        .post(&url)
        .header("authorization", "Bearer wrong")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.text().await.unwrap().is_empty());
    let response = stack
        .http
        .post(&url)
        .header("authorization", "Bearer internal-test-token")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let answer = json_response(response).await;
    assert_eq!(
        answer,
        json!({"status": "FAILED", "code": "TLS_REQUIRED", "durationMs": 0})
    );
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), relay.accept())
            .await
            .is_err(),
        "TLS_REQUIRED must not connect"
    );
    for bad in [
        json!({"credentialType": "github-token", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": "SECRET-PASSWORD"}, "timeoutMs": 1000}),
        json!({"credentialType": "smtp-login", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": "SECRET-PASSWORD"}, "timeoutMs": 999}),
        json!({"credentialType": "smtp-login", "properties": {"host": "local host", "username": "kelta"}, "secret": {"password": "SECRET-PASSWORD"}, "timeoutMs": 1000}),
        json!({"credentialType": "smtp-login", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": "SECRET-PASSWORD", "extra": 1}, "timeoutMs": 1000}),
    ] {
        let response = stack
            .http
            .post(&url)
            .header("authorization", "Bearer internal-test-token")
            .body(bad.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let text = response.text().await.unwrap();
        assert!(!text.contains("SECRET-PASSWORD") && !text.contains("kelta"));
    }
    stack.admission.store(false, Ordering::Release);
    let response = stack
        .http
        .post(&url)
        .header("authorization", "Bearer internal-test-token")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    stack.stop().await;
}

#[sqlx::test(migrations = false)]
async fn internal_send_is_token_first_idempotent_and_bypasses_public_cap(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let path = "/internal/notify/send";
    let url = format!("{}{path}", stack.served.url);
    let response = stack
        .http
        .post(&url)
        .header("authorization", "Bearer wrong")
        .body("not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.text().await.unwrap().is_empty());
    let response = stack
        .request(
            Method::POST,
            "/alpha/api/notify/email-messages",
            stack.core.a,
            stack.core.user_a,
            AUDIENCE,
        )
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    stack.core.permissions.lock().unwrap().clear();
    let payload = json!({"tenantId":stack.core.a,"source":"kn-identity","idempotencyKey":"intent-SECRET","to":"ada@example.com","templateKey":"user.invite","variables":{"actionUrl":"https://example.com/#SECRET-LINK"}});
    let response = stack
        .http
        .post(&url)
        .header("authorization", "Bearer internal-test-token")
        .body(payload.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    let first = json_response(response).await;
    assert_eq!(first["replayed"], false);
    stack.core.templates.store(false, Ordering::SeqCst);
    let reads = stack.core.template_reads.load(Ordering::SeqCst);
    let response = stack
        .http
        .post(&url)
        .header("authorization", "Bearer internal-test-token")
        .body(payload.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let replay = json_response(response).await;
    assert_eq!(replay["id"], first["id"]);
    assert_eq!(replay["replayed"], true);
    assert_eq!(
        stack.core.template_reads.load(Ordering::SeqCst),
        reads,
        "replay must not render or queue again"
    );
    assert!(!replay.to_string().contains("SECRET"));
    stack.core.templates.store(true, Ordering::SeqCst);
    let invalid = json!({"tenantId":stack.core.a,"source":"kn-identity","to":"ada@example.com","templateKey":"user.invite","variables":{}});
    let response = stack
        .http
        .post(&url)
        .header("authorization", "Bearer internal-test-token")
        .body(invalid.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let doc = json_response(response).await;
    assert_eq!(
        doc["errors"][0]["source"]["pointer"],
        "/variables/actionUrl"
    );
    let mut admin = stack.store.tdb.admin().await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.email_message")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(count, 2);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(count, 2);
    stack.stop().await;
}
#[sqlx::test(migrations = false)]
async fn owned_prefix_fallback_is_audited_and_does_not_shadow_core(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let routes = public(stack.api.clone());
    let mut listener_table = kn_service::Process::new(kn_service::BuildInfo {
        name: AUDIENCE,
        version: "0.0.0",
    })
    .route_table();
    listener_table.extend(routes.table().iter().copied());
    listener_table.extend(internal(stack.api.clone()).table().iter().copied());
    let table = listener_table
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!("route_table", table);
    let declared =
        kn_routes::RoutesFile::parse(include_bytes!("../../package/routes.json")).unwrap();
    assert_eq!(declared.owner, AUDIENCE);
    let declared = declared.into_routes();
    assert!(
        declared
            .iter()
            .all(|route| route.target == kn_routes::Target::Service(kn_routes::Service::Notify))
    );
    let fallback = declared
        .iter()
        .find(|route| route.id == "notify.api")
        .unwrap();
    let pattern = kn_routes::Pattern::parse(&fallback.path).unwrap();
    assert!(pattern.matches(&["api", "notify"]));
    assert!(pattern.matches(&["api", "notify", "unknown", "deep"]));
    let prefixes = kn_routes::ApiPrefixes::contract();
    let owned: Vec<_> = prefixes
        .0
        .iter()
        .filter(|(_, owner)| owner.as_str() == AUDIENCE)
        .map(|(prefix, _)| prefix.as_str())
        .collect();
    assert_eq!(owned, ["notify"]);
    for entry in routes.table() {
        assert!(
            entry
                .path
                .starts_with(&format!("/{{slug}}/api/{}", owned[0]))
        );
    }
    let paths: Vec<_> = routes.table().iter().map(|entry| entry.path).collect();
    kn_service::check_api_routes_have_a_policy(&routes, &paths).unwrap();
    let normalized: Vec<_> = routes
        .table()
        .iter()
        .map(|entry| kn_service::RouteEntry {
            method: entry.method,
            path: entry.path.strip_prefix("/{slug}").unwrap_or(entry.path),
        })
        .collect();
    let allowed = format!("/api/{}/{{*path}}", owned[0]);
    kn_service::check_no_wildcard_under_api(&normalized, &[allowed.as_str()]).unwrap();
    for path in [
        "/alpha/api/notify",
        "/alpha/api/notify/unknown",
        "/alpha/api/notify/unknown/deep/path",
    ] {
        let response = stack
            .request(Method::GET, path, stack.core.a, stack.core.user_a, AUDIENCE)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/vnd.api+json"
        );
        assert_eq!(json_response(response).await["jsonapi"]["version"], "1.1");
        let response = stack
            .request(
                Method::GET,
                path,
                stack.core.a,
                stack.core.user_a,
                "kn-core",
            )
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let path = "/alpha/api/notify/unknown";
    let response = stack
        .request(Method::PUT, path, stack.core.a, stack.core.user_a, AUDIENCE)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let path = "/alpha/api/notify/email-messages";
    let response = stack
        .request(Method::PUT, path, stack.core.a, stack.core.user_a, AUDIENCE)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/vnd.api+json"
    );
    let response = stack
        .request(
            Method::HEAD,
            path,
            stack.core.a,
            stack.core.user_a,
            AUDIENCE,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.bytes().await.unwrap().is_empty());
    for path in ["/alpha/api/accounts", "/alpha/api/accounts/123"] {
        let response = stack
            .request(
                Method::GET,
                path,
                stack.core.a,
                stack.core.user_a,
                "kn-core",
            )
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            json_response(response).await["meta"]["sentinel"]
                .as_str()
                .unwrap()
                .starts_with("Core")
        );
    }
    stack.stop().await;
}

#[sqlx::test(migrations = false)]
async fn startup_gate_refuses_writes_and_internal_token_still_precedes_parsing(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    stack.admission.store(false, Ordering::Release);
    let response = stack
        .request(
            Method::POST,
            "/alpha/api/notify/email-messages",
            stack.core.a,
            stack.core.user_a,
            AUDIENCE,
        )
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    let url = format!("{}{INTERNAL_PATH}", stack.served.url);
    let response = stack.http.post(&url).body("not-json").send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = stack
        .http
        .post(&url)
        .bearer_auth("internal-test-token")
        .body("not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(stack.core.template_reads.load(Ordering::Acquire), 0);
    let mut admin = stack.store.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.email_message")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    stack.admission.store(true, Ordering::Release);
    let response = stack
        .request(
            Method::POST,
            "/alpha/api/notify/email-messages",
            stack.core.a,
            stack.core.user_a,
            AUDIENCE,
        )
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    stack.stop().await;
}

#[sqlx::test(migrations = false)]
async fn oversized_public_request_keeps_the_normal_jsonapi_resource_path(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let mut stack = Stack::new(pool, connect).await;
    let limited = Served::start_with_limit(stack.api.clone(), Some(1024)).await;
    let original = std::mem::replace(&mut stack.served, limited);
    original.stop().await;
    let response = stack
        .request(
            Method::POST,
            "/alpha/api/notify/email-messages",
            stack.core.a,
            stack.core.user_a,
            AUDIENCE,
        )
        .body(vec![b'x'; 2048])
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/vnd.api+json"
    );
    let body = json_response(response).await;
    assert_eq!(body["errors"][0]["code"], "PAYLOAD_TOO_LARGE");
    assert_eq!(
        body["errors"][0]["meta"]["path"],
        "/api/notify/email-messages"
    );
    assert!(
        body["errors"][0]["meta"]["requestId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    assert_eq!(stack.core.principal_reads.load(Ordering::Acquire), 0);
    assert_eq!(stack.core.template_reads.load(Ordering::Acquire), 0);
    stack.stop().await;
}
fn job_run(run: Uuid, tenant: Uuid, job_type: &str, parameters: Value) -> Value {
    json!({"runId": run, "tenantId": tenant, "jobType": job_type, "dueAt": "2026-11-08T03:07:00Z", "parameters": parameters})
}
impl Stack {
    async fn job(&self, body: &Value, token: Option<&str>) -> reqwest::Response {
        let request = self
            .http
            .post(format!("{}{JOB_RUNS_PATH}", self.served.url))
            .header("content-type", "application/json")
            .body(body.to_string());
        match token {
            Some(token) => request.header("authorization", format!("Bearer {token}")),
            None => request,
        }
        .send()
        .await
        .unwrap()
    }
}
/// kn-dev spec p3/04 C15: the job port is token first, refuses an unknown type, parameters and an
/// unknown or inactive tenant, waits for admission, and runs the email log's retention for the
/// tenant, answering the shared output.
#[sqlx::test(migrations = false)]
async fn the_port_runs_a_tenant_job_and_answers_its_output(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let (a, b) = (stack.store.a.clone(), stack.store.b.clone());
    crate::retention::it::row(&stack.store, &a, "SENT", 400).await;
    crate::retention::it::row(&stack.store, &a, "QUEUED", 400).await;
    crate::retention::it::row(&stack.store, &b, "SENT", 400).await;
    let body = job_run(
        Uuid::now_v7(),
        a.id().as_uuid(),
        crate::retention::JOB_TYPE,
        json!({}),
    );
    for token in [None, Some("wrong-token")] {
        let response = stack.job(&body, token).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.text().await.unwrap().is_empty());
    }
    let token = Some("internal-test-token");
    let refusals = [
        (
            job_run(Uuid::now_v7(), a.id().as_uuid(), "notify.other", json!({})),
            400,
            "UNKNOWN_JOB_TYPE",
        ),
        (
            job_run(
                Uuid::now_v7(),
                a.id().as_uuid(),
                crate::retention::JOB_TYPE,
                json!({"dryRun": false}),
            ),
            400,
            "PARAMETERS_INVALID",
        ),
        (
            json!({"runId": Uuid::now_v7(), "tenantId": a.id().as_uuid()}),
            400,
            "INVALID_PAYLOAD",
        ),
        (
            job_run(
                Uuid::now_v7(),
                Uuid::now_v7(),
                crate::retention::JOB_TYPE,
                json!({}),
            ),
            404,
            "TENANT_NOT_FOUND",
        ),
    ];
    for (refused, status, code) in refusals {
        let response = stack.job(&refused, token).await;
        assert_eq!(response.status().as_u16(), status, "{refused}");
        let error = json_response(response).await;
        assert_eq!(error["errors"][0]["code"], code, "{error}");
    }
    stack.core.active.store(false, Ordering::SeqCst);
    assert_eq!(
        stack.job(&body, token).await.status(),
        StatusCode::NOT_FOUND
    );
    stack.core.active.store(true, Ordering::SeqCst);
    stack.admission.store(false, Ordering::Release);
    assert_eq!(
        stack.job(&body, token).await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    stack.admission.store(true, Ordering::Release);
    let response = stack.job(&body, token).await;
    assert_eq!(response.status(), StatusCode::OK);
    let answer = json_response(response).await;
    let output = &answer["output"];
    assert_eq!(output["dryRun"], false, "{answer}");
    assert_eq!(
        (output["matched"].as_u64(), output["deleted"].as_u64()),
        (Some(1), Some(1)),
        "{answer}"
    );
    assert_eq!(output["remaining"], false);
    assert!(
        output["cutoff"]
            .as_str()
            .unwrap()
            .parse::<jiff::Timestamp>()
            .is_ok()
    );
    assert_eq!(
        crate::retention::it::rows(&stack.store, &a).await,
        [("QUEUED".to_owned(), 400)]
    );
    assert_eq!(
        crate::retention::it::rows(&stack.store, &b).await,
        [("SENT".to_owned(), 400)]
    );
    stack.stop().await;
}
/// kn-dev spec p3/04 C15: core retries a run with the same run id; the second run deletes nothing
/// twice and answers its output.
#[sqlx::test(migrations = false)]
async fn a_repeated_run_id_is_safe(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let a = stack.store.a.clone();
    crate::retention::it::row(&stack.store, &a, "FAILED", 400).await;
    crate::retention::it::row(&stack.store, &a, "SENT", 1).await;
    let body = job_run(
        Uuid::now_v7(),
        a.id().as_uuid(),
        crate::retention::JOB_TYPE,
        json!({}),
    );
    let mut deleted = Vec::new();
    for _ in 0..2 {
        let response = stack.job(&body, Some("internal-test-token")).await;
        assert_eq!(response.status(), StatusCode::OK);
        deleted.push(
            json_response(response).await["output"]["deleted"]
                .as_u64()
                .unwrap(),
        );
    }
    assert_eq!(deleted, [1, 0]);
    assert_eq!(
        crate::retention::it::rows(&stack.store, &a).await,
        [("SENT".to_owned(), 1)]
    );
    stack.stop().await;
}
