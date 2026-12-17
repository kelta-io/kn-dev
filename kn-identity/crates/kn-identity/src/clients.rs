//! Clients (`identity.clients`, spec p1/09a → Clients) and the redirect URI rules.
//!
//! A client is data: the platform setting holds the list, and every replica reads it from its
//! settings registry (rule 3). The validator here is the one the setting's hook runs (refusing a
//! bad write) and the one the reader runs (dropping a client that fails it, with an ERROR line,
//! so a value written before a rule existed cannot weaken the provider).

use std::collections::BTreeSet;

use ::url::Url;
use serde::{Deserialize, Serialize};

pub mod url;

/// The longest access-token lifetime: the edge refuses a longer one (spec 10 check 8a).
pub const MAX_ACCESS_TTL_SECONDS: u64 = 86_400;
/// The longest access-token lifetime of a client with refresh tokens (spec 09b).
pub const MAX_REFRESHING_ACCESS_TTL_SECONDS: u64 = 3_600;
/// The shortest token lifetime.
pub const MIN_TTL_SECONDS: u64 = 60;

/// `public` (auth method `none`) or `confidential` (a secret in `identity.client_secret`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClientType {
    /// No secret; PKCE required.
    Public,
    /// A secret set with `kn identity-client-secret`.
    Confidential,
}

/// A confidential client's token-endpoint authentication method.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    /// HTTP Basic, form-encoded id and secret.
    ClientSecretBasic,
    /// `client_id` and `client_secret` in the form body.
    ClientSecretPost,
}

/// A client's redirect URI rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RedirectRule {
    /// A string equal to one of `redirectUris`.
    Exact,
    /// `exact`, or the origin of one of `redirectUris` with path `/{slug}/auth/callback`.
    OriginTenantCallback,
    /// `http://127.0.0.1` or `http://[::1]`, any port, path `/{slug}/auth/callback`.
    LoopbackTenantCallback,
    /// `<app scheme>:/{slug}/auth/callback` exactly, for an app scheme derived from the platform's
    /// `native.apple.app-ids` and `native.android.app-ids` (kn-dev spec p8/03 R3, RFC 8252 §7.1).
    NativeAppScheme,
}

/// 09b's post-logout redirect rule; 09a validates it only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PostLogoutRule {
    /// A string equal to one of `postLogoutRedirectUris`.
    Exact,
    /// Any path and query on the origin of a redirect or post-logout URI.
    RedirectOrigin,
}

fn yes() -> bool {
    true
}

/// One client definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Client {
    /// The `client_id`.
    pub client_id: String,
    /// Display name.
    pub name: String,
    /// Public or confidential.
    #[serde(rename = "type")]
    pub client_type: ClientType,
    /// The methods a confidential client may use.
    #[serde(default)]
    pub token_endpoint_auth_methods: Vec<AuthMethod>,
    /// The redirect URI rule.
    pub redirect_rule: RedirectRule,
    /// The rule's URIs.
    #[serde(default)]
    pub redirect_uris: Vec<String>,
    /// The allowed scopes.
    pub scopes: Vec<String>,
    /// PKCE required; `true` unless a confidential client sets `false`.
    #[serde(default = "yes")]
    pub require_pkce: bool,
    /// Access-token lifetime.
    pub access_token_ttl_seconds: u64,
    /// ID-token lifetime.
    pub id_token_ttl_seconds: u64,
    /// The access token's `aud` is `I/api` (else `I/userinfo`).
    #[serde(default)]
    pub api_access: bool,
    /// ID-token claims beyond the scope's.
    #[serde(default)]
    pub id_token_claims: Vec<String>,
    /// 09b: refresh tokens.
    #[serde(default)]
    pub refresh_tokens: bool,
    /// 09b: the post-logout redirect rule.
    #[serde(default)]
    pub post_logout_redirect_rule: Option<PostLogoutRule>,
    /// 09b: post-logout URIs.
    #[serde(default)]
    pub post_logout_redirect_uris: Vec<String>,
    /// 09b: the refresh token travels only in a cookie.
    #[serde(default)]
    pub refresh_token_cookie: bool,
    /// The platform's own client (kn-dev spec p5/01 C8 (11)): its unnarrowed access tokens may be
    /// the source of a delegated token. Seeded `true` for `kelta-platform` and `kelta-cli` only.
    #[serde(default)]
    pub first_party: bool,
    /// Every use of the client's refresh tokens, and its code redemption, needs a DPoP proof
    /// (kn-dev spec p8/03 R4, R6–R8).
    #[serde(default)]
    pub require_dpop: bool,
    /// The client may use the device authorization grant (kn-dev spec p8/03 R16–R19).
    #[serde(default)]
    pub device_grant: bool,
    /// A grant of the client records the browser session it came from (kn-dev spec p8/03 R11):
    /// `true` for every client but the native one.
    #[serde(default = "yes")]
    pub browser_session_bound: bool,
    /// The connected app this client was mapped from (kn-dev spec p5/08 C9); none for a client of
    /// `identity.clients`, which can never set it.
    #[serde(skip)]
    pub app: Option<AppLink>,
    /// The code flow asks the user before a code (kn-dev spec p5/09 C1, C3): a connected app's
    /// `requireConsent`. Never set for a client of `identity.clients` (R5).
    #[serde(skip)]
    pub consent: bool,
    /// The URL client this client was built from (kn-dev spec p8/07 C7): its `client_id` is the
    /// document's URL. Never set for a client of `identity.clients` or a connected app.
    #[serde(skip)]
    pub url: Option<UrlLink>,
}

