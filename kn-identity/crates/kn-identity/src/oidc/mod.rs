//! The per-tenant OIDC provider (spec p1/09a → OIDC contract): discovery, JWKS, the code flow
//! with PKCE, the sign-in form, the token endpoint and userinfo.

pub mod authorize;
pub mod claims;
pub mod device;
pub mod dpop;
pub mod logout;
pub mod redirect;
pub mod refresh;
pub mod revocation;
pub mod signin;
pub mod token;
pub mod userinfo;

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::store::kv::Expires;
use crate::web::{AppState, Refusal, TenantCtx, cors, resolve};
use claims::Subject;

/// The code lifetime (Q11).
pub const CODE_TTL: Duration = Duration::from_secs(300);
/// The largest code value.
pub const CODE_MAX_BYTES: usize = 16 * 1024;
/// Room for a pending request's fixed fields beyond `identity.authorize.max-request-bytes`.
pub const PENDING_OVERHEAD_BYTES: usize = 2048;

/// What an authorization request grants, kept from the request to the code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    /// The client.
    pub client_id: String,
    /// The exact `redirect_uri`.
    pub redirect_uri: String,
    /// The granted scopes.
    pub scope: Vec<String>,
    /// `state`.
    pub state: Option<String>,
    /// `nonce`.
    pub nonce: Option<String>,
    /// The S256 challenge.
    pub code_challenge: Option<String>,
    /// `acr_values` asked for `password` (the `claims` parameter is not supported).
    pub acr_requested: bool,
    /// The DPoP key's thumbprint of a `requireDpop` client's request (kn-dev spec p8/03 R4): the
    /// code redeems only with a proof by that key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpop_jkt: Option<String>,
    /// The resource URI the request asked for, normalized (kn-dev spec p8/07 C11, C13): the code
    /// and its grant bind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// A URL client's document as fetched at authorize (kn-dev spec p8/07 C12): the consent
    /// page and its re-checks use this snapshot and never refetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_client: Option<UrlSnapshot>,
    /// The node of the custom host the redirect URI names (kn-dev spec p9/10 R29): it orders the
    /// assignment pick (R31) and brands the pages (R30 (b′)). Kept apart from the request's
    /// `kn_org_node` (p9/08's hint); it never reaches a token, a grant row or the audit log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_node: Option<Uuid>,
    /// The request's `kn_org_node` when it names `host_node` or a node below it (R30 (b)), read
    /// once at authorize; `None` otherwise, and the host node brands the pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_hint: Option<Uuid>,
}

/// What the consent step keeps of a URL client's document and its resource (kn-dev spec p8/07
/// C12). The redirect URI it was checked against is the grant's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlSnapshot {
    /// The document's `client_name`.
    pub client_name: String,
    /// The ASCII host of the `client_id`.
    pub host: String,
    /// The resource module's title.
    pub title: String,
}

impl Grant {
    /// The client a URL client's grant was asked by (kn-dev spec p8/07 C7), from its snapshot:
    /// the one redirect URI checked at authorize, the access token lifetime `ttl_seconds`.
    pub fn url_client(&self, ttl_seconds: u64) -> Option<crate::clients::Client> {
        let snapshot = self.url_client.as_ref()?;
        let document = crate::clients::url::Document {
            client_id: self.client_id.clone(),
            client_name: snapshot.client_name.clone(),
            redirect_uris: vec![self.redirect_uri.clone()],
            client_uri: None,
        };
        Some(crate::clients::url::client_of(&document, &snapshot.host, ttl_seconds))
    }
}

