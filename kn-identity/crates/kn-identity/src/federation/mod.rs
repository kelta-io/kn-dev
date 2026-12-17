//! OIDC federation (kn-dev spec p5/06): kn-identity as the relying party of a tenant's OpenID
//! Provider. `.claude/docs/federation.md` is the deep dive.
//!
//! - [`flow`]: the broker flow, `POST I/federation/start` (and `idp_hint` on authorize), `GET
//!   I/federation/callback/<provider>` and `POST I/federation/confirm`.
//! - [`discover`]: home-realm discovery (kn-dev spec p9/09 R21, R22): `POST
//!   I/federation/discover` and `login_hint` on authorize.
//! - [`token`]: the token request; [`idtoken`]: the C9 checks; [`jwks`]: the providers' keys.
//! - [`link`]: link resolution (C10–C13) and the one transaction that signs the user in.
//! - [`provision`]: just-in-time provisioning (kn-dev spec p5/07): core's create and reapply
//!   calls, their refusals, and the `jit` link.
//! - [`api`]: `GET` and `DELETE I/federated-identities` (C14).
//!
//! Every remote call (the capability read, the token request, the JWKS fetch) runs with no
//! transaction open (rule 8). The federation state and the link request live in
//! `KN_IDENTITY_PENDING` (`f.<sha256(state)>`, `l.<sha256(id)>`), each taken once.

pub mod api;
pub mod backchannel;
pub mod discover;
pub mod flow;
pub mod idtoken;
pub mod jwks;
pub mod link;
pub mod provision;
pub mod token;

use std::time::Duration;

use bytes::Bytes;
use jiff::Timestamp;
use kn_config::Secret;
use kn_egress::{Egress, Limits, Policy, Roots};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::session::CookieSpec;
use crate::store::kv::Expires;

/// The process's outbound client and the providers' key cache.
pub struct Client {
    egress: Egress,
    /// The JWKS cache.
    pub jwks: jwks::Cache,
    sent: std::sync::atomic::AtomicUsize,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

impl Client {
    /// A client trusting `roots` (webpki plus `KN_TLS_EXTRA_CA_FILE`).
    ///
    /// # Errors
    ///
    /// The TLS configuration could not be built.
    pub fn new(roots: &Roots) -> Result<Self, String> {
        Ok(Self::of(Egress::new(roots).map_err(|e| e.to_string())?))
    }

