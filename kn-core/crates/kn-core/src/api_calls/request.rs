//! Building an api tool's request (kn-dev spec p6/10 C5), all before any credential is opened:
//! the URL from the API's `baseUrl` and the operation's path template, the query in the declared
//! order, the headers past the deny list, and the JSON body.
//!
//! A refusal is [`Invalid`], the task's `States.ParametersInvalid`: its reason is a fixed text,
//! never a value of the run state. The save-time checks ([`template_problems`], [`header_denied`])
//! use no kn-core type, so core-metadata's `apis` checks share them.

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde_json::{Map, Value, json};
use url::Url;

/// C5's deny list: core-vault's, which the `apis` save checks and the `api-key` type share.
pub use core_vault::headers::{DENIED_HEADER_PREFIXES, DENIED_HEADERS, header_denied};

/// The `Accept` a call sends when the operation's headers set none.
pub const ACCEPT_DEFAULT: &str = "application/json";

/// The `Accept-Encoding` every call sends: an encoded answer is `Api.InvalidResponse` (C7).
pub const ACCEPT_ENCODING: &str = "identity";


/// Whether `name` is an RFC 9110 token, the grammar of a header name.
pub fn is_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Why a path template is refused on save (C5, Annex A): `400 pathNotAllowed`, or for a
/// placeholder problem `400 pathParameterMismatch` (see [`TemplateProblem::is_parameter`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateProblem {
    /// It does not start with `/`.
    NotAbsolute,
    /// It holds a `?` or a `#`.
    QueryOrFragment,
    /// A literal segment is `.` or `..`, written plainly or percent-encoded.
    DotSegment,
    /// It holds an encoded `/` or `\` (`%2f`, `%5c`), or a literal `\`.
    EncodedSeparator,
    /// It has an empty segment (`//`, or a trailing `/` after a segment).
    EmptySegment,
    /// A `{` or `}` without its pair, or a placeholder name outside `^[A-Za-z_][A-Za-z0-9_]{0,62}$`.
    BadPlaceholder,
    /// A placeholder appears twice.
    RepeatedPlaceholder(String),
}

impl TemplateProblem {
    /// Whether the problem is about placeholders (`pathParameterMismatch`) rather than the
    /// literal path (`pathNotAllowed`).
    pub fn is_parameter(&self) -> bool {
        matches!(self, Self::BadPlaceholder | Self::RepeatedPlaceholder(_))
    }
}

/// The placeholders of template `path`, in order, or `None` when its braces do not pair or a name
/// breaks the grammar.
pub fn placeholders(path: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let mut rest = path;
    while let Some(open) = rest.find(['{', '}']) {
        if rest.as_bytes()[open] == b'}' {
            return None;
        }
        let after = &rest[open + 1..];
        let close = after.find(['{', '}'])?;
        if after.as_bytes()[close] == b'{' {
            return None;
        }
        let name = &after[..close];
        if !placeholder_name(name) {
            return None;
        }
        names.push(name.to_owned());
        rest = &after[close + 1..];
    }
    Some(names)
}

fn placeholder_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_alphabetic() || b == b'_')
        && name.len() <= 63
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// What is wrong with path template `path` (C5, Annex A); empty when it may be saved. The single
/// path `/` (the base URL itself) is allowed.
pub fn template_problems(path: &str) -> Vec<TemplateProblem> {
    let mut problems = Vec::new();
    if !path.starts_with('/') {
        problems.push(TemplateProblem::NotAbsolute);
    }
    if path.contains(['?', '#']) {
        problems.push(TemplateProblem::QueryOrFragment);
    }
    let lower = path.to_ascii_lowercase();
    if path.contains('\\') || lower.contains("%2f") || lower.contains("%5c") {
        problems.push(TemplateProblem::EncodedSeparator);
    }
    match placeholders(path) {
        None => problems.push(TemplateProblem::BadPlaceholder),
        Some(names) => {
            let mut seen = std::collections::BTreeSet::new();
            for name in names {
                if !seen.insert(name.clone()) {
                    problems.push(TemplateProblem::RepeatedPlaceholder(name));
                }
            }
        }
    }
    if path != "/" {
        let segments = path.strip_prefix('/').unwrap_or(path).split('/');
        let mut dot = false;
        let mut empty = false;
        for segment in segments {
            empty |= segment.is_empty();
            let decoded = segment.to_ascii_lowercase().replace("%2e", ".");
            dot |= decoded == "." || decoded == "..";
        }
        if dot {
            problems.push(TemplateProblem::DotSegment);
        }
        if empty {
            problems.push(TemplateProblem::EmptySegment);
        }
    }
    problems
}