/// A pending request in `KN_IDENTITY_PENDING` (`p.<sha256(id)>`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    /// The tenant.
    pub tenant_id: Uuid,
    /// What it grants.
    pub grant: Grant,
    /// `login_hint`.
    pub login_hint: Option<String>,
    /// The SHA-256 of the browser's cookie (C5).
    pub binding: String,
    /// The original `<path of I>/oauth2/authorize?…` (R9).
    pub authorize_url: String,
    /// The end.
    pub expires_at: Timestamp,
    /// `prompt=login` was asked: a federated start forwards it (kn-dev spec p5/06 C8).
    #[serde(default)]
    pub prompt_login: bool,
    /// `prompt=select_account` was asked: the picker after the sign-in (kn-dev spec p9/02 R11).
    #[serde(default)]
    pub select_account: bool,
    /// The assignment the sign-in is for, picked before it (kn-dev spec p9/02 R33: a pick that
    /// needs a second factor the session lacks signs in again for it). The MFA step is judged on
    /// its profile, and the step binds it when it is still live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_assignment: Option<Uuid>,
    /// The node of `org_assignment` (kn-dev spec p9/08 R15 (a)): it brands the pages of the
    /// sign-in for the pick and nothing else. It never binds: the step reads the assignment live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_node: Option<Uuid>,
    /// `max_age`, forwarded the same way.
    #[serde(default)]
    pub max_age: Option<u64>,
    /// `prompt=consent` was asked: the consent step after the sign-in asks (kn-dev spec p5/09
    /// C3).
    #[serde(default)]
    pub prompt_consent: bool,
    /// The browser redeemed a reset for this request's user (kn-dev spec p5/03 C5): the sign-in
    /// page shows `#password-reset-notice`, and `login_hint` is the user's login.
    #[serde(default)]
    pub password_reset: bool,
    /// (kn-dev spec p9/09 R28) The node of the assignment a picker's "Sign in another way" link
    /// named: the page's discovery node when the request has no host node (R20). It never brands
    /// and never binds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_node: Option<Uuid>,
}

impl Expires for Pending {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

impl Pending {
    /// What brands this request's pages (kn-dev spec p9/08 R15 (a), (b); p9/10 R30): the picked
    /// node, else the request's `kn_org_node` judged against the host node, else the host node.
    pub fn branding(&self) -> crate::pages::Branding<'_> {
        crate::pages::Branding::request(&self.authorize_url, self.org_node)
            .of_grant(&self.grant)
            .discovering(self.discovery_node)
    }

    /// The node that brands this request's pages ([`crate::pages::branding_node`]); `None`: the
    /// root.
    pub fn branding_node(&self) -> Option<Uuid> {
        crate::pages::branding_node(self.tenant_id, self.branding())
    }
}

/// A code's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeState {
    /// Not redeemed.
    Issued,
    /// Redeemed once.
    Redeemed,
}

/// A code in `KN_IDENTITY_CODES` (`c.<sha256(code)>`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Code {
    /// The tenant.
    pub tenant_id: Uuid,
    /// What it grants.
    pub grant: Grant,
    /// The user snapshot (X1).
    pub subject: Subject,
    /// The sign-in time.
    pub auth_time: Timestamp,
    /// The session's public id.
    pub public_sid: Uuid,
    /// `acr` when asked.
    pub acr: Option<String>,
    /// The session's `amr` (kn-dev spec p5/05 C18).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub amr: Vec<String>,
    /// The session key it was issued from (spec 09b X5).
    pub session_key: String,
    /// The session's `auth-methods` row when not the password method (kn-dev spec p9/02 R20):
    /// the grant keeps it for a switch's method check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_method: Option<String>,
    /// (kn-dev spec p9/09 R34) The session's method by id and node, the password method's
    /// included: the grant records it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_method_id: Option<crate::session::MethodId>,
    /// (kn-dev spec p10/14 R29) The provider's cap on the refresh family this code opens, in
    /// seconds, from the family's first issue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_cap_seconds: Option<u64>,
    /// Issued or redeemed.
    pub state: CodeState,
    /// The grant of the redemption.
    pub grant_id: Option<Uuid>,
    /// The end.
    pub expires_at: Timestamp,
}

