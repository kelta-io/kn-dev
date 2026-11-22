//! Reading an api tool's answer into its result `{status, headers, body}` (kn-dev spec p6/10
//! C10): the accepted statuses, the kept headers, the body by media type, and the size cap. A
//! truncated body is never returned.

use http::HeaderMap;
use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
use serde_json::{Map, Value};

use super::{ApiError, Failure, Reason};

/// An entry of an operation's `acceptStatuses` (C10): an exact code, or a class `1XX`–`5XX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcceptStatus {
    /// An exact status code, 100–599.
    Code(u16),
    /// A class: its first digit, 1–5.
    Class(u8),
}

/// The operation's `acceptStatuses` (`None` or `null`: the default `["2XX"]`), or `None` when an
/// entry is neither a code in 100–599 nor `1XX`–`5XX` (the save-time schema refuses it).
pub fn accept_statuses(value: Option<&Value>) -> Option<Vec<AcceptStatus>> {
    let Some(list) = value.filter(|v| !v.is_null()) else {
        return Some(vec![AcceptStatus::Class(2)]);
    };
    list.as_array()?
        .iter()
        .map(|entry| match entry {
            Value::Number(n) => n
                .as_u64()
                .filter(|c| (100..=599).contains(c))
                .and_then(|c| u16::try_from(c).ok())
                .map(AcceptStatus::Code),
            Value::String(s) => match s.as_bytes() {
                [d @ b'1'..=b'5', b'X', b'X'] => Some(AcceptStatus::Class(d - b'0')),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Whether `status` is in `accept`.
pub fn accepted(status: u16, accept: &[AcceptStatus]) -> bool {
    accept.iter().any(|a| match *a {
        AcceptStatus::Code(code) => code == status,
        AcceptStatus::Class(class) => status / 100 == u16::from(class),
    })
}

/// Whether the answer's `Content-Encoding` is absent or `identity` (C7); another is
/// `Api.InvalidResponse`.
pub fn check_encoding(headers: &HeaderMap) -> Result<(), Failure> {
    for value in headers.get_all(CONTENT_ENCODING) {
        let ok = value
            .to_str()
            .is_ok_and(|v| v.split(',').all(|t| t.trim().eq_ignore_ascii_case("identity")));
        if !ok {
            return Err(Failure::reason(ApiError::InvalidResponse, Reason::ContentEncoding));
        }
    }
    Ok(())
}

/// The result's `headers` (C10): only the names the operation lists in `response.headers`
/// (lower case), each the values joined with `, `; an absent header is left out. A value that is
/// not visible ASCII is `Api.InvalidResponse`.
pub fn kept_headers(listed: &[String], headers: &HeaderMap) -> Result<Map<String, Value>, Failure> {
    let mut kept = Map::new();
    for name in listed {
        let lower = name.to_ascii_lowercase();
        let mut values = Vec::new();
        for value in headers.get_all(lower.as_str()) {
            let text = value
                .to_str()
                .map_err(|_| Failure::reason(ApiError::InvalidResponse, Reason::HeaderValue))?;
            values.push(text.to_owned());
        }
        if !values.is_empty() {
            kept.insert(lower, Value::String(values.join(", ")));
        }
    }
    Ok(kept)
}

/// Appends `chunk` to `body`, or `Api.ResponseTooLarge` once the body would pass `max_bytes`
/// (`apis.call.max-response-bytes`): the caller stops reading and returns no part of it.
pub fn push_chunk(body: &mut Vec<u8>, chunk: &[u8], max_bytes: usize) -> Result<(), Failure> {
    if body.len().saturating_add(chunk.len()) > max_bytes {
        return Err(Failure::reason(ApiError::ResponseTooLarge, Reason::TooLarge));
    }
    body.extend_from_slice(chunk);
    Ok(())
}

/// The essence of a `Content-Type` value: its type and subtype, lower case.
fn essence(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// The result's `body` (C10): `null` for an empty body; parsed JSON for `application/json` or
/// `*/*+json`; a string for `text/*` (UTF-8); anything else, invalid UTF-8 or JSON that does not
/// parse is `Api.InvalidResponse`.
pub fn body(headers: &HeaderMap, bytes: &[u8]) -> Result<Value, Failure> {
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    let invalid = |reason| Failure::reason(ApiError::InvalidResponse, reason);
    let media = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(essence)
        .ok_or(invalid(Reason::MediaType))?;
    let (kind, subtype) = media.split_once('/').ok_or(invalid(Reason::MediaType))?;
    if media == "application/json" || (!kind.is_empty() && subtype.ends_with("+json")) {
        serde_json::from_slice(bytes).map_err(|_| invalid(Reason::NotJson))
    } else if kind == "text" && !subtype.is_empty() {
        std::str::from_utf8(bytes)
            .map(|s| Value::String(s.to_owned()))
            .map_err(|_| invalid(Reason::NotUtf8))
    } else {
        Err(invalid(Reason::MediaType))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use http::HeaderValue;
    use serde_json::json;

    fn typed(content_type: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_str(content_type).unwrap());
        headers
    }

    #[test]
    fn accept_statuses_classes_and_codes() {
        let default = accept_statuses(None).unwrap();
        assert_eq!(default, [AcceptStatus::Class(2)]);
        assert_eq!(accept_statuses(Some(&Value::Null)).unwrap(), default);
        assert!(accepted(200, &default) && accepted(204, &default) && accepted(299, &default));
        assert!(!accepted(404, &default) && !accepted(302, &default) && !accepted(199, &default));
        let list = accept_statuses(Some(&json!(["2XX", 404]))).unwrap();
        assert!(accepted(404, &list) && accepted(201, &list));
        assert!(!accepted(403, &list) && !accepted(500, &list));
        assert_eq!(
            accept_statuses(Some(&json!(["5XX", 301]))).unwrap(),
            [AcceptStatus::Class(5), AcceptStatus::Code(301)]
        );
        for bad in [
            json!(["6XX"]),
            json!(["2xx"]),
            json!([600]),
            json!([99]),
            json!(["200"]),
            json!("2XX"),
        ] {
            assert_eq!(accept_statuses(Some(&bad)), None, "{bad}");
        }
    }

    #[test]
    fn media_types() {
        assert_eq!(
            body(&typed("application/json"), br#"{"a":1}"#).unwrap(),
            json!({"a": 1})
        );
        assert_eq!(
            body(&typed("application/problem+json; charset=utf-8"), br#"{"t":"x"}"#).unwrap(),
            json!({"t": "x"})
        );
        assert_eq!(body(&typed("Application/JSON"), b"[1]").unwrap(), json!([1]));
        assert_eq!(body(&typed("text/plain; charset=utf-8"), b"hi").unwrap(), json!("hi"));
        assert_eq!(body(&typed("text/csv"), b"a,b").unwrap(), json!("a,b"));
        assert_eq!(body(&typed("application/octet-stream"), b"").unwrap(), Value::Null);
        assert_eq!(body(&HeaderMap::new(), b"").unwrap(), Value::Null);
        for (headers, bytes, reason) in [
            (typed("application/octet-stream"), &b"\x00\x01"[..], Reason::MediaType),
            (HeaderMap::new(), &b"{}"[..], Reason::MediaType),
            (typed("application/json"), &b"{not json"[..], Reason::NotJson),
            (typed("image/png"), &b"x"[..], Reason::MediaType),
        ] {
            assert_eq!(
                body(&headers, bytes),
                Err(Failure::reason(ApiError::InvalidResponse, reason))
            );
        }
        let mut gzip = typed("application/json");
        assert_eq!(check_encoding(&gzip), Ok(()));
        gzip.insert(CONTENT_ENCODING, HeaderValue::from_static("identity"));
        assert_eq!(check_encoding(&gzip), Ok(()));
        gzip.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        assert_eq!(
            check_encoding(&gzip),
            Err(Failure::reason(ApiError::InvalidResponse, Reason::ContentEncoding))
        );
    }

    #[test]
    fn invalid_utf8_is_invalid_response() {
        assert_eq!(
            body(&typed("text/plain"), b"\xff\xfe"),
            Err(Failure::reason(ApiError::InvalidResponse, Reason::NotUtf8))
        );
    }

    #[test]
    fn over_cap_is_too_large() {
        let mut buffer = Vec::new();
        push_chunk(&mut buffer, b"12345", 8).unwrap();
        push_chunk(&mut buffer, b"678", 8).unwrap();
        assert_eq!(
            push_chunk(&mut buffer, b"9", 8),
            Err(Failure::reason(ApiError::ResponseTooLarge, Reason::TooLarge))
        );
        assert_eq!(buffer, b"12345678");
    }

    #[test]
    fn only_listed_headers_are_kept() {
        let mut headers = HeaderMap::new();
        headers.append("ETag", HeaderValue::from_static("\"v1\""));
        headers.append("x-multi", HeaderValue::from_static("a"));
        headers.append("x-multi", HeaderValue::from_static("b"));
        headers.append("set-cookie", HeaderValue::from_static("s=1"));
        let kept = kept_headers(&["etag".into(), "X-Multi".into(), "x-absent".into()], &headers).unwrap();
        assert_eq!(Value::Object(kept), json!({"etag": "\"v1\"", "x-multi": "a, b"}));
    }
}
