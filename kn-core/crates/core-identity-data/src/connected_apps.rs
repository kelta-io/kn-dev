//! The rules of `connected-apps` (kn-dev spec p5/08 C1–C3): a tenant's OAuth 2.0 clients.
//!
//! The defaults hook `connected-app-client-id` sets `clientId` at create (C2): `kca_` and 26
//! lower-case Crockford base32 characters of 128 random bits. The validator `connected-app-rules`
//! checks each `JSON` attribute against its kn-protocol schema (the pipeline does not, spec p2/23
//! §9) and the combinations that cannot work or would widen a token (C3), each at its pointer.
//! What the `permissions` name and who may give them (C13) are checked by core-modules'
//! `connected-app-grants`, and the session rule (C3a) by core-authz: both read the tenant's
//! catalog and the caller, which this crate does not.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_metadata::hooks::{DefaultsHook, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use futures::future::BoxFuture;
use serde_json::Value;
use url::Url;

/// The collection.
pub const COLLECTION: &str = "connected-apps";
/// The validator's name in the binding snapshot.
pub const RULES: &str = "connected-app-rules";
/// The defaults hook's name in the binding snapshot.
pub const CLIENT_ID_HOOK: &str = "connected-app-client-id";

/// Every app's `clientId` starts with it; no platform client's may (kn-identity's
/// `identity.clients` validator).
pub const CLIENT_ID_PREFIX: &str = "kca_";
/// The Crockford base32 alphabet, lower case (no `i`, `l`, `o`, `u`).
const CROCKFORD: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// `public` with `client_credentials`: a public client keeps no secret.
pub const PUBLIC_CLIENT_CREDENTIALS: &str = "PUBLIC_CLIENT_CREDENTIALS";
/// `refresh_token` without `authorization_code`.
pub const REFRESH_NEEDS_CODE: &str = "REFRESH_NEEDS_CODE";
/// A redirect URI list the grants do not allow, or a URI of the wrong form.
pub const REDIRECT_URIS: &str = "REDIRECT_URIS";
/// `client_credentials` without the `api` scope: a machine token that reaches nothing.
pub const MACHINE_NEEDS_API: &str = "MACHINE_NEEDS_API";
/// `openid`, `profile` or `email` without `authorization_code`.
pub const OIDC_SCOPE_NEEDS_CODE: &str = "OIDC_SCOPE_NEEDS_CODE";
/// Grants on an app no machine token uses.
pub const PERMISSIONS_NEED_MACHINE: &str = "PERMISSIONS_NEED_MACHINE";
/// `API_ACCESS` listed: every principal holds it.
pub const API_ACCESS_IMPLIED: &str = "API_ACCESS_IMPLIED";
/// `signInLinks` without `authorization_code` (kn-dev spec p5/11 → The connected app).
pub const SIGN_IN_LINKS_NEED_CODE: &str = "SIGN_IN_LINKS_NEED_CODE";
/// `signInLinks` without an `https` or literal-loopback `http` redirect URI, or with a redirect URI
/// whose query holds `code`, `state` or `iss`.
pub const SIGN_IN_LINKS_NEED_WEB_REDIRECT: &str = "SIGN_IN_LINKS_NEED_WEB_REDIRECT";
/// `selfSignup` without `signInLinks`.
pub const SIGNUP_NEEDS_SIGN_IN_LINKS: &str = "SIGNUP_NEEDS_SIGN_IN_LINKS";
/// A `signupProfile` that is missing, a service profile or holds a setup-grade permission.
pub const SIGNUP_PROFILE_INVALID: &str = "SIGNUP_PROFILE_INVALID";
/// A `signupProfile` without `selfSignup`.
pub const SIGNUP_PROFILE_NEEDS_SIGNUP: &str = "SIGNUP_PROFILE_NEEDS_SIGNUP";
/// An `initiateLoginUri` of the wrong form, or of no redirect URI's origin.
pub const INITIATE_LOGIN_URI: &str = "INITIATE_LOGIN_URI";
/// `firstParty` without a public `authorization_code` app (kn-dev spec p10/15 R1).
pub const FIRST_PARTY_NEEDS_PUBLIC_CODE: &str = "FIRST_PARTY_NEEDS_PUBLIC_CODE";
/// `requireDpop` without a public app with `authorization_code` and `refresh_token` (R2).
pub const REQUIRE_DPOP_NEEDS_PUBLIC_REFRESH: &str = "REQUIRE_DPOP_NEEDS_PUBLIC_REFRESH";
/// `browserSessionBound: false` without `requireDpop` (R3).
pub const SESSION_UNBOUND_NEEDS_DPOP: &str = "SESSION_UNBOUND_NEEDS_DPOP";
/// `realtime` without `firstParty` (R11).
pub const REALTIME_NEEDS_FIRST_PARTY: &str = "REALTIME_NEEDS_FIRST_PARTY";
/// `signsDocuments` without `firstParty` (kn-dev spec p6/17 R18).
pub const SIGNS_DOCUMENTS_NEEDS_FIRST_PARTY: &str = "SIGNS_DOCUMENTS_NEEDS_FIRST_PARTY";
/// The profile a `signupProfile` of null means.
pub const DEFAULT_SIGNUP_PROFILE: &str = "Portal User";
/// The redirect URI query members a sign-in link's redemption answers with (RFC 6749 §4.1.2,
/// RFC 9207): a redirect URI that already holds one would collide.
const ANSWER_PARAMETERS: [&str; 3] = ["code", "state", "iss"];

