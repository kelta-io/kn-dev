//! What every handler shares: the state, the tenant from the edge's assertion (Topology 3),
//! CORS, and the JSON answers.

use std::sync::Arc;

use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use kn_db::{Db, TenantId, TenantScope};
use kn_jsonapi::{Document, ErrorMeta, ErrorObject, Resource, Source};
use kn_service::RequestId;
use kn_service::assertion::{Assertion, Verifier};
use serde_json::{Map, Value, json};

use crate::config::IssuerBase;
use crate::core_client::{CoreApi, TenantDoc};
use crate::keys::SigningKeys;
use crate::pages::Pages;
use crate::password::Hasher;
use kn_outbox::Outbox;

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
    /// The custom-host registry (kn-dev spec p9/10 R19).
    pub hosts: crate::hosts::Hosts,
    /// Every tenant's connected apps (kn-dev spec p5/08 C9).
    pub connected_apps: crate::connected_apps::ConnectedApps,
    /// Core's internal API.
    pub core: Arc<dyn CoreApi>,
    /// Core's `principal-grant` keys, which verify the service-token grant request (kn-dev spec
    /// p4/02 C20 (4)).
    pub core_keys: Arc<crate::core_keys::CoreKeys>,
    /// The verifier of core's native job calls (kn-dev spec p5/08 C24).
    pub job_calls: Arc<crate::retention::JobCalls>,
    /// Dedicated HKDF-derived AEAD key; never the raw bootstrap master key.
    pub delivery_key: crate::delivery::crypto::Key,
    /// The TOTP seeds' key ring (kn-dev spec p5/05 C5): current and previous encryption keys,
    /// HKDF-derived; never the raw master keys.
    pub seed_keys: crate::mfa::seal::SeedKeys,
    /// Notify's authenticated private intake, called only outside SQL/locks.
    pub notify: crate::delivery::notify::Client,
    /// The KV buckets.
    pub kv: KvStore,
    /// The pool.
    pub db: Db,
    /// kn-identity's own outbox (schema `identity`): the revocation markers (spec p1/09b).
    pub outbox: Outbox,
    /// kn-identity's audit queue (schema `identity_audit_queue`) and its capacity view (spec p2/11).
    pub audit: kn_audit::AuditQueue,
    /// Pre-authentication admission (spec p2/11).
    pub admission: Arc<dyn crate::audit::admission::PreAuthAdmission>,
    /// The detached attempts and their outcome writes, joined at shutdown.
    pub attempts: tokio_util::task::TaskTracker,
    /// Core's portal-signup routes (kn-dev spec p5/11 → Core's signup route, Activation, Cleanup).
    pub signups: Arc<dyn crate::headless::core::SignupCore>,
    /// The signup work in flight on this replica, bounded by
    /// `identity.portal-signup.max-concurrent` (kn-dev spec p5/11 → Self-signup, step 4).
    pub signup_work: Arc<std::sync::atomic::AtomicUsize>,
    /// The hashing pool.
    pub hasher: Hasher,
    /// The `Kn-Assertion` verifier (audience [`crate::AUDIENCE`]).
    pub verifier: Verifier,
    /// The clock of expiries.
    pub clock: Arc<dyn Clock>,
    /// The page templates.
    pub pages: Pages,
    /// The throttle of failed sign-in data reads' log lines (kn-dev spec p5/02 C7).
    pub sign_in_log: crate::pages::read::Throttle,
    /// The federation client and the providers' key cache (kn-dev spec p5/06).
    pub federation: Arc<crate::federation::Client>,
    /// The URL clients' document fetcher and cache (kn-dev spec p8/07 C8).
    pub client_documents: Arc<crate::clients::url::Documents>,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("issuer", &self.issuer.as_str())
            .finish_non_exhaustive()
    }
}

