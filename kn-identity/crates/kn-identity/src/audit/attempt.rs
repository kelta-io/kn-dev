//! One attempt that may take a hash slot, detached from its request (spec p2/11 → Pre-authentication
//! admission, One answer for every failure).
//!
//! [`detach`] runs the handler's work as a task of `Identity::attempts`; the handler only waits for
//! the answer, so a client that disconnects ends that wait and nothing else. After
//! [`Attempt::admit`], the task and any outcome write hold the permit: it ends at the later of the
//! floor and the end of the work, and is what bounds the failure rate.

use std::future::Future;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use kn_audit::{AuditError, AuditEventBuilder, Client, LaneDecided};
use kn_db::TenantId;
use kn_service::RequestId;
use tokio::sync::oneshot;
use tokio::time::Instant;
use uuid::Uuid;

use super::admission::AdmissionPermit;
use crate::web::{AppState, TenantCtx};

/// Why step 2 refused an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The lane is closed: `503`.
    Closed,
    /// The member limit: `429` with `Retry-After`.
    Limited(Duration),
}

impl From<AuditError> for Refusal {
    fn from(error: AuditError) -> Self {
        match error {
            AuditError::MemberLimited { retry_after } => Self::Limited(retry_after),
            _ => Self::Closed,
        }
    }
}

/// Sets `response` to the member limit's answer: the same content at `429`, with `Retry-After`.
pub fn limited(mut response: Response, retry_after: Duration) -> Response {
    *response.status_mut() = StatusCode::TOO_MANY_REQUESTS;
    let seconds = retry_after.as_secs().max(1);
    response.headers_mut().insert(header::RETRY_AFTER, seconds.into());
    response
}

/// The proof of step 2: the one lane decision of an attempt. A failed outcome may write two events
/// and may retry after a fence `Replan`, while `LaneDecided` is spent by one enqueue, so this mints
/// each write's token from the decision already made.
#[derive(Debug)]
pub struct Decided(());

impl Decided {
    fn of(_decided: LaneDecided) -> Self {
        Self(())
    }

    /// A token for one write of this attempt.
    pub fn token(&self, attempt: &Attempt) -> LaneDecided {
        attempt.state().audit.decide_window_close()
    }
}

#[derive(Debug, Default)]
struct Floor {
    min: Duration,
    queue_wait: Duration,
}

#[derive(Debug, Default)]
struct Admitted {
    tenant: Option<TenantId>,
    client: Option<IpAddr>,
    user_agent: Option<String>,
    /// The request came to this computer's own address ([`crate::web::at_loopback_issuer`]).
    at_loopback: bool,
    permit: Option<AdmissionPermit>,
}

struct Inner {
    state: AppState,
    started: Instant,
    jitter: Duration,
    correlation: String,
    floor: Mutex<Floor>,
    admitted: Mutex<Admitted>,
}

/// One attempt. A clone shares its permit, which ends with the last clone.
#[derive(Clone)]
pub struct Attempt(Arc<Inner>);

impl std::fmt::Debug for Attempt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attempt")
            .field("started", &self.0.started)
            .finish_non_exhaustive()
    }
}

impl Attempt {
    /// A new attempt, not admitted yet. `started` is set at handler entry.
    pub fn new(state: AppState, started: Instant, request_id: &RequestId) -> Self {
        let min = state.settings.platform().min_failure();
        let jitter = crate::password::failure_jitter();
        Self(Arc::new(Inner {
            state,
            started,
            jitter,
            correlation: request_id.to_string(),
            floor: Mutex::new(Floor {
                min,
                queue_wait: Duration::ZERO,
            }),
            admitted: Mutex::default(),
        }))
    }

    /// The service.
    pub fn state(&self) -> &AppState {
        &self.0.state
    }

    /// Step 1: `false` refuses the attempt, which then counts nothing.
    pub async fn admit(&self, ctx: &TenantCtx, headers: &HeaderMap) -> bool {
        let Some(tenant) = ctx.tenant_id() else {
            return false;
        };
        let client = ctx.assertion.client_ip;
        let Some(permit) = self.0.state.admission.admit(tenant, client).await else {
            return false;
        };
        let user_agent = headers
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        *self.admitted() = Admitted {
            tenant: Some(tenant),
            client,
            user_agent,
            at_loopback: crate::web::at_loopback_issuer(&self.0.state.issuer, headers),
            permit: Some(permit),
        };
        true
    }

