//! The vault envelope (spec p3/05 C5), one `bytea` value of `credential_secret` or
//! `platform_credential_secret`:
//!
//! ```text
//! offset  size  field
//! 0       2     ASCII "KV"
//! 2       1     version = 2 (spec p10/18 R7)
//! 3       16    DEK id
//! 19      12    nonce
//! 31      n     ciphertext, n ≥ 0
//! 31+n    16    tag
//! ```
//!
//! The AAD, exactly: ASCII `KN-VAULT` ‖ `00`, the envelope version, the DEK id, the scope byte (`0`
//! tenant, `1` platform), the tenant UUID (16 zero bytes for the platform), the credential UUID,
//! the type key's length (u8) ‖ the type key, the SHA-256 of the RFC 8785 form of the normalized
//! binding properties, and the codec version (`1`). So a copied envelope, another credential's
//! secret, or a secret whose destination changed underneath it does not open.
//!
//! Codec 1: the plaintext is the RFC 8785 (JCS) form of the secret object.

use std::collections::BTreeMap;

use core_protection::vault::TAG_LEN;
use core_protection::{DekId, FieldKeys, KeyError, OpenFailure, VaultScope};
use kn_config::Secret;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::SecretValue;

const MAGIC: &[u8; 2] = b"KV";
/// The envelope version.
pub const ENVELOPE_VERSION: u8 = 2;
/// The plaintext codec version.
pub const CODEC_VERSION: u8 = 1;
const NONCE: usize = 12;
const HEADER: usize = 2 + 1 + 16 + NONCE;
const MIN: usize = HEADER + TAG_LEN;
/// The largest plaintext any envelope holds: `vault.secret.max-bytes`' maximum.
pub const MAX_PLAINTEXT: usize = 65536;
const MAX: usize = MIN + MAX_PLAINTEXT;
const DEK_RANGE: std::ops::Range<usize> = 3..19;

/// The SHA-256 of the RFC 8785 form of a credential's normalized binding properties (C7).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BindingDigest(pub [u8; 32]);

impl std::fmt::Debug for BindingDigest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BindingDigest(")?;
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))?;
        write!(f, ")")
    }
}

impl BindingDigest {
    /// The digest of `binding`: normalized values by property name ([`normalize`]).
    pub fn of(binding: &BTreeMap<String, String>) -> Self {
        let object: Map<String, Value> = binding
            .iter()
            .map(|(name, value)| (name.clone(), Value::String(value.clone())))
            .collect();
        // An object of strings always has an RFC 8785 form.
        let text = jcs(&Value::Object(object)).unwrap_or_default();
        Self(Sha256::digest(text.as_bytes()).into())
    }
}

/// How a binding property's value is normalized before it is hashed or compared (C7), by the
/// property's `format`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Normalization {
    /// `format: hostname`: lowercased, one trailing dot dropped.
    Hostname,
    /// `format: uri`: the WHATWG serialization without a default port or a trailing slash.
    Uri,
    /// Any other property: compared exactly.
    Exact,
}

impl Normalization {
    /// The normalization of a property with `format`.
    pub fn of_format(format: Option<&str>) -> Self {
        match format {
            Some("hostname") => Self::Hostname,
            Some("uri") => Self::Uri,
            _ => Self::Exact,
        }
    }

    /// `value` normalized; `None` when a `uri` does not parse.
    pub fn apply(self, value: &str) -> Option<String> {
        match self {
            Self::Hostname => {
                let lower = value.to_ascii_lowercase();
                Some(lower.strip_suffix('.').map(str::to_owned).unwrap_or(lower))
            }
            Self::Uri => {
                // `url` serializes per WHATWG and drops the scheme's default port itself.
                let url = url::Url::parse(value).ok()?;
                let text = url.as_str();
                Some(text.trim_end_matches('/').to_owned())
            }
            Self::Exact => Some(value.to_owned()),
        }
    }
}

/// Where a secret lives: every member comes from the transaction, the row and the catalog,
/// never from the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot<'a> {
    /// A tenant row (the tenant of the `TenantTx`) or a platform row.
    pub scope: VaultScope,
    /// The credential row.
    pub credential: Uuid,
    /// The credential's type key.
    pub credential_type: &'a str,
    /// The digest of its normalized binding properties.
    pub binding: BindingDigest,
}

impl Slot<'_> {
    /// The AAD under DEK `dek`; `None` for a type key longer than 255 bytes.
    pub fn aad(&self, dek: DekId) -> Option<Vec<u8>> {
        let length = u8::try_from(self.credential_type.len()).ok()?;
        let mut aad = Vec::with_capacity(9 + 1 + 16 + 1 + 16 + 16 + 1 + self.credential_type.len() + 32 + 1);
        aad.extend_from_slice(b"KN-VAULT\0");
        aad.push(ENVELOPE_VERSION);
        aad.extend_from_slice(&dek.bytes());
        aad.push(self.scope.code());
        aad.extend_from_slice(&self.scope.tenant_bytes());
        aad.extend_from_slice(self.credential.as_bytes());
        aad.push(length);
        aad.extend_from_slice(self.credential_type.as_bytes());
        aad.extend_from_slice(&self.binding.0);
        aad.push(CODEC_VERSION);
        Some(aad)
    }
}

