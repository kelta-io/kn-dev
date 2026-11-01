//! What every handler shares: the state, the tenant from the edge's assertion (Topology 3),
//! CORS, and the JSON answers.

use std::sync::Arc;

use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use kn_db::{Db, TenantId, TenantScope};
use kn_service::assertion::{Assertion, Verifier};
use serde_json::{Value, json};

use crate::config::IssuerBase;
use crate::core_client::{CoreApi, TenantDoc};
use crate::keys::SigningKeys;
use crate::pages::Pages;
use crate::password::Hasher;
use crate::registry::Tenants;
use crate::settings::IdentitySettings;
use crate::store::kv::KvStore;
use crate::util::Clock;

/// Everything a handler reads. Built once in [`crate::service`].
pub struct Identity {
    /// `KELTA_AUTH_ISSUER_URI`.
    pub issuer: IssuerBase,
    /// `JWK_SET`.
    pub keys: Arc<SigningKeys>,
    /// `KN_IDENTITY_HASH_KEY`.
    pub hash_key: Secret<Vec<u8>>,
    /// `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`.
    pub direct_login_allowed: bool,
    /// `KN_INTERNAL_TOKEN`.
    pub internal_token: Secret<String>,
    /// The `identity.*` settings.
    pub settings: IdentitySettings,
    /// The tenant registry.
    pub tenants: Tenants,
    /// Core's internal API.
    pub core: Arc<dyn CoreApi>,
    /// The KV buckets.
    pub kv: KvStore,
    /// The pool.
    pub db: Db,
    /// The hashing pool.
    pub hasher: Hasher,
    /// The `Kn-Assertion` verifier (audience [`crate::AUDIENCE`]).
    pub verifier: Verifier,
    /// The clock of expiries.
    pub clock: Arc<dyn Clock>,
    /// The page templates.
    pub pages: Pages,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("issuer", &self.issuer.as_str())
            .finish_non_exhaustive()
    }
}

/// The handlers' state.
pub type AppState = Arc<Identity>;

/// A request's tenant, from the assertion and the URL.
#[derive(Clone, Debug)]
pub struct TenantCtx {
    /// The registry's entry.
    pub tenant: TenantDoc,
    /// The verified assertion.
    pub assertion: Assertion,
    /// The tenant issuer `I`.
    pub issuer: String,
    /// The path of `I`.
    pub issuer_path: String,
}

impl TenantCtx {
    /// The tenant id.
    pub fn id(&self) -> uuid::Uuid {
        self.tenant.id
    }

    /// The typed tenant id.
    pub fn tenant_id(&self) -> Option<TenantId> {
        TenantId::from_uuid(self.tenant.id).ok()
    }

    /// The scope of the tenant's transactions.
    pub fn scope(&self) -> Option<TenantScope> {
        self.tenant_id().map(crate::store::scope)
    }

    /// `I` + `suffix`.
    pub fn url(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.issuer)
    }

    /// The path of `I` + `suffix`.
    pub fn path(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.issuer_path)
    }
}

/// Why [`resolve`] refused a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A missing or invalid assertion, or a `tid` that is not the URL's tenant: `401`, no body.
    Unauthorized,
    /// An unknown or non-routable slug: `404`, no body.
    NotFound,
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        match self {
            Self::Unauthorized => StatusCode::UNAUTHORIZED.into_response(),
            Self::NotFound => StatusCode::NOT_FOUND.into_response(),
        }
    }
}

/// The tenant of a request to `/{slug}/…` (Topology 3): the assertion must verify (audience
/// `kn-identity`, method and target), the slug must name a routable tenant (else `404`), and the
/// assertion's `tid` must be that tenant (else `401`, logged). Nothing else names the tenant.
pub fn resolve(
    state: &Identity,
    headers: &HeaderMap,
    method: &Method,
    uri: &Uri,
    slug: &str,
) -> Result<TenantCtx, Refusal> {
    let assertion = match state.verifier.verify(headers, method, uri) {
        Ok(assertion) => assertion,
        Err(error) => {
            tracing::info!(target: "security", action = "assertion.refused", reason = %error, "assertion refused");
            return Err(Refusal::Unauthorized);
        }
    };
    let Some(tenant) = state.tenants.by_slug(slug).filter(TenantDoc::is_routable) else {
        return Err(Refusal::NotFound);
    };
    if assertion.tenant != tenant.id {
        tracing::info!(
            target: "security",
            action = "assertion.refused",
            reason = "tid differs from the URL's tenant",
            "assertion refused"
        );
        return Err(Refusal::Unauthorized);
    }
    let issuer = state.issuer.tenant_issuer(&tenant.slug);
    let issuer_path = format!("{}/{}", state.issuer.path(), tenant.slug);
    Ok(TenantCtx {
        tenant,
        assertion,
        issuer,
        issuer_path,
    })
}