/// The `$id` of each `JSON` attribute's schema, by attribute.
pub const SCHEMAS: [(&str, &str); 4] = [
    (
        "grantTypes",
        "https://schemas.kelta.io/kn-protocol/schemas/identity/connected-app-grant-types.v1.schema.json",
    ),
    (
        "redirectUris",
        "https://schemas.kelta.io/kn-protocol/schemas/identity/connected-app-redirect-uris.v1.schema.json",
    ),
    (
        "scopes",
        "https://schemas.kelta.io/kn-protocol/schemas/identity/connected-app-scopes.v1.schema.json",
    ),
    (
        "permissions",
        "https://schemas.kelta.io/kn-protocol/schemas/identity/connected-app-permissions.v1.schema.json",
    ),
];

/// The scopes only the code flow issues (they are the ID token's and userinfo's).
pub const OIDC_SCOPES: [&str; 3] = ["openid", "profile", "email"];
/// The longest redirect URI, in characters.
pub const MAX_REDIRECT_URI_CHARS: usize = 2000;

/// A new `clientId`: `kca_` and 128 random bits in 26 Crockford base32 characters.
pub fn new_client_id() -> Result<String, WriteError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| WriteError::Internal(format!("no randomness for a client id: {e}")))?;
    Ok(client_id_of(u128::from_be_bytes(bytes)))
}

/// The `clientId` spelling of `bits`.
fn client_id_of(bits: u128) -> String {
    let mut id = String::with_capacity(30);
    id.push_str(CLIENT_ID_PREFIX);
    for i in 0..26u32 {
        // 26 × 5 = 130 bits: the first character carries the top 3.
        let shift = 125i32 - 5 * i as i32;
        let index = if shift >= 0 {
            (bits >> shift) & 31
        } else {
            (bits << -shift) & 31
        };
        id.push(CROCKFORD[index as usize] as char);
    }
    id
}

/// Whether `value` is an app's `clientId` shape.
pub fn is_client_id(value: &str) -> bool {
    value
        .strip_prefix(CLIENT_ID_PREFIX)
        .is_some_and(|rest| rest.len() == 26 && rest.bytes().all(|b| CROCKFORD.contains(&b)))
}