/// A refused parameter: the task fails `States.ParametersInvalid` and nothing is sent. The reason
/// is a fixed text that names no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invalid(pub &'static str);

/// What is everything outside RFC 3986 `pchar`'s unreserved, sub-delims, `:` and `@`: so `/`,
/// `?`, `#`, `\` and `%` are encoded, and a value is one segment.
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// A scalar's text form (C5): a string as is, a number or boolean as its JSON text.
fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// The URL of a call (C5 step 1): `base` (the API's normalized `baseUrl`) and template `path` with
/// each `{name}` replaced by `values[name]`, percent-encoded as one segment. An empty, `.` or `..`
/// value, a missing one, or a URL that does not serialize to `base` + the filled path is refused,
/// so a call never leaves the credential's bound base path.
pub fn build_url(base: &str, path: &str, values: &Map<String, Value>) -> Result<Url, Invalid> {
    let names = placeholders(path).ok_or(Invalid("path template"))?;
    let mut filled = String::with_capacity(path.len());
    let mut rest = path;
    for name in &names {
        let marker = format!("{{{name}}}");
        let at = rest.find(&marker).ok_or(Invalid("path template"))?;
        filled.push_str(&rest[..at]);
        let value = values.get(name).ok_or(Invalid("path value missing"))?;
        let text = scalar_text(value).ok_or(Invalid("path value not a scalar"))?;
        if text.is_empty() || text == "." || text == ".." {
            return Err(Invalid("path value empty or a dot segment"));
        }
        filled.extend(utf8_percent_encode(&text, SEGMENT));
        rest = &rest[at + marker.len()..];
    }
    filled.push_str(rest);
    let expected = format!("{}{filled}", base.trim_end_matches('/'));
    let url = Url::parse(&expected).map_err(|_| Invalid("url"))?;
    if url.as_str() != expected || url.query().is_some() || url.fragment().is_some() {
        return Err(Invalid("url leaves the base url"));
    }
    Ok(url)
}

/// The query of a call (C5 step 2), appended to `url` in `declared` order (the operation's
/// `parameters.query` properties): a scalar is its text form, an array repeats the name, `null`
/// omits it; form-encoded. A member the operation does not declare, a nested value, or the name of
/// the credential's own query parameter is refused.
pub fn append_query(
    url: &mut Url,
    declared: &[String],
    query: &Map<String, Value>,
    credential: &CredentialNames,
) -> Result<(), Invalid> {
    if query.keys().any(|k| !declared.contains(k)) {
        return Err(Invalid("undeclared query parameter"));
    }
    let mut pairs = Vec::new();
    for name in declared {
        let Some(value) = query.get(name) else { continue };
        if credential.query.as_deref() == Some(name.as_str()) && !value.is_null() {
            return Err(Invalid("query parameter is the credential's"));
        }
        match value {
            Value::Null => {}
            Value::Array(items) => {
                for item in items {
                    if item.is_null() {
                        continue;
                    }
                    pairs.push((name, scalar_text(item).ok_or(Invalid("query value not a scalar"))?));
                }
            }
            other => pairs.push((name, scalar_text(other).ok_or(Invalid("query value not a scalar"))?)),
        }
    }
    if !pairs.is_empty() {
        let mut serializer = url.query_pairs_mut();
        for (name, value) in pairs {
            serializer.append_pair(name, &value);
        }
    }
    Ok(())
}

/// The names the current credential fills (C5): its header name, or its query parameter name,
/// which a step may not set (a credential's `name` can change after the API is saved).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CredentialNames {
    /// An `api-key` credential's header `name` (`in: header`).
    pub header: Option<String>,
    /// An `api-key` credential's query `name` (`in: query`).
    pub query: Option<String>,
}

/// The headers of a call (C5 step 3): each member of `headers`, a token name and a string value
/// without CR, LF or NUL; a name on the deny list or equal to the credential's header name,
/// whatever its case, is refused. `Accept` is added when absent, and `Accept-Encoding: identity`
/// always.
pub fn headers(
    declared: &[String],
    headers: &Map<String, Value>,
    credential: &CredentialNames,
) -> Result<Vec<(String, String)>, Invalid> {
    let mut out = Vec::with_capacity(headers.len() + 2);
    for (name, value) in headers {
        if !declared.iter().any(|d| d.eq_ignore_ascii_case(name)) {
            return Err(Invalid("undeclared header"));
        }
        if !is_token(name) {
            return Err(Invalid("header name"));
        }
        if header_denied(name) {
            return Err(Invalid("denied header"));
        }
        if credential
            .header
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(name))
        {
            return Err(Invalid("header is the credential's"));
        }
        let Value::String(text) = value else {
            return Err(Invalid("header value not a string"));
        };
        if text.contains(['\r', '\n', '\0']) {
            return Err(Invalid("header value holds CR, LF or NUL"));
        }
        out.push((name.clone(), text.clone()));
    }
    if !out.iter().any(|(n, _)| n.eq_ignore_ascii_case("accept")) {
        out.push(("Accept".to_owned(), ACCEPT_DEFAULT.to_owned()));
    }
    out.push(("Accept-Encoding".to_owned(), ACCEPT_ENCODING.to_owned()));
    Ok(out)
}

