//! The tokens (spec p1/09a → Tokens): an access token (`typ: at+jwt`, `aud` `I/api` with
//! `apiAccess` else `I/userinfo`, `client_id`, the scope as a JSON array, today's tenant and user
//! claims) and an ID token (`aud` = the client, `azp`, `auth_time`, `nonce`, `at_hash`, `sid`,
//! `acr` when `acr_values` asked, and the client's `idTokenClaims`). The scope's claims are not in
//! the ID token: userinfo serves them (C12; claim decisions, Craig 2026-11-01).

use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::clients::{Client, MAX_ACCESS_TTL_SECONDS};
use crate::keys::{SigningKeys, Typ};
use crate::util::{b64url, sha256};

/// The user a token is for (the code's snapshot, or the sign-in lookup).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subject {
    /// `sub`.
    pub user_id: Uuid,
    /// `email`, `preferred_username`; none for a service principal (kn-dev spec p4/02 C21), whose
    /// tokens carry neither claim.
    pub email: Option<String>,
    /// `profile_id`.
    pub profile_id: Option<Uuid>,
    /// `profile_name`.
    pub profile_name: Option<String>,
    /// `user_type`.
    pub user_type: String,
    /// `name`.
    pub display_name: String,
    /// `email_verified`: core's `emailVerifiedAt` is set (kn-dev spec p5/03 C10).
    pub email_verified: bool,
    /// `org_node` and `org_assignment` (kn-dev spec p9/02 R18): the assignment the token is bound
    /// to, whose profile `profile_id` and `profile_name` are. `None` only before the pick
    /// ([`crate::consent::step`]); a token is never issued without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<crate::assignments::Pick>,
}

impl Subject {
    /// The subject bound to `pick`, with that assignment's profile.
    #[must_use]
    pub fn bound(
        mut self,
        pick: crate::assignments::Pick,
        profile_id: Option<Uuid>,
        profile_name: Option<String>,
    ) -> Self {
        self.binding = Some(pick);
        self.profile_id = profile_id;
        self.profile_name = profile_name;
        self
    }
}

/// What one issue needs.
#[derive(Debug)]
pub struct Issue<'a> {
    /// `I`.
    pub issuer: &'a str,
    /// `tenant_id`; no token without one (R16).
    pub tenant_id: Uuid,
    /// The client.
    pub client: &'a Client,
    /// The granted scopes.
    pub scope: &'a [String],
    /// The user.
    pub subject: &'a Subject,
    /// `auth_time`.
    pub auth_time: Timestamp,
    /// `nonce`, when sent.
    pub nonce: Option<&'a str>,
    /// `sid`: the session's public id.
    pub sid: Option<Uuid>,
    /// `acr`, when asked.
    pub acr: Option<&'a str>,
    /// The session's `amr` (kn-dev spec p5/05 C18), in the ID token only; empty for none.
    pub amr: &'a [String],
    /// `iat` (the transaction's `now()` at redemption).
    pub issued_at: Timestamp,
}

/// Issued tokens.
pub struct Issued {
    /// The access token.
    pub access_token: String,
    /// The ID token.
    pub id_token: String,
    /// The access token's `jti`.
    pub access_jti: Uuid,
    /// The access token's `exp`.
    pub access_expires_at: Timestamp,
    /// `expires_in`.
    pub expires_in: u64,
}

impl std::fmt::Debug for Issued {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Issued")
            .field("access_jti", &self.access_jti)
            .field("expires_in", &self.expires_in)
            .finish_non_exhaustive()
    }
}

/// `at_hash`: the left half of the access token's SHA-256, base64url (OIDC Core §3.1.3.6).
pub fn at_hash(access_token: &str) -> String {
    b64url(&sha256(access_token.as_bytes())[..16])
}

fn secs(t: Timestamp) -> i64 {
    t.as_second()
}

/// The ID-token value of one claim name, when the user has it.
fn claim_value(name: &str, tenant_id: Uuid, s: &Subject) -> Option<Value> {
    Some(match name {
        "email" | "preferred_username" => json!(s.email.as_ref()?),
        "email_verified" => json!(s.email.as_ref().map(|_| s.email_verified)?),
        "name" => json!(s.display_name),
        "tenant_id" => json!(tenant_id),
        "profile_id" => json!(s.profile_id?),
        "profile_name" => json!(s.profile_name.as_ref()?),
        "user_type" => json!(s.user_type),
        // Kn-dev spec p9/02 R18.
        "org_node" => json!(s.binding?.node),
        "org_assignment" => json!(s.binding?.assignment),
        _ => return None,
    })
}

