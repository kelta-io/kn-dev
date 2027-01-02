//! The addresses the shell signs in from without being listed in `identity.clients`: the platform's
//! own (kn-dev spec ops/dev-quickstart C3) and custom hosts (kn-dev spec p9/10 R27, R29).
//!
//! **The platform's own address** is `platform.ui-base-url`, or `platform.public-base-url` when that
//! is blank, as an origin (`settings::Values::platform_origin`). A first-party
//! `origin-tenant-callback` client may redirect to exactly `{origin}/{slug}/auth/callback`, where
//! `{slug}` is the issuer's tenant, and return to that origin after a sign-out.
//!
//! **Custom hosts.** Only a first-party `origin-tenant-callback` client of `identity.clients` (the
//! shell's `kelta-platform`: never a connected app, a URL client or a native or loopback client)
//! may name a custom host:
//!
//! - **Redirect URI**: exactly `https://<host>/auth/callback` (no port, no query, no fragment,
//!   none of p1/09a's refused spellings), where `<host>` is an `ACTIVE` custom host of **the
//!   issuer's tenant**. The shell on a custom host is served at the root, so its callback has no
//!   slug. Any other tenant's host, an `http` URI, another path or a query is refused.
//! - **Post-logout URI**: for such a client whose post-logout rule is `redirect-origin`, any path
//!   and query on `https://<host>` of an `ACTIVE` custom host of the issuer's tenant (the client's
//!   `exact` rule never widens).
//!
//! What they answer is the host node (R29): the authorization's `host_node`, or the node that
//! brands the signed-out page. `hosts` is the issuer tenant's lookup
//! ([`crate::hosts::Hosts::node_of`] with the issuer's tenant), so another tenant's host never
//! resolves.

use uuid::Uuid;

use crate::clients::{Client, PostLogoutRule, RedirectRule, raw_authority, strict_parse};

/// The callback path of the shell on a custom host.
pub const CALLBACK_PATH: &str = "/auth/callback";

/// Whether `redirect_uri` is the callback of the issuer's tenant `slug` on the platform's own address
/// `own` (C3), compared as raw strings, and `client` is the shell's.
pub fn platform_callback(client: &Client, slug: &str, redirect_uri: &str, own: Option<&str>) -> bool {
    is_shell(client) && own.is_some_and(|own| redirect_uri == format!("{own}/{slug}/auth/callback"))
}

/// Whether a post-logout `uri` is on the platform's own address `own` (C3), for the shell's client
/// and its `redirect-origin` rule.
pub fn platform_post_logout(client: &Client, uri: &str, own: Option<&str>) -> bool {
    is_shell(client)
        && client.post_logout_redirect_rule == Some(PostLogoutRule::RedirectOrigin)
        && crate::clients::strict_parse(uri)
            .or_else(|| crate::clients::strict_parse_empty_path(uri))
            .is_some_and(|url| own == Some(url.origin().ascii_serialization().as_str()))
}

/// Whether `client` is the shell's, the only kind that may name either address: a first-party
/// `origin-tenant-callback` client of `identity.clients`.
fn is_shell(client: &Client) -> bool {
    client.first_party
        && client.redirect_rule == RedirectRule::OriginTenantCallback
        && client.url.is_none()
        && client.app.is_none()
}

/// The host of an `https` URI with no port and no userinfo that p1/09a's strict parse accepts,
/// as written (lower case: the strict parse refuses an upper-case host).
fn https_host(url: &url::Url, raw: &str) -> Option<String> {
    if url.scheme() != "https" || url.port().is_some() {
        return None;
    }
    let authority = raw_authority(raw);
    let host = url.host_str()?;
    (authority == host && !host.starts_with('[')).then(|| host.to_owned())
}

/// R27: the host node of `redirect_uri` when it is `https://<host>/auth/callback` on a custom
/// host of the issuer's tenant (`hosts`) and `client` may use one; else `None` (the URI is
/// judged by the client's own rule alone).
pub fn callback_node(client: &Client, redirect_uri: &str, hosts: &dyn Fn(&str) -> Option<Uuid>) -> Option<Uuid> {
    if !is_shell(client) {
        return None;
    }
    let url = strict_parse(redirect_uri)?;
    let host = https_host(&url, redirect_uri)?;
    if url.path() != CALLBACK_PATH || url.query().is_some() || redirect_uri != format!("https://{host}{CALLBACK_PATH}")
    {
        return None;
    }
    hosts(&host)
}

