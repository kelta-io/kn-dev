//! AWS Signature Version 4 (kn-dev spec p6/04 C3, C8): the header signature of kn-files' own
//! store calls and the query presign of the upload and download links.
//!
//! The algorithm is AWS's published one, built over the workspace's `hmac` and `sha2`; the tests
//! hold AWS's own vectors. The signing key is derived per call from the secret access key and is
//! never kept; nothing here logs.
use hmac::{KeyInit, Mac};
use kn_config::Secret;
use sha2::{Digest as _, Sha256};
use url::Url;

type HmacSha256 = hmac::Hmac<Sha256>;

/// The algorithm name every string to sign starts with.
pub const ALGORITHM: &str = "AWS4-HMAC-SHA256";
/// The payload hash of a presigned request: the store does not check the body against the
/// signature (C8's `x-amz-checksum-sha256` does).
pub const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";
/// SHA-256 of the empty body.
pub const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// An access key: the id is information, the secret a [`Secret`].
pub struct Credentials {
    /// `accessKeyId`.
    pub access_key_id: String,
    /// The secret access key.
    pub secret: Secret<String>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credentials([redacted])")
    }
}

/// Where a signature is valid: the region and the service (`s3`).
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    /// The region, such as `us-east-1`.
    pub region: &'a str,
    /// The service, `s3` for the store.
    pub service: &'a str,
}

/// RFC 3986 unreserved characters are kept; every other byte is `%XX`, upper case. `/` is kept
/// when `keep_slash` (a path).
pub fn uri_encode(input: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'.' | b'_' | b'~')
            || (keep_slash && b == b'/')
        {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    // An HMAC key may have any length, so `new_from_slice` cannot fail.
    let Ok(mut mac) = <HmacSha256 as KeyInit>::new_from_slice(key) else {
        return Vec::new();
    };
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn signing_key(secret: &Secret<String>, date: &str, scope: Scope<'_>) -> Vec<u8> {
    let k_date = hmac(
        format!("AWS4{}", secret.expose()).as_bytes(),
        date.as_bytes(),
    );
    let k_region = hmac(&k_date, scope.region.as_bytes());
    let k_service = hmac(&k_region, scope.service.as_bytes());
    hmac(&k_service, b"aws4_request")
}

/// The `Host` header value of `url`: the host, and the port when it is not the scheme's default.
pub fn host_header(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// The canonical query: each name and value URI-encoded, sorted by name then value.
fn canonical_query(pairs: &[(String, String)]) -> String {
    let mut encoded: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (uri_encode(k, false), uri_encode(v, false)))
        .collect();
    encoded.sort();
    encoded
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Lowercased names, trimmed values with inner runs of spaces collapsed, sorted by name.
fn canonical_headers(headers: &[(String, String)]) -> (String, String) {
    let mut lines: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| {
            (
                name.to_ascii_lowercase(),
                value.split_whitespace().collect::<Vec<_>>().join(" "),
            )
        })
        .collect();
    lines.sort();
    let canonical: String = lines.iter().map(|(n, v)| format!("{n}:{v}\n")).collect();
    let signed = lines
        .iter()
        .map(|(n, _)| n.as_str())
        .collect::<Vec<_>>()
        .join(";");
    (canonical, signed)
}

/// The two date forms of a signing time: `YYYYMMDD'T'HHMMSS'Z'` and `YYYYMMDD`.
pub fn dates(now: jiff::Timestamp) -> (String, String) {
    let stamp = now.strftime("%Y%m%dT%H%M%SZ").to_string();
    let day = stamp[..8].to_owned();
    (stamp, day)
}

struct Canonical<'a> {
    method: &'a str,
    path: &'a str,
    query: &'a [(String, String)],
    headers: &'a [(String, String)],
    payload: &'a str,
}

fn signature(
    canonical: &Canonical<'_>,
    credentials: &Credentials,
    scope: Scope<'_>,
    stamp: &str,
    day: &str,
) -> (String, String) {
    let (headers, signed) = canonical_headers(canonical.headers);
    let request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        canonical.method,
        uri_encode(canonical.path, true),
        canonical_query(canonical.query),
        headers,
        signed,
        canonical.payload
    );
    let credential_scope = format!("{day}/{}/{}/aws4_request", scope.region, scope.service);
    let to_sign = format!(
        "{ALGORITHM}\n{stamp}\n{credential_scope}\n{}",
        sha256_hex(request.as_bytes())
    );
    let key = signing_key(&credentials.secret, day, scope);
    (hex(&hmac(&key, to_sign.as_bytes())), signed)
}

/// Signs a request in its headers. `headers` must not hold `host`, `x-amz-date` or
/// `authorization`; the answer is every header to send, those three included (`host` for
/// signing only: the HTTP client sets it from the URL).
pub fn sign_headers(
    method: &str,
    url: &Url,
    headers: &[(String, String)],
    payload_sha256: &str,
    credentials: &Credentials,
    scope: Scope<'_>,
    now: jiff::Timestamp,
) -> Vec<(String, String)> {
    let (stamp, day) = dates(now);
    let mut all: Vec<(String, String)> = headers.to_vec();
    all.push(("host".to_owned(), host_header(url)));
    all.push(("x-amz-date".to_owned(), stamp.clone()));
    let query: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let canonical = Canonical {
        method,
        path: url.path(),
        query: &query,
        headers: &all,
        payload: payload_sha256,
    };
    let (sig, signed) = signature(&canonical, credentials, scope, &stamp, &day);
    all.push((
        "authorization".to_owned(),
        format!(
            "{ALGORITHM} Credential={}/{day}/{}/{}/aws4_request, SignedHeaders={signed}, Signature={sig}",
            credentials.access_key_id, scope.region, scope.service
        ),
    ));
    all
}

