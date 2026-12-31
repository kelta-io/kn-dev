//! Value checks (write check 6, spec p1/04 → Value contract): the size limit, the definition's
//! schema, then the check its schema names in the `x-kn-check` annotation. A check is data in
//! the definition; this module is the mechanism. The checks:
//!
//! - `"tier-code"`: a string that names a `tier` row (trimmed, any case). Code `enum`.
//! - `"time-zone"`: an IANA time zone name. Code `format`.
//! - `"log-filter"`: a `tracing` EnvFilter directive list. Code `format`.
//! - `"core-profile"`: the name of a profile the core package installs (spec p1/06 C8,
//!   `tenancy.admin-profile`). Code `enum`.
//! - `"response-header-profiles"`: an object of response-header profiles (spec p1/10 → Security
//!   headers): profile name (`^[a-z][a-z0-9-]{0,63}$`) to an object of header name (an RFC 7230
//!   token) to value (visible ASCII, space and tab, no `{` or `}` but the edge's placeholders
//!   [`HEADER_PLACEHOLDERS`]: `{issuerOrigin}`, `{scriptHashes}` (spec p2/09a),
//!   `{imageOrigins}` (spec p2/05 D11) and `{connectOrigins}` (spec p6/04 C16)). A header the edge owns is refused,
//!   in any case: framing and hop-by-hop headers, `Host`, `Set-Cookie`, `Content-Type`, `Location`, `Proxy-*`, `Kn-*` and
//!   `Access-Control-*` ([`FORBIDDEN_RESPONSE_HEADERS`]). Code `format`, one per problem.
//! - `"oidc-clients"`: an `identity.clients` value (spec p1/09a → Clients): the client rules its
//!   schema cannot say ([`crate::oidc_clients`]). Codes `unique`, `required`, `enum`, `maxValue`,
//!   `format`, one per problem, at the member.
//! - `"at-most-inherited"`: an integer that, at the tenant scope or a narrower one, is at most the
//!   value the context would get without it: the first value set at a broader scope (its tier's,
//!   else the platform's), else the default. A platform or tier value is free (spec p1/09b
//!   finding 19: a tenant can only shorten a lifetime). Code `maxValue`.
//! - `"at-least-inherited"`: the same, but at least that value: a tenant can only raise a floor
//!   (kn-dev spec p11/03 R17). Code `minValue`.
//! - `"map-image-url"`: an `https://` URL template whose only placeholders are `{lat}`, `{lng}`,
//!   `{zoom}`, `{width}`, `{height}`, `{style}` and `{token}` (spec p2/05 → Map settings). Code
//!   `format`.
//! - `"rate-limit-rules"`: an `edge.rate-limit.ip-path-budgets` value (spec p2/18): `burst` at most
//!   `requestsPerMinute`, a normalized prefix, and no method in two rules of one surface and
//!   prefix ([`kn_rate::policy::rule_problems`]). Codes `maxValue`, `format`, `unique`, at the first
//!   rule that breaks one; it fails the whole write.
//! - `"git-ref-name"`: a string none of whose `/`-separated parts ends in `.lock`, which git refuses
//!   in a ref name and the schema subset cannot say without `not` (spec p3/15 C1). Code `format`.
//! - `"passive-media-types"`: a list of media type essences none of which a browser runs or renders
//!   as a document (kn-dev spec p4/06 C16, C22): not `text/html` or `text/css`, no subtype `xml` or
//!   ending in `+xml` (so not `application/xhtml+xml` or `image/svg+xml`), and no subtype holding
//!   `javascript` or `ecmascript`. Code `enum`, at the first entry that is one.
//! - `{"name": "window-of", "sibling": "<last segment>", "atLeast": <n>}`: an integer at most the
//!   effective value of the sibling key (the key with its last segment replaced), and at least
//!   `atLeast`, or the sibling's value when that is smaller. Codes `maxValue`, `minValue`.
//! - `{"name": "at-least-twice", "sibling": "<last segment>"}`: an integer at least twice the
//!   effective value of the sibling key (kn-dev spec p6/09 C11: a batch's timeout over its
//!   longest run). Code `minValue`.
//! - `{"name": "holds", "value": "<string>"}`: an array that holds the string, which the subset
//!   cannot say without `contains` (kn-dev spec ops/ui-portability R7: the required renderers
//!   always hold `web`). Code `contains`.
//! - `{"name": "map-tile-url", "sibling": "<last segment>"}`: an `https://` raster tile URL
//!   template holding `{z}`, `{x}` and `{y}`, whose only other placeholders are `{style}`,
//!   `{token}` and `{scale}`, written only while the sibling key (the provider's attribution) has a
//!   non-empty effective value (kn-dev spec p2/45 R24: tiles are never drawn unattributed). Codes
//!   `format`, `required`.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use kn_rate::policy::{PathRule, RuleProblem, rule_problems};
use kn_settings::{Definition, Scope, View};
use serde_json::Value;

use crate::schema::{self, CHECK_ANNOTATION, Violation};

/// The check names [`check_annotation`] accepts.
pub const CHECKS: [&str; 19] = [
    "tier-code",
    "map-image-url",
    "time-zone",
    "formula-time-zone",
    "log-filter",
    "core-profile",
    "response-header-profiles",
    "oidc-clients",
    "at-most-inherited",
    "at-least-inherited",
    "rate-limit-rules",
    "git-ref-name",
    "passive-media-types",
    "attachment-media-types",
    "public-media-policies",
    "window-of",
    "at-least-twice",
    "holds",
    "map-tile-url",
];

/// The types an attachment allow-list entry may never cover (kn-dev spec p6/04 C10): what a
/// browser can run or render as a document, executables, and every unrecognized byte stream.
/// kn-files' sniffer keeps the same list (`kn_files::sniff::NEVER_ALLOWED`).
pub const NEVER_ALLOWED_ATTACHMENT_TYPES: [&str; 13] = [
    "text/html",
    "application/xhtml+xml",
    "image/svg+xml",
    "text/xml",
    "application/xml",
    "text/javascript",
    "application/javascript",
    "text/css",
    "application/x-msdownload",
    "application/vnd.microsoft.portable-executable",
    "application/x-executable",
    "application/x-mach-binary",
    "application/octet-stream",
];

