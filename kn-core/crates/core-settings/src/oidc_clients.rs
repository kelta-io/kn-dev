//! The `oidc-clients` value check (spec p1/09a → Clients; spec p1/09b findings 5 and 16; spec
//! p1/11 X16): the rules of an `identity.clients` value that its JSON Schema cannot say. The
//! schema has passed when this runs, so every member has its type.
//!
//! kn-identity's reader runs the same rules (`kn_identity::clients::problems`) and leaves out a
//! client that fails them, so a value stored before a rule existed cannot weaken the provider.
//! The two lists change together.

use std::collections::BTreeSet;

use serde_json::{Map, Value};
use url::Url;

use crate::schema::Violation;

/// The longest access-token lifetime of a client with refresh tokens (spec p1/09b finding 5).
pub const MAX_REFRESHING_ACCESS_TTL_SECONDS: u64 = 3_600;

/// Every problem of `value`, one per rule a client breaks, at the member that breaks it. Codes:
/// `unique` (a `clientId` used twice), `required` (a member the client's rule needs), `enum` (a
/// value the client's type refuses), `maxValue` (the access-token lifetime of a client with
/// refresh tokens), `format` (a redirect or post-logout URI).
pub fn problems(value: &Value) -> Vec<Violation> {
    let Some(clients) = value.as_array() else {
        return vec![Violation::new("", "type", "must be an array of clients")];
    };
    let mut violations = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, client) in clients.iter().enumerate() {
        let Some(client) = client.as_object() else {
            violations.push(Violation::new(&format!("/{i}"), "type", "must be a client object"));
            continue;
        };
        let id = text(client, "clientId").unwrap_or_default();
        let mut report = |member: &str, code: &'static str, problem: String| {
            violations.push(Violation::new(
                &format!("/{i}/{member}"),
                code,
                format!("client {id}: {problem}"),
            ));
        };
        if !seen.insert(id) {
            report("clientId", "unique", "the clientId is used twice".into());
        }
        let public = text(client, "type") == Some("public");
        let auth_methods = list(client, "tokenEndpointAuthMethods");
        if public {
            if !flag(client, "requirePkce", true) {
                report("requirePkce", "enum", "a public client must require PKCE".into());
            }
            if !auth_methods.is_empty() {
                report(
                    "tokenEndpointAuthMethods",
                    "enum",
                    "a public client has no token endpoint auth methods".into(),
                );
            }
        } else if auth_methods.is_empty() {
            report(
                "tokenEndpointAuthMethods",
                "required",
                "a confidential client needs at least one token endpoint auth method".into(),
            );
        }
        if matches!(text(client, "redirectRule"), Some("exact" | "origin-tenant-callback"))
            && list(client, "redirectUris").is_empty()
        {
            report(
                "redirectUris",
                "required",
                "the redirect rule needs at least one redirect URI".into(),
            );
        }
        for member in ["redirectUris", "postLogoutRedirectUris"] {
            for (j, uri) in list(client, member).iter().enumerate() {
                if let Some(raw) = uri.as_str()
                    && let Some(problem) = uri_problem(raw)
                {
                    report(
                        &format!("{member}/{j}"),
                        "format",
                        format!("redirect URI {raw}: {problem}"),
                    );
                }
            }
        }
        if !list(client, "scopes").iter().any(|s| s.as_str() == Some("openid")) {
            report("scopes", "required", "the scopes must include openid".into());
        }
        let refresh = flag(client, "refreshTokens", false);
        if refresh
            && client
                .get("accessTokenTtlSeconds")
                .and_then(Value::as_u64)
                .is_some_and(|ttl| ttl > MAX_REFRESHING_ACCESS_TTL_SECONDS)
        {
            report(
                "accessTokenTtlSeconds",
                "maxValue",
                format!("accessTokenTtlSeconds must be at most {MAX_REFRESHING_ACCESS_TTL_SECONDS} with refreshTokens"),
            );
        }
        if text(client, "postLogoutRedirectRule") == Some("exact") && list(client, "postLogoutRedirectUris").is_empty()
        {
            report(
                "postLogoutRedirectUris",
                "required",
                "postLogoutRedirectRule exact needs a postLogoutRedirectUris entry".into(),
            );
        }
        if flag(client, "refreshTokenCookie", false) {
            if !refresh {
                report(
                    "refreshTokens",
                    "required",
                    "refreshTokenCookie needs refreshTokens".into(),
                );
            }
            if !public {
                report(
                    "refreshTokenCookie",
                    "enum",
                    "refreshTokenCookie is for a public client only".into(),
                );
            }
        }
        // kn-dev spec p8/03 R2: the native client's rule, the device grant and DPoP.
        let dpop = flag(client, "requireDpop", false);
        if text(client, "redirectRule") == Some("native-app-scheme")
            && (!public
                || !dpop
                || !refresh
                || flag(client, "refreshTokenCookie", false)
                || !list(client, "redirectUris").is_empty())
        {
            report(
                "redirectRule",
                "enum",
                "native-app-scheme needs a public client with requireDpop and refreshTokens, no refreshTokenCookie and no redirectUris"
                    .into(),
            );
        }
        if flag(client, "deviceGrant", false) && (!public || !dpop || !refresh) {
            report(
                "deviceGrant",
                "enum",
                "deviceGrant needs a public client with requireDpop and refreshTokens".into(),
            );
        }
        if dpop && !public {
            report("requireDpop", "enum", "requireDpop needs a public client".into());
        }
        if !flag(client, "browserSessionBound", true) && !dpop {
            report(
                "browserSessionBound",
                "enum",
                "browserSessionBound false needs requireDpop".into(),
            );
        }
    }
    violations
}