/// The session's `amr` (kn-dev spec p5/05 C18, RFC 8176 values): `pwd` after a password, the
/// identity provider's accepted values after a federated sign-in, then `otp` and `mfa` after a
/// TOTP code or the enrolment, `mfa` after a recovery code. No value twice.
pub fn session_amr(method_kind: &str, second_factor: Option<crate::mfa::SecondFactor>, idp: &[String]) -> Vec<String> {
    use crate::mfa::SecondFactor;
    let mut out: Vec<String> = Vec::new();
    let mut push = |v: &str| {
        if !out.iter().any(|o| o == v) {
            out.push(v.to_owned());
        }
    };
    if method_kind == crate::core_client::sign_in::PASSWORD_KIND {
        push("pwd");
    }
    for v in idp {
        push(v);
    }
    match second_factor {
        Some(SecondFactor::Totp | SecondFactor::Enrolled) => {
            push("otp");
            push("mfa");
        }
        Some(SecondFactor::RecoveryCode | SecondFactor::Idp) => push("mfa"),
        None => {}
    }
    out
}

/// `auth_method` of a token issued to a user who signed in (the code flow, refresh, direct login).
pub const AUTH_METHOD_INTERNAL: &str = "internal";
/// `auth_method` of a service principal's token (kn-dev spec p4/02 C21, C23).
pub const AUTH_METHOD_SERVICE: &str = "service";
/// `auth_method` of a delegated token: a caller's token for an install's principal acting for
/// them (kn-dev spec p5/01 C9).
pub const AUTH_METHOD_DELEGATED: &str = "delegated";
/// `auth_method` of a user token a connected app holds (kn-dev spec p5/08 C17): the edge signs
/// `amr` `app`, which every rule written `amr != oidc` binds.
pub const AUTH_METHOD_APP: &str = "app";
/// The `auth_method` of a staff impersonation token (kn-dev spec p10/14 R41).
pub const AUTH_METHOD_IMPERSONATION: &str = "impersonation";
/// The one scope that reaches the API for a connected app (kn-dev spec p5/08 C15).
pub const API_SCOPE: &str = "api";

/// Whether a token of `client` with `scope` carries `aud` `I/api`: a platform client's
/// `apiAccess`, or for a connected app whether the scope holds `api` (kn-dev spec p5/08 C15).
pub fn reaches_api(client: &Client, scope: &[String]) -> bool {
    match client.app {
        Some(_) => scope.iter().any(|s| s == API_SCOPE),
        None => client.api_access,
    }
}

/// One access token (`at+jwt`): its claims, the absent ones (`null`) left out.
struct Access<'a> {
    issuer: &'a str,
    audience: String,
    client_id: &'a str,
    scope: &'a [String],
    tenant_id: Uuid,
    subject: &'a Subject,
    auth_method: &'static str,
    issued_at: Timestamp,
    ttl_seconds: u64,
    /// `act` and `source`: only on a delegated token.
    delegation: Option<(Uuid, Value)>,
    /// `mode` of an impersonation token (kn-dev spec p10/14 R41): with `delegation`, whose
    /// `source` is then `null` and left out.
    mode: Option<&'a str>,
}

/// An access token, its `jti` and its `exp`.
fn access_token(keys: &SigningKeys, a: &Access<'_>) -> (String, Uuid, Timestamp) {
    let iat = a.issued_at;
    let exp = iat + Duration::from_secs(a.ttl_seconds);
    let jti = Uuid::now_v7();
    let s = a.subject;
    let mut access = json!({
        "iss": a.issuer,
        "sub": s.user_id,
        "aud": [a.audience],
        "client_id": a.client_id,
        "scope": a.scope,
        "email": s.email,
        "preferred_username": s.email,
        "tenant_id": a.tenant_id,
        "profile_id": s.profile_id,
        "profile_name": s.profile_name,
        "user_type": s.user_type,
        "org_node": s.binding.map(|b| b.node),
        "org_assignment": s.binding.map(|b| b.assignment),
        "auth_method": a.auth_method,
        "iat": secs(iat),
        "nbf": secs(iat),
        "exp": secs(exp),
        "jti": jti,
    });
    if let Some(map) = access.as_object_mut() {
        map.retain(|_, v| !v.is_null());
        if let Some((actor, source)) = &a.delegation {
            map.insert("act".into(), json!({ "sub": actor }));
            if !source.is_null() {
                map.insert("source".into(), source.clone());
            }
        }
        if let Some(mode) = a.mode {
            map.insert("mode".into(), json!(mode));
        }
    }
    (keys.sign(Typ::AccessToken, &access), jti, exp)
}

