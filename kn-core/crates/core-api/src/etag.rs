//! The `ETag` (spec p1/08 R29, R30, C7, C8): `"` + base64url without padding of the record's
//! served `updatedAt` + `"`, on every single-record answer; `If-Match` on writes.

use axum::http::{HeaderMap, HeaderValue, header};
use core_metadata::store::Record;

/// The `ETag` header of `record`.
pub fn header_of(record: &Record) -> Option<HeaderValue> {
    core_query::etag(record).and_then(|tag| HeaderValue::from_str(&tag).ok())
}

/// The request's `If-Match`, as sent; the engine decides what it means (R30).
pub fn if_match(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::IF_MATCH)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use base64::Engine as _;
    use serde_json::json;

    use super::*;

    /// R29: base64url without padding of `updatedAt` as served, quoted.
    #[test]
    fn is_base64url_of_served_updated_at() {
        let mut record = Record::new();
        record.insert("updatedAt".into(), json!("2026-03-01T10:00:00.123456Z"));
        let tag = header_of(&record).unwrap();
        let text = tag.to_str().unwrap();
        assert!(text.starts_with('"') && text.ends_with('"'));
        let inner = &text[1..text.len() - 1];
        assert!(!inner.contains('=') && !inner.contains('+') && !inner.contains('/'));
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(inner).unwrap();
        assert_eq!(decoded, b"2026-03-01T10:00:00.123456Z");
        assert!(header_of(&Record::new()).is_none());
    }
}