impl Identity {
    /// The client `client_id` at `tenant`'s issuer (kn-dev spec p5/08 C9): `identity.clients`
    /// first, then the tenant's active connected apps.
    pub fn client(&self, tenant: uuid::Uuid, client_id: &str) -> Option<crate::clients::Client> {
        self.settings
            .platform()
            .client(client_id)
            .or_else(|| self.connected_apps.client(tenant, client_id))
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
    /// The custom host the request came through (kn-dev spec p9/10 R28): the edge's
    /// `X-Forwarded-Host` when it names an `ACTIVE` custom host of this tenant, else `None`. It
    /// only places the refresh cookie on that host; it never changes the issuer (C7).
    pub custom_host: Option<String>,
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
    // Kn-dev spec p9/10 R28: the edge always replaces `X-Forwarded-Host` (p1/10 → Forwarding).
    let custom_host = forwarded_host(headers)
        .and_then(|host| state.hosts.of_tenant(tenant.id, host))
        .map(|entry| entry.host);
    Ok(TenantCtx {
        tenant,
        assertion,
        issuer,
        issuer_path,
        custom_host,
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

/// The edge's `X-Forwarded-Host`, sent once.
fn forwarded_host(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all("x-forwarded-host").iter();
    match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok().filter(|v| !v.is_empty()),
        _ => None,
    }
}

/// Whether the request came to this computer's own address (kn-dev spec ops/dev-quickstart C2): the
/// issuer's host is a loopback host, and the edge's `X-Forwarded-Host` is that same host and port. So
/// a page that points its own name at `127.0.0.1` (DNS rebinding) is not there.
pub fn at_loopback_issuer(issuer: &IssuerBase, headers: &HeaderMap) -> bool {
    issuer.is_loopback() && forwarded_host(headers).is_some_and(|host| issuer.is_own_host(host))
}

/// The origins `tenant`'s CORS answers allow (kn-dev spec p9/10 R28): `identity.cors.allowed-origins`
/// and `https://<host>` of each `ACTIVE` custom host the tenant holds, never another tenant's.
pub fn tenant_origins(state: &Identity, tenant: uuid::Uuid) -> Vec<String> {
    let mut origins = state.settings.platform().cors_origins();
    origins.extend(state.hosts.origins_of(tenant));
    origins
}

/// CORS of a route a portal app calls (kn-dev spec p5/11 → CORS): an origin listed in
/// `identity.cors.allowed-origins` keeps [`cors`]'s answer (with `credentials` where the path
/// has them), also when it is a portal app's origin as well; the origin of a redirect URI of one
/// of `tenant`'s active portal apps gets `Access-Control-Allow-Origin` and **never**
/// `Access-Control-Allow-Credentials`, since a portal app keeps its refresh token in the body.
/// Credentials are decided per origin, not per path (review finding 12).
pub fn portal_cors(
    state: &Identity,
    tenant: uuid::Uuid,
    request: &HeaderMap,
    credentials: bool,
    response: &mut Response,
) {
    let Some(origin) = request.get(header::ORIGIN).and_then(|o| o.to_str().ok()) else {
        return;
    };
    let platform = state.settings.platform().cors_origins();
    if platform.iter().any(|allowed| allowed == origin) {
        cors(request, &platform, credentials, response);
    } else if state.hosts.is_origin_of(tenant, origin) {
        // Kn-dev spec p9/10 R28: a custom host of this tenant is an origin as a listed one is.
        cors(request, &[origin.to_owned()], credentials, response);
    } else if state.connected_apps.is_app_origin(tenant, origin) {
        cors(request, &[origin.to_owned()], false, response);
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

/// The media type of kn-identity's JSON:API answers (kn-jsonapi's).
pub const JSON_API: &str = kn_jsonapi::MEDIA_TYPE;

/// The detail of a body that is not JSON.
pub const NOT_JSON: &str = "Request body is missing or could not be parsed as JSON";
/// The detail of a body that is not a document with a `data` object.
pub const NOT_OBJECT: &str = "Request body must be a JSON object";
/// The detail of a missing member.
pub const REQUIRED: &str = "Field is required";
/// The title of a field error.
pub const VALIDATION: &str = "Validation Error";

/// A field error (`required`, `type`, `VALIDATION_FAILED`, …) at `pointer`, titled
/// `Validation Error`.
pub fn field_error(code: &str, detail: impl Into<String>, pointer: &str) -> ErrorObject {
    ErrorObject::new(StatusCode::BAD_REQUEST, code, detail)
        .with_title(VALIDATION)
        .with_source(Source::Pointer(pointer.to_owned()))
}

/// `400` `INVALID_PAYLOAD` with `detail`.
pub fn invalid_payload(detail: &str) -> ErrorObject {
    ErrorObject::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail)
}

/// The attributes of a create body `{"data": {"type": <kind>, "attributes": {…}}}` (spec p2/40
/// rule 6), checked before any field: a body that is not JSON, or not an object with a `data`
/// object (with `attributes`, when present, an object), is `400` `INVALID_PAYLOAD`; a missing or
/// non-string `data.type` is `400` `required` at `/data/type`; another type is `409`
/// `TYPE_CONFLICT` at `/data/type`; any `data.id` is `403` `CLIENT_ID_UNSUPPORTED` at `/data/id`
/// (no route takes client-generated ids). Absent or `null` attributes are an empty map.
// An error object is the refusal path's value, built once per refused request (as in
// kn-jsonapi); boxing it would only move the allocation.
#[allow(clippy::result_large_err)]
pub fn create_attributes(body: &str, kind: &str) -> Result<Map<String, Value>, ErrorObject> {
    let value: Value = serde_json::from_str(body).map_err(|_| invalid_payload(NOT_JSON))?;
    let Value::Object(mut document) = value else {
        return Err(invalid_payload(NOT_OBJECT));
    };
    let Some(Value::Object(mut data)) = document.remove("data") else {
        return Err(invalid_payload(NOT_OBJECT));
    };
    match data.get("type") {
        Some(Value::String(sent)) if sent == kind => {}
        Some(Value::String(sent)) => {
            return Err(ErrorObject::new(
                StatusCode::CONFLICT,
                "TYPE_CONFLICT",
                format!("Resource type '{sent}' does not match '{kind}'"),
            )
            .with_source(Source::Pointer("/data/type".into())));
        }
        _ => return Err(field_error("required", REQUIRED, "/data/type")),
    }
    if data.contains_key("id") {
        return Err(ErrorObject::new(
            StatusCode::FORBIDDEN,
            "CLIENT_ID_UNSUPPORTED",
            "Client-generated ids are not supported",
        )
        .with_source(Source::Pointer("/data/id".into())));
    }
    match data.remove("attributes") {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(attributes)) => Ok(attributes),
        Some(_) => Err(invalid_payload(NOT_OBJECT)),
    }
}

/// The shared edge limit, using the URL tenant's effective settings when readable.
pub fn body_limit(state: &AppState) -> kn_service::BodyLimit {
    let state = state.clone();
    kn_service::BodyLimit::per_request(move |parts| {
        let tenant = parts
            .uri
            .path()
            .strip_prefix('/')
            .and_then(|path| path.split('/').next())
            .and_then(|slug| state.tenants.by_slug(slug))
            .and_then(|tenant| TenantId::from_uuid(tenant.id).ok());
        let settings = state.settings.clone();
        async move {
            if let Some(tenant) = tenant
                && let Ok(values) = settings.tenant(tenant).await
            {
                return values.max_body_bytes();
            }
            settings.platform().max_body_bytes()
        }
    })
}

/// The service-wide 413 is JSON:API even for OAuth and HTML routes, before route dispatch.
pub fn payload_too_large(
    state: &Identity,
    too_large: kn_service::PayloadTooLarge,
    request_id: RequestId,
    uri: &Uri,
) -> Response {
    let path = uri.path();
    let path = path
        .strip_prefix('/')
        .and_then(|rest| rest.split_once('/'))
        .and_then(|(slug, rest)| state.tenants.by_slug(slug).map(|_| format!("/{rest}")))
        .unwrap_or_else(|| path.to_owned());
    let mut response = api_error(
        &request_id,
        &path,
        ErrorObject::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
            format!("The request body is larger than {} bytes", too_large.max_bytes),
        )
        .with_title("Payload Too Large"),
    );
    response
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}

/// A JSON:API error document with `status`, through kn-jsonapi's one renderer: every error
/// carries `meta.requestId`, and one without a `source` also `meta.path`. The answer is
/// `no-store`; kn-service's request-id layer sends `X-Request-Id`.
pub fn api_errors(status: StatusCode, request_id: &RequestId, path: &str, errors: &[ErrorObject]) -> Response {
    let meta = ErrorMeta {
        request_id: Some(request_id.as_str()),
        path: Some(path),
    };
    no_store(kn_jsonapi::errors(status, errors, &meta).into_response())
}

/// [`api_errors`] with one error, at its own status.
pub fn api_error(request_id: &RequestId, path: &str, error: ErrorObject) -> Response {
    api_errors(error.status(), request_id, path, &[error])
}

/// A `201` with the resource document of `resource` and `no-store`. No `Location` and no
/// `links`: kn-identity's resources have no read URL (spec p2/40 A22, A23).
pub fn api_created(request_id: &RequestId, path: &str, resource: Resource) -> Response {
    match resource.build() {
        Ok(data) => no_store(Document::resource(data).render(StatusCode::CREATED).into_response()),
        Err(error) => {
            tracing::error!(%error, "a created resource breaks the JSON:API rules");
            api_error(
                request_id,
                path,
                ErrorObject::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "Internal error"),
            )
        }
    }
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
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

/// Takes every value of `name` out of `pairs`, straight into a [`Secret`] (spec p1/09b, review
/// finding 6): `Ok(None)` when absent, `Err` when repeated. The values leave the parsed form, so
/// no plain `String` of a token outlives parsing and a later lookup of the form cannot reach it.
pub fn take_secret(pairs: &mut Vec<(String, String)>, name: &str) -> Result<Option<Secret<String>>, Repeated> {
    let mut taken: Vec<Secret<String>> = pairs
        .extract_if(.., |(key, _)| key == name)
        .map(|(_, value)| Secret::new(value))
        .collect();
    match taken.len() {
        0 | 1 => Ok(taken.pop()),
        _ => Err(Repeated),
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

    #[tokio::test]
    async fn oauth_and_page_bodies_use_the_live_limit_and_jsonapi_413() {
        let h = crate::testing::harness_with(
            crate::testing::lazy_db(),
            vec![(crate::settings::MAX_BODY_BYTES, json!(128))],
            false,
        )
        .await;
        let tenant = h.tenant("acme").await;
        h.layers.set_tenant(
            TenantId::from_uuid(tenant).unwrap(),
            kn_settings::TenantLayer {
                tenant_id: tenant,
                edition: None,
                values: vec![kn_settings::TenantValue {
                    scope: kn_settings::Scope::Tenant,
                    profile_id: None,
                    org_node_id: None,
                    key: crate::settings::MAX_BODY_BYTES.to_owned(),
                    value: json!(64),
                }],
            },
        );
        let other = h.tenant("other").await;
        let served = crate::testing::Served::start(h.state.clone()).await;
        for path in ["/acme/oauth2/token", "/acme/login", "/acme/claim"] {
            let (status, headers, body) = h
                .call(
                    &served,
                    tenant,
                    "POST",
                    path,
                    Some(("application/x-www-form-urlencoded", "x".repeat(65))),
                )
                .await;
            assert_eq!(status, 413, "{path}: {body}");
            assert_eq!(headers[header::CONTENT_TYPE], JSON_API);
            assert_eq!(headers[header::CACHE_CONTROL], "no-store");
            assert_eq!(headers[header::CONNECTION], "close");
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["errors"][0]["code"], "PAYLOAD_TOO_LARGE");
            assert_eq!(body["errors"][0]["meta"]["path"], path.strip_prefix("/acme").unwrap());
            assert!(body["errors"][0]["meta"]["requestId"].is_string());
        }
        let (status, _, _) = h
            .call(
                &served,
                other,
                "POST",
                "/other/oauth2/token",
                Some(("application/x-www-form-urlencoded", "x".repeat(65))),
            )
            .await;
        assert_ne!(status, 413, "another tenant inherits the larger platform limit");
        served.stop().await;
    }

    /// The error document through kn-jsonapi (spec p2/40 rule 7): `jsonapi`, `meta.requestId`
    /// on every error, `meta.path` on one without `source`; `application/vnd.api+json`,
    /// `no-store`.
    #[tokio::test]
    async fn api_errors_follow_the_envelope() {
        let id = RequestId::parse("req-1").unwrap();
        let response = api_errors(
            StatusCode::BAD_REQUEST,
            &id,
            "/acme/auth/password/change",
            &[
                invalid_payload(NOT_OBJECT),
                field_error("required", REQUIRED, "/data/attributes/newPassword"),
            ],
        );
        assert_eq!(response.headers()[header::CONTENT_TYPE], JSON_API);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            json!({"jsonapi": {"version": "1.1"}, "errors": [
                {"status": "400", "code": "INVALID_PAYLOAD", "title": "Bad Request",
                 "detail": "Request body must be a JSON object",
                 "meta": {"requestId": "req-1", "path": "/acme/auth/password/change"}},
                {"status": "400", "code": "required", "title": "Validation Error",
                 "detail": "Field is required", "source": {"pointer": "/data/attributes/newPassword"},
                 "meta": {"requestId": "req-1"}},
            ]})
        );
        assert!(kn_jsonapi::check::document(&body).is_empty(), "{body}");
    }

    /// Spec p2/40 A22, A23: a created resource is `201` with its document, `no-store`, no
    /// `Location` and no `links`.
    #[tokio::test]
    async fn created_has_no_location() {
        let id = RequestId::parse("req-2").unwrap();
        let response = api_created(
            &id,
            "/acme/claim-links",
            Resource::new("claim-links", "0190").attribute("userId", "u"),
        );
        assert_eq!(response.status(), StatusCode::CREATED);
        assert_eq!(response.headers()[header::CONTENT_TYPE], JSON_API);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(!response.headers().contains_key(header::LOCATION));
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            json!({"jsonapi": {"version": "1.1"},
                   "data": {"type": "claim-links", "id": "0190", "attributes": {"userId": "u"}}})
        );
    }

