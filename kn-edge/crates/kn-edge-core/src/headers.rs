//! Response-header profiles (spec p1/10 → Security headers; pipeline step 14). The platform
//! setting `edge.response-headers` maps a profile name to headers and values. The edge sets the
//! headers of the route's profile on every response it sends, its own errors and preflights
//! included: a header in the profile replaces the upstream's, a header not in it passes through.
//!
//! The setting's schema (core's `x-kn-check` `response-header-profiles`) refuses a name that is
//! not a token, a value that is not a field value, the names `Set-Cookie`, `Content-Type`,
//! `Content-Length`, `Transfer-Encoding`, `Location`, `Kn-*` and `Access-Control-*`, and any `{`
//! or `}` outside the one placeholder `{issuerOrigin}`. The edge checks the same rules again
//! ([`check`]) and keeps the compiled default when a stored value breaks one.

use std::collections::BTreeMap;

use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;

/// The profile of every route that names none, and of errors before a route matched.
pub const DEFAULT_PROFILE: &str = "api";
/// The one placeholder a value may hold.
pub const ISSUER_ORIGIN: &str = "{issuerOrigin}";

const FORBIDDEN: [&str; 5] = [
    "set-cookie",
    "content-type",
    "content-length",
    "transfer-encoding",
    "location",
];
const FORBIDDEN_PREFIXES: [&str; 2] = ["kn-", "access-control-"];

/// The parsed profiles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profiles(BTreeMap<String, Vec<(HeaderName, HeaderValue)>>);

/// Every problem of a stored `edge.response-headers` value; empty when it is valid.
pub fn check(value: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(profiles) = value.as_object() else {
        return vec!["must be an object of profiles".into()];
    };
    for (profile, headers) in profiles {
        let Some(headers) = headers.as_object() else {
            problems.push(format!("{profile}: must be an object of headers"));
            continue;
        };
        for (name, value) in headers {
            let lower = name.to_ascii_lowercase();
            if HeaderName::from_bytes(name.as_bytes()).is_err() {
                problems.push(format!("{profile}.{name}: not a header name"));
            } else if FORBIDDEN.contains(&lower.as_str()) || FORBIDDEN_PREFIXES.iter().any(|p| lower.starts_with(p)) {
                problems.push(format!("{profile}.{name}: the edge may not set this header"));
            }
            match value.as_str() {
                None => problems.push(format!("{profile}.{name}: must be a string")),
                Some(text) => {
                    if text.replace(ISSUER_ORIGIN, "").contains(['{', '}']) {
                        problems.push(format!("{profile}.{name}: braces only in {ISSUER_ORIGIN}"));
                    }
                    if HeaderValue::from_str(text).is_err() {
                        problems.push(format!("{profile}.{name}: not a field value"));
                    }
                }
            }
        }
    }
    problems
}

impl Profiles {
    /// Parses the setting, filling `{issuerOrigin}` with `issuer_origin`.
    pub fn parse(value: &Value, issuer_origin: &str) -> Result<Self, Vec<String>> {
        let problems = check(value);
        if !problems.is_empty() {
            return Err(problems);
        }
        let mut profiles = BTreeMap::new();
        for (profile, headers) in value.as_object().into_iter().flatten() {
            let mut list = Vec::new();
            for (name, value) in headers.as_object().into_iter().flatten() {
                let text = value.as_str().unwrap_or_default().replace(ISSUER_ORIGIN, issuer_origin);
                match (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(&text)) {
                    (Ok(name), Ok(value)) => list.push((name, value)),
                    _ => return Err(vec![format!("{profile}.{name}: not a valid header once filled")]),
                }
            }
            profiles.insert(profile.clone(), list);
        }
        Ok(Self(profiles))
    }

    /// The headers of `profile`. An unknown profile answers the [`DEFAULT_PROFILE`]'s headers
    /// (fail closed: the strictest seeded set), and logs once per call site.
    pub fn headers(&self, profile: &str) -> &[(HeaderName, HeaderValue)] {
        if let Some(list) = self.0.get(profile) {
            return list;
        }
        tracing::warn!(profile, "unknown response-header profile; the api profile applies");
        self.0.get(DEFAULT_PROFILE).map_or(&[], Vec::as_slice)
    }

