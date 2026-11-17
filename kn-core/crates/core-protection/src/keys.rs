//! The ring (spec p2/21, Annex A and C): the current key seals and opens, each previous key only
//! opens. `open` picks by key id, never by trial. A key id is an HKDF output of the master, so it
//! is safe to store, nothing assigns it, and it cannot be mislabelled.

use std::fmt;

use aws_lc_rs::hkdf;
use base64::Engine as _;
use kn_config::Secret;
use uuid::Uuid;

/// The most entries of `KELTA_ENCRYPTION_KEY_PREVIOUS`.
pub const MAX_PREVIOUS: usize = 4;

const TENANT_KEY_SALT: &[u8] = b"kn-core/field-protection/v1";
const TENANT_KEY_INFO: &[u8] = b"aes-256-gcm\0";
const KEY_ID_SALT: &[u8] = b"kn-core/field-protection/key-id/v1";
const KEY_ID_INFO: &[u8] = b"key-id";
/// kn-notify's unsubscribe token key (kn-dev spec p5/13 C7; spec p2/21 Annex A's domain table).
pub const UNSUBSCRIBE_SALT: &[u8] = b"kn-notify/unsubscribe/v1";
/// The info of [`UNSUBSCRIBE_SALT`]'s domain.
pub const UNSUBSCRIBE_INFO: &[u8] = b"token-key";

/// A key id: the first 8 bytes HKDF gives of a master. Shown as 16 hex digits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyId(pub [u8; 8]);

impl KeyId {
    /// The id `text` names: 16 lowercase hex digits.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 16 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        let mut id = [0_u8; 8];
        for (byte, pair) in id.iter_mut().zip(text.as_bytes().chunks(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        Some(Self(id))
    }

    /// The id of `master`.
    pub fn of(master: &[u8; 32]) -> Self {
        let mut id = [0_u8; 8];
        hkdf_into(master, KEY_ID_SALT, &[KEY_ID_INFO], &mut id);
        Self(id)
    }
}

impl fmt::Display for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyId({self})")
    }
}

struct Length(usize);

impl hkdf::KeyType for Length {
    fn len(&self) -> usize {
        self.0
    }
}

/// HKDF-SHA256 of `master` into `out`; `false` when it failed. HKDF fails only past 255 times the
/// hash length, and every length here is fixed at 8 or 32.
fn hkdf_into(master: &[u8; 32], salt: &[u8], info: &[&[u8]], out: &mut [u8]) -> bool {
    let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, salt);
    let prk = salt.extract(master);
    match prk.expand(info, Length(out.len())) {
        Ok(okm) => okm.fill(out).is_ok(),
        Err(_) => false,
    }
}

struct Entry {
    id: KeyId,
    master: Secret<[u8; 32]>,
}

/// One tenant's AES-256-GCM key.
pub(crate) type TenantKey = Secret<[u8; 32]>;

/// Why a ring cannot be built. It names a position, never a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyRingError {
    /// More than [`MAX_PREVIOUS`] previous keys.
    #[error("KELTA_ENCRYPTION_KEY_PREVIOUS holds more than {MAX_PREVIOUS} keys")]
    TooMany,
    /// A previous key equals the current key.
    #[error("KELTA_ENCRYPTION_KEY_PREVIOUS entry {0} equals KELTA_ENCRYPTION_KEY")]
    EqualsCurrent(usize),
    /// Two previous keys are one key.
    #[error("KELTA_ENCRYPTION_KEY_PREVIOUS entry {0} is a duplicate")]
    Duplicate(usize),
    /// A previous key is not Base64 of 32 bytes.
    #[error("KELTA_ENCRYPTION_KEY_PREVIOUS entry {0} is not Base64 of 32 bytes")]
    Malformed(usize),
}

/// A key as `KELTA_ENCRYPTION_KEY` spells it: Base64 of 32 bytes.
pub fn parse_key(text: &str) -> Option<[u8; 32]> {
    base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .ok()?
        .try_into()
        .ok()
}