/// What a service principal's token needs (kn-dev spec p4/02 C21).
#[derive(Debug)]
pub struct ServiceIssue<'a> {
    /// `I`: `{issuer base}/{slug}`.
    pub issuer: &'a str,
    /// `tenant_id`.
    pub tenant_id: Uuid,
    /// The principal: no email, `user_type` `SERVICE`.
    pub subject: &'a Subject,
    /// `iat` (the database clock under the user lock).
    pub issued_at: Timestamp,
    /// `identity.service-tokens.ttl-seconds`.
    pub ttl: Duration,
}

/// A service principal's access token: the ordinary `at+jwt` with `aud` `["I/api"]`, `client_id`
/// `kn-module-host`, `scope` `[]` and `auth_method` `service`. No ID token, no refresh token.
pub struct ServiceIssued {
    /// The access token.
    pub access_token: kn_config::Secret<String>,
    /// Its `jti`.
    pub access_jti: Uuid,
    /// Its `exp`.
    pub access_expires_at: Timestamp,
    /// `expires_in`.
    pub expires_in: u64,
}

impl std::fmt::Debug for ServiceIssued {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceIssued")
            .field("access_jti", &self.access_jti)
            .field("expires_in", &self.expires_in)
            .finish_non_exhaustive()
    }
}

/// Issues a service principal's access token.
pub fn issue_service(keys: &SigningKeys, issue: &ServiceIssue<'_>) -> ServiceIssued {
    let ttl_seconds = issue.ttl.as_secs().min(MAX_ACCESS_TTL_SECONDS);
    let (token, jti, exp) = access_token(
        keys,
        &Access {
            issuer: issue.issuer,
            audience: format!("{}/api", issue.issuer),
            client_id: crate::clients::MODULE_HOST_CLIENT,
            scope: &[],
            tenant_id: issue.tenant_id,
            subject: issue.subject,
            auth_method: AUTH_METHOD_SERVICE,
            issued_at: issue.issued_at,
            ttl_seconds,
            delegation: None,
            mode: None,
        },
    );
    ServiceIssued {
        access_token: kn_config::Secret::new(token),
        access_jti: jti,
        access_expires_at: exp,
        expires_in: ttl_seconds,
    }
}

/// What a connected app's machine token needs (kn-dev spec p5/08 C12).
#[derive(Debug)]
pub struct MachineIssue<'a> {
    /// `I`: `{issuer base}/{slug}`.
    pub issuer: &'a str,
    /// `tenant_id`.
    pub tenant_id: Uuid,
    /// The app principal: no email, `user_type` `SERVICE`.
    pub subject: &'a Subject,
    /// `client_id`: the app's `clientId`.
    pub client_id: &'a str,
    /// The granted scope.
    pub scope: &'a [String],
    /// `iat` (the database clock under the principal's user lock).
    pub issued_at: Timestamp,
    /// The app's `accessTokenTtlSeconds`.
    pub ttl: Duration,
}

/// A connected app's machine token: [`issue_service`]'s principal token with the app's
/// `client_id`, the granted scope and the app's lifetime (kn-dev spec p5/08 C12). `aud` is
/// `["I/api"]` (the scope always holds `api`), `auth_method` `service`.
pub fn issue_machine(keys: &SigningKeys, issue: &MachineIssue<'_>) -> ServiceIssued {
    let ttl_seconds = issue.ttl.as_secs().min(MAX_ACCESS_TTL_SECONDS);
    let subject = Subject {
        email: None,
        ..issue.subject.clone()
    };
    let (token, jti, exp) = access_token(
        keys,
        &Access {
            issuer: issue.issuer,
            audience: format!("{}/api", issue.issuer),
            client_id: issue.client_id,
            scope: issue.scope,
            tenant_id: issue.tenant_id,
            subject: &subject,
            auth_method: AUTH_METHOD_SERVICE,
            issued_at: issue.issued_at,
            ttl_seconds,
            delegation: None,
            mode: None,
        },
    );
    ServiceIssued {
        access_token: kn_config::Secret::new(token),
        access_jti: jti,
        access_expires_at: exp,
        expires_in: ttl_seconds,
    }
}

/// The source of a delegated token, as its `source` claim names it (kn-dev spec p5/01 C9): no
/// `exp`, since the token's own `exp` is never after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegationSource<'a> {
    /// `{type: "access-token", jti}`.
    AccessToken(&'a str),
    /// `{type: "pat", id}`.
    Pat(&'a str),
}

impl DelegationSource<'_> {
    fn claim(self) -> Value {
        match self {
            Self::AccessToken(jti) => json!({ "type": "access-token", "jti": jti }),
            Self::Pat(id) => json!({ "type": "pat", "id": id }),
        }
    }
}

