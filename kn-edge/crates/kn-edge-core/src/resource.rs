//! OAuth protected resources (kn-dev spec p8/07 C2–C5): the resource URI of a resource route,
//! its RFC 9728 metadata URL, and the metadata path's resource.
//!
//! A resource route is a derived module route with `oauthResource` (kn-routes `Route`). Its URI is
//! kn-routes' one builder over `platform.public-base-url`
//! ([`kn_routes::module::route_resource_uri`]); while the setting is blank no route is a resource
//! here. The metadata URL inserts [`METADATA_PREFIX`] between the URI's origin and its path (RFC
//! 9728 §3.1), so the edge's route `edge.oauth-protected-resource` (`/.well-known/oauth-protected-resource/**`)
//! receives the URI's path after the prefix.

use kn_routes::Route;
use kn_routes::module::{normalize_resource, resource_uri, route_resource_uri};

/// The well-known path of RFC 9728 protected-resource metadata.
pub const METADATA_PREFIX: &str = "/.well-known/oauth-protected-resource";

/// `uri` as its origin (`scheme://authority`) and its path (from the first `/` after the
/// authority). `None` for a URI without a path.
fn split(uri: &str) -> Option<(&str, &str)> {
    let start = uri.find("://")? + 3;
    let slash = uri[start..].find('/')? + start;
    Some((&uri[..slash], &uri[slash..]))
}

/// The resource URI of `route` in tenant `slug` (kn-dev spec p8/07 C2), when it is a resource
/// route and `public_base` is a usable base URL.
pub fn of_route(public_base: &str, slug: &str, route: &Route) -> Option<String> {
    if !route.oauth_resource {
        return None;
    }
    route_resource_uri(public_base, slug, route)
}

/// `{public base}/{slug}/modules/`: every resource URI of tenant `slug` starts with it (kn-dev
/// spec p8/07 C5). `None` while the base is not usable.
pub fn tenant_prefix(public_base: &str, slug: &str) -> Option<String> {
    let probe = resource_uri(public_base, slug, "m", "/")?;
    probe.strip_suffix('m').map(str::to_owned)
}

/// The RFC 9728 metadata URL of `resource` (kn-dev spec p8/07 C4): the well-known prefix between
/// the origin and the path.
pub fn metadata_url(resource: &str) -> Option<String> {
    let (origin, path) = split(resource)?;
    Some(format!("{origin}{METADATA_PREFIX}{path}"))
}

/// What a metadata request names (kn-dev spec p8/07 C3): the tenant's slug and the resource URI's
/// path, after the one normalization (C2: exactly one trailing `/` removed). `request_path` is
/// the request's path, without the query. `None` for anything that cannot name a resource of
/// this base: the origin root, a path outside the base's own path, no slug.
pub fn metadata_target<'a>(public_base: &str, request_path: &'a str) -> Option<(&'a str, &'a str)> {
    let rest = normalize_resource(request_path.strip_prefix(METADATA_PREFIX)?);
    let probe = resource_uri(public_base, "s", "m", "/")?;
    let (_, probe_path) = split(&probe)?;
    let base_path = probe_path.strip_suffix("/s/modules/m")?;
    let after = rest.strip_prefix(base_path)?.strip_prefix('/')?;
    let slug = after.split('/').next().filter(|slug| !slug.is_empty())?;
    Some((slug, rest))
}

/// `true` when `resource`'s path is `path` (the metadata request's [`metadata_target`]).
pub fn has_path(resource: &str, path: &str) -> bool {
    split(resource).is_some_and(|(_, own)| own == path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::Value;

    use super::*;

    /// Kn-dev spec p8/07 C2: kn-protocol's shared vectors, read in place. The edge builds with
    /// kn-routes' one function and compares by its one normalization.
    #[test]
    fn resource_uri_vectors() {
        let vectors: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../kn-protocol/schemas/module/resource-uri-vectors.json"
        )))
        .unwrap();
        for v in vectors["build"].as_array().unwrap() {
            let s = |k: &str| v[k].as_str().unwrap();
            let uri = resource_uri(s("base"), s("slug"), s("moduleId"), s("path")).unwrap();
            assert_eq!(uri, s("uri"), "{v}");
            // The metadata path of the built URI names it back.
            let url = metadata_url(&uri).unwrap();
            let path = &url[url.find(METADATA_PREFIX).unwrap()..];
            let (slug, rest) = metadata_target(s("base"), path).unwrap();
            assert_eq!(slug, s("slug"), "{v}");
            assert!(has_path(&uri, rest), "{v}");
            let slashed = format!("{path}/");
            assert_eq!(metadata_target(s("base"), &slashed), Some((slug, rest)), "{v}");
        }
        for v in vectors["match"].as_array().unwrap() {
            let input = v["input"].as_str().unwrap();
            assert_eq!(
                normalize_resource(input) == v["canonical"].as_str().unwrap(),
                v["matches"].as_bool().unwrap(),
                "{v}"
            );
        }
    }

    #[test]
    fn metadata_url_inserts_the_well_known_prefix() {
        assert_eq!(
            metadata_url("https://app.example.test/acme/modules/kn-mcp").as_deref(),
            Some("https://app.example.test/.well-known/oauth-protected-resource/acme/modules/kn-mcp")
        );
        assert_eq!(
            metadata_url("https://app.example.test/kn/acme/modules/kn-mcp").as_deref(),
            Some("https://app.example.test/.well-known/oauth-protected-resource/kn/acme/modules/kn-mcp")
        );
        assert_eq!(metadata_url("https://app.example.test"), None);
    }

    #[test]
    fn metadata_target_refuses_the_root_and_other_paths() {
        let base = "https://app.example.test";
        for path in [
            "/.well-known/oauth-protected-resource",
            "/.well-known/oauth-protected-resource/",
            "/.well-known/oauth-protected-resource//",
            "/.well-known/other/acme/modules/kn-mcp",
        ] {
            assert_eq!(metadata_target(base, path), None, "{path}");
        }
        // A base with a path: only paths under it.
        let based = "https://app.example.test/kn";
        assert_eq!(
            metadata_target(based, "/.well-known/oauth-protected-resource/acme/modules/kn-mcp"),
            None
        );
        assert_eq!(
            metadata_target(based, "/.well-known/oauth-protected-resource/kn/acme/modules/kn-mcp"),
            Some(("acme", "/kn/acme/modules/kn-mcp"))
        );
        // A blank base names nothing.
        assert_eq!(
            metadata_target("", "/.well-known/oauth-protected-resource/acme/modules/kn-mcp"),
            None
        );
        assert_eq!(tenant_prefix("", "acme"), None);
        assert_eq!(
            tenant_prefix("https://App.example.test/", "acme").as_deref(),
            Some("https://app.example.test/acme/modules/")
        );
    }
}
