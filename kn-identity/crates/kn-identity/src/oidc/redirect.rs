//! Custom hosts as redirect and post-logout targets (kn-dev spec p9/10 R27, R29).
//!
//! Only a first-party `origin-tenant-callback` client of `identity.clients` (the shell's
//! `kelta-platform`: never a connected app, a URL client or a native or loopback client) may
//! name a custom host:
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

/// Whether `client` may name a custom host at all: a first-party `origin-tenant-callback`
/// client of `identity.clients`.
fn may_use_custom_hosts(client: &Client) -> bool {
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
    if !may_use_custom_hosts(client) {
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
    if !may_use_custom_hosts(client) || client.post_logout_redirect_rule != Some(PostLogoutRule::RedirectOrigin) {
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
