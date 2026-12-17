//! A connected app's `meta.warnings` (kn-dev spec p10/15 R9, R10): `API_ORIGIN_NOT_ALLOWED` for
//! each web redirect origin of the app that the tenant's effective `edge.cors.allowed-origin-patterns`
//! do not match. The tenant API's CORS is the tenant's own setting (the edge holds no app
//! registry), so the common mistake, an app whose origin the tenant API refuses, is shown on the
//! item instead of found in a browser console. Never a refusal: a native app's redirect is not a
//! web origin, and listing the origin clears the warning on the next read.
//!
//! Served on a single-record read of `connected-apps` only, like every [`RecordMeta`] member. The
//! patterns are read in the read's own transaction (tenant value, else platform value, else the
//! definition's default), so nothing is cached and nothing needs refreshing (CLAUDE.md rule 3).

use core_api::error::ApiError;
use core_api::record_meta::{MetaCaller, RecordMeta};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

/// The collection whose items carry the member.
pub const CONNECTED_APPS: &str = "connected-apps";
/// The member's name under the resource's `meta`.
pub const MEMBER: &str = "warnings";
/// The warning's code (`errors.yaml`).
pub const CODE: &str = "API_ORIGIN_NOT_ALLOWED";
/// The setting whose patterns decide.
const PATTERNS: &str = "edge.cors.allowed-origin-patterns";

const REDIRECTS: &str = "SELECT redirect_uris FROM connected_app WHERE tenant_id = $1 AND id = $2";
const EFFECTIVE: &str = "SELECT COALESCE(\
        (SELECT v.value FROM setting_value v WHERE v.tenant_id = $1 AND v.scope = 'tenant' AND v.key = $2), \
        (SELECT v.value FROM setting_platform_value v WHERE v.scope = 'platform' AND v.key = $2), \
        (SELECT d.default_value FROM setting_definition d WHERE d.key = $2))";

/// The [`RecordMeta`] of `connected-apps`.
#[derive(Clone, Copy, Debug, Default)]
pub struct AppOriginWarnings;

/// A `scheme://host[:port]` origin, lowercase, of an `http` or `https` URL; `None` for any other
/// scheme (a native app's private-use redirect) and for an IP-literal loopback host (a native
/// app's loopback redirect, RFC 8252 §7.3), neither of which is a browser origin.
pub fn web_origin(uri: &str) -> Option<String> {
    let (scheme, rest) = uri.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
        .to_ascii_lowercase();
    let host = authority.rsplit_once(':').map_or(authority.as_str(), |(host, port)| {
        if port.bytes().all(|b| b.is_ascii_digit()) && !authority.ends_with(']') {
            host
        } else {
            authority.as_str()
        }
    });
    if host.is_empty() || host == "127.0.0.1" || host == "[::1]" {
        return None;
    }
    Some(format!("{scheme}://{authority}"))
}

/// Whether `origin` matches `pattern`: the edge's grammar (spec p1/10 → CORS). A pattern is a
/// whole origin; `*` is only the whole leftmost host label and matches one or more labels.
pub fn matches(pattern: &str, origin: &str) -> bool {
    let pattern = pattern.to_ascii_lowercase();
    let Some((p_scheme, p_rest)) = pattern.split_once("://") else {
        return false;
    };
    let Some((o_scheme, o_rest)) = origin.split_once("://") else {
        return false;
    };
    if p_scheme != o_scheme {
        return false;
    }
    match p_rest.strip_prefix("*.") {
        None => p_rest == o_rest,
        Some(suffix) => {
            let (p_host, p_port) = split_port(suffix);
            let (o_host, o_port) = split_port(o_rest);
            p_port == o_port && o_host.len() > p_host.len() + 1 && o_host.ends_with(&format!(".{p_host}"))
        }
    }
}

fn split_port(authority: &str) -> (&str, Option<&str>) {
    match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) && !port.is_empty() => (host, Some(port)),
        _ => (authority, None),
    }
}