impl Expires for Code {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// The KV key of a pending request id.
pub fn pending_key(id: &str) -> String {
    format!("p.{}", crate::util::sha256_hex(id.as_bytes()))
}

/// The KV key of a code.
pub fn code_key(code: &str) -> String {
    format!("c.{}", crate::util::sha256_hex(code.as_bytes()))
}

/// The discovery document of `I` (C9: exactly what is served).
pub fn discovery_document(issuer: &str) -> Value {
    json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/oauth2/authorize"),
        "token_endpoint": format!("{issuer}/oauth2/token"),
        "jwks_uri": format!("{issuer}/oauth2/jwks"),
        "userinfo_endpoint": format!("{issuer}/userinfo"),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": [
            "authorization_code", "refresh_token", "client_credentials", device::DEVICE_CODE_GRANT
        ],
        // kn-dev spec p8/03 R14.
        "device_authorization_endpoint": format!("{issuer}/oauth2/device_authorization"),
        "dpop_signing_alg_values_supported": [dpop::ALG],
        "revocation_endpoint": format!("{issuer}/oauth2/revoke"),
        "revocation_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post", "none"],
        "end_session_endpoint": format!("{issuer}/connect/logout"),
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post", "none"],
        "code_challenge_methods_supported": ["S256"],
        "scopes_supported": ["openid", "profile", "email", "api"],
        "claims_supported": [
            "iss", "sub", "aud", "exp", "iat", "auth_time", "nonce", "acr", "amr", "azp", "at_hash", "sid",
            "email", "email_verified", "name", "given_name", "family_name", "preferred_username",
            "updated_at", "tenant_id", "profile_id", "profile_name", "user_type", "org_node", "org_assignment"
        ],
        "acr_values_supported": ["password"],
        // Claims (Craig 2026-11-01): the `claims` parameter is not supported.
        "claims_parameter_supported": false,
        "request_parameter_supported": false,
        "request_uri_parameter_supported": false,
        "authorization_response_iss_parameter_supported": true,
        // Kn-dev spec p8/07 C7: the tenant's `identity.client-metadata-documents.enabled`; the
        // handler sets it from the tenant's value.
        "client_id_metadata_document_supported": true,
    })
}