/// What a delegated token needs (kn-dev spec p5/01 C9).
#[derive(Debug)]
pub struct DelegatedIssue<'a> {
    /// `I`: `{issuer base}/{slug}`.
    pub issuer: &'a str,
    /// `tenant_id`.
    pub tenant_id: Uuid,
    /// The caller, without email: `sub`, `profile_id`, `profile_name`, `user_type`.
    pub subject: &'a Subject,
    /// `act.sub`: the install's service principal.
    pub actor: Uuid,
    /// `source`.
    pub source: DelegationSource<'a>,
    /// `iat` (the database clock under both users' locks).
    pub issued_at: Timestamp,
    /// The lifetime: the earlier of `identity.delegated-tokens.ttl-seconds` and the source's `exp`.
    pub ttl: Duration,
}

/// Issues a delegated token: the ordinary `at+jwt` with `aud` `["I/api"]`, `client_id`
/// `kn-module-host`, `scope` `[]`, `auth_method` `delegated`, `act` and `source`. No `email`, no
/// `preferred_username`, no `sid`; no ID token, no refresh token.
pub fn issue_delegated(keys: &SigningKeys, issue: &DelegatedIssue<'_>) -> ServiceIssued {
    let ttl_seconds = issue.ttl.as_secs().min(MAX_ACCESS_TTL_SECONDS);
    let subject = Subject {
        email: None,
        ..issue.subject.clone()
    };
    let (token, jti, exp) = access_token(
        keys,
        &Access {
            issuer: issue.issuer,
            audience: format!("{}/api", issue.issuer),
            client_id: crate::clients::MODULE_HOST_CLIENT,
            scope: &[],
            tenant_id: issue.tenant_id,
            subject: &subject,
            auth_method: AUTH_METHOD_DELEGATED,
            issued_at: issue.issued_at,
            ttl_seconds,
            delegation: Some((issue.actor, issue.source.claim())),
            mode: None,
        },
    );
    ServiceIssued {
        access_token: kn_config::Secret::new(token),
        access_jti: jti,
        access_expires_at: exp,
        expires_in: ttl_seconds,
    }
}

/// What an impersonation token needs (kn-dev spec p10/14 R41).
#[derive(Debug)]
pub struct ImpersonationIssue<'a> {
    /// `I`: `{issuer base}/{slug}`.
    pub issuer: &'a str,
    /// `tenant_id`.
    pub tenant_id: Uuid,
    /// The target, without email: `sub`, `profile_id`, `profile_name`, `user_type`, the binding.
    pub subject: &'a Subject,
    /// `act.sub`: the staff user.
    pub actor: Uuid,
    /// `read-only` or `read-write`.
    pub mode: &'a str,
    /// `iat` (the database clock under both users' locks).
    pub issued_at: Timestamp,
    /// The lifetime: the earlier of the request's and the setting's, and the actor's grant's.
    pub ttl: Duration,
}

/// Issues an impersonation token: the ordinary `at+jwt` with `aud` `["I/api"]`, `client_id`
/// `kn-impersonation`, `scope` `[]`, `auth_method` `impersonation`, `act` (only `sub`) and `mode`.
/// No `email`, no `sid`; no ID token, no refresh token.
pub fn issue_impersonation(keys: &SigningKeys, issue: &ImpersonationIssue<'_>) -> ServiceIssued {
    let ttl_seconds = issue.ttl.as_secs().min(MAX_ACCESS_TTL_SECONDS);
    let subject = Subject {
        email: None,
        ..issue.subject.clone()
    };
    let (token, jti, exp) = access_token(
        keys,
        &Access {
            issuer: issue.issuer,
            audience: format!("{}/api", issue.issuer),
            client_id: crate::clients::IMPERSONATION_CLIENT,
            scope: &[],
            tenant_id: issue.tenant_id,
            subject: &subject,
            auth_method: AUTH_METHOD_IMPERSONATION,
            issued_at: issue.issued_at,
            ttl_seconds,
            delegation: Some((issue.actor, Value::Null)),
            mode: Some(issue.mode),
        },
    );
    ServiceIssued {
        access_token: kn_config::Secret::new(token),
        access_jti: jti,
        access_expires_at: exp,
        expires_in: ttl_seconds,
    }
}