    /// Spec p2/40 rule 6: the document checks of a create body, in order.
    #[test]
    fn create_body_checks() {
        let codes = |body: &str| {
            let e = create_attributes(body, "things").unwrap_err();
            (e.status().as_u16(), e.code().to_owned(), e.source().cloned())
        };
        let at = |p: &str| Some(Source::Pointer(p.to_owned()));
        assert_eq!(codes("{"), (400, "INVALID_PAYLOAD".into(), None));
        assert_eq!(codes(r#"{"data": 1}"#), (400, "INVALID_PAYLOAD".into(), None));
        assert_eq!(codes(r#"{"data": {}}"#), (400, "required".into(), at("/data/type")));
        assert_eq!(
            codes(r#"{"data": {"type": "others", "id": "1"}}"#),
            (409, "TYPE_CONFLICT".into(), at("/data/type"))
        );
        assert_eq!(
            codes(r#"{"data": {"type": "things", "id": "1"}}"#),
            (403, "CLIENT_ID_UNSUPPORTED".into(), at("/data/id"))
        );
        assert_eq!(
            codes(r#"{"data": {"type": "things", "attributes": []}}"#),
            (400, "INVALID_PAYLOAD".into(), None)
        );
        let e = create_attributes(r#"{"data": {"type": "others"}}"#, "things").unwrap_err();
        assert_eq!(e.detail(), "Resource type 'others' does not match 'things'");
        assert!(
            create_attributes(r#"{"data": {"type": "things"}}"#, "things")
                .unwrap()
                .is_empty()
        );
        let attributes =
            create_attributes(r#"{"data": {"type": "things", "attributes": {"a": 1}}}"#, "things").unwrap();
        assert_eq!(attributes["a"], 1);
    }

    #[test]
    fn single_refuses_repeats() {
        let pairs = pairs("a=1&b=2&a=3");
        assert_eq!(single(&pairs, "a"), Err(Repeated));
        assert_eq!(single(&pairs, "b"), Ok(Some("2")));
        assert_eq!(single(&pairs, "c"), Ok(None));
        // Review finding 6: a secret leaves the parsed form; a repeat is refused.
        let mut form = super::pairs("token=t1&b=2&hint=h1&hint=h2&hint=h3");
        assert_eq!(take_secret(&mut form, "token").unwrap().unwrap().expose(), "t1");
        assert!(matches!(take_secret(&mut form, "hint"), Err(Repeated)));
        assert_eq!(
            form,
            [("b".to_owned(), "2".to_owned())],
            "every taken value left the form"
        );
        assert!(take_secret(&mut form, "token").unwrap().is_none());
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
