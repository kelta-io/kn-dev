//! The edge's internal calls (spec p1/10 → Internal calls): core's tenants, route table, route
//! policies, principals, personal access tokens (kn-dev spec p2/01), quota usage (spec p2/06) and
//! audit reports (spec p2/11), and kn-identity's JWKS. Every call sends `KN_INTERNAL_TOKEN` and is
//! bounded by `edge.internal-call.timeout-ms`, read for each call (rule 8).

use std::time::Duration;

use futures::future::BoxFuture;
use kn_config::{Live, Secret};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;
use uuid::Uuid;

use crate::audit::reporter::{AuditReport, ReportError};
use crate::authz::PolicyDoc;
use crate::bootstrap::UpstreamUrl;
use crate::pat::{LastUsed, PatDoc};
use crate::principal::Principal;
use crate::tenant::{TenantDoc, TenantList};
use crate::usage::UsageReport;

/// Core's internal API as the edge uses it. [`CoreClient`] is the real one; tests use fakes.
pub trait CoreApi: Send + Sync {
    /// `GET /internal/tenants`.
    fn tenants(&self) -> BoxFuture<'_, Result<Vec<TenantDoc>, CallError>>;
    /// `GET /internal/tenants/{id}`.
    fn tenant(&self, id: Uuid) -> BoxFuture<'_, Result<TenantDoc, CallError>>;
    /// `GET /internal/tenants/by-slug/{slug}` (spec p2/14 read-your-writes): a tenant the
    /// registry has not heard of yet.
    fn tenant_by_slug<'a>(&'a self, _slug: &'a str) -> BoxFuture<'a, Result<TenantDoc, CallError>> {
        Box::pin(async {
            Err(CallError::Unavailable(
                "tenant by slug not implemented by Core client".into(),
            ))
        })
    }
    /// `GET /internal/tenants/{id}/authz-head` (spec p2/14 read-your-writes): the durable
    /// committed authorization revision of the tenant.
    fn authz_head(&self, _tenant: Uuid) -> BoxFuture<'_, Result<u64, CallError>> {
        Box::pin(async {
            Err(CallError::Unavailable(
                "authz head not implemented by Core client".into(),
            ))
        })
    }
    /// `GET /internal/edge-routes`, as JSON: the registry parses it, so a table that fails the
    /// schema is refused with its route ids, not lost as a call error.
    fn edge_routes(&self) -> BoxFuture<'_, Result<serde_json::Value, CallError>>;
    /// `GET /internal/edge-route-policies`.
    fn edge_route_policies(&self) -> BoxFuture<'_, Result<PolicyDoc, CallError>>;
    /// Lifecycle-only current tenant policy document, at least the caller's durable watermark.
    fn tenant_edge_route_policies(
        &self,
        _tenant: Uuid,
        _minimum: u64,
    ) -> BoxFuture<'_, Result<crate::tenant_policies::TenantPolicyDoc, CallError>> {
        Box::pin(async {
            Err(CallError::Unavailable(
                "tenant policies not implemented by Core client".into(),
            ))
        })
    }
    /// `GET /internal/principals/{tenantId}/{userId}`.
    fn principal(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<Principal, CallError>>;
    /// `GET /internal/pats/{tenantId}/{sha256}`: the live token of that hash in that tenant.
    fn pat<'a>(&'a self, tenant: Uuid, sha256: &'a str) -> BoxFuture<'a, Result<PatDoc, CallError>>;
    /// `POST /internal/pats/last-used`: one batch of admitted tokens.
    fn pats_last_used<'a>(&'a self, report: &'a LastUsed) -> BoxFuture<'a, Result<(), CallError>>;
    /// `POST /internal/quota-usage`: one batch of API-call usage (kn-dev spec p2/06).
    fn quota_usage<'a>(&'a self, report: &'a UsageReport) -> BoxFuture<'a, Result<(), CallError>>;
    /// `POST /internal/audit-events`: one batch of denials (kn-dev spec p2/11 → Edge reports).
    fn audit_events<'a>(&'a self, report: &'a AuditReport) -> BoxFuture<'a, Result<(), ReportError>>;
}

/// kn-identity's key set as the edge uses it. [`IdentityClient`] is the real one.
pub trait KeySource: Send + Sync {
    /// `GET /internal/jwks`.
    fn jwks(&self) -> BoxFuture<'_, Result<serde_json::Value, CallError>>;
}

/// Why an internal call gave no answer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// The service answered `404`.
    #[error("not found")]
    NotFound,
    /// No usable answer: refused, timed out, another status, or a body that does not parse.
    /// The message names the path, never the token.
    #[error("{0}")]
    Unavailable(String),
}