/// The error code of an allow-list entry that covers a never-allowed type.
pub const ATTACHMENT_TYPE_NEVER_ALLOWED: &str = "FILES_TYPE_NEVER_ALLOWED";

/// The response headers a `response-header-profiles` value may not set (compared lowercased):
/// the framing and hop-by-hop headers (RFC 9110 §7.6.1, RFC 9112), `Host`, and the headers the
/// edge or the upstream owns (spec p1/10 → Security headers).
pub const FORBIDDEN_RESPONSE_HEADERS: [&str; 11] = [
    "connection",
    "content-length",
    "content-type",
    "host",
    "keep-alive",
    "location",
    "set-cookie",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// The prefixes of the response headers a `response-header-profiles` value may not set
/// (compared lowercased).
pub const FORBIDDEN_RESPONSE_HEADER_PREFIXES: [&str; 3] = ["proxy-", "kn-", "access-control-"];

/// The placeholders a response-header value may hold, as kn-edge fills them: the issuer's
/// origin, the upstream's inline-script hashes (spec p2/09a), `edge.image-origins` (spec p2/05
/// D11) and `edge.connect-origins` (spec p6/04 C16). Kn-dev spec p4/16 C13 retired
/// `{isolatedUiOrigin}`.
pub const HEADER_PLACEHOLDERS: [&str; 4] = ["{issuerOrigin}", "{scriptHashes}", "{imageOrigins}", "{connectOrigins}"];

/// The placeholders of `ui.map.image-url` (spec p2/05 → Map settings).
pub const MAP_IMAGE_PLACEHOLDERS: [&str; 7] = ["lat", "lng", "zoom", "width", "height", "style", "token"];

/// The placeholders `ui.map.tile-url` must hold (kn-dev spec p2/45 R24).
pub const MAP_TILE_REQUIRED: [&str; 3] = ["z", "x", "y"];

/// The placeholders `ui.map.tile-url` may also hold: `ui.map.style`, `ui.map.access-token`, and
/// `@2x` on a high-density screen.
pub const MAP_TILE_OPTIONAL: [&str; 3] = ["style", "token", "scale"];

/// The names of the profiles the core package installs (`records/profiles.json`).
pub fn core_profiles() -> &'static BTreeSet<String> {
    static NAMES: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
        core_model::package::core()
            .ok()
            .and_then(|package| {
                package.records_of(core_model::kernel::PROFILES).map(|file| {
                    file.records
                        .iter()
                        .filter_map(|r| r.get("name").and_then(Value::as_str).map(str::to_owned))
                        .collect()
                })
            })
            .unwrap_or_default()
    });
    &NAMES
}

/// What a value check reads besides the value.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `settings.value-max-bytes`.
    pub max_bytes: u64,
    /// `metadata.validation.regex-backtrack-limit`.
    pub backtrack_limit: usize,
}

/// The settings that bound value checks.
pub const VALUE_MAX_BYTES_KEY: &str = "settings.value-max-bytes";
/// The backtrack limit of `pattern` checks.
pub const BACKTRACK_LIMIT_KEY: &str = "metadata.validation.regex-backtrack-limit";

impl Limits {
    /// The limits in effect now (platform values, else defaults).
    pub fn of(view: &View) -> Self {
        Self {
            max_bytes: view.u64_or(VALUE_MAX_BYTES_KEY, 65_536),
            backtrack_limit: usize::try_from(view.u64_or(BACKTRACK_LIMIT_KEY, 1_000_000)).unwrap_or(usize::MAX),
        }
    }
}

/// The checks that are objects naming a sibling key, never a bare name.
/// The checks named only in their object form.
const SIBLING_CHECKS: [&str; 4] = ["window-of", "at-least-twice", "holds", "map-tile-url"];

/// The problem of `schema`'s `x-kn-check`, if any (definition check 2).
pub fn check_annotation(schema: &Value) -> Option<String> {
    let annotation = schema.get(CHECK_ANNOTATION)?;
    match annotation {
        Value::String(name) if CHECKS.contains(&name.as_str()) && !SIBLING_CHECKS.contains(&name.as_str()) => None,
        Value::Object(o) if o.get("name").and_then(Value::as_str) == Some("window-of") => {
            let sibling_ok = o.get("sibling").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
            let floor_ok = o.get("atLeast").is_none_or(|v| v.as_u64().is_some());
            (!(sibling_ok && floor_ok)).then(|| "window-of needs a sibling and an integer atLeast".to_owned())
        }
        Value::Object(o) if o.get("name").and_then(Value::as_str) == Some("at-least-twice") => {
            let sibling_ok = o.get("sibling").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
            let only = o.keys().all(|key| key == "name" || key == "sibling");
            (!(sibling_ok && only)).then(|| "at-least-twice needs a sibling and nothing else".to_owned())
        }
        Value::Object(o) if o.get("name").and_then(Value::as_str) == Some("map-tile-url") => {
            let sibling_ok = o.get("sibling").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
            let only = o.keys().all(|key| key == "name" || key == "sibling");
            (!(sibling_ok && only)).then(|| "map-tile-url needs a sibling and nothing else".to_owned())
        }
        Value::Object(o) if o.get("name").and_then(Value::as_str) == Some("holds") => {
            let value_ok = o.get("value").is_some_and(Value::is_string);
            let only = o.keys().all(|key| key == "name" || key == "value");
            (!(value_ok && only)).then(|| "holds needs a string value and nothing else".to_owned())
        }
        _ => Some(format!("must name one of {}", CHECKS.join(", "))),
    }
}

