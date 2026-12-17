//! Router-level checks for p2/06 R12, C12 and C12a, without a database or timing sleeps.
#![allow(clippy::unwrap_used)]

use super::*;
use axum::Router;
use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::routing::get;
use futures::{StreamExt as _, stream};
use kn_nats::testing::reloaded_delivery;
use kn_settings::testing::StaticLayers;
use kn_settings::{PlatformValue, Scope, TenantLayer, TenantValue};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{Notify, Semaphore};
use tower::ServiceExt as _;
use uuid::Uuid;

/// Stands in for an assertion with no user.
const GUEST_MARK: &str = "x-test-subjectless";

struct Fixture {
    state: Concurrency,
    source: Arc<StaticLayers>,
    router: Router,
    a: TenantId,
    b: TenantId,
    started: Arc<Notify>,
    /// `/{slug}/api/gate` answers once it takes a permit from here (none at first).
    gate: Arc<Semaphore>,
    /// The most `/{slug}/api/gate` requests ever in their handler at once.
    peak: Arc<AtomicUsize>,
    /// The order `/{slug}/api/mark/{n}` requests reached their handler.
    marks: Arc<Mutex<Vec<u32>>>,
}

impl Fixture {
    /// `maximum` in flight, refused at once (`tenancy.request-concurrency-wait-ms` `0`).
    async fn new(maximum: u64) -> Self {
        Self::waiting(maximum, 0).await
    }

