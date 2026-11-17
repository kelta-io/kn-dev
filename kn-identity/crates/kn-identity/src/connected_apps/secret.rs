//! Connected-app client secrets (kn-dev spec p5/08 C5, C8).
//!
//! A secret is `kcs_` and 43 base64url characters (32 random bytes from `aws-lc-rs`). kn-identity
//! stores only its verifier: the HMAC-SHA-256 under `KN_IDENTITY_HASH_KEY` (`hmac-sha256`), or,
//! for a secret Phase 7's importer brought over, its bcrypt hash (`bcrypt`), which the first good
//! check replaces with the HMAC (C8). The plaintext is a [`Secret`] from generation to the mint's
//! `201` answer, the one place that shows it.
//!
//! The check ([`check`]) reads the client's secret rows once and computes one HMAC, whether the
//! client is known or not, so the token endpoint's timing does not tell a valid `client_id` (C11
//! (1)). A bcrypt check runs only for a client that has a bcrypt row, on the hashing pool.

use kn_config::Secret;
use kn_db::TenantTx;
use uuid::Uuid;

use crate::store::sql::apps::{self, SCHEME_BCRYPT, SCHEME_HMAC, SecretRow};
use crate::util::{b64url, ct_eq, random_bytes};
use crate::web::Identity;

/// Every secret starts with this, so secret scanners find a leaked one (C5).
pub const SECRET_PREFIX: &str = "kcs_";

/// The length of a secret: the prefix and 43 base64url characters.
pub const SECRET_LEN: usize = 4 + 43;

/// The most secrets an app holds (C6).
pub const MAX_SECRETS: i16 = 2;

/// A new secret (rule 5: a [`Secret`]).
pub fn generate() -> Secret<String> {
    Secret::new(format!("{SECRET_PREFIX}{}", b64url(&random_bytes::<32>())))
}

/// The hint: a secret's last four characters.
pub fn hint(secret: &str) -> String {
    let start = secret.len().saturating_sub(4);
    secret.get(start..).unwrap_or_default().to_owned()
}

/// The verifier of `secret`: its HMAC-SHA-256 under the hash key.
pub fn verifier(key: &Secret<Vec<u8>>, secret: &str) -> Secret<[u8; 32]> {
    crate::oidc::token::secret_hash(key, secret)
}

/// A migrated row's bcrypt hash: `$2a$`, `$2b$` or `$2y$`, a `{bcrypt}` prefix stripped (the
/// importer strips it; a row that still holds it verifies the same).
pub fn bcrypt_hash_of(verifier: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(verifier).ok()?;
    let bare = text.strip_prefix("{bcrypt}").unwrap_or(text);
    ["$2a$", "$2b$", "$2y$"]
        .iter()
        .any(|p| bare.starts_with(p))
        .then(|| bare.to_owned())
}

/// The outcome of one client authentication against an app's secrets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    /// The secret matched a live row.
    Matched(Uuid),
    /// No live row matched; the reason for the audit and the `security` line.
    Refused(&'static str),
    /// The hashing pool's queue is full (C8): `503`.
    Busy,
}