fn public_json(status: StatusCode, body: &Value) -> Response {
    let mut response = (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=300"));
    response
}

async fn with_tenant(
    state: &AppState,
    headers: &HeaderMap,
    method: &Method,
    uri: &Uri,
    slug: &str,
) -> Result<TenantCtx, Refusal> {
    resolve(state, headers, method, uri, slug)
}

/// `GET I/.well-known/openid-configuration` and `…/oauth-authorization-server`.
pub async fn discovery(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let ctx = match with_tenant(&state, &headers, &method, &uri, &slug).await {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let mut document = discovery_document(&ctx.issuer);
    // Kn-dev spec p8/07 C7: `false` when the tenant turned URL clients off (fails closed).
    let url_clients = match ctx.tenant_id() {
        Some(tenant) => state
            .settings
            .tenant(tenant)
            .await
            .is_ok_and(|values| values.url_clients_enabled()),
        None => false,
    };
    document["client_id_metadata_document_supported"] = Value::Bool(url_clients);
    let mut response = public_json(StatusCode::OK, &document);
    cors(
        &headers,
        &crate::web::tenant_origins(&state, ctx.id()),
        false,
        &mut response,
    );
    response
}

/// `GET I/oauth2/jwks`: the public keys only.
pub async fn jwks(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let ctx = match with_tenant(&state, &headers, &method, &uri, &slug).await {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let mut response = public_json(StatusCode::OK, state.keys.jwks());
    cors(
        &headers,
        &crate::web::tenant_origins(&state, ctx.id()),
        false,
        &mut response,
    );
    response
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::testing::{Served, harness, lazy_db};

    /// C33, Q16: a core or KV outage answers `503` and counts nothing.
    #[tokio::test]
    async fn core_or_kv_outage_answers_503_and_counts_nothing() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let authorize = "/acme/oauth2/authorize?response_type=code&client_id=kelta-platform\
            &redirect_uri=http%3A%2F%2Flocalhost%3A5173%2Facme%2Fauth%2Fcallback&scope=openid\
            &code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256";
        let (status, _, _) = h.call(&served, tenant, "GET", authorize, None).await;
        assert_eq!(status, 302, "a working KV gives the form");
        h.kv.set_failing(true);
        let (status, headers, body) = h.call(&served, tenant, "GET", authorize, None).await;
        assert_eq!(status, 503);
        assert_eq!(headers[header::RETRY_AFTER], "1");
        assert!(body.contains(crate::pages::UNAVAILABLE.en()));
        let token_body = "grant_type=authorization_code&code=abc&client_id=kelta-platform".to_owned();
        let (status, _, body) = h
            .call(
                &served,
                tenant,
                "POST",
                "/acme/oauth2/token",
                Some(("application/x-www-form-urlencoded", token_body)),
            )
            .await;
        assert_eq!(status, 503);
        assert!(body.contains("temporarily_unavailable"));
        h.kv.set_failing(false);

        // Core down: the lookup fails before any hashing or counting.
        h.core.add_user(tenant, "ada@example.test");
        h.core.set_failing(true);
        let ctx = h.ctx(tenant, "acme");
        let values = h.state.settings.platform();
        let attempt = crate::audit::attempt::admitted(&h.state, &ctx).await;
        let seeded = crate::core_client::sign_in::SignInMethod::seeded_password();
        let how = crate::oidc::signin::SignInHow {
            client_id: "kelta-platform",
            method: crate::oidc::signin::PASSWORD,
            password_method: Some(&seeded),
            federation: None,
            assignment: None,
        };
        let checked = crate::oidc::signin::check_password(
            &h.state,
            &attempt,
            &ctx,
            &values,
            "ada@example.test",
            kn_config::Secret::new("whatever it is 123".to_owned()),
            how,
        )
        .await;
        assert!(matches!(checked, crate::oidc::signin::Checked::Unavailable));
        let counts = h.state.hasher.counts();
        assert_eq!((counts.argon2(), counts.bcrypt()), (0, 0));
        served.stop().await;
    }

    /// C9, R1: the advertised values, nothing of 09b.
    #[test]
    fn discovery_advertises_exactly_what_is_served() {
        let doc = discovery_document("https://auth.test/acme");
        assert_eq!(doc["issuer"], "https://auth.test/acme");
        assert_eq!(
            doc["grant_types_supported"],
            json!([
                "authorization_code",
                "refresh_token",
                "client_credentials",
                device::DEVICE_CODE_GRANT
            ])
        );
        assert_eq!(doc["code_challenge_methods_supported"], json!(["S256"]));
        assert_eq!(doc["authorization_response_iss_parameter_supported"], json!(true));
        // Claims (Craig 2026-11-01): no `claims` parameter; userinfo's claims are listed.
        assert_eq!(doc["claims_parameter_supported"], json!(false));
        let supported = doc["claims_supported"].as_array().unwrap();
        for claim in ["email_verified", "given_name", "family_name", "updated_at"] {
            assert!(supported.contains(&json!(claim)), "{claim}");
        }
        // Exactly the 09b additions (X9).
        assert_eq!(doc["revocation_endpoint"], "https://auth.test/acme/oauth2/revoke");
        assert_eq!(
            doc["revocation_endpoint_auth_methods_supported"],
            json!(["client_secret_basic", "client_secret_post", "none"])
        );
        assert_eq!(doc["end_session_endpoint"], "https://auth.test/acme/connect/logout");
        for absent in [
            "registration_endpoint",
            "introspection_endpoint",
            "check_session_iframe",
            "frontchannel_logout_supported",
            "backchannel_logout_supported",
        ] {
            assert!(doc.get(absent).is_none(), "{absent}");
        }
        assert_eq!(pending_key("x").len(), 2 + 64);
        assert!(code_key("x").starts_with("c."));
    }

    /// Kn-dev spec p8/03 R14: discovery names DPoP's one algorithm and the device endpoint.
    #[test]
    fn discovery_lists_dpop_and_the_device_endpoint() {
        let doc = discovery_document("https://auth.test/acme");
        assert_eq!(doc["dpop_signing_alg_values_supported"], json!(["ES256"]));
        assert_eq!(
            doc["device_authorization_endpoint"],
            "https://auth.test/acme/oauth2/device_authorization"
        );
        let grants = doc["grant_types_supported"].as_array().unwrap();
        assert!(grants.contains(&json!("urn:ietf:params:oauth:grant-type:device_code")));
    }
}
