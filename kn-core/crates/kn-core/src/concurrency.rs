//! Per-process tenant request concurrency (spec p2/06 R12, C12, C12a).
//!
//! Only verified tenant API requests enter the counter. A request over the cap waits in its
//! tenant's first-in, first-out line for up to `tenancy.request-concurrency-wait-ms`; a freed slot
//! is handed to the oldest waiter still waiting. A permit follows the response body, rather than
//! the handler future, so streaming responses and cancelled requests release it.

#[cfg(test)]
mod it;

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use core_authz::Authenticator;
use core_settings::api::RequestHead;
use http_body::{Frame, SizeHint};
use kn_db::TenantId;
use kn_routes::{Auth, Pattern, RoutesFile};
use kn_service::RequestId;
use kn_settings::Settings;
use opentelemetry::metrics::Counter;
use tokio::sync::oneshot;

const KEY: &str = "tenancy.request-concurrency";
const DEFAULT: u64 = 10;
/// How long a request over the cap waits for a slot (spec p2/06 C12a); `0` refuses at once.
const WAIT_KEY: &str = "tenancy.request-concurrency-wait-ms";
const WAIT_DEFAULT: Duration = Duration::from_millis(2000);
/// Guests' own counter (spec p2/25 → Budget), so they never spend members' slots.
const GUEST_KEY: &str = "quota.guest-max-concurrent";
const GUEST_DEFAULT: u64 = 4;
/// The tenant, and whether the assertion has no user.
type Identify = dyn Fn(&RequestHead) -> Option<(TenantId, bool)> + Send + Sync;
type Counts = Arc<Mutex<HashMap<TenantId, Line>>>;

/// One tenant's slots: the requests in flight and the requests waiting for one, oldest first.
#[derive(Debug, Default)]
struct Line {
    in_flight: u64,
    /// The limit the last admission read; a release hands slots off under it.
    limit: u64,
    /// A waiter's slot is granted by sending on its channel, already counted in `in_flight`.
    waiters: VecDeque<oneshot::Sender<()>>,
}

impl Line {
    /// Hands each free slot to the oldest waiter still waiting; a waiter that left is skipped.
    fn hand_off(&mut self) {
        while self.in_flight < self.limit {
            let Some(waiter) = self.waiters.pop_front() else {
                break;
            };
            if waiter.send(()).is_ok() {
                self.in_flight += 1;
            }
        }
    }

    fn idle(&self) -> bool {
        self.in_flight == 0 && self.waiters.is_empty()
    }
}

/// What a request gets at the door.
enum Admission {
    /// A slot now.
    Now(Permit),
    /// A place in the line.
    Wait(Waiter),
    /// No slot, and no wait allowed.
    Refused,
}

#[derive(Clone)]
pub(crate) struct Concurrency {
    identify: Arc<Identify>,
    settings: Settings,
    counts: Counts,
    guest_counts: Counts,
    routes: Arc<[(Pattern, bool)]>,
    rejected: Counter<u64>,
    queued: Counter<u64>,
}

/// Core's package routes, each with whether it is a `guest` route: the assertion carries no route.
fn package_routes() -> Vec<(Pattern, bool)> {
    let declared = include_bytes!("../../../metadata/system/routes.json");
    RoutesFile::parse(declared)
        .map(RoutesFile::into_routes)
        .unwrap_or_default()
        .into_iter()
        .filter(|route| route.tenant)
        .filter_map(|route| Some((Pattern::parse(&route.path).ok()?, route.auth == Auth::Guest)))
        .collect()
}

/// Whether the most specific route matching `path` (the slug included) is a `guest` route. The
/// tenant view stays `optional`, so its anonymous boot call keeps the members' counter.
fn on_guest_route(routes: &[(Pattern, bool)], path: &str) -> bool {
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').skip(1).collect();
    routes
        .iter()
        .filter(|(pattern, _)| pattern.matches(&segments))
        .max_by(|a, b| a.0.specificity(&b.0))
        .is_some_and(|(_, guest)| *guest)
}

impl Concurrency {
    pub(crate) fn new(auth: Authenticator, settings: Settings) -> Self {
        Self::with_identity(
            Arc::new(move |head| {
                auth.tenant(head)
                    .ok()
                    .map(|(tenant, assertion)| (tenant.id, assertion.subject.is_none()))
            }),
            settings,
            package_routes(),
        )
    }

    fn with_identity(identify: Arc<Identify>, settings: Settings, routes: Vec<(Pattern, bool)>) -> Self {
        Self {
            identify,
            settings,
            counts: Arc::new(Mutex::new(HashMap::new())),
            guest_counts: Arc::new(Mutex::new(HashMap::new())),
            routes: routes.into(),
            rejected: opentelemetry::global::meter("kn-core")
                .u64_counter("kn_core_tenant_concurrency_rejected_total")
                .with_description("Tenant API requests refused at the live in-flight limit.")
                .build(),
            queued: opentelemetry::global::meter("kn-core")
                .u64_counter("kn_core_tenant_concurrency_queued_total")
                .with_description("Tenant API requests that waited for a slot at the live in-flight limit.")
                .build(),
        }
    }