/// A redirect URI's problem for an app of type `public` or not (C3), or `None`. The rule is the
/// one kn-protocol's `connected-app-redirect-uri-vectors.json` pins for kn-core and kn-identity.
pub fn redirect_problem(raw: &str, public: bool) -> Option<&'static str> {
    if raw.chars().count() > MAX_REDIRECT_URI_CHARS {
        return Some("must be at most 2000 characters");
    }
    if raw.contains('*') {
        return Some("must not hold *");
    }
    if raw.contains('#') {
        return Some("must not hold a fragment");
    }
    let Ok(url) = Url::parse(raw) else {
        return Some("must be an absolute URI");
    };
    match url.scheme() {
        "https" => {}
        "http" if literal_loopback(&url) => {}
        "http" => return Some("http only on the literal loopback 127.0.0.1 or [::1]"),
        scheme if public && private_use(scheme) => {}
        _ => return Some("must be https, http on 127.0.0.1 or [::1], or a reverse-domain scheme of a public app"),
    }
    if !url.username().is_empty() || url.password().is_some() || authority(raw).contains('@') {
        return Some("must not hold userinfo");
    }
    odd_spelling(raw)
}

/// `127.0.0.1` or `[::1]`, never a name (spec p1/09a finding 19).
fn literal_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
        Some(url::Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST,
        _ => false,
    }
}

/// A private-use scheme of reverse-domain form (RFC 8252 §7.1): a dot, lower case.
fn private_use(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && scheme.contains('.')
        && !scheme.ends_with('.')
        && scheme
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '.' | '-'))
}

