//! Response-header profiles (spec p1/10 → Security headers; pipeline step 14). The platform
//! setting `edge.response-headers` maps a profile name to headers and values. The edge sets the
//! headers of the route's profile on every response it sends, its own errors and preflights
//! included: a header in the profile replaces the upstream's, a header not in it passes through.
//!
//! The setting's schema (core's `x-kn-check` `response-header-profiles`) refuses a name that is
//! not a token, a value that is not a field value, the names `Set-Cookie`, `Content-Type`,
//! `Content-Length`, `Transfer-Encoding`, `Location`, `Kn-*` and `Access-Control-*`, and any `{`
//! or `}` outside the [`PLACEHOLDERS`]. The edge checks the same rules again ([`check`]) and
//! keeps the compiled default when a stored value breaks one.
//!
//! The placeholders (spec p2/09a → The CSP hash, X5; spec p2/05 D11; kn-dev spec p6/04 C16):
//!
//! - `{issuerOrigin}` is filled once per settings snapshot with the issuer base's origin.
//! - `{imageOrigins}` is filled once per settings snapshot with the origins of the setting
//!   `edge.image-origins`, space-separated ([`Fills`]). An empty list fills it with nothing, as
//!   for `{scriptHashes}` below (`img-src 'self' data: {imageOrigins};` becomes
//!   `img-src 'self' data:;`).
//! - `{connectOrigins}` (kn-dev spec p6/04 C16) is filled the same way with the origins of the
//!   setting `edge.connect-origins` (`connect-src 'self' {issuerOrigin} {connectOrigins};`), so
//!   the shell may `fetch` a store's public origin, such as a presigned upload's.
//! - `{scriptHashes}` is filled per response from the upstream's `Kn-Script-Hashes` header
//!   ([`script_hashes`]): 1 to 8 tokens `'sha256-<43 base64 characters>='`, separated by single
//!   spaces. An absent or broken header fills it with nothing, and the space before it goes too
//!   (`script-src 'self' {scriptHashes};` becomes `script-src 'self';`). The edge's own replies
//!   always fill it with nothing.
//! - `{isolatedUiOrigin}` (kn-dev spec p4/14 C8) is filled once per settings snapshot with the
//!   origin of `edge.isolated-ui.origin`, or with `'none'` while isolated UI is off
//!   ([`Fills::isolated_ui_origin`]). Unlike the others it never fills with nothing, so a
//!   `frame-src {isolatedUiOrigin}` directive never falls open. The edge's own replies always
//!   fill it with `'none'`: only an upstream's answer carries the origin.
//!
//! Every `Kn-*` header of an upstream response is removed on every route ([`strip_response`]):
//! `Kn-` is the edge's namespace in both directions.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;

/// The profile of every route that names none, and of errors before a route matched.
pub const DEFAULT_PROFILE: &str = "api";
/// The placeholder filled with the issuer base's origin.
pub const ISSUER_ORIGIN: &str = "{issuerOrigin}";
/// The placeholder filled per response from the upstream's [`KN_SCRIPT_HASHES`].
pub const SCRIPT_HASHES: &str = "{scriptHashes}";
/// The placeholder filled with the setting `edge.image-origins` (spec p2/05 D11).
pub const IMAGE_ORIGINS: &str = "{imageOrigins}";
/// The placeholder filled with the setting `edge.connect-origins` (kn-dev spec p6/04 C16).
pub const CONNECT_ORIGINS: &str = "{connectOrigins}";
/// The placeholder filled with the isolated origin, or `'none'` (kn-dev spec p4/14 C8).
pub const ISOLATED_UI_ORIGIN: &str = "{isolatedUiOrigin}";
/// The fill of [`ISOLATED_UI_ORIGIN`] while isolated UI is off, and in the edge's own replies.
pub const NONE_SOURCE: &str = "'none'";
/// Every placeholder a value may hold; any other `{` or `}` is refused.
pub const PLACEHOLDERS: [&str; 5] = [
    ISSUER_ORIGIN,
    SCRIPT_HASHES,
    IMAGE_ORIGINS,
    CONNECT_ORIGINS,
    ISOLATED_UI_ORIGIN,
];
/// The profile of the isolated host's answers (kn-dev spec p4/14 C6): while the effective
/// `edge.response-headers` has none, isolated UI is off (C2).
pub const ISOLATED_UI_PROFILE: &str = "isolated-ui";
/// The upstream response header that fills [`SCRIPT_HASHES`] (lowercase).
pub const KN_SCRIPT_HASHES: &str = "kn-script-hashes";
/// The most tokens [`KN_SCRIPT_HASHES`] may hold.
pub const MAX_SCRIPT_HASHES: usize = 8;

const FORBIDDEN: [&str; 5] = [
    "set-cookie",
    "content-type",
    "content-length",
    "transfer-encoding",
    "location",
];
const FORBIDDEN_PREFIXES: [&str; 2] = ["kn-", "access-control-"];

/// The values of the placeholders filled once per settings snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fills {
    /// `{issuerOrigin}`: the issuer base's origin.
    pub issuer_origin: String,
    /// `{imageOrigins}`: the origins of `edge.image-origins`, space-separated; empty for none.
    pub image_origins: String,
    /// `{connectOrigins}`: the origins of `edge.connect-origins`, space-separated; empty for none.
    pub connect_origins: String,
    /// `{isolatedUiOrigin}`: the isolated origin, or `None` while isolated UI is off, which fills
    /// [`NONE_SOURCE`].
    pub isolated_ui_origin: Option<String>,
}