/// What a client built from a client ID metadata document keeps of it (kn-dev spec p8/07 C9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlLink {
    /// The ASCII host of the `client_id`, shown as the publisher.
    pub host: String,
    /// The document's `client_name`, the publisher's own claim.
    pub name: String,
}

/// What a client mapped from a connected app keeps of it (kn-dev spec p5/08 C9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppLink {
    /// The app's id (the item's).
    pub app_id: uuid::Uuid,
    /// Its tenant: an app is a client only at its own tenant's issuer.
    pub tenant_id: uuid::Uuid,
    /// Its name, for the audit target.
    pub name: String,
    /// The app's `SERVICE` principal, once it has `client_credentials`.
    pub principal_id: Option<uuid::Uuid>,
    /// Its grant types.
    pub grant_types: Vec<String>,
    /// A public app's literal-loopback `http` redirect URIs match on any port (RFC 8252 §7.3).
    pub loopback_any_port: bool,
    /// What the app is for, shown on the consent page (kn-dev spec p5/09 C7).
    pub description: Option<String>,
    /// The app's refresh idle limit in seconds: shortens the tenant's, never lengthens it (kn-dev
    /// spec p10/15 R5).
    pub refresh_idle_seconds: Option<u64>,
    /// The app's refresh family age limit in seconds, shortening the tenant's (R5).
    pub refresh_max_age_seconds: Option<u64>,
}

impl AppLink {
    /// Whether the app lists `grant_type`.
    pub fn allows_grant(&self, grant_type: &str) -> bool {
        self.grant_types.iter().any(|g| g == grant_type)
    }
}

/// The scopes that only choose what userinfo and the ID token say about the user: none of them
/// narrows what the access token may reach at the API (kn-dev spec p5/01 C8 (11)).
pub const IDENTITY_SCOPES: [&str; 3] = ["openid", "profile", "email"];

impl Client {
    /// Whether an access token of this client with `scope` reaches the API as the user's whole
    /// self (kn-dev spec p5/01 C8 (11)): the client's tokens carry `aud` `I/api` and the scope
    /// holds nothing beyond [`IDENTITY_SCOPES`]. A narrowed token is never a delegation source.
    pub fn is_unnarrowed(&self, scope: &[String]) -> bool {
        self.api_access && scope.iter().all(|s| IDENTITY_SCOPES.contains(&s.as_str()))
    }

    /// The longest lifetime of this client's tokens, in seconds: the redeemed code's TTL.
    pub fn longest_token_ttl(&self) -> u64 {
        self.access_token_ttl_seconds.max(self.id_token_ttl_seconds)
    }

    /// Whether `method` authenticates this client at the token endpoint.
    pub fn allows(&self, method: AuthMethod) -> bool {
        self.client_type == ClientType::Confidential && self.token_endpoint_auth_methods.contains(&method)
    }
}

