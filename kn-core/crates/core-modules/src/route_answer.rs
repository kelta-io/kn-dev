//! What a module's answer to a route call becomes for the caller (kn-dev spec p4/06 C16).
//! **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10): module-host code.
//!
//! A module answers on the platform's origin, so its answer passes a narrow gate: a status of
//! `2xx` or `4xx`, five response headers, a media type from `modules.routes.response-media-types`,
//! no content encoding, a forced `Content-Disposition: attachment` for everything a browser might
//! render but JSON, plain text, an event stream and images, and a size cap. Nothing here reads a
//! body: [`head`] decides from the status and the headers, and the route proxy streams the body.

use http::StatusCode;
use http::header::{
    CONTENT_DISPOSITION, CONTENT_ENCODING, CONTENT_LANGUAGE, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderName,
    HeaderValue, RETRY_AFTER,
};

/// The media type of an `sse` route's `2xx`.
pub const EVENT_STREAM: &str = "text/event-stream";

/// The module headers that reach the caller (C16); every other one is dropped.
pub const HEADERS: [HeaderName; 5] = [
    CONTENT_TYPE,
    CONTENT_LENGTH,
    CONTENT_DISPOSITION,
    CONTENT_LANGUAGE,
    RETRY_AFTER,
];

/// `meta.reason` of `502 MODULE_RESPONSE_INVALID`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    /// A `1xx` or `3xx`.
    Status,
    /// A body whose media type the allowlist does not hold, or an event stream where none may be.
    ContentType,
    /// A `Content-Encoding` other than `identity`.
    ContentEncoding,
    /// A body over `modules.routes.max-response-bytes`, or a `responseMode: stream` answer's
    /// `Content-Length` over `modules.routes.max-stream-bytes` (kn-dev spec p4/16).
    TooLarge,
    /// Kn-dev spec p4/16: a `responseMode: stream` route's `2xx` without a `Content-Length`.
    ContentLength,
    /// A `101` that is not the handshake's answer (C19).
    Handshake,
}

impl Invalid {
    /// The contract's value.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Status => "STATUS",
            Self::ContentType => "CONTENT_TYPE",
            Self::ContentEncoding => "CONTENT_ENCODING",
            Self::TooLarge => "TOO_LARGE",
            Self::ContentLength => "CONTENT_LENGTH",
            Self::Handshake => "HANDSHAKE",
        }
    }
}

/// Why a module's answer does not reach the caller: each is a `502`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// `MODULE_CALL_REFUSED`: a `401` on a `required` route (the module refused the platform's
    /// call; a `401` to the caller would sign the user out of the shell).
    Call,
    /// `MODULE_ERROR`: a `5xx`, with `meta.status`. Its body is dropped.
    Error(u16),
    /// `MODULE_RESPONSE_INVALID`, with `meta.reason`.
    Invalid(Invalid),
}

impl Refused {
    /// The error code.
    pub fn code(self) -> &'static str {
        match self {
            Self::Call => "MODULE_CALL_REFUSED",
            Self::Error(_) => "MODULE_ERROR",
            Self::Invalid(_) => "MODULE_RESPONSE_INVALID",
        }
    }
}

/// C16 → Status: `2xx` and `4xx` pass; a `401` on a `required` route, a `5xx`, a `1xx` and a
/// `3xx` do not. (A socket's `101` never comes here: C19 checks it.)
pub fn status(status: StatusCode, required: bool) -> Result<StatusCode, Refused> {
    if status == StatusCode::UNAUTHORIZED && required {
        return Err(Refused::Call);
    }
    if status.is_success() || status.is_client_error() {
        return Ok(status);
    }
    if status.is_server_error() {
        return Err(Refused::Error(status.as_u16()));
    }
    Err(Refused::Invalid(Invalid::Status))
}