/// A client of one internal API.
#[derive(Clone)]
pub struct InternalClient {
    http: reqwest::Client,
    base: Url,
    token: Secret<String>,
    timeout: Live<Duration>,
}

impl std::fmt::Debug for InternalClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InternalClient")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

impl InternalClient {
    /// A client of the service at `base`. `timeout` bounds each call.
    pub fn new(base: &UpstreamUrl, token: Secret<String>, timeout: Live<Duration>) -> Self {
        Self {
            http: reqwest::Client::new(),
            base: base.url().clone(),
            token,
            timeout,
        }
    }

    /// `GET path` as JSON.
    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, CallError> {
        self.get_json_with_catch_up(path, None).await
    }

    /// Only the policy lifecycle uses this. The timeout wraps the entire attempt sequence,
    /// including response bodies and sleeps; no failed attempt receives a new budget.
    async fn get_json_with_catch_up<T: DeserializeOwned>(
        &self,
        path: &str,
        retry_delay: Option<Duration>,
    ) -> Result<T, CallError> {
        let url = self
            .base
            .join(path)
            .map_err(|_| CallError::Unavailable(format!("{path}: not a valid path")))?;
        let call = async {
            loop {
                let response = self
                    .http
                    .get(url.clone())
                    .header("authorization", format!("Bearer {}", self.token.expose()))
                    .send()
                    .await
                    .map_err(|e| CallError::Unavailable(format!("{path}: {}", without_url(&e))))?;
                let status = response.status();
                if status == reqwest::StatusCode::SERVICE_UNAVAILABLE
                    && let Some(delay) = retry_delay
                {
                    drop(response);
                    tokio::time::sleep(delay).await;
                    continue;
                }
                if status == reqwest::StatusCode::NOT_FOUND {
                    return Err(CallError::NotFound);
                }
                if !status.is_success() {
                    return Err(CallError::Unavailable(format!("{path} answered {status}")));
                }
                let body = response
                    .bytes()
                    .await
                    .map_err(|e| CallError::Unavailable(format!("{path}: {}", without_url(&e))))?;
                return serde_json::from_slice(&body).map_err(|e| CallError::Unavailable(format!("{path}: {e}")));
            }
        };
        let timeout = self.timeout.get();
        tokio::time::timeout(timeout, call).await.unwrap_or_else(|_| {
            Err(CallError::Unavailable(format!(
                "{path}: no answer within {} ms",
                timeout.as_millis()
            )))
        })
    }
}

impl InternalClient {
    /// `POST path` with a JSON body; any `2xx` is success.
    pub async fn post_json<B: Serialize + Sync>(&self, path: &str, body: &B) -> Result<(), CallError> {
        let status = self.post_status(path, body).await?;
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(CallError::NotFound);
        }
        if !status.is_success() {
            return Err(CallError::Unavailable(format!("{path} answered {status}")));
        }
        Ok(())
    }

    /// `POST path` with a JSON body: the status of the answer, under the call's timeout.
    async fn post_status<B: Serialize + Sync>(&self, path: &str, body: &B) -> Result<reqwest::StatusCode, CallError> {
        let url = self
            .base
            .join(path)
            .map_err(|_| CallError::Unavailable(format!("{path}: not a valid path")))?;
        let body = serde_json::to_vec(body).map_err(|e| CallError::Unavailable(format!("{path}: {e}")))?;
        let call = async {
            let response = self
                .http
                .post(url)
                .header("authorization", format!("Bearer {}", self.token.expose()))
                .header("content-type", "application/json")
                .body(body)
                .send()
                .await
                .map_err(|e| CallError::Unavailable(format!("{path}: {}", without_url(&e))))?;
            Ok(response.status())
        };
        let timeout = self.timeout.get();
        tokio::time::timeout(timeout, call).await.unwrap_or_else(|_| {
            Err(CallError::Unavailable(format!(
                "{path}: no answer within {} ms",
                timeout.as_millis()
            )))
        })
    }
}

fn without_url(error: &reqwest::Error) -> String {
    let mut text = error.to_string();
    if let Some(url) = error.url() {
        text = text.replace(url.as_str(), "");
    }
    text
}

/// Core's internal API.
#[derive(Clone, Debug)]
pub struct CoreClient(InternalClient, Live<Duration>);

impl CoreClient {
    /// A client of core at `base`.
    pub fn new(
        base: &UpstreamUrl,
        token: Secret<String>,
        timeout: Live<Duration>,
        policy_retry_delay: Live<Duration>,
    ) -> Self {
        Self(InternalClient::new(base, token, timeout), policy_retry_delay)
    }
}