/// The web origins of `redirect_uris` that none of `patterns` match, sorted and without repeats.
pub fn unmatched(redirect_uris: &[String], patterns: &[String]) -> Vec<String> {
    let mut origins: Vec<String> = redirect_uris
        .iter()
        .filter_map(|uri| web_origin(uri))
        .filter(|origin| !patterns.iter().any(|pattern| matches(pattern, origin)))
        .collect();
    origins.sort();
    origins.dedup();
    origins
}

impl RecordMeta for AppOriginWarnings {
    fn member(&self) -> &'static str {
        MEMBER
    }

    fn prepare<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<Value>, ApiError>> {
        async move {
            if collection != CONNECTED_APPS {
                return Ok(None);
            }
            let internal = |e: sqlx::Error| ApiError::internal(&e);
            let tenant = tx.tenant().as_uuid();
            let uris: Option<Value> = sqlx::query_scalar(REDIRECTS)
                .bind(tenant)
                .bind(id)
                .fetch_optional(tx.conn())
                .await
                .map_err(internal)?;
            let uris: Vec<String> = uris.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
            if uris.iter().all(|uri| web_origin(uri).is_none()) {
                return Ok(None);
            }
            let patterns: Option<Value> = sqlx::query_scalar(EFFECTIVE)
                .bind(tenant)
                .bind(PATTERNS)
                .fetch_one(tx.conn())
                .await
                .map_err(internal)?;
            let patterns: Vec<String> = patterns
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let origins = unmatched(&uris, &patterns);
            Ok((!origins.is_empty()).then(|| json!(origins)))
        }
        .boxed()
    }

    fn finish<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        prepared: Value,
        _caller: &'a MetaCaller<'a>,
    ) -> BoxFuture<'a, Result<Value, ApiError>> {
        async move {
            let origins: Vec<String> = serde_json::from_value(prepared).unwrap_or_default();
            Ok(Value::Array(
                origins
                    .into_iter()
                    .map(|origin| {
                        json!({
                            "code": CODE,
                            "origin": origin,
                            "detail": "The tenant API's CORS does not allow this origin: add it to \
                                       edge.cors.allowed-origin-patterns, or a browser app on it cannot call the API.",
                        })
                    })
                    .collect(),
            ))
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Kn-dev spec p10/15 R9: only web origins count; a native redirect is not one.
    #[test]
    fn only_web_origins_are_checked() {
        assert_eq!(
            web_origin("https://App.Example.test/cb?x=1").as_deref(),
            Some("https://app.example.test")
        );
        assert_eq!(
            web_origin("http://localhost:5173/").as_deref(),
            Some("http://localhost:5173")
        );
        assert_eq!(web_origin("com.example.app:/cb"), None);
        assert_eq!(web_origin("http://127.0.0.1:8123/cb"), None);
        assert_eq!(web_origin("http://[::1]:8123/cb"), None);
    }

    /// Kn-dev spec p10/15 R9, R10: the edge's pattern grammar; listing the origin clears it.
    #[test]
    fn patterns_follow_the_edge_grammar() {
        assert!(matches("https://app.example.test", "https://app.example.test"));
        assert!(!matches("https://app.example.test", "http://app.example.test"));
        assert!(!matches("https://app.example.test", "https://app.example.test:8443"));
        assert!(matches("https://*.example.test", "https://a.b.example.test"));
        assert!(!matches("https://*.example.test", "https://example.test"));
        assert!(!matches("https://*.example.test", "https://evilexample.test"));
        assert!(matches("https://*.example.test:8443", "https://a.example.test:8443"));
        let uris = list(&[
            "https://app.example.test/cb",
            "com.example:/cb",
            "https://other.test/cb",
        ]);
        assert_eq!(
            unmatched(&uris, &[]),
            ["https://app.example.test", "https://other.test"]
        );
        assert_eq!(
            unmatched(&uris, &list(&["https://app.example.test"])),
            ["https://other.test"]
        );
        assert!(unmatched(&uris, &list(&["https://app.example.test", "https://other.test"])).is_empty());
    }
}