/// C16 → Headers: the module's headers of [`HEADERS`], nothing else.
pub fn headers(module: &HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    for name in HEADERS {
        // One value each: a repeated header is not something a caller should have to resolve.
        if let Some(value) = module.get(&name) {
            out.insert(name, value.clone());
        }
    }
    out
}

/// The essence of a `Content-Type` value: type and subtype, lower case, parameters ignored.
/// `None` when it is not `type/subtype` of RFC 9110 tokens.
pub fn essence(value: &str) -> Option<String> {
    let essence = value.split(';').next()?.trim().to_ascii_lowercase();
    let (kind, subtype) = essence.split_once('/')?;
    let token = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b))
    };
    (token(kind) && token(subtype)).then_some(essence)
}

/// Whether `essence` is in `allowed` (`modules.routes.response-media-types`): an entry is a media
/// type, or `type/*+suffix` for every subtype with that structured suffix.
pub fn media_allowed(essence: &str, allowed: &[String]) -> bool {
    allowed.iter().any(|entry| {
        let entry = entry.trim().to_ascii_lowercase();
        if entry == essence {
            return true;
        }
        let (Some((kind, pattern)), Some((essence_kind, subtype))) = (entry.split_once('/'), essence.split_once('/'))
        else {
            return false;
        };
        match pattern.strip_prefix('*') {
            Some(suffix) if suffix.starts_with('+') => {
                kind == essence_kind && subtype.len() > suffix.len() && subtype.ends_with(suffix)
            }
            _ => false,
        }
    })
}

/// Whether a browser may show `essence` in place: the JSON types, plain text, an event stream
/// and the image types. Everything else is served as a download (C16 → Disposition).
pub fn inline(essence: &str) -> bool {
    essence == "application/json"
        || essence.ends_with("+json")
        || essence == "text/plain"
        || essence == EVENT_STREAM
        || essence.starts_with("image/")
}

/// The `filename` parameter of a `Content-Disposition` value, unquoted; `None` without one. The
/// extended form (`filename*`) is not kept: a caller gets the plain one or none.
fn filename(disposition: &str) -> Option<String> {
    for parameter in disposition.split(';').skip(1) {
        let Some((name, value)) = parameter.split_once('=') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("filename") {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        let clean: String = value
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '"' | '\\' | '/' | ';'))
            .collect();
        let clean = clean.trim().to_owned();
        return (!clean.is_empty() && clean.is_ascii()).then_some(clean);
    }
    None
}

/// C16 → Disposition: the `Content-Disposition` core sends for a body of `essence`. An inline
/// type keeps the module's own value; any other is `attachment`, with the module's `filename`
/// when it gave one.
pub fn disposition(essence: &str, module: Option<&HeaderValue>) -> Option<HeaderValue> {
    if inline(essence) {
        return module.cloned();
    }
    let forced = match module.and_then(|v| v.to_str().ok()).and_then(filename) {
        Some(name) => format!("attachment; filename=\"{name}\""),
        None => "attachment".to_owned(),
    };
    HeaderValue::try_from(forced).ok()
}

/// C16 → Encoding: whether the answer is unencoded (no `Content-Encoding`, or `identity`).
pub fn unencoded(module: &HeaderMap) -> bool {
    module.get_all(CONTENT_ENCODING).iter().all(|value| {
        value
            .to_str()
            .is_ok_and(|v| v.split(',').all(|c| matches!(c.trim(), "" | "identity")))
    })
}

/// The declared `Content-Length`, when it is a number.
pub fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers.get(CONTENT_LENGTH)?.to_str().ok()?.trim().parse().ok()
}

/// What decides an answer.
#[derive(Clone, Copy, Debug)]
pub struct Rules<'a> {
    /// The route is `sse`.
    pub sse: bool,
    /// The route is `required` (a module `401` is refused).
    pub required: bool,
    /// `modules.routes.response-media-types`.
    pub media_types: &'a [String],
    /// `modules.routes.max-response-bytes`: an `http` answer's cap.
    pub max_bytes: u64,
}