fn text<'a>(client: &'a Map<String, Value>, member: &str) -> Option<&'a str> {
    client.get(member).and_then(Value::as_str)
}

fn flag(client: &Map<String, Value>, member: &str, default: bool) -> bool {
    client.get(member).and_then(Value::as_bool).unwrap_or(default)
}

fn list<'a>(client: &'a Map<String, Value>, member: &str) -> &'a [Value] {
    client.get(member).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// `localhost`, `*.localhost`, `127.0.0.1` or `[::1]` (spec p1/09a finding 20; spec p1/11's
/// `*.localhost`).
fn is_loopback_redirect_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
        Some(url::Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST,
        None => false,
    }
}

/// A configured redirect or post-logout URI's problem: not absolute, not `https` (`http` only on
/// a loopback host), a fragment, userinfo, `*`, or a spelling the tenant-callback rules refuse.
fn uri_problem(raw: &str) -> Option<&'static str> {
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
        "http" if is_loopback_redirect_host(&url) => {}
        _ => return Some("must be https (http only on localhost, *.localhost, 127.0.0.1 or [::1])"),
    }
    if !url.username().is_empty() || url.password().is_some() || raw_authority(raw).contains('@') {
        return Some("must not hold userinfo");
    }
    if odd_spelling(raw) {
        return Some(
            "must not hold an upper-case scheme or host, a default port, a trailing-dot host, a backslash, an encoded slash or a dot segment",
        );
    }
    None
}