    /// Sets the headers of `profile` on `headers`, replacing any value already there.
    pub fn apply(&self, profile: &str, headers: &mut HeaderMap) {
        for (name, value) in self.headers(profile) {
            headers.insert(name.clone(), value.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::settings;

    fn seeded() -> Value {
        settings::definitions()
            .into_iter()
            .find(|d| d.key == settings::RESPONSE_HEADERS)
            .unwrap()
            .default
    }

    #[test]
    fn seeded_profiles_pass_the_check() {
        assert!(check(&seeded()).is_empty());
        let profiles = Profiles::parse(&seeded(), "https://auth.example.test").unwrap();
        let api: Vec<&str> = profiles.headers("api").iter().map(|(n, _)| n.as_str()).collect();
        assert!(api.contains(&"content-security-policy") && api.contains(&"cache-control"));
        let identity: Vec<&str> = profiles.headers("identity").iter().map(|(n, _)| n.as_str()).collect();
        assert!(!identity.contains(&"content-security-policy") && !identity.contains(&"referrer-policy"));
    }

    #[test]
    fn profile_replaces_upstream_value() {
        let profiles = Profiles::parse(&seeded(), "https://auth.example.test").unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("cache-control", HeaderValue::from_static("public, max-age=600"));
        headers.append("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        profiles.apply("api", &mut headers);
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers.get_all("x-frame-options").iter().count(), 1);
        assert_eq!(headers["x-frame-options"], "DENY");
    }

    #[test]
    fn unlisted_header_passes_through() {
        let profiles = Profiles::parse(&seeded(), "https://auth.example.test").unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("etag", HeaderValue::from_static("\"v1\""));
        headers.insert("cache-control", HeaderValue::from_static("private"));
        profiles.apply("identity", &mut headers);
        assert_eq!(headers["etag"], "\"v1\"");
        // The identity profile leaves Cache-Control to kn-identity.
        assert_eq!(headers["cache-control"], "private");
    }

    #[test]
    fn forbidden_header_names_are_refused_by_schema() {
        for name in [
            "Set-Cookie",
            "Content-Type",
            "content-length",
            "Transfer-Encoding",
            "Location",
            "Kn-Assertion",
            "Access-Control-Allow-Origin",
            "bad name",
        ] {
            let value = json!({ "api": { name: "x" } });
            assert!(!check(&value).is_empty(), "{name}");
        }
        assert!(!check(&json!({ "api": { "X-Ok": "line\nbreak" } })).is_empty());
        assert!(!check(&json!(["api"])).is_empty());
    }

    #[test]
    fn issuer_origin_placeholder_is_filled_from_the_issuer_uri() {
        let value = json!({ "shell": {
            "Content-Security-Policy": "connect-src 'self' {issuerOrigin}; form-action 'self' {issuerOrigin}"
        }});
        assert!(check(&value).is_empty());
        let profiles = Profiles::parse(&value, "https://auth.example.test").unwrap();
        assert_eq!(
            profiles.headers("shell")[0].1,
            "connect-src 'self' https://auth.example.test; form-action 'self' https://auth.example.test"
        );
    }

    #[test]
    fn other_braces_are_refused_by_schema() {
        for text in [
            "{issuerorigin}",
            "{other}",
            "a } b",
            "{issuerOrigin",
            "{{issuerOrigin}}",
        ] {
            let value = json!({ "api": { "Content-Security-Policy": text } });
            assert!(!check(&value).is_empty(), "{text}");
        }
        // The setting's JSON Schema pattern agrees.
        let schema = settings::definitions()
            .into_iter()
            .find(|d| d.key == settings::RESPONSE_HEADERS)
            .unwrap()
            .schema;
        let pattern = schema
            .pointer("/additionalProperties/additionalProperties/pattern")
            .and_then(Value::as_str)
            .unwrap();
        let re = regex::Regex::new(pattern).unwrap();
        assert!(re.is_match("default-src 'self' {issuerOrigin}"));
        assert!(!re.is_match("{other}"));
    }

    #[test]
    fn unknown_profile_falls_back_to_api() {
        let profiles = Profiles::parse(&seeded(), "https://auth.example.test").unwrap();
        assert_eq!(profiles.headers("unknown"), profiles.headers("api"));
    }
}