impl Fills {
    /// `text` with `{issuerOrigin}`, `{imageOrigins}` and `{connectOrigins}` filled, and
    /// `{isolatedUiOrigin}` filled with `isolated` (never empty); `{scriptHashes}` is kept.
    fn fill(&self, text: &str, isolated: &str) -> String {
        let text = fill(text, ISSUER_ORIGIN, &self.issuer_origin);
        let text = fill(&text, IMAGE_ORIGINS, &self.image_origins);
        let text = fill(&text, CONNECT_ORIGINS, &self.connect_origins);
        fill(&text, ISOLATED_UI_ORIGIN, isolated)
    }

    /// The fill of `{isolatedUiOrigin}` in an upstream's answer.
    fn isolated(&self) -> &str {
        self.isolated_ui_origin
            .as_deref()
            .filter(|origin| !origin.is_empty())
            .unwrap_or(NONE_SOURCE)
    }
}

/// The parsed profiles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profiles {
    /// Each profile's headers for the edge's own replies: `{issuerOrigin}`, `{imageOrigins}` and
    /// `{connectOrigins}` filled, `{scriptHashes}` filled with nothing and `{isolatedUiOrigin}` with `'none'`.
    headers: BTreeMap<String, Vec<(HeaderName, HeaderValue)>>,
    /// Each profile's headers whose value an upstream's answer fills differently (it holds
    /// `{scriptHashes}` or `{isolatedUiOrigin}`), every placeholder but `{scriptHashes}` filled.
    templates: BTreeMap<String, Vec<(HeaderName, String)>>,
    /// The profiles whose templates hold `{scriptHashes}`.
    hashed: BTreeSet<String>,
}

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
                    // Each placeholder becomes a non-brace, so removing one never joins another.
                    let bare = PLACEHOLDERS.iter().fold(text.to_owned(), |t, p| t.replace(p, "_"));
                    if bare.contains(['{', '}']) {
                        let placeholders = PLACEHOLDERS.join(", ");
                        problems.push(format!("{profile}.{name}: braces only in {placeholders}"));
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
    /// Parses the setting, filling `{issuerOrigin}`, `{imageOrigins}`, `{connectOrigins}` and
    /// `{isolatedUiOrigin}` from `fills`. A value holding `{scriptHashes}` or `{isolatedUiOrigin}` is also kept as a
    /// template for [`Profiles::upstream_templates`].
    pub fn parse(value: &Value, fills: &Fills) -> Result<Self, Vec<String>> {
        let problems = check(value);
        if !problems.is_empty() {
            return Err(problems);
        }
        let mut profiles = Self::default();
        for (profile, headers) in value.as_object().into_iter().flatten() {
            let mut list = Vec::new();
            let mut templates = Vec::new();
            for (name, value) in headers.as_object().into_iter().flatten() {
                let raw = value.as_str().unwrap_or_default();
                let reply = fill_script_hashes(&fills.fill(raw, NONE_SOURCE), "");
                let upstream = fills.fill(raw, fills.isolated());
                let header_name = HeaderName::from_bytes(name.as_bytes());
                match (
                    &header_name,
                    HeaderValue::from_str(&reply),
                    HeaderValue::from_str(&fill_script_hashes(&upstream, "")),
                ) {
                    (Ok(header_name), Ok(value), Ok(_)) => {
                        if raw.contains(SCRIPT_HASHES) {
                            profiles.hashed.insert(profile.clone());
                        }
                        if raw.contains(SCRIPT_HASHES) || raw.contains(ISOLATED_UI_ORIGIN) {
                            templates.push((header_name.clone(), upstream));
                        }
                        list.push((header_name.clone(), value));
                    }
                    _ => return Err(vec![format!("{profile}.{name}: not a valid header once filled")]),
                }
            }
            profiles.headers.insert(profile.clone(), list);
            if !templates.is_empty() {
                profiles.templates.insert(profile.clone(), templates);
            }
        }
        Ok(profiles)
    }

    /// The headers of `profile`, `{scriptHashes}` filled with nothing. An unknown profile answers
    /// the [`DEFAULT_PROFILE`]'s headers (fail closed: the strictest seeded set), and logs once
    /// per call site.
    pub fn headers(&self, profile: &str) -> &[(HeaderName, HeaderValue)] {
        if let Some(list) = self.headers.get(profile) {
            return list;
        }
        tracing::warn!(profile, "unknown response-header profile; the api profile applies");
        self.headers.get(DEFAULT_PROFILE).map_or(&[], Vec::as_slice)
    }

    /// The headers of `profile` that an upstream's answer fills differently from the edge's own
    /// replies (their value holds `{scriptHashes}` or `{isolatedUiOrigin}`), as templates for
    /// [`fill_script_hashes`]; empty when the profile has none. An unknown profile answers the
    /// [`DEFAULT_PROFILE`]'s, as [`Profiles::headers`] does.
    pub fn upstream_templates(&self, profile: &str) -> &[(HeaderName, String)] {
        self.templates.get(self.known(profile)).map_or(&[], Vec::as_slice)
    }

    /// Whether `profile` (or the [`DEFAULT_PROFILE`] it falls back to) holds `{scriptHashes}`.
    pub fn has_script_hashes(&self, profile: &str) -> bool {
        self.hashed.contains(self.known(profile))
    }

    /// Whether the parsed value holds `profile` itself (no fallback).
    pub fn contains(&self, profile: &str) -> bool {
        self.headers.contains_key(profile)
    }

    fn known<'a>(&self, profile: &'a str) -> &'a str {
        if self.headers.contains_key(profile) {
            profile
        } else {
            DEFAULT_PROFILE
        }
    }

    /// Sets the headers of `profile` on `headers`, replacing any value already there;
    /// `{scriptHashes}` is filled with nothing (the edge's own replies).
    pub fn apply(&self, profile: &str, headers: &mut HeaderMap) {
        for (name, value) in self.headers(profile) {
            headers.insert(name.clone(), value.clone());
        }
    }
}

