//! The vault's key domain (spec p3/05 C5): AES-256-GCM under a key HKDF derives from the ring's
//! master, salt `kn-core/vault/v1`, info `aes-256-gcm` ‖ `00` ‖ tenant UUID for a tenant row or
//! `aes-256-gcm` ‖ `01` for a platform row. The key id is spec p2/21's ([`KeyId::of`]), so one id
//! names one master everywhere.
//!
//! This module only derives the key and runs the AEAD; the envelope bytes and the AAD are
//! `core_vault::seal`'s. The masters stay inside [`FieldKeys`]: a caller gets ciphertext, a key id
//! and a nonce, or plaintext bytes in a [`Secret`].

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::rand;
use kn_config::Secret;
use uuid::Uuid;

use crate::keys::{FieldKeys, KeyId};
use crate::{OpenFailure, SealFailure};

const SALT: &[u8] = b"kn-core/vault/v1";
const INFO: &[u8] = b"aes-256-gcm";

/// The AEAD tag's length.
pub const TAG_LEN: usize = 16;

/// Whose secret a vault row holds: a tenant's (`credential_secret`) or the platform's
/// (`platform_credential_secret`). Each scope has its own key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VaultScope {
    /// A tenant row: the tenant of the transaction.
    Tenant(Uuid),
    /// A platform row.
    Platform,
}

impl VaultScope {
    /// The scope byte of the AAD and of the HKDF info: `0` tenant, `1` platform.
    pub fn code(self) -> u8 {
        match self {
            Self::Tenant(_) => 0,
            Self::Platform => 1,
        }
    }

    /// The tenant's UUID bytes, 16 zero bytes for the platform (the AAD's tenant member).
    pub fn tenant_bytes(self) -> [u8; 16] {
        match self {
            Self::Tenant(tenant) => *tenant.as_bytes(),
            Self::Platform => [0; 16],
        }
    }
}

/// A sealed vault value: the key id that sealed it, the nonce, and the ciphertext with its tag.
pub struct VaultSealed {
    /// The ring key that sealed it.
    pub kid: KeyId,
    /// The fresh nonce.
    pub nonce: [u8; NONCE_LEN],
    /// The ciphertext followed by the 16-byte tag.
    pub sealed: Vec<u8>,
}

impl FieldKeys {
    /// `plaintext` sealed with the current key's vault key of `scope` and a fresh CSPRNG nonce.
    /// `aad` builds the additional data from the key id that seals, so the AAD always names it.
    pub fn vault_seal(
        &self,
        scope: VaultScope,
        aad: impl FnOnce(KeyId) -> Vec<u8>,
        plaintext: &[u8],
    ) -> Result<VaultSealed, SealFailure> {
        let mut nonce = [0_u8; NONCE_LEN];
        rand::fill(&mut nonce).map_err(|_| SealFailure::Cipher)?;
        self.vault_seal_nonce(scope, aad, plaintext, nonce)
    }

    /// [`Self::vault_seal`] under a given nonce: the published vectors only. A nonce must never
    /// repeat under one key, so no production path may call it.
    #[cfg(any(test, feature = "testing"))]
    pub fn vault_seal_with_nonce(
        &self,
        scope: VaultScope,
        aad: impl FnOnce(KeyId) -> Vec<u8>,
        plaintext: &[u8],
        nonce: [u8; NONCE_LEN],
    ) -> Result<VaultSealed, SealFailure> {
        self.vault_seal_nonce(scope, aad, plaintext, nonce)
    }

    fn vault_seal_nonce(
        &self,
        scope: VaultScope,
        aad: impl FnOnce(KeyId) -> Vec<u8>,
        plaintext: &[u8],
        nonce: [u8; NONCE_LEN],
    ) -> Result<VaultSealed, SealFailure> {
        let kid = self.current();
        let key = vault_key(self, kid, scope).ok_or(SealFailure::Cipher)?;
        let mut sealed = plaintext.to_vec();
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad(kid)), &mut sealed)
            .map_err(|_| SealFailure::Cipher)?;
        Ok(VaultSealed { kid, nonce, sealed })
    }

    /// The plaintext of `sealed` (ciphertext and tag) under the vault key of `scope` and the
    /// master `kid` names. A key id outside the ring is [`OpenFailure::UnknownKey`]; a wrong scope,
    /// AAD, nonce or byte is [`OpenFailure::Tag`].
    pub fn vault_open(
        &self,
        scope: VaultScope,
        kid: KeyId,
        nonce: &[u8],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Secret<Vec<u8>>, OpenFailure> {
        self.vault_open_zeroizing(scope, kid, nonce, aad, sealed)
            .map(|plaintext| Secret::new(plaintext.expose().to_vec()))
    }

    /// [`Self::vault_open`] into a buffer that is zeroized, its whole capacity, when it is
    /// dropped: for a verify-only capability whose key must not outlive its comparison (spec
    /// p3/14 C5). The ciphertext copy the AEAD opens in place is that same buffer. It is a
    /// [`Secret`] (rule 5): no `Debug` that shows it, no `Serialize`.
    pub fn vault_open_zeroizing(
        &self,
        scope: VaultScope,
        kid: KeyId,
        nonce: &[u8],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Secret<zeroize::Zeroizing<Vec<u8>>>, OpenFailure> {
        if !self.knows(kid) {
            return Err(OpenFailure::UnknownKey);
        }
        if sealed.len() < TAG_LEN {
            return Err(OpenFailure::Malformed);
        }
        let key = vault_key(self, kid, scope).ok_or(OpenFailure::Tag)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| OpenFailure::Malformed)?;
        let mut buffer = zeroize::Zeroizing::new(sealed.to_vec());
        let length = key
            .open_in_place(nonce, Aad::from(aad), &mut buffer)
            .map_err(|_| OpenFailure::Tag)?
            .len();
        buffer.truncate(length);
        Ok(Secret::new(buffer))
    }
}

/// The derived key bytes of `scope` under the master `kid` names.
fn vault_key_bytes(keys: &FieldKeys, kid: KeyId, scope: VaultScope) -> Option<Secret<[u8; 32]>> {
    match scope {
        VaultScope::Tenant(tenant) => keys.domain_key(kid, SALT, &[INFO, &[0], tenant.as_bytes()]),
        VaultScope::Platform => keys.domain_key(kid, SALT, &[INFO, &[1]]),
    }
}

fn vault_key(keys: &FieldKeys, kid: KeyId, scope: VaultScope) -> Option<LessSafeKey> {
    let bytes = vault_key_bytes(keys, kid, scope)?;
    UnboundKey::new(&AES_256_GCM, bytes.expose()).ok().map(LessSafeKey::new)
}

#[cfg(test)]
mod tests;