/// The keys of `KELTA_ENCRYPTION_KEY_PREVIOUS`: comma-separated Base64 of 32 bytes each. A blank
/// value is none.
pub fn parse_previous(text: &str) -> Result<Vec<[u8; 32]>, KeyRingError> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    text.split(',')
        .enumerate()
        .map(|(index, entry)| parse_key(entry).ok_or(KeyRingError::Malformed(index + 1)))
        .collect()
}

/// The field keys of a process: built once at startup, handed to the pipeline and the engine.
pub struct FieldKeys {
    current: Entry,
    previous: Vec<Entry>,
}

impl fmt::Debug for FieldKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FieldKeys")
            .field("current", &self.current.id)
            .field("previous", &self.previous.iter().map(|e| e.id).collect::<Vec<_>>())
            .finish()
    }
}

impl FieldKeys {
    /// A ring of `current` and `previous` (Annex C): at most [`MAX_PREVIOUS`], no duplicate, no
    /// entry equal to the current key.
    pub fn new(current: [u8; 32], previous: Vec<[u8; 32]>) -> Result<Self, KeyRingError> {
        if previous.len() > MAX_PREVIOUS {
            return Err(KeyRingError::TooMany);
        }
        for (index, key) in previous.iter().enumerate() {
            if *key == current {
                return Err(KeyRingError::EqualsCurrent(index + 1));
            }
            if previous[..index].contains(key) {
                return Err(KeyRingError::Duplicate(index + 1));
            }
        }
        let entry = |master: [u8; 32]| Entry {
            id: KeyId::of(&master),
            master: Secret::new(master),
        };
        Ok(Self {
            current: entry(current),
            previous: previous.into_iter().map(entry).collect(),
        })
    }

    /// The key that seals.
    pub fn current(&self) -> KeyId {
        self.current.id
    }

    /// Whether this ring holds `id`.
    pub fn knows(&self, id: KeyId) -> bool {
        self.entry(id).is_some()
    }

    fn entry(&self, id: KeyId) -> Option<&Entry> {
        std::iter::once(&self.current)
            .chain(&self.previous)
            .find(|entry| entry.id == id)
    }

    /// A 32-byte key of another HKDF domain of the master `id` names (spec p3/05 C5: the vault's),
    /// `None` when the ring does not hold `id`. The master itself never leaves this module.
    pub(crate) fn domain_key(&self, id: KeyId, salt: &[u8], info: &[&[u8]]) -> Option<Secret<[u8; 32]>> {
        let entry = self.entry(id)?;
        let mut key = [0_u8; 32];
        hkdf_into(entry.master.expose(), salt, info, &mut key).then(|| Secret::new(key))
    }

    /// kn-notify's unsubscribe token key of the master `id` names (kn-dev spec p5/13 C7): HKDF
    /// with [`UNSUBSCRIBE_SALT`] and [`UNSUBSCRIBE_INFO`]; `None` when the ring does not hold `id`.
    /// The master never leaves this module; the token's own sealing is kn-notify's.
    pub fn unsubscribe_token_key(&self, id: KeyId) -> Option<Secret<[u8; 32]>> {
        self.domain_key(id, UNSUBSCRIBE_SALT, &[UNSUBSCRIBE_INFO])
    }

    /// The tenant key of the current master.
    pub(crate) fn sealing_key(&self, tenant: Uuid) -> Option<TenantKey> {
        tenant_key(self.current.master.expose(), tenant)
    }

    /// The tenant key of the master `id` names.
    pub(crate) fn opening_key(&self, id: KeyId, tenant: Uuid) -> Option<TenantKey> {
        self.entry(id)
            .and_then(|entry| tenant_key(entry.master.expose(), tenant))
    }
}

/// HKDF of a tenant's field key: per-tenant keys bound the random-nonce budget per tenant.
pub(crate) fn tenant_key(master: &[u8; 32], tenant: Uuid) -> Option<TenantKey> {
    let mut key = [0_u8; 32];
    hkdf_into(master, TENANT_KEY_SALT, &[TENANT_KEY_INFO, tenant.as_bytes()], &mut key).then(|| Secret::new(key))
}

#[cfg(test)]
mod tests;