/// `localhost`, `*.localhost`, `127.0.0.1` or `[::1]` (finding 20 and spec 11's `*.localhost`).
fn is_loopback_redirect_host(url: &Url) -> bool {
    match url.host() {
        Some(::url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
        Some(::url::Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
        Some(::url::Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST,
        None => false,
    }
}

/// A configured redirect or post-logout URI's problem: not absolute, not `https` (`http` only on
/// a loopback host), a fragment, userinfo, `*`, or a spelling the tenant-callback rules refuse.
pub fn uri_problem(raw: &str) -> Option<String> {
    if raw.contains('*') {
        return Some("must not hold *".into());
    }
    if raw.contains('#') {
        return Some("must not hold a fragment".into());
    }
    let Ok(url) = Url::parse(raw) else {
        return Some("must be an absolute URI".into());
    };
    match url.scheme() {
        "https" => {}
        "http" if is_loopback_redirect_host(&url) => {}
        _ => return Some("must be https (http only on localhost, *.localhost, 127.0.0.1 or [::1])".into()),
    }
    if !url.username().is_empty() || url.password().is_some() || raw_authority(raw).contains('@') {
        return Some("must not hold userinfo".into());
    }
    if odd_spelling(raw).is_some() {
        return Some("must not hold an upper-case scheme or host, a default port, a trailing-dot host, a backslash, an encoded slash or a dot segment".into());
    }
    None
}

/// The `client_id` of the service tokens kn-identity mints for module principals at the internal
/// JWT bearer grant (kn-dev spec p4/02 C21). It is no client of `identity.clients`: the validator
/// refuses it, so no relying party can sign in or refresh as it.
pub const MODULE_HOST_CLIENT: &str = "kn-module-host";

/// The `client_id` of a staff impersonation's token and grant (kn-dev spec p10/14 R41). Like
/// [`MODULE_HOST_CLIENT`] it is no client of `identity.clients`: no relying party can sign in or
/// refresh as it, and the token has no refresh token, cookie or consent.
pub const IMPERSONATION_CLIENT: &str = "kn-impersonation";

/// The client ids kn-identity keeps for itself, compared without case.
pub const RESERVED_CLIENT_IDS: [&str; 2] = [MODULE_HOST_CLIENT, IMPERSONATION_CLIENT];

/// The prefix of every connected app's `clientId` (kn-dev spec p5/08 C2): no client of
/// `identity.clients` may start with it, compared without case, so an app id never names one.
pub const RESERVED_CLIENT_PREFIX: &str = "kca_";

/// Every problem of `clients`, one line each, naming the client id: what the validator hook
/// refuses (finding 20; spec 09b findings 5 and 16; spec 10 finding 8; spec 11 X16; kn-dev spec
/// p4/02 C21's reserved ids).
pub fn problems(clients: &[Client]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for client in clients {
        let id = &client.client_id;
        let mut report = |problem: String| problems.push(format!("client {id}: {problem}"));
        if !seen.insert(id.clone()) {
            report("the clientId is used twice".into());
        }
        if RESERVED_CLIENT_IDS
            .iter()
            .any(|reserved| id.eq_ignore_ascii_case(reserved))
        {
            report("the clientId is reserved".into());
        }
        if id.len() >= RESERVED_CLIENT_PREFIX.len()
            && id.as_bytes()[..RESERVED_CLIENT_PREFIX.len()].eq_ignore_ascii_case(RESERVED_CLIENT_PREFIX.as_bytes())
        {
            report("the clientId prefix kca_ is reserved for connected apps".into());
        }
        if id.contains([':', '/']) {
            report("the clientId must not hold ':' or '/' (kn-dev spec p8/07 C7: a URL is a URL client)".into());
        }
        if client.client_type == ClientType::Public {
            if !client.require_pkce {
                report("a public client must require PKCE".into());
            }
            if !client.token_endpoint_auth_methods.is_empty() {
                report("a public client has no token endpoint auth methods".into());
            }
        } else if client.token_endpoint_auth_methods.is_empty() {
            report("a confidential client needs at least one token endpoint auth method".into());
        }
        if matches!(
            client.redirect_rule,
            RedirectRule::Exact | RedirectRule::OriginTenantCallback
        ) && client.redirect_uris.is_empty()
        {
            report("the redirect rule needs at least one redirect URI".into());
        }
        for uri in client.redirect_uris.iter().chain(&client.post_logout_redirect_uris) {
            if let Some(problem) = uri_problem(uri) {
                report(format!("redirect URI {uri}: {problem}"));
            }
        }
        if !client.scopes.iter().any(|s| s == "openid") {
            report("the scopes must include openid".into());
        }
        for (name, ttl) in [
            ("accessTokenTtlSeconds", client.access_token_ttl_seconds),
            ("idTokenTtlSeconds", client.id_token_ttl_seconds),
        ] {
            if !(MIN_TTL_SECONDS..=MAX_ACCESS_TTL_SECONDS).contains(&ttl) {
                report(format!("{name} must be 60 to 86400"));
            }
        }
        if client.refresh_tokens && client.access_token_ttl_seconds > MAX_REFRESHING_ACCESS_TTL_SECONDS {
            report("accessTokenTtlSeconds must be at most 3600 with refreshTokens".into());
        }
        if client.post_logout_redirect_rule == Some(PostLogoutRule::Exact)
            && client.post_logout_redirect_uris.is_empty()
        {
            report("postLogoutRedirectRule exact needs a postLogoutRedirectUris entry".into());
        }
        if client.refresh_token_cookie && (!client.refresh_tokens || client.client_type != ClientType::Public) {
            report("refreshTokenCookie needs refreshTokens on a public client".into());
        }
        // kn-dev spec p8/03 R2.
        let public = client.client_type == ClientType::Public;
        if client.redirect_rule == RedirectRule::NativeAppScheme
            && (!public
                || !client.require_dpop
                || !client.refresh_tokens
                || client.refresh_token_cookie
                || !client.redirect_uris.is_empty())
        {
            report(
                "native-app-scheme needs a public client with requireDpop and refreshTokens, no refreshTokenCookie and no redirectUris"
                    .into(),
            );
        }
        if client.device_grant && (!public || !client.require_dpop || !client.refresh_tokens) {
            report("deviceGrant needs a public client with requireDpop and refreshTokens".into());
        }
        if client.require_dpop && !public {
            report("requireDpop needs a public client".into());
        }
        if !client.browser_session_bound && !client.require_dpop {
            report("browserSessionBound false needs requireDpop".into());
        }
    }
    problems
}

/// The app schemes of the platform's app ids (kn-dev spec p8/03 R3): each `<TEAMID>.<bundle id>`
/// of `apple` gives its bundle id, each package name of `android` itself, lower-cased. A scheme
/// that is no reverse domain name (`^[a-z][a-z0-9.+-]*$` with a `.`) is skipped with an ERROR line.
pub fn native_schemes<'a>(
    apple: impl IntoIterator<Item = &'a str>,
    android: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let mut schemes = Vec::new();
    let apple = apple
        .into_iter()
        .map(|id| ("native.apple.app-ids", id.split_once('.').map(|(_, bundle)| bundle)));
    let android = android.into_iter().map(|id| ("native.android.app-ids", Some(id)));
    for (setting, scheme) in apple.chain(android) {
        let Some(scheme) = scheme.map(str::to_ascii_lowercase).filter(|s| is_app_scheme(s)) else {
            tracing::error!(setting, "an app id gives no app scheme; skipped");
            continue;
        };
        if !schemes.contains(&scheme) {
            schemes.push(scheme);
        }
    }
    schemes
}

fn is_app_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '+' | '-'))
        && scheme.contains('.')
}

/// The clients of a setting value: those that parse and pass [`problems`]. Each one left out is
/// logged at ERROR with its problems (never a secret: the setting holds none).
pub fn usable(value: &serde_json::Value) -> Vec<Client> {
    let Some(items) = value.as_array() else {
        tracing::error!("identity.clients is not an array; no client is usable");
        return Vec::new();
    };
    let mut clients = Vec::new();
    for item in items {
        match serde_json::from_value::<Client>(item.clone()) {
            Ok(client) => {
                let found = problems(std::slice::from_ref(&client));
                if found.is_empty() && !clients.iter().any(|c: &Client| c.client_id == client.client_id) {
                    clients.push(client);
                } else {
                    tracing::error!(client_id = %client.client_id, problems = ?found, "identity.clients: client left out");
                }
            }
            Err(error) => tracing::error!(%error, "identity.clients: an entry is not a client; left out"),
        }
    }
    clients
}