/// Whether `token` is `'sha256-<43 base64 characters>='`.
fn is_sha256_source(token: &str) -> bool {
    let Some(digest) = token.strip_prefix("'sha256-").and_then(|t| t.strip_suffix("='")) else {
        return false;
    };
    digest.len() == 43
        && digest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// Whether `value` is 1 to [`MAX_SCRIPT_HASHES`] SHA-256 sources separated by single spaces.
pub fn is_script_hashes(value: &str) -> bool {
    let tokens: Vec<&str> = value.split(' ').collect();
    (1..=MAX_SCRIPT_HASHES).contains(&tokens.len()) && tokens.iter().all(|t| is_sha256_source(t))
}

/// The fill of `{scriptHashes}` for a response of `profile`: the upstream's one
/// `Kn-Script-Hashes` value when it keeps the grammar ([`is_script_hashes`]), else nothing. A
/// broken header logs a warning that names the profile, never the value.
pub fn script_hashes(profile: &str, upstream: &HeaderMap) -> String {
    let mut values = upstream.get_all(KN_SCRIPT_HASHES).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        if upstream.contains_key(KN_SCRIPT_HASHES) {
            tracing::warn!(profile, "Kn-Script-Hashes repeated; script-src gets no hash");
        }
        return String::new();
    };
    match value.to_str() {
        Ok(text) if is_script_hashes(text) => text.to_owned(),
        _ => {
            tracing::warn!(profile, "Kn-Script-Hashes breaks its grammar; script-src gets no hash");
            String::new()
        }
    }
}

/// Logs a warning, once per profile name for the process, when an upstream sends
/// `Kn-Script-Hashes` on a route whose profile has no `{scriptHashes}`: the profile was probably
/// customized before the placeholder existed, and the shell's import map is blocked.
pub fn warn_unused_script_hashes(profile: &str, upstream: &HeaderMap) {
    static WARNED: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    if !upstream.contains_key(KN_SCRIPT_HASHES) {
        return;
    }
    let mut warned = WARNED
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if warned.insert(profile.to_owned()) {
        tracing::warn!(
            profile,
            "an upstream sent Kn-Script-Hashes but the profile has no {SCRIPT_HASHES}; add it to script-src"
        );
    }
}

/// Fills every `{scriptHashes}` of `template` with `hashes`, as [`fill`] does.
pub fn fill_script_hashes(template: &str, hashes: &str) -> String {
    fill(template, SCRIPT_HASHES, hashes)
}

/// Fills every `placeholder` of `template` with `value`. With an empty value, the spaces before
/// the placeholder go when a `;` or the end follows it, so `script-src 'self' {scriptHashes};`
/// becomes `script-src 'self';`; elsewhere the placeholder and the spaces after it go.
fn fill(template: &str, placeholder: &str, value: &str) -> String {
    if !value.is_empty() {
        return template.replace(placeholder, value);
    }
    let mut parts = template.split(placeholder);
    let mut out = String::from(parts.next().unwrap_or_default());
    for part in parts {
        let rest = part.trim_start_matches([' ', '\t']);
        if rest.is_empty() || rest.starts_with(';') {
            out.truncate(out.trim_end_matches([' ', '\t']).len());
        }
        out.push_str(rest);
    }
    out
}

/// Removes every `Kn-*` header of an upstream response (spec p2/09a C5, X6).
pub fn strip_response(headers: &mut HeaderMap) {
    for name in kn_names(headers) {
        headers.remove(name);
    }
}