/// The head core sends for a module's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    /// The module's status.
    pub status: StatusCode,
    /// The headers that pass, with the disposition core forces.
    pub headers: HeaderMap,
    /// `true`: an event stream that the route proxy keeps open (an `sse` route's `2xx`).
    pub stream: bool,
    /// `true`: the media type passed. `false`: the answer has no usable `Content-Type`, so only
    /// an empty body may follow (a non-empty one is `CONTENT_TYPE`).
    pub typed: bool,
}

/// C16: the head of the answer to the caller, or why the module's answer is refused.
pub fn head(rules: Rules<'_>, module_status: StatusCode, module: &HeaderMap) -> Result<Head, Refused> {
    let status = status(module_status, rules.required)?;
    if !unencoded(module) {
        return Err(Refused::Invalid(Invalid::ContentEncoding));
    }
    let mut headers = headers(module);
    let essence = module
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(essence);
    let stream = rules.sse && status.is_success();
    let event_stream = essence.as_deref() == Some(EVENT_STREAM);
    if stream != event_stream {
        // Required on an `sse` route's `2xx`, refused on any other answer.
        return Err(Refused::Invalid(Invalid::ContentType));
    }
    if !stream && declared_length(module).is_some_and(|length| length > rules.max_bytes) {
        return Err(Refused::Invalid(Invalid::TooLarge));
    }
    let typed = match &essence {
        Some(essence) if media_allowed(essence, rules.media_types) => {
            match disposition(essence, module.get(CONTENT_DISPOSITION)) {
                Some(value) => headers.insert(CONTENT_DISPOSITION, value),
                None => headers.remove(CONTENT_DISPOSITION),
            };
            true
        }
        Some(_) if declared_length(module) != Some(0) && status != StatusCode::NO_CONTENT => {
            return Err(Refused::Invalid(Invalid::ContentType));
        }
        _ => {
            headers.remove(CONTENT_TYPE);
            headers.remove(CONTENT_DISPOSITION);
            false
        }
    };
    if stream {
        headers.remove(CONTENT_LENGTH);
    }
    Ok(Head {
        status,
        headers,
        stream,
        typed,
    })
}

/// The most bytes of a module answer core reads on a route that declares a redirect answer
/// (kn-dev spec p4/12 C19).
pub const REDIRECT_MAX_BYTES: usize = 16 * 1024;