/// R27, R29: the host node of a post-logout `uri` on a custom host of the issuer's tenant, for a
/// first-party `origin-tenant-callback` client whose post-logout rule is `redirect-origin`; else
/// `None` (the URI is judged by the client's own rule alone).
pub fn post_logout_node(client: &Client, uri: &str, hosts: &dyn Fn(&str) -> Option<Uuid>) -> Option<Uuid> {
    if !is_shell(client) || client.post_logout_redirect_rule != Some(PostLogoutRule::RedirectOrigin) {
        return None;
    }
    let url = strict_parse(uri).or_else(|| crate::clients::strict_parse_empty_path(uri))?;
    let host = https_host(&url, uri)?;
    hosts(&host)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    const NODE: Uuid = Uuid::from_u128(7);

    fn shell() -> Client {
        serde_json::from_value(json!({
            "clientId": "kelta-platform",
            "name": "Kelta",
            "type": "public",
            "redirectRule": "origin-tenant-callback",
            "redirectUris": ["http://localhost:5173/auth/callback"],
            "postLogoutRedirectRule": "redirect-origin",
            "scopes": ["openid"],
            "accessTokenTtlSeconds": 3600,
            "idTokenTtlSeconds": 3600,
            "refreshTokenCookie": true,
            "firstParty": true,
        }))
        .unwrap()
    }

    /// The issuer tenant's one custom host.
    fn ours(host: &str) -> Option<Uuid> {
        (host == "portal.customer.example").then_some(NODE)
    }

    /// Kn-dev spec ops/dev-quickstart C3: the platform's own address needs no list entry, for the
    /// shell's client and the issuer's tenant alone.
    #[test]
    fn the_platform_address_is_a_callback_for_the_shell_client_only() {
        let own =
            |settings: &[(&str, serde_json::Value)]| crate::settings::tests::values_with(settings).platform_origin();
        let local = own(&[("platform.public-base-url", json!("http://localhost:8080"))]);
        let allowed = |client: &Client, uri: &str| platform_callback(client, "acme", uri, local.as_deref());
        assert!(allowed(&shell(), "http://localhost:8080/acme/auth/callback"));
        for refused in [
            "http://localhost:8080/acme/auth/callback/",
            "http://localhost:8080/acme/auth/other",
            "http://localhost:8080/acme/auth/callback?x=1",
            "http://localhost:8080/acme/auth/callback#x",
            "http://localhost:8080/auth/callback",
            "http://localhost:8080/globex/auth/callback",
            "http://localhost:8081/acme/auth/callback",
            "http://localhost/acme/auth/callback",
            "https://localhost:8080/acme/auth/callback",
            "http://127.0.0.1:8080/acme/auth/callback",
            "http://localhost:8080@evil.example/acme/auth/callback",
            "http://user@localhost:8080/acme/auth/callback",
            "http://localhost:8080/./acme/auth/callback",
            "http://LOCALHOST:8080/acme/auth/callback",
        ] {
            assert!(!allowed(&shell(), refused), "{refused}");
        }
        // Any other client: another rule, or not first party.
        let other = |change: fn(&mut Client)| {
            let mut client = shell();
            change(&mut client);
            client
        };
        for client in [
            other(|c| c.redirect_rule = RedirectRule::Exact),
            other(|c| c.redirect_rule = RedirectRule::LoopbackTenantCallback),
            other(|c| c.first_party = false),
        ] {
            assert!(
                !allowed(&client, "http://localhost:8080/acme/auth/callback"),
                "{client:?}"
            );
            assert!(!platform_post_logout(
                &client,
                "http://localhost:8080/",
                local.as_deref()
            ));
        }

        // The base counts only as a bare origin, `https` or a loopback host.
        for base in [
            "https://app.example.test",
            "https://app.example.test/",
            "https://APP.example.test:443",
        ] {
            assert_eq!(
                own(&[("platform.public-base-url", json!(base))]).as_deref(),
                Some("https://app.example.test"),
                "{base}"
            );
        }
        for base in [
            "",
            "http://app.example.test",
            "http://192.168.1.10:8080",
            "http://localhost.example.test",
            "https://app.example.test/base",
            "https://user@app.example.test",
            "https://app.example.test/?x=1",
        ] {
            assert_eq!(own(&[("platform.public-base-url", json!(base))]), None, "{base}");
        }
        // `platform.ui-base-url` wins, also when it is no bare origin.
        let both = |ui: &str| {
            own(&[
                ("platform.public-base-url", json!("https://api.example.test")),
                ("platform.ui-base-url", json!(ui)),
            ])
        };
        assert_eq!(
            both("https://app.example.test").as_deref(),
            Some("https://app.example.test")
        );
        assert_eq!(both("https://app.example.test/ui"), None);
    }

    /// Kn-dev spec ops/dev-quickstart C3: sign-out returns to the platform's own address, and the
    /// address is a listed origin.
    #[test]
    fn the_platform_address_is_listed_for_sign_out_and_cors() {
        let own = Some("http://localhost:8080");
        for allowed in [
            "http://localhost:8080",
            "http://localhost:8080/",
            "http://localhost:8080/acme/?from=shell",
        ] {
            assert!(platform_post_logout(&shell(), allowed, own), "{allowed}");
        }
        for refused in [
            "http://localhost:8081/",
            "https://localhost:8080/",
            "http://localhost:8080/#x",
            "http://user@localhost:8080/",
        ] {
            assert!(!platform_post_logout(&shell(), refused, own), "{refused}");
        }
        assert!(!platform_post_logout(&shell(), "http://localhost:8080/", None));
        let mut exact = shell();
        exact.post_logout_redirect_rule = Some(PostLogoutRule::Exact);
        assert!(!platform_post_logout(&exact, "http://localhost:8080/", own));

        let origins = |base: &str| {
            crate::settings::tests::values_with(&[("platform.public-base-url", json!(base))]).cors_origins()
        };
        assert_eq!(
            origins("http://localhost:8080"),
            ["http://localhost:5173", "http://localhost:8080"]
        );
        assert_eq!(origins("http://localhost:5173"), ["http://localhost:5173"]);
        assert_eq!(origins("http://app.example.test"), ["http://localhost:5173"]);
    }

    /// R27: exactly `https://<host>/auth/callback`; `http`, a port, another path, a query, a
    /// fragment, userinfo and every refused spelling are refused.
    #[test]
    fn custom_host_needs_https_and_the_exact_path() {
        let client = shell();
        assert_eq!(
            callback_node(&client, "https://portal.customer.example/auth/callback", &ours),
            Some(NODE)
        );
        for refused in [
            "http://portal.customer.example/auth/callback",
            "https://portal.customer.example:443/auth/callback",
            "https://portal.customer.example:8443/auth/callback",
            "https://portal.customer.example/auth/callback?x=1",
            "https://portal.customer.example/auth/callback#x",
            "https://portal.customer.example/auth/callback/",
            "https://portal.customer.example/acme/auth/callback",
            "https://portal.customer.example/auth/./callback",
            "https://portal.customer.example/auth%2Fcallback",
            "https://PORTAL.customer.example/auth/callback",
            "https://portal.customer.example./auth/callback",
            "https://user@portal.customer.example/auth/callback",
            "HTTPS://portal.customer.example/auth/callback",
            "https://portal.customer.example",
        ] {
            assert_eq!(callback_node(&client, refused, &ours), None, "{refused}");
        }
        // Not the shell: a first-party client with another rule, or a third-party one.
        let mut loopback = shell();
        loopback.redirect_rule = RedirectRule::LoopbackTenantCallback;
        assert_eq!(
            callback_node(&loopback, "https://portal.customer.example/auth/callback", &ours),
            None
        );
        let mut third = shell();
        third.first_party = false;
        assert_eq!(
            callback_node(&third, "https://portal.customer.example/auth/callback", &ours),
            None
        );
    }

    /// R27: the lookup is the issuer tenant's, so another tenant's host does not resolve.
    #[test]
    fn another_tenants_host_is_refused() {
        let client = shell();
        assert_eq!(
            callback_node(&client, "https://shop.other.example/auth/callback", &ours),
            None
        );
        assert_eq!(post_logout_node(&client, "https://shop.other.example/", &ours), None);
        // Nothing resolves before the registry loads.
        assert_eq!(
            callback_node(&client, "https://portal.customer.example/auth/callback", &|_| None),
            None
        );
    }

    /// R27, R29: any path and query on the host, for the shell's `redirect-origin` rule only.
    #[test]
    fn post_logout_hosts_only_for_origin_tenant_callback_clients() {
        let client = shell();
        for allowed in [
            "https://portal.customer.example",
            "https://portal.customer.example/",
            "https://portal.customer.example/signed-out?from=shell",
        ] {
            assert_eq!(post_logout_node(&client, allowed, &ours), Some(NODE), "{allowed}");
        }
        for refused in [
            "http://portal.customer.example/",
            "https://portal.customer.example:8443/",
            "https://portal.customer.example/#x",
            "https://PORTAL.customer.example/",
        ] {
            assert_eq!(post_logout_node(&client, refused, &ours), None, "{refused}");
        }
        let mut exact = shell();
        exact.post_logout_redirect_rule = Some(PostLogoutRule::Exact);
        assert_eq!(
            post_logout_node(&exact, "https://portal.customer.example/", &ours),
            None
        );
        let mut loopback = shell();
        loopback.redirect_rule = RedirectRule::LoopbackTenantCallback;
        assert_eq!(
            post_logout_node(&loopback, "https://portal.customer.example/", &ours),
            None
        );
        let mut third = shell();
        third.first_party = false;
        assert_eq!(
            post_logout_node(&third, "https://portal.customer.example/", &ours),
            None
        );
    }
}
