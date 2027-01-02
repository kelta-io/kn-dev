//! The edge's internal calls (spec p1/10 → Internal calls): core's tenants, route table, route
//! policies, principals, personal access tokens (kn-dev spec p2/01), quota usage (spec p2/06) and
//! audit reports (spec p2/11), and kn-identity's JWKS. Every call sends `KN_INTERNAL_TOKEN` and is
//! bounded by `edge.internal-call.timeout-ms`, read for each call (rule 8).

use std::time::Duration;

use futures::future::BoxFuture;
use kn_config::{Live, Secret};
use kn_rate::wire::{
    ADMIT_PATH, Admission, CLOSE_PATH, CONTEXTS_PATH, CloseThrough, Context, ContextCreate, ContextRenew, Decision,
    RENEW_PATH,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;
use uuid::Uuid;

use crate::audit::reporter::{AuditReport, ReportError};
use crate::authz::PolicyDoc;
use crate::bootstrap::UpstreamUrl;
use crate::hosts::CustomHostPage;
use crate::pat::{LastUsed, PatDoc};
use crate::principal::Principal;
use crate::tenant::{TenantDoc, TenantList};
use crate::tls::{CertificateDoc, ChallengeDoc};
use crate::usage::UsageReport;

/// The largest rate admission reply (kn-protocol `rate-admission.yaml`).
const RATE_REPLY_BYTES: usize = 2 * 1024;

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
    /// `GET /internal/custom-hosts?page[after]=…&page[size]=…&filter[domain]=…` (kn-dev spec
    /// p9/10 R18): one page of the custom-host registry, or the 0 or 1 host `domain` holds.
    fn custom_hosts<'a>(
        &'a self,
        _after: Option<&'a str>,
        _size: u32,
        _domain: Option<Uuid>,
    ) -> BoxFuture<'a, Result<CustomHostPage, CallError>> {
        Box::pin(async {
            Err(CallError::Unavailable(
                "custom hosts not implemented by Core client".into(),
            ))
        })
    }
    /// `GET /internal/custom-hosts/{host}/certificate` with the edge call `Kn-System-Call`
    /// (kn-dev spec p9/10 R18): the host's certificate and key. The answer is never logged.
    fn custom_host_certificate<'a>(
        &'a self,
        _host: &'a str,
        _edge_call: &'a str,
    ) -> BoxFuture<'a, Result<CertificateDoc, CallError>> {
        Box::pin(async {
            Err(CallError::Unavailable(
                "custom host certificate not implemented by Core client".into(),
            ))
        })
    }
    /// `GET /internal/custom-hosts/{host}/acme-challenge` (kn-dev spec p9/10 R17): the digest of
    /// an open `tls-alpn-01` challenge.
    fn custom_host_challenge<'a>(&'a self, _host: &'a str) -> BoxFuture<'a, Result<ChallengeDoc, CallError>> {
        Box::pin(async {
            Err(CallError::Unavailable(
                "custom host challenge not implemented by Core client".into(),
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
    /// `GET /internal/principals/{tenantId}/{userId}`, with `?orgAssignment=<id>` when
    /// `assignment` is set (kn-dev spec p9/02 C14): the answer's profile, permissions and
    /// platform-admin flag are that assignment's, and `assignment` describes it. Without it core
    /// answers the status fields only (a delegated token's acting principal).
    fn principal(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Option<Uuid>,
    ) -> BoxFuture<'_, Result<Principal, CallError>>;
    /// `GET /internal/pats/{tenantId}/{sha256}`: the live token of that hash in that tenant.
    fn pat<'a>(&'a self, tenant: Uuid, sha256: &'a str) -> BoxFuture<'a, Result<PatDoc, CallError>>;
    /// `POST /internal/pats/last-used`: one batch of admitted tokens.
    fn pats_last_used<'a>(&'a self, report: &'a LastUsed) -> BoxFuture<'a, Result<(), CallError>>;
    /// `POST /internal/quota-usage`: one batch of API-call usage (kn-dev spec p2/06).
    fn quota_usage<'a>(&'a self, report: &'a UsageReport) -> BoxFuture<'a, Result<(), CallError>>;
    /// `POST /internal/audit-events`: one batch of denials (kn-dev spec p2/11 → Edge reports).
    fn audit_events<'a>(&'a self, report: &'a AuditReport) -> BoxFuture<'a, Result<(), ReportError>>;
    /// `POST /internal/rate-admission/contexts` (kn-dev spec p2/18), bounded by `timeout`.
    fn rate_context_create<'a>(
        &'a self,
        _body: &'a ContextCreate,
        _timeout: Duration,
    ) -> BoxFuture<'a, Result<Context, RateError>> {
        Box::pin(async { Err(RateError::Call(no_rate_client())) })
    }
    /// `POST /internal/rate-admission/contexts/renew`.
    fn rate_context_renew<'a>(
        &'a self,
        _body: &'a ContextRenew,
        _timeout: Duration,
    ) -> BoxFuture<'a, Result<Context, RateError>> {
        Box::pin(async { Err(RateError::Call(no_rate_client())) })
    }
    /// `POST /internal/rate-admission/close-through`.
    fn rate_close_through<'a>(
        &'a self,
        _body: &'a CloseThrough,
        _timeout: Duration,
    ) -> BoxFuture<'a, Result<(), RateError>> {
        Box::pin(async { Err(RateError::Call(no_rate_client())) })
    }
    /// `POST /internal/rate-admission`: one bundle.
    fn rate_admit<'a>(
        &'a self,
        _body: &'a Admission,
        _timeout: Duration,
    ) -> BoxFuture<'a, Result<Decision, RateError>> {
        Box::pin(async { Err(RateError::Call(no_rate_client())) })
    }
}

