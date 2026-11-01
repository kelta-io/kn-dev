//! `EncryptionService` (runtime-core `io.kelta.crypto`): the `enc:v1:` envelope.
//!
//! `enc:v1:<base64(iv)>:<base64(ciphertext || tag)>`, AES-256-GCM, 12-byte IV, 128-bit tag, no
//! AAD, standard padded base64. One platform key, `KELTA_ENCRYPTION_KEY` = base64 of 32 bytes,
//! shared by kelta-worker and kelta-auth. There is no key id and no rotation: `v1` is the only
//! version ever written.
//!
//! Stored in: `credential.data_enc` (JSON of the secret fields), `credential_oauth_token.
//! access_token_enc` / `refresh_token_enc`, `oidc_provider.client_secret_enc`,
//! `connected_app.client_secret_enc`, `user_totp_secret.secret` (base32 text), tenant SMTP
//! settings and mailbox inbound secrets (both as `credential` rows).

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};

use crate::error::{CryptoError, Result};
use crate::java;

pub const PREFIX: &str = "enc:v1:";
const IV_LEN: usize = 12;

/// The platform key. Holds the cipher only; never `Debug`-prints key material.
pub struct EnvelopeKey {
    cipher: Aes256Gcm,
}

impl std::fmt::Debug for EnvelopeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EnvelopeKey(..)")
    }
}

impl EnvelopeKey {
    /// `new EncryptionService(base64Key)`: Java basic base64 (padding optional), exactly 32 bytes.
    pub fn from_base64(key_b64: &str) -> Result<Self> {
        if key_b64.trim().is_empty() {
            return Err(CryptoError::Key("encryption key is blank"));
        }
        let key = java::b64_decode(key_b64)?;
        if key.len() != 32 {
            return Err(CryptoError::Key("encryption key must be exactly 32 bytes"));
        }
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| CryptoError::Key("aes key"))?;
        Ok(Self { cipher })
    }

    /// `EncryptionService.decrypt`.
    pub fn decrypt(&self, stored: &str) -> Result<String> {
        let payload = stored
            .strip_prefix(PREFIX)
            .ok_or(CryptoError::Format("missing enc:v1: prefix"))?;
        let (iv_b64, ct_b64) = payload
            .split_once(':')
            .ok_or(CryptoError::Format("expected <iv>:<ciphertext>"))?;
        let iv = java::b64_decode(iv_b64)?;
        let ct = java::b64_decode(ct_b64)?;
        // Java's GCMParameterSpec would accept any IV length; the reference only ever writes 12.
        if iv.len() != IV_LEN {
            return Err(CryptoError::Unsupported(
                "GCM IV length other than 12 bytes",
            ));
        }
        let plain = self
            .cipher
            .decrypt(
                &Nonce::from(<[u8; IV_LEN]>::try_from(iv.as_slice()).expect("length checked")),
                ct.as_slice(),
            )
            .map_err(|_| CryptoError::Auth)?;
        Ok(java::utf8_lossy(&plain))
    }

    /// `EncryptionService.encrypt`: byte-compatible output (random IV).
    pub fn encrypt(&self, plaintext: &str) -> Result<String> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ct = self
            .cipher
            .encrypt(&nonce, plaintext.as_bytes())
            .map_err(|_| CryptoError::Auth)?;
        Ok(format!(
            "{PREFIX}{}:{}",
            java::b64_encode(&nonce),
            java::b64_encode(&ct)
        ))
    }
}

/// `EncryptionService.isEncrypted`.
pub fn is_encrypted(value: &str) -> bool {
    value.starts_with(PREFIX)
}
