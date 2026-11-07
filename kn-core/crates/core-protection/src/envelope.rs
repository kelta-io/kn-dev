//! The `KF` envelope (spec p2/21, Annex A), one `bytea` column value:
//!
//! ```text
//! offset  size  field
//! 0       2     ASCII "KF"
//! 2       1     version = 1
//! 3       8     kid
//! 11      12    nonce
//! 23      n     ciphertext, n ≥ 0
//! 23+n    16    tag
//! ```
//!
//! The AAD binds the value to its tenant, collection, record, field, companion part, storage type,
//! codec version, envelope version and key id, so a copy into another slot does not open.

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::rand;
use kn_config::Secret;
use serde_json::Value;
use uuid::Uuid;

use crate::codec::{self, StorageTag};
use crate::keys::{FieldKeys, KeyId, TenantKey};
use crate::{OpenFailure, Plain, SealFailure};

const MAGIC: &[u8; 2] = b"KF";
const VERSION: u8 = 1;
const HEADER: usize = 23;
const TAG: usize = 16;
/// The shortest envelope: an empty ciphertext.
const MIN: usize = HEADER + TAG;
/// The longest envelope a read parses.
const MAX: usize = 16 * 1024 * 1024;
const KID_RANGE: std::ops::Range<usize> = 3..11;

/// Where a value lives. Every member comes from the transaction and the resolved definition,
/// never from the request (R18).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot<'a> {
    /// The tenant of the `TenantTx`.
    pub tenant: Uuid,
    /// The `collection` row.
    pub collection: Uuid,
    /// The record.
    pub record: Uuid,
    /// The `field` row; a companion's is its field's.
    pub field: Uuid,
    /// Empty, or a companion's suffix (at most 63 bytes).
    pub part: &'a str,
    /// The storage type of the value.
    pub storage: StorageTag,
}

impl Slot<'_> {
    fn aad(&self, kid: KeyId) -> Option<Vec<u8>> {
        let part = u8::try_from(self.part.len()).ok().filter(|len| *len <= 63)?;
        let mut aad = Vec::with_capacity(96 + self.part.len());
        aad.extend_from_slice(b"KN-FIELD\0");
        aad.push(VERSION);
        aad.extend_from_slice(&kid.0);
        for id in [self.tenant, self.collection, self.record, self.field] {
            aad.extend_from_slice(id.as_bytes());
        }
        aad.push(part);
        aad.extend_from_slice(self.part.as_bytes());
        aad.push(codec::VERSION);
        aad.push(self.storage as u8);
        Some(aad)
    }
}

fn cipher(key: &TenantKey) -> Option<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, key.expose()).ok().map(LessSafeKey::new)
}

/// The key id an envelope claims, if it is long enough to carry one. No key is involved: it is
/// what `kn protection status` reports.
pub fn claimed_kid(envelope: &[u8]) -> Option<KeyId> {
    envelope.get(KID_RANGE).and_then(|kid| kid.try_into().ok()).map(KeyId)
}

impl FieldKeys {
    /// `value` sealed for `slot` with the current key and a fresh CSPRNG nonce.
    pub fn seal(&self, slot: &Slot<'_>, value: &Value) -> Result<Vec<u8>, SealFailure> {
        let mut nonce = [0_u8; NONCE_LEN];
        rand::fill(&mut nonce).map_err(|_| SealFailure::Cipher)?;
        self.seal_with_nonce(slot, value, nonce)
    }

    fn seal_with_nonce(&self, slot: &Slot<'_>, value: &Value, nonce: [u8; NONCE_LEN]) -> Result<Vec<u8>, SealFailure> {
        let mut plaintext = codec::encode(slot.storage, value)?;
        if plaintext.len() > MAX - MIN {
            return Err(SealFailure::TooLarge);
        }
        let kid = self.current();
        let aad = slot.aad(kid).ok_or(SealFailure::Value)?;
        let key = self
            .sealing_key(slot.tenant)
            .as_ref()
            .and_then(cipher)
            .ok_or(SealFailure::Cipher)?;
        let tag = key
            .seal_in_place_separate_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut plaintext)
            .map_err(|_| SealFailure::Cipher)?;
        let mut envelope = Vec::with_capacity(MIN + plaintext.len());
        envelope.extend_from_slice(MAGIC);
        envelope.push(VERSION);
        envelope.extend_from_slice(&kid.0);
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&plaintext);
        envelope.extend_from_slice(tag.as_ref());
        Ok(envelope)
    }

    /// The value in `envelope`, which must have been sealed for `slot`. A `decimal`, `date` or
    /// `datetime` comes back as its text; the reader normalizes as for a plain field.
    pub fn open(&self, slot: &Slot<'_>, envelope: &[u8]) -> Result<Plain, OpenFailure> {
        if !(MIN..=MAX).contains(&envelope.len()) || !envelope.starts_with(MAGIC) || envelope[2] != VERSION {
            return Err(OpenFailure::Malformed);
        }
        let kid = claimed_kid(envelope).ok_or(OpenFailure::Malformed)?;
        if !self.knows(kid) {
            return Err(OpenFailure::UnknownKey);
        }
        let aad = slot.aad(kid).ok_or(OpenFailure::Malformed)?;
        let key = self
            .opening_key(kid, slot.tenant)
            .as_ref()
            .and_then(cipher)
            .ok_or(OpenFailure::Tag)?;
        let nonce = Nonce::try_assume_unique_for_key(&envelope[11..HEADER]).map_err(|_| OpenFailure::Malformed)?;
        let mut sealed = envelope[HEADER..].to_vec();
        let plaintext = key
            .open_in_place(nonce, Aad::from(aad), &mut sealed)
            .map_err(|_| OpenFailure::Tag)?;
        codec::decode(slot.storage, plaintext)
            .map(Secret::new)
            .ok_or(OpenFailure::Malformed)
    }

    /// `envelope` opened and sealed again at once under the current key, with a fresh nonce: the
    /// one other open site (R7). The plaintext never leaves this call.
    pub fn rewrap(&self, slot: &Slot<'_>, envelope: &[u8]) -> Result<Vec<u8>, RewrapFailure> {
        let value = self.open(slot, envelope).map_err(RewrapFailure::Open)?;
        self.seal(slot, value.expose()).map_err(RewrapFailure::Seal)
    }
}

/// Why a value was not re-sealed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RewrapFailure {
    /// The value did not open.
    #[error("{0}")]
    Open(OpenFailure),
    /// The value did not seal.
    #[error("{0}")]
    Seal(SealFailure),
}

#[cfg(test)]
mod tests;
