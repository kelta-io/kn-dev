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

/// A via-keyed read's `(systemPermissions, readOnlySystemPermissions)`.
pub(crate) type ViaGrants = (Vec<String>, Vec<String>);
pub(crate) struct Core {
    pub(crate) a: Uuid,
    pub(crate) b: Uuid,
    pub(crate) user_a: Uuid,
    pub(crate) user_b: Uuid,
    pub(crate) active: AtomicBool,
    pub(crate) permissions: Mutex<Vec<String>>,
    pub(crate) templates: AtomicBool,
    pub(crate) template_reads: AtomicUsize,
    /// The query of every template read, in order (kn-dev spec p9/08 R18: `orgNode`).
    pub(crate) template_queries: Mutex<Vec<String>>,
    pub(crate) principal_reads: AtomicUsize,
    /// How long a template read waits before it answers.
    pub(crate) template_delay_ms: AtomicU64,
    /// The `module-call` ring core publishes on `GET /internal/modules/module-call-jwks`.
    pub(crate) module_keys: Mutex<Vec<kn_jose::PublicKey>>,
    /// How many times that set was read.
    pub(crate) jwks_reads: AtomicUsize,
    /// While set, the set answers 503.
    pub(crate) jwks_down: AtomicBool,
    /// `email-suppressions` (kn-dev spec p5/13 C24): (tenant, address) → reason.
    pub(crate) suppressions: Mutex<std::collections::BTreeMap<(Uuid, String), String>>,
    /// The upsert bodies core received, in order.
    pub(crate) upserts: Mutex<Vec<Value>>,
    /// The stops core received (kn-dev spec p11/06 R19), in order.
    pub(crate) stops: Mutex<Vec<Value>>,
    /// While set, the module-record routes and the stops answer 503.
    pub(crate) records_down: AtomicBool,
    /// Core's via-keyed reads (kn-dev spec p8/06 R5(a)): install principal → the meet's
    /// `(systemPermissions, readOnlySystemPermissions)`; an unknown one is `404`.
    pub(crate) via: Mutex<std::collections::BTreeMap<Uuid, ViaGrants>>,
    /// Every via-keyed read's `via`.
    pub(crate) via_reads: Mutex<Vec<Uuid>>,
    /// The `orgAssignment` of every principal read, in order (kn-dev spec p9/02 C14).
    pub(crate) assignment_reads: Mutex<Vec<Option<String>>>,
    /// The reservations core received: `(plan, body)`.
    pub(crate) reservations: Mutex<Vec<(Uuid, Value)>>,
    /// The `PLAN_MISMATCH` reason core answers, or `None` for `204`.
    pub(crate) mismatch: Mutex<Option<String>>,
    /// The outcomes core received: `(plan, body)`.
    pub(crate) outcomes: Mutex<Vec<(Uuid, Value)>>,
}
async fn reservations(
    State(core): State<Arc<Core>>,
    Path(plan): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    core.reservations.lock().unwrap().push((plan, body));
    match core.mismatch.lock().unwrap().clone() {
        None => StatusCode::NO_CONTENT.into_response(),
        Some(reason) => (
            StatusCode::CONFLICT,
            Json(json!({"errors": [{"status": "409", "code": "PLAN_MISMATCH", "meta": {"reason": reason}}]})),
        )
            .into_response(),
    }
}
async fn outcomes(
    State(core): State<Arc<Core>>,
    Path(plan): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    core.outcomes.lock().unwrap().push((plan, body));
    StatusCode::NO_CONTENT.into_response()
}
async fn record_lookups(
    State(core): State<Arc<Core>>,
    Path((tenant, collection)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if core.records_down.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    assert_eq!(collection, "email-suppressions");
    assert_eq!(body["field"], "address");
    let address = body["value"].as_str().unwrap().to_ascii_lowercase();
    let records: Vec<Value> = core
        .suppressions
        .lock()
        .unwrap()
        .get(&(tenant, address.clone()))
        .map(|reason| json!({"id": Uuid::nil(), "address": address, "reason": reason}))
        .into_iter()
        .collect();
    Json(json!({"records": records})).into_response()
}
async fn record_upserts(
    State(core): State<Arc<Core>>,
    Path((tenant, collection)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if core.records_down.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    assert_eq!(collection, "email-suppressions");
    core.upserts.lock().unwrap().push(body.clone());
    let address = body["match"]["value"].as_str().unwrap().to_owned();
    let reason = body["create"]["reason"].as_str().unwrap().to_owned();
    let mut all = core.suppressions.lock().unwrap();
    let outcome = match all.get(&(tenant, address.clone())).cloned() {
        None => {
            all.insert((tenant, address), reason);
            "created"
        }
        Some(old) => {
            let widens = body["widen"]["when"]["in"]
                .as_array()
                .is_some_and(|list| list.iter().any(|value| value == &json!(old)));
            if widens {
                all.insert(
                    (tenant, address),
                    body["widen"]["set"]["reason"].as_str().unwrap().to_owned(),
                );
                "widened"
            } else {
                "unchanged"
            }
        }
    };
    Json(json!({"id": Uuid::nil(), "outcome": outcome})).into_response()
}
async fn report_schedule_stops(
    State(core): State<Arc<Core>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if core.records_down.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    core.stops.lock().unwrap().push(body);
    StatusCode::NO_CONTENT.into_response()
}
async fn module_call_jwks(State(core): State<Arc<Core>>, headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    core.jwks_reads.fetch_add(1, Ordering::SeqCst);
    if core.jwks_down.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let set = kn_jose::KeySet::new(core.module_keys.lock().unwrap().clone());
    ([(header::CACHE_CONTROL, "no-store")], Json(set.document())).into_response()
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
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    core.principal_reads.fetch_add(1, Ordering::SeqCst);
    if !((tenant == core.a && user == core.user_a) || (tenant == core.b && user == core.user_b)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    // As core answers (kn-dev spec p9/02 C14): permissions only at the caller's bound assignment
    // (the test signer's default binding), and none without `orgAssignment`.
    let asked = query.get("orgAssignment").cloned();
    core.assignment_reads.lock().unwrap().push(asked.clone());
    let bound = kn_service::assertion::testing::default_binding(tenant, user);
    let assignment = asked.as_ref().map(|asked| {
        (*asked == bound.assignment.to_string()).then(|| {
            json!({"id":bound.assignment,"orgNodeId":bound.node,"status":"ACTIVE","effectivelySuspended":false,"accessCutoffAt":null})
        })
    });
    let held = matches!(assignment, Some(Some(_)));
    if let Some(via) = query.get("via") {
        let Ok(via) = via.parse::<Uuid>() else {
            return StatusCode::NOT_FOUND.into_response();
        };
        core.via_reads.lock().unwrap().push(via);
        let Some((system, read_only)) = core.via.lock().unwrap().get(&via).cloned() else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let (system, read_only) = if held {
            (system, read_only)
        } else {
            (Vec::new(), Vec::new())
        };
        return Json(json!({"tenantId":tenant,"userId":user,"status":"ACTIVE","systemPermissions":system,"readOnlySystemPermissions":read_only,"via":via,"assignment":assignment.flatten()})).into_response();
    }
    let system = if held {
        core.permissions.lock().unwrap().clone()
    } else {
        Vec::new()
    };
    let mut body =
        json!({"tenantId":tenant,"userId":user,"status":"ACTIVE","systemPermissions":system});
    if let Some(assignment) = assignment {
        body["assignment"] = assignment.unwrap_or(Value::Null);
    }
    Json(body).into_response()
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
    core.template_queries
        .lock()
        .unwrap()
        .push(query.clone().unwrap_or_default());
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
    // A template whose subject is the brand's name at the read's node (kn-dev spec p9/08 R18):
    // core answers `brand.name` at a named node, `null` at the root.
    if key == "node.notice" {
        let name = query
            .as_deref()
            .is_some_and(|query| query.contains("orgNode="))
            .then_some("North Branch");
        return Json(json!({"key":key,"variants":[{"locale":"en","subject":"{{ tenant.brand.name or tenant.name }}","html":"<p>{{ tenant.brand.name or tenant.name }}</p>","text":null,"variables":{"type":"object","properties":{},"additionalProperties":false},"version":1}],"brand":{"logoUrl":null,"primaryColor":null,"name":name}})).into_response();
    }
    // A bulk tenant template (kn-dev spec p5/13 C2).
    if key == "news.weekly" {
        return Json(json!({"key":key,"variants":[{"locale":"en","subject":"News","html":"<p>News</p>","text":null,"variables":{"type":"object","properties":{},"additionalProperties":false},"version":1,"transactional":false}]})).into_response();
    }
    // The unsubscribe pages (C10): English and German, `de` with a hostile body.
    if let Some(page) = key.strip_prefix("notify.unsubscribe.") {
        let locales = query.unwrap_or_default();
        let mut variants = vec![
            json!({"locale":"en","subject":format!("{page} <b>&</b>"),"html":format!("<p>en {page} {{{{ tenant.name }}}}</p>"),"text":null,"variables":{"type":"object","properties":{},"additionalProperties":false},"version":1}),
        ];
        if locales.contains("de") {
            variants.push(json!({"locale":"de","subject":format!("de {page}"),"html":"<p>de</p><script>alert(1)</script><meta http-equiv=\"refresh\" content=\"0;url=https://evil.example.com\"><form action=\"https://evil.example.com\"><input name=\"x\"></form><a href=\"javascript:alert(1)\" onclick=\"x()\">j</a><a href=\"https://ok.example.com\" style=\"color:red\">ok</a><img src=\"https://evil.example.com/p.png\"><img src=\"data:image/png;base64,AA==\">","text":null,"variables":{"type":"object","properties":{},"additionalProperties":false},"version":1}));
        }
        return Json(json!({"key":key,"variants":variants})).into_response();
    }
    // The package's own (kn-dev spec p11/06 R17).
    if key.starts_with("report.") {
        let mut variant = crate::package::tests::template(&key);
        variant["version"] = json!(1);
        return Json(json!({"key":key,"variants":[variant]})).into_response();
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
            .merge(modules(api.clone()))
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
    pub(crate) api: Arc<Api>,
    pub(crate) core: Arc<Core>,
    core_task: tokio::task::JoinHandle<()>,
    pub(crate) served: Served,
    pub(crate) http: reqwest::Client,
    signer: TestSigner,
    pub(crate) admission: Arc<AtomicBool>,
    /// The `module-call` key core signs native calls with.
    pub(crate) module_key: kn_jose::SigningKey,
    /// The settings source: a test sets a tenant's values before its first request.
    pub(crate) layers: Arc<StaticLayers>,
}
/// The issuer of the stand-in core's module calls (`platform.public-base-url` + `/api/modules`).
pub(crate) const ISSUER: &str = "https://kn.test/api/modules";
/// A system caller's `caller` claim on a port call.
pub(crate) fn system_caller(module: &str) -> kn_jose::call::Caller {
    kn_jose::call::Caller {
        sub: module.to_owned(),
        user_type: kn_jose::call::USER_TYPE_SYSTEM.to_owned(),
        source: Some(kn_jose::call::SOURCE_PORT.to_owned()),
        via: None,
        nid: None,
        aid: None,
    }
}
/// An install principal's `caller` claim on a port call.
pub(crate) fn service_caller(principal: Uuid) -> kn_jose::call::Caller {
    kn_jose::call::Caller {
        sub: principal.to_string(),
        user_type: "SERVICE".to_owned(),
        source: Some(kn_jose::call::SOURCE_PORT.to_owned()),
        via: None,
        nid: None,
        aid: None,
    }
}
/// One native call core would send: the path (under the native address), the scope, the body,
/// the key and the caller.
#[derive(Clone)]
pub(crate) struct Native<'a> {
    pub(crate) method: Method,
    pub(crate) path: &'a str,
    /// `None`: the platform-scope credential test.
    pub(crate) tenant: Option<Uuid>,
    pub(crate) body: Option<&'a Value>,
    pub(crate) idempotency_key: Option<&'a str>,
    pub(crate) caller: Option<kn_jose::call::Caller>,
}
impl Native<'_> {
    pub(crate) fn post<'a>(path: &'a str, tenant: Uuid, body: &'a Value) -> Native<'a> {
        Native {
            method: Method::POST,
            path,
            tenant: Some(tenant),
            body: Some(body),
            idempotency_key: None,
            caller: None,
        }
    }
}
/// The claims of `call` for `slug`, issued now: what core's `core_modules::native::bind` signs.
pub(crate) fn native_claims(call: &Native<'_>, slug: &str) -> kn_jose::call::CallClaims {
    let below = call
        .path
        .strip_prefix(crate::module_calls::BASE_PATH)
        .unwrap();
    let (path, query) = match below.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (below, None),
    };
    let body = call.body.map(|body| body.to_string()).unwrap_or_default();
    let outgoing = kn_jose::call::OutgoingCall {
        method: call.method.as_str(),
        base_url: crate::module_calls::NATIVE_BASE,
        path,
        query,
        body: body.as_bytes(),
        content_type: call.body.map(|_| "application/json"),
        idempotency_key: call.idempotency_key,
        access_token: None,
        principal_token: None,
    };
    let now = jiff::Timestamp::now().as_second();
    let jti = Uuid::new_v4().to_string();
    match call.tenant {
        Some(tenant) => kn_jose::call::CallClaims::bind(
            kn_jose::call::CallSubject {
                issuer: ISSUER,
                install_id: crate::package::MODULE_ID,
                tenant_id: &tenant.to_string(),
                tenant_slug: slug,
                caller: call.caller.clone(),
                route: None,
            },
            &outgoing,
            now,
            30,
            jti,
        ),
        None => kn_jose::call::CallClaims::bind_platform(ISSUER, &outgoing, now, 30, jti).unwrap(),
    }
}
impl Stack {
    pub(crate) async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::new_configured(pool, connect, |_| {}).await
    }

    pub(crate) async fn new_configured(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        configure: impl FnOnce(&mut Layers),
    ) -> Self {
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
            template_queries: Mutex::new(Vec::new()),
            principal_reads: AtomicUsize::new(0),
            template_delay_ms: AtomicU64::new(0),
            module_keys: Mutex::new(Vec::new()),
            jwks_reads: AtomicUsize::new(0),
            jwks_down: AtomicBool::new(false),
            suppressions: Mutex::new(std::collections::BTreeMap::new()),
            upserts: Mutex::new(Vec::new()),
            stops: Mutex::new(Vec::new()),
            records_down: AtomicBool::new(false),
            via: Mutex::new(std::collections::BTreeMap::new()),
            via_reads: Mutex::new(Vec::new()),
            assignment_reads: Mutex::new(Vec::new()),
            reservations: Mutex::new(Vec::new()),
            mismatch: Mutex::new(None),
            outcomes: Mutex::new(Vec::new()),
        });
        let (module_key, _) = kn_jose::SigningKey::generate().unwrap();
        core.module_keys
            .lock()
            .unwrap()
            .push(module_key.public_key().clone());
        let router = Router::new()
            .route("/internal/tenants/{id}", get(tenant))
            .route("/internal/principals/{tenant}/{user}", get(principal))
            .route("/internal/message-templates/{tenant}/{key}", get(templates))
            .route("/internal/modules/module-call-jwks", get(module_call_jwks))
            .route(
                "/internal/operation-plans/{plan}/reservations",
                axum::routing::post(reservations),
            )
            .route(
                "/internal/operation-plans/{plan}/outcomes",
                axum::routing::post(outcomes),
            )
            .route(
                "/internal/tenants/{id}/module-records/{collection}/lookups",
                axum::routing::post(record_lookups),
            )
            .route(
                "/internal/tenants/{id}/module-records/{collection}/upserts",
                axum::routing::post(record_upserts),
            )
            .route(
                "/internal/report-schedule-stops",
                axum::routing::post(report_schedule_stops),
            )
            .with_state(core.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let core_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut definitions = crate::settings::definitions();
        definitions.push(public_base_url_definition());
        let mut layers = Layers {
            definitions,
            values: vec![
                PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: crate::settings::PUBLIC_BASE_URL.to_owned(),
                    value: "https://kn.test/".into(),
                },
                PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: "notify.modules.max-sends-per-hour".to_owned(),
                    value: 2.into(),
                },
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
                // The From a port call's Message-ID is fixed from (kn-dev spec p6/06 C13).
                PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: "notify.from.address".to_owned(),
                    value: "sender@example.com".into(),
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
        configure(&mut layers);
        let layers = Arc::new(StaticLayers::new(layers));
        let settings = NotifySettings::new(Settings::new(
            layers.clone(),
            crate::settings::fallback_registry(),
        ));
        settings.settings().load().await.unwrap();
        let signer = TestSigner::new();
        let admission = Arc::new(AtomicBool::new(true));
        let flag = admission.clone();
        let client = core_client::Client::new(
            base,
            kn_config::Secret::new("internal-test-token".to_owned()),
        )
        .unwrap();
        let calls = crate::module_calls::Calls::new(client.clone(), settings.clone());
        let api = Api::new_gated(
            store.db.clone(),
            store.outbox.clone(),
            client,
            settings,
            Verifier::new(signer.keys(), AUDIENCE),
            calls,
            Live::from_fn(move || flag.load(Ordering::Acquire)),
            crate::tls::Roots::webpki(),
            test_keys(),
            crate::push::web_push::Channel::new(
                core_vault::web_push::provider::Providers::reviewed(),
                &crate::tls::Roots::webpki(),
            ),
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
            module_key,
            layers,
        }
    }
    /// `call` as core sends it: signed with the `module-call` key for kn-notify's native base.
    pub(crate) fn native(&self, call: &Native<'_>) -> reqwest::RequestBuilder {
        let slug = match call.tenant {
            Some(tenant) if tenant == self.core.b => "beta",
            _ => "alpha",
        };
        let token = native_claims(call, slug).sign(&self.module_key).unwrap();
        self.native_with(call, &token)
    }
    /// `call` with the assertion `token`.
    pub(crate) fn native_with(&self, call: &Native<'_>, token: &str) -> reqwest::RequestBuilder {
        let mut request = self
            .http
            .request(
                call.method.clone(),
                format!("{}{}", self.served.url, call.path),
            )
            .header("authorization", format!("Bearer {token}"));
        if let Some(body) = call.body {
            request = request
                .header("content-type", "application/json")
                .body(body.to_string());
        }
        if let Some(key) = call.idempotency_key {
            request = request.header("idempotency-key", key);
        }
        request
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
    /// [`Stack::request`] with the credential bound at `node` (kn-dev spec p9/08 R19): the
    /// default binding's assignment, so the stand-in core grants its permissions.
    pub(crate) fn request_at(
        &self,
        method: Method,
        path: &str,
        tenant: Uuid,
        user: Uuid,
        node: Uuid,
    ) -> reqwest::RequestBuilder {
        let binding = kn_service::assertion::Binding {
            node,
            ..kn_service::assertion::testing::default_binding(tenant, user)
        };
        self.http
            .request(method.clone(), format!("{}{path}", self.served.url))
            .header("accept", "application/vnd.api+json")
            .header("content-type", "application/vnd.api+json")
            .header(
                "kn-assertion",
                self.signer.bound(binding).for_request(
                    AUDIENCE,
                    tenant,
                    Some(user),
                    method.as_str(),
                    path,
                ),
            )
    }
    /// A delegated token's request (kn-dev spec p5/01 C14): `amr` `delegated`, `act` `via`.
    pub(crate) fn delegated(
        &self,
        method: Method,
        path: &str,
        tenant: Uuid,
        user: Uuid,
        via: Uuid,
    ) -> reqwest::RequestBuilder {
        self.http
            .request(method.clone(), format!("{}{path}", self.served.url))
            .header("accept", "application/vnd.api+json")
            .header("content-type", "application/vnd.api+json")
            .header(
                "kn-assertion",
                self.signer.for_request_delegated(
                    AUDIENCE,
                    tenant,
                    user,
                    via,
                    method.as_str(),
                    path,
                ),
            )
    }
    /// A request to a public route (kn-dev spec p5/13 C13): the edge's `tid`-only assertion.
    pub(crate) fn public(
        &self,
        method: Method,
        path_and_query: &str,
        tenant: Uuid,
    ) -> reqwest::RequestBuilder {
        self.http
            .request(
                method.clone(),
                format!("{}{path_and_query}", self.served.url),
            )
            .header(
                "kn-assertion",
                self.signer
                    .for_request(AUDIENCE, tenant, None, method.as_str(), path_and_query),
            )
    }
    pub(crate) async fn stop(self) {
        self.served.stop().await;
        self.core_task.abort();
        self.store.db.close().await;
    }
}
/// Core's `platform.public-base-url` definition, which the stand-in layers serve.
pub(crate) fn public_base_url_definition() -> kn_settings::Definition {
    serde_json::from_value(json!({
        "key": crate::settings::PUBLIC_BASE_URL, "label": "Platform public base URL",
        "description": "The module issuer's base.", "category": "platform", "owner": "core",
        "schema": {"type": "string", "maxLength": 2048}, "default": "",
        "allowedScopes": ["platform"], "exposure": "platform"
    }))
    .unwrap()
}
pub(crate) fn public_body() -> Value {
    json!({"data":{"type":"email-messages","attributes":{"to":"ada@example.com","templateKey":"user.invite","variables":{"firstName":"Ada","actionUrl":"https://example.com/#SECRET-LINK"}}}})
}
#[sqlx::test(migrations = false)]
async fn signed_browser_device_scope_and_refused_enrollment(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    const APP: &str = "kca_00000000000000000000000001";
    const OTHER: &str = "kca_00000000000000000000000002";
    const POINT: &str =
        "BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU";
    let stack = Stack::new_configured(pool, connect, |layers| {
        layers
            .definitions
            .extend(crate::test_smtp::egress_definitions());
    })
    .await;
    let (a, member) = (stack.core.a, stack.core.user_a);
    let id = Uuid::now_v7();
    let kid = vec![7u8; 16];
    let mut envelope = b"KV\x02".to_vec();
    envelope.extend_from_slice(&kid);
    envelope.extend_from_slice(&[9u8; 28]);
    let mut admin = stack.store.tdb.admin().await;
    // A protected-row fixture intentionally has unreadable ciphertext: ownership metadata and
    // consent withdrawal must never open the subscription. Core's vault tests exercise sealing.
    sqlx::query("INSERT INTO notify.push_device(id,tenant_id,user_id,platform,environment,app_id,locale,web_revision,web_key_version,web_origin,web_public_key,web_endpoint_digest,web_envelope,web_kid) VALUES($1,$2,$3,'web','production',$4,'en-US',$5,'v1','https://app.example.test',$6,$7,$8,$9)")
        .bind(id).bind(a).bind(member).bind(APP).bind(Uuid::now_v7()).bind(POINT).bind("a".repeat(43)).bind(&envelope).bind(&kid).execute(&mut admin).await.unwrap();
    let peer = Uuid::now_v7();
    let service = Uuid::now_v7();
    sqlx::query("INSERT INTO public.platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,'peer@example.test','INTERNAL','ACTIVE',now()),($3,$2,NULL,'SERVICE','ACTIVE',now())")
        .bind(peer).bind(a).bind(service).execute(&mut admin).await.unwrap();
    let mut tx = kn_db::testing::predicate_only_tx(
        &stack.store.db,
        &stack.store.a,
        kn_db::NodeBinding::root("test"),
    )
    .await
    .unwrap();
    assert!(push::store::web_member(&mut tx, peer).await.unwrap());
    assert!(!push::store::web_member(&mut tx, service).await.unwrap());
    assert!(
        push::store::web_devices(&mut tx, peer, APP)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        !push::store::unregister_web(&mut tx, peer, APP, id)
            .await
            .unwrap()
    );
    assert!(
        !push::store::unregister_web(&mut tx, service, APP, id)
            .await
            .unwrap()
    );
    tx.rollback().await.unwrap();
    let request = |method: Method, path: &str, tenant: Uuid, user: Uuid, app: &str| {
        stack
            .http
            .request(method.clone(), format!("{}{}", stack.served.url, path))
            .header("accept", "application/vnd.api+json")
            .header("content-type", "application/vnd.api+json")
            .header(
                "kn-assertion",
                stack.signer.for_request_with_app(
                    AUDIENCE,
                    tenant,
                    user,
                    method.as_str(),
                    path,
                    app,
                ),
            )
    };
    let list = "/alpha/api/notify/push-devices";
    let response = request(Method::GET, list, a, member, APP)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let document = json_response(response).await;
    assert_eq!(document["data"].as_array().unwrap().len(), 1);
    let attributes = document["data"][0]["attributes"].as_object().unwrap();
    assert_eq!(attributes.len(), 6);
    assert_eq!(attributes["platform"], "web");
    assert_eq!(attributes["appId"], APP);
    assert_eq!(attributes["keyVersion"], "v1");
    assert!(!document.to_string().contains(POINT));
    for response in [
        request(Method::GET, list, a, member, OTHER)
            .send()
            .await
            .unwrap(),
        stack
            .request(Method::GET, list, a, member, AUDIENCE)
            .send()
            .await
            .unwrap(),
        request(
            Method::GET,
            "/beta/api/notify/push-devices",
            stack.core.b,
            stack.core.user_b,
            APP,
        )
        .send()
        .await
        .unwrap(),
    ] {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_response(response).await["data"], json!([]));
    }
    let body = json!({"data":{"type":"push-devices","attributes":{"platform":"web","appId":APP,"keyVersion":"v1","locale":"en-US","subscription":{"endpoint":"https://push.example.test/capability-secret","p256dh":POINT,"auth":"AAAAAAAAAAAAAAAAAAAAAA"}}}});
    let response = request(Method::POST, list, a, member, APP)
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "the edge's proof of the body is required"
    );
    let now = jiff::Timestamp::now().as_second();
    let binding = kn_service::assertion::testing::default_binding(a, member);
    let proven = stack.signer.sign_claims(&json!({
        "iss": kn_service::assertion::ISSUER, "aud": AUDIENCE, "iat": now, "exp": now + 30,
        "tid": a, "sub": member, "amr": "app", "nid": binding.node, "aid": binding.assignment,
        "capp": APP, "cexp": now + 300, "cjti": Uuid::now_v7(), "htm": "POST", "htu": list,
        "webEnrollment": kn_service::assertion::web_enrollment::Proof::bind(
            *Uuid::new_v4().as_bytes(),
            body.to_string().as_bytes(),
        ),
    }));
    let response = stack
        .http
        .post(format!("{}{list}", stack.served.url))
        .header("accept", "application/vnd.api+json")
        .header("content-type", "application/vnd.api+json")
        .header("kn-assertion", proven)
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let refused = json_response(response).await;
    assert_eq!(refused["errors"][0]["code"], "PUSH_PROVIDER_UNSUPPORTED");
    assert!(!refused.to_string().contains("capability-secret"));
    let response = request(Method::POST, list, a, member, OTHER)
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let response = stack
        .request(Method::POST, list, a, member, AUDIENCE)
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let guest = stack
        .public(Method::POST, list, a)
        .header("accept", "application/vnd.api+json")
        .header("content-type", "application/vnd.api+json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(guest.status(), StatusCode::UNAUTHORIZED);
    let wrong_method = stack
        .http
        .post(format!("{}{list}", stack.served.url))
        .header("accept", "application/vnd.api+json")
        .header("content-type", "application/vnd.api+json")
        .header(
            "kn-assertion",
            stack
                .signer
                .for_request_with_app(AUDIENCE, a, member, "GET", list, APP),
        )
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_method.status(), StatusCode::UNAUTHORIZED);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM notify.push_device WHERE tenant_id=$1")
            .bind(a)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(count, 1, "a refused registration never writes");
    let path = format!("{list}/{id}");
    for response in [
        request(Method::DELETE, &path, a, member, OTHER)
            .send()
            .await
            .unwrap(),
        stack
            .request(Method::DELETE, &path, a, member, AUDIENCE)
            .send()
            .await
            .unwrap(),
        request(
            Method::DELETE,
            &path.replace("/alpha/", "/beta/"),
            stack.core.b,
            stack.core.user_b,
            APP,
        )
        .send()
        .await
        .unwrap(),
    ] {
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    sqlx::query("UPDATE public.platform_user SET status='INACTIVE' WHERE tenant_id=$1 AND id=$2")
        .bind(a)
        .bind(member)
        .execute(&mut admin)
        .await
        .unwrap();
    for response in [
        request(Method::GET, list, a, member, APP)
            .send()
            .await
            .unwrap(),
        request(Method::DELETE, &path, a, member, APP)
            .send()
            .await
            .unwrap(),
        request(Method::POST, list, a, member, APP)
            .body(body.to_string())
            .send()
            .await
            .unwrap(),
    ] {
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    sqlx::query("UPDATE public.platform_user SET status='ACTIVE' WHERE tenant_id=$1 AND id=$2")
        .bind(a)
        .bind(member)
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        request(Method::DELETE, &path, a, member, APP)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        request(Method::DELETE, &path, a, member, APP)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    drop(admin);
    stack.stop().await;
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
    // Kn-dev spec p9/02 C14: every caller read names the assertion's bound assignment.
    let bound = kn_service::assertion::testing::default_binding(tenant, user)
        .assignment
        .to_string();
    let reads = stack.core.assignment_reads.lock().unwrap().clone();
    assert!(reads.iter().all(Option::is_some), "{reads:?}");
    assert!(
        reads
            .iter()
            .any(|read| read.as_deref() == Some(bound.as_str())),
        "{reads:?}"
    );
    stack.stop().await;
}
fn smtp_test(password: &str) -> Value {
    json!({
        "credentialType": "smtp-login",
        "properties": {"host": "127.0.0.1", "username": "kelta"},
        "secret": {"password": password},
        "timeoutMs": 1000
    })
}
/// kn-dev spec p4/07 C23: the credential test is a native call (a bearer internal token and no
/// assertion are `401` with no body), `no-store`, and never connects over plaintext. A tenant call
/// (kn-dev spec p5/12 C11) tests against the tenant relay's values: the actual monitored port is
/// allowed, but the loopback address is explicitly denied. Both that tenant refusal and the
/// platform's plaintext refusal must happen before a connection.
#[sqlx::test(migrations = false)]
async fn credential_test_route_is_a_native_call_no_store_and_never_connects_over_plaintext(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    // Both credential tests must target this listener, not an unrelated default port. The
    // tenant's egress policy denies the literal address without relying on DNS or port availability.
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = relay.local_addr().unwrap();
    let port = address.port();
    let stack = Stack::new_configured(pool, connect, |layers| {
        layers
            .definitions
            .extend(crate::test_smtp::egress_definitions());
        for (key, value) in [
            ("notify.smtp.port", json!(port)),
            ("notify.relay.allowed-ports", json!([port])),
            ("net.egress.denied-cidrs", json!(["127.0.0.0/8", "::1/128"])),
        ] {
            layers.values.push(PlatformValue {
                scope: Scope::Platform,
                tier_id: None,
                key: key.to_owned(),
                value,
            });
        }
    })
    .await;
    let tenant = stack.store.a.id();
    stack.layers.set_tenant(
        tenant,
        kn_settings::TenantLayer {
            tenant_id: tenant.as_uuid(),
            edition: None,
            values: vec![kn_settings::TenantValue {
                scope: Scope::Tenant,
                profile_id: None,
                org_node_id: None,
                key: "notify.relay.port".to_owned(),
                value: json!(port),
            }],
        },
    );
    let values = stack.api.settings.tenant(tenant).await.unwrap();
    assert_eq!(
        values.tenant_relay_transport(),
        (port, crate::smtp::Tls::StartTls)
    );
    let route = values.tenant_route();
    assert_eq!(route.allowed_ports, [port]);
    assert!(!route.policy.as_ref().unwrap().address_allowed(address.ip()));
    let platform_relay = stack.api.settings.platform().relay();
    let relay_settings = platform_relay.settings();
    assert_eq!(relay_settings.port, port);
    assert_eq!(relay_settings.tls, crate::smtp::Tls::None);
    let body = smtp_test("SECRET-PASSWORD");
    let platform = Native {
        tenant: None,
        ..Native::post(CREDENTIAL_TEST_PATH, stack.core.a, &body)
    };
    let response = stack
        .http
        .post(format!("{}{CREDENTIAL_TEST_PATH}", stack.served.url))
        .bearer_auth("internal-test-token")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.text().await.unwrap().is_empty());
    let response = stack
        .native(&Native::post(CREDENTIAL_TEST_PATH, stack.core.a, &body))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let answer = json_response(response).await;
    assert_eq!(answer["code"], json!("DESTINATION_BLOCKED"), "{answer}");
    let response = stack.native(&platform).send().await.unwrap();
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
        "DESTINATION_BLOCKED and TLS_REQUIRED must not connect"
    );
    for bad in [
        json!({"credentialType": "github-token", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": "SECRET-PASSWORD"}, "timeoutMs": 1000}),
        json!({"credentialType": "smtp-login", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": "SECRET-PASSWORD"}, "timeoutMs": 999}),
        json!({"credentialType": "smtp-login", "properties": {"host": "local host", "username": "kelta"}, "secret": {"password": "SECRET-PASSWORD"}, "timeoutMs": 1000}),
        json!({"credentialType": "smtp-login", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": "SECRET-PASSWORD", "extra": 1}, "timeoutMs": 1000}),
    ] {
        let call = Native {
            body: Some(&bad),
            ..platform.clone()
        };
        let response = stack.native(&call).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let text = response.text().await.unwrap();
        assert!(!text.contains("SECRET-PASSWORD") && !text.contains("kelta"));
    }
    stack.admission.store(false, Ordering::Release);
    let response = stack.native(&platform).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    stack.stop().await;
}
/// kn-dev spec p4/07 C24: no route takes `KN_INTERNAL_TOKEN`. The removed internal routes are
/// gone, and the token opens no module-protocol route; nothing is read or written.
#[sqlx::test(migrations = false)]
async fn the_internal_token_opens_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let body = json!({"tenantId": stack.core.a, "source": "kn-identity", "to": "ada@example.com", "templateKey": "user.invite"});
    for path in [
        "/internal/notify/send",
        "/internal/notify/credential-tests",
        "/internal/jobs/runs",
        "/internal/flow-tools/calls",
    ] {
        let response = stack
            .http
            .post(format!("{}{path}", stack.served.url))
            .bearer_auth("internal-test-token")
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
    for path in [
        tools::PATH,
        JOB_PATH,
        ports::PATH,
        CREDENTIAL_TEST_PATH,
        HEALTH_PATH,
    ] {
        let request = if path == HEALTH_PATH {
            stack.http.get(format!("{}{path}", stack.served.url))
        } else {
            stack
                .http
                .post(format!("{}{path}", stack.served.url))
                .body(body.to_string())
        };
        let response = request
            .bearer_auth("internal-test-token")
            .header("content-type", "application/json")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert!(response.text().await.unwrap().is_empty());
    }
    assert_eq!(stack.core.template_reads.load(Ordering::SeqCst), 0);
    let mut admin = stack.store.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.email_message")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    // The health check answers a verified call.
    let health = Native {
        method: Method::GET,
        body: None,
        ..Native::post(HEALTH_PATH, stack.core.a, &body)
    };
    let response = stack.native(&health).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_response(response).await, json!({"status": "ok"}));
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
    listener_table.extend(modules(stack.api.clone()).table().iter().copied());
    let table = listener_table
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!("route_table", table);
    let declared =
        kn_routes::RoutesFile::parse(crate::package::file("routes.json").as_bytes()).unwrap();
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
    // Every route but the two public pages (C8, C14) is under the owned prefix.
    for entry in routes.table() {
        assert!(
            entry
                .path
                .starts_with(&format!("/{{slug}}/api/{}", owned[0]))
                || ["/{slug}/notify/unsubscribe", "/{slug}/notify/ses-feedback"]
                    .contains(&entry.path),
            "{}",
            entry.path
        );
    }
    // The public pages are HTML and SNS, not JSON:API (rule 2): no field policy.
    let paths: Vec<_> = routes
        .table()
        .iter()
        .map(|entry| entry.path)
        .filter(|path| path.starts_with("/{slug}/api/"))
        .collect();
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
async fn startup_gate_refuses_writes_and_verification_still_precedes_it(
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
    let url = format!("{}{}", stack.served.url, ports::PATH);
    let response = stack.http.post(&url).body("not-json").send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let not_json = json!("not-json");
    let response = stack
        .native(&Native::post(ports::PATH, stack.core.a, &not_json))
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
fn job_call(run: Uuid, job: &str, parameters: Value) -> Value {
    job_call_due(run, job, parameters, &jiff::Timestamp::now().to_string())
}
/// A job call due at `due_at`.
fn job_call_due(run: Uuid, job: &str, parameters: Value, due_at: &str) -> Value {
    json!({"runId": run, "job": job, "dueAt": due_at, "attempt": 1, "parameters": parameters, "settings": {}, "timeoutMs": 600000})
}
impl Stack {
    /// A job call of `body` in `tenant`, its run id the `Idempotency-Key`.
    async fn job(&self, tenant: Uuid, body: &Value) -> reqwest::Response {
        let key = body["runId"].as_str().unwrap_or_default().to_owned();
        self.native(&Native {
            idempotency_key: Some(&key),
            ..Native::post(JOB_PATH, tenant, body)
        })
        .send()
        .await
        .unwrap()
    }
}
/// kn-dev spec p4/07 C21 (spec p3/04 C14): the native job route verifies the call first, refuses
/// parameters and another job, waits for admission, and runs the email log's retention for the
/// call's tenant, answering the shared output. An inactive tenant's call is refused (C18's M13).
#[sqlx::test(migrations = false)]
async fn the_job_route_runs_retention(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let (a, b) = (stack.store.a.clone(), stack.store.b.clone());
    crate::retention::it::row(&stack.store, &a, "SENT", 400).await;
    crate::retention::it::row(&stack.store, &a, "QUEUED", 400).await;
    crate::retention::it::row(&stack.store, &b, "SENT", 400).await;
    let tenant = a.id().as_uuid();
    let body = job_call(Uuid::now_v7(), JOB_KEY, json!({}));
    for request in [
        stack
            .http
            .post(format!("{}{JOB_PATH}", stack.served.url))
            .body(body.to_string()),
        stack
            .http
            .post(format!("{}{JOB_PATH}", stack.served.url))
            .bearer_auth("internal-test-token")
            .body(body.to_string()),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.text().await.unwrap().is_empty());
    }
    let refusals = [
        (
            job_call(Uuid::now_v7(), "other", json!({})),
            "INVALID_PAYLOAD",
        ),
        (
            job_call(Uuid::now_v7(), JOB_KEY, json!({"dryRun": false})),
            "PARAMETERS_INVALID",
        ),
        (json!({"runId": Uuid::now_v7()}), "INVALID_PAYLOAD"),
    ];
    for (refused, code) in refusals {
        let response = stack.job(tenant, &refused).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{refused}");
        let error = json_response(response).await;
        assert_eq!(error["errors"][0]["code"], code, "{error}");
    }
    stack.core.active.store(false, Ordering::SeqCst);
    assert_eq!(
        stack.job(tenant, &body).await.status(),
        StatusCode::UNAUTHORIZED
    );
    stack.core.active.store(true, Ordering::SeqCst);
    stack.admission.store(false, Ordering::Release);
    assert_eq!(
        stack.job(tenant, &body).await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    stack.admission.store(true, Ordering::Release);
    let response = stack.job(tenant, &body).await;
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
    let body = job_call(Uuid::now_v7(), JOB_KEY, json!({}));
    let mut deleted = Vec::new();
    for _ in 0..2 {
        let response = stack.job(a.id().as_uuid(), &body).await;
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

/// Phase 5 gate diagnostic 2 (`job.idempotent`): a repeat of a run with nothing to delete answers
/// the first answer byte for byte. The cutoff is the call's `dueAt` less the window, not the time
/// each attempt arrives.
#[sqlx::test(migrations = false)]
async fn a_repeated_run_id_answers_the_same_output(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let a = stack.store.a.clone();
    crate::retention::it::row(&stack.store, &a, "SENT", 1).await;
    let body = job_call_due(Uuid::now_v7(), JOB_KEY, json!({}), "2026-11-08T03:07:00Z");
    let mut outputs = Vec::new();
    for _ in 0..2 {
        let response = stack.job(a.id().as_uuid(), &body).await;
        assert_eq!(response.status(), StatusCode::OK);
        outputs.push(json_response(response).await);
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(outputs[0]["output"]["cutoff"], "2026-08-10T03:07:00Z");
    stack.stop().await;
}
/// The field-key ring of the stand-in (kn-dev spec p5/13 C7).
pub(crate) fn test_keys() -> Arc<core_protection::FieldKeys> {
    Arc::new(core_protection::FieldKeys::new([7; 32], Vec::new()).unwrap())
}

/// kn-dev spec p8/02 R53: with the tenant setting `notify.push.enabled` off, a send is
/// `409 PUSH_DISABLED` before the template is read, and nothing is stored or queued.
#[sqlx::test(migrations = false)]
async fn tenant_setting_off_sends_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let tenant = stack.core.a;
    stack.layers.set_tenant(
        kn_db::TenantId::from_uuid(tenant).unwrap(),
        kn_settings::TenantLayer {
            tenant_id: tenant,
            edition: None,
            values: vec![kn_settings::TenantValue {
                scope: Scope::Tenant,
                profile_id: None,
                org_node_id: None,
                key: crate::push::ENABLED.to_owned(),
                value: false.into(),
            }],
        },
    );
    stack
        .core
        .permissions
        .lock()
        .unwrap()
        .push(crate::push::SEND_PUSH.to_owned());
    let body = json!({"data": {"type": "push-messages",
        "attributes": {"templateKey": "case.opened", "route": "records.detail", "params": {"id": "1"}},
        "relationships": {"recipient": {"data": {"type": "users", "id": stack.core.user_a}}}}});
    let path = "/alpha/api/notify/push-messages";
    let response = stack
        .request(Method::POST, path, tenant, stack.core.user_a, AUDIENCE)
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let doc = json_response(response).await;
    assert_eq!(doc["errors"][0]["code"], "PUSH_DISABLED");
    assert_eq!(stack.core.template_reads.load(Ordering::SeqCst), 0);
    let mut admin = stack.store.tdb.admin().await;
    let (messages, events): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM notify.push_message), \
         (SELECT count(*) FROM notify.outbox)",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!((messages, events), (0, 0), "nothing stored, nothing queued");
    stack.stop().await;
}

/// kn-dev spec p8/06 R1: [`AGENT_TIERS`] is exactly the contract's tiered operations of
/// kn-notify (kn-protocol `generated/agent-operations.json`, `openapi/notify/`): each route's
/// tier and contract path; a `never` operation (the push devices) has no row, and every row is a
/// served route.
#[test]
fn agent_tier_matches_the_contract() {
    use std::collections::BTreeSet;

    let contract: Value = serde_json::from_str(include_str!(
        "../../../../../kn-protocol/generated/agent-operations.json"
    ))
    .unwrap();
    let mut from_contract = BTreeSet::new();
    let mut notify_operations = 0;
    for operation in contract["operations"].as_array().unwrap() {
        if !operation["file"]
            .as_str()
            .unwrap()
            .starts_with("openapi/notify/")
        {
            continue;
        }
        notify_operations += 1;
        assert_eq!(operation["server"], "/{tenantSlug}");
        if let Some(tier) = operation["agent"]["tier"].as_str() {
            from_contract.insert((
                operation["method"].as_str().unwrap().to_owned(),
                operation["path"].as_str().unwrap().to_owned(),
                operation["operationId"].as_str().unwrap().to_owned(),
                tier.to_owned(),
            ));
        }
    }
    assert!(notify_operations > 0);
    let table: BTreeSet<_> = AGENT_TIERS
        .iter()
        .map(|(method, route, operation, tier, contract)| {
            assert_eq!(
                route.strip_prefix("/{slug}"),
                Some(*contract),
                "{operation}: the route is the contract path under the slug"
            );
            (
                (*method).to_owned(),
                (*contract).to_owned(),
                (*operation).to_owned(),
                format!("{tier:?}").to_lowercase(),
            )
        })
        .collect();
    assert_eq!(table.len(), AGENT_TIERS.len(), "one row per route");
    assert_eq!(table, from_contract, "AGENT_TIERS and the contract differ");
    // The served table is the route-table snapshot `owned_prefix_fallback_is_audited_and_does_not_shadow_core`
    // checks against the router.
    let served = include_str!("snapshots/kn_notify__api__tests__route_table.snap");
    for (method, route, operation, _, _) in AGENT_TIERS {
        assert!(
            served
                .lines()
                .any(|line| line == format!("{method} {route}")),
            "{operation} is not a served route"
        );
    }
}

/// kn-dev spec p8/06 R8, R5(e): a delegated `POST email-messages` (and `push-messages`) is
/// `403 OPERATION_NEEDS_APPROVAL` with `meta.operation`, before the handler, even when the meet
/// holds `SEND_EMAIL`: nothing is read, rendered or queued. A delegated read-tier route is decided
/// on the via-keyed meet (its read-only set passes a `GET`); a delegated request to a route
/// without a tier (the push devices) is `403`.
#[sqlx::test(migrations = false)]
async fn a_delegated_post_email_messages_is_operation_needs_approval(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = Stack::new(pool, connect).await;
    let (tenant, user) = (stack.core.a, stack.core.user_a);
    let via = Uuid::now_v7();
    stack.core.via.lock().unwrap().insert(
        via,
        (
            vec!["SEND_EMAIL".to_owned(), "SEND_PUSH".to_owned()],
            vec!["VIEW_EMAIL_LOG".to_owned()],
        ),
    );
    let reads = stack.core.principal_reads.load(Ordering::SeqCst);
    for (path, operation) in [
        ("/alpha/api/notify/email-messages", "sendEmailMessage"),
        ("/alpha/api/notify/push-messages", "sendPushMessage"),
    ] {
        let response = stack
            .delegated(Method::POST, path, tenant, user, via)
            .body(public_body().to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
        let doc = json_response(response).await;
        assert_eq!(doc["errors"][0]["code"], "OPERATION_NEEDS_APPROVAL");
        assert_eq!(doc["errors"][0]["meta"]["operation"], operation);
    }
    assert_eq!(
        stack.core.principal_reads.load(Ordering::SeqCst),
        reads,
        "nothing was read"
    );
    assert_eq!(
        stack.core.template_reads.load(Ordering::SeqCst),
        0,
        "nothing rendered"
    );
    assert!(stack.core.reservations.lock().unwrap().is_empty());

    // The log is a read: the read-only meet's VIEW_EMAIL_LOG passes, through the via read.
    let list = "/alpha/api/notify/email-messages";
    let response = stack
        .delegated(Method::GET, list, tenant, user, via)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(*stack.core.via_reads.lock().unwrap(), [via]);
    // Another install core does not know is no caller.
    let response = stack
        .delegated(Method::GET, list, tenant, user, Uuid::now_v7())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    // A push device route has no tier: no delegated request.
    let response = stack
        .delegated(
            Method::GET,
            "/alpha/api/notify/push-devices",
            tenant,
            user,
            via,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    stack.stop().await;
}

/// kn-dev spec p8/06 R12, R15: a person's send with `Kn-Operation-Plan` reserves its request
/// digest with core first; core's `409` is `409 PLAN_MISMATCH` and nothing is sent; a reserved
/// send runs and reports its outcome. Without the header nothing is reserved.
#[sqlx::test(migrations = false)]
async fn a_plan_header_reserves_the_send(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let (tenant, user) = (stack.core.a, stack.core.user_a);
    let path = "/alpha/api/notify/email-messages";
    let plan = Uuid::now_v7();
    *stack.core.mismatch.lock().unwrap() = Some("digest".to_owned());
    let response = stack
        .request(Method::POST, path, tenant, user, AUDIENCE)
        .header("kn-operation-plan", plan.to_string())
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let doc = json_response(response).await;
    assert_eq!(doc["errors"][0]["code"], "PLAN_MISMATCH");
    assert_eq!(doc["errors"][0]["meta"]["reason"], "digest");
    assert_eq!(doc["errors"][0]["source"]["header"], "Kn-Operation-Plan");
    assert_eq!(
        stack.core.template_reads.load(Ordering::SeqCst),
        0,
        "nothing sent"
    );
    {
        let reservations = stack.core.reservations.lock().unwrap();
        assert_eq!(reservations.len(), 1);
        let (reserved, body) = &reservations[0];
        assert_eq!(*reserved, plan);
        assert_eq!(body["tenantId"], tenant.to_string());
        assert_eq!(body["actor"], user.to_string());
        assert_eq!(body["amr"], "oidc");
        assert_eq!(body["operation"], "sendEmailMessage");
        assert_eq!(
            body["requestDigest"],
            kn_service::operation_plan::request_digest(
                &tenant.to_string(),
                "sendEmailMessage",
                "POST",
                "/api/notify/email-messages",
                &serde_json::Map::new(),
                &public_body(),
            )
        );
    }
    assert!(stack.core.outcomes.lock().unwrap().is_empty());

    *stack.core.mismatch.lock().unwrap() = None;
    let response = stack
        .request(Method::POST, path, tenant, user, AUDIENCE)
        .header("kn-operation-plan", plan.to_string())
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let outcomes = stack.core.outcomes.lock().unwrap().clone();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].0, plan);
    assert_eq!(outcomes[0].1["status"], 201);
    assert_eq!(outcomes[0].1["tenantId"], tenant.to_string());

    // The header on a read is `operation`; without it a send reserves nothing.
    let response = stack
        .request(Method::GET, path, tenant, user, AUDIENCE)
        .header("kn-operation-plan", plan.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_response(response).await["errors"][0]["meta"]["reason"],
        "operation"
    );
    let before = stack.core.reservations.lock().unwrap().len();
    let _ = stack
        .request(Method::POST, path, tenant, user, AUDIENCE)
        .body(public_body().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(stack.core.reservations.lock().unwrap().len(), before);
    stack.stop().await;
}

/// The node each message of `tenant` was stored with, oldest first (kn-dev spec p9/08 R19).
pub(crate) async fn stored_nodes(stack: &Stack, tenant: Uuid) -> Vec<Option<Uuid>> {
    let mut admin = stack.store.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT org_node_id FROM notify.email_message WHERE tenant_id=$1 ORDER BY created_at,id",
    )
    .bind(tenant)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// Kn-dev spec p9/08 R18, R19: a public send is the caller's node's mail. It stores the binding's
/// `nid`, and the template read names it, so the brand (here its name, the subject) is the
/// node's. A caller bound at the root (`nid` the tenant's id) stores `NULL` and names no node,
/// as before.
#[sqlx::test(migrations = false)]
async fn public_send_takes_the_callers_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = Stack::new(pool, connect).await;
    let body = json!({"data":{"type":"email-messages","attributes":{"to":"ada@example.com","templateKey":"node.notice"}}});
    let node = Uuid::now_v7();
    let response = stack
        .request_at(
            Method::POST,
            "/alpha/api/notify/email-messages",
            stack.core.a,
            stack.core.user_a,
            node,
        )
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let doc = json_response(response).await;
    assert_eq!(doc["data"]["attributes"]["subject"], "North Branch");
    assert_eq!(stored_nodes(&stack, stack.core.a).await, [Some(node)]);
    assert!(
        stack.core.template_queries.lock().unwrap()[0].contains(&format!("orgNode={node}")),
        "the template read names the node"
    );
    // The root: the default binding's `nid` is the tenant's id.
    let response = stack
        .request(
            Method::POST,
            "/beta/api/notify/email-messages",
            stack.core.b,
            stack.core.user_b,
            AUDIENCE,
        )
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let doc = json_response(response).await;
    assert_eq!(doc["data"]["attributes"]["subject"], "beta Company");
    assert_eq!(stored_nodes(&stack, stack.core.b).await, [None]);
    assert!(!stack.core.template_queries.lock().unwrap()[1].contains("orgNode"));
    stack.stop().await;
}