impl CoreApi for CoreClient {
    fn tenants(&self) -> BoxFuture<'_, Result<Vec<TenantDoc>, CallError>> {
        Box::pin(async move {
            let list: TenantList = self.0.get_json("/internal/tenants").await?;
            Ok(list.tenants)
        })
    }

    fn tenant(&self, id: Uuid) -> BoxFuture<'_, Result<TenantDoc, CallError>> {
        Box::pin(async move { self.0.get_json(&format!("/internal/tenants/{id}")).await })
    }

    fn tenant_by_slug<'a>(&'a self, slug: &'a str) -> BoxFuture<'a, Result<TenantDoc, CallError>> {
        Box::pin(async move {
            self.0
                .get_json(&format!("/internal/tenants/by-slug/{}", urlencoding_path(slug)))
                .await
        })
    }

    fn authz_head(&self, tenant: Uuid) -> BoxFuture<'_, Result<u64, CallError>> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Head {
            generation: u64,
        }
        Box::pin(async move {
            let head: Head = self
                .0
                .get_json(&format!("/internal/tenants/{tenant}/authz-head"))
                .await?;
            Ok(head.generation)
        })
    }

    fn edge_routes(&self) -> BoxFuture<'_, Result<serde_json::Value, CallError>> {
        Box::pin(async move { self.0.get_json("/internal/edge-routes").await })
    }

    fn edge_route_policies(&self) -> BoxFuture<'_, Result<PolicyDoc, CallError>> {
        Box::pin(async move { self.0.get_json("/internal/edge-route-policies").await })
    }

    fn tenant_edge_route_policies(
        &self,
        tenant: Uuid,
        minimum: u64,
    ) -> BoxFuture<'_, Result<crate::tenant_policies::TenantPolicyDoc, CallError>> {
        Box::pin(async move {
            self.0
                .get_json_with_catch_up(
                    &format!("/internal/tenants/{tenant}/edge-route-policies?minGeneration={minimum}"),
                    Some(self.1.get()),
                )
                .await
        })
    }

    fn principal(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<Principal, CallError>> {
        Box::pin(async move { self.0.get_json(&format!("/internal/principals/{tenant}/{user}")).await })
    }

    fn pat<'a>(&'a self, tenant: Uuid, sha256: &'a str) -> BoxFuture<'a, Result<PatDoc, CallError>> {
        Box::pin(async move { self.0.get_json(&format!("/internal/pats/{tenant}/{sha256}")).await })
    }

    fn pats_last_used<'a>(&'a self, report: &'a LastUsed) -> BoxFuture<'a, Result<(), CallError>> {
        Box::pin(async move { self.0.post_json("/internal/pats/last-used", report).await })
    }

    fn quota_usage<'a>(&'a self, report: &'a UsageReport) -> BoxFuture<'a, Result<(), CallError>> {
        Box::pin(async move { self.0.post_json("/internal/quota-usage", report).await })
    }

    fn audit_events<'a>(&'a self, report: &'a AuditReport) -> BoxFuture<'a, Result<(), ReportError>> {
        const PATH: &str = "/internal/audit-events";
        Box::pin(async move {
            let status = self
                .0
                .post_status(PATH, report)
                .await
                .map_err(|error| ReportError::Failed(error.to_string()))?;
            match status {
                status if status.is_success() => Ok(()),
                reqwest::StatusCode::BAD_REQUEST => Err(ReportError::Malformed),
                status => Err(ReportError::Failed(format!("{PATH} answered {status}"))),
            }
        })
    }
}

/// kn-identity's internal API.
#[derive(Clone, Debug)]
pub struct IdentityClient(InternalClient);

impl IdentityClient {
    /// A client of kn-identity's internal listener at `base`.
    pub fn new(base: &UpstreamUrl, token: Secret<String>, timeout: Live<Duration>) -> Self {
        Self(InternalClient::new(base, token, timeout))
    }
}

impl KeySource for IdentityClient {
    fn jwks(&self) -> BoxFuture<'_, Result<serde_json::Value, CallError>> {
        Box::pin(async move { self.0.get_json("/internal/jwks").await })
    }
}

