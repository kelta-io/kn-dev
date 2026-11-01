//! `Secret<T>`: a value that can be loaded but never serialized or logged (CLAUDE.md rule 5).

use std::fmt;

use serde::{Deserialize, Deserializer};

/// A server-only value. It has a `Deserialize` impl (so it can be loaded from the seed file) and
/// deliberately no `Serialize` impl, so it cannot reach a response body or a log line.
pub struct Secret<T>(T);

impl<T> Secret<T> {
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// Read the value. Every call site is a place a secret is used; keep them few.
    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Secret<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Secret)
    }
}

/// Constant-time equality for secrets presented by a caller. Both sides are hashed first, so
/// the comparison runs over 32 bytes whatever the input lengths are.
pub fn ct_eq(presented: &[u8], expected: &[u8]) -> bool {
    let a = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, presented);
    let b = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, expected);
    a.as_ref()
        .iter()
        .zip(b.as_ref())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_is_redacted() {
        let s = Secret::new("hunter2".to_string());
        assert_eq!(format!("{s:?}"), "Secret(***)");
    }

    #[test]
    fn ct_eq_matches_only_equal_values() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"abcd"));
        assert!(!ct_eq(b"", b"a"));
    }
}