/// Every `Kn-*` name in `headers`, each once.
pub fn kn_names(headers: &HeaderMap) -> Vec<HeaderName> {
    // Header names in a `HeaderMap` are lowercase.
    headers
        .keys()
        .filter(|n| n.as_str().starts_with("kn-"))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::{settings, testing};

    fn issuer_only() -> Fills {
        Fills {
            issuer_origin: "https://auth.example.test".into(),
            image_origins: String::new(),
            connect_origins: String::new(),
            isolated_ui_origin: None,
        }
    }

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
        let profiles = Profiles::parse(&seeded(), &issuer_only()).unwrap();
        let api: Vec<&str> = profiles.headers("api").iter().map(|(n, _)| n.as_str()).collect();
        assert!(api.contains(&"content-security-policy") && api.contains(&"cache-control"));
        let identity: Vec<&str> = profiles.headers("identity").iter().map(|(n, _)| n.as_str()).collect();
        assert!(!identity.contains(&"content-security-policy") && !identity.contains(&"referrer-policy"));
    }

    /// kn-dev spec p4/02 C6: `cacheable` is the `api` profile without its caching headers, so a
    /// public response (the module JWKS) keeps its own `Cache-Control`.
    #[test]
    fn cacheable_profile_leaves_caching_to_the_upstream() {
        let profiles = Profiles::parse(&seeded(), &issuer_only()).unwrap();
        let names = |profile: &str| -> Vec<String> {
            let mut names: Vec<String> = profiles.headers(profile).iter().map(|(n, _)| n.to_string()).collect();
            names.sort();
            names
        };
        let api: Vec<String> = names("api")
            .into_iter()
            .filter(|n| n != "cache-control" && n != "pragma")
            .collect();
        assert_eq!(names("cacheable"), api);
        let mut headers = HeaderMap::new();
        headers.insert("cache-control", HeaderValue::from_static("public, max-age=300"));
        headers.insert("etag", HeaderValue::from_static("\"k1\""));
        profiles.apply("cacheable", &mut headers);
        assert_eq!(headers["cache-control"], "public, max-age=300");
        assert_eq!(headers["etag"], "\"k1\"");
        assert!(headers.get("pragma").is_none());
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(
            headers["content-security-policy"],
            "default-src 'none'; frame-ancestors 'none'"
        );
    }

    /// kn-dev spec p4/06 C11: the seed holds the `module` profile, the `api` headers with a
    /// sandboxed policy and `Cross-Origin-Resource-Policy`.
    #[test]
    fn seeded_module_profile() {
        let seeded = seeded();
        let module = seeded["module"].as_object().unwrap();
        let api = seeded["api"].as_object().unwrap();
        assert_eq!(
            module["Content-Security-Policy"],
            "sandbox; default-src 'none'; frame-ancestors 'none'"
        );
        assert_eq!(module["Cross-Origin-Resource-Policy"], "same-origin");
        for (name, value) in [
            ("X-Content-Type-Options", "nosniff"),
            ("X-Frame-Options", "DENY"),
            ("Referrer-Policy", "no-referrer"),
            ("Cache-Control", "no-store"),
            ("Pragma", "no-cache"),
        ] {
            assert_eq!(module[name], value, "{name}");
        }
        for name in ["Strict-Transport-Security", "Permissions-Policy"] {
            assert_eq!(module[name], api[name], "{name}");
        }
        assert_eq!(module.len(), 9);
    }

    /// kn-dev spec p5/19 C25: the `static` profile (the CLI's files, `/cli/**`) sets `nosniff`
    /// and `no-referrer` only, so the upstream's caching, content type and policy stand.
    #[test]
    fn static_profile_leaves_caching_and_policy_to_the_upstream() {
        let seeded = seeded();
        let profile = seeded["static"].as_object().unwrap();
        assert_eq!(profile.len(), 2);
        assert_eq!(profile["X-Content-Type-Options"], "nosniff");
        assert_eq!(profile["Referrer-Policy"], "no-referrer");
        let profiles = Profiles::parse(&seeded, &issuer_only()).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            "cache-control",
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
        headers.insert("content-type", HeaderValue::from_static("application/octet-stream"));
        headers.insert("referrer-policy", HeaderValue::from_static("unsafe-url"));
        profiles.apply("static", &mut headers);
        assert_eq!(headers["cache-control"], "public, max-age=31536000, immutable");
        assert_eq!(headers["content-type"], "application/octet-stream");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        for absent in ["content-security-policy", "pragma", "x-frame-options"] {
            assert!(headers.get(absent).is_none(), "{absent}");
        }
    }

    /// kn-dev spec p4/06 C11: whatever a module sends, its answer is sandboxed, not sniffed, not
    /// framed and not cached; the headers core let through stay.
    #[test]
    fn module_profile_replaces_upstream_headers() {
        let profiles = Profiles::parse(&seeded(), &issuer_only()).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("content-security-policy", HeaderValue::from_static("script-src *"));
        headers.insert("cache-control", HeaderValue::from_static("public, max-age=600"));
        headers.append("x-frame-options", HeaderValue::from_static("ALLOWALL"));
        headers.insert("x-content-type-options", HeaderValue::from_static("sniff"));
        headers.insert("cross-origin-resource-policy", HeaderValue::from_static("cross-origin"));
        headers.insert("content-type", HeaderValue::from_static("text/csv"));
        headers.insert(
            "content-disposition",
            HeaderValue::from_static("attachment; filename=\"a.csv\""),
        );
        profiles.apply("module", &mut headers);
        assert_eq!(
            headers["content-security-policy"],
            "sandbox; default-src 'none'; frame-ancestors 'none'"
        );
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["pragma"], "no-cache");
        assert_eq!(headers.get_all("x-frame-options").iter().count(), 1);
        assert_eq!(headers["x-frame-options"], "DENY");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["cross-origin-resource-policy"], "same-origin");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["content-type"], "text/csv");
        assert_eq!(headers["content-disposition"], "attachment; filename=\"a.csv\"");
        // A stored value without the profile falls back to `api`, whose policy has no sandbox.
        let mut stored = seeded();
        stored.as_object_mut().unwrap().remove("module");
        let profiles = Profiles::parse(&stored, &issuer_only()).unwrap();
        let mut headers = HeaderMap::new();
        profiles.apply("module", &mut headers);
        assert_eq!(
            headers["content-security-policy"],
            "default-src 'none'; frame-ancestors 'none'"
        );
    }

    #[test]
    fn profile_replaces_upstream_value() {
        let profiles = Profiles::parse(&seeded(), &issuer_only()).unwrap();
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
        let profiles = Profiles::parse(&seeded(), &issuer_only()).unwrap();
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
        let profiles = Profiles::parse(&value, &issuer_only()).unwrap();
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
            "{scripthashes}",
            "{scriptHashes",
            "{{scriptHashes}}",
            "{scriptHashes} {nonce}",
            "{imageorigins}",
            "{imageOrigins",
            "{{imageOrigins}}",
            "{imageOr{scriptHashes}igins}",
            "{imageOrigins} {nonce}",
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
        assert!(re.is_match("script-src 'self' {scriptHashes}; connect-src {issuerOrigin}"));
        assert!(!re.is_match("{other}"));
        assert!(!re.is_match("{scripthashes}"));
        assert!(re.is_match("img-src 'self' data: {imageOrigins}; connect-src {issuerOrigin}"));
        assert!(!re.is_match("{imageorigins}"));
        assert!(!re.is_match("{imageOr{scriptHashes}igins}"));
    }

    /// Spec p2/05 D11.
    #[test]
    fn image_origins_placeholder_is_filled_from_the_setting() {
        let value = json!({ "shell": {
            "Content-Security-Policy": "default-src 'self'; img-src 'self' data: {imageOrigins}; connect-src 'self' {issuerOrigin}",
            "X-End": "img-src 'self' {imageOrigins}"
        }});
        assert!(check(&value).is_empty());
        let header = |profiles: &Profiles, name: &str| {
            let (_, value) = profiles.headers("shell").iter().find(|(n, _)| n == name).unwrap();
            value.to_str().unwrap().to_owned()
        };
        let fills = Fills {
            issuer_origin: "https://auth.example.test".into(),
            image_origins: "https://images.example.test https://tiles.example.test:8443".into(),
            connect_origins: String::new(),
            isolated_ui_origin: None,
        };
        let profiles = Profiles::parse(&value, &fills).unwrap();
        assert_eq!(
            header(&profiles, "content-security-policy"),
            "default-src 'self'; img-src 'self' data: https://images.example.test https://tiles.example.test:8443; connect-src 'self' https://auth.example.test"
        );
        assert_eq!(
            header(&profiles, "x-end"),
            "img-src 'self' https://images.example.test https://tiles.example.test:8443"
        );
        // No origins: the placeholder and the space before it go, so no stray space is left.
        let profiles = Profiles::parse(&value, &issuer_only()).unwrap();
        assert_eq!(
            header(&profiles, "content-security-policy"),
            "default-src 'self'; img-src 'self' data:; connect-src 'self' https://auth.example.test"
        );
        assert_eq!(header(&profiles, "x-end"), "img-src 'self'");
        // A filled value is not a template: {scriptHashes} templates are unaffected.
        assert!(profiles.upstream_templates("shell").is_empty());
    }

    /// Kn-dev spec p6/04 C16: the seeded `shell` profile's `connect-src` lists
    /// `edge.connect-origins` after the issuer, in edge replies and upstream answers alike; none
    /// leaves today's `connect-src 'self' <issuer>;`.
    #[test]
    fn connect_origins_fill_the_shell_profile() {
        assert!(PLACEHOLDERS.contains(&CONNECT_ORIGINS));
        let fills = Fills {
            connect_origins: "https://files.example.test https://store.example.test:9000".into(),
            ..issuer_only()
        };
        let profiles = Profiles::parse(&seeded(), &fills).unwrap();
        let listed =
            "connect-src 'self' https://auth.example.test https://files.example.test https://store.example.test:9000";
        let csp = header_of(profiles.headers("shell"), "content-security-policy");
        assert_eq!(directive(&csp, "connect-src"), Some(listed));
        let answer = upstream_edits(&profiles, "shell", &upstream(&hash('a')));
        let csp = answer["content-security-policy"].to_str().unwrap();
        assert_eq!(directive(csp, "connect-src"), Some(listed));
        // No origins: the placeholder and the space before it go.
        let profiles = Profiles::parse(&seeded(), &issuer_only()).unwrap();
        let csp = header_of(profiles.headers("shell"), "content-security-policy");
        assert_eq!(
            directive(&csp, "connect-src"),
            Some("connect-src 'self' https://auth.example.test")
        );
        // Only the exact spelling is a placeholder.
        assert!(check(&json!({ "shell": { "Content-Security-Policy": "connect-src {connectOrigins}" }})).is_empty());
        for text in [
            "{connectorigins}",
            "{connectOrigins",
            "{{connectOrigins}}",
            "{connect{imageOrigins}Origins}",
        ] {
            assert!(
                !check(&json!({ "shell": { "Content-Security-Policy": text } })).is_empty(),
                "{text}"
            );
        }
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
        assert!(re.is_match("connect-src 'self' {issuerOrigin} {connectOrigins}"));
        assert!(!re.is_match("{connectorigins}"));
    }

    fn hash(c: char) -> String {
        format!("'sha256-{}='", c.to_string().repeat(43))
    }

    fn upstream(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(KN_SCRIPT_HASHES, HeaderValue::from_str(value).unwrap());
        headers
    }

    #[test]
    fn check_accepts_script_hashes() {
        let value = json!({ "shell": {
            "Content-Security-Policy": "script-src 'self' {scriptHashes}; connect-src {issuerOrigin}"
        }});
        assert!(check(&value).is_empty());
    }

    #[test]
    fn seeded_shell_csp_holds_script_hashes() {
        let profiles = Profiles::parse(&seeded(), &issuer_only()).unwrap();
        let templates = profiles.upstream_templates("shell");
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].0, "content-security-policy");
        assert!(
            templates[0]
                .1
                .contains("script-src 'self' 'wasm-unsafe-eval' {scriptHashes};")
        );
        assert!(templates[0].1.contains("connect-src 'self' https://auth.example.test;"));
        // The edge's own replies get no hash, and no stray space.
        let csp = profiles
            .headers("shell")
            .iter()
            .find(|(n, _)| n == "content-security-policy")
            .map(|(_, v)| v.to_str().unwrap())
            .unwrap();
        assert!(
            csp.contains("default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src"),
            "{csp}"
        );
        let script = csp
            .split(';')
            .find(|directive| directive.trim().starts_with("script-src "))
            .unwrap();
        assert_eq!(
            script.split_whitespace().collect::<Vec<_>>(),
            ["script-src", "'self'", "'wasm-unsafe-eval'"]
        );
        assert!(!csp.contains("'unsafe-eval'"));
        assert!(csp.contains("require-trusted-types-for 'script'"));
        assert!(csp.contains("trusted-types default"));
        assert!(profiles.upstream_templates("api").is_empty());
        assert!(profiles.upstream_templates("unknown").is_empty());
    }

    #[test]
    fn script_hashes_are_filled_from_a_valid_header() {
        let one = hash('a');
        assert_eq!(script_hashes("shell", &upstream(&one)), one);
        let eight: Vec<String> = "abcdefgh".chars().map(hash).collect();
        let eight = eight.join(" ");
        assert_eq!(script_hashes("shell", &upstream(&eight)), eight);
        let mixed = format!("'sha256-{}='", "Az09+/".repeat(7) + "x");
        assert_eq!(script_hashes("shell", &upstream(&mixed)), mixed);
        assert_eq!(
            fill_script_hashes("script-src 'self' {scriptHashes}; style-src 'self'", &one),
            format!("script-src 'self' {one}; style-src 'self'")
        );
    }

    #[test]
    fn script_hashes_are_empty_for_an_absent_or_broken_header() {
        assert_eq!(script_hashes("shell", &HeaderMap::new()), "");
        let nine: Vec<String> = "abcdefghi".chars().map(hash).collect();
        let sha384 = format!("'sha384-{}'", "a".repeat(64));
        let broken = [
            nine.join(" "),
            sha384,
            format!("{} ; script-src *", hash('a')),
            format!("{}; script-src *", hash('a')),
            format!("{} 'unsafe-inline'", hash('a')),
            format!("{}'", hash('a')),
            format!("'{}", hash('a')),
            format!("sha256-{}=", "a".repeat(43)),
            format!("'sha256-{}='", "a".repeat(42)),
            format!("'sha256-{}='", "a".repeat(44)),
            format!("'sha256-{}-='", "a".repeat(42)),
            format!("{}  {}", hash('a'), hash('b')),
            format!(" {}", hash('a')),
            format!("{} ", hash('a')),
            String::new(),
        ];
        for value in broken {
            let (fill, logs) = {
                let mut fill = None;
                let logs = testing::capture_logs(|| fill = Some(script_hashes("shell", &upstream(&value))));
                (fill.unwrap(), logs)
            };
            assert_eq!(fill, "", "{value}");
            assert!(logs.contains("Kn-Script-Hashes breaks its grammar"), "{value}: {logs}");
            assert!(!logs.contains("aaaaaaaaaa"), "the warning holds the value: {logs}");
        }
        let mut repeated = upstream(&hash('a'));
        repeated.append(KN_SCRIPT_HASHES, HeaderValue::from_str(&hash('b')).unwrap());
        let logs = testing::capture_logs(|| assert_eq!(script_hashes("shell", &repeated), ""));
        assert!(logs.contains("repeated") && !logs.contains("aaaaaaaaaa"), "{logs}");
    }

    #[test]
    fn an_empty_fill_leaves_no_stray_space() {
        for (template, filled) in [
            (
                "script-src 'self' {scriptHashes}; style-src 'self'",
                "script-src 'self'; style-src 'self'",
            ),
            (
                "script-src 'self' {scriptHashes} ; style-src 'self'",
                "script-src 'self'; style-src 'self'",
            ),
            ("script-src 'self' {scriptHashes}", "script-src 'self'"),
            ("script-src 'self'\t{scriptHashes} ", "script-src 'self'"),
            ("script-src {scriptHashes} 'self'; x", "script-src 'self'; x"),
            ("no placeholder ; here", "no placeholder ; here"),
        ] {
            assert_eq!(fill_script_hashes(template, ""), filled, "{template}");
        }
    }

    #[test]
    fn an_unused_header_warns_once_per_profile() {
        let sent = upstream(&hash('a'));
        let first = testing::capture_logs(|| warn_unused_script_hashes("custom-once", &sent));
        assert!(first.contains("profile has no {scriptHashes}"), "{first}");
        assert!(
            first.contains("custom-once") && !first.contains("aaaaaaaaaa"),
            "{first}"
        );
        let second = testing::capture_logs(|| warn_unused_script_hashes("custom-once", &sent));
        assert!(second.is_empty(), "{second}");
        let other = testing::capture_logs(|| warn_unused_script_hashes("custom-other", &sent));
        assert!(other.contains("custom-other"), "{other}");
        let absent = testing::capture_logs(|| warn_unused_script_hashes("custom-absent", &HeaderMap::new()));
        assert!(absent.is_empty(), "{absent}");
    }

    #[test]
    fn response_edits_strip_kn_headers_and_fill_script_hashes() {
        let profiles = Profiles::parse(&seeded(), &issuer_only()).unwrap();
        for profile in ["shell", "api"] {
            let mut edits = crate::pipeline::ResponseEdits {
                profile: profile.into(),
                upstream_templates: profiles.upstream_templates(profile).to_vec(),
                script_hashes: profiles.has_script_hashes(profile),
                ..Default::default()
            };
            profiles.apply(profile, &mut edits.set);
            let mut response = upstream(&hash('a'));
            response.insert("KN-Anything", HeaderValue::from_static("secret"));
            response.insert("kn-assertion", HeaderValue::from_static("x"));
            response.insert("etag", HeaderValue::from_static("\"1\""));
            edits.apply(&mut response);
            assert!(
                response.keys().all(|n| !n.as_str().starts_with("kn-")),
                "{profile}: {response:?}"
            );
            assert_eq!(response["etag"], "\"1\"");
            let csp = response["content-security-policy"].to_str().unwrap();
            if profile == "shell" {
                assert!(
                    csp.contains(&format!("script-src 'self' 'wasm-unsafe-eval' {};", hash('a'))),
                    "{csp}"
                );
            } else {
                assert_eq!(csp, "default-src 'none'; frame-ancestors 'none'");
            }
        }
    }

    #[test]
    fn unknown_profile_falls_back_to_api() {
        let profiles = Profiles::parse(&seeded(), &issuer_only()).unwrap();
        assert_eq!(profiles.headers("unknown"), profiles.headers("api"));
    }

    // Isolated module UI (kn-dev spec p4/14 C6, C8).

    fn with_isolated(origin: Option<&str>) -> Fills {
        Fills {
            isolated_ui_origin: origin.map(str::to_owned),
            ..issuer_only()
        }
    }

    fn header_of(list: &[(HeaderName, HeaderValue)], name: &str) -> String {
        list.iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.to_str().unwrap().to_owned())
            .unwrap()
    }

    /// The edits of an upstream answer on a route of `profile`.
    fn upstream_edits(profiles: &Profiles, profile: &str, upstream: &HeaderMap) -> HeaderMap {
        let mut edits = crate::pipeline::ResponseEdits {
            profile: profile.into(),
            upstream_templates: profiles.upstream_templates(profile).to_vec(),
            script_hashes: profiles.has_script_hashes(profile),
            ..Default::default()
        };
        profiles.apply(profile, &mut edits.set);
        let mut response = upstream.clone();
        edits.apply(&mut response);
        response
    }

    fn directive<'a>(csp: &'a str, name: &str) -> Option<&'a str> {
        csp.split(';')
            .map(str::trim)
            .find(|d| d.split_whitespace().next() == Some(name))
    }

    #[test]
    fn isolated_ui_profile_is_seeded() {
        let seeded = seeded();
        let profile = seeded[ISOLATED_UI_PROFILE].as_object().unwrap();
        assert_eq!(
            profile["Content-Security-Policy"],
            "sandbox allow-scripts; default-src 'none'; script-src 'self' {scriptHashes}; \
             style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; \
             connect-src 'none'; frame-src 'none'; worker-src 'none'; manifest-src 'none'; \
             object-src 'none'; form-action 'none'; base-uri 'none'"
        );
        assert_eq!(profile["X-Content-Type-Options"], "nosniff");
        assert_eq!(profile["Referrer-Policy"], "no-referrer");
        assert_eq!(
            profile["Permissions-Policy"],
            "camera=(), microphone=(), geolocation=(), payment=(), usb=(), serial=(), hid=(), \
             bluetooth=(), display-capture=(), clipboard-read=(), clipboard-write=()"
        );
        // Every feature the `api` profile denies is denied here too.
        for feature in seeded["api"]["Permissions-Policy"].as_str().unwrap().split(", ") {
            assert!(
                profile["Permissions-Policy"].as_str().unwrap().contains(feature),
                "{feature}"
            );
        }
        assert_eq!(profile["Cross-Origin-Resource-Policy"], "cross-origin");
        assert_eq!(
            profile["Strict-Transport-Security"],
            seeded["api"]["Strict-Transport-Security"]
        );
        assert_eq!(profile.len(), 6);
        // No framing restriction (D9) and no CORS name: core sets `Access-Control-Allow-Origin`.
        assert!(profile.keys().all(|name| {
            let lower = name.to_ascii_lowercase();
            lower != "x-frame-options" && !lower.starts_with("access-control-")
        }));
        assert!(check(&seeded).is_empty());
        let profiles = Profiles::parse(&seeded, &with_isolated(Some("https://modules.example.test"))).unwrap();
        assert!(profiles.contains(ISOLATED_UI_PROFILE));
        // The edge's own replies there carry the profile without a hash.
        let csp = header_of(profiles.headers(ISOLATED_UI_PROFILE), "content-security-policy");
        assert_eq!(directive(&csp, "script-src"), Some("script-src 'self'"));
        assert_eq!(directive(&csp, "connect-src"), Some("connect-src 'none'"));
    }

    #[test]
    fn script_hashes_fill_isolated_ui() {
        let profiles = Profiles::parse(&seeded(), &with_isolated(Some("https://modules.example.test"))).unwrap();
        assert!(profiles.has_script_hashes(ISOLATED_UI_PROFILE));
        let filled = upstream_edits(&profiles, ISOLATED_UI_PROFILE, &upstream(&hash('a')));
        let csp = filled["content-security-policy"].to_str().unwrap();
        assert_eq!(
            directive(csp, "script-src").unwrap(),
            format!("script-src 'self' {}", hash('a'))
        );
        assert!(csp.starts_with("sandbox allow-scripts; default-src 'none';"));
        assert!(filled.keys().all(|n| !n.as_str().starts_with("kn-")));
        // Without the header, or with a broken one, the frame runs no inline script.
        for upstream_headers in [HeaderMap::new(), upstream("'unsafe-inline'")] {
            let filled = upstream_edits(&profiles, ISOLATED_UI_PROFILE, &upstream_headers);
            let csp = filled["content-security-policy"].to_str().unwrap();
            assert_eq!(directive(csp, "script-src"), Some("script-src 'self'"));
        }
    }

    #[test]
    fn isolated_ui_origin_fills_frame_src() {
        let seeded = seeded();
        let shell = seeded["shell"]["Content-Security-Policy"].as_str().unwrap();
        assert!(
            shell.contains("connect-src 'self' {issuerOrigin} {connectOrigins}; frame-src {isolatedUiOrigin};"),
            "{shell}"
        );
        for origin in ["https://modules.example.test", "http://module-ui.localhost:8080"] {
            let profiles = Profiles::parse(&seeded, &with_isolated(Some(origin))).unwrap();
            for upstream_headers in [HeaderMap::new(), upstream(&hash('b'))] {
                let filled = upstream_edits(&profiles, "shell", &upstream_headers);
                let csp = filled["content-security-policy"].to_str().unwrap();
                assert_eq!(directive(csp, "frame-src").unwrap(), format!("frame-src {origin}"));
                // The shell runs and fetches nothing from it.
                assert!(!directive(csp, "script-src").unwrap().contains(origin));
                assert!(!directive(csp, "connect-src").unwrap().contains(origin));
            }
        }
        // A value without {scriptHashes} is a template too: the origin is the upstream's alone.
        let value =
            json!({ "shell": { "Content-Security-Policy": "default-src 'self'; frame-src {isolatedUiOrigin}" }});
        let profiles = Profiles::parse(&value, &with_isolated(Some("https://modules.example.test"))).unwrap();
        assert!(!profiles.has_script_hashes("shell"));
        let filled = upstream_edits(&profiles, "shell", &HeaderMap::new());
        assert_eq!(
            filled["content-security-policy"],
            "default-src 'self'; frame-src https://modules.example.test"
        );
    }

    #[test]
    fn frame_src_none_when_unset_or_refused() {
        for fills in [with_isolated(None), with_isolated(Some(""))] {
            let profiles = Profiles::parse(&seeded(), &fills).unwrap();
            let filled = upstream_edits(&profiles, "shell", &upstream(&hash('a')));
            let csp = filled["content-security-policy"].to_str().unwrap();
            assert_eq!(directive(csp, "frame-src"), Some("frame-src 'none'"));
            // Never empty: the directive does not fall back to `default-src`.
            assert!(!csp.contains("frame-src;") && !csp.contains("frame-src ;"));
        }
    }

    #[tokio::test]
    async fn frame_src_none_when_refused_through_the_settings() {
        // A value equal to the issuer's origin is refused, so the shell frames nothing.
        let builder = testing::EdgeBuilder::new();
        builder
            .layers
            .set_platform_value(settings::ISOLATED_UI_ORIGIN, json!("https://auth.example.test"));
        let edge = builder.build_loaded().await;
        let decision = edge
            .decide(
                &testing::head("GET", "/acme/dashboard", &[]),
                crate::pipeline::Phase::Ready,
            )
            .await;
        let crate::pipeline::Decision::Forward(plan) = decision else {
            panic!("not forwarded");
        };
        let mut response = HeaderMap::new();
        plan.response.apply(&mut response);
        let csp = response["content-security-policy"].to_str().unwrap();
        assert_eq!(directive(csp, "frame-src"), Some("frame-src 'none'"));
    }

    #[test]
    fn edge_replies_frame_src_none() {
        let profiles = Profiles::parse(&seeded(), &with_isolated(Some("https://modules.example.test"))).unwrap();
        let csp = header_of(profiles.headers("shell"), "content-security-policy");
        assert_eq!(directive(&csp, "frame-src"), Some("frame-src 'none'"));
        assert!(!csp.contains("modules.example.test"));
        let mut reply = HeaderMap::new();
        profiles.apply("shell", &mut reply);
        assert_eq!(
            directive(reply["content-security-policy"].to_str().unwrap(), "frame-src"),
            Some("frame-src 'none'")
        );
    }

    #[test]
    fn isolated_ui_origin_is_a_known_placeholder() {
        assert!(PLACEHOLDERS.contains(&ISOLATED_UI_ORIGIN));
        assert!(check(&json!({ "shell": { "Content-Security-Policy": "frame-src {isolatedUiOrigin}" }})).is_empty());
        for text in [
            "{isolateduiorigin}",
            "{isolatedUiOrigin",
            "{{isolatedUiOrigin}}",
            "{isolatedUi{scriptHashes}Origin}",
        ] {
            let value = json!({ "shell": { "Content-Security-Policy": text } });
            assert!(!check(&value).is_empty(), "{text}");
        }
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
        assert!(re.is_match("frame-src {isolatedUiOrigin}; connect-src {issuerOrigin}"));
        assert!(!re.is_match("frame-src {isolateduiorigin}"));
    }
}