/// Whether `method` may carry a body (C5 step 4, Annex A `bodyNotAllowed`).
pub fn method_takes_body(method: &str) -> bool {
    matches!(method, "POST" | "PUT" | "PATCH")
}

/// The body of a call (C5 step 4): the JSON text of `body`, only when the operation declares one
/// on a `POST`, `PUT` or `PATCH`, at most `max_bytes` (`apis.call.max-request-bytes`).
pub fn body(method: &str, declared: bool, body: Option<&Value>, max_bytes: usize) -> Result<Option<Vec<u8>>, Invalid> {
    match (declared && method_takes_body(method), body) {
        (false, None) => Ok(None),
        (false, Some(_)) => Err(Invalid("undeclared body")),
        (true, None) => Err(Invalid("body missing")),
        (true, Some(value)) => {
            let bytes = serde_json::to_vec(value).map_err(|_| Invalid("body"))?;
            if bytes.len() > max_bytes {
                return Err(Invalid("body over apis.call.max-request-bytes"));
            }
            Ok(Some(bytes))
        }
    }
}

/// The derived row's `inputSchema` (Annex B) of an operation's `parameters` and `body`: `path`,
/// `query` and `headers` as declared but with `additionalProperties: false` whatever the operation
/// says, each required when it has a required member, and `body` required when declared.
pub fn input_schema(parameters: Option<&Value>, body: Option<&Value>) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for part in ["path", "query", "headers"] {
        let Some(Value::Object(schema)) = parameters.and_then(|p| p.get(part)) else {
            continue;
        };
        let mut schema = schema.clone();
        schema.insert("type".into(), json!("object"));
        schema.insert("additionalProperties".into(), json!(false));
        if schema
            .get("required")
            .and_then(Value::as_array)
            .is_some_and(|r| !r.is_empty())
        {
            required.push(json!(part));
        }
        properties.insert(part.to_owned(), Value::Object(schema));
    }
    if let Some(body) = body.filter(|b| !b.is_null()) {
        properties.insert("body".into(), body.clone());
        required.push(json!("body"));
    }
    let mut schema = Map::new();
    schema.insert("type".into(), json!("object"));
    schema.insert("additionalProperties".into(), json!(false));
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), Value::Array(required));
    }
    Value::Object(schema)
}