    /// `maximum` in flight, then a wait of `wait_ms` for a slot.
    async fn waiting(maximum: u64, wait_ms: u64) -> Self {
        let mut layers = core_settings::definitions::fallback_registry().to_layers(&[]);
        layers.values.push(PlatformValue {
            scope: Scope::Platform,
            tier_id: None,
            key: KEY.into(),
            value: json!(maximum),
        });
        layers.values.push(PlatformValue {
            scope: Scope::Platform,
            tier_id: None,
            key: WAIT_KEY.into(),
            value: json!(wait_ms),
        });
        let source = Arc::new(StaticLayers::new(layers));
        let settings = Settings::new(source.clone(), core_settings::definitions::fallback_registry());
        settings.load().await.unwrap();
        let a = TenantId::from_uuid(Uuid::new_v4()).unwrap();
        let b = TenantId::from_uuid(Uuid::new_v4()).unwrap();
        // Stand in only for assertion verification; production uses Authenticator::tenant.
        let state = Concurrency::with_identity(
            Arc::new(move |head| {
                let subjectless = head.headers.contains_key(GUEST_MARK);
                match head.uri.path().split('/').nth(1) {
                    Some("a") => Some((a, subjectless)),
                    Some("b") => Some((b, subjectless)),
                    _ => None,
                }
            }),
            settings,
            vec![
                (Pattern::parse("/api/**").unwrap(), true),
                (Pattern::parse("/api/tenants").unwrap(), false),
                (Pattern::parse("/api/tenants/*").unwrap(), false),
            ],
        );
        let started = Arc::new(Notify::new());
        let signal = started.clone();
        let gate = Arc::new(Semaphore::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let marks = Arc::new(Mutex::new(Vec::new()));
        let (gated, inside, highest) = (gate.clone(), Arc::new(AtomicUsize::new(0)), peak.clone());
        let marked = marks.clone();
        let router = Router::new()
            .route(
                "/{slug}/api/hold",
                get(|| async { Body::from_stream(stream::pending::<Result<Bytes, std::io::Error>>()) }),
            )
            .route("/{slug}/api/done", get(|| async { "done" }))
            .route("/{slug}/api/tenants", get(|| async { "tenant" }))
            .route("/{slug}/api/tenants/{id}", get(|| async { "tenant" }))
            .route("/{slug}/api/empty", get(|| async { StatusCode::NO_CONTENT }))
            .route(
                "/{slug}/api/error",
                get(|| async {
                    Body::from_stream(stream::once(async {
                        Err::<Bytes, _>(std::io::Error::other("failed stream"))
                    }))
                }),
            )
            .route(
                "/{slug}/api/slow",
                get(move || {
                    let signal = signal.clone();
                    async move {
                        signal.notify_one();
                        std::future::pending::<String>().await
                    }
                }),
            )
            .route(
                "/{slug}/api/gate",
                get(move || {
                    let (gated, inside, highest) = (gated.clone(), inside.clone(), highest.clone());
                    async move {
                        let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                        highest.fetch_max(now, Ordering::SeqCst);
                        gated.acquire().await.unwrap().forget();
                        inside.fetch_sub(1, Ordering::SeqCst);
                        "gate"
                    }
                }),
            )
            .route(
                "/{slug}/api/mark/{n}",
                get(move |axum::extract::Path((_, n)): axum::extract::Path<(String, u32)>| {
                    let marked = marked.clone();
                    async move {
                        marked.lock().unwrap().push(n);
                        "marked"
                    }
                }),
            )
            .route("/internal/check", get(|| async { "internal" }))
            .route("/actuator/health", get(|| async { "health" }))
            .route("/{slug}/ws/realtime", get(|| async { "socket" }))
            .route_layer(from_fn_with_state(state.clone(), limit));
        Self {
            state,
            source,
            router,
            a,
            b,
            started,
            gate,
            peak,
            marks,
        }
    }

    /// Sends `path` on its own task, as a client that keeps the connection would.
    fn spawn(&self, path: &str) -> tokio::task::JoinHandle<Response> {
        let (router, path) = (self.router.clone(), path.to_owned());
        tokio::spawn(async move {
            router
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap()
        })
    }

    /// The requests of tenant `a` waiting in its line (closed places included until pruned).
    fn waiting_count(&self) -> usize {
        self.state
            .counts
            .lock()
            .unwrap()
            .get(&self.a)
            .map_or(0, |line| line.waiters.iter().filter(|w| !w.is_closed()).count())
    }

    /// Yields until `n` requests of tenant `a` wait for a slot.
    async fn until_waiting(&self, n: usize) {
        while self.waiting_count() < n {
            tokio::task::yield_now().await;
        }
    }

    async fn request(&self, path: &str) -> Response {
        self.router
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn guest(&self, path: &str) -> Response {
        let request = Request::builder().uri(path).header(GUEST_MARK, "1").body(Body::empty());
        self.router.clone().oneshot(request.unwrap()).await.unwrap()
    }

    fn active(&self) -> usize {
        self.state.counts.lock().unwrap().len()
    }

    async fn set_limit(&self, limit: u64) {
        self.source
            .update_platform(|layers| layers.values[0].value = json!(limit));
        self.state.settings.apply(&reloaded_delivery()).await.unwrap();
    }

    async fn set_wait(&self, wait_ms: u64) {
        self.source
            .update_platform(|layers| layers.values[1].value = json!(wait_ms));
        self.state.settings.apply(&reloaded_delivery()).await.unwrap();
    }
}

#[tokio::test]
async fn over_the_limit_is_503_with_retry_after() {
    let f = Fixture::new(1).await;
    let held = f.request("/a/api/hold").await;
    assert_eq!(held.status(), StatusCode::OK);
    let response = f.request("/a/api/done").await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    assert_eq!(response.headers()[header::CONTENT_TYPE], kn_jsonapi::MEDIA_TYPE);
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 10000).await.unwrap()).unwrap();
    assert_eq!(body["jsonapi"]["version"], "1.1");
    assert_eq!(body["errors"][0]["code"], "TENANT_CONCURRENCY_LIMIT");
    assert_eq!(body["errors"][0]["title"], "Too many concurrent requests");
    assert_eq!(
        body["errors"][0]["detail"],
        "This tenant has too many requests in progress; retry shortly"
    );
    drop(held);
    assert_eq!(f.active(), 0);
}

/// Spec p2/25 → Budget: guests spend `quota.guest-max-concurrent`, never members' slots.
#[tokio::test]
async fn guests_use_their_own_concurrency_counter() {
    let f = Fixture::new(1).await;
    let mut held = Vec::new();
    for _ in 0..GUEST_DEFAULT {
        let response = f.guest("/a/api/hold").await;
        assert_eq!(response.status(), StatusCode::OK);
        held.push(response);
    }
    let refused = f.guest("/a/api/done").await;
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.headers()[header::RETRY_AFTER], "1");
    let body: Value = serde_json::from_slice(&to_bytes(refused.into_body(), 10000).await.unwrap()).unwrap();
    assert_eq!(body["errors"][0]["code"], "TENANT_CONCURRENCY_LIMIT");
    assert_eq!(f.request("/a/api/done").await.status(), StatusCode::OK);
    assert_eq!(f.active(), 0, "members' counter is untouched");
}