/// Every problem of `value` for `definition`, written at `scope`: the size first (alone when it
/// fails), then every failing schema keyword, then the annotated check when the schema passed.
/// `view` is the context the check reads (the tier list, a sibling's value, the inherited value).
pub fn check(definition: &Definition, value: &Value, scope: Scope, view: &View, limits: Limits) -> Vec<Violation> {
    let size = serde_json::to_vec(value).map(|b| b.len() as u64).unwrap_or(u64::MAX);
    if size > limits.max_bytes {
        return vec![Violation::new(
            "",
            "maxBytes",
            format!("is {size} bytes; at most {} are allowed", limits.max_bytes),
        )];
    }
    let mut violations = schema::validate(&definition.schema, value, limits.backtrack_limit);
    if violations.is_empty() {
        match definition.schema.get(CHECK_ANNOTATION).and_then(Value::as_str) {
            Some("response-header-profiles") => violations.extend(response_header_profiles(value)),
            Some("oidc-clients") => violations.extend(crate::oidc_clients::problems(value)),
            Some("public-media-policies") => violations.extend(crate::public_media::problems(value, scope, view)),
            _ => violations.extend(annotated(definition, value, scope, view)),
        }
    }
    violations
}

/// The value `view`'s context would get for `definition` without a value at `scope`, and the
/// scope it comes from: the first value set at a broader scope, else the default. `None` at the
/// platform or a tier scope, which `at-most-inherited` and `at-least-inherited` leave free.
fn inherited(definition: &Definition, scope: Scope, view: &View) -> Option<(Value, &'static str)> {
    if scope >= Scope::Tier {
        return None;
    }
    view.chain(&definition.key)
        .ok()?
        .into_iter()
        .find(|entry| match Scope::parse(entry.scope) {
            Some(broader) => broader > scope && entry.set == Some(true),
            None => true,
        })
        .and_then(|entry| Some((entry.value?, entry.scope)))
}

/// The `map-image-url` check: an `https://` URL once its placeholders are filled, with no other
/// `{…}`.
fn map_image_url(template: &str) -> Option<Violation> {
    let mut filled = template.to_owned();
    for name in MAP_IMAGE_PLACEHOLDERS {
        filled = filled.replace(&format!("{{{name}}}"), "0");
    }
    if filled.contains(['{', '}']) {
        return Some(Violation::new(
            "",
            "format",
            format!(
                "may hold only the placeholders {{{}}}",
                MAP_IMAGE_PLACEHOLDERS.join("}, {")
            ),
        ));
    }
    match url::Url::parse(&filled) {
        Ok(url) if url.scheme() == "https" && url.host_str().is_some() => None,
        _ => Some(Violation::new("", "format", "must be an https:// URL template")),
    }
}

/// The `map-tile-url` check's template half: `{z}`, `{x}` and `{y}` present, no other `{…}` but
/// [`MAP_TILE_OPTIONAL`], and an `https://` URL with a host and no user info once they are filled.
fn map_tile_url(template: &str) -> Option<Violation> {
    let missing: Vec<&str> = MAP_TILE_REQUIRED
        .into_iter()
        .filter(|name| !template.contains(&format!("{{{name}}}")))
        .collect();
    if !missing.is_empty() {
        return Some(Violation::new(
            "",
            "format",
            format!("must hold the placeholders {{{}}}", missing.join("}, {")),
        ));
    }
    let names: Vec<&str> = MAP_TILE_REQUIRED.into_iter().chain(MAP_TILE_OPTIONAL).collect();
    let mut filled = template.to_owned();
    for name in &names {
        filled = filled.replace(&format!("{{{name}}}"), "0");
    }
    if filled.contains(['{', '}']) {
        return Some(Violation::new(
            "",
            "format",
            format!("may hold only the placeholders {{{}}}", names.join("}, {")),
        ));
    }
    match url::Url::parse(&filled) {
        Ok(url)
            if url.scheme() == "https"
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none() =>
        {
            None
        }
        _ => Some(Violation::new("", "format", "must be an https:// URL template")),
    }
}

/// A JSON pointer token (RFC 6901).
fn pointer_token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// `^[a-z][a-z0-9-]{0,63}$`.
fn is_profile_name(name: &str) -> bool {
    let b = name.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// An RFC 7230 `token`: one or more `tchar`.
fn is_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c))
}

/// Visible ASCII, space and tab, with `{` and `}` only in [`HEADER_PLACEHOLDERS`]. Each is
/// replaced by a space, never removed, so one cannot hide inside another
/// (`{imageOr{scriptHashes}igins}`).
fn is_header_value(value: &str) -> bool {
    HEADER_PLACEHOLDERS
        .iter()
        .fold(value.to_owned(), |v, p| v.replace(p, " "))
        .bytes()
        .all(|c| c == b'\t' || ((0x20..=0x7e).contains(&c) && c != b'{' && c != b'}'))
}

/// The `response-header-profiles` check: every problem of `value`, code `format`.
fn response_header_profiles(value: &Value) -> Vec<Violation> {
    let mut violations = Vec::new();
    let Some(profiles) = value.as_object() else {
        return vec![Violation::new("", "format", "must be an object of profiles")];
    };
    for (profile, headers) in profiles {
        let at = format!("/{}", pointer_token(profile));
        if profile == "module-public-media" {
            violations.push(Violation::new(&at, "format", "the native media profile is fixed"));
        }
        if !is_profile_name(profile) {
            violations.push(Violation::new(
                &at,
                "format",
                format!("profile {profile} must match ^[a-z][a-z0-9-]{{0,63}}$"),
            ));
        }
        let Some(headers) = headers.as_object() else {
            violations.push(Violation::new(&at, "format", "must be an object of headers"));
            continue;
        };
        for (name, header_value) in headers {
            let at = format!("{at}/{}", pointer_token(name));
            let lower = name.to_ascii_lowercase();
            if !is_token(name) {
                violations.push(Violation::new(&at, "format", format!("{name} is not a header name")));
            } else if FORBIDDEN_RESPONSE_HEADERS.contains(&lower.as_str())
                || FORBIDDEN_RESPONSE_HEADER_PREFIXES.iter().any(|p| lower.starts_with(p))
            {
                violations.push(Violation::new(
                    &at,
                    "format",
                    format!("{name} is a header the edge or the upstream sets; a profile cannot set it"),
                ));
            }
            match header_value.as_str() {
                Some(v) if is_header_value(v) => {}
                Some(_) => violations.push(Violation::new(
                    &at,
                    "format",
                    format!(
                        "the value of {name} must be visible ASCII, without {{ or }} but {}",
                        HEADER_PLACEHOLDERS.join(", ")
                    ),
                )),
                None => violations.push(Violation::new(
                    &at,
                    "format",
                    format!("the value of {name} must be a string"),
                )),
            }
        }
    }
    violations
}

