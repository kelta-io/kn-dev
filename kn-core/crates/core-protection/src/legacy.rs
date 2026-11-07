//! The two legacy readers (spec p2/21 §4). Each has its exact original semantics and its caller
//! names the one key it uses: there is no trial across keys, and neither reader falls back to the
//! other. These formats are inputs to a migration: no record read reaches this module, and a
//! record column never holds them. Neither carries the binding of [`crate::envelope`].

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::hmac;
use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use kn_config::Secret;

/// The raw decoded bytes of the reference's key, carried byte for byte. Its use is decrypt-only.
pub struct RawKey(Secret<[u8; 32]>);

impl std::fmt::Debug for RawKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RawKey(<redacted>)")
    }
}

impl RawKey {
    /// The key `bytes`.
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(Secret::new(bytes))
    }
}

/// A value did not open. It says nothing else: no key, no plaintext, no position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a legacy value did not open")]
pub struct Refused;

/// Java's `Base64.getDecoder()`: the standard alphabet, padding optional.
const JAVA: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

fn open(key: &[u8], iv: &[u8], sealed: &mut [u8]) -> Result<Vec<u8>, Refused> {
    let iv: [u8; NONCE_LEN] = iv.try_into().map_err(|_| Refused)?;
    let key = UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| Refused)?;
    key.open_in_place(Nonce::assume_unique_for_key(iv), Aad::empty(), sealed)
        .map(|plaintext| plaintext.to_vec())
        .map_err(|_| Refused)
}

/// `enc:v1:<b64 iv>:<b64 ciphertext‖tag>`: AES-256-GCM, 12-byte IV, no AAD.
pub fn open_enc_v1(key: &RawKey, stored: &str) -> Result<Secret<String>, Refused> {
    let mut parts = stored.strip_prefix("enc:v1:").ok_or(Refused)?.split(':');
    let (Some(iv), Some(sealed), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Refused);
    };
    let iv = JAVA.decode(iv).map_err(|_| Refused)?;
    let mut sealed = JAVA.decode(sealed).map_err(|_| Refused)?;
    let plaintext = open(key.0.expose(), &iv, &mut sealed)?;
    String::from_utf8(plaintext).map(Secret::new).map_err(|_| Refused)
}

/// `iv(12)‖ciphertext‖tag`, keyed by HMAC-SHA256(`master`, `tenant`), `tenant` the **original**
/// identifier, never a renamed slug.
pub fn open_tenant_field(master: &[u8], tenant: &str, blob: &[u8]) -> Result<Secret<Vec<u8>>, Refused> {
    let (iv, sealed) = blob.split_at_checked(NONCE_LEN).ok_or(Refused)?;
    let key = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, master), tenant.as_bytes());
    let mut sealed = sealed.to_vec();
    open(key.as_ref(), iv, &mut sealed).map(Secret::new)
}

#[cfg(test)]
mod tests;