/// Spec p2/25 → Budget: the anonymous boot call is not a guest route, so guests cannot stop it.
#[tokio::test]
async fn both_tenant_routes_keep_their_counter() {
    let f = Fixture::new(1).await;
    let mut held = Vec::new();
    for _ in 0..GUEST_DEFAULT {
        held.push(f.guest("/a/api/hold").await);
    }
    assert_eq!(f.guest("/a/api/tenants").await.status(), StatusCode::OK);
    assert_eq!(f.guest("/a/api/tenants/one").await.status(), StatusCode::OK);
    let member = f.request("/a/api/hold").await;
    assert_eq!(
        f.guest("/a/api/tenants").await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    drop(member);
}

/// The dedicated metadata routes keep the guest budgets of the API wildcard.
#[test]
fn metadata_routes_keep_the_api_guest_budget() {
    let routes = package_routes();
    assert_eq!(routes.iter().filter(|(_, guest)| *guest).count(), 4);
    // Kn-dev spec p10/15: the tenant's OpenAPI document is a guest route.
    assert!(on_guest_route(&routes, "/a/api/openapi.json"));
    assert!(on_guest_route(&routes, "/a/api/records"));
    assert!(on_guest_route(&routes, "/a/api/ui/manifest"));
    assert!(on_guest_route(&routes, "/a/api/collection-definitions/tasks"));
}

#[tokio::test]
async fn limit_change_applies_to_next_request() {
    let f = Fixture::new(1).await;
    let first = f.request("/a/api/hold").await;
    f.set_limit(2).await;
    let second = f.request("/a/api/hold").await;
    assert_eq!(second.status(), StatusCode::OK);
    f.set_limit(1).await;
    assert_eq!(f.request("/a/api/done").await.status(), StatusCode::SERVICE_UNAVAILABLE);
    drop(first);
    assert_eq!(f.request("/a/api/done").await.status(), StatusCode::SERVICE_UNAVAILABLE);
    drop(second);
    assert_eq!(f.request("/a/api/done").await.status(), StatusCode::OK);
}

#[tokio::test]
async fn internal_and_health_are_exempt() {
    let f = Fixture::new(1).await;
    let held = f.request("/a/api/hold").await;
    for path in [
        "/internal/check",
        "/actuator/health",
        "/a/ws/realtime",
        "/unknown/api/done",
    ] {
        assert_eq!(f.request(path).await.status(), StatusCode::OK, "{path}");
    }
    assert_eq!(f.active(), 1);
    drop(held);
}

#[tokio::test]
async fn tenants_have_independent_live_limits() {
    let f = Fixture::new(1).await;
    f.source.set_tenant(
        f.b,
        TenantLayer {
            tenant_id: f.b.as_uuid(),
            edition: None,
            values: vec![TenantValue {
                scope: Scope::Tenant,
                profile_id: None,
                org_node_id: None,
                key: KEY.into(),
                value: json!(2),
            }],
        },
    );
    let a = f.request("/a/api/hold").await;
    let b1 = f.request("/b/api/hold").await;
    let b2 = f.request("/b/api/hold").await;
    assert_eq!(b2.status(), StatusCode::OK);
    assert_eq!(f.request("/a/api/done").await.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(f.request("/b/api/done").await.status(), StatusCode::SERVICE_UNAVAILABLE);
    drop((a, b1, b2));
    assert_eq!(f.active(), 0);
}

#[tokio::test]
async fn slot_released_when_client_disconnects() {
    let f = Fixture::new(1).await;
    let held = f.request("/a/api/hold").await;
    drop(held);
    assert_eq!(
        f.active(),
        0,
        "dropping an unconsumed streaming response releases its slot"
    );
    let router = f.router.clone();
    let task = tokio::spawn(async move {
        router
            .oneshot(Request::builder().uri("/a/api/slow").body(Body::empty()).unwrap())
            .await
    });
    f.started.notified().await;
    assert_eq!(f.active(), 1);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(f.active(), 0, "cancelling a handler releases its slot");
    assert_eq!(f.request("/a/api/done").await.status(), StatusCode::OK);
}

#[tokio::test]
async fn body_completion_and_error_release_slots() {
    let f = Fixture::new(1).await;
    let empty = f.request("/a/api/empty").await;
    assert_eq!(empty.status(), StatusCode::NO_CONTENT);
    assert_eq!(f.active(), 0, "an empty response releases immediately");
    let response = f.request("/a/api/done").await;
    assert_eq!(f.active(), 1, "returning the response head does not free a slot");
    assert_eq!(to_bytes(response.into_body(), 100).await.unwrap(), "done");
    assert_eq!(f.active(), 0);
    let mut body = f.request("/a/api/error").await.into_body().into_data_stream();
    assert!(body.next().await.unwrap().is_err());
    assert_eq!(f.active(), 0, "body errors release even while the body is retained");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_never_exceed_limit() {
    let f = Fixture::new(5).await;
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let router = f.router.clone();
            tokio::spawn(async move {
                router
                    .oneshot(Request::builder().uri("/a/api/hold").body(Body::empty()).unwrap())
                    .await
                    .unwrap()
            })
        })
        .collect();
    let responses: Vec<_> = futures::future::join_all(tasks)
        .await
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(responses.iter().filter(|r| r.status() == StatusCode::OK).count(), 5);
    assert_eq!(
        responses
            .iter()
            .filter(|r| r.status() == StatusCode::SERVICE_UNAVAILABLE)
            .count(),
        15
    );
    assert_eq!(f.state.counts.lock().unwrap()[&f.a].in_flight, 5);
    drop(responses);
    assert_eq!(f.active(), 0);
}

#[tokio::test]
async fn default_limit_is_ten() {
    let f = Fixture::new(1).await;
    // The wait stays `0`: only the limit falls back to its default.
    f.source
        .update_platform(|layers| layers.values.retain(|value| value.key == WAIT_KEY));
    f.state.settings.apply(&reloaded_delivery()).await.unwrap();
    let mut held = Vec::new();
    for _ in 0..10 {
        held.push(f.request("/a/api/hold").await);
    }
    assert!(held.iter().all(|response| response.status() == StatusCode::OK));
    assert_eq!(f.request("/a/api/done").await.status(), StatusCode::SERVICE_UNAVAILABLE);
    drop(held);
    assert_eq!(f.active(), 0);
}

/// Spec p2/06 C12a: a burst bigger than the cap (a record page's API calls) waits for slots and
/// every request passes, while no more than the cap are ever in their handlers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_over_the_limit_waits_and_all_pass() {
    let f = Fixture::waiting(2, 30_000).await;
    // Each client reads its whole answer, as a browser does: the slot is held until it has.
    let tasks: Vec<_> = (0..12)
        .map(|_| {
            let response = f.spawn("/a/api/gate");
            tokio::spawn(async move {
                let response = response.await.unwrap();
                (response.status(), to_bytes(response.into_body(), 100).await.unwrap())
            })
        })
        .collect();
    f.until_waiting(10).await;
    f.gate.add_permits(12);
    for task in tasks {
        assert_eq!(task.await.unwrap(), (StatusCode::OK, Bytes::from_static(b"gate")));
    }
    assert_eq!(
        f.peak.load(Ordering::SeqCst),
        2,
        "the cap still bounds the work in flight"
    );
    assert_eq!(f.active(), 0);
}