/// A sealed secret: the envelope and the DEK id it names (the `kid` column).
#[derive(Clone, PartialEq, Eq)]
pub struct Sealed {
    /// The `KV` envelope.
    pub envelope: Vec<u8>,
    /// The DEK that sealed it.
    pub dek: DekId,
}

impl std::fmt::Debug for Sealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sealed")
            .field("dek", &self.dek)
            .field("bytes", &self.envelope.len())
            .finish()
    }
}

/// Why a secret was not sealed. It holds no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SealError {
    /// The secret is not an object of strings, which codec 1 takes.
    #[error("the secret is not an object of strings")]
    NotAnObject,
    /// The secret's RFC 8785 form is longer than the limit.
    #[error("the secret is too large")]
    TooLarge,
    /// The type key is longer than 255 bytes.
    #[error("the credential type key is too long")]
    TypeKey,
    /// The AEAD or the random source failed.
    #[error("the cipher failed")]
    Cipher,
    /// No `ACTIVE` DEK is held and the provider did not answer (spec p10/18 R10).
    #[error("the key is unavailable")]
    KeyUnavailable,
    /// The owner's key is revoked or destroyed (spec p10/18 R10).
    #[error("the key is revoked")]
    KeyRevoked,
}

impl SealError {
    fn of_key(error: KeyError) -> Self {
        match error {
            KeyError::Revoked | KeyError::Destroyed => Self::KeyRevoked,
            KeyError::Unavailable => Self::KeyUnavailable,
            KeyError::Unknown | KeyError::Invalid => Self::Cipher,
        }
    }
}

/// The plaintext of `secret` (codec 1): its RFC 8785 form, when it is an object of strings and
/// at most `max_bytes` long.
pub fn encode(secret: &SecretValue, max_bytes: usize) -> Result<Secret<Vec<u8>>, SealError> {
    let Value::Object(members) = secret.expose() else {
        return Err(SealError::NotAnObject);
    };
    if !members.values().all(Value::is_string) {
        return Err(SealError::NotAnObject);
    }
    let text = jcs(secret.expose()).ok_or(SealError::NotAnObject)?;
    if text.len() > max_bytes.min(MAX_PLAINTEXT) {
        return Err(SealError::TooLarge);
    }
    Ok(Secret::new(text.into_bytes()))
}

/// `secret` sealed for `slot` with the ring's current key and a fresh nonce. `max_bytes` is
/// `vault.secret.max-bytes`.
pub async fn seal(
    keys: &FieldKeys,
    slot: &Slot<'_>,
    secret: &SecretValue,
    max_bytes: usize,
) -> Result<Sealed, SealError> {
    if u8::try_from(slot.credential_type.len()).is_err() {
        return Err(SealError::TypeKey);
    }
    keys.ensure_seal(slot.scope.owner(), core_protection::PURPOSE_VAULT)
        .await
        .map_err(SealError::of_key)?;
    seal_cached(keys, slot, secret, max_bytes)
}

/// [`seal`] with the scope's DEK already in the cache (a caller that ran
/// [`FieldKeys::ensure_seal`] before opening its transaction, spec p10/18 R16).
pub fn seal_cached(
    keys: &FieldKeys,
    slot: &Slot<'_>,
    secret: &SecretValue,
    max_bytes: usize,
) -> Result<Sealed, SealError> {
    let plaintext = encode(secret, max_bytes)?;
    if u8::try_from(slot.credential_type.len()).is_err() {
        return Err(SealError::TypeKey);
    }
    let sealed = keys
        .vault_seal(slot.scope, |dek| slot.aad(dek).unwrap_or_default(), plaintext.expose())
        .map_err(|failure| match failure {
            core_protection::SealFailure::KeyUnavailable => SealError::KeyUnavailable,
            core_protection::SealFailure::KeyRevoked => SealError::KeyRevoked,
            _ => SealError::Cipher,
        })?;
    Ok(envelope_of(sealed))
}

/// [`seal`] under a given nonce: the published vectors only.
#[cfg(test)]
pub(crate) fn seal_with_nonce(
    keys: &FieldKeys,
    slot: &Slot<'_>,
    secret: &SecretValue,
    nonce: [u8; NONCE],
) -> Result<Sealed, SealError> {
    let plaintext = encode(secret, MAX_PLAINTEXT)?;
    let sealed = keys
        .vault_seal_with_nonce(
            slot.scope,
            |dek| slot.aad(dek).unwrap_or_default(),
            plaintext.expose(),
            nonce,
        )
        .map_err(|_| SealError::Cipher)?;
    Ok(envelope_of(sealed))
}

