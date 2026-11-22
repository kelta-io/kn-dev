//! The request headers a credential, an operation, a step or the run state may never set
//! (kn-dev spec p6/10 C5): the one list core-metadata's `apis` checks on save, kn-core's api
//! tool checks at call time, and the `api-key` type checks on its header `name` (C6).

/// C5's deny list, lower case, compared case-insensitively.
pub const DENIED_HEADERS: [&str; 16] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "host",
    "content-length",
    "content-type",
    "content-encoding",
    "accept-encoding",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "upgrade",
    "idempotency-key",
    "forwarded",
];

/// C5's denied header prefixes, lower case, compared case-insensitively.
pub const DENIED_HEADER_PREFIXES: [&str; 3] = ["proxy-", "sec-", "x-forwarded-"];

/// Whether header `name` is on C5's deny list.
pub fn header_denied(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    DENIED_HEADERS.contains(&lower.as_str()) || DENIED_HEADER_PREFIXES.iter().any(|p| lower.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_case_insensitive() {
        for name in [
            "Authorization",
            "COOKIE",
            "Forwarded",
            "Proxy-Foo",
            "sec-fetch-mode",
            "X-Forwarded-For",
            "TE",
        ] {
            assert!(header_denied(name), "{name}");
        }
        for name in ["X-Api-Key", "Accept", "X-Request-Id", "Secret"] {
            assert!(!header_denied(name), "{name}");
        }
    }
}
