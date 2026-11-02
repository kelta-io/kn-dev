//! Per-process tenant request concurrency (spec p2/06 R12/C12).
//!
//! Only verified tenant API requests enter the counter. A permit follows the response body,
//! rather than the handler future, so streaming responses and cancelled requests release it.

#[cfg(test)]
mod it;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use core_authz::Authenticator;
use core_settings::api::RequestHead;
use http_body::{Frame, SizeHint};
use kn_db::TenantId;
use kn_service::RequestId;
use kn_settings::Settings;
use opentelemetry::metrics::Counter;

const KEY: &str = "tenancy.request-concurrency";
const DEFAULT: u64 = 10;
type Identify = dyn Fn(&RequestHead) -> Option<TenantId> + Send + Sync;
type Counts = Arc<Mutex<HashMap<TenantId, u64>>>;

#[derive(Clone)]
pub(crate) struct Concurrency {
    identify: Arc<Identify>,
    settings: Settings,
    counts: Counts,
    rejected: Counter<u64>,
}

impl Concurrency {
    pub(crate) fn new(auth: Authenticator, settings: Settings) -> Self {
        Self::with_identity(
            Arc::new(move |head| auth.tenant(head).ok().map(|(tenant, _)| tenant.id)),
            settings,
        )
    }

    fn with_identity(identify: Arc<Identify>, settings: Settings) -> Self {
        Self {
            identify,
            settings,
            counts: Arc::new(Mutex::new(HashMap::new())),
            rejected: opentelemetry::global::meter("kn-core")
                .u64_counter("kn_core_tenant_concurrency_rejected_total")
                .with_description("Tenant API requests refused at the live in-flight limit.")
                .build(),
        }
    }

    fn acquire(&self, tenant: TenantId, limit: u64) -> Option<Permit> {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.get(&tenant).copied().unwrap_or(0);
        if count >= limit {
            return None;
        }
        counts.insert(tenant, count + 1);
        Some(Permit {
            counts: self.counts.clone(),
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
        if let Some(count) = counts.get_mut(&self.tenant) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.tenant);
            }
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
    let Some(tenant) = (state.identify)(&head) else {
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
    let Some(permit) = state.acquire(tenant, view.u64_or(KEY, DEFAULT)) else {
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