/// A query-presigned URL of `method` on `url`, valid for `expires_seconds`, binding `headers`
/// (besides `host`) and `query` (the response overrides of a download link).
#[allow(
    clippy::too_many_arguments,
    reason = "the SigV4 query-presign inputs, each one the algorithm names"
)]
pub fn presign(
    method: &str,
    url: &Url,
    headers: &[(String, String)],
    query: &[(String, String)],
    credentials: &Credentials,
    scope: Scope<'_>,
    now: jiff::Timestamp,
    expires_seconds: u32,
) -> Url {
    let (stamp, day) = dates(now);
    let mut all_headers: Vec<(String, String)> = headers.to_vec();
    all_headers.push(("host".to_owned(), host_header(url)));
    let (_, signed) = canonical_headers(&all_headers);
    let mut pairs: Vec<(String, String)> = query.to_vec();
    pairs.extend([
        ("X-Amz-Algorithm".to_owned(), ALGORITHM.to_owned()),
        (
            "X-Amz-Credential".to_owned(),
            format!(
                "{}/{day}/{}/{}/aws4_request",
                credentials.access_key_id, scope.region, scope.service
            ),
        ),
        ("X-Amz-Date".to_owned(), stamp.clone()),
        ("X-Amz-Expires".to_owned(), expires_seconds.to_string()),
        ("X-Amz-SignedHeaders".to_owned(), signed),
    ]);
    let canonical = Canonical {
        method,
        path: url.path(),
        query: &pairs,
        headers: &all_headers,
        payload: UNSIGNED_PAYLOAD,
    };
    let (sig, _) = signature(&canonical, credentials, scope, &stamp, &day);
    pairs.push(("X-Amz-Signature".to_owned(), sig));
    let mut out = url.clone();
    out.set_query(Some(&canonical_query(&pairs)));
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn at(stamp: &str) -> jiff::Timestamp {
        stamp.parse().unwrap()
    }

    fn header(all: &[(String, String)], name: &str) -> String {
        all.iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .unwrap()
    }

    /// AWS's SigV4 test suite, `get-vanilla`.
    #[test]
    fn test_suite_get_vanilla() {
        let credentials = Credentials {
            access_key_id: "AKIDEXAMPLE".to_owned(),
            secret: Secret::new("wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_owned()),
        };
        let url = Url::parse("https://example.amazonaws.com/").unwrap();
        let signed = sign_headers(
            "GET",
            &url,
            &[],
            EMPTY_SHA256,
            &credentials,
            Scope {
                region: "us-east-1",
                service: "service",
            },
            at("2015-08-30T12:36:00Z"),
        );
        assert_eq!(
            header(&signed, "authorization"),
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
             SignedHeaders=host;x-amz-date, \
             Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    fn s3_example() -> Credentials {
        Credentials {
            access_key_id: "AKIAIOSFODNN7EXAMPLE".to_owned(),
            secret: Secret::new("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_owned()),
        }
    }

    const S3: Scope<'static> = Scope {
        region: "us-east-1",
        service: "s3",
    };

    /// AWS's S3 header-signing example: `GET /test.txt` with a `Range`.
    #[test]
    fn s3_get_object_with_range() {
        let url = Url::parse("https://examplebucket.s3.amazonaws.com/test.txt").unwrap();
        let signed = sign_headers(
            "GET",
            &url,
            &[
                ("range".to_owned(), "bytes=0-9".to_owned()),
                ("x-amz-content-sha256".to_owned(), EMPTY_SHA256.to_owned()),
            ],
            EMPTY_SHA256,
            &s3_example(),
            S3,
            at("2013-05-24T00:00:00Z"),
        );
        assert_eq!(
            header(&signed, "authorization"),
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    /// AWS's S3 query-presign example: `GET /test.txt` for 86400 seconds.
    #[test]
    fn s3_presigned_get() {
        let url = Url::parse("https://examplebucket.s3.amazonaws.com/test.txt").unwrap();
        let link = presign(
            "GET",
            &url,
            &[],
            &[],
            &s3_example(),
            S3,
            at("2013-05-24T00:00:00Z"),
            86_400,
        );
        let signature = link
            .query_pairs()
            .find(|(k, _)| k == "X-Amz-Signature")
            .map(|(_, v)| v.into_owned())
            .unwrap();
        assert_eq!(
            signature,
            "aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
        );
        assert!(link.as_str().contains("X-Amz-SignedHeaders=host"), "{link}");
    }

    #[test]
    fn encoding() {
        assert_eq!(uri_encode("a b/c~d", true), "a%20b/c~d");
        assert_eq!(uri_encode("a b/c", false), "a%20b%2Fc");
        assert_eq!(uri_encode("é", false), "%C3%A9");
    }

    #[test]
    fn credentials_never_print() {
        assert_eq!(format!("{:?}", s3_example()), "Credentials([redacted])");
    }
}
