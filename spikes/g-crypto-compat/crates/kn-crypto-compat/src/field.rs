//! `FieldEncryptionService` (runtime-core): the per-tenant format the `ENCRYPTED` field type was
//! designed for. Dormant: `KeltaRuntimeAutoConfiguration` passes `null` for it, so no row holds
//! this today. Kept so the format is known if a deployment ever wired it.
//!
//! BYTEA `iv(12) || AES-256-GCM ciphertext || tag`, key = HMAC-SHA256(master, tenantId UTF-8),
//! master = base64 `kelta.encryption.master-key` of any length (HMAC accepts it).

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::error::{CryptoError, Result};
use crate::java;

pub struct FieldMasterKey(Vec<u8>);

fn nonce12(iv: &[u8]) -> Result<Nonce<aes_gcm::aead::consts::U12>> {
    let arr: [u8; 12] = iv
        .try_into()
        .map_err(|_| CryptoError::Format("IV must be 12 bytes"))?;
    Ok(Nonce::from(arr))
}

impl FieldMasterKey {
    pub fn from_base64(master_b64: &str) -> Result<Self> {
        Ok(Self(java::b64_decode(master_b64)?))
    }

    fn tenant_cipher(&self, tenant_id: &str) -> Result<Aes256Gcm> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(&self.0).map_err(|_| CryptoError::Key("hmac"))?;
        mac.update(tenant_id.as_bytes());
        let derived = mac.finalize().into_bytes();
        Aes256Gcm::new_from_slice(&derived).map_err(|_| CryptoError::Key("aes"))
    }

    pub fn decrypt(&self, blob: &[u8], tenant_id: &str) -> Result<String> {
        if blob.len() < 12 + 16 {
            return Err(CryptoError::Format("blob shorter than iv + tag"));
        }
        let (iv, ct) = blob.split_at(12);
        let plain = self
            .tenant_cipher(tenant_id)?
            .decrypt(&nonce12(iv)?, ct)
            .map_err(|_| CryptoError::Auth)?;
        Ok(java::utf8_lossy(&plain))
    }

    pub fn encrypt(&self, plaintext: &str, tenant_id: &str) -> Result<Vec<u8>> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let mut out = nonce.to_vec();
        out.extend(
            self.tenant_cipher(tenant_id)?
                .encrypt(&nonce, plaintext.as_bytes())
                .map_err(|_| CryptoError::Auth)?,
        );
        Ok(out)
    }
}