/// Spec p2/06 C12a: a request still waiting when the wait ends is the `503` of R12.
#[tokio::test]
async fn a_waiter_past_the_wait_is_503() {
    let f = Fixture::waiting(1, 50).await;
    let held = f.request("/a/api/hold").await;
    let started = std::time::Instant::now();
    let response = f.request("/a/api/done").await;
    assert!(started.elapsed() >= Duration::from_millis(50), "it waited first");
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 10000).await.unwrap()).unwrap();
    assert_eq!(body["errors"][0]["code"], "TENANT_CONCURRENCY_LIMIT");
    assert_eq!(f.waiting_count(), 0, "the refused request left the line");
    drop(held);
    assert_eq!(f.active(), 0);
}

/// Spec p2/06 C12a: a freed slot goes to the oldest waiter, and a newcomer queues behind the line
/// even when it arrives as a slot frees.
#[tokio::test]
async fn slots_go_to_the_oldest_waiter() {
    let f = Fixture::waiting(1, 30_000).await;
    let held = f.request("/a/api/hold").await;
    let first = f.spawn("/a/api/mark/1");
    f.until_waiting(1).await;
    let second = f.spawn("/a/api/mark/2");
    f.until_waiting(2).await;
    drop(held);
    let third = f.spawn("/a/api/mark/3");
    for task in [first, second, third] {
        assert_eq!(task.await.unwrap().status(), StatusCode::OK);
    }
    assert_eq!(*f.marks.lock().unwrap(), [1, 2, 3]);
    assert_eq!(f.active(), 0);
}