/// Kn-dev spec p4/12 C19: the document core answers for a route whose declared answer is a
/// redirect, from the module's `2xx` body. The body is a JSON:API document whose
/// `data.attributes.url` is an absolute `https` URL with no userinfo, the default port and a host
/// in `hosts`. Core's document copies `data.type` and `data.id` and re-serializes the URL from
/// its parsed form (WHATWG), so core and the caller's browser read one string. `None`: the answer
/// is refused, whatever the reason; the caller is never told the URL.
pub fn redirect_document(hosts: &[String], body: &[u8]) -> Option<serde_json::Value> {
    use serde_json::Value;
    if body.len() > REDIRECT_MAX_BYTES {
        return None;
    }
    let document: Value = serde_json::from_slice(body).ok()?;
    let data = document.get("data")?.as_object()?;
    let kind = data.get("type")?.as_str().filter(|kind| !kind.is_empty())?;
    let id = match data.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.as_str()),
        Some(_) => return None,
    };
    let sent = data.get("attributes")?.get("url")?.as_str()?;
    let url = url::Url::parse(sent).ok()?;
    let host = match url.host()? {
        url::Host::Domain(host) => host,
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => return None,
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        // `port()` is `None` for no port and for the scheme's default, which is all that passes.
        || url.port().is_some()
        || !hosts.iter().any(|declared| declared == host)
    {
        return None;
    }
    let mut out = serde_json::Map::new();
    out.insert("type".to_owned(), Value::String(kind.to_owned()));
    if let Some(id) = id {
        out.insert("id".to_owned(), Value::String(id.to_owned()));
    }
    out.insert("attributes".to_owned(), serde_json::json!({"url": url.as_str()}));
    Some(serde_json::json!({"data": out}))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn defaults() -> Vec<String> {
        [
            "application/json",
            "application/*+json",
            "text/event-stream",
            "text/plain",
            "text/csv",
            "application/pdf",
            "application/octet-stream",
            "image/png",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    fn rules(media_types: &[String]) -> Rules<'_> {
        Rules {
            sse: false,
            required: true,
            media_types,
            max_bytes: 1024,
        }
    }

    fn module(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                HeaderName::try_from(*name).unwrap(),
                HeaderValue::try_from(*value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn status_mapping() {
        for code in [200, 201, 204, 299, 400, 403, 404, 409, 422, 429] {
            let code = StatusCode::from_u16(code).unwrap();
            assert_eq!(status(code, true), Ok(code));
            assert_eq!(status(code, false), Ok(code));
        }
        // A module `401` passes on a public route and is the platform's refusal on a required one.
        assert_eq!(status(StatusCode::UNAUTHORIZED, false), Ok(StatusCode::UNAUTHORIZED));
        assert_eq!(status(StatusCode::UNAUTHORIZED, true), Err(Refused::Call));
        for code in [500, 502, 503, 599] {
            let refused = status(StatusCode::from_u16(code).unwrap(), false).unwrap_err();
            assert_eq!(refused, Refused::Error(code));
            assert_eq!(refused.code(), "MODULE_ERROR");
        }
        for code in [100, 101, 103, 301, 302, 304, 307] {
            assert_eq!(
                status(StatusCode::from_u16(code).unwrap(), false),
                Err(Refused::Invalid(Invalid::Status)),
                "{code}"
            );
        }
        assert_eq!(Refused::Call.code(), "MODULE_CALL_REFUSED");
        assert_eq!(Refused::Invalid(Invalid::Status).code(), "MODULE_RESPONSE_INVALID");
        assert_eq!(
            [
                Invalid::Status,
                Invalid::ContentType,
                Invalid::ContentEncoding,
                Invalid::TooLarge,
                Invalid::Handshake
            ]
            .map(Invalid::reason),
            ["STATUS", "CONTENT_TYPE", "CONTENT_ENCODING", "TOO_LARGE", "HANDSHAKE"]
        );
    }

    #[test]
    fn header_allowlist() {
        let answer = module(&[
            ("content-type", "application/json"),
            ("content-length", "2"),
            ("content-language", "en"),
            ("retry-after", "3"),
            ("set-cookie", "a=b"),
            ("location", "https://elsewhere.example"),
            ("access-control-allow-origin", "*"),
            ("cache-control", "public, max-age=600"),
            ("x-frame-options", "ALLOWALL"),
            ("last-event-id", "7"),
        ]);
        let head = head(rules(&defaults()), StatusCode::OK, &answer).unwrap();
        let mut names: Vec<&str> = head.headers.keys().map(HeaderName::as_str).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["content-language", "content-length", "content-type", "retry-after"]
        );
        assert!(head.typed && !head.stream);
    }

    #[test]
    fn media_type_essence_and_suffixes() {
        assert_eq!(
            essence("Application/JSON; charset=utf-8").as_deref(),
            Some("application/json")
        );
        assert_eq!(essence("text/plain").as_deref(), Some("text/plain"));
        for bad in ["", "json", "text/", "/plain", "te xt/plain", "text/pl ain"] {
            assert_eq!(essence(bad), None, "{bad}");
        }
        let allowed = defaults();
        for ok in [
            "application/json",
            "application/problem+json",
            "application/vnd.api+json",
            "text/csv",
        ] {
            assert!(media_allowed(ok, &allowed), "{ok}");
        }
        for no in [
            "text/html",
            "application/xml",
            "image/svg+xml",
            "application/+json",
            "text/x+json",
            "application/jsonx",
        ] {
            assert!(!media_allowed(no, &allowed), "{no}");
        }
        // A body of a type outside the list is refused; an empty one passes without its type.
        let html = module(&[("content-type", "text/html"), ("content-length", "5")]);
        assert_eq!(
            head(rules(&allowed), StatusCode::OK, &html),
            Err(Refused::Invalid(Invalid::ContentType))
        );
        let empty = module(&[("content-type", "text/html"), ("content-length", "0")]);
        let passed = head(rules(&allowed), StatusCode::NO_CONTENT, &empty).unwrap();
        assert!(!passed.typed && passed.headers.get(CONTENT_TYPE).is_none());
        // An event stream only on an `sse` route's `2xx`, and nothing else there.
        let events = module(&[("content-type", "text/event-stream")]);
        assert_eq!(
            head(rules(&allowed), StatusCode::OK, &events),
            Err(Refused::Invalid(Invalid::ContentType))
        );
        let sse = Rules {
            sse: true,
            ..rules(&allowed)
        };
        assert!(head(sse, StatusCode::OK, &events).unwrap().stream);
        let json = module(&[("content-type", "application/json")]);
        assert_eq!(
            head(sse, StatusCode::OK, &json),
            Err(Refused::Invalid(Invalid::ContentType))
        );
        assert!(!head(sse, StatusCode::NOT_FOUND, &json).unwrap().stream);
        // A declared length over the cap is refused before anything is sent.
        let large = module(&[("content-type", "application/json"), ("content-length", "1025")]);
        assert_eq!(
            head(rules(&allowed), StatusCode::OK, &large),
            Err(Refused::Invalid(Invalid::TooLarge))
        );
    }

    #[test]
    fn disposition_is_forced_and_keeps_filename() {
        let value = |v: &str| HeaderValue::try_from(v).unwrap();
        for inline_type in [
            "application/json",
            "application/problem+json",
            "text/plain",
            "text/event-stream",
            "image/png",
        ] {
            assert_eq!(disposition(inline_type, None), None, "{inline_type}");
            assert_eq!(
                disposition(inline_type, Some(&value("inline"))),
                Some(value("inline")),
                "{inline_type}"
            );
        }
        for download in ["text/csv", "application/pdf", "application/octet-stream"] {
            assert_eq!(disposition(download, None), Some(value("attachment")), "{download}");
            assert_eq!(
                disposition(download, Some(&value("inline; filename=\"report.csv\""))),
                Some(value("attachment; filename=\"report.csv\""))
            );
            assert_eq!(
                disposition(download, Some(&value("attachment; filename=plain.pdf"))),
                Some(value("attachment; filename=\"plain.pdf\""))
            );
        }
        // A name cannot leave the parameter or name a path.
        assert_eq!(
            disposition("text/csv", Some(&value("inline; filename=\"a\\\"; x=/etc/b.csv\""))),
            Some(value("attachment; filename=\"a\""))
        );
        let pdf = module(&[
            ("content-type", "application/pdf"),
            ("content-disposition", "inline; filename=\"invoice.pdf\""),
        ]);
        let head = head(rules(&defaults()), StatusCode::OK, &pdf).unwrap();
        assert_eq!(
            head.headers.get(CONTENT_DISPOSITION),
            Some(&value("attachment; filename=\"invoice.pdf\""))
        );
    }

    #[test]
    fn content_encoding_is_refused() {
        for encoding in ["gzip", "br", "identity, gzip", "deflate"] {
            let answer = module(&[("content-type", "application/json"), ("content-encoding", encoding)]);
            assert_eq!(
                head(rules(&defaults()), StatusCode::OK, &answer),
                Err(Refused::Invalid(Invalid::ContentEncoding)),
                "{encoding}"
            );
        }
        let identity = module(&[("content-type", "application/json"), ("content-encoding", "identity")]);
        let head = head(rules(&defaults()), StatusCode::OK, &identity).unwrap();
        assert!(head.headers.get(CONTENT_ENCODING).is_none());
    }
}