    /// A slot now when one is free and nobody waits; else a place at the back of the line, or a
    /// refusal when `may_wait` is false. A raised limit first lets waiters in.
    fn admit(&self, counts: &Counts, tenant: TenantId, limit: u64, may_wait: bool) -> Admission {
        let owner = counts.clone();
        let mut counts = counts.lock().unwrap_or_else(PoisonError::into_inner);
        let line = counts.entry(tenant).or_default();
        line.limit = limit;
        line.waiters.retain(|waiter| !waiter.is_closed());
        line.hand_off();
        if line.in_flight < limit && line.waiters.is_empty() {
            line.in_flight += 1;
            return Admission::Now(Permit { counts: owner, tenant });
        }
        if !may_wait {
            if line.idle() {
                counts.remove(&tenant);
            }
            return Admission::Refused;
        }
        let (sender, receiver) = oneshot::channel();
        line.waiters.push_back(sender);
        Admission::Wait(Waiter {
            receiver,
            counts: owner,
            tenant,
        })
    }
}

struct Permit {
    counts: Counts,
    tenant: TenantId,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(line) = counts.get_mut(&self.tenant) {
            line.in_flight = line.in_flight.saturating_sub(1);
            line.hand_off();
            if line.idle() {
                counts.remove(&self.tenant);
            }
        }
    }
}

/// A request's place in its tenant's line. Dropped (the client went away, or the wait ended), it
/// leaves the line; a slot handed to it as it left is released, so it passes to the next waiter.
struct Waiter {
    receiver: oneshot::Receiver<()>,
    counts: Counts,
    tenant: TenantId,
}

impl Waiter {
    /// The slot, when one is handed over within `wait`.
    async fn wait(mut self, wait: Duration) -> Option<Permit> {
        let granted = matches!(tokio::time::timeout(wait, &mut self.receiver).await, Ok(Ok(())));
        // A slot sent just as the wait ended is still this request's.
        (granted || self.take()).then(|| self.permit())
    }

    /// Closes the channel; `true` when a slot was sent before it closed.
    fn take(&mut self) -> bool {
        self.receiver.close();
        self.receiver.try_recv().is_ok()
    }

    fn permit(&self) -> Permit {
        Permit {
            counts: self.counts.clone(),
            tenant: self.tenant,
        }
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        // A received slot is already the request's permit; `take` is false then.
        if self.take() {
            drop(self.permit());
        }
    }
}

/// Only the tenant API path family; internal, health and realtime sockets are exempt.
fn is_api(path: &str) -> bool {
    let mut parts = path.strip_prefix('/').unwrap_or(path).split('/');
    parts.next().is_some_and(|slug| !slug.is_empty()) && parts.next() == Some("api")
}

pub(crate) async fn limit(State(state): State<Concurrency>, request: Request, next: Next) -> Response {
    if !is_api(request.uri().path()) {
        return next.run(request).await;
    }
    let head = RequestHead {
        method: request.method().clone(),
        uri: request.uri().clone(),
        headers: request.headers().clone(),
    };
    let Some((tenant, subjectless)) = (state.identify)(&head) else {
        // Preserve each handler's authentication error; never account an unverified identity.
        return next.run(request).await;
    };
    let request_id = request
        .extensions()
        .get::<RequestId>()
        .cloned()
        .unwrap_or_else(RequestId::generate);
    let context = core_api::records::context(request_id, &head, &state.settings);
    let view = match state.settings.tenant(tenant).await {
        Ok(view) => view,
        Err(error) => {
            tracing::warn!(%tenant, %error, "tenant concurrency setting unavailable");
            return context.error(core_api::ApiError::internal(&error));
        }
    };
    let guest = subjectless && on_guest_route(&state.routes, request.uri().path());
    let (counts, limit) = if guest {
        (&state.guest_counts, view.u64_or(GUEST_KEY, GUEST_DEFAULT))
    } else {
        (&state.counts, view.u64_or(KEY, DEFAULT))
    };
    let wait = view.millis_or(WAIT_KEY, WAIT_DEFAULT);
    let acquired = match state.admit(counts, tenant, limit, !wait.is_zero()) {
        Admission::Now(permit) => Some(permit),
        Admission::Refused => None,
        Admission::Wait(waiter) => {
            state.queued.add(1, &[]);
            waiter.wait(wait).await
        }
    };
    let Some(permit) = acquired else {
        state.rejected.add(1, &[]);
        tracing::info!(%tenant, "tenant request concurrency limit reached");
        let mut response = context.error(core_api::ApiError::tenant_concurrency());
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return response;
    };
    let response = next.run(request).await;
    response.map(|body| {
        let permit = (!body.is_end_stream()).then_some(permit);
        Body::new(HeldBody { body, permit })
    })
}

struct HeldBody {
    body: Body,
    permit: Option<Permit>,
}

impl HttpBody for HeldBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let result = Pin::new(&mut self.body).poll_frame(cx);
        if matches!(result, Poll::Ready(None | Some(Err(_)))) || self.body.is_end_stream() {
            self.permit.take();
        }
        result
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}