/// Issues both tokens.
pub fn issue(keys: &SigningKeys, issue: &Issue<'_>) -> Issued {
    let client = issue.client;
    let access_ttl = client.access_token_ttl_seconds.min(MAX_ACCESS_TTL_SECONDS);
    let iat = issue.issued_at;
    let audience = if reaches_api(client, issue.scope) {
        format!("{}/api", issue.issuer)
    } else {
        format!("{}/userinfo", issue.issuer)
    };
    let s = issue.subject;
    let (access_token, jti, access_exp) = access_token(
        keys,
        &Access {
            issuer: issue.issuer,
            audience,
            client_id: &client.client_id,
            scope: issue.scope,
            tenant_id: issue.tenant_id,
            subject: s,
            auth_method: if client.app.is_some() {
                AUTH_METHOD_APP
            } else {
                AUTH_METHOD_INTERNAL
            },
            issued_at: iat,
            ttl_seconds: access_ttl,
            delegation: None,
            mode: None,
        },
    );

    let id_exp = iat + Duration::from_secs(client.id_token_ttl_seconds);
    let mut id = Map::new();
    id.insert("iss".into(), json!(issue.issuer));
    id.insert("sub".into(), json!(s.user_id));
    id.insert("aud".into(), json!([client.client_id]));
    id.insert("azp".into(), json!(client.client_id));
    id.insert("auth_time".into(), json!(secs(issue.auth_time)));
    id.insert("at_hash".into(), json!(at_hash(&access_token)));
    id.insert("iat".into(), json!(secs(iat)));
    id.insert("exp".into(), json!(secs(id_exp)));
    id.insert("jti".into(), json!(Uuid::now_v7()));
    if let Some(nonce) = issue.nonce {
        id.insert("nonce".into(), json!(nonce));
    }
    if let Some(sid) = issue.sid {
        id.insert("sid".into(), json!(sid));
    }
    if let Some(acr) = issue.acr {
        id.insert("acr".into(), json!(acr));
    }
    if !issue.amr.is_empty() {
        id.insert("amr".into(), json!(issue.amr));
    }
    // C12: only the client's list; the scope's claims are userinfo's.
    for name in &client.id_token_claims {
        if let Some(value) = claim_value(name, issue.tenant_id, s) {
            id.insert(name.clone(), value);
        }
    }
    let id_token = keys.sign(Typ::None, &Value::Object(id));
    Issued {
        access_token,
        id_token,
        access_jti: jti,
        access_expires_at: access_exp,
        expires_in: access_ttl,
    }
}

