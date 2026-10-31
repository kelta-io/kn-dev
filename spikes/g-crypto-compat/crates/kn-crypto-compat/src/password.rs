//! Password and client-secret hashes: kelta-auth's `DelegatingPasswordEncoder`
//! (`AuthorizationServerConfig.passwordEncoder()`) with BCrypt as the default for un-prefixed
//! hashes.
//!
//! What today's code writes:
//! - `{bcrypt}$2a$10$…` — `DelegatingPasswordEncoder.encode`: `user_credential.password_hash`,
//!   `password_history.password_hash`, `user_recovery_code.code_hash`,
//!   `oauth2_registered_client.client_secret`, sandbox admins.
//! - bare `$2a$10$…` — `new BCryptPasswordEncoder()`: `connected_app.client_secret_hash` (auth
//!   prepends `{bcrypt}` before matching), the seeded baseline admin hash.
//! - `""` — an unusable credential (invite-only users, V204): never matches.
//!
//! Policy here: accept `{bcrypt}`, bare bcrypt (`$2a$`/`$2b$`/`$2y$`) and `{argon2}` (PHC) —
//! the latter so Kelta Next can write argon2id while still reading every legacy row. Every
//! other `{id}` Spring would accept (`{noop}`, `{pbkdf2}`, `{scrypt}`, `{sha256}`, `{MD5}`, …)
//! is refused: Kelta never wrote one, and the migrator asserts none exist.

use argon2::{Argon2, PasswordVerifier};

/// Outcome of a stored-hash check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Match,
    NoMatch,
    /// A `{id}` Spring knows but this implementation refuses on purpose.
    RefusedScheme,
}

impl Verdict {
    pub fn matched(self) -> bool {
        self == Verdict::Match
    }
}

/// Matches `password` against a stored value the way kelta-auth does, for every scheme Kelta
/// has written (plus argon2 for new hashes).
pub fn verify(password: &str, stored: &str) -> Verdict {
    if stored.is_empty() {
        return Verdict::NoMatch;
    }
    match split_id(stored) {
        Some(("bcrypt", hash)) => bcrypt_match(password, hash),
        Some(("argon2", phc)) => {
            if Argon2::default()
                .verify_password(password.as_bytes(), phc)
                .is_ok()
            {
                Verdict::Match
            } else {
                Verdict::NoMatch
            }
        }
        Some((id, _)) if SPRING_IDS.contains(&id) => Verdict::RefusedScheme,
        // Unknown id: Spring falls back to BCrypt on the whole string, which never matches.
        Some(_) => Verdict::NoMatch,
        None => bcrypt_match(password, stored),
    }
}

/// The ids `PasswordEncoderFactories.createDelegatingPasswordEncoder()` registers besides
/// bcrypt/argon2.
const SPRING_IDS: &[&str] = &[
    "ldap",
    "MD4",
    "MD5",
    "noop",
    "pbkdf2",
    "pbkdf2@SpringSecurity_v5_8",
    "scrypt",
    "scrypt@SpringSecurity_v5_8",
    "SHA-1",
    "SHA-256",
    "sha256",
    "argon2@SpringSecurity_v5_8",
];

/// `DelegatingPasswordEncoder.extractId`: `{id}` must open the string and close before the end.
fn split_id(stored: &str) -> Option<(&str, &str)> {
    let rest = stored.strip_prefix('{')?;
    let end = rest.find('}')?;
    Some((&rest[..end], &rest[end + 1..]))
}

/// `BCryptPasswordEncoder.matches`: the hash must match `\$2(a|y|b)?\$\d\d\$[./0-9A-Za-z]{53}`;
/// a password longer than 72 bytes is truncated (Spring 7 refuses to *encode* one but still
/// matches by truncation, and so does `bcrypt::verify`).
fn bcrypt_match(password: &str, hash: &str) -> Verdict {
    if !looks_like_bcrypt(hash) {
        return Verdict::NoMatch;
    }
    match bcrypt::verify(password, hash) {
        Ok(true) => Verdict::Match,
        _ => Verdict::NoMatch,
    }
}

fn looks_like_bcrypt(hash: &str) -> bool {
    let b = hash.as_bytes();
    if b.len() != 60 || !hash.starts_with("$2") {
        return false;
    }
    let (minor, rest) = match b[2] {
        b'a' | b'b' | b'y' => (true, &hash[3..]),
        _ => (false, &hash[2..]),
    };
    // The minor-less "$2$" form passes Spring's regex but is never written; bcrypt::verify
    // does not read it, so it is reported as a non-match.
    if !minor {
        return false;
    }
    let rb = rest.as_bytes();
    rb.len() == 57
        && rb[0] == b'$'
        && rb[1].is_ascii_digit()
        && rb[2].is_ascii_digit()
        && rb[3] == b'$'
        && rb[4..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'.' || *c == b'/')
}

/// TotpService.verifyRecoveryCode normalises the presented code before matching.
pub fn normalize_recovery_code(presented: &str) -> String {
    presented.trim().to_lowercase()
}