    /// A client over `egress` (tests: another resolver).
    pub fn of(egress: Egress) -> Self {
        Self {
            egress,
            jwks: jwks::Cache::default(),
            sent: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// The outbound calls of one step under `policy` (`None`: every destination refused) and the
    /// federation settings' timeout and cap.
    pub fn outbound(&self, policy: Option<Policy>, timeout: Duration, max_bytes: usize) -> Outbound<'_> {
        Outbound {
            client: self,
            policy,
            limits: Limits {
                connect: timeout,
                total: timeout,
                max_body: max_bytes,
            },
        }
    }

    /// The requests sent so far (tests).
    pub fn sent(&self) -> usize {
        self.sent.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// One step's outbound calls: every one through `kn-egress`, bounded (rule 8, C18).
pub struct Outbound<'a> {
    client: &'a Client,
    policy: Option<Policy>,
    limits: Limits,
}

impl Outbound<'_> {
    /// Sends `request`; `None` when the guard refuses it or it fails.
    pub async fn send(&self, request: kn_egress::Request) -> Option<kn_egress::Response> {
        let policy = self.policy.as_ref()?;
        self.client.sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        match self.client.egress.send(policy, request, self.limits).await {
            Ok(response) => Some(response),
            Err(error) => {
                // The code only: never the URL, a header or the destination's text.
                tracing::info!(code = error.code(), "federation call failed");
                None
            }
        }
    }

    /// `GET uri`'s body when it answers `200`.
    pub async fn get(&self, uri: &str) -> Option<Bytes> {
        let url = Url::parse(uri).ok()?;
        let request = kn_egress::Request::get(url)
            .header(http::header::ACCEPT, http::HeaderValue::from_static("application/json"));
        let response = self.send(request).await?;
        (response.status.as_u16() == 200).then_some(response.body)
    }
}

/// A started federated sign-in (Start step 3), `f.<sha256(state)>` in `KN_IDENTITY_PENDING`.
/// Server-only: the nonce and the verifier never leave this record but to the IdP.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FedState {
    /// The tenant.
    pub tenant_id: Uuid,
    /// The `auth-methods` row.
    pub method: String,
    /// The `oidc-providers` row's name.
    pub provider: String,
    /// The provider's issuer at the start.
    pub issuer: String,
    /// The provider's client id at the start.
    pub client_id: String,
    /// The pending request's id (`auth_request`).
    pub auth_request: String,
    /// `sha256(federation cookie)`.
    pub binding: String,
    /// The nonce sent.
    pub nonce: String,
    /// The PKCE verifier.
    pub verifier: String,
    /// The earliest acceptable `auth_time`, when `prompt=login` or `max_age` was sent.
    #[serde(default)]
    pub fresh_auth_after: Option<Timestamp>,
    /// When it was made.
    pub created_at: Timestamp,
    /// Its end.
    pub expires_at: Timestamp,
}

impl Expires for FedState {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// A confirmation by password (C12), `l.<sha256(id)>` in `KN_IDENTITY_PENDING`: the verified
/// identity, the user, the pending request and the browser binding.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkRequest {
    /// (kn-dev spec p10/14) The provider's `acr`, `sid` and cap, for the confirmation's sign-in.
    #[serde(default, skip_serializing_if = "Upstream::is_empty")]
    pub upstream: Upstream,
    /// The tenant.
    pub tenant_id: Uuid,
    /// The `auth-methods` row.
    pub method: String,
    /// The provider's name.
    pub provider: String,
    /// The IdP's issuer.
    pub issuer: String,
    /// The IdP's `sub`.
    pub subject: String,
    /// The user to link.
    pub user_id: Uuid,
    /// The user's email (the password check's login and `emailAtLink`).
    pub email: String,
    /// The pending request's id.
    pub auth_request: String,
    /// `sha256(federation cookie)`.
    pub binding: String,
    /// The ID token's `auth_time`, or the callback's time.
    pub auth_time: Timestamp,
    /// Its end: a re-render keeps the first one's.
    pub expires_at: Timestamp,
    /// The ID token's `amr` (kn-dev spec p5/05 C3): the confirmation's MFA step reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amr: Option<Vec<String>>,
}

impl Expires for LinkRequest {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// What a verified ID token and its provider add to a federated sign-in (kn-dev spec p10/14): the
/// token's `acr` (R14) and `sid` (R22), and the provider's cap on the session and its refresh
/// family (R28, R29). Nothing here is logged or audited by value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Upstream {
    /// The ID token's `acr`, when a string of 1 to 255 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acr: Option<String>,
    /// The ID token's `sid`, when a string of 1 to 255 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sid: Option<String>,
    /// The provider's `sessionMaxAgeSeconds`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_seconds: Option<u64>,
}

impl Upstream {
    /// Whether it carries nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The `acr` and `sid` claims of a verified ID token, and the provider's cap.
    pub fn of(claims: &serde_json::Map<String, serde_json::Value>, cap_seconds: Option<u64>) -> Self {
        let text = |name: &str| {
            claims
                .get(name)
                .and_then(serde_json::Value::as_str)
                .filter(|v| (1..=255).contains(&v.chars().count()))
                .map(str::to_owned)
        };
        Self {
            acr: text("acr"),
            sid: text("sid"),
            cap_seconds,
        }
    }
}

/// The KV key of a federation state.
pub fn state_key(state: &str) -> String {
    format!("f.{}", crate::util::sha256_hex(state.as_bytes()))
}

/// The KV key of a link request.
pub fn link_key(id: &str) -> String {
    format!("l.{}", crate::util::sha256_hex(id.as_bytes()))
}

/// The largest state or link request value.
pub const STATE_MAX_BYTES: usize = 8 * 1024;

/// The federation cookie's name: the session cookie's plus `-fed` (on https
/// `__Host-<name>-<tenant id>-fed`, one per tenant).
pub fn cookie_name(spec: &CookieSpec) -> String {
    format!("{}-fed", spec.name)
}

/// `Set-Cookie` of the federation cookie (C6): `SameSite=Lax` always (the callback is a top-level
/// navigation from the provider's site), `Path=/` and no `Domain` (a `__Host-` cookie needs both),
/// `HttpOnly`, `Secure` on https.
pub fn set_cookie(spec: &CookieSpec, value: &str, max_age: Duration) -> String {
    let mut out = format!(
        "{}={value}; Path=/; Max-Age={}; HttpOnly; SameSite=Lax",
        cookie_name(spec),
        max_age.as_secs()
    );
    if spec.secure {
        out.push_str("; Secure");
    }
    out
}

/// `Set-Cookie` that clears the federation cookie.
pub fn clear_cookie(spec: &CookieSpec) -> String {
    set_cookie(spec, "", Duration::ZERO)
}

/// S256 of a PKCE verifier.
pub fn challenge(verifier: &Secret<String>) -> String {
    crate::util::b64url(&crate::util::sha256(verifier.expose().as_bytes()))
}

/// `sign-in.failed` reasons of federation (C17).
pub mod reasons {
    /// Callback step 1–2, confirmation steps 1–2.
    pub const STATE_INVALID: &str = "federation-state-invalid";
    /// RFC 9207 `iss`.
    pub const MIX_UP: &str = "idp-mix-up";
    /// The IdP answered `error`.
    pub const IDP_ERROR: &str = "idp-error";
    /// The token request.
    pub const TOKEN_REFUSED: &str = "idp-token-refused";
    /// A C9 check.
    pub const ID_TOKEN_INVALID: &str = "id-token-invalid";
    /// The capability read or the provider's keys.
    pub const PROVIDER_UNAVAILABLE: &str = "provider-unavailable";
    /// The method or its user type or profile.
    pub const NOT_OFFERED: &str = "method-not-offered";
    /// C11.
    pub const EMAIL_UNVERIFIED: &str = "email-unverified";
    /// C11.
    pub const NO_ACCOUNT: &str = "no-account";
    /// Link rule `never`.
    pub const LINK_NOT_ALLOWED: &str = "link-not-allowed";
    /// One identity per user per issuer (D5).
    pub const ALREADY_LINKED: &str = "already-linked";
    /// C13.
    pub const GRANT_HOLDER: &str = "grant-holder";
    /// C11.
    pub const USER_NOT_ACTIVE: &str = "user-not-active";
    /// Kn-dev spec p5/07 C9: the sign-in ended on a `PENDING_ACTIVATION` user (the notice page).
    pub const PENDING_ACTIVATION: &str = "pending-activation";
    /// Kn-dev spec p5/07: `PROVISIONING_DOMAIN`, `PROVISIONING_CONDITION`.
    pub const PROVISIONING_NOT_ALLOWED: &str = "provisioning-not-allowed";
    /// Kn-dev spec p5/07: `PROVISIONING_EMAIL_TAKEN`.
    pub const PROVISIONING_CONFLICT: &str = "provisioning-conflict";
    /// Kn-dev spec p5/07: `PROVISIONING_UNMAPPED`.
    pub const PROFILE_UNMAPPED: &str = "profile-unmapped";
    /// Kn-dev spec p5/07: a reapply that is off, or a pipeline refusal.
    pub const PROVISIONING_REFUSED: &str = "provisioning-refused";
    /// Kn-dev spec p9/09 R15: a node-bound provider's email is at no `ACTIVE` email domain of
    /// its node or below (core's `PROVISIONING_DOMAIN_NOT_VERIFIED` on a create too).
    pub const EMAIL_DOMAIN_NOT_VERIFIED: &str = "email-domain-not-verified";
    /// Kn-dev spec p9/09 R18: the method is offered to the user but allowed at none of their
    /// live assignments' nodes.
    pub const METHOD_NOT_ALLOWED: &str = "method-not-allowed";
    /// Kn-dev spec p9/09 R35: the link was made at another node (or tenant-wide).
    pub const LINK_NODE_MISMATCH: &str = "link-node-mismatch";
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SameSite;

