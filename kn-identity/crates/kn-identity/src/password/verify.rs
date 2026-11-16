//! Stored password hashes (spike g rows 3 to 6): `{argon2}` + an argon2id PHC string (what Kelta
//! Next writes; Spring's `Argon2PasswordEncoder` reads it), `{bcrypt}$2a|b|y$…` and bare
//! `$2a|b|y$…`. Any other `{id}` or an empty hash never matches, with the same work done.

use argon2::password_hash::{PasswordHasher as _, PasswordVerifier as _};
use argon2::{Algorithm, Argon2, Params, PasswordHash, Version};

use crate::settings::Argon2Params;

/// The prefix of the hashes Kelta Next writes.
pub const ARGON2_PREFIX: &str = "{argon2}";
/// The bcrypt cost of the dummy (today's cost).
pub const BCRYPT_COST: u32 = 10;
/// bcrypt reads at most this many bytes of a password (Spring's `matches` truncates too).
pub const BCRYPT_MAX_BYTES: usize = 72;

/// What a stored hash is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scheme<'a> {
    /// An argon2id PHC string (the `{argon2}` prefix removed).
    Argon2(&'a str),
    /// A bcrypt hash (any `{bcrypt}` prefix removed).
    Bcrypt(&'a str),
    /// Empty, another `{id}`, or not a hash: never matches.
    Never,
}

/// Reads a stored hash's scheme.
pub fn scheme(stored: &str) -> Scheme<'_> {
    if stored.is_empty() {
        return Scheme::Never;
    }
    if let Some(phc) = stored.strip_prefix(ARGON2_PREFIX) {
        return if phc.starts_with("$argon2id$") {
            Scheme::Argon2(phc)
        } else {
            Scheme::Never
        };
    }
    let bcrypt = stored.strip_prefix("{bcrypt}").unwrap_or(stored);
    if looks_like_bcrypt(bcrypt) {
        Scheme::Bcrypt(bcrypt)
    } else {
        Scheme::Never
    }
}

/// `\$2[aby]\$\d\d\$[./0-9A-Za-z]{53}`.
fn looks_like_bcrypt(hash: &str) -> bool {
    let b = hash.as_bytes();
    b.len() == 60
        && hash.starts_with("$2")
        && matches!(b[2], b'a' | b'b' | b'y')
        && b[3] == b'$'
        && b[4].is_ascii_digit()
        && b[5].is_ascii_digit()
        && b[6] == b'$'
        && b[7..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'.' || *c == b'/')
}

/// The argon2id hasher of `params`.
pub fn argon2(params: Argon2Params) -> Argon2<'static> {
    let params = Params::new(params.memory_kib, params.iterations, params.parallelism, None).unwrap_or_default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// One argon2id verification of `password` against a PHC string. A malformed string still
/// costs one computation, against `fallback` (a dummy of the current parameters).
pub fn argon2_verify(password: &[u8], phc: &str, fallback: &str) -> bool {
    let hasher = Argon2::default();
    match PasswordHash::new(phc) {
        Ok(parsed) => hasher.verify_password(password, &parsed).is_ok(),
        Err(_) => {
            let _ = hasher.verify_password(password, fallback);
            false
        }
    }
}

/// One bcrypt verification, truncating at 72 bytes.
pub fn bcrypt_verify(password: &[u8], hash: &str) -> bool {
    let end = password.len().min(BCRYPT_MAX_BYTES);
    bcrypt::verify(&password[..end], hash).unwrap_or(false)
}

/// A new `{argon2}` hash of `password` with `params` and a random salt.
pub fn argon2_hash(password: &[u8], params: Argon2Params) -> Option<String> {
    let salt = crate::util::random_bytes::<16>();
    argon2(params)
        .hash_password_with_salt(password, &salt)
        .ok()
        .map(|hash| format!("{ARGON2_PREFIX}{hash}"))
}

/// A bcrypt hash of cost [`BCRYPT_COST`] (the dummy; Kelta Next never stores one).
pub fn bcrypt_hash(password: &[u8]) -> Option<String> {
    let end = password.len().min(BCRYPT_MAX_BYTES);
    bcrypt::hash(&password[..end], BCRYPT_COST).ok()
}

/// The `m`, `t` and `p` of an argon2id PHC string, when it names them.
pub fn argon2_params_of(phc: &str) -> Option<Argon2Params> {
    let params = phc.split('$').find(|part| part.starts_with("m="))?;
    let mut out = Argon2Params::default();
    for pair in params.split(',') {
        let (name, value) = pair.split_once('=')?;
        let value: u32 = value.parse().ok()?;
        match name {
            "m" => out.memory_kib = value,
            "t" => out.iterations = value,
            "p" => out.parallelism = value,
            _ => {}
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn cheap() -> Argon2Params {
        Argon2Params {
            memory_kib: 8,
            iterations: 1,
            parallelism: 1,
        }
    }

    /// Spike g rows 3 to 6: `{bcrypt}` and bare bcrypt verify; an empty hash and other ids never
    /// match.
    #[test]
    fn spike_g_vectors() {
        let bare = bcrypt::hash("correct horse", 4).unwrap();
        assert!(matches!(scheme(&bare), Scheme::Bcrypt(_)));
        assert!(bcrypt_verify(b"correct horse", &bare));
        let prefixed = format!("{{bcrypt}}{bare}");
        let Scheme::Bcrypt(inner) = scheme(&prefixed) else {
            panic!("not bcrypt");
        };
        assert!(bcrypt_verify(b"correct horse", inner));
        assert!(!bcrypt_verify(b"wrong", inner));
        for refused in [
            "",
            "{noop}correct horse",
            "{pbkdf2}abc",
            "{scrypt}abc",
            "{sha256}abc",
            "{MD5}abc",
            "plain",
        ] {
            assert_eq!(scheme(refused), Scheme::Never, "{refused}");
        }
        let argon = argon2_hash(b"correct horse", cheap()).unwrap();
        let Scheme::Argon2(phc) = scheme(&argon) else {
            panic!("not argon2");
        };
        assert!(argon2_verify(b"correct horse", phc, phc));
        assert!(!argon2_verify(b"wrong", phc, phc));
        assert_eq!(argon2_params_of(phc), Some(cheap()));
    }

    #[test]
    fn bcrypt_truncates_at_72_bytes() {
        let long = "a".repeat(80);
        let hash = bcrypt::hash(&long[..72], 4).unwrap();
        assert!(bcrypt_verify(long.as_bytes(), &hash));
    }
}
