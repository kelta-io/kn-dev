//! Pure helpers for the request filter chain (unit-testable without a proxy).

use bytes::Bytes;

/// Client-supplied internal identity headers stripped at the head of the chain (reference
/// `IdentityHeaderStripFilter`). `X-Tenant-ID` / `X-Tenant-Slug` are not here: tenant
/// resolution reads them as a claim first, then strips them.
pub const IDENTITY_HEADERS: &[&str] = &[
    "x-user-email",
    "x-user-profile-id",
    "x-user-profile-name",
    "x-cerbos-scope",
    "x-forwarded-user",
    "x-user-id",
    "x-user-type",
    "x-forwarded-groups",
    "x-forwarded-roles",
    "x-geo-country",
    "x-geo-region",
    "x-geo-city",
    "x-geo-lat",
    "x-geo-lon",
    "x-geo-accuracy-km",
    "x-kelta-client-ip",
];

/// First-segment names that are slug-shaped but reserved as platform/API prefixes.
pub const RESERVED_SEGMENTS: &[&str] = &[
    "api", "actuator", "platform", "internal", "otel", "scim", "auth", "ws",
];

#[derive(Debug, PartialEq, Eq)]
pub enum SlugOutcome {
    NoSlug,
    /// `stripped` is the raw request target with `/{slug}` removed; every other byte (including
    /// percent-escapes and brackets in the query) is untouched.
    Slug { slug: String, stripped: Vec<u8> },
}

fn is_slug(seg: &[u8]) -> bool {
    // ^[a-z][a-z0-9-]{1,61}[a-z0-9]$
    let n = seg.len();
    if !(3..=63).contains(&n) {
        return false;
    }
    if !seg[0].is_ascii_lowercase() {
        return false;
    }
    let last = seg[n - 1];
    if !(last.is_ascii_lowercase() || last.is_ascii_digit()) {
        return false;
    }
    seg[1..n - 1]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

pub fn extract_slug(raw: &[u8]) -> SlugOutcome {
    let path_end = raw.iter().position(|b| *b == b'?').unwrap_or(raw.len());
    let path = &raw[..path_end];
    if path == b"/robots.txt" || !path.starts_with(b"/") {
        return SlugOutcome::NoSlug;
    }
    let seg_end = path[1..]
        .iter()
        .position(|b| *b == b'/')
        .map(|p| p + 1)
        .unwrap_or(path.len());
    let seg = &path[1..seg_end];
    if seg.is_empty() || !is_slug(seg) {
        return SlugOutcome::NoSlug;
    }
    let slug = String::from_utf8_lossy(seg).into_owned();
    if RESERVED_SEGMENTS.contains(&slug.as_str()) {
        return SlugOutcome::NoSlug;
    }
    let mut stripped = raw[seg_end..].to_vec();
    if stripped.is_empty() || stripped[0] == b'?' {
        stripped.insert(0, b'/');
    }
    SlugOutcome::Slug { slug, stripped }
}

/// JSON:API error envelope `{"errors":[{status, code, title, detail}]}`.
pub fn error_body(status: u16, code: &str, title: &str, detail: &str) -> Bytes {
    Bytes::from(
        serde_json::json!({
            "errors": [{
                "status": status.to_string(),
                "code": code,
                "title": title,
                "detail": detail,
            }]
        })
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_slug_and_keeps_raw_bytes() {
        let raw = b"/acme/api/things?filter[name][eq]=a%20b&sort=a%2Cb&p=%2F";
        assert_eq!(
            extract_slug(raw),
            SlugOutcome::Slug {
                slug: "acme".into(),
                stripped: b"/api/things?filter[name][eq]=a%20b&sort=a%2Cb&p=%2F".to_vec()
            }
        );
    }

    #[test]
    fn encoded_slash_in_path_is_kept() {
        let raw = b"/acme/api/files/a%2Fb/c";
        let SlugOutcome::Slug { stripped, .. } = extract_slug(raw) else {
            panic!()
        };
        assert_eq!(stripped, b"/api/files/a%2Fb/c");
    }

    #[test]
    fn reserved_and_non_slug() {
        assert_eq!(extract_slug(b"/api/things"), SlugOutcome::NoSlug);
        assert_eq!(extract_slug(b"/ws/realtime"), SlugOutcome::NoSlug);
        assert_eq!(extract_slug(b"/robots.txt"), SlugOutcome::NoSlug);
        assert_eq!(extract_slug(b"/"), SlugOutcome::NoSlug);
        assert_eq!(extract_slug(b"/Acme/api"), SlugOutcome::NoSlug);
        assert_eq!(extract_slug(b"/ab/api"), SlugOutcome::NoSlug);
        assert_eq!(
            extract_slug(b"/acme?x=1"),
            SlugOutcome::Slug {
                slug: "acme".into(),
                stripped: b"/?x=1".to_vec()
            }
        );
    }
}