fn no_rate_client() -> CallError {
    CallError::Unavailable("rate admission not implemented by Core client".into())
}

/// Why a rate admission call gave no answer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RateError {
    /// Core refused the call and named why (a `503`'s `reason`, a `400`'s problem).
    #[error("refused: {0}")]
    Refused(String),
    /// No usable answer.
    #[error(transparent)]
    Call(#[from] CallError),
}

/// The closed reason of a refusal.
#[derive(serde::Deserialize)]
struct RateRefusal {
    reason: String,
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

    /// `GET path` as JSON with one more header, whose value is a credential: it is marked
    /// sensitive and never in an error (kn-dev spec p9/10 R18's edge call). `403` and `404` are
    /// [`CallError::NotFound`] and [`CallError::Unavailable`] as for any call; the body is never
    /// part of an error.
    pub async fn get_json_with_header<T: DeserializeOwned>(
        &self,
        path: &str,
        name: &'static str,
        value: &str,
    ) -> Result<T, CallError> {
        let url = self
            .base
            .join(path)
            .map_err(|_| CallError::Unavailable(format!("{path}: not a valid path")))?;
        let timeout = self.timeout.get();
        let mut credential = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| CallError::Unavailable(format!("{path}: the {name} header is not a header value")))?;
        credential.set_sensitive(true);
        let call = async {
            let response = self
                .http
                .get(url)
                .header("authorization", format!("Bearer {}", self.token.expose()))
                .header(name, credential)
                .send()
                .await
                .map_err(|e| CallError::Unavailable(format!("{path}: {}", without_url(&e))))?;
            let status = response.status();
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
            // The body may hold a key: a parse error names the path only.
            serde_json::from_slice(&body)
                .map_err(|_| CallError::Unavailable(format!("{path}: the answer does not parse")))
        };
        tokio::time::timeout(timeout, call).await.unwrap_or_else(|_| {
            Err(CallError::Unavailable(format!(
                "{path}: no answer within {} ms",
                timeout.as_millis()
            )))
        })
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
        let timeout = self.timeout.get();
        let deadline = tokio::time::Instant::now() + timeout;
        let out_of_time = || CallError::Unavailable(format!("{path}: no answer within {} ms", timeout.as_millis()));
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
                    // An attempt that cannot finish inside the budget is never started: the
                    // sequence ends on an answer, so no request outlives the call.
                    if tokio::time::Instant::now() + delay >= deadline {
                        return Err(out_of_time());
                    }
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
        tokio::time::timeout_at(deadline, call)
            .await
            .unwrap_or_else(|_| Err(out_of_time()))
    }
}