/// A resource token (kn-dev spec p8/07 C13) for a URL client's grant of `resource`: `aud`
/// exactly `[resource]`, `scope` `[]`, `auth_method` `app`, the user's `sub`, `tenant_id`,
/// `profile_id`, `profile_name` and `user_type`; no `email`. `id_token` is empty: a resource
/// grant has no `openid`, so no ID token is ever answered.
pub fn issue_resource(keys: &SigningKeys, issue: &Issue<'_>, resource: &str) -> Issued {
    let client = issue.client;
    let ttl = client.access_token_ttl_seconds.min(MAX_ACCESS_TTL_SECONDS);
    let iat = issue.issued_at;
    let exp = iat + Duration::from_secs(ttl);
    let jti = Uuid::now_v7();
    let s = issue.subject;
    let mut access = json!({
        "iss": issue.issuer,
        "sub": s.user_id,
        "aud": [resource],
        "client_id": client.client_id,
        "scope": [],
        "tenant_id": issue.tenant_id,
        "profile_id": s.profile_id,
        "profile_name": s.profile_name,
        "user_type": s.user_type,
        "org_node": s.binding.map(|b| b.node),
        "org_assignment": s.binding.map(|b| b.assignment),
        "auth_method": AUTH_METHOD_APP,
        "iat": secs(iat),
        "nbf": secs(iat),
        "exp": secs(exp),
        "jti": jti,
    });
    if let Some(map) = access.as_object_mut() {
        map.retain(|_, v| !v.is_null());
    }
    Issued {
        access_token: keys.sign(Typ::AccessToken, &access),
        id_token: String::new(),
        access_jti: jti,
        access_expires_at: exp,
        expires_in: ttl,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::keys::testing::jwk_set;

    /// kn-dev spec p5/08 C15: an app's token reaches the API exactly when its scope holds `api`;
    /// a platform client's follows `apiAccess`.
    #[test]
    fn aud_follows_the_api_scope() {
        let tenant = Uuid::now_v7();
        let mut app =
            crate::connected_apps::registry::tests::app(tenant, crate::connected_apps::registry::tests::CLIENT);
        app.scopes = vec!["openid".into(), "api".into()];
        let client = crate::connected_apps::registry::client_of(&app);
        let scope = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(reaches_api(&client, &scope(&["openid", "api"])));
        assert!(!reaches_api(&client, &scope(&["openid"])));
        assert!(reaches_api(&self::client(true, &[]), &scope(&["openid"])));
        assert!(!reaches_api(&self::client(false, &[]), &scope(&["openid", "api"])));
    }

    /// kn-dev spec p5/08 C15: the scope set is closed; at authorize an app's unknown or unlisted
    /// scope is `invalid_scope`.
    #[test]
    fn unknown_scope_is_invalid_scope() {
        let tenant = Uuid::now_v7();
        let mut app =
            crate::connected_apps::registry::tests::app(tenant, crate::connected_apps::registry::tests::CLIENT);
        app.client_type = crate::clients::ClientType::Public;
        app.grant_types = vec!["authorization_code".into()];
        app.scopes = vec!["openid".into(), "api".into()];
        app.redirect_uris = vec!["https://app.test/cb".into()];
        let client = crate::connected_apps::registry::client_of(&app);
        let values = crate::settings::tests::values_with(&[]);
        let resolve = |id: &str| (id == client.client_id).then(|| client.clone());
        let pairs = |scope: &str| -> Vec<(String, String)> {
            [
                ("client_id", client.client_id.as_str()),
                ("redirect_uri", "https://app.test/cb"),
                ("response_type", "code"),
                ("scope", scope),
                ("state", "s"),
                ("code_challenge", "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"),
                ("code_challenge_method", "S256"),
            ]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
        };
        let checked = crate::oidc::authorize::check_with(&pairs("openid api"), "acme", &values, &resolve, &|_| None);
        assert!(checked.is_ok(), "{:?}", checked.err());
        for scope in ["openid admin", "openid email"] {
            match crate::oidc::authorize::check_with(&pairs(scope), "acme", &values, &resolve, &|_| None) {
                Err(crate::oidc::authorize::AuthError::Redirect { error, .. }) => {
                    assert_eq!(error, "invalid_scope", "{scope}")
                }
                other => panic!("{scope}: {:?}", other.err()),
            }
        }
    }

    pub(crate) fn client(api: bool, claims: &[&str]) -> Client {
        serde_json::from_value(json!({
            "clientId": "spa",
            "name": "SPA",
            "type": "public",
            "redirectRule": "exact",
            "redirectUris": ["https://app.test/cb"],
            "scopes": ["openid", "profile", "email"],
            "accessTokenTtlSeconds": 3600,
            "idTokenTtlSeconds": 1800,
            "apiAccess": api,
            "idTokenClaims": claims,
        }))
        .unwrap()
    }

    pub(crate) fn subject() -> Subject {
        Subject {
            user_id: Uuid::now_v7(),
            email: Some("a@x.test".into()),
            profile_id: Some(Uuid::now_v7()),
            profile_name: Some("Admin".into()),
            user_type: "INTERNAL".into(),
            display_name: "A B".into(),
            email_verified: false,
            binding: Some(crate::assignments::Pick {
                assignment: Uuid::now_v7(),
                node: Uuid::now_v7(),
                at: Timestamp::now(),
            }),
        }
    }

    fn payload(token: &str) -> Value {
        let part = token.split('.').nth(1).unwrap();
        serde_json::from_slice(&crate::util::b64url_decode(part).unwrap()).unwrap()
    }

    fn header(token: &str) -> Value {
        let part = token.split('.').next().unwrap();
        serde_json::from_slice(&crate::util::b64url_decode(part).unwrap()).unwrap()
    }

    fn issued(client: &Client, scope: &[&str]) -> (Issued, Subject) {
        let keys = SigningKeys::from_jwk_set(&jwk_set()).unwrap();
        let s = subject();
        let scope: Vec<String> = scope.iter().map(|x| (*x).to_owned()).collect();
        let out = issue(
            &keys,
            &Issue {
                issuer: "https://auth.test/acme",
                tenant_id: Uuid::from_u128(9),
                client,
                scope: &scope,
                subject: &s,
                auth_time: Timestamp::now(),
                nonce: Some("n"),
                sid: Some(Uuid::now_v7()),
                acr: None,
                amr: &[],
                issued_at: Timestamp::now(),
            },
        );
        (out, s)
    }

    /// R16: today's claims, the tenant always.
    #[test]
    fn access_token_claims() {
        let (out, s) = issued(&client(true, &[]), &["openid", "profile", "email"]);
        let a = payload(&out.access_token);
        assert_eq!(header(&out.access_token)["typ"], "at+jwt");
        assert_eq!(a["sub"], json!(s.user_id));
        assert_eq!(a["email"], "a@x.test");
        assert_eq!(a["preferred_username"], "a@x.test");
        assert_eq!(a["tenant_id"], json!(Uuid::from_u128(9)));
        assert_eq!(a["profile_name"], "Admin");
        assert_eq!(a["user_type"], "INTERNAL");
        assert_eq!(a["auth_method"], "internal");
        assert_eq!(a["scope"], json!(["openid", "profile", "email"]));
        assert!(a["nbf"].is_i64() && a["jti"].is_string());
    }

    #[test]
    fn no_token_without_tenant() {
        // The type makes a tenant-less issue impossible: `tenant_id` is a `Uuid`, not an Option.
        let (out, _) = issued(&client(true, &[]), &["openid"]);
        assert!(payload(&out.access_token)["tenant_id"].is_string());
    }

    /// The claims every ID token has, whatever the scope and the client's list.
    const ID_TOKEN_CLAIMS: [&str; 9] = ["iss", "sub", "aud", "azp", "auth_time", "at_hash", "iat", "exp", "jti"];

    /// C12 (claim decisions, Craig 2026-11-01): the code-flow ID token carries no scope claims,
    /// for any scope; userinfo serves them.
    #[test]
    fn no_scope_claims_in_the_id_token() {
        for scope in [
            &["openid"][..],
            &["openid", "email"],
            &["openid", "profile"],
            &["openid", "profile", "email"],
        ] {
            let (out, _) = issued(&client(true, &[]), scope);
            let id = payload(&out.id_token);
            let mut names: Vec<&str> = id.as_object().unwrap().keys().map(String::as_str).collect();
            names.sort_unstable();
            let mut expected: Vec<&str> = ID_TOKEN_CLAIMS.into_iter().chain(["nonce", "sid"]).collect();
            expected.sort_unstable();
            assert_eq!(names, expected, "{scope:?}");
        }
    }

    /// Claim decisions: `acr` only when asked (by `acr_values`, which sets `Issue::acr`).
    #[test]
    fn acr_only_when_asked() {
        let keys = SigningKeys::from_jwk_set(&jwk_set()).unwrap();
        let c = client(true, &[]);
        let s = subject();
        let scope = vec!["openid".to_owned()];
        let mut request = Issue {
            issuer: "https://auth.test/acme",
            tenant_id: Uuid::from_u128(9),
            client: &c,
            scope: &scope,
            subject: &s,
            auth_time: Timestamp::now(),
            nonce: None,
            sid: None,
            acr: None,
            amr: &[],
            issued_at: Timestamp::now(),
        };
        assert!(payload(&issue(&keys, &request).id_token).get("acr").is_none());
        request.acr = Some("password");
        assert_eq!(payload(&issue(&keys, &request).id_token)["acr"], "password");
    }

    fn with_amr(amr: &[String]) -> (Value, Value) {
        let keys = SigningKeys::from_jwk_set(&jwk_set()).unwrap();
        let c = client(true, &[]);
        let s = subject();
        let scope = vec!["openid".to_owned()];
        let out = issue(
            &keys,
            &Issue {
                issuer: "https://auth.test/acme",
                tenant_id: Uuid::from_u128(9),
                client: &c,
                scope: &scope,
                subject: &s,
                auth_time: Timestamp::now(),
                nonce: None,
                sid: None,
                acr: None,
                amr,
                issued_at: Timestamp::now(),
            },
        );
        (payload(&out.id_token), payload(&out.access_token))
    }

    /// kn-dev spec p5/05 C18: the session's `amr` per method and second factor, in order, no
    /// duplicates; an empty list is omitted.
    #[test]
    fn id_token_amr_per_second_factor() {
        use crate::core_client::sign_in::{OIDC_KIND, PASSWORD_KIND};
        use crate::mfa::SecondFactor;
        let v = |xs: &[&str]| xs.iter().map(|x| (*x).to_owned()).collect::<Vec<String>>();
        assert_eq!(session_amr(PASSWORD_KIND, None, &[]), v(&["pwd"]));
        assert_eq!(
            session_amr(PASSWORD_KIND, Some(SecondFactor::Totp), &[]),
            v(&["pwd", "otp", "mfa"])
        );
        assert_eq!(
            session_amr(PASSWORD_KIND, Some(SecondFactor::Enrolled), &[]),
            v(&["pwd", "otp", "mfa"])
        );
        assert_eq!(
            session_amr(PASSWORD_KIND, Some(SecondFactor::RecoveryCode), &[]),
            v(&["pwd", "mfa"])
        );
        assert!(session_amr(OIDC_KIND, None, &[]).is_empty());
        assert_eq!(
            session_amr(OIDC_KIND, Some(SecondFactor::Totp), &[]),
            v(&["otp", "mfa"])
        );
        assert_eq!(
            session_amr(OIDC_KIND, Some(SecondFactor::Idp), &v(&["hwk", "mfa"])),
            v(&["hwk", "mfa"])
        );
        let (id, _) = with_amr(&v(&["pwd", "otp", "mfa"]));
        assert_eq!(id["amr"], json!(["pwd", "otp", "mfa"]));
        let (id, _) = with_amr(&[]);
        assert!(id.get("amr").is_none());
    }

    /// kn-dev spec p5/05 C18: the access token keeps its own `auth_method`; the session's `amr`
    /// never reaches it.
    #[test]
    fn access_token_amr_is_unchanged() {
        let (_, plain) = with_amr(&[]);
        let (_, mfa) = with_amr(&["pwd".to_owned(), "otp".to_owned(), "mfa".to_owned()]);
        assert!(mfa.get("amr").is_none());
        assert_eq!(mfa["auth_method"], plain["auth_method"]);
        assert_eq!(mfa["auth_method"], AUTH_METHOD_INTERNAL);
    }

    /// C12, R17: the client's `idTokenClaims` list adds claims; the SPA lists today's 7.
    #[test]
    fn scope_driven_plus_client_list() {
        let (plain, _) = issued(&client(true, &["email"]), &["openid", "profile", "email"]);
        let id = payload(&plain.id_token);
        assert_eq!(id["email"], "a@x.test");
        assert!(id.get("name").is_none() && id.get("preferred_username").is_none());
        assert!(id.get("tenant_id").is_none());
        let spa = client(
            true,
            &[
                "email",
                "name",
                "preferred_username",
                "tenant_id",
                "profile_id",
                "user_type",
                "profile_name",
            ],
        );
        let (full, s) = issued(&spa, &["openid"]);
        let id = payload(&full.id_token);
        for k in [
            "email",
            "name",
            "preferred_username",
            "tenant_id",
            "profile_id",
            "user_type",
            "profile_name",
        ] {
            assert!(id.get(k).is_some(), "{k}");
        }
        assert_eq!(id["profile_id"], json!(s.profile_id));
        assert!(header(&full.id_token).get("typ").is_none());
        assert_eq!(id["at_hash"], json!(at_hash(&full.access_token)));
    }

    /// C34.
    #[test]
    fn api_access_client_gets_the_api_audience() {
        let (out, _) = issued(&client(true, &[]), &["openid"]);
        assert_eq!(payload(&out.access_token)["aud"], json!(["https://auth.test/acme/api"]));
    }

    #[test]
    fn client_without_api_access_gets_the_userinfo_audience() {
        let (out, _) = issued(&client(false, &[]), &["openid"]);
        assert_eq!(
            payload(&out.access_token)["aud"],
            json!(["https://auth.test/acme/userinfo"])
        );
    }

    #[test]
    fn client_id_claim_names_the_client() {
        let (out, _) = issued(&client(true, &[]), &["openid"]);
        assert_eq!(payload(&out.access_token)["client_id"], "spa");
    }

    #[test]
    fn id_token_aud_stays_the_client() {
        let (out, _) = issued(&client(true, &[]), &["openid"]);
        let id = payload(&out.id_token);
        assert_eq!(id["aud"], json!(["spa"]));
        assert_eq!(id["azp"], "spa");
    }

    /// C24: `sid` is a public UUID, not the cookie value.
    #[test]
    fn sid_is_not_the_cookie_value() {
        let (out, _) = issued(&client(true, &[]), &["openid"]);
        let sid = payload(&out.id_token)["sid"].as_str().unwrap().to_owned();
        assert!(Uuid::parse_str(&sid).is_ok());
    }

    /// Spec 10 finding 8.
    #[test]
    fn access_token_lifetime_is_at_most_one_day() {
        let mut c = client(true, &[]);
        c.access_token_ttl_seconds = 200_000;
        let (out, _) = issued(&c, &["openid"]);
        let a = payload(&out.access_token);
        assert!(a["exp"].as_i64().unwrap() - a["iat"].as_i64().unwrap() <= 86_400);
    }
}
