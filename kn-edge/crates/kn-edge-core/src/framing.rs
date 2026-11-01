//! Request framing (spec p1/10 → Limits → Framing; pipeline step 1). The public listener speaks
//! HTTP/1.1 only, and HTTP/1.0 without a body. Each rule here answers `400 BAD_REQUEST` and closes
//! the connection: `Content-Length` with `Transfer-Encoding`; `Content-Length` values that differ
//! or are not decimal; any `Transfer-Encoding` other than one final `chunked`; any
//! `Transfer-Encoding` or body on HTTP/1.0. The rules the Pingora fork enforces before a filter
//! runs (a bare LF or an obs-fold in the head, `Content-Length` hidden by Pingora's rewrite) are
//! the edge's rules too and have the adapter's tests (`proxy_it::smuggling_corpus`).

use http::header::{CONTENT_LENGTH, TRANSFER_ENCODING};
use http::{HeaderMap, Version};

/// Why a head was refused (logged as `request.refused`, never sent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not HTTP/1.1 or HTTP/1.0.
    Version,
    /// `Content-Length` and `Transfer-Encoding` together.
    LengthAndEncoding,
    /// `Content-Length` values that differ, or one that is not a decimal number.
    BadLength,
    /// A `Transfer-Encoding` other than one final `chunked`.
    BadEncoding,
    /// `Transfer-Encoding` or a body on HTTP/1.0.
    Http10Body,
}

impl Refusal {
    /// The reason logged with `request.refused`.
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::Version => "version",
            Refusal::LengthAndEncoding => "content-length-and-transfer-encoding",
            Refusal::BadLength => "content-length",
            Refusal::BadEncoding => "transfer-encoding",
            Refusal::Http10Body => "http10-body",
        }
    }
}

/// Checks the head's framing; `Ok` holds the body length when `Content-Length` gave one.
pub fn check(version: Version, headers: &HeaderMap) -> Result<Option<u64>, Refusal> {
    if version != Version::HTTP_11 && version != Version::HTTP_10 {
        return Err(Refusal::Version);
    }
    let has_te = headers.contains_key(TRANSFER_ENCODING);
    let lengths: Vec<&[u8]> = headers.get_all(CONTENT_LENGTH).iter().map(|v| v.as_bytes()).collect();
    if has_te && !lengths.is_empty() {
        return Err(Refusal::LengthAndEncoding);
    }
    let length = content_length(&lengths)?;
    if has_te {
        if version == Version::HTTP_10 {
            return Err(Refusal::Http10Body);
        }
        let codings: Vec<String> = headers
            .get_all(TRANSFER_ENCODING)
            .iter()
            .flat_map(|v| v.as_bytes().split(|b| *b == b','))
            .map(|c| String::from_utf8_lossy(c).trim().to_owned())
            .collect();
        if codings.len() != 1 || !codings[0].eq_ignore_ascii_case("chunked") {
            return Err(Refusal::BadEncoding);
        }
    }
    if version == Version::HTTP_10 && length.is_some_and(|n| n > 0) {
        return Err(Refusal::Http10Body);
    }
    Ok(length)
}

fn content_length(values: &[&[u8]]) -> Result<Option<u64>, Refusal> {
    let mut found: Option<u64> = None;
    for value in values {
        for item in value.split(|b| *b == b',') {
            let item = trim(item);
            if item.is_empty() || item.len() > 19 || !item.iter().all(u8::is_ascii_digit) {
                return Err(Refusal::BadLength);
            }
            let n: u64 = std::str::from_utf8(item)
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or(Refusal::BadLength)?;
            match found {
                Some(previous) if previous != n => return Err(Refusal::BadLength),
                _ => found = Some(n),
            }
        }
    }
    Ok(found)
}

fn trim(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |e| e + 1);
    &bytes[start..end]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::HeaderValue;

    use super::*;

    fn head(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    const V11: Version = Version::HTTP_11;
    const V10: Version = Version::HTTP_10;

    #[test]
    fn plain_requests_pass() {
        assert_eq!(check(V11, &head(&[])), Ok(None));
        assert_eq!(check(V11, &head(&[("content-length", "12")])), Ok(Some(12)));
        assert_eq!(check(V11, &head(&[("transfer-encoding", "chunked")])), Ok(None));
        assert_eq!(check(V11, &head(&[("transfer-encoding", "Chunked")])), Ok(None));
        assert_eq!(check(V10, &head(&[])), Ok(None));
        assert_eq!(check(V10, &head(&[("content-length", "0")])), Ok(Some(0)));
    }

    #[test]
    fn content_length_with_transfer_encoding_is_refused() {
        let h = head(&[("content-length", "5"), ("transfer-encoding", "chunked")]);
        assert_eq!(check(V11, &h), Err(Refusal::LengthAndEncoding));
    }

    #[test]
    fn differing_or_non_decimal_lengths_are_refused() {
        assert_eq!(
            check(V11, &head(&[("content-length", "5"), ("content-length", "6")])),
            Err(Refusal::BadLength)
        );
        assert_eq!(
            check(V11, &head(&[("content-length", "5, 6")])),
            Err(Refusal::BadLength)
        );
        assert_eq!(check(V11, &head(&[("content-length", "5, 5")])), Ok(Some(5)));
        assert_eq!(
            check(V11, &head(&[("content-length", "5"), ("content-length", "5")])),
            Ok(Some(5))
        );
        for bad in ["+5", "-1", "0x10", "5.0", "", " ", "1e3", "99999999999999999999"] {
            assert_eq!(
                check(V11, &head(&[("content-length", bad)])),
                Err(Refusal::BadLength),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn only_one_final_chunked_coding_is_accepted() {
        for bad in [
            "gzip, chunked",
            "chunked, chunked",
            "identity",
            "chunked;x=1",
            "xchunked",
            "chunked, gzip",
        ] {
            assert_eq!(
                check(V11, &head(&[("transfer-encoding", bad)])),
                Err(Refusal::BadEncoding),
                "{bad:?}"
            );
        }
        let two = head(&[("transfer-encoding", "chunked"), ("transfer-encoding", "chunked")]);
        assert_eq!(check(V11, &two), Err(Refusal::BadEncoding));
    }

    #[test]
    fn http10_carries_no_transfer_encoding_and_no_body() {
        assert_eq!(
            check(V10, &head(&[("transfer-encoding", "chunked")])),
            Err(Refusal::Http10Body)
        );
        assert_eq!(check(V10, &head(&[("content-length", "3")])), Err(Refusal::Http10Body));
    }

    #[test]
    fn other_versions_are_refused() {
        assert_eq!(check(Version::HTTP_2, &head(&[])), Err(Refusal::Version));
        assert_eq!(check(Version::HTTP_09, &head(&[])), Err(Refusal::Version));
    }
}