/// Spec p2/06 C12a: a waiter whose client goes away leaves the line, and a slot handed to it as it
/// left passes on; nothing leaks.
#[tokio::test]
async fn a_dropped_waiter_leaves_the_line() {
    let f = Fixture::waiting(1, 30_000).await;
    let held = f.request("/a/api/hold").await;
    let gone = f.spawn("/a/api/done");
    f.until_waiting(1).await;
    gone.abort();
    assert!(gone.await.unwrap_err().is_cancelled());
    assert_eq!(f.waiting_count(), 0);
    drop(held);
    assert_eq!(f.active(), 0, "a closed place is skipped, not handed a slot");

    // The slot reaches a waiter that never takes it: dropping the place releases it.
    let held = f.request("/a/api/hold").await;
    let Admission::Wait(place) = f.state.admit(&f.state.counts, f.a, 1, true) else {
        panic!("the cap is held: a place in the line");
    };
    drop(held);
    assert_eq!(f.state.counts.lock().unwrap()[&f.a].in_flight, 1, "handed to the place");
    drop(place);
    assert_eq!(f.active(), 0);
    assert_eq!(f.request("/a/api/done").await.status(), StatusCode::OK);
}

/// Spec p2/06 C12, C12a: a raised limit lets the line in at the next admission.
#[tokio::test]
async fn a_raised_limit_admits_waiters() {
    let f = Fixture::waiting(1, 30_000).await;
    let held = f.request("/a/api/hold").await;
    let waiter = f.spawn("/a/api/gate");
    f.until_waiting(1).await;
    f.set_limit(3).await;
    let newcomer = f.request("/a/api/hold").await;
    assert_eq!(newcomer.status(), StatusCode::OK);
    while f.peak.load(Ordering::SeqCst) < 1 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        f.state.counts.lock().unwrap()[&f.a].in_flight,
        3,
        "the waiter went in first"
    );
    f.gate.add_permits(1);
    assert_eq!(waiter.await.unwrap().status(), StatusCode::OK);
    drop((held, newcomer));
    assert_eq!(f.active(), 0);
}

/// Spec p2/06 C12a: `0` refuses at once (R12 as built before), and the wait is a live setting.
#[tokio::test]
async fn zero_wait_refuses_at_once() {
    let f = Fixture::waiting(1, 30_000).await;
    let held = f.request("/a/api/hold").await;
    f.set_wait(0).await;
    assert_eq!(f.request("/a/api/done").await.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(f.waiting_count(), 0, "nothing queued");
    drop(held);
    assert_eq!(f.active(), 0);
}

/// Spec p2/06 C12a: the default wait is two seconds.
#[tokio::test]
async fn default_wait_is_two_seconds() {
    let f = Fixture::new(1).await;
    f.source
        .update_platform(|layers| layers.values.retain(|value| value.key == KEY));
    f.state.settings.apply(&reloaded_delivery()).await.unwrap();
    let view = f.state.settings.tenant(f.a).await.unwrap();
    assert_eq!(view.millis_or(WAIT_KEY, Duration::ZERO), WAIT_DEFAULT);
    assert_eq!(WAIT_DEFAULT, Duration::from_millis(2000));
}