fn rate_limit_rules(value: &Value) -> Option<Violation> {
    let rules: Vec<PathRule> = serde_json::from_value(value.clone()).ok()?;
    rule_problems(&rules).first().map(|problem| match *problem {
        RuleProblem::BurstAboveRate(index) => Violation::new(
            &format!("/{index}/burst"),
            "maxValue",
            "must be at most requestsPerMinute",
        ),
        RuleProblem::Prefix(index) => Violation::new(
            &format!("/{index}/pathPrefix"),
            "format",
            "must be a normalized path with no encoded, dot or empty segment",
        ),
        RuleProblem::DuplicateMethod(index) => Violation::new(
            &format!("/{index}"),
            "unique",
            "a method is in two rules of this surface and prefix",
        ),
    })
}

/// Whether a browser runs or renders `essence` (`type/subtype`, lower case) as a document.
fn active_media_type(essence: &str) -> bool {
    let subtype = essence.split_once('/').map_or("", |(_, subtype)| subtype);
    matches!(essence, "text/html" | "text/css")
        || subtype == "xml"
        || subtype.ends_with("+xml")
        || subtype.contains("javascript")
        || subtype.contains("ecmascript")
}

/// Whether the allow-list entry `entry` (`type/subtype` or `type/*`, any case) covers `kind`.
fn entry_covers(entry: &str, kind: &str) -> bool {
    let entry = entry.to_ascii_lowercase();
    match entry.split_once('/') {
        Some(("*", "*")) => true,
        Some((top, "*")) => kind.split_once('/').is_some_and(|(kind_top, _)| kind_top == top),
        Some(_) => entry == kind,
        None => false,
    }
}

fn attachment_media_types(value: &Value) -> Option<Violation> {
    value.as_array()?.iter().enumerate().find_map(|(index, entry)| {
        let entry = entry.as_str()?;
        NEVER_ALLOWED_ATTACHMENT_TYPES
            .iter()
            .any(|kind| entry_covers(entry, kind))
            .then(|| {
                Violation::new(
                    &format!("/{index}"),
                    ATTACHMENT_TYPE_NEVER_ALLOWED,
                    "the entry covers a type a browser can run, an executable or unrecognized bytes",
                )
            })
    })
}

fn passive_media_types(value: &Value) -> Option<Violation> {
    value.as_array()?.iter().enumerate().find_map(|(index, entry)| {
        let essence = entry.as_str()?;
        active_media_type(essence).then(|| {
            Violation::new(
                &format!("/{index}"),
                "enum",
                "a media type a browser runs or renders as a document is not allowed",
            )
        })
    })
}