impl InternalClient {
    /// One rate admission call: `POST path` under its own deadline, reading at most the reply's
    /// bound. No retry: a sequence is spent whatever happened to it.
    async fn rate_post<B: Serialize + Sync, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
        timeout: Duration,
    ) -> Result<Option<T>, RateError> {
        let unavailable = |problem: String| RateError::Call(CallError::Unavailable(format!("{path}: {problem}")));
        let url = self
            .base
            .join(path)
            .map_err(|_| unavailable("not a valid path".into()))?;
        let body = serde_json::to_vec(body).map_err(|e| unavailable(e.to_string()))?;
        let call = async {
            let response = self
                .http
                .post(url)
                .header("authorization", format!("Bearer {}", self.token.expose()))
                .header("content-type", "application/json")
                .body(body)
                .send()
                .await
                .map_err(|e| unavailable(without_url(&e)))?;
            let status = response.status();
            let bytes = response.bytes().await.map_err(|e| unavailable(without_url(&e)))?;
            if bytes.len() > RATE_REPLY_BYTES {
                return Err(unavailable("the reply is too large".into()));
            }
            if status == reqwest::StatusCode::NO_CONTENT {
                return Ok(None);
            }
            if status.is_success() {
                return serde_json::from_slice(&bytes)
                    .map(Some)
                    .map_err(|_| unavailable("the reply breaks its schema".into()));
            }
            match serde_json::from_slice::<RateRefusal>(&bytes) {
                Ok(refusal) => Err(RateError::Refused(refusal.reason)),
                Err(_) => Err(unavailable(format!("answered {status}"))),
            }
        };
        tokio::time::timeout(timeout, call)
            .await
            .unwrap_or_else(|_| Err(unavailable(format!("no answer within {} ms", timeout.as_millis()))))
    }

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

    fn custom_hosts<'a>(
        &'a self,
        after: Option<&'a str>,
        size: u32,
        domain: Option<Uuid>,
    ) -> BoxFuture<'a, Result<CustomHostPage, CallError>> {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("page[size]", &size.to_string());
        if let Some(after) = after {
            query.append_pair("page[after]", after);
        }
        if let Some(domain) = domain {
            query.append_pair("filter[domain]", &domain.to_string());
        }
        let path = format!("/internal/custom-hosts?{}", query.finish());
        Box::pin(async move { self.0.get_json(&path).await })
    }

    fn custom_host_certificate<'a>(
        &'a self,
        host: &'a str,
        edge_call: &'a str,
    ) -> BoxFuture<'a, Result<CertificateDoc, CallError>> {
        Box::pin(async move {
            self.0
                .get_json_with_header(
                    &crate::tls::certificate_path(host),
                    crate::assertion::EDGE_CALL_HEADER,
                    edge_call,
                )
                .await
        })
    }

    fn custom_host_challenge<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<ChallengeDoc, CallError>> {
        Box::pin(async move {
            self.0
                .get_json(&format!(
                    "/internal/custom-hosts/{}/acme-challenge",
                    urlencoding_path(host)
                ))
                .await
        })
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

    fn principal(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Option<Uuid>,
    ) -> BoxFuture<'_, Result<Principal, CallError>> {
        Box::pin(async move {
            let path = match assignment {
                Some(assignment) => format!("/internal/principals/{tenant}/{user}?orgAssignment={assignment}"),
                None => format!("/internal/principals/{tenant}/{user}"),
            };
            self.0.get_json(&path).await
        })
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

    fn rate_context_create<'a>(
        &'a self,
        body: &'a ContextCreate,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<Context, RateError>> {
        Box::pin(async move {
            self.0
                .rate_post(CONTEXTS_PATH, body, timeout)
                .await?
                .ok_or_else(|| RateError::Call(no_rate_client()))
        })
    }

    fn rate_context_renew<'a>(
        &'a self,
        body: &'a ContextRenew,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<Context, RateError>> {
        Box::pin(async move {
            self.0
                .rate_post(RENEW_PATH, body, timeout)
                .await?
                .ok_or_else(|| RateError::Call(no_rate_client()))
        })
    }

    fn rate_close_through<'a>(
        &'a self,
        body: &'a CloseThrough,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<(), RateError>> {
        Box::pin(async move {
            let _: Option<serde_json::Value> = self.0.rate_post(CLOSE_PATH, body, timeout).await?;
            Ok(())
        })
    }

    fn rate_admit<'a>(&'a self, body: &'a Admission, timeout: Duration) -> BoxFuture<'a, Result<Decision, RateError>> {
        Box::pin(async move {
            self.0
                .rate_post(ADMIT_PATH, body, timeout)
                .await?
                .ok_or_else(|| RateError::Call(no_rate_client()))
        })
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
        /// A server that answers every read with `status`, a client of it, and its count of reads.
        async fn counted(status: http::StatusCode) -> (testing::TestServer, CoreClient, Arc<AtomicUsize>) {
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
            (server, core, calls)
        }
        for status in [
            http::StatusCode::UNAUTHORIZED,
            http::StatusCode::FORBIDDEN,
            http::StatusCode::NOT_FOUND,
            http::StatusCode::INTERNAL_SERVER_ERROR,
            http::StatusCode::SERVICE_UNAVAILABLE,
            http::StatusCode::OK,
        ] {
            let (_server, core, calls) = counted(status).await;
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
            // Its own server and counter: the 503 round's budget can end with a retry already sent,
            // and the first server may count that one late.
            let (_server, core, calls) = counted(status).await;
            assert!(core.edge_routes().await.is_err());
            assert_eq!(
                calls.load(Ordering::SeqCst),
                1,
                "ordinary internal reads do not gain retry behavior"
            );
        }
    }
}