/// The resolved parameters checked against the derived `inputSchema`'s member names (Annex B):
/// a top-level member or a `path`, `query` or `headers` member the schema does not declare is
/// refused, whatever the operation's own schema said. The type check is the engine's input check.
pub fn undeclared_members(input_schema: &Value, parameters: &Map<String, Value>) -> Result<(), Invalid> {
    let properties = input_schema.get("properties").and_then(Value::as_object);
    for (part, value) in parameters {
        let Some(schema) = properties.and_then(|p| p.get(part)) else {
            return Err(Invalid("undeclared parameter"));
        };
        if part == "body" {
            continue;
        }
        let declared = schema.get("properties").and_then(Value::as_object);
        let Some(members) = value.as_object() else {
            return Err(Invalid("parameter not an object"));
        };
        for name in members.keys() {
            let known = declared.is_some_and(|d| {
                if part == "headers" {
                    d.keys().any(|k| k.eq_ignore_ascii_case(name))
                } else {
                    d.contains_key(name)
                }
            });
            if !known {
                return Err(Invalid("undeclared parameter"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    const BASE: &str = "https://api.example.test/v1";

    #[test]
    fn path_values_are_one_segment() {
        let url = build_url(BASE, "/items/{id}", &map(json!({"id": "a/b?c#d\\e%f g"}))).unwrap();
        assert_eq!(
            url.as_str(),
            "https://api.example.test/v1/items/a%2Fb%3Fc%23d%5Ce%25f%20g"
        );
        let url = build_url(BASE, "/items/{id}/x", &map(json!({"id": 42}))).unwrap();
        assert_eq!(url.as_str(), "https://api.example.test/v1/items/42/x");
        let url = build_url(BASE, "/items/{id}", &map(json!({"id": "it's:@!"}))).unwrap();
        assert_eq!(url.path(), "/v1/items/it's:@!");
        assert!(build_url(BASE, "/items/{id}", &map(json!({"id": {"a": 1}}))).is_err());
        assert!(build_url(BASE, "/items/{id}", &map(json!({}))).is_err());
    }

    #[test]
    fn dot_segments_are_refused() {
        for value in ["", ".", ".."] {
            assert_eq!(
                build_url(BASE, "/items/{id}", &map(json!({ "id": value }))),
                Err(Invalid("path value empty or a dot segment")),
                "{value:?}"
            );
        }
        // An encoded dot is a plain value: one segment, not a traversal.
        let url = build_url(BASE, "/items/{id}", &map(json!({"id": "%2e%2e"}))).unwrap();
        assert_eq!(url.path(), "/v1/items/%252e%252e");
        // A dot inside a longer value is data.
        assert!(build_url(BASE, "/items/{id}", &map(json!({"id": "..."}))).is_ok());
    }

    #[test]
    fn template_dot_segments_are_refused() {
        for path in ["/a/./b", "/a/../b", "/a/%2e/b", "/a/%2E%2e/b", "/.%2E", "/.."] {
            assert!(template_problems(path).contains(&TemplateProblem::DotSegment), "{path}");
        }
        for path in ["/a%2fb", "/a%2Fb", "/a%5cb", "/a\\b"] {
            assert!(
                template_problems(path).contains(&TemplateProblem::EncodedSeparator),
                "{path}"
            );
        }
        for path in ["//a", "/a//b", "/a/"] {
            assert!(
                template_problems(path).contains(&TemplateProblem::EmptySegment),
                "{path}"
            );
        }
        assert_eq!(template_problems("items"), [TemplateProblem::NotAbsolute]);
        assert_eq!(template_problems("/a?b=1"), [TemplateProblem::QueryOrFragment]);
        assert_eq!(template_problems("/a/{x"), [TemplateProblem::BadPlaceholder]);
        assert_eq!(template_problems("/a/{1x}"), [TemplateProblem::BadPlaceholder]);
        assert_eq!(
            template_problems("/{x}/{x}"),
            [TemplateProblem::RepeatedPlaceholder("x".into())]
        );
        assert!(template_problems("/").is_empty());
        assert!(template_problems("/items/{id}.json").is_empty());
        assert!(template_problems("/a/.well-known/{x_1}").is_empty());
    }

    #[test]
    fn built_url_stays_under_base_url() {
        for base in [BASE, "https://api.example.test"] {
            let url = build_url(base, "/items/{id}", &map(json!({"id": "x"}))).unwrap();
            assert!(url.as_str().starts_with(&format!("{base}/")), "{url}");
        }
        assert_eq!(
            build_url("https://api.example.test", "/", &Map::new())
                .unwrap()
                .as_str(),
            "https://api.example.test/"
        );
        // A template that slipped past the save check never leaves the base path.
        assert!(build_url(BASE, "/../admin", &Map::new()).is_err());
        assert!(build_url(BASE, "/a/%2e%2e/admin", &Map::new()).is_err());
    }

    #[test]
    fn query_arrays_repeat_the_name() {
        let mut url = Url::parse(BASE).unwrap();
        let declared = vec!["tag".to_owned(), "skip".to_owned()];
        append_query(
            &mut url,
            &declared,
            &map(json!({"tag": ["a b", 2, true, null], "skip": null})),
            &CredentialNames::default(),
        )
        .unwrap();
        assert_eq!(url.query(), Some("tag=a+b&tag=2&tag=true"));
        let mut url = Url::parse(BASE).unwrap();
        append_query(
            &mut url,
            &declared,
            &map(json!({"skip": null})),
            &CredentialNames::default(),
        )
        .unwrap();
        assert_eq!(url.query(), None);
        assert!(
            append_query(
                &mut url,
                &declared,
                &map(json!({"tag": [[1]]})),
                &CredentialNames::default()
            )
            .is_err()
        );
    }

    #[test]
    fn query_order_is_declared_order() {
        let mut url = Url::parse(BASE).unwrap();
        let declared = vec!["z".to_owned(), "a".to_owned(), "m".to_owned()];
        append_query(
            &mut url,
            &declared,
            &map(json!({"a": "1", "m": 3, "z": "&="})),
            &CredentialNames::default(),
        )
        .unwrap();
        assert_eq!(url.query(), Some("z=%26%3D&a=1&m=3"));
    }

    #[test]
    fn header_values_refuse_crlf() {
        let declared = vec!["X-Note".to_owned()];
        for bad in ["a\r\nX-Evil: 1", "a\nb", "a\rb", "a\0b"] {
            assert_eq!(
                headers(&declared, &map(json!({ "X-Note": bad })), &CredentialNames::default()),
                Err(Invalid("header value holds CR, LF or NUL"))
            );
        }
        let sent = headers(&declared, &map(json!({"X-Note": "ok"})), &CredentialNames::default()).unwrap();
        assert_eq!(
            sent,
            [
                ("X-Note".to_owned(), "ok".to_owned()),
                ("Accept".to_owned(), ACCEPT_DEFAULT.to_owned()),
                ("Accept-Encoding".to_owned(), "identity".to_owned()),
            ]
        );
    }

    #[test]
    fn denied_header_from_state_is_parameters_invalid() {
        for name in [
            "Host",
            "host",
            "AUTHORIZATION",
            "Cookie",
            "Idempotency-Key",
            "Forwarded",
            "Proxy-Anything",
            "Sec-Fetch-Site",
            "X-Forwarded-For",
            "Accept-Encoding",
            "Content-Type",
        ] {
            assert!(header_denied(name), "{name}");
            let declared = vec![name.to_owned()];
            assert_eq!(
                headers(&declared, &map(json!({ name: "x" })), &CredentialNames::default()),
                Err(Invalid("denied header")),
                "{name}"
            );
        }
        assert!(!header_denied("Accept-Language"));
        assert!(!header_denied("X-Request-Id"));
    }

    #[test]
    fn credential_header_and_query_names_are_refused_at_call_time() {
        let credential = CredentialNames {
            header: Some("X-Api-Key".into()),
            query: Some("api_key".into()),
        };
        let declared = vec!["x-api-key".to_owned()];
        assert_eq!(
            headers(&declared, &map(json!({"x-api-key": "mine"})), &credential),
            Err(Invalid("header is the credential's"))
        );
        let mut url = Url::parse(BASE).unwrap();
        let declared = vec!["api_key".to_owned()];
        assert_eq!(
            append_query(&mut url, &declared, &map(json!({"api_key": "mine"})), &credential),
            Err(Invalid("query parameter is the credential's"))
        );
    }

    #[test]
    fn derived_input_schema_refuses_undeclared_members() {
        let parameters = json!({
            "path": {"type": "object", "required": ["id"], "properties": {"id": {"type": "integer"}}},
            "query": {"type": "object", "additionalProperties": true, "properties": {"lang": {"type": "string"}}},
            "headers": {"type": "object", "properties": {"Accept-Language": {"type": "string"}}}
        });
        let schema = input_schema(Some(&parameters), None);
        assert_eq!(schema["additionalProperties"], json!(false));
        for part in ["path", "query", "headers"] {
            assert_eq!(
                schema["properties"][part]["additionalProperties"],
                json!(false),
                "{part}"
            );
        }
        assert_eq!(schema["required"], json!(["path"]));
        assert!(schema["properties"].get("body").is_none());
        let ok = map(json!({"path": {"id": 1}, "query": {"lang": "nl"}, "headers": {"accept-language": "nl"}}));
        assert_eq!(undeclared_members(&schema, &ok), Ok(()));
        for bad in [
            json!({"path": {"id": 1, "extra": 2}}),
            json!({"query": {"lang": "nl", "other": 1}}),
            json!({"headers": {"Host": "evil.test"}}),
            json!({"body": {}}),
            json!({"url": "https://evil.test"}),
        ] {
            assert_eq!(
                undeclared_members(&schema, &map(bad.clone())),
                Err(Invalid("undeclared parameter")),
                "{bad}"
            );
        }
        let with_body = input_schema(None, Some(&json!({"type": "object"})));
        assert_eq!(with_body["required"], json!(["body"]));
    }

    #[test]
    fn bodies_follow_the_method_and_the_cap() {
        assert_eq!(
            body("POST", true, Some(&json!({"a": 1})), 100).unwrap(),
            Some(br#"{"a":1}"#.to_vec())
        );
        assert_eq!(body("GET", false, None, 100), Ok(None));
        assert_eq!(
            body("GET", true, Some(&json!({})), 100),
            Err(Invalid("undeclared body"))
        );
        assert_eq!(
            body("PUT", true, Some(&json!("x".repeat(200))), 100),
            Err(Invalid("body over apis.call.max-request-bytes"))
        );
    }
}
