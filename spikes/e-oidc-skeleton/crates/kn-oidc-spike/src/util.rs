//! Small helpers: randomness, hashing, base64url, time, form parsing.

use std::collections::HashMap;

use aws_lc_rs::digest;
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// 32 random bytes as unpadded base64url (43 characters, RFC 6749 A.11 / A.17 safe).
pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("system randomness is available");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok()
}

pub fn sha256(bytes: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA256, bytes).as_ref().to_vec()
}

/// Store key for a bearer value (code, refresh token): never keep the value itself.
pub fn token_key(token: &str) -> String {
    b64url(&sha256(token.as_bytes()))
}

/// RFC 7636 S256: `BASE64URL(SHA256(ASCII(code_verifier)))`.
pub fn pkce_s256(code_verifier: &str) -> String {
    b64url(&sha256(code_verifier.as_bytes()))
}

/// OIDC Core 3.1.3.6 `at_hash`: left half of SHA-256 over the access token's ASCII bytes.
pub fn at_hash(access_token: &str) -> String {
    let h = sha256(access_token.as_bytes());
    b64url(&h[..h.len() / 2])
}

/// RFC 7636 4.1: 43–128 characters from the unreserved set.
pub fn is_valid_pkce_value(value: &str) -> bool {
    (43..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// Unix seconds now.
pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// Unix milliseconds now (session auth time keeps sub-second precision for `max_age`).
pub fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

/// Parsed `application/x-www-form-urlencoded` parameters (query string or body).
///
/// OAuth parameters must not repeat (RFC 6749 3.1, 3.2), and a parameter sent without a value
/// is treated as omitted (OIDC Core 3.1.2.1).
#[derive(Debug, Default, Clone)]
pub struct Params {
    values: HashMap<String, String>,
    pub duplicates: Vec<String>,
}

impl Params {
    pub fn parse(input: &str) -> Self {
        let mut p = Params::default();
        for (k, v) in form_urlencoded::parse(input.as_bytes()) {
            if v.is_empty() {
                continue;
            }
            let k = k.into_owned();
            if p.values.contains_key(&k) {
                if !p.duplicates.contains(&k) {
                    p.duplicates.push(k);
                }
                continue;
            }
            p.values.insert(k, v.into_owned());
        }
        p
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    pub fn is_duplicate(&self, name: &str) -> bool {
        self.duplicates.iter().any(|d| d == name)
    }
}

/// Minimal HTML escaping for values placed in the login and error pages.
pub fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_rfc7636_appendix_b() {
        assert_eq!(
            pkce_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn at_hash_left_half_sha256() {
        // Expected value computed independently with Python hashlib + base64.
        assert_eq!(
            at_hash("jHkWEdUXMU1BwAsC4vtUsZwnNu2CVGa"),
            "MNE02-LdGZRA1c2zZ9intw"
        );
    }

    #[test]
    fn params_drop_empty_and_flag_duplicates() {
        let p = Params::parse("a=1&b=&a=2&c=x%20y");
        assert_eq!(p.get("a"), Some("1"));
        assert_eq!(p.get("b"), None);
        assert_eq!(p.get("c"), Some("x y"));
        assert!(p.is_duplicate("a"));
    }

    #[test]
    fn random_token_is_43_url_safe_chars() {
        let t = random_token();
        assert_eq!(t.len(), 43);
        assert!(is_valid_pkce_value(&t));
    }
}