/// The authority of an absolute URI as written (between `//` and the next `/`, `?` or `#`).
fn authority(raw: &str) -> &str {
    let Some(rest) = raw.split_once("//").map(|(_, r)| r) else {
        return "";
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &rest[..end]
}

/// The spellings a redirect URI must not have rather than be normalized from (spec p1/09a
/// finding 19): upper case in the scheme or host, a default port, a trailing-dot host, a
/// backslash, an encoded slash or dot, a dot segment.
fn odd_spelling(raw: &str) -> Option<&'static str> {
    let scheme = raw.split_once(':').map_or("", |(s, _)| s);
    if scheme.chars().any(|c| c.is_ascii_uppercase()) {
        return Some("must not hold an upper-case scheme");
    }
    let authority = authority(raw);
    if authority.chars().any(|c| c.is_ascii_uppercase()) {
        return Some("must not hold an upper-case host");
    }
    let (host, port) = if authority.starts_with('[') {
        match authority.split_once(']') {
            Some((h, rest)) => (h, rest.strip_prefix(':')),
            None => (authority, None),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if host.ends_with('.') {
        return Some("must not hold a trailing-dot host");
    }
    if let Some(port) = port {
        let default = match scheme {
            "http" => "80",
            "https" => "443",
            _ => "",
        };
        if port.is_empty() || port == default || port.starts_with('0') {
            return Some("must not hold a default port");
        }
    }
    if raw.contains('\\') {
        return Some("must not hold a backslash");
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") || lower.contains("%2e") {
        return Some("must not hold an encoded slash or dot");
    }
    let start = raw.split_once("//").map_or_else(
        || scheme.len() + 1,
        |(s, rest)| s.len() + 2 + rest.find(['/', '?', '#']).unwrap_or(rest.len()),
    );
    let path = raw.get(start..).unwrap_or("").split(['?', '#']).next().unwrap_or("");
    if path.split('/').any(|segment| segment == "." || segment == "..") {
        return Some("must not hold a dot segment");
    }
    None
}

fn strings<'a>(record: &'a Record, name: &str) -> BTreeSet<&'a str> {
    record
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Every problem of an app as it would be stored (C1, C3): the shape of each `JSON` attribute,
/// then, when the shapes hold, the combinations, each at its pointer. Nothing reads the store.
pub fn problems(record: &Record) -> Vec<FieldError> {
    let null = Value::Null;
    let mut errors = Vec::new();
    for (name, id) in SCHEMAS {
        let value = record.get(name).unwrap_or(&null);
        errors.extend(core_metadata::theme::shape(name, id, value));
    }
    if !errors.is_empty() {
        return errors;
    }
    let public = record.get("clientType").and_then(Value::as_str) == Some("public");
    let grants = strings(record, "grantTypes");
    let scopes = strings(record, "scopes");
    let code = grants.contains("authorization_code");
    let machine = grants.contains("client_credentials");
    if public && machine {
        errors.push(FieldError::new(
            "grantTypes",
            PUBLIC_CLIENT_CREDENTIALS,
            "A public app cannot use client_credentials: it keeps no secret".to_owned(),
        ));
    }
    if grants.contains("refresh_token") && !code {
        errors.push(FieldError::new(
            "grantTypes",
            REFRESH_NEEDS_CODE,
            "refresh_token needs authorization_code".to_owned(),
        ));
    }
    let uris: Vec<&str> = record
        .get("redirectUris")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if code && uris.is_empty() {
        errors.push(FieldError::new(
            "redirectUris",
            REDIRECT_URIS,
            "authorization_code needs 1 to 10 redirect URIs".to_owned(),
        ));
    }
    if !code && !uris.is_empty() {
        errors.push(FieldError::new(
            "redirectUris",
            REDIRECT_URIS,
            "Only an app with authorization_code has redirect URIs".to_owned(),
        ));
    }
    for (i, uri) in uris.iter().enumerate() {
        if let Some(problem) = redirect_problem(uri, public) {
            errors.push(FieldError::new(
                &format!("redirectUris/{i}"),
                REDIRECT_URIS,
                format!("The redirect URI {problem}"),
            ));
        }
    }
    if machine && !scopes.contains("api") {
        errors.push(FieldError::new(
            "scopes",
            MACHINE_NEEDS_API,
            "client_credentials needs the api scope".to_owned(),
        ));
    }
    if !code && OIDC_SCOPES.iter().any(|s| scopes.contains(s)) {
        errors.push(FieldError::new(
            "scopes",
            OIDC_SCOPE_NEEDS_CODE,
            "openid, profile and email need authorization_code".to_owned(),
        ));
    }
    let permissions = record.get("permissions").unwrap_or(&null);
    let any = ["system", "objects", "fields"].iter().any(|list| {
        permissions
            .get(list)
            .and_then(Value::as_array)
            .is_some_and(|l| !l.is_empty())
    });
    if any && !machine {
        errors.push(FieldError::new(
            "permissions",
            PERMISSIONS_NEED_MACHINE,
            "Only an app with client_credentials holds grants".to_owned(),
        ));
    }
    errors.extend(permission_shape(permissions));
    errors.extend(portal_problems(record, code, public, &uris));
    errors.extend(app_profile_problems(record, code, public, &grants));
    errors
}

/// The customer-app members' rules (kn-dev spec p10/15 R1, R2, R3, R11), each at its pointer.
/// A member that is absent is its default: `false`, and `true` for `browserSessionBound`.
fn app_profile_problems(record: &Record, code: bool, public: bool, grants: &BTreeSet<&str>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let first_party = flag(record, "firstParty");
    if first_party && !(public && code) {
        errors.push(FieldError::new(
            "firstParty",
            FIRST_PARTY_NEEDS_PUBLIC_CODE,
            "firstParty needs a public app with authorization_code".to_owned(),
        ));
    }
    let dpop = flag(record, "requireDpop");
    if dpop && !(public && code && grants.contains("refresh_token")) {
        errors.push(FieldError::new(
            "requireDpop",
            REQUIRE_DPOP_NEEDS_PUBLIC_REFRESH,
            "requireDpop needs a public app with authorization_code and refresh_token".to_owned(),
        ));
    }
    let unbound = record.get("browserSessionBound").and_then(Value::as_bool) == Some(false);
    if unbound && !dpop {
        errors.push(FieldError::new(
            "browserSessionBound",
            SESSION_UNBOUND_NEEDS_DPOP,
            "A grant that is not tied to a browser session needs requireDpop".to_owned(),
        ));
    }
    if flag(record, "realtime") && !first_party {
        errors.push(FieldError::new(
            "realtime",
            REALTIME_NEEDS_FIRST_PARTY,
            "realtime needs firstParty".to_owned(),
        ));
    }
    if flag(record, "signsDocuments") && !first_party {
        errors.push(FieldError::new(
            "signsDocuments",
            SIGNS_DOCUMENTS_NEEDS_FIRST_PARTY,
            "signsDocuments needs firstParty".to_owned(),
        ));
    }
    errors
}

fn flag(record: &Record, name: &str) -> bool {
    record.get(name).and_then(Value::as_bool).unwrap_or(false)
}

/// The portal fields' rules that read no store (kn-dev spec p5/11 → The connected app): whether
/// `signupProfile` names an eligible profile is [`signup_profile_eligible`]'s.
fn portal_problems(record: &Record, code: bool, public: bool, uris: &[&str]) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let links = flag(record, "signInLinks");
    if links && !code {
        errors.push(FieldError::new(
            "signInLinks",
            SIGN_IN_LINKS_NEED_CODE,
            "Sign-in links need authorization_code".to_owned(),
        ));
    } else if links {
        let parsed: Vec<Url> = uris
            .iter()
            .filter(|uri| redirect_problem(uri, public).is_none())
            .filter_map(|uri| Url::parse(uri).ok())
            .collect();
        let web = parsed
            .iter()
            .any(|url| url.scheme() == "https" || (url.scheme() == "http" && literal_loopback(url)));
        let colliding = parsed.iter().any(|url| {
            url.query_pairs()
                .any(|(key, _)| ANSWER_PARAMETERS.contains(&key.as_ref()))
        });
        if !web {
            errors.push(FieldError::new(
                "signInLinks",
                SIGN_IN_LINKS_NEED_WEB_REDIRECT,
                "Sign-in links need an https redirect URI, or http on 127.0.0.1 or [::1]".to_owned(),
            ));
        } else if colliding {
            errors.push(FieldError::new(
                "signInLinks",
                SIGN_IN_LINKS_NEED_WEB_REDIRECT,
                "A redirect URI of sign-in links must not hold code, state or iss in its query".to_owned(),
            ));
        }
    }
    let signup = flag(record, "selfSignup");
    if signup && !links {
        errors.push(FieldError::new(
            "selfSignup",
            SIGNUP_NEEDS_SIGN_IN_LINKS,
            "Self-signup needs signInLinks".to_owned(),
        ));
    }
    if !signup && record.get("signupProfile").is_some_and(|v| !v.is_null()) {
        errors.push(FieldError::new(
            "signupProfile",
            SIGNUP_PROFILE_NEEDS_SIGNUP,
            "A signup profile is set only with selfSignup".to_owned(),
        ));
    }
    if let Some(raw) = record.get("initiateLoginUri").and_then(Value::as_str)
        && let Some(problem) = initiate_login_problem(raw, uris)
    {
        errors.push(FieldError::new(
            "initiateLoginUri",
            INITIATE_LOGIN_URI,
            format!("The initiate login URI {problem}"),
        ));
    }
    errors
}