fn envelope_of(sealed: core_protection::VaultSealed) -> Sealed {
    let mut envelope = Vec::with_capacity(HEADER + sealed.sealed.len());
    envelope.extend_from_slice(MAGIC);
    envelope.push(ENVELOPE_VERSION);
    envelope.extend_from_slice(&sealed.dek.bytes());
    envelope.extend_from_slice(&sealed.nonce);
    envelope.extend_from_slice(&sealed.sealed);
    Sealed {
        envelope,
        dek: sealed.dek,
    }
}

/// The DEK id an envelope claims, if it is a version-2 envelope long enough to carry one
/// (`kn protection status`).
pub fn claimed_dek(envelope: &[u8]) -> Option<DekId> {
    if !envelope.starts_with(MAGIC) || envelope.get(2) != Some(&ENVELOPE_VERSION) {
        return None;
    }
    envelope.get(DEK_RANGE).and_then(DekId::from_slice)
}

/// The secret in `envelope`, which must have been sealed for `slot`: `malformed` (length, magic,
/// version or a plaintext codec 1 refuses), `unknown-key` (a DEK id with no row), `key-unavailable`,
/// `key-revoked`, `key-destroyed` or `tag`. It makes the DEK available first (spec p10/18 R16).
pub async fn open(keys: &FieldKeys, slot: &Slot<'_>, envelope: &[u8]) -> Result<SecretValue, OpenFailure> {
    if let Some(dek) = claimed_dek(envelope) {
        keys.ensure_open(slot.scope.owner(), dek).await?;
    }
    open_cached(keys, slot, envelope)
}

/// [`open`] with the DEK already in the cache ([`FieldKeys::ensure_open`]).
pub fn open_cached(keys: &FieldKeys, slot: &Slot<'_>, envelope: &[u8]) -> Result<SecretValue, OpenFailure> {
    if !(MIN..=MAX).contains(&envelope.len()) || !envelope.starts_with(MAGIC) || envelope[2] != ENVELOPE_VERSION {
        return Err(OpenFailure::Malformed);
    }
    let dek = claimed_dek(envelope).ok_or(OpenFailure::Malformed)?;
    let aad = slot.aad(dek).ok_or(OpenFailure::Malformed)?;
    let plaintext = keys.vault_open(slot.scope, dek, &envelope[19..HEADER], &aad, &envelope[HEADER..])?;
    let value: Value = serde_json::from_slice(plaintext.expose()).map_err(|_| OpenFailure::Malformed)?;
    match &value {
        Value::Object(members) if members.values().all(Value::is_string) => Ok(Secret::new(value)),
        _ => Err(OpenFailure::Malformed),
    }
}

/// [`open`] for a verify-only capability (spec p3/14 C5): the plaintext, codec 1's JCS bytes, in a
/// buffer zeroized when dropped, never parsed into a [`serde_json::Value`]. Crate-private: only
/// [`crate::capabilities`] reads it, and no public function returns it.
pub(crate) async fn open_zeroizing(
    keys: &FieldKeys,
    slot: &Slot<'_>,
    envelope: &[u8],
) -> Result<Secret<zeroize::Zeroizing<Vec<u8>>>, OpenFailure> {
    if let Some(dek) = claimed_dek(envelope) {
        keys.ensure_open(slot.scope.owner(), dek).await?;
    }
    if !(MIN..=MAX).contains(&envelope.len()) || !envelope.starts_with(MAGIC) || envelope[2] != ENVELOPE_VERSION {
        return Err(OpenFailure::Malformed);
    }
    let dek = claimed_dek(envelope).ok_or(OpenFailure::Malformed)?;
    let aad = slot.aad(dek).ok_or(OpenFailure::Malformed)?;
    keys.vault_open_zeroizing(slot.scope, dek, &envelope[19..HEADER], &aad, &envelope[HEADER..])
}

/// The RFC 8785 (JCS) form of `value`: members sorted by their UTF-16 code units, no whitespace,
/// strings escaped as ECMAScript's `JSON.stringify` does. Numbers are integers of at most 2^53
/// only (a vault value holds strings); `None` for any other number.
pub fn jcs(value: &Value) -> Option<String> {
    let mut out = String::new();
    write_jcs(&mut out, value)?;
    Some(out)
}

fn write_jcs(out: &mut String, value: &Value) -> Option<()> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            const SAFE: u64 = 1 << 53;
            match (n.as_i64(), n.as_u64()) {
                (Some(i), _) if i.unsigned_abs() <= SAFE => out.push_str(&i.to_string()),
                (_, Some(u)) if u <= SAFE => out.push_str(&u.to_string()),
                _ => return None,
            }
        }
        Value::String(s) => write_string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_jcs(out, item)?;
            }
            out.push(']');
        }
        Value::Object(members) => {
            let mut keys: Vec<&String> = members.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(out, key);
                out.push(':');
                write_jcs(out, &members[key])?;
            }
            out.push('}');
        }
    }
    Some(())
}

fn write_string(out: &mut String, s: &str) {
    use std::fmt::Write as _;
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{0C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests;