/// CORS (R24): a listed `Origin` gets `Access-Control-Allow-Origin` and `Vary: Origin`
/// (`Access-Control-Allow-Credentials: true` only where `credentials`); any other origin gets no
/// CORS header at all.
pub fn cors(request: &HeaderMap, allowed: &[String], credentials: bool, response: &mut Response) {
    let Some(origin) = request.get(header::ORIGIN).and_then(|o| o.to_str().ok()) else {
        return;
    };
    if !allowed.iter().any(|a| a == origin) {
        return;
    }
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(origin) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
        if credentials {
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
                HeaderValue::from_static("true"),
            );
        }
    }
}

/// A JSON answer with `Cache-Control: no-store` (and `Pragma: no-cache`).
pub fn json_no_store(status: StatusCode, body: &Value) -> Response {
    let mut response = (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// An RFC 6749 error.
pub fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    json_no_store(status, &json!({ "error": error, "error_description": description }))
}

/// `503` `{"error":"temporarily_unavailable"}` with `Retry-After`.
pub fn temporarily_unavailable() -> Response {
    let mut response = json_no_store(
        StatusCode::SERVICE_UNAVAILABLE,
        &json!({ "error": "temporarily_unavailable" }),
    );
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response
}

/// A `302` to `location`.
pub fn found(location: &str) -> Response {
    redirect(StatusCode::FOUND, location)
}

/// A redirect with `status` to `location` (a `400` page when it is not a header value).
pub fn redirect(status: StatusCode, location: &str) -> Response {
    match HeaderValue::from_str(location) {
        Ok(value) => {
            let mut response = status.into_response();
            response.headers_mut().insert(header::LOCATION, value);
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// Adds a `Set-Cookie`.
pub fn set_cookie(response: &mut Response, cookie: &str) {
    if let Ok(value) = HeaderValue::from_str(cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
}

/// The pairs of a query or form body, in order.
pub fn pairs(text: &str) -> Vec<(String, String)> {
    form_urlencoded::parse(text.as_bytes()).into_owned().collect()
}

/// A parameter that appears more than once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repeated;

/// The one value of `name`: `Ok(None)` when absent, `Err` when repeated.
pub fn single<'a>(pairs: &'a [(String, String)], name: &str) -> Result<Option<&'a str>, Repeated> {
    let mut values = pairs.iter().filter(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let first = values.next();
    if values.next().is_some() {
        Err(Repeated)
    } else {
        Ok(first)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_service::assertion::testing::TestSigner;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::testing::{Harness, harness, lazy_db};

    const PATH: &str = "/acme/oauth2/jwks";

    fn headers_with(assertion: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("kn-assertion", assertion.parse().unwrap());
        headers
    }

    fn run(h: &Harness, headers: &HeaderMap, slug: &str, path: &str) -> Result<TenantCtx, Refusal> {
        resolve(&h.state, headers, &Method::GET, &path.parse().unwrap(), slug)
    }

    /// C22: a missing, expired, wrong-audience or unknown-key assertion is `401`.
    #[tokio::test]
    async fn missing_expired_wrong_audience_or_unknown_key_is_401() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        assert!(run(&h, &headers_with(&h.assertion(tenant, None, "GET", PATH)), "acme", PATH).is_ok());
        assert_eq!(
            run(&h, &HeaderMap::new(), "acme", PATH).unwrap_err(),
            Refusal::Unauthorized
        );
        let core_audience = h.signer.for_request("kn-core", tenant, None, "GET", PATH);
        assert_eq!(
            run(&h, &headers_with(&core_audience), "acme", PATH).unwrap_err(),
            Refusal::Unauthorized
        );
        let stranger = TestSigner::new().for_request(crate::AUDIENCE, tenant, None, "GET", PATH);
        assert_eq!(
            run(&h, &headers_with(&stranger), "acme", PATH).unwrap_err(),
            Refusal::Unauthorized
        );
        let now = jiff::Timestamp::now().as_second();
        let expired = h.signer.sign_claims(&json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now - 600, "exp": now - 570,
            "tid": tenant.to_string(), "htm": "GET", "htu": PATH,
        }));
        assert_eq!(
            run(&h, &headers_with(&expired), "acme", PATH).unwrap_err(),
            Refusal::Unauthorized
        );
        let other_target = h.assertion(tenant, None, "GET", "/acme/oauth2/authorize");
        assert_eq!(
            run(&h, &headers_with(&other_target), "acme", PATH).unwrap_err(),
            Refusal::Unauthorized
        );
    }

    /// C2, C22: the tenant comes only from the assertion and the URL; a `tid` of another tenant
    /// is `401`, and identity headers change nothing.
    #[tokio::test]
    async fn tenant_comes_only_from_the_assertion() {
        let h = harness(lazy_db()).await;
        let acme = h.tenant("acme").await;
        let beta = h.tenant("beta").await;
        let beta_on_acme = h.assertion(beta, None, "GET", PATH);
        assert_eq!(
            run(&h, &headers_with(&beta_on_acme), "acme", PATH).unwrap_err(),
            Refusal::Unauthorized
        );
        let mut headers = headers_with(&h.assertion(acme, None, "GET", PATH));
        for (name, value) in [
            ("x-tenant-id", beta.to_string()),
            ("x-tenant-slug", "beta".to_owned()),
            ("x-user-id", Uuid::now_v7().to_string()),
            ("x-forwarded-host", "beta.example.test".to_owned()),
        ] {
            headers.insert(axum::http::HeaderName::from_static(name), value.parse().unwrap());
        }
        let ctx = run(&h, &headers, "acme", PATH).unwrap();
        assert_eq!(ctx.id(), acme);
        assert_eq!(ctx.issuer, "https://auth.example.test/acme");
        assert_eq!(ctx.assertion.subject, None);
    }

    /// C22: an unknown or non-routable slug is `404`.
    #[tokio::test]
    async fn unknown_or_unroutable_slug_is_404() {
        let h = harness(lazy_db()).await;
        let acme = h.tenant("acme").await;
        let path = "/nobody/oauth2/jwks";
        assert_eq!(
            run(&h, &headers_with(&h.assertion(acme, None, "GET", path)), "nobody", path).unwrap_err(),
            Refusal::NotFound
        );
        h.core.set_status(acme, "SUSPENDED");
        h.state
            .tenants
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
        assert_eq!(
            run(&h, &headers_with(&h.assertion(acme, None, "GET", PATH)), "acme", PATH).unwrap_err(),
            Refusal::NotFound
        );
    }

    #[test]
    fn single_refuses_repeats() {
        let pairs = pairs("a=1&b=2&a=3");
        assert_eq!(single(&pairs, "a"), Err(Repeated));
        assert_eq!(single(&pairs, "b"), Ok(Some("2")));
        assert_eq!(single(&pairs, "c"), Ok(None));
    }

    /// R24, ASVS 5.0 V3.4.2: only a listed origin gets CORS headers, never `*`.
    #[test]
    fn cors_answers_only_listed_origins() {
        let allowed = vec!["https://app.example.test".to_owned()];
        let answer = |origin: Option<&str>, credentials: bool| {
            let mut request = HeaderMap::new();
            if let Some(origin) = origin {
                request.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
            }
            let mut response = StatusCode::OK.into_response();
            cors(&request, &allowed, credentials, &mut response);
            response.headers().clone()
        };
        let listed = answer(Some("https://app.example.test"), true);
        assert_eq!(listed[header::ACCESS_CONTROL_ALLOW_ORIGIN], "https://app.example.test");
        assert_eq!(listed[header::ACCESS_CONTROL_ALLOW_CREDENTIALS], "true");
        assert_eq!(listed[header::VARY], "Origin");
        let without_credentials = answer(Some("https://app.example.test"), false);
        assert!(!without_credentials.contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS));
        for origin in [Some("https://evil.example.test"), Some("null"), Some("*"), None] {
            let headers = answer(origin, true);
            assert!(
                !headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                    && !headers.contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS),
                "{origin:?}"
            );
        }
    }
}
