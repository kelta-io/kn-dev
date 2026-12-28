//! The seal of form documents (kn-dev spec p6/17 R31): AES-256-GCM under the tenant's DEK of
//! purpose `documents`, bound to tenant, table, row and part. The envelope is `KD`, version `1`,
//! the DEK id (16 bytes), the nonce (12) and the ciphertext with its tag, so the key id sits where
//! the `KF` envelope has it. Plaintext comes back only in a zeroized [`Secret`] buffer.

use aws_lc_rs::aead::{Aad, NONCE_LEN, Nonce};
use aws_lc_rs::rand;
use kn_config::Secret;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::dek::{DekId, Owner, PURPOSE_DOCUMENTS};
use crate::field_keys::FieldKeys;
use crate::vault::{TAG_LEN, cipher};
use crate::{OpenFailure, RewrapFailure, SealFailure};

/// The envelope's first bytes: `KD` and the version.
const MAGIC: [u8; 3] = *b"KD\x01";
/// The bytes before the ciphertext.
const HEADER: usize = MAGIC.len() + 16 + NONCE_LEN;

/// Where a sealed value sits. A value moved to another tenant, table, row or part does not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentSlot<'a> {
    /// The tenant.
    pub tenant: Uuid,
    /// The table.
    pub table: &'a str,
    /// The row's id.
    pub row: Uuid,
    /// The column.
    pub part: &'a str,
}

impl DocumentSlot<'_> {
    /// The additional data: the header's magic, the DEK and the slot, each text with its length.
    fn aad(&self, dek: DekId) -> Vec<u8> {
        let mut aad = MAGIC.to_vec();
        aad.extend_from_slice(&dek.bytes());
        aad.extend_from_slice(self.tenant.as_bytes());
        aad.extend_from_slice(self.row.as_bytes());
        for text in [self.table, self.part] {
            aad.extend_from_slice(&(text.len() as u64).to_be_bytes());
            aad.extend_from_slice(text.as_bytes());
        }
        aad
    }
}

/// The DEK a documents envelope names; `None` when it is no such envelope.
pub fn claimed_document_dek(envelope: &[u8]) -> Option<DekId> {
    (envelope.len() >= HEADER + TAG_LEN && envelope.starts_with(&MAGIC))
        .then(|| DekId::from_slice(&envelope[MAGIC.len()..MAGIC.len() + 16]))
        .flatten()
}