/// An `initiateLoginUri`'s problem, or `None` (kn-dev spec p5/11; OIDC Registration's
/// `initiate_login_uri`): `https`, or `http` on a literal loopback IP; no fragment, no userinfo;
/// the origin of one of `redirect_uris`.
pub fn initiate_login_problem(raw: &str, redirect_uris: &[&str]) -> Option<&'static str> {
    if raw.chars().count() > MAX_REDIRECT_URI_CHARS {
        return Some("must be at most 2000 characters");
    }
    if raw.contains('#') {
        return Some("must not hold a fragment");
    }
    let Ok(url) = Url::parse(raw) else {
        return Some("must be an absolute URI");
    };
    match url.scheme() {
        "https" => {}
        "http" if literal_loopback(&url) => {}
        _ => return Some("must be https, or http on 127.0.0.1 or [::1]"),
    }
    if !url.username().is_empty() || url.password().is_some() || authority(raw).contains('@') {
        return Some("must not hold userinfo");
    }
    let origin = url.origin();
    let same = redirect_uris
        .iter()
        .filter_map(|uri| Url::parse(uri).ok())
        .any(|uri| uri.origin() == origin);
    if !same {
        return Some("must have the origin of one of the redirect URIs");
    }
    None
}

/// Whether profile `name` of the transaction's tenant may be a signup profile (kn-dev spec p5/11):
/// it exists, is not a service profile and holds no setup-grade permission. Its id when it may.
pub async fn signup_profile_eligible(tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<uuid::Uuid>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let query = sqlx::query_scalar::<_, uuid::Uuid>(ELIGIBLE_SIGNUP_PROFILE)
        .bind(tenant.as_uuid())
        .bind(name);
    Ok(match tx {
        Tx::Tenant(tx) => query.fetch_optional(tx.conn()).await?,
        Tx::PlatformFor(tx, _) | Tx::Platform(tx) => query.fetch_optional(tx.conn()).await?,
    })
}