/// A path segment with everything outside `[A-Za-z0-9-._~]` percent-encoded.
fn urlencoding_path(segment: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::routing::get;

    use super::*;
    use crate::testing;

    #[tokio::test]
    async fn sends_the_token_and_maps_404() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        let app = Router::new().route(
            "/internal/tenants/{id}",
            get(move |headers: http::HeaderMap| {
                let record = record.clone();
                async move {
                    record.lock().unwrap().push(
                        headers
                            .get("authorization")
                            .map(|v| v.to_str().unwrap().to_owned())
                            .unwrap_or_default(),
                    );
                    http::StatusCode::NOT_FOUND
                }
            }),
        );
        let server = testing::serve(app).await;
        let core = CoreClient::new(
            &server.upstream(),
            Secret::new(testing::INTERNAL_TOKEN.into()),
            Live::fixed(Duration::from_secs(2)),
            Live::fixed(Duration::from_millis(25)),
        );
        assert_eq!(core.tenant(Uuid::now_v7()).await.unwrap_err(), CallError::NotFound);
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [format!("Bearer {}", testing::INTERNAL_TOKEN)]
        );
    }

    /// Spec p2/11 → Edge reports: the report carries the token; `400` is the one answer a retry
    /// cannot help; every other failure, a timeout included, is `Failed`.
    #[tokio::test]
    async fn audit_report_maps_each_answer() {
        use axum::routing::post;

        let report = AuditReport { events: Vec::new() };
        for (status, malformed, ok) in [
            (http::StatusCode::NO_CONTENT, false, true),
            (http::StatusCode::BAD_REQUEST, true, false),
            (http::StatusCode::UNAUTHORIZED, false, false),
            (http::StatusCode::NOT_FOUND, false, false),
            (http::StatusCode::SERVICE_UNAVAILABLE, false, false),
        ] {
            let app = Router::new().route(
                "/internal/audit-events",
                post(move |headers: http::HeaderMap| async move {
                    assert_eq!(
                        headers.get("authorization").unwrap().to_str().unwrap(),
                        format!("Bearer {}", testing::INTERNAL_TOKEN)
                    );
                    status
                }),
            );
            let server = testing::serve(app).await;
            let core = CoreClient::new(
                &server.upstream(),
                Secret::new(testing::INTERNAL_TOKEN.into()),
                Live::fixed(Duration::from_secs(2)),
                Live::fixed(Duration::from_millis(25)),
            );
            let answer = core.audit_events(&report).await;
            assert_eq!(answer.is_ok(), ok, "{status}");
            assert_eq!(answer == Err(ReportError::Malformed), malformed, "{status}");
        }
        let silent = testing::silent_listener().await;
        let core = CoreClient::new(
            &silent.upstream(),
            Secret::new(testing::INTERNAL_TOKEN.into()),
            Live::fixed(Duration::from_millis(200)),
            Live::fixed(Duration::from_millis(25)),
        );
        let error = core.audit_events(&report).await.unwrap_err();
        assert!(matches!(error, ReportError::Failed(ref m) if m.contains("no answer within 200 ms")));
    }

    #[tokio::test]
    async fn every_call_has_a_timeout() {
        let silent = testing::silent_listener().await;
        let core = CoreClient::new(
            &silent.upstream(),
            Secret::new(testing::INTERNAL_TOKEN.into()),
            Live::fixed(Duration::from_millis(200)),
            Live::fixed(Duration::from_millis(25)),
        );
        let started = std::time::Instant::now();
        let error = core.edge_routes().await.unwrap_err();
        assert!(matches!(error, CallError::Unavailable(ref m) if m.contains("no answer within 200 ms")));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!error.to_string().contains(testing::INTERNAL_TOKEN));
    }
    #[tokio::test]
    async fn policy_catch_up_has_one_budget_and_other_errors_do_not_retry() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for status in [
            http::StatusCode::UNAUTHORIZED,
            http::StatusCode::FORBIDDEN,
            http::StatusCode::NOT_FOUND,
            http::StatusCode::INTERNAL_SERVER_ERROR,
            http::StatusCode::SERVICE_UNAVAILABLE,
            http::StatusCode::OK,
        ] {
            let calls = Arc::new(AtomicUsize::new(0));
            let seen = calls.clone();
            let app = Router::new().route(
                "/{*path}",
                get(move || {
                    seen.fetch_add(1, Ordering::SeqCst);
                    async move { (status, "invalid JSON") }
                }),
            );
            let server = testing::serve(app).await;
            let core = CoreClient::new(
                &server.upstream(),
                Secret::new(testing::INTERNAL_TOKEN.into()),
                Live::fixed(Duration::from_millis(150)),
                Live::fixed(Duration::from_millis(10)),
            );
            let started = std::time::Instant::now();
            assert!(core.tenant_edge_route_policies(Uuid::now_v7(), 7).await.is_err());
            if status == http::StatusCode::SERVICE_UNAVAILABLE {
                assert!(calls.load(Ordering::SeqCst) > 1);
                assert!(
                    started.elapsed() < Duration::from_secs(1),
                    "retries cannot reset the150ms budget"
                );
            } else {
                assert_eq!(
                    calls.load(Ordering::SeqCst),
                    1,
                    "auth,404,other errors and malformed200 must not retry"
                );
            }
            calls.store(0, Ordering::SeqCst);
            assert!(core.edge_routes().await.is_err());
            assert_eq!(
                calls.load(Ordering::SeqCst),
                1,
                "ordinary internal reads do not gain retry behavior"
            );
        }
    }
}