impl FieldKeys {
    /// `plaintext` sealed for `slot` under the tenant's active `documents` DEK and a fresh nonce.
    ///
    /// # Errors
    /// No usable key, or the cipher failed.
    pub fn document_seal(&self, slot: &DocumentSlot<'_>, plaintext: &[u8]) -> Result<Vec<u8>, SealFailure> {
        let dek = self.active_dek(Owner::Tenant(slot.tenant), PURPOSE_DOCUMENTS)?;
        let mut nonce = [0_u8; NONCE_LEN];
        rand::fill(&mut nonce).map_err(|_| SealFailure::Cipher)?;
        let key = cipher(dek.key.expose()).ok_or(SealFailure::Cipher)?;
        // The tag comes back apart, so the plaintext copy is the buffer that becomes ciphertext.
        let mut envelope = Vec::with_capacity(HEADER + plaintext.len() + TAG_LEN);
        envelope.extend_from_slice(&MAGIC);
        envelope.extend_from_slice(&dek.id.bytes());
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(plaintext);
        let tag = key
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(slot.aad(dek.id)),
                &mut envelope[HEADER..],
            )
            .map_err(|_| SealFailure::Cipher)?;
        envelope.extend_from_slice(tag.as_ref());
        Self::count_seal(&dek);
        Ok(envelope)
    }

    /// The plaintext of `envelope` at `slot`.
    ///
    /// # Errors
    /// Why it did not open: no such key, a revoked one, another slot or an altered byte.
    pub fn document_open(
        &self,
        slot: &DocumentSlot<'_>,
        envelope: &[u8],
    ) -> Result<Secret<Zeroizing<Vec<u8>>>, OpenFailure> {
        let id = claimed_document_dek(envelope).ok_or(OpenFailure::Malformed)?;
        let held = self.open_dek(Owner::Tenant(slot.tenant), id)?;
        let key = cipher(held.key.expose()).ok_or(OpenFailure::Tag)?;
        let nonce = Nonce::try_assume_unique_for_key(&envelope[MAGIC.len() + 16..HEADER])
            .map_err(|_| OpenFailure::Malformed)?;
        let mut buffer = Zeroizing::new(envelope[HEADER..].to_vec());
        let length = key
            .open_in_place(nonce, Aad::from(slot.aad(id)), &mut buffer)
            .map_err(|_| OpenFailure::Tag)?
            .len();
        buffer.truncate(length);
        Ok(Secret::new(buffer))
    }

    /// `envelope` sealed again under the active DEK.
    ///
    /// # Errors
    /// It does not open, or nothing seals.
    pub fn document_rewrap(&self, slot: &DocumentSlot<'_>, envelope: &[u8]) -> Result<Vec<u8>, RewrapFailure> {
        let opened = self.document_open(slot, envelope).map_err(RewrapFailure::Open)?;
        self.document_seal(slot, opened.expose()).map_err(RewrapFailure::Seal)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::dek::DekState;

    fn slot() -> DocumentSlot<'static> {
        DocumentSlot {
            tenant: Uuid::from_u128(1),
            table: "form_document",
            row: Uuid::from_u128(7),
            part: "answers",
        }
    }

    /// R31: a value opens only at its own tenant, table, row and part.
    #[test]
    fn a_documents_value_opens_only_in_its_slot() {
        let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
        let sealed = keys.document_seal(&slot(), b"078-05-1120").unwrap();
        assert!(!sealed.windows(11).any(|w| w == b"078-05-1120"));
        assert_eq!(
            keys.document_open(&slot(), &sealed).unwrap().expose().as_slice(),
            b"078-05-1120"
        );
        for other in [
            DocumentSlot {
                table: "form_review",
                ..slot()
            },
            DocumentSlot {
                row: Uuid::from_u128(8),
                ..slot()
            },
            DocumentSlot {
                part: "content",
                ..slot()
            },
            // The lengths keep a table's end and a part's start apart.
            DocumentSlot {
                table: "form_documenta",
                part: "nswers",
                ..slot()
            },
        ] {
            assert_eq!(
                keys.document_open(&other, &sealed).err(),
                Some(OpenFailure::Tag),
                "{other:?}"
            );
        }
        let tenant = DocumentSlot {
            tenant: Uuid::from_u128(2),
            ..slot()
        };
        assert!(keys.document_open(&tenant, &sealed).is_err());
        let mut altered = sealed.clone();
        *altered.last_mut().unwrap() ^= 1;
        assert_eq!(keys.document_open(&slot(), &altered).err(), Some(OpenFailure::Tag));
        assert_eq!(
            keys.document_open(&slot(), &sealed[..20]).err(),
            Some(OpenFailure::Malformed)
        );
        assert_eq!(keys.document_open(&slot(), b"KF").err(), Some(OpenFailure::Malformed));
    }

    /// R31: `documents` is a purpose of its own; a rotated key re-wraps, a revoked one says so.
    #[test]
    fn documents_have_their_own_key_and_rewrap() {
        let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
        let owner = Owner::Tenant(slot().tenant);
        let sealed = keys.document_seal(&slot(), b"value").unwrap();
        let first = claimed_document_dek(&sealed).unwrap();
        let memory = keys.memory().unwrap();
        assert!(
            memory
                .snapshot()
                .iter()
                .any(|row| row.id == first && row.purpose == PURPOSE_DOCUMENTS)
        );
        let second = memory.rotate(owner, PURPOSE_DOCUMENTS).unwrap();
        keys.cache().clear();
        let rewrapped = keys.document_rewrap(&slot(), &sealed).unwrap();
        assert_eq!(claimed_document_dek(&rewrapped), Some(second));
        assert_eq!(
            keys.document_open(&slot(), &rewrapped).unwrap().expose().as_slice(),
            b"value"
        );
        memory.set_state(second, DekState::Revoked);
        keys.cache().clear();
        assert_eq!(
            keys.document_open(&slot(), &rewrapped).err(),
            Some(OpenFailure::KeyRevoked)
        );
    }
}