/// The authority part of an absolute URI as written (between `//` and the next `/`, `?` or `#`).
pub(crate) fn raw_authority(raw: &str) -> &str {
    let Some(rest) = raw.split_once("//").map(|(_, r)| r) else {
        return "";
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &rest[..end]
}

/// The spelling the tenant-callback rules refuse rather than normalize (finding 19).
pub(crate) fn odd_spelling(raw: &str) -> Option<&'static str> {
    let scheme = raw.split_once(':').map_or("", |(s, _)| s);
    if scheme.chars().any(|c| c.is_ascii_uppercase()) {
        return Some("upper-case scheme");
    }
    let authority = raw_authority(raw);
    if authority.chars().any(|c| c.is_ascii_uppercase()) {
        return Some("upper-case host");
    }
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host_only, port) = if host.starts_with('[') {
        match host.split_once(']') {
            Some((h, rest)) => (h, rest.strip_prefix(':')),
            None => (host, None),
        }
    } else {
        match host.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host, None),
        }
    };
    if host_only.ends_with('.') {
        return Some("trailing-dot host");
    }
    if let Some(port) = port {
        let default = match scheme {
            "http" => "80",
            "https" => "443",
            _ => "",
        };
        if port.is_empty() || port == default || port.starts_with('0') {
            return Some("explicit default port");
        }
    }
    if raw.contains('\\') {
        return Some("backslash");
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") || lower.contains("%2e") {
        return Some("encoded slash or dot");
    }
    let path_start = raw.split_once("//").map_or(0, |(s, rest)| {
        s.len() + 2 + rest.find(['/', '?', '#']).unwrap_or(rest.len())
    });
    let path = raw[path_start..].split(['?', '#']).next().unwrap_or("");
    if path.split('/').any(|segment| segment == "." || segment == "..") {
        return Some("dot segment");
    }
    None
}

/// Whether `redirect_uri` passes `client`'s rule for the tenant `slug` (spec p1/09a → Redirect
/// URI rules; C2: a tenant callback must name the issuer's slug).
pub fn redirect_allowed(client: &Client, slug: &str, redirect_uri: &str) -> bool {
    redirect_allowed_in(client, slug, redirect_uri, &[])
}

/// [`redirect_allowed`] with the platform's app schemes ([`native_schemes`]), which the rule
/// `native-app-scheme` needs (kn-dev spec p8/03 R3): exactly `<scheme>:/{slug}/auth/callback`,
/// compared as a raw string.
pub fn redirect_allowed_in(client: &Client, slug: &str, redirect_uri: &str, schemes: &[String]) -> bool {
    if client.url.is_some() {
        return url::redirect_matches(&client.redirect_uris, redirect_uri);
    }
    if client.redirect_rule == RedirectRule::NativeAppScheme {
        return redirect_uri.split_once(':').is_some_and(|(scheme, rest)| {
            schemes.iter().any(|s| s == scheme) && rest == format!("/{slug}/auth/callback")
        });
    }
    if client.redirect_uris.iter().any(|u| u == redirect_uri)
        && client.redirect_rule != RedirectRule::LoopbackTenantCallback
    {
        return true;
    }
    if client.app.as_ref().is_some_and(|app| app.loopback_any_port) {
        return loopback_any_port(&client.redirect_uris, redirect_uri);
    }
    let callback = format!("/{slug}/auth/callback");
    match client.redirect_rule {
        RedirectRule::Exact | RedirectRule::NativeAppScheme => false,
        RedirectRule::OriginTenantCallback => {
            let Some(url) = strict_parse(redirect_uri) else {
                return false;
            };
            if url.path() != callback || url.query().is_some() {
                return false;
            }
            let origin = url.origin();
            client
                .redirect_uris
                .iter()
                .filter_map(|u| Url::parse(u).ok())
                .any(|u| u.origin() == origin)
        }
        RedirectRule::LoopbackTenantCallback => {
            let Some(url) = strict_parse(redirect_uri) else {
                return false;
            };
            let authority = raw_authority(redirect_uri);
            let host_literal = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
            let loopback_literal = matches!(host_literal, "127.0.0.1" | "[::1]");
            url.scheme() == "http" && loopback_literal && url.path() == callback && url.query().is_none()
        }
    }
}

/// A literal-loopback `http` URI (`127.0.0.1` or `[::1]`, written so) as its parts without the
/// port: the host literal, the path and the query.
fn loopback_parts(raw: &str) -> Option<(&str, String)> {
    let url = strict_parse(raw)?;
    if url.scheme() != "http" {
        return None;
    }
    let authority = raw_authority(raw);
    let host = if authority.starts_with('[') {
        authority.split_once(']').map(|(h, _)| &authority[..=h.len()])?
    } else {
        authority.rsplit_once(':').map_or(authority, |(h, _)| h)
    };
    if !matches!(host, "127.0.0.1" | "[::1]") {
        return None;
    }
    let rest = format!(
        "{}{}",
        url.path(),
        url.query().map(|q| format!("?{q}")).unwrap_or_default()
    );
    Some((host, rest))
}

/// RFC 8252 §7.3 for a public connected app (kn-dev spec p5/08 C9): a registered literal-loopback
/// `http` URI matches `redirect_uri` on any port; its host literal, path and query must be equal.
fn loopback_any_port(registered: &[String], redirect_uri: &str) -> bool {
    let Some(asked) = loopback_parts(redirect_uri) else {
        return false;
    };
    registered
        .iter()
        .filter_map(|uri| loopback_parts(uri))
        .any(|parts| parts == asked)
}