/// Checks `presented` against `client_id`'s secrets in `tx` (C11 (1)). `known` is whether the
/// client resolved to an active confidential app: an unknown client reads its (absent) rows and
/// computes the HMAC too, then is refused. A good check stamps `last_used_at` (at most hourly)
/// and replaces a bcrypt verifier with the HMAC; the caller commits `tx`.
///
/// # Errors
///
/// A storage failure.
pub async fn check(
    state: &Identity,
    tx: &mut TenantTx<'_>,
    client_id: &str,
    presented: &Secret<String>,
    known: bool,
) -> Result<Checked, sqlx::Error> {
    let rows = apps::secrets_of_client(tx, client_id).await?;
    let presented_hmac = verifier(&state.hash_key, presented.expose());
    if !known {
        return Ok(Checked::Refused("unknown_client"));
    }
    let now = state.clock.now();
    let live = |row: &SecretRow| row.expires_at.is_none_or(|end| end > now);
    let mut expired = false;
    for row in rows.iter().filter(|r| r.scheme == SCHEME_HMAC) {
        if ct_eq(row.verifier.expose(), presented_hmac.expose()) {
            if !live(row) {
                expired = true;
                continue;
            }
            crate::metrics::connected_app_secret_check(SCHEME_HMAC, "ok");
            apps::stamp_used(tx, row.id).await?;
            return Ok(Checked::Matched(row.id));
        }
    }
    let queue = state.settings.platform().hash_queue();
    for row in rows.iter().filter(|r| r.scheme == SCHEME_BCRYPT && live(r)) {
        let Some(hash) = bcrypt_hash_of(row.verifier.expose()) else {
            continue;
        };
        let matched = match state
            .hasher
            .bcrypt_check(Secret::new(presented.expose().clone()), Secret::new(hash), queue)
            .await
        {
            Ok(matched) => matched,
            Err(_) => {
                crate::metrics::connected_app_secret_check(SCHEME_BCRYPT, "busy");
                return Ok(Checked::Busy);
            }
        };
        if matched {
            crate::metrics::connected_app_secret_check(SCHEME_BCRYPT, "ok");
            if apps::rehash_secret(tx, row.id, &presented_hmac).await? {
                tracing::info!(
                    target: "security",
                    action = "connected_app.secret_rehashed",
                    tenant_id = %tx.tenant().as_uuid(),
                    client_id,
                    secret_id = %row.id,
                    "a migrated bcrypt secret now has its HMAC verifier"
                );
            }
            apps::stamp_used(tx, row.id).await?;
            return Ok(Checked::Matched(row.id));
        }
        crate::metrics::connected_app_secret_check(SCHEME_BCRYPT, "mismatch");
    }
    crate::metrics::connected_app_secret_check(SCHEME_HMAC, if expired { "expired" } else { "mismatch" });
    Ok(Checked::Refused(if expired {
        "secret_expired"
    } else {
        "secret_mismatch"
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn format_and_hint() {
        let one = generate();
        let two = generate();
        assert_ne!(one.expose(), two.expose());
        for secret in [&one, &two] {
            let text = secret.expose();
            assert_eq!(text.len(), SECRET_LEN);
            assert!(text.starts_with(SECRET_PREFIX));
            assert!(
                text[4..]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            );
            assert_eq!(hint(text), text[text.len() - 4..]);
        }
        assert!(!format!("{one:?}").contains(one.expose().as_str()), "Debug redacts");
    }

    /// C5: the HMAC under the hash key, compared in constant time.
    #[test]
    fn hmac_is_constant_time_compare() {
        let key = Secret::new(vec![3_u8; 32]);
        let secret = generate();
        let stored = verifier(&key, secret.expose());
        assert_eq!(
            stored.expose(),
            &crate::util::hmac_sha256(&[3_u8; 32], secret.expose().as_bytes())
        );
        assert!(ct_eq(stored.expose(), verifier(&key, secret.expose()).expose()));
        assert!(!ct_eq(stored.expose(), verifier(&key, "kcs_other").expose()));
        let rotated = Secret::new(vec![4_u8; 32]);
        assert_ne!(
            stored.expose(),
            verifier(&rotated, secret.expose()).expose(),
            "rotating KN_IDENTITY_HASH_KEY invalidates every app secret"
        );
    }

    #[test]
    fn braced_and_bare_bcrypt_prefixes() {
        let bare = "$2b$04$abcdefghijklmnopqrstuuJ0lB0sF0u5xO8p6cVbqv7u7n9w8a1aq";
        assert_eq!(bcrypt_hash_of(bare.as_bytes()).as_deref(), Some(bare));
        assert_eq!(
            bcrypt_hash_of(format!("{{bcrypt}}{bare}").as_bytes()).as_deref(),
            Some(bare)
        );
        for prefix in ["$2a$", "$2y$"] {
            let other = bare.replacen("$2b$", prefix, 1);
            assert!(bcrypt_hash_of(other.as_bytes()).is_some());
        }
        assert!(bcrypt_hash_of(b"{argon2}$argon2id$v=19").is_none());
        assert!(bcrypt_hash_of(&[0xff, 0x00]).is_none());
    }
}
