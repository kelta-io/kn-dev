//! The vault's AEAD (spec p3/05 C5, spec p10/18 R37): AES-256-GCM under the owner's `vault` DEK.
//! A tenant row's owner is the tenant, a platform row's the platform (the module signing keys,
//! the certificate keys and the audit signing key seal under the platform's `vault` DEK, R38).
//!
//! This module only runs the AEAD; the envelope bytes and the AAD are `core_vault::seal`'s. The
//! DEKs stay inside [`FieldKeys`]: a caller gets ciphertext, a DEK id and a nonce, or plaintext
//! bytes in a [`Secret`].

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::rand;
use kn_config::Secret;
use uuid::Uuid;

use crate::dek::{DekId, Owner, PURPOSE_VAULT};
use crate::field_keys::FieldKeys;
use crate::{OpenFailure, SealFailure};

/// The AEAD tag's length.
pub const TAG_LEN: usize = 16;

/// Whose secret a vault row holds: a tenant's (`credential_secret`) or the platform's
/// (`platform_credential_secret`). Each scope has its own DEK.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VaultScope {
    /// A tenant row: the tenant of the transaction.
    Tenant(Uuid),
    /// A platform row.
    Platform,
}

impl VaultScope {
    /// The scope byte of the AAD: `0` tenant, `1` platform.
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

    /// The owner of this scope's DEKs.
    pub fn owner(self) -> Owner {
        match self {
            Self::Tenant(tenant) => Owner::Tenant(tenant),
            Self::Platform => Owner::Platform,
        }
    }
}

/// A sealed vault value: the DEK that sealed it, the nonce, and the ciphertext with its tag.
pub struct VaultSealed {
    /// The DEK that sealed it.
    pub dek: DekId,
    /// The fresh nonce.
    pub nonce: [u8; NONCE_LEN],
    /// The ciphertext followed by the 16-byte tag.
    pub sealed: Vec<u8>,
}

impl FieldKeys {
    /// `plaintext` sealed under the scope's `ACTIVE` vault DEK and a fresh CSPRNG nonce. `aad`
    /// builds the additional data from the DEK id that seals, so the AAD always names it.
    pub fn vault_seal(
        &self,
        scope: VaultScope,
        aad: impl FnOnce(DekId) -> Vec<u8>,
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
        aad: impl FnOnce(DekId) -> Vec<u8>,
        plaintext: &[u8],
        nonce: [u8; NONCE_LEN],
    ) -> Result<VaultSealed, SealFailure> {
        self.vault_seal_nonce(scope, aad, plaintext, nonce)
    }

    fn vault_seal_nonce(
        &self,
        scope: VaultScope,
        aad: impl FnOnce(DekId) -> Vec<u8>,
        plaintext: &[u8],
        nonce: [u8; NONCE_LEN],
    ) -> Result<VaultSealed, SealFailure> {
        let dek = self.active_dek(scope.owner(), PURPOSE_VAULT)?;
        let key = cipher(dek.key.expose()).ok_or(SealFailure::Cipher)?;
        let mut sealed = plaintext.to_vec();
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad(dek.id)), &mut sealed)
            .map_err(|_| SealFailure::Cipher)?;
        Self::count_seal(&dek);
        Ok(VaultSealed {
            dek: dek.id,
            nonce,
            sealed,
        })
    }

    /// The plaintext of `sealed` (ciphertext and tag) under the DEK `dek` of `scope`. A DEK that
    /// is not held is [`OpenFailure::UnknownKey`] (or the reason it does not open); a wrong scope,
    /// AAD, nonce or byte is [`OpenFailure::Tag`].
    pub fn vault_open(
        &self,
        scope: VaultScope,
        dek: DekId,
        nonce: &[u8],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Secret<Vec<u8>>, OpenFailure> {
        self.vault_open_zeroizing(scope, dek, nonce, aad, sealed)
            .map(|plaintext| Secret::new(plaintext.expose().to_vec()))
    }

    /// [`Self::vault_open`] into a buffer that is zeroized, its whole capacity, when it is
    /// dropped: for a verify-only capability whose key must not outlive its comparison (spec
    /// p3/14 C5). The ciphertext copy the AEAD opens in place is that same buffer. It is a
    /// [`Secret`] (rule 5): no `Debug` that shows it, no `Serialize`.
    pub fn vault_open_zeroizing(
        &self,
        scope: VaultScope,
        dek: DekId,
        nonce: &[u8],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Secret<zeroize::Zeroizing<Vec<u8>>>, OpenFailure> {
        if sealed.len() < TAG_LEN {
            return Err(OpenFailure::Malformed);
        }
        let held = self.open_dek(scope.owner(), dek)?;
        let key = cipher(held.key.expose()).ok_or(OpenFailure::Tag)?;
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

pub(crate) fn cipher(key: &[u8; 32]) -> Option<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, key).ok().map(LessSafeKey::new)
}

#[cfg(test)]
mod tests;