/// Whether `uri` passes `client`'s post-logout rule (spec p1/09b → Clients, R11, C8). A client
/// with no rule refuses every URI. Either rule needs an absolute `http` or `https` URI with no
/// userinfo and no fragment, and refuses (never normalizes) 09a's ambiguous spellings (finding
/// 16); an empty path is the one spelling allowed besides the parser's own. `exact` compares the
/// raw string with `postLogoutRedirectUris`; `redirect-origin` takes any path and query on the
/// origin of one of `redirectUris` or `postLogoutRedirectUris`.
pub fn post_logout_allowed(client: &Client, uri: &str) -> bool {
    let Some(rule) = client.post_logout_redirect_rule else {
        return false;
    };
    let Some(url) = strict_parse(uri).or_else(|| strict_parse_empty_path(uri)) else {
        return false;
    };
    match rule {
        PostLogoutRule::Exact => client.post_logout_redirect_uris.iter().any(|u| u == uri),
        PostLogoutRule::RedirectOrigin => {
            let origin = url.origin();
            client
                .redirect_uris
                .iter()
                .chain(&client.post_logout_redirect_uris)
                .filter_map(|u| Url::parse(u).ok())
                .any(|u| u.origin() == origin)
        }
    }
}

/// [`strict_parse`] for an origin with no path (`https://app.test` or `https://app.test?x=1`),
/// which the parser spells with `/`.
pub(crate) fn strict_parse_empty_path(raw: &str) -> Option<Url> {
    let (scheme, rest) = raw.split_once("//")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    if rest[end..].starts_with('/') {
        return None;
    }
    let spelled = format!("{scheme}//{}/{}", &rest[..end], &rest[end..]);
    strict_parse(&spelled)
}

