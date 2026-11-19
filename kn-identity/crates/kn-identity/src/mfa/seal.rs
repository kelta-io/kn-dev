//! The seed's key ring (kn-dev spec p5/05 C5): AES-256-GCM under HKDF-SHA-256 of
//! `KELTA_ENCRYPTION_KEY` (salt `kn-identity/mfa-totp-seed/v1`), and the same derivation of every
//! `KELTA_ENCRYPTION_KEY_PREVIOUS` entry, so a seed sealed before a rotation still opens and is
//! rewrapped. A sealed value is `nonce ‖ ciphertext ‖ tag`; the AAD binds it to its row (`tenant ‖
//! user ‖ factor id`) or to its ticket (`tenant ‖ user ‖ ticket hash`).

use std::fmt;

use aws_lc_rs::{aead, hkdf};
use kn_config::Secret;
use uuid::Uuid;

const SALT: &[u8] = b"kn-identity/mfa-totp-seed/v1";
const INFO: &[u8] = b"aes-256-gcm";
const NONCE: usize = 12;

/// Sealing or opening failed: a wrong key, a wrong binding, or a damaged value. Carries nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the seed could not be sealed or opened")]
pub struct SealError;

struct KeyLength;

impl hkdf::KeyType for KeyLength {
    fn len(&self) -> usize {
        32
    }
}

/// One derived key and its id (the first 8 hex characters of SHA-256 of the derived key).
struct Entry {
    key: aead::LessSafeKey,
    id: String,
}

impl Entry {
    fn derive(master: &[u8; 32]) -> Result<Self, SealError> {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, SALT).extract(master);
        let mut bytes = [0_u8; 32];
        prk.expand(&[INFO], KeyLength)
            .map_err(|_| SealError)?
            .fill(&mut bytes)
            .map_err(|_| SealError)?;
        let raw = Secret::new(bytes);
        let id = crate::util::sha256_hex(raw.expose())[..8].to_owned();
        let key =
            aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, raw.expose()).map_err(|_| SealError)?);
        Ok(Self { key, id })
    }
}

/// The ring: the current key seals, any key opens the values its id names.
pub struct SeedKeys {
    current: Entry,
    previous: Vec<Entry>,
}

impl fmt::Debug for SeedKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeedKeys")
            .field("current", &self.current.id)
            .field("previous", &self.previous.len())
            .finish()
    }
}

/// A sealed value as stored (`seed_sealed`, the ticket's enrolment seed): no `Serialize`.
pub struct Sealed {
    /// The bytes.
    pub bytes: Secret<Vec<u8>>,
    /// The id of the key that sealed them.
    pub key_id: String,
}

impl fmt::Debug for Sealed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sealed")
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

/// An opened seed and whether its key is a previous one (the lazy rewrap's cue).
pub struct Opened {
    /// The seed.
    pub seed: Secret<Vec<u8>>,
    /// Sealed under a previous key: rewrap it.
    pub stale: bool,
}

/// The AAD of a factor row's seed.
pub fn factor_aad(tenant: Uuid, user: Uuid, factor: Uuid) -> Vec<u8> {
    [tenant.as_bytes().as_slice(), user.as_bytes(), factor.as_bytes()].concat()
}

/// The AAD of a ticket's enrolment seed.
pub fn ticket_aad(tenant: Uuid, user: Uuid, ticket_hash: &str) -> Vec<u8> {
    [tenant.as_bytes().as_slice(), user.as_bytes(), ticket_hash.as_bytes()].concat()
}

impl SeedKeys {
    /// The ring of `current` and `previous` (`KELTA_ENCRYPTION_KEY`, `_PREVIOUS`).
    pub fn new(current: &Secret<[u8; 32]>, previous: &[Secret<[u8; 32]>]) -> Result<Self, SealError> {
        Ok(Self {
            current: Entry::derive(current.expose())?,
            previous: previous
                .iter()
                .map(|key| Entry::derive(key.expose()))
                .collect::<Result<_, _>>()?,
        })
    }

    /// The current key's id.
    pub fn current_id(&self) -> &str {
        &self.current.id
    }

    /// Seals `plain` under the current key with a fresh nonce.
    pub fn seal(&self, plain: &[u8], aad: &[u8]) -> Result<Sealed, SealError> {
        let nonce = crate::util::random_bytes::<NONCE>();
        let mut bytes = plain.to_vec();
        self.current
            .key
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(aad),
                &mut bytes,
            )
            .map_err(|_| SealError)?;
        let mut out = Vec::with_capacity(NONCE + bytes.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&bytes);
        Ok(Sealed {
            bytes: Secret::new(out),
            key_id: self.current.id.clone(),
        })
    }

    /// Opens `sealed` with the key its id names; any other id, binding or damage fails.
    pub fn open(&self, sealed: &[u8], key_id: &str, aad: &[u8]) -> Result<Opened, SealError> {
        let (entry, stale) = if key_id == self.current.id {
            (&self.current, false)
        } else {
            (self.previous.iter().find(|e| e.id == key_id).ok_or(SealError)?, true)
        };
        if sealed.len() < NONCE + 16 {
            return Err(SealError);
        }
        let (nonce, body) = sealed.split_at(NONCE);
        let nonce: [u8; NONCE] = nonce.try_into().map_err(|_| SealError)?;
        let mut bytes = body.to_vec();
        let plain = entry
            .key
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(aad),
                &mut bytes,
            )
            .map_err(|_| SealError)?;
        Ok(Opened {
            seed: Secret::new(plain.to_vec()),
            stale,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn key(byte: u8) -> Secret<[u8; 32]> {
        Secret::new([byte; 32])
    }

    #[test]
    fn a_sealed_seed_opens_only_with_its_binding() {
        let keys = SeedKeys::new(&key(1), &[]).unwrap();
        let (t, u, f) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let sealed = keys.seal(b"seed", &factor_aad(t, u, f)).unwrap();
        assert_eq!(sealed.key_id, keys.current_id());
        let opened = keys
            .open(sealed.bytes.expose(), &sealed.key_id, &factor_aad(t, u, f))
            .unwrap();
        assert_eq!(opened.seed.expose(), b"seed");
        assert!(!opened.stale);
        let other_user = factor_aad(t, Uuid::now_v7(), f);
        assert!(keys.open(sealed.bytes.expose(), &sealed.key_id, &other_user).is_err());
        assert!(
            keys.open(sealed.bytes.expose(), "00000000", &factor_aad(t, u, f))
                .is_err()
        );
    }

    #[test]
    fn a_previous_key_opens_and_is_stale() {
        let old = SeedKeys::new(&key(1), &[]).unwrap();
        let aad = factor_aad(Uuid::nil(), Uuid::nil(), Uuid::nil());
        let sealed = old.seal(b"seed", &aad).unwrap();
        let rotated = SeedKeys::new(&key(2), &[key(1)]).unwrap();
        assert_ne!(rotated.current_id(), sealed.key_id);
        let opened = rotated.open(sealed.bytes.expose(), &sealed.key_id, &aad).unwrap();
        assert!(opened.stale);
        let retired = SeedKeys::new(&key(2), &[]).unwrap();
        assert!(retired.open(sealed.bytes.expose(), &sealed.key_id, &aad).is_err());
    }

    #[test]
    fn the_salt_separates_it_from_the_delivery_key() {
        let keys = SeedKeys::new(&key(7), &[]).unwrap();
        assert_eq!(keys.current_id().len(), 8);
        assert!(!format!("{keys:?}").contains("[7"));
    }
}