/// The authority part of an absolute URI as written (between `//` and the next `/`, `?` or `#`).
fn raw_authority(raw: &str) -> &str {
    let Some((_, rest)) = raw.split_once("//") else {
        return "";
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &rest[..end]
}

/// A spelling the tenant-callback rules refuse rather than normalize (spec p1/09a finding 19):
/// an upper-case scheme or host, a trailing-dot host, an empty, default or zero-led port, a
/// backslash, an encoded slash, backslash or dot, or a dot segment.
fn odd_spelling(raw: &str) -> bool {
    let scheme = raw.split_once(':').map_or("", |(s, _)| s);
    let authority = raw_authority(raw);
    if scheme.chars().any(|c| c.is_ascii_uppercase()) || authority.chars().any(|c| c.is_ascii_uppercase()) {
        return true;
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
        return true;
    }
    if let Some(port) = port {
        let default = match scheme {
            "http" => "80",
            "https" => "443",
            _ => "",
        };
        if port.is_empty() || port == default || port.starts_with('0') {
            return true;
        }
    }
    let lower = raw.to_ascii_lowercase();
    if raw.contains('\\') || lower.contains("%2f") || lower.contains("%5c") || lower.contains("%2e") {
        return true;
    }
    let path_start = raw.split_once("//").map_or(0, |(s, rest)| {
        s.len() + 2 + rest.find(['/', '?', '#']).unwrap_or(rest.len())
    });
    let path = raw[path_start..].split(['?', '#']).next().unwrap_or("");
    path.split('/').any(|segment| segment == "." || segment == "..")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn public_client(id: &str) -> Value {
        json!({
            "clientId": id,
            "name": id,
            "type": "public",
            "redirectRule": "origin-tenant-callback",
            "redirectUris": ["http://localhost:5173"],
            "scopes": ["openid", "profile", "email"],
            "accessTokenTtlSeconds": 3600,
            "idTokenTtlSeconds": 3600
        })
    }

    fn found(value: &Value) -> Vec<(String, &'static str)> {
        let mut found: Vec<(String, &'static str)> = problems(value).into_iter().map(|v| (v.path, v.code)).collect();
        found.sort();
        found
    }

    fn pairs(expected: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
        let mut pairs: Vec<(String, &'static str)> = expected.iter().map(|(p, c)| ((*p).to_owned(), *c)).collect();
        pairs.sort();
        pairs
    }

    fn with(mut client: Value, changes: Value) -> Value {
        for (member, value) in changes.as_object().unwrap() {
            if value.is_null() {
                client.as_object_mut().unwrap().remove(member);
            } else {
                client[member] = value.clone();
            }
        }
        client
    }

    /// Spec p1/09a → Clients: a valid public and a valid confidential client pass.
    #[test]
    fn valid_clients_pass() {
        let confidential = json!({
            "clientId": "reports",
            "name": "Reports",
            "type": "confidential",
            "tokenEndpointAuthMethods": ["client_secret_basic"],
            "redirectRule": "exact",
            "redirectUris": ["https://reports.example.test/callback"],
            "scopes": ["openid"],
            "requirePkce": false,
            "accessTokenTtlSeconds": 86400,
            "idTokenTtlSeconds": 300,
            "postLogoutRedirectRule": "exact",
            "postLogoutRedirectUris": ["https://reports.example.test/"]
        });
        let refreshing = with(
            public_client("spa"),
            json!({"refreshTokens": true, "refreshTokenCookie": true, "redirectUris": ["http://app.localhost:5173", "http://127.0.0.1:8080/x", "http://[::1]:1/"]}),
        );
        assert_eq!(found(&json!([public_client("web"), confidential, refreshing])), []);
        assert_eq!(found(&json!([])), []);
    }

    /// Unique ids; a public client requires PKCE and has no auth methods; a confidential client
    /// has one; `exact` and `origin-tenant-callback` need a redirect URI; `openid` is in scopes.
    #[test]
    fn client_rules_name_the_member() {
        let value = json!([
            public_client("web"),
            with(
                public_client("web"),
                json!({"requirePkce": false, "tokenEndpointAuthMethods": ["client_secret_post"], "redirectUris": [], "scopes": ["profile"]}),
            ),
            with(
                public_client("svc"),
                json!({"type": "confidential", "redirectRule": "exact"})
            ),
            with(
                public_client("cli"),
                json!({"redirectRule": "loopback-tenant-callback", "redirectUris": null})
            ),
        ]);
        assert_eq!(
            found(&value),
            pairs(&[
                ("/1/clientId", "unique"),
                ("/1/requirePkce", "enum"),
                ("/1/tokenEndpointAuthMethods", "enum"),
                ("/1/redirectUris", "required"),
                ("/1/scopes", "required"),
                ("/2/tokenEndpointAuthMethods", "required"),
            ])
        );
        let message = &problems(&value)[0].message;
        assert_eq!(message, "client web: the clientId is used twice");
    }

    /// Spec p1/09b findings 5 and 16, spec p1/11 X16: refresh caps the access token at 3600 s;
    /// post-logout `exact` needs a URI; the refresh cookie needs refresh tokens and a public client.
    #[test]
    fn refresh_and_post_logout_rules() {
        let value = json!([
            with(
                public_client("a"),
                json!({"refreshTokens": true, "accessTokenTtlSeconds": 3601})
            ),
            with(public_client("b"), json!({"postLogoutRedirectRule": "exact"})),
            with(public_client("c"), json!({"refreshTokenCookie": true})),
            with(
                public_client("d"),
                json!({"type": "confidential", "tokenEndpointAuthMethods": ["client_secret_basic"], "refreshTokens": true, "refreshTokenCookie": true}),
            ),
            with(
                public_client("e"),
                json!({"refreshTokens": true, "accessTokenTtlSeconds": 3600})
            ),
        ]);
        assert_eq!(
            found(&value),
            pairs(&[
                ("/0/accessTokenTtlSeconds", "maxValue"),
                ("/1/postLogoutRedirectUris", "required"),
                ("/2/refreshTokens", "required"),
                ("/3/refreshTokenCookie", "enum"),
            ])
        );
    }

    /// kn-dev spec p8/03 R2 (kn-identity's `clients::problems` keeps the same list): the native
    /// rule, the device grant, DPoP and a grant without a browser session.
    #[test]
    fn native_client_rules() {
        let native = json!({
            "clientId": "kelta-native", "name": "App", "type": "public", "redirectRule": "native-app-scheme",
            "redirectUris": [], "scopes": ["openid"], "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 1800,
            "refreshTokens": true, "requireDpop": true, "deviceGrant": true, "browserSessionBound": false
        });
        assert_eq!(found(&json!([native.clone()])), []);
        let value = json!([
            with(
                native.clone(),
                json!({"clientId": "a", "redirectUris": ["https://x.test/cb"]})
            ),
            with(
                native.clone(),
                json!({"clientId": "b", "requireDpop": null, "deviceGrant": null, "browserSessionBound": null})
            ),
            with(
                public_client("c"),
                json!({"type": "confidential", "tokenEndpointAuthMethods": ["client_secret_basic"], "requireDpop": true}),
            ),
            with(public_client("d"), json!({"browserSessionBound": false})),
            with(public_client("e"), json!({"deviceGrant": true, "requireDpop": true})),
        ]);
        assert_eq!(
            found(&value),
            pairs(&[
                ("/0/redirectRule", "enum"),
                ("/1/redirectRule", "enum"),
                ("/2/requireDpop", "enum"),
                ("/3/browserSessionBound", "enum"),
                ("/4/deviceGrant", "enum"),
            ])
        );
    }

    /// Spec p1/09a finding 20 and finding 19: the redirect and post-logout URI rules.
    #[test]
    fn uri_rules() {
        let good = [
            "https://app.example.test/x/auth/callback",
            "https://app.example.test:8443",
            "http://localhost:5173",
            "http://app.localhost:5173/cb",
            "http://127.0.0.1:9000/cb",
            "http://[::1]:9000/cb",
        ];
        for uri in good {
            assert_eq!(uri_problem(uri), None, "{uri}");
        }
        let bad = [
            "https://*.example.test/cb",
            "https://app.example.test/cb#x",
            "/relative/cb",
            "http://app.example.test/cb",
            "ftp://app.example.test/cb",
            "https://user@app.example.test/cb",
            "HTTPS://app.example.test/cb",
            "https://App.example.test/cb",
            "https://app.example.test./cb",
            "https://app.example.test:443/cb",
            "http://localhost:80/cb",
            "https://app.example.test:0443/cb",
            "https://app.example.test:/cb",
            "https://app.example.test/a\\b",
            "https://app.example.test/a%2Fb",
            "https://app.example.test/a%2eb",
            "https://app.example.test/a/../b",
            "https://app.example.test/./b",
        ];
        for uri in bad {
            assert!(uri_problem(uri).is_some(), "{uri}");
        }
        let value = json!([with(
            public_client("web"),
            json!({"redirectUris": ["http://app.example.test/cb", "http://localhost:5173"], "postLogoutRedirectRule": "redirect-origin", "postLogoutRedirectUris": ["https://ok.example.test", "https://x.example.test/#f"]}),
        )]);
        assert_eq!(
            found(&value),
            pairs(&[
                ("/0/redirectUris/0", "format"),
                ("/0/postLogoutRedirectUris/1", "format"),
            ])
        );
    }

    /// A value the schema would refuse still gets an answer, never a panic.
    #[test]
    fn malformed_values_do_not_panic() {
        assert_eq!(found(&json!({"web": {}})), pairs(&[("", "type")]));
        assert_eq!(found(&json!(["web"])), pairs(&[("/0", "type")]));
        assert_eq!(
            found(&json!([{}])),
            pairs(&[("/0/tokenEndpointAuthMethods", "required"), ("/0/scopes", "required"),])
        );
    }
}