fn annotated(definition: &Definition, value: &Value, scope: Scope, view: &View) -> Option<Violation> {
    match definition.schema.get(CHECK_ANNOTATION)? {
        Value::String(name) => match name.as_str() {
            "tier-code" => {
                let code = value.as_str()?;
                view.registry()
                    .tier(code)
                    .is_none()
                    .then(|| Violation::new("", "enum", format!("{code} names no tier")))
            }
            "time-zone" => {
                let zone = value.as_str()?;
                jiff::tz::TimeZone::get(zone)
                    .is_err()
                    .then(|| Violation::new("", "format", format!("{zone} is not an IANA time zone")))
            }
            "formula-time-zone" => core_formula::Environment::new("2000-01-01T00:00:00.000Z", value.as_str()?)
                .is_err()
                .then(|| Violation::new("", "format", "Not a valid formula time zone from the bundled database")),
            "map-image-url" => map_image_url(value.as_str()?),
            "core-profile" => {
                let name = value.as_str()?;
                (!core_profiles().contains(name))
                    .then(|| Violation::new("", "enum", format!("{name} names no profile of the core package")))
            }
            "log-filter" => {
                let filter = value.as_str()?;
                tracing_subscriber::EnvFilter::builder()
                    .parse(filter)
                    .err()
                    .map(|e| Violation::new("", "format", format!("not a log filter: {e}")))
            }
            "rate-limit-rules" => rate_limit_rules(value),
            "passive-media-types" => passive_media_types(value),
            "attachment-media-types" => attachment_media_types(value),
            "git-ref-name" => value
                .as_str()?
                .split('/')
                .any(|part| part.ends_with(".lock"))
                .then(|| Violation::new("", "format", "no part of a git ref name may end in .lock")),
            "at-most-inherited" => {
                let v = value.as_f64()?;
                let (limit, from) = inherited(definition, scope, view)?;
                (v > limit.as_f64()?)
                    .then(|| Violation::new("", "maxValue", format!("must be at most {limit}, the {from} value")))
            }
            "at-least-inherited" => {
                let v = value.as_f64()?;
                let (limit, from) = inherited(definition, scope, view)?;
                (v < limit.as_f64()?)
                    .then(|| Violation::new("", "minValue", format!("must be at least {limit}, the {from} value")))
            }
            _ => None,
        },
        Value::Object(o) if o.get("name").and_then(Value::as_str) == Some("holds") => {
            let item = o.get("value")?;
            (!value.as_array()?.contains(item)).then(|| Violation::new("", "contains", format!("must hold {item}")))
        }
        Value::Object(o) if o.get("name").and_then(Value::as_str) == Some("map-tile-url") => {
            let template = value.as_str()?;
            if let Some(problem) = map_tile_url(template) {
                return Some(problem);
            }
            let sibling_segment = o.get("sibling")?.as_str()?;
            let (prefix, _) = definition.key.rsplit_once('.')?;
            let sibling_key = format!("{prefix}.{sibling_segment}");
            let attributed = view
                .effective(&sibling_key)
                .ok()
                .and_then(|effective| effective.value.as_str().map(|text| !text.trim().is_empty()))
                .unwrap_or(false);
            (!attributed).then(|| {
                Violation::new(
                    "",
                    "required",
                    format!("needs {sibling_key} set first: tiles are never drawn without their attribution"),
                )
            })
        }
        Value::Object(o) if o.get("name").and_then(Value::as_str) == Some("at-least-twice") => {
            let sibling_segment = o.get("sibling")?.as_str()?;
            let (prefix, _) = definition.key.rsplit_once('.')?;
            let sibling_key = format!("{prefix}.{sibling_segment}");
            let sibling = view.effective(&sibling_key).ok()?.value.as_u64()?;
            let floor = sibling.saturating_mul(2);
            (value.as_u64()? < floor).then(|| {
                Violation::new(
                    "",
                    "minValue",
                    format!("must be at least twice {sibling_key} ({floor})"),
                )
            })
        }
        Value::Object(o) => {
            let sibling_segment = o.get("sibling")?.as_str()?;
            let floor = o.get("atLeast").and_then(Value::as_u64).unwrap_or(0);
            let (prefix, _) = definition.key.rsplit_once('.')?;
            let sibling_key = format!("{prefix}.{sibling_segment}");
            let sibling = view.effective(&sibling_key).ok()?.value.as_u64()?;
            let v = value.as_u64()?;
            if v > sibling {
                Some(Violation::new(
                    "",
                    "maxValue",
                    format!("must be at most {sibling_key} ({sibling})"),
                ))
            } else if v < floor.min(sibling) {
                Some(Violation::new(
                    "",
                    "minValue",
                    format!("must be at least {}", floor.min(sibling)),
                ))
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use kn_settings::{Exposure, Layers, PlatformValue, Registry, TenantLayer, TenantSnapshot, TenantValue, Tier};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    fn definition(key: &str, schema: Value, default: Value) -> Definition {
        Definition {
            key: key.into(),
            label: key.into(),
            description: String::new(),
            category: "test".into(),
            schema,
            default,
            allowed_scopes: vec![Scope::Platform],
            exposure: Exposure::Platform,
            write_permission: kn_settings::DEFAULT_WRITE_PERMISSION.into(),
            user_editable: false,
            guard: false,
            protected: false,
            local: false,
            combine: None,
            owner: "core".into(),
        }
    }

    fn view(definitions: Vec<Definition>, values: Vec<(&str, Value)>) -> View {
        let registry = Registry::from_layers(Layers {
            definitions,
            tiers: vec![Tier {
                id: Uuid::now_v7(),
                code: "PROFESSIONAL".into(),
                label: "Professional".into(),
            }],
            values: values
                .into_iter()
                .map(|(key, value)| PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: key.into(),
                    value,
                })
                .collect(),
            tenant: None,
        });
        View::new(Arc::new(registry), None)
    }

    const LIMITS: Limits = Limits {
        max_bytes: 64,
        backtrack_limit: 1_000_000,
    };

    fn codes(d: &Definition, value: Value, v: &View) -> Vec<&'static str> {
        check(d, &value, Scope::Platform, v, LIMITS)
            .into_iter()
            .map(|v| v.code)
            .collect()
    }

    #[test]
    fn size_comes_first_and_alone() {
        let d = definition("t.s", json!({"type": "integer"}), json!(1));
        let v = view(vec![d.clone()], vec![]);
        assert_eq!(codes(&d, json!("x".repeat(100)), &v), ["maxBytes"]);
    }

    #[test]
    fn tier_code_names_a_tier() {
        let d = definition(
            "t.tier",
            json!({"type": "string", "x-kn-check": "tier-code"}),
            json!("PROFESSIONAL"),
        );
        let v = view(vec![d.clone()], vec![]);
        assert!(codes(&d, json!("professional"), &v).is_empty());
        assert_eq!(codes(&d, json!("GOLD"), &v), ["enum"]);
    }

    /// Spec p2/05 → Map settings: an https URL template with the map placeholders only.
    #[test]
    fn map_image_url_is_an_https_template() {
        let d = definition(
            "ui.map.image-url",
            json!({"type": "string", "x-kn-check": "map-image-url"}),
            Value::Null,
        );
        let v = view(vec![d.clone()], vec![]);
        // The test limits keep values under 64 bytes.
        for ok in [
            "https://m.test/{style}/{lng},{lat},{zoom}/{width}x{height}",
            "https://m.test/a?t={token}",
        ] {
            assert!(codes(&d, json!(ok), &v).is_empty(), "{ok}");
        }
        for bad in [
            "http://m.test/{lat}",
            "https://m.test/{lat}/{secret}",
            "https://m.test/{lat",
            "{lat}",
            "https://",
        ] {
            assert_eq!(codes(&d, json!(bad), &v), ["format"], "{bad}");
        }
    }

    #[test]
    fn formula_time_zone_uses_the_engine_bundle_and_validated_fixed_offsets() {
        let timezone = definition(
            "formula.time-zone",
            json!({"type":"string","x-kn-check":"formula-time-zone"}),
            json!("UTC"),
        );
        let values = view(vec![timezone.clone()], vec![]);
        for valid in ["UTC", "America/New_York", "+01:59", "-23:59"] {
            assert!(codes(&timezone, json!(valid), &values).is_empty(), "{valid}");
        }
        for invalid in ["Imaginary/Nowhere", "+24:00", "+01:90", "", ":"] {
            assert_eq!(codes(&timezone, json!(invalid), &values), ["format"], "{invalid}");
        }
        assert_eq!(core_formula::tzdb_version(), "2026e");
    }

    /// Kn-dev spec p6/04 C10: an attachment allow-list entry that covers a never-allowed type is
    /// refused at its index; an exact passive type or a wildcard of a clean top-level type passes.
    #[test]
    fn attachment_media_types_refuse_covering_entries() {
        let types = definition(
            "t.types",
            json!({"type": "array", "items": {"type": "string"}, "x-kn-check": "attachment-media-types"}),
            json!(["image/png"]),
        );
        let v = view(vec![types.clone()], vec![]);
        for refused in [
            "text/html",
            "image/svg+xml",
            "*/*",
            "text/*",
            "image/*",
            "application/*",
            "application/octet-stream",
            "Text/HTML",
        ] {
            let found = check(&types, &json!(["image/png", refused]), Scope::Platform, &v, LIMITS);
            assert_eq!(found.len(), 1, "{refused}");
            assert_eq!(found[0].code, ATTACHMENT_TYPE_NEVER_ALLOWED);
            assert_eq!(found[0].path, "/1");
        }
        for allowed in [
            "video/*",
            "audio/*",
            "image/png",
            "application/pdf",
            "message/rfc822",
            "text/plain",
        ] {
            assert!(codes(&types, json!([allowed]), &v).is_empty(), "{allowed}");
        }
    }

    #[test]
    fn time_zone_and_log_filter() {
        let tz = definition(
            "t.zone",
            json!({"type": "string", "x-kn-check": "time-zone"}),
            json!("UTC"),
        );
        let lf = definition(
            "t.filter",
            json!({"type": "string", "x-kn-check": "log-filter"}),
            json!("info"),
        );
        let v = view(vec![tz.clone(), lf.clone()], vec![]);
        assert!(codes(&tz, json!("Europe/Amsterdam"), &v).is_empty());
        assert_eq!(codes(&tz, json!("Mars/Olympus"), &v), ["format"]);
        assert!(codes(&lf, json!("info,kn_core=debug"), &v).is_empty());
        assert_eq!(codes(&lf, json!("kn_core=[nope"), &v), ["format"]);
    }

    /// Spec p1/06 C8, Q8: the seeded `tenancy.admin-profile` names a profile of the core package,
    /// and the check refuses any other name.
    #[test]
    fn admin_profile_setting_names_a_package_profile() {
        let d = crate::definitions::embedded()
            .into_iter()
            .find(|d| d.key == "tenancy.admin-profile")
            .unwrap();
        let seeded = d.default.clone();
        let name = seeded.as_str().unwrap();
        assert!(core_profiles().contains(name), "{name} is not a core profile");
        assert_eq!(d.schema[CHECK_ANNOTATION], "core-profile");
        let v = view(vec![d.clone()], vec![]);
        assert!(codes(&d, seeded, &v).is_empty());
        assert_eq!(codes(&d, json!("Superuser"), &v), ["enum"]);
    }

    fn header_profiles() -> Definition {
        definition(
            "t.response-headers",
            json!({
                "type": "object",
                "additionalProperties": {"type": "object", "additionalProperties": {"type": "string"}},
                "x-kn-check": "response-header-profiles"
            }),
            json!({}),
        )
    }

    fn header_problems(value: Value) -> Vec<(String, &'static str)> {
        let d = header_profiles();
        let v = view(vec![d.clone()], vec![]);
        let limits = Limits {
            max_bytes: 65_536,
            backtrack_limit: 1_000_000,
        };
        let mut problems: Vec<(String, &'static str)> = check(&d, &value, Scope::Platform, &v, limits)
            .into_iter()
            .map(|v| (v.path, v.code))
            .collect();
        // Object key order depends on serde_json's `preserve_order`.
        problems.sort();
        problems
    }

    /// Spec p1/10 → Security headers: profiles of token header names and field values; the
    /// placeholders `{issuerOrigin}`, `{scriptHashes}`, `{imageOrigins}` and `{connectOrigins}`
    /// (spec p6/04 C16) are the only braces; kn-dev spec p4/16 C13 retired `{isolatedUiOrigin}`.
    #[test]
    fn response_header_profiles_accepts_profiles() {
        let value = json!({
            "api": {
                "X-Content-Type-Options": "nosniff",
                "Content-Security-Policy": "default-src 'none'; frame-ancestors 'none'",
                "Strict-Transport-Security": "max-age=31536000;\tincludeSubDomains"
            },
            "shell": {
                "Content-Security-Policy":
                    "script-src 'self' {scriptHashes}; form-action {issuerOrigin}; img-src 'self' data: {imageOrigins}; connect-src 'self' {issuerOrigin} {connectOrigins}; frame-src 'none'"
            },
            "empty": {}
        });
        assert_eq!(header_problems(value), []);
        assert_eq!(header_problems(json!({})), []);
    }

    #[test]
    fn response_header_profiles_refuses_names_and_values() {
        assert_eq!(
            header_problems(json!({"Api": {"X-A": "a"}, "-x": {}})),
            [("/-x".to_owned(), "format"), ("/Api".to_owned(), "format")]
        );
        assert_eq!(
            header_problems(json!({"api": {"X A": "a", "X(B)": "b", "": "c"}})),
            [
                ("/api/".to_owned(), "format"),
                ("/api/X A".to_owned(), "format"),
                ("/api/X(B)".to_owned(), "format")
            ]
        );
        for bad in [
            "{issuer}",
            "a}b",
            "{issuerOrigin",
            "{imageOrigin}",
            "{isolatedOrigin}",
            "{isolatedUiOrigin}",
            "{connectorigins}",
            "{connect{imageOrigins}Origins}",
            "{imageOr{scriptHashes}igins}",
            "new\nline",
            "caf\u{e9}",
            "\u{7f}",
        ] {
            assert_eq!(
                header_problems(json!({"api": {"X-A": bad}})),
                [("/api/X-A".to_owned(), "format")],
                "{bad:?}"
            );
        }
        // The schema answers a value of the wrong type before the check runs.
        assert_eq!(
            header_problems(json!({"api": {"X-A": 1}})),
            [("/api/X-A".to_owned(), "type")]
        );
        assert_eq!(header_problems(json!(["api"])), [(String::new(), "type")]);
        let mut direct: Vec<(String, &str)> = response_header_profiles(&json!({"api": {"X-A": 1}, "web": "x"}))
            .into_iter()
            .map(|v| (v.path, v.code))
            .collect();
        direct.sort();
        assert_eq!(
            direct,
            [("/api/X-A".to_owned(), "format"), ("/web".to_owned(), "format")]
        );
        assert_eq!(response_header_profiles(&json!(["api"])).len(), 1);
    }

    /// Framing, hop-by-hop and edge-owned headers are refused in any case.
    #[test]
    fn response_header_profiles_refuses_owned_headers() {
        for name in [
            "Connection",
            "keep-alive",
            "Transfer-Encoding",
            "CONTENT-LENGTH",
            "Upgrade",
            "TE",
            "Trailer",
            "Proxy-Authenticate",
            "proxy-connection",
            "Set-Cookie",
            "Host",
            "Content-Type",
            "Location",
            "Kn-Assertion",
            "Access-Control-Allow-Origin",
        ] {
            assert_eq!(
                header_problems(json!({"api": {name: "x"}})),
                [(format!("/api/{name}"), "format")],
                "{name}"
            );
        }
    }

    #[test]
    fn response_header_profiles_is_a_known_check() {
        assert_eq!(
            check_annotation(&json!({"x-kn-check": "response-header-profiles"})),
            None
        );
    }

    #[test]
    fn module_checks_are_known() {
        for name in [
            "oidc-clients",
            "at-most-inherited",
            "at-least-inherited",
            "attachment-media-types",
        ] {
            assert_eq!(check_annotation(&json!({"x-kn-check": name})), None, "{name}");
        }
    }

    /// The `oidc-clients` check runs after the schema, at the member that breaks a rule.
    #[test]
    fn oidc_clients_runs_after_the_schema() {
        let d = definition(
            "t.clients",
            json!({"type": "array", "x-kn-check": "oidc-clients"}),
            json!([]),
        );
        let v = view(vec![d.clone()], vec![]);
        let client = json!({
            "clientId": "web",
            "name": "Web",
            "type": "public",
            "redirectRule": "exact",
            "redirectUris": ["https://app.example.test/cb"],
            "scopes": ["openid"],
            "accessTokenTtlSeconds": 300,
            "idTokenTtlSeconds": 300
        });
        let limits = Limits {
            max_bytes: 65_536,
            backtrack_limit: 1_000_000,
        };
        assert!(check(&d, &json!([client.clone()]), Scope::Platform, &v, limits).is_empty());
        let twice = check(&d, &json!([client.clone(), client]), Scope::Platform, &v, limits);
        assert_eq!(
            twice.iter().map(|v| (v.path.as_str(), v.code)).collect::<Vec<_>>(),
            [("/1/clientId", "unique")]
        );
        assert_eq!(codes(&d, json!("web"), &v), ["type"], "the schema answers first");
    }

    /// Spec p1/09b finding 19: a tenant value may only shorten what the tenant inherits (its
    /// tier's value, else the platform's, else the default); a platform or tier value is free.
    #[test]
    fn at_most_inherited_bounds_tenant_values_only() {
        let d = Definition {
            allowed_scopes: vec![Scope::Platform, Scope::Tier, Scope::Tenant],
            ..definition(
                "t.max-age-seconds",
                json!({"type": "integer", "x-kn-check": "at-most-inherited"}),
                json!(28_800),
            )
        };
        let tier = Tier {
            id: Uuid::now_v7(),
            code: "PROFESSIONAL".into(),
            label: "Professional".into(),
        };
        let tenant_view = |platform: Option<i64>, tiered: Option<i64>, edition: Option<&str>| {
            let mut values = Vec::new();
            if let Some(p) = platform {
                values.push(PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: d.key.clone(),
                    value: json!(p),
                });
            }
            if let Some(t) = tiered {
                values.push(PlatformValue {
                    scope: Scope::Tier,
                    tier_id: Some(tier.id),
                    key: d.key.clone(),
                    value: json!(t),
                });
            }
            let registry = Registry::from_layers(Layers {
                definitions: vec![d.clone()],
                tiers: vec![tier.clone()],
                values,
                tenant: None,
            });
            let tenant = kn_db::TenantId::generate();
            let snapshot = TenantSnapshot::new(
                tenant,
                TenantLayer {
                    tenant_id: tenant.as_uuid(),
                    edition: edition.map(str::to_owned),
                    values: vec![TenantValue {
                        scope: Scope::Tenant,
                        profile_id: None,
                        org_node_id: None,
                        key: d.key.clone(),
                        value: json!(60),
                    }],
                },
            );
            View::new(Arc::new(registry), Some(Arc::new(snapshot)))
        };
        let at = |scope: Scope, value: i64, v: &View| -> Vec<&'static str> {
            check(&d, &json!(value), scope, v, LIMITS)
                .into_iter()
                .map(|v| v.code)
                .collect()
        };
        // The default bounds a tenant with no value above it; the tenant's own stored value
        // does not.
        let defaults = tenant_view(None, None, None);
        assert!(at(Scope::Tenant, 28_800, &defaults).is_empty());
        assert_eq!(at(Scope::Tenant, 28_801, &defaults), ["maxValue"]);
        // The platform value bounds it, also when lower than the default.
        let platform = tenant_view(Some(3_600), None, Some("professional"));
        assert!(at(Scope::Tenant, 3_600, &platform).is_empty());
        assert_eq!(at(Scope::Tenant, 3_601, &platform), ["maxValue"]);
        // The tier's value wins over the platform's, also when higher.
        let tiered = tenant_view(Some(3_600), Some(86_400), Some("professional"));
        assert!(at(Scope::Tenant, 86_400, &tiered).is_empty());
        assert_eq!(at(Scope::Tenant, 86_401, &tiered), ["maxValue"]);
        let message = &check(&d, &json!(86_401), Scope::Tenant, &tiered, LIMITS)[0].message;
        assert_eq!(message, "must be at most 86400, the tier value");
        // A tier value of another tier does not apply.
        let other_tier = tenant_view(Some(3_600), Some(86_400), Some("enterprise"));
        assert_eq!(at(Scope::Tenant, 3_601, &other_tier), ["maxValue"]);
        // Platform and tier values are free.
        assert!(at(Scope::Platform, 2_592_000, &tiered).is_empty());
        assert!(at(Scope::Tier, 2_592_000, &tiered).is_empty());
    }

    /// Kn-dev spec p11/03 R17: a floor a tenant can only raise.
    #[test]
    fn at_least_inherited_bounds_tenant_values_only() {
        let d = Definition {
            allowed_scopes: vec![Scope::Platform, Scope::Tenant],
            ..definition(
                "t.min-records",
                json!({"type": "integer", "x-kn-check": "at-least-inherited"}),
                json!(5),
            )
        };
        let view = |platform: Option<i64>| {
            let values = platform.map(|value| PlatformValue {
                scope: Scope::Platform,
                tier_id: None,
                key: d.key.clone(),
                value: json!(value),
            });
            let registry = Registry::from_layers(Layers {
                definitions: vec![d.clone()],
                tiers: Vec::new(),
                values: values.into_iter().collect(),
                tenant: None,
            });
            View::new(Arc::new(registry), None)
        };
        let at = |scope: Scope, value: i64, view: &View| -> Vec<String> {
            check(&d, &json!(value), scope, view, LIMITS)
                .into_iter()
                .map(|violation| format!("{} {}", violation.code, violation.message))
                .collect()
        };
        assert!(at(Scope::Tenant, 5, &view(None)).is_empty());
        assert_eq!(
            at(Scope::Tenant, 4, &view(None)),
            ["minValue must be at least 5, the default value"]
        );
        assert!(at(Scope::Tenant, 20, &view(Some(20))).is_empty());
        assert_eq!(at(Scope::Tenant, 19, &view(Some(20))).len(), 1);
        assert!(
            at(Scope::Platform, 1, &view(Some(20))).is_empty(),
            "a platform value is free"
        );
    }

    #[test]
    fn holds_its_value() {
        let required = definition(
            "ui.portability.required-renderers",
            json!({"type": "array", "items": {"type": "string"}, "x-kn-check": {"name": "holds", "value": "web"}}),
            json!(["web"]),
        );
        let v = view(vec![required.clone()], vec![]);
        assert!(codes(&required, json!(["web", "apple"]), &v).is_empty());
        assert_eq!(codes(&required, json!(["apple"]), &v), ["contains"]);
        assert!(check_annotation(&json!({"x-kn-check": {"name": "holds", "value": "web"}})).is_none());
        assert!(check_annotation(&json!({"x-kn-check": "holds"})).is_some());
        assert!(check_annotation(&json!({"x-kn-check": {"name": "holds", "value": 1}})).is_some());
        assert!(check_annotation(&json!({"x-kn-check": {"name": "holds", "value": "web", "sibling": "s"}})).is_some());
    }

    /// Kn-dev spec p2/45 R24: an https tile template with `{z}`, `{x}` and `{y}`, written only
    /// once its attribution is set.
    #[test]
    fn map_tile_url_needs_its_placeholders_and_an_attribution() {
        let attribution = definition("ui.map.attribution", json!({"type": ["string", "null"]}), Value::Null);
        let tiles = definition(
            "ui.map.tile-url",
            json!({"type": ["string", "null"], "x-kn-check": {"name": "map-tile-url", "sibling": "attribution"}}),
            Value::Null,
        );
        let none = view(vec![attribution.clone(), tiles.clone()], vec![]);
        assert_eq!(
            codes(&tiles, json!("https://t.test/{z}/{x}/{y}.png"), &none),
            ["required"]
        );
        assert!(codes(&tiles, Value::Null, &none).is_empty(), "unsetting is free");
        let blank = view(
            vec![attribution.clone(), tiles.clone()],
            vec![("ui.map.attribution", json!("  "))],
        );
        assert_eq!(
            codes(&tiles, json!("https://t.test/{z}/{x}/{y}.png"), &blank),
            ["required"]
        );
        let set = view(
            vec![attribution, tiles.clone()],
            vec![("ui.map.attribution", json!("© T"))],
        );
        for ok in [
            "https://t.test/{z}/{x}/{y}.png",
            "https://t.test/{style}/{z}/{x}/{y}{scale}?k={token}",
        ] {
            assert!(codes(&tiles, json!(ok), &set).is_empty(), "{ok}");
        }
        for bad in [
            "http://t.test/{z}/{x}/{y}",
            "https://t.test/{z}/{x}",
            "https://t.test/{z}/{x}/{y}/{lat}",
            "https://u@t.test/{z}/{x}/{y}",
            "{z}/{x}/{y}",
        ] {
            assert_eq!(codes(&tiles, json!(bad), &set), ["format"], "{bad}");
        }
        assert!(check_annotation(&json!({"x-kn-check": {"name": "map-tile-url", "sibling": "a"}})).is_none());
        assert!(check_annotation(&json!({"x-kn-check": "map-tile-url"})).is_some());
        assert!(check_annotation(&json!({"x-kn-check": {"name": "map-tile-url"}})).is_some());
    }

    #[test]
    fn at_least_twice_its_sibling() {
        let longest = definition("bulk.batch-max-seconds", json!({"type": "integer"}), json!(10));
        let timeout = definition(
            "bulk.batch-timeout-seconds",
            json!({"type": "integer", "x-kn-check": {"name": "at-least-twice", "sibling": "batch-max-seconds"}}),
            json!(60),
        );
        let v = view(vec![longest.clone(), timeout.clone()], vec![]);
        assert!(codes(&timeout, json!(20), &v).is_empty());
        assert_eq!(codes(&timeout, json!(19), &v), ["minValue"]);
        let longer = view(
            vec![longest, timeout.clone()],
            vec![("bulk.batch-max-seconds", json!(40))],
        );
        assert_eq!(
            codes(&timeout, json!(60), &longer),
            ["minValue"],
            "twice the effective value"
        );
        assert!(check_annotation(&json!({"x-kn-check": {"name": "at-least-twice", "sibling": "s"}})).is_none());
        assert!(check_annotation(&json!({"x-kn-check": "at-least-twice"})).is_some());
        assert!(
            check_annotation(&json!({"x-kn-check": {"name": "at-least-twice", "sibling": "s", "atLeast": 1}}))
                .is_some()
        );
    }

    #[test]
    fn window_of_its_sibling() {
        let age = definition("events.stream.s.max-age-ms", json!({"type": "integer"}), json!(300_000));
        let window = definition(
            "events.stream.s.duplicate-window-ms",
            json!({"type": "integer", "x-kn-check": {"name": "window-of", "sibling": "max-age-ms", "atLeast": 120_000}}),
            json!(120_000),
        );
        let v = view(vec![age.clone(), window.clone()], vec![]);
        assert!(codes(&window, json!(120_000), &v).is_empty());
        assert_eq!(codes(&window, json!(60_000), &v), ["minValue"]);
        assert_eq!(codes(&window, json!(400_000), &v), ["maxValue"]);
        let short = view(
            vec![age, window.clone()],
            vec![("events.stream.s.max-age-ms", json!(60_000))],
        );
        assert!(
            codes(&window, json!(60_000), &short).is_empty(),
            "the max age when shorter"
        );
    }
}
