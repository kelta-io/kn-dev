//! Java behaviours the formats depend on. Each one is a place where a "natural" Rust call would
//! reject or reorder something the reference accepts.

use std::cmp::Ordering;

use base64::Engine;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

use crate::error::{CryptoError, Result};

/// `java.util.Base64.getDecoder()`: padding optional, unused trailing bits ignored, no
/// whitespace. The `base64` crate's `STANDARD` engine rejects both unpadded input and
/// non-canonical trailing bits, so it must not be used to read Java-written values.
pub const BASIC: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// `java.util.Base64.getUrlDecoder()`: same leniency, URL-safe alphabet.
pub const URL: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// `Base64.getEncoder()` (padded).
pub const BASIC_ENCODE: GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// `Base64.getUrlEncoder().withoutPadding()`.
pub const URL_ENCODE: GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

pub fn b64_decode(s: &str) -> Result<Vec<u8>> {
    BASIC.decode(s).map_err(|_| CryptoError::Base64)
}

pub fn b64url_decode(s: &str) -> Result<Vec<u8>> {
    URL.decode(s).map_err(|_| CryptoError::Base64)
}

pub fn b64_encode(b: &[u8]) -> String {
    BASIC_ENCODE.encode(b)
}

pub fn b64url_encode(b: &[u8]) -> String {
    URL_ENCODE.encode(b)
}

/// `new String(bytes, UTF_8)`: malformed input becomes U+FFFD instead of failing.
pub fn utf8_lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// `String.compareTo`: lexicographic over UTF-16 code units, which differs from Rust's
/// code-point `str` order for characters above U+FFFF versus U+E000..U+FFFF.
pub fn utf16_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `String.split(regex)` for a literal one-char separator: trailing empty strings are dropped.
pub fn split_drop_trailing(s: &str, sep: char) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split(sep).collect();
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    if parts.is_empty() {
        // Java returns [""] for "" and [] only when every part was empty and s is non-empty.
        if s.is_empty() {
            return vec![""];
        }
    }
    parts
}

/// `"...".replaceAll("\\s", "")`: Java's `\s` is `[ \t\n\x0B\f\r]` (ASCII only).
pub fn strip_java_whitespace(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r'))
        .collect()
}

/// The PEM handling every reference parser uses: drop the given BEGIN/END lines, strip
/// whitespace, basic-base64 decode. No checksum, no label validation.
pub fn pem_body(pem: &str, labels: &[&str]) -> Result<Vec<u8>> {
    let mut text = pem.to_owned();
    for label in labels {
        text = text
            .replace(&format!("-----BEGIN {label}-----"), "")
            .replace(&format!("-----END {label}-----"), "");
    }
    b64_decode(&strip_java_whitespace(&text))
}

/// `URLDecoder.decode(s, UTF_8)`: `+` is a space, runs of `%XX` are collected and decoded as
/// UTF-8 (lossy), a malformed escape is an error.
pub fn url_decode(s: &str) -> Result<String> {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(' ');
                i += 1;
            }
            b'%' => {
                let mut buf = Vec::new();
                while i < bytes.len() && bytes[i] == b'%' {
                    if i + 2 >= bytes.len() {
                        return Err(CryptoError::Format("incomplete percent escape"));
                    }
                    let hi = (bytes[i + 1] as char).to_digit(16);
                    let lo = (bytes[i + 2] as char).to_digit(16);
                    match (hi, lo) {
                        (Some(h), Some(l)) => buf.push((h * 16 + l) as u8),
                        _ => return Err(CryptoError::Format("illegal hex in percent escape")),
                    }
                    i += 3;
                }
                out.push_str(&utf8_lossy(&buf));
            }
            _ => {
                // Safe: we only split at ASCII bytes, so this char boundary is valid.
                let ch_len = utf8_char_len(bytes[i]);
                out.push_str(&s[i..i + ch_len]);
                i += ch_len;
            }
        }
    }
    Ok(out)
}

fn utf8_char_len(first: u8) -> usize {
    match first {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

/// `String.trim()`: strips every char <= U+0020 at both ends (not Unicode whitespace).
pub fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// `Base64.getMimeDecoder()`: every char outside the base64 alphabet is skipped, padding
/// optional.
pub fn b64_mime_decode(s: &str) -> Result<Vec<u8>> {
    let filtered: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        .collect();
    b64_decode(&filtered)
}

/// Constant-time equality with `MessageDigest.isEqual` semantics (length mismatch = false).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_order_differs_from_code_point_order() {
        let ligature = "\u{FB01}";
        let emoji = "\u{1F600}";
        assert_eq!(ligature.cmp(emoji), Ordering::Less);
        assert_eq!(utf16_cmp(ligature, emoji), Ordering::Greater);
    }

    #[test]
    fn java_split_drops_trailing_empties() {
        assert_eq!(split_drop_trailing("a|b||", '|'), vec!["a", "b"]);
        assert_eq!(split_drop_trailing("a||b", '|'), vec!["a", "", "b"]);
    }

    #[test]
    fn url_decoder_matches_java() {
        assert_eq!(url_decode("hello+world%21").unwrap(), "hello world!");
        assert_eq!(url_decode("%C3%A9t%C3%A9").unwrap(), "\u{e9}t\u{e9}");
        assert!(url_decode("%G1").is_err());
        assert!(url_decode("abc%2").is_err());
    }

    #[test]
    fn basic_decoder_is_lenient_like_java() {
        assert_eq!(b64_decode("QQ==").unwrap(), b"A");
        assert_eq!(b64_decode("QQ").unwrap(), b"A");
        assert_eq!(b64_decode("QR").unwrap(), b"A");
        assert!(b64_decode("Q Q==").is_err());
    }
}