/// A redirect URI parsed for the tenant-callback rules: absolute, no userinfo or fragment, and
/// none of the spellings that could differ between parsers.
pub(crate) fn strict_parse(raw: &str) -> Option<Url> {
    if raw.contains('#') || raw_authority(raw).contains('@') || odd_spelling(raw).is_some() {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    // `Url` must not have changed the spelling: what it serializes is what was sent.
    (url.as_str() == raw).then_some(url)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn client(rule: RedirectRule, uris: &[&str]) -> Client {
        serde_json::from_value(json!({
            "clientId": "c",
            "name": "C",
            "type": "public",
            "redirectRule": rule,
            "redirectUris": uris,
            "scopes": ["openid"],
            "accessTokenTtlSeconds": 900,
            "idTokenTtlSeconds": 900,
        }))
        .unwrap()
    }

    /// kn-dev spec p5/08 C2: no client of `identity.clients` may take the connected apps' prefix,
    /// in any case; and a client parsed from the setting is never an app's.
    #[test]
    fn kca_prefix_is_reserved() {
        for id in ["kca_01jcx5m8q2r7t9v3w6y8z0a4bc", "KCA_x", "Kca_"] {
            let mut c = client(RedirectRule::Exact, &["https://rp.example.test/cb"]);
            c.client_id = id.to_owned();
            let found = problems(&[c]);
            assert!(found.iter().any(|p| p.contains("kca_ is reserved")), "{id}: {found:?}");
        }
        let mut ok = client(RedirectRule::Exact, &["https://rp.example.test/cb"]);
        ok.client_id = "kcb_app".to_owned();
        assert!(problems(&[ok]).is_empty());
        let parsed: Client = serde_json::from_value(json!({
            "clientId": "c", "name": "C", "type": "public", "redirectRule": "exact",
            "redirectUris": ["https://rp.example.test/cb"], "scopes": ["openid"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900,
        }))
        .unwrap();
        assert!(parsed.app.is_none());
        assert!(
            serde_json::from_value::<Client>(json!({
                "clientId": "c", "name": "C", "type": "public", "redirectRule": "exact",
                "redirectUris": ["https://rp.example.test/cb"], "scopes": ["openid"],
                "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900, "app": {},
            }))
            .is_err(),
            "the setting cannot name an app"
        );
    }

    #[test]
    fn exact() {
        let c = client(RedirectRule::Exact, &["https://rp.example.test/cb"]);
        assert!(redirect_allowed(&c, "acme", "https://rp.example.test/cb"));
        assert!(!redirect_allowed(&c, "acme", "https://rp.example.test/cb/"));
        assert!(!redirect_allowed(&c, "acme", "https://rp.example.test/cb?x=1"));
    }

    #[test]
    fn origin_tenant_callback() {
        let c = client(
            RedirectRule::OriginTenantCallback,
            &["https://app.example.test/auth/callback"],
        );
        assert!(redirect_allowed(&c, "acme", "https://app.example.test/auth/callback"));
        assert!(redirect_allowed(
            &c,
            "acme",
            "https://app.example.test/acme/auth/callback"
        ));
        // C2: another tenant's callback is refused.
        assert!(!redirect_allowed(
            &c,
            "acme",
            "https://app.example.test/other/auth/callback"
        ));
        assert!(!redirect_allowed(
            &c,
            "acme",
            "https://evil.example.test/acme/auth/callback"
        ));
        assert!(!redirect_allowed(
            &c,
            "acme",
            "https://app.example.test/acme/auth/callback?x=1"
        ));
    }

    #[test]
    fn loopback_any_port() {
        let c = client(RedirectRule::LoopbackTenantCallback, &[]);
        assert!(redirect_allowed(
            &c,
            "acme",
            "http://127.0.0.1:53682/acme/auth/callback"
        ));
        assert!(redirect_allowed(&c, "acme", "http://[::1]:1234/acme/auth/callback"));
        assert!(redirect_allowed(&c, "acme", "http://127.0.0.1/acme/auth/callback"));
        assert!(!redirect_allowed(
            &c,
            "acme",
            "https://127.0.0.1:53682/acme/auth/callback"
        ));
        assert!(!redirect_allowed(
            &c,
            "acme",
            "http://127.0.0.1:53682/other/auth/callback"
        ));
    }

    #[test]
    fn loopback_refuses_localhost_name() {
        let c = client(RedirectRule::LoopbackTenantCallback, &[]);
        assert!(!redirect_allowed(
            &c,
            "acme",
            "http://localhost:53682/acme/auth/callback"
        ));
    }

    #[test]
    fn refuses_userinfo_query_fragment() {
        let c = client(RedirectRule::LoopbackTenantCallback, &[]);
        for uri in [
            "http://user@127.0.0.1:1/acme/auth/callback",
            "http://127.0.0.1:1/acme/auth/callback?x=1",
            "http://127.0.0.1:1/acme/auth/callback#f",
        ] {
            assert!(!redirect_allowed(&c, "acme", uri), "{uri}");
        }
    }

    /// Finding 19.
    #[test]
    fn refuses_parser_edge_cases() {
        let loopback = client(RedirectRule::LoopbackTenantCallback, &[]);
        let origin = client(
            RedirectRule::OriginTenantCallback,
            &["https://app.example.test/auth/callback"],
        );
        for uri in [
            "http://127.0.0.1.nip.io:1/acme/auth/callback",
            "http://[0:0:0:0:0:0:0:1]:1/acme/auth/callback",
            "http://localhost:1/acme/auth/callback",
            "http://127.0.0.1:1/acme%2Fauth/callback",
            "http://127.0.0.1:1/x/../acme/auth/callback",
            "http://127.0.0.1:1/./acme/auth/callback",
            "HTTP://127.0.0.1:1/acme/auth/callback",
            "http://127.0.0.1:80/acme/auth/callback",
            "http://127.0.0.1:1\\@evil/acme/auth/callback",
        ] {
            assert!(!redirect_allowed(&loopback, "acme", uri), "{uri}");
        }
        for uri in [
            "https://APP.example.test/acme/auth/callback",
            "https://app.example.test:443/acme/auth/callback",
            "https://app.example.test./acme/auth/callback",
            "https://app.example.test/acme/auth/./callback",
            "https://app.example.test/acme/x/../auth/callback",
            "https://app.example.test\\acme/auth/callback",
        ] {
            assert!(!redirect_allowed(&origin, "acme", uri), "{uri}");
        }
    }

    /// kn-dev spec p4/02 C21: `kn-module-host` is the service tokens' reserved `client_id`; the
    /// validator refuses it in any case, and `usable` leaves it out.
    #[test]
    fn kn_module_host_is_reserved() {
        for id in [MODULE_HOST_CLIENT, "KN-Module-Host"] {
            let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
            c.client_id = id.to_owned();
            assert_eq!(problems(&[c]), [format!("client {id}: the clientId is reserved")]);
        }
        let value = json!([{
            "clientId": MODULE_HOST_CLIENT, "name": "M", "type": "public", "redirectRule": "exact",
            "redirectUris": ["https://x.test/cb"], "scopes": ["openid"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900,
        }]);
        assert!(usable(&value).is_empty());
        let mut other = client(RedirectRule::Exact, &["https://x.test/cb"]);
        other.client_id = "kn-module-host-ui".to_owned();
        assert!(problems(&[other]).is_empty());
    }

    #[test]
    fn platform_id_refuses_url_characters() {
        for id in ["https://agent.example.test/client", "a:b", "a/b"] {
            let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
            c.client_id = id.to_owned();
            assert!(
                problems(&[c]).iter().any(|p| p.contains("must not hold ':' or '/'")),
                "{id}"
            );
        }
        let ok = client(RedirectRule::Exact, &["https://x.test/cb"]);
        assert!(problems(&[ok]).is_empty());
    }

    #[test]
    fn require_pkce_defaults_true() {
        assert!(client(RedirectRule::Exact, &["https://x.test/cb"]).require_pkce);
    }

    #[test]
    fn clients_schema_refuses_public_without_pkce() {
        let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
        c.require_pkce = false;
        assert_eq!(problems(&[c]), ["client c: a public client must require PKCE"]);
    }

    #[test]
    fn refuses_duplicate_ids() {
        let c = client(RedirectRule::Exact, &["https://x.test/cb"]);
        assert_eq!(problems(&[c.clone(), c]), ["client c: the clientId is used twice"]);
    }

    #[test]
    fn clients_refuse_non_https_fragment_userinfo_wildcard() {
        for uri in [
            "http://rp.example.test/cb",
            "https://rp.example.test/cb#x",
            "https://user@rp.example.test/cb",
            "https://*.example.test/cb",
            "/relative/cb",
        ] {
            let c = client(RedirectRule::Exact, &[uri]);
            assert_eq!(problems(&[c]).len(), 1, "{uri}");
        }
        for uri in [
            "http://localhost:5173/auth/callback",
            "http://app.localhost:8080/auth/callback",
            "http://127.0.0.1:1/cb",
        ] {
            assert!(problems(&[client(RedirectRule::Exact, &[uri])]).is_empty(), "{uri}");
        }
    }

    #[test]
    fn access_token_ttl_above_86400_is_refused() {
        let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
        c.access_token_ttl_seconds = 86_401;
        assert_eq!(problems(&[c]).len(), 1);
    }

    #[test]
    fn refresh_client_access_ttl_above_3600_is_refused() {
        let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
        c.refresh_tokens = true;
        c.access_token_ttl_seconds = 3_601;
        assert_eq!(
            problems(&[c]),
            ["client c: accessTokenTtlSeconds must be at most 3600 with refreshTokens"]
        );
    }

    /// Spec p1/09b C19: `refreshTokenCookie` needs `refreshTokens` on a public client; a client
    /// the validator refuses is not served (`usable`).
    #[test]
    fn cookie_flag_needs_refresh_tokens_and_a_public_client() {
        let problem = ["client c: refreshTokenCookie needs refreshTokens on a public client"];
        let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
        c.refresh_token_cookie = true;
        assert_eq!(problems(&[c.clone()]), problem, "no refresh tokens");
        c.refresh_tokens = true;
        assert!(problems(&[c.clone()]).is_empty(), "a public client with refresh tokens");
        let parsed: Client = serde_json::from_value(json!({
            "clientId": "c", "name": "C", "type": "confidential",
            "tokenEndpointAuthMethods": ["client_secret_basic"],
            "redirectRule": "exact", "redirectUris": ["https://x.test/cb"], "scopes": ["openid"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900,
            "refreshTokens": true, "refreshTokenCookie": true,
        }))
        .unwrap();
        assert!(parsed.refresh_token_cookie);
        assert_eq!(
            problems(std::slice::from_ref(&parsed)),
            problem,
            "a confidential client"
        );
        let mut value = serde_json::to_value(&parsed).unwrap();
        value["refreshTokenCookie"] = json!(false);
        assert!(problems(&[serde_json::from_value(value.clone()).unwrap()]).is_empty());
        value["refreshTokenCookie"] = json!(true);
        assert!(usable(&json!([value])).is_empty(), "a refused client is not served");
        let absent: Client = serde_json::from_value(json!({
            "clientId": "c", "name": "C", "type": "public", "redirectRule": "exact",
            "redirectUris": ["https://x.test/cb"], "scopes": ["openid"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900, "refreshTokens": true,
        }))
        .unwrap();
        assert!(
            !absent.refresh_token_cookie,
            "absent: the refresh token in the body (R2)"
        );
    }

    /// Spec p1/09b C8: the post-logout fields parse with their spellings, `exact` needs a URI,
    /// and they take effect: no rule refuses every URI, even the client's own redirect URI.
    #[test]
    fn client_schema_post_logout_fields() {
        let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
        assert_eq!(c.post_logout_redirect_rule, None, "absent: no post-logout redirect");
        assert!(!post_logout_allowed(&c, "https://x.test/cb"));
        c.post_logout_redirect_rule = Some(PostLogoutRule::Exact);
        assert_eq!(problems(&[c.clone()]).len(), 1);
        c.post_logout_redirect_uris = vec!["https://x.test/bye".into()];
        assert!(problems(&[c.clone()]).is_empty());
        assert!(post_logout_allowed(&c, "https://x.test/bye"));
        c.refresh_token_cookie = true;
        assert_eq!(problems(&[c]).len(), 1);
        let parsed: Client = serde_json::from_value(json!({
            "clientId": "c", "name": "C", "type": "public", "redirectRule": "exact",
            "redirectUris": ["https://x.test/cb"], "scopes": ["openid"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900,
            "postLogoutRedirectRule": "redirect-origin",
            "postLogoutRedirectUris": ["https://y.test/bye"],
        }))
        .unwrap();
        assert_eq!(parsed.post_logout_redirect_rule, Some(PostLogoutRule::RedirectOrigin));
        assert!(post_logout_allowed(&parsed, "https://y.test/any?x=1"));
        assert!(post_logout_allowed(&parsed, "https://x.test/other"));
        assert!(
            serde_json::from_value::<Client>(json!({
                "clientId": "c", "name": "C", "type": "public", "redirectRule": "exact",
                "redirectUris": ["https://x.test/cb"], "scopes": ["openid"],
                "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900,
                "postLogoutRedirectRule": "any-origin",
            }))
            .is_err()
        );
    }

    /// Spec p1/09b R11, finding 16: post-logout URIs are checked like redirect URIs.
    #[test]
    fn post_logout_uris_are_validated() {
        for bad in [
            "http://x.test/bye",
            "https://x.test/bye#f",
            "https://u@x.test/bye",
            "https://*.x.test/bye",
            "/bye",
            "https://X.test/bye",
            "https://x.test:443/bye",
            "https://x.test/a/../bye",
        ] {
            let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
            c.post_logout_redirect_uris = vec![bad.into()];
            assert_eq!(problems(&[c]).len(), 1, "{bad}");
        }
        let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
        c.post_logout_redirect_uris = vec!["http://localhost:5173/bye".into(), "https://x.test/bye".into()];
        assert!(problems(&[c]).is_empty());
    }

    #[test]
    fn usable_drops_bad_clients_only() {
        let value = json!([
            { "clientId": "good", "name": "G", "type": "public", "redirectRule": "exact",
              "redirectUris": ["https://x.test/cb"], "scopes": ["openid"],
              "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900 },
            { "clientId": "bad", "name": "B", "type": "public", "redirectRule": "exact",
              "redirectUris": ["https://x.test/cb"], "scopes": ["openid"], "requirePkce": false,
              "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900 },
            { "unknown": true }
        ]);
        let ids: Vec<String> = usable(&value).into_iter().map(|c| c.client_id).collect();
        assert_eq!(ids, ["good"]);
    }

    fn native() -> Client {
        serde_json::from_value(json!({
            "clientId": "n", "name": "N", "type": "public", "redirectRule": "native-app-scheme",
            "scopes": ["openid", "profile", "email"], "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 1800,
            "apiAccess": true, "refreshTokens": true, "firstParty": true,
            "requireDpop": true, "deviceGrant": true, "browserSessionBound": false,
        }))
        .unwrap()
    }

    /// kn-dev spec p8/03 R2: the native rule needs a public DPoP client with refresh tokens in the
    /// body and no registered URI.
    #[test]
    fn native_app_scheme_needs_dpop_refresh_and_no_uris() {
        assert!(problems(&[native()]).is_empty());
        let rule = "client n: native-app-scheme needs a public client with requireDpop and refreshTokens, no refreshTokenCookie and no redirectUris";
        let mut c = native();
        c.redirect_uris = vec!["https://x.test/cb".into()];
        assert_eq!(problems(&[c]), [rule], "a redirect URI");
        let mut c = native();
        c.refresh_token_cookie = true;
        assert!(problems(&[c]).iter().any(|p| p == rule), "a refresh cookie");
        let mut c = native();
        c.require_dpop = false;
        c.device_grant = false;
        c.browser_session_bound = true;
        assert_eq!(problems(&[c]), [rule], "no DPoP");
        let mut c = native();
        c.refresh_tokens = false;
        assert!(problems(&[c]).iter().any(|p| p == rule), "no refresh tokens");
        let mut c = native();
        c.require_dpop = false;
        c.device_grant = false;
        assert!(
            problems(&[c])
                .iter()
                .any(|p| p == "client n: browserSessionBound false needs requireDpop"),
            "a grant without a session needs a bound family"
        );
    }

    /// kn-dev spec p8/03 R2: the device grant and DPoP are for public clients only.
    #[test]
    fn device_grant_needs_a_public_dpop_client() {
        let mut c = client(RedirectRule::Exact, &["https://x.test/cb"]);
        c.refresh_tokens = true;
        c.device_grant = true;
        assert_eq!(
            problems(&[c.clone()]),
            ["client c: deviceGrant needs a public client with requireDpop and refreshTokens"]
        );
        c.require_dpop = true;
        assert!(problems(&[c.clone()]).is_empty());
        c.client_type = ClientType::Confidential;
        c.require_pkce = true;
        c.token_endpoint_auth_methods = vec![AuthMethod::ClientSecretBasic];
        let found = problems(&[c]);
        assert!(
            found.iter().any(|p| p.ends_with("requireDpop needs a public client")),
            "{found:?}"
        );
        assert!(found.iter().any(|p| p.contains("deviceGrant needs")), "{found:?}");
    }

    /// kn-dev spec p8/03 R2: a client written before the fields keeps today's behaviour.
    #[test]
    fn existing_clients_keep_their_defaults() {
        let c = client(RedirectRule::Exact, &["https://x.test/cb"]);
        assert!(!c.require_dpop && !c.device_grant && c.browser_session_bound);
    }

    /// kn-dev spec p8/03 R1: the seeded native client is valid and has R1's fields.
    #[test]
    fn seeded_native_client() {
        let definitions: serde_json::Value =
            serde_json::from_str(include_str!("../package/platform/setting-definitions.json")).unwrap();
        let seed = definitions["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["key"] == "identity.clients")
            .unwrap()["default"]
            .clone();
        let clients = usable(&seed);
        let n = clients.iter().find(|c| c.client_id == "kelta-native").unwrap();
        assert_eq!(n.client_type, ClientType::Public);
        assert_eq!(n.redirect_rule, RedirectRule::NativeAppScheme);
        assert!(n.redirect_uris.is_empty());
        assert_eq!(n.scopes, ["openid", "profile", "email"]);
        assert_eq!((n.access_token_ttl_seconds, n.id_token_ttl_seconds), (900, 1800));
        assert!(n.require_pkce && n.api_access && n.refresh_tokens && n.first_party);
        assert!(!n.refresh_token_cookie && n.post_logout_redirect_rule.is_none());
        assert!(n.require_dpop && n.device_grant && !n.browser_session_bound);
        for other in clients.iter().filter(|c| c.client_id != "kelta-native") {
            assert!(!other.require_dpop && !other.device_grant && other.browser_session_bound);
        }
    }

    /// kn-dev spec p8/03 R3: app ids give lower-cased schemes; one with no dot is skipped; only
    /// `<scheme>:/<slug>/auth/callback` passes.
    #[test]
    fn scheme_from_app_ids() {
        let schemes = native_schemes(
            ["ABCDE12345.IO.Kelta.App", "ABCDE12345.nodot", "nobundle"],
            ["com.example.android", "Bad_Name.x"],
        );
        assert_eq!(schemes, ["io.kelta.app", "com.example.android"]);
        let c = native();
        assert!(redirect_allowed_in(
            &c,
            "acme",
            "io.kelta.app:/acme/auth/callback",
            &schemes
        ));
        assert!(redirect_allowed_in(
            &c,
            "acme",
            "com.example.android:/acme/auth/callback",
            &schemes
        ));
        for refused in [
            "io.kelta.other:/acme/auth/callback",
            "io.kelta.app:/other/auth/callback",
            "io.kelta.app://acme/auth/callback",
            "io.kelta.app:/acme/auth/callback?x=1",
            "io.kelta.app:/acme/auth/callback#f",
            "IO.KELTA.APP:/acme/auth/callback",
            "https://acme.test/acme/auth/callback",
            "http://127.0.0.1:5000/acme/auth/callback",
        ] {
            assert!(!redirect_allowed_in(&c, "acme", refused, &schemes), "{refused}");
        }
        assert!(
            !redirect_allowed(&c, "acme", "io.kelta.app:/acme/auth/callback"),
            "no schemes, no redirect"
        );
    }
}