/// The eligible profile named `$2` (see [`signup_profile_eligible`]).
pub const ELIGIBLE_SIGNUP_PROFILE: &str = "SELECT p.id FROM profile p WHERE p.tenant_id = $1 AND p.name = $2 \
     AND NOT p.service_principal AND NOT EXISTS (SELECT 1 FROM profile_system_permission g \
     JOIN permission m ON m.tenant_id = g.tenant_id AND m.name = g.permission_name \
     WHERE g.tenant_id = p.tenant_id AND g.profile_id = p.id AND m.setup_grade)";

/// The code checks of `permissions` beside its schema (spec p4/02 C15a's): `API_ACCESS` is
/// implied, and one entry per collection and per field.
fn permission_shape(permissions: &Value) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let list = |name: &str| {
        permissions
            .get(name)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    for (i, name) in list("system").iter().enumerate() {
        if name.as_str() == Some("API_ACCESS") {
            errors.push(FieldError::new(
                &format!("permissions/system/{i}"),
                API_ACCESS_IMPLIED,
                "API_ACCESS is always held and is never listed".to_owned(),
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for (i, entry) in list("objects").iter().enumerate() {
        let collection = entry
            .get("collection")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if !seen.insert(collection.clone()) {
            errors.push(FieldError::new(
                &format!("permissions/objects/{i}/collection"),
                "unique",
                format!("{collection} is listed twice"),
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for (i, entry) in list("fields").iter().enumerate() {
        let key = (
            entry
                .get("collection")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            entry
                .get("field")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        );
        if !seen.insert(key.clone()) {
            errors.push(FieldError::new(
                &format!("permissions/fields/{i}/field"),
                "unique",
                format!("{}.{} is listed twice", key.0, key.1),
            ));
        }
    }
    errors
}

/// Sets `clientId` at create (C2). A body that names it was refused before this stage
/// (`systemMaintained`).
#[derive(Debug, Default)]
pub struct ClientId;

impl DefaultsHook for ClientId {
    fn fill<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if record.get("clientId").is_none_or(Value::is_null) {
                record.insert("clientId".into(), Value::String(new_client_id()?));
            }
            Ok(())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// The `connected-app-rules` validator: [`problems`].
#[derive(Debug, Default)]
pub struct Rules;

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            let mut errors = problems(after);
            // Kn-dev spec p5/11: a named signup profile is checked against the store, in the
            // write's transaction, only once its shape and `selfSignup` hold.
            if flag(after, "selfSignup")
                && !errors.iter().any(|e| e.field.as_deref() == Some("signupProfile"))
                && let Some(name) = after.get("signupProfile").and_then(Value::as_str)
                && signup_profile_eligible(tx, name).await?.is_none()
            {
                errors.push(FieldError::new(
                    "signupProfile",
                    SIGNUP_PROFILE_INVALID,
                    "The signup profile must be an existing profile that is not a service profile and holds no \
                     setup-grade permission"
                        .to_owned(),
                ));
            }
            Ok(errors)
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // An update judges the merged record: every attribute the rules read.
        [
            "clientType",
            "grantTypes",
            "redirectUris",
            "scopes",
            "permissions",
            "signInLinks",
            "selfSignup",
            "signupProfile",
            "initiateLoginUri",
            "firstParty",
            "requireDpop",
            "browserSessionBound",
            "realtime",
            "signsDocuments",
        ]
        .iter()
        .map(|name| StoredRead::new(Trigger::AnyUpdate, collection.name(), name))
        .collect()
    }
}

/// Binds the defaults and the validator on `connected-apps`.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    builder
        .defaults(COLLECTION, CLIENT_ID_HOOK, Arc::new(ClientId))
        .validator(COLLECTION, RULES, Arc::new(Rules))
}

#[cfg(test)]
mod tests;
