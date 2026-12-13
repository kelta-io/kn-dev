//! kn-edge's two certificate reads (kn-dev spec p9/10 R17, R18; kn-protocol
//! `openapi/internal/custom-hosts.yaml`), plain JSON, `Cache-Control: no-store`, behind
//! `KN_INTERNAL_TOKEN`. Each reads only platform tables, in one labelled `PlatformTx` (`custom-host
//! registry`).
//!
//! - `GET /internal/custom-hosts/{host}/acme-challenge`: the digest of the host's open
//!   `tls-alpn-01` challenge of its current generation, else `404`. Core tells the CA the
//!   challenge is ready only after this read answers it (`Certificates::order`).
//! - `GET /internal/custom-hosts/{host}/certificate`: also needs kn-edge's `Kn-System-Call`
//!   (`AssertionKeys::verify_edge_call`, interfaces §3): the token alone, or any other service's
//!   system call, is `403`. Each read is audited `domain-certificate.key-read` (host,
//!   generation, `jti`) in the holder's tenant log, in the read's transaction. The body is
//!   never logged: no `tracing` call here names it, and the key lives in a `Secret` until it is
//!   serialized into the answer.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_authz::error::ApiError;
use core_tenancy::domains::acme::cert;
use core_tenancy::domains::claim;
use kn_audit::details::DomainCertificateKeyRead;
use kn_audit::{Actor as AuditActor, AuditEvent, Target};
use kn_db::TenantId;
use kn_service::Routes;
use kn_service::is_internal_caller;
use serde_json::json;

use super::{Certificates, store};

/// R17.
pub const CHALLENGE_PATH: &str = "/internal/custom-hosts/{host}/acme-challenge";
/// R18.
pub const CERTIFICATE_PATH: &str = "/internal/custom-hosts/{host}/certificate";

/// Adds both routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Certificates: axum::extract::FromRef<S>,
{
    routes.get(CHALLENGE_PATH, challenge).get(CERTIFICATE_PATH, certificate)
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn plain(status: StatusCode, body: serde_json::Value) -> Response {
    no_store((status, axum::Json(body)).into_response())
}

fn bare(status: StatusCode) -> Response {
    no_store(status.into_response())
}

/// `GET /internal/custom-hosts/{host}/acme-challenge` (R17).
async fn challenge(
    State(state): State<Certificates>,
    headers: HeaderMap,
    Path(host): Path<String>,
) -> Result<Response, ApiError> {
    if !is_internal_caller(&headers, &state.inner.token) {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let host = host.to_ascii_lowercase();
    let mut tx = state.inner.db.begin_platform(claim::REGISTRY).await?;
    let open = store::open_challenge(&mut tx, &host).await?;
    tx.commit().await?;
    Ok(match open {
        Some((generation, digest)) => plain(
            StatusCode::OK,
            json!({ "host": host, "generation": generation, "digest": digest }),
        ),
        None => bare(StatusCode::NOT_FOUND),
    })
}

/// `GET /internal/custom-hosts/{host}/certificate` (R18).
async fn certificate(
    State(state): State<Certificates>,
    headers: HeaderMap,
    Path(host): Path<String>,
) -> Result<Response, ApiError> {
    if !is_internal_caller(&headers, &state.inner.token) {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let Some(keys) = &state.inner.edge else {
        return Ok(bare(StatusCode::FORBIDDEN));
    };
    // `htu` is the request's own path, as kn-edge signed it.
    let path = format!("/internal/custom-hosts/{host}/certificate");
    let now = jiff::Timestamp::now().as_second();
    let Ok(call) = keys.verify_edge_call(&headers, &path, now) else {
        return Ok(bare(StatusCode::FORBIDDEN));
    };
    let host = host.to_ascii_lowercase();
    let mut tx = state.inner.db.begin_platform(claim::REGISTRY).await?;
    let Some(issued) = store::issued(&mut tx, &host).await? else {
        tx.commit().await?;
        return Ok(bare(StatusCode::NOT_FOUND));
    };
    let Some(Ok(pkcs8)) = store::open_key(&mut tx, &state.inner.keys, issued.key).await? else {
        tx.commit().await?;
        return Err(ApiError::internal(&"the certificate's key did not open"));
    };
    let Some(queue) = state.inner.emitter.audit() else {
        return Err(ApiError::internal(&"the key read needs the audit queue"));
    };
    let tenant = TenantId::from_uuid(issued.tenant_id).map_err(|e| ApiError::internal(&e))?;
    let event = AuditEvent::builder("domain-certificate.key-read")
        .actor(AuditActor::system())
        .target(Some(Target::new(
            crate::domains::TARGET,
            issued.domain_id.to_string(),
            Some(host.clone()),
        )))
        .details(&DomainCertificateKeyRead {
            host: host.clone(),
            generation: issued.generation,
            jti: call.jti,
        })
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    let receipt = kn_audit::enqueue_for(queue, &mut tx, tenant, event)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state
        .inner
        .emitter
        .outbox()
        .commit_platform(tx, vec![receipt])
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let key_pem = cert::key_pem(&pkcs8).map_err(|e| ApiError::internal(&e))?;
    let not_after = jiff::Timestamp::from_microsecond(issued.not_after_us)
        .map(|t| t.to_string())
        .unwrap_or_default();
    Ok(plain(
        StatusCode::OK,
        json!({
            "host": host,
            "generation": issued.generation,
            "chainPem": issued.chain_pem,
            "keyPem": key_pem.expose(),
            "notAfter": not_after,
        }),
    ))
}
