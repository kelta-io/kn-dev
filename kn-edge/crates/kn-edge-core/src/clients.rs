//! The edge's internal calls (spec p1/10 → Internal calls): core's tenants, route table, route
//! policies, principals, personal access tokens (kn-dev spec p2/01) and quota usage (spec p2/06),
//! and kn-identity's JWKS. Every call sends `KN_INTERNAL_TOKEN` and is
//! bounded by `edge.internal-call.timeout-ms`, read for each call (rule 8).

use std::time::Duration;

use futures::future::BoxFuture;
use kn_config::{Live, Secret};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;
use uuid::Uuid;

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
        let url = self
            .base
            .join(path)
            .map_err(|_| CallError::Unavailable(format!("{path}: not a valid path")))?;
        let call = async {
            let response = self
                .http
                .get(url)
                .header("authorization", format!("Bearer {}", self.token.expose()))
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
            serde_json::from_slice(&body).map_err(|e| CallError::Unavailable(format!("{path}: {e}")))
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
            let status = response.status();
            if status == reqwest::StatusCode::NOT_FOUND {
                return Err(CallError::NotFound);
            }
            if !status.is_success() {
                return Err(CallError::Unavailable(format!("{path} answered {status}")));
            }
            Ok(())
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
pub struct CoreClient(InternalClient);

impl CoreClient {
    /// A client of core at `base`.
    pub fn new(base: &UpstreamUrl, token: Secret<String>, timeout: Live<Duration>) -> Self {
        Self(InternalClient::new(base, token, timeout))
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
                .get_json(&format!(
                    "/internal/tenants/{tenant}/edge-route-policies?minGeneration={minimum}"
                ))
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
        );
        assert_eq!(core.tenant(Uuid::now_v7()).await.unwrap_err(), CallError::NotFound);
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [format!("Bearer {}", testing::INTERNAL_TOKEN)]
        );
    }

    #[tokio::test]
    async fn every_call_has_a_timeout() {
        let silent = testing::silent_listener().await;
        let core = CoreClient::new(
            &silent.upstream(),
            Secret::new(testing::INTERNAL_TOKEN.into()),
            Live::fixed(Duration::from_millis(200)),
        );
        let started = std::time::Instant::now();
        let error = core.edge_routes().await.unwrap_err();
        assert!(matches!(error, CallError::Unavailable(ref m) if m.contains("no answer within 200 ms")));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!error.to_string().contains(testing::INTERNAL_TOKEN));
    }
}
