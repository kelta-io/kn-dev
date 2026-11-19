//! Recovery codes (kn-dev spec p5/05 C5, C7): 10 characters of Crockford's base32 alphabet in
//! lower case (50 bits), shown as `xxxxx-xxxxx`, stored only as HMAC-SHA-256 under
//! `KN_IDENTITY_HASH_KEY` over the normalized code, and found by that hash.

use kn_config::Secret;

/// A code's length, normalized.
pub const LENGTH: usize = 10;

/// Crockford's base32 alphabet, lower case (no `i`, `l`, `o`, `u`).
const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// One fresh code, as shown (`xxxxx-xxxxx`). Each character takes 5 bits of a fresh random byte.
pub fn generate() -> Secret<String> {
    let bytes = crate::util::random_bytes::<LENGTH>();
    let mut code = String::with_capacity(LENGTH + 1);
    for (i, byte) in bytes.iter().enumerate() {
        if i == LENGTH / 2 {
            code.push('-');
        }
        code.push(char::from(ALPHABET[usize::from(byte & 0x1f)]));
    }
    Secret::new(code)
}

/// The normalized code (C7 step 3): trimmed, spaces and `-` removed, lower case, `i`/`l` read as
/// `1` and `o` as `0` (Crockford's rule); `None` unless that leaves 10 characters of the
/// alphabet.
pub fn normalize(input: &str) -> Option<String> {
    let mut out = String::with_capacity(LENGTH);
    for c in input.trim().chars() {
        let c = match c.to_ascii_lowercase() {
            ' ' | '-' => continue,
            'i' | 'l' => '1',
            'o' => '0',
            c => c,
        };
        if !c.is_ascii() || !ALPHABET.contains(&(c as u8)) {
            return None;
        }
        out.push(c);
        if out.len() > LENGTH {
            return None;
        }
    }
    (out.len() == LENGTH).then_some(out)
}

/// The stored form of a normalized code: HMAC-SHA-256 under `hash_key`.
pub fn hash(hash_key: &Secret<Vec<u8>>, normalized: &str) -> Secret<[u8; 32]> {
    Secret::new(crate::util::hmac_sha256(hash_key.expose(), normalized.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization() {
        assert_eq!(normalize("abcde-fghjk").as_deref(), Some("abcdefghjk"));
        assert_eq!(normalize("  ABCDE FGHJK ").as_deref(), Some("abcdefghjk"));
        assert_eq!(
            normalize("iLoOo-12345").as_deref(),
            Some("11000-12345".replace('-', "").as_str())
        );
        assert_eq!(normalize("abcde-fghj"), None, "nine characters");
        assert_eq!(normalize("abcde-fghjkm"), None, "eleven characters");
        assert_eq!(normalize("abcde-fghju"), None, "u is not in the alphabet");
        assert_eq!(normalize("abcdé-fghjk"), None);
        assert_eq!(normalize(""), None);
    }

    #[test]
    fn generated_codes_are_shown_grouped_and_normalize_to_themselves() {
        let code = generate();
        let shown = code.expose();
        assert_eq!(shown.len(), LENGTH + 1);
        assert_eq!(shown.as_bytes()[5], b'-');
        let normalized = normalize(shown).unwrap_or_default();
        assert_eq!(normalized, shown.replace('-', ""));
        assert_ne!(generate().expose(), shown);
    }

    #[test]
    fn the_hash_is_keyed() {
        let a = Secret::new(vec![1_u8; 32]);
        let b = Secret::new(vec![2_u8; 32]);
        assert_ne!(hash(&a, "abcdefghjk").expose(), hash(&b, "abcdefghjk").expose());
        assert_eq!(hash(&a, "abcdefghjk").expose(), hash(&a, "abcdefghjk").expose());
    }
}