    fn admitted(&self) -> std::sync::MutexGuard<'_, Admitted> {
        self.0.admitted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn floors(&self) -> std::sync::MutexGuard<'_, Floor> {
        self.0.floor.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tenant(&self) -> Result<TenantId, Refusal> {
        self.admitted().tenant.ok_or(Refusal::Closed)
    }

    /// The tenant, once admitted.
    pub fn tenant_uuid(&self) -> Option<Uuid> {
        self.admitted().tenant.map(|tenant| tenant.as_uuid())
    }

    /// The tenant's scope, once admitted.
    pub fn scope(&self) -> Option<kn_db::TenantScope> {
        self.admitted().tenant.map(crate::store::scope)
    }

    /// Step 2 of a sign-in or a redeem: the `ordinary` lane, in memory.
    ///
    /// # Errors
    ///
    /// The lane is closed.
    pub fn decide(&self) -> Result<Decided, Refusal> {
        Ok(Decided::of(self.0.state.audit.decide_attempt(self.tenant()?)?))
    }

    /// Step 2 of a password change by `actor`: also its member count.
    ///
    /// # Errors
    ///
    /// The lane is closed, or `actor` is over the member limit.
    pub fn decide_member(&self, actor: Uuid) -> Result<Decided, Refusal> {
        Ok(Decided::of(
            self.0.state.audit.decide_member_attempt(self.tenant()?, actor)?,
        ))
    }

    /// The tenant's `identity.sign-in.min-failure-ms`, once its settings are read.
    pub fn set_floor(&self, min: Duration) {
        self.floors().min = min;
    }

    /// Adds the hash's queue wait, which is the same for every kind.
    pub fn add_queue_wait(&self, wait: Duration) {
        self.floors().queue_wait += wait;
    }

    /// The earliest moment a failure may answer: `started` + queue wait + the failure floor. The
    /// jitter is fixed once, so the attempt has one floor.
    pub fn floor(&self) -> Instant {
        let floor = self.floors();
        self.0.started + floor.queue_wait + floor.min + self.0.jitter
    }

    /// Waits for the floor.
    pub async fn pad(&self) {
        tokio::time::sleep_until(self.floor()).await;
    }

    fn is_admitted(&self) -> bool {
        self.admitted().permit.is_some()
    }

    /// `builder` with this request's client and correlation id.
    pub fn stamp(&self, builder: AuditEventBuilder) -> AuditEventBuilder {
        let admitted = self.admitted();
        let client = Client::new(admitted.client, admitted.user_agent.as_deref());
        builder
            .client(Some(client))
            .correlation(Some(self.0.correlation.clone()))
    }

    /// Whether a loopback-only credential counts for this attempt (kn-dev spec ops/dev-quickstart
    /// C2); never before it is admitted.
    pub fn at_loopback(&self) -> bool {
        self.admitted().at_loopback
    }

    /// The signed client address.
    pub fn client_ip(&self) -> Option<IpAddr> {
        self.admitted().client
    }
}

/// An admitted attempt for a test that calls below the handlers.
#[cfg(test)]
pub(crate) async fn admitted(state: &AppState, ctx: &TenantCtx) -> Attempt {
    let attempt = Attempt::new(state.clone(), Instant::now(), &RequestId::generate());
    assert!(attempt.admit(ctx, &HeaderMap::new()).await);
    attempt
}

/// Runs `body` as a task of `state.attempts` and waits for its answer; `lost` answers if the task
/// died first. An admitted task lives until the floor after answering.
pub async fn detach<F, Fut>(
    state: &AppState,
    started: Instant,
    request_id: &RequestId,
    lost: impl FnOnce() -> Response,
    body: F,
) -> Response
where
    F: FnOnce(Attempt) -> Fut + Send + 'static,
    Fut: Future<Output = Response> + Send + 'static,
{
    let attempt = Attempt::new(state.clone(), started, request_id);
    let (send, answer) = oneshot::channel();
    state.attempts.spawn(async move {
        let response = body(attempt.clone()).await;
        // The handler may be gone: its client disconnected.
        let _ = send.send(response);
        if attempt.is_admitted() {
            attempt.pad().await;
        }
    });
    answer.await.unwrap_or_else(|_| lost())
}