    /// The non-test code of `source`.
    fn code(source: &str) -> &str {
        source.split("#[cfg(test)]").next().unwrap_or_default()
    }

    /// What a path that reaches the provider names in its code.
    const PROVIDER_CALLS: [&str; 6] = [
        "federation::",
        ".federation.",
        "Outbound",
        "outbound(",
        "kn_egress",
        "jwks::",
    ];

    /// Kn-dev spec p10/14 R26: Kelta's own sign-out, the RP-initiated logout, revocation and the
    /// device-session end touch Kelta's session only: no front-channel or RP-initiated logout to
    /// the broker, no call to it at all. The source of each names no outbound client, key cache or
    /// the federation module.
    #[test]
    fn sign_out_does_not_call_the_provider() {
        for (name, source) in [
            ("oidc/logout.rs", include_str!("../oidc/logout.rs")),
            ("oidc/revocation.rs", include_str!("../oidc/revocation.rs")),
            ("device_sessions.rs", include_str!("../device_sessions.rs")),
            ("session.rs", include_str!("../session.rs")),
            ("store/revoke.rs", include_str!("../store/revoke.rs")),
        ] {
            for call in PROVIDER_CALLS {
                assert!(!code(source).contains(call), "{name} names {call}");
            }
        }
    }

    /// Kn-dev spec p10/14 R59 to R65: the one place a broker's outage shows is a new sign-in, and
    /// it shows by a closed reason and a counted outcome, never by a hidden fallback. Only the
    /// federation callback and the back-channel endpoint own an outbound client.
    #[test]
    fn only_the_callback_and_the_back_channel_reach_the_provider() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut reaching = std::collections::BTreeSet::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n != "it") {
                        stack.push(path);
                    }
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if code(&text).contains(".outbound(") {
                        reaching.insert(path.strip_prefix(&root).unwrap().display().to_string());
                    }
                }
            }
        }
        assert_eq!(
            reaching.into_iter().collect::<Vec<_>>(),
            ["federation/backchannel.rs", "federation/flow.rs"]
        );
    }

    /// Kn-dev spec p10/14 R60, R65: a callback that cannot reach the token endpoint or the keys
    /// writes `idp-token-refused` or `provider-unavailable`; both are closed members of the
    /// `sign-in.failed` entry, so the alert source is a fixed vocabulary.
    #[test]
    fn broker_outage_reasons_are_closed_audit_reasons() {
        let entries = kn_audit::catalog::file_entries().unwrap();
        let failed = entries.iter().find(|e| e.event_type == "sign-in.failed").unwrap();
        let reasons = failed.details_schema.as_ref().unwrap()["properties"]["reason"]["enum"]
            .as_array()
            .unwrap()
            .clone();
        for reason in [reasons::TOKEN_REFUSED, reasons::PROVIDER_UNAVAILABLE] {
            assert!(reasons.iter().any(|r| r == reason), "{reason}");
        }
    }

    /// C6: the exact `Set-Cookie` on https, whatever the session cookie's `SameSite`.
    #[test]
    fn cookie_is_host_prefixed_lax_and_path_root() {
        let tenant = Uuid::from_u128(7);
        let spec = CookieSpec::new("kelta_auth_session", tenant, true, SameSite::Strict);
        assert_eq!(
            set_cookie(&spec, "v", Duration::from_secs(600)),
            format!("__Host-kelta_auth_session-{tenant}-fed=v; Path=/; Max-Age=600; HttpOnly; SameSite=Lax; Secure")
        );
        assert!(clear_cookie(&spec).contains("Max-Age=0"));
    }
}
