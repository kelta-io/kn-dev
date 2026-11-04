//! The reviewed v1 delivery-intent binary encoding, using the existing aws-lc stack.
//! Neither plaintext, the derived key nor the sealed envelope implements `Serialize`.

use std::collections::BTreeMap;
use std::fmt;

use aws_lc_rs::{aead, hkdf};
use kn_config::Secret;
use serde::Deserialize;
use uuid::Uuid;

/// The one authenticated producer name; it is not selected by a caller.
pub const SOURCE: &str = "kn-identity";

/// The closed purposes and their fixed binary tags in the reviewed v1 contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Purpose {
    /// First access; no existing password credential is permitted.
    FirstPassword = 1,
    /// Administrator reset; existing forced-change credential is required.
    AdminReset = 2,
    /// Linkless notice following a committed password change.
    PasswordChanged = 3,
    /// Linkless notice following an unlocked-to-locked transition.
    AccountLocked = 4,
}

impl Purpose {
    /// The fixed system template for this purpose.
    pub fn template(self) -> &'static str {
        match self {
            Self::FirstPassword => "user.invite",
            Self::AdminReset => "user.password_reset",
            Self::PasswordChanged => "user.password_changed",
            Self::AccountLocked => "user.account_locked",
        }
    }

    /// Canonical SQL/protocol purpose name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FirstPassword => "FIRST_PASSWORD",
            Self::AdminReset => "ADMIN_RESET",
            Self::PasswordChanged => "PASSWORD_CHANGED",
            Self::AccountLocked => "ACCOUNT_LOCKED",
        }
    }
    /// Parses only the closed persisted purpose vocabulary.
    pub fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "FIRST_PASSWORD" => Ok(Self::FirstPassword),
            "ADMIN_RESET" => Ok(Self::AdminReset),
            "PASSWORD_CHANGED" => Ok(Self::PasswordChanged),
            "ACCOUNT_LOCKED" => Ok(Self::AccountLocked),
            _ => Err(Error),
        }
    }

    /// Whether a link identity is mandatory (rather than forbidden).
    pub fn has_link(self) -> bool {
        matches!(self, Self::FirstPassword | Self::AdminReset)
    }
}

impl TryFrom<u8> for Purpose {
    type Error = Error;

    fn try_from(tag: u8) -> Result<Self, Self::Error> {
        match tag {
            1 => Ok(Self::FirstPassword),
            2 => Ok(Self::AdminReset),
            3 => Ok(Self::PasswordChanged),
            4 => Ok(Self::AccountLocked),
            _ => Err(Error),
        }
    }
}

/// A secret-free, immutable row identity, checked before it can authenticate a payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    tenant: Uuid,
    intent: Uuid,
    user: Uuid,
    link: Option<Uuid>,
    purpose: Purpose,
}

impl Identity {
    /// Validates IDs and the purpose's mandatory/forbidden link presence.
    pub fn new(tenant: Uuid, intent: Uuid, user: Uuid, link: Option<Uuid>, purpose: Purpose) -> Result<Self, Error> {
        if tenant.is_nil()
            || intent.is_nil()
            || user.is_nil()
            || link.is_some_and(|id| id.is_nil())
            || link.is_some() != purpose.has_link()
        {
            return Err(Error);
        }
        Ok(Self {
            tenant,
            intent,
            user,
            link,
            purpose,
        })
    }

    /// The target tenant.
    pub fn tenant(self) -> Uuid {
        self.tenant
    }
    /// The immutable intent/idempotency identity.
    pub fn intent(self) -> Uuid {
        self.intent
    }
    /// The target user/opaque Notify record linkage.
    pub fn user(self) -> Uuid {
        self.user
    }
    /// The optional credential capability.
    pub fn link(self) -> Option<Uuid> {
        self.link
    }
    /// The immutable purpose.
    pub fn purpose(self) -> Purpose {
        self.purpose
    }

    /// The exact reviewed AAD, independent of JSON map order or platform alignment.
    pub fn aad(self) -> Vec<u8> {
        let mut bytes = b"KN-ID-INTENT\0".to_vec();
        bytes.push(1);
        bytes.extend_from_slice(self.tenant.as_bytes());
        bytes.extend_from_slice(self.intent.as_bytes());
        bytes.push(u8::from(self.link.is_some()));
        if let Some(link) = self.link {
            bytes.extend_from_slice(link.as_bytes());
        }
        bytes.push(self.purpose as u8);
        for text in [self.purpose.template(), SOURCE] {
            // These are fixed ASCII grammar-checked contract constants, all under 256 bytes.
            bytes.extend_from_slice(&(text.len() as u32).to_be_bytes());
            bytes.extend_from_slice(text.as_bytes());
        }
        bytes
    }
}

/// One intentionally value-free failure. Transport/logging must not attach input data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("delivery intent could not be authenticated or validated")]
pub struct Error;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    tenant_id: Uuid,
    to: String,
    template_key: String,
    #[serde(default, deserialize_with = "optional_string")]
    locale: Option<String>,
    variables: Variables,
    source: String,
    idempotency_key: Uuid,
    record: Record,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Variables {
    #[serde(default, deserialize_with = "optional_string")]
    first_name: Option<String>,
    #[serde(default, deserialize_with = "optional_string")]
    action_url: Option<String>,
    #[serde(default, deserialize_with = "optional_string")]
    expires_at: Option<String>,
    #[serde(default, deserialize_with = "optional_string")]
    changed_at: Option<String>,
    #[serde(default, deserialize_with = "optional_string")]
    unlock_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    #[serde(rename = "type")]
    kind: String,
    id: Uuid,
}

fn optional_string<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

fn valid_locale(value: &str) -> bool {
    if !value.is_ascii() || value.len() > 35 {
        return false;
    }
    let tag = value.replace('_', "-").to_ascii_lowercase();
    let mut parts = tag.split('-');
    parts
        .next()
        .is_some_and(|language| (2..=3).contains(&language.len()) && language.bytes().all(|b| b.is_ascii_lowercase()))
        && parts.all(|part| (2..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn validate(identity: Identity, bytes: &[u8], limit: usize) -> Result<(), Error> {
    if bytes.len() > limit || u32::try_from(bytes.len()).is_err() {
        return Err(Error);
    }
    let request: Request = serde_json::from_slice(bytes).map_err(|_| Error)?;
    if request.tenant_id != identity.tenant
        || request.template_key != identity.purpose.template()
        || request.source != SOURCE
        || request.idempotency_key != identity.intent
        || request.record.kind != "users"
        || request.record.id != identity.user
        || request.to.len() > 254
        || request.to.contains(['\r', '\n'])
        || request.to.parse::<lettre::Address>().is_err()
        || request.locale.as_ref().is_some_and(|locale| !valid_locale(locale))
    {
        return Err(Error);
    }
    let variables = request.variables;
    let present = |value: &Option<String>| value.as_ref().is_some_and(|v| !v.is_empty());
    let timestamp = |value: &Option<String>| value.as_ref().is_some_and(|v| v.parse::<jiff::Timestamp>().is_ok());
    let valid = match identity.purpose {
        Purpose::FirstPassword | Purpose::AdminReset => {
            present(&variables.action_url)
                && timestamp(&variables.expires_at)
                && variables.changed_at.is_none()
                && variables.unlock_at.is_none()
        }
        Purpose::PasswordChanged => {
            timestamp(&variables.changed_at)
                && variables.action_url.is_none()
                && variables.expires_at.is_none()
                && variables.unlock_at.is_none()
        }
        Purpose::AccountLocked => {
            timestamp(&variables.unlock_at)
                && variables.action_url.is_none()
                && variables.expires_at.is_none()
                && variables.changed_at.is_none()
        }
    };
    // Parse optional fields as concrete strings; null is never an admitted optional variable.
    // The builder below omits absent firstName/locale instead of serializing null.
    if !valid || variables.first_name.as_ref().is_some_and(|v| v.is_empty()) {
        return Err(Error);
    }
    Ok(())
}

/// The original immutable Notify bytes. Debug and serialization cannot expose them.
pub struct FrozenRequest(Secret<Vec<u8>>);

impl fmt::Debug for FrozenRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FrozenRequest(<redacted>)")
    }
}

impl FrozenRequest {
    /// Serializes trusted recipient/template variables exactly once and validates the complete
    /// closed Notify shape. `variables` must contain only the fixed purpose's system fields.
    pub fn freeze(
        identity: Identity,
        recipient: &str,
        variables: BTreeMap<&str, &str>,
        limit: usize,
    ) -> Result<Self, Error> {
        let body = serde_json::json!({
            "tenantId": identity.tenant, "to": recipient, "templateKey": identity.purpose.template(),
            "variables": variables, "source": SOURCE, "idempotencyKey": identity.intent,
            "record": {"type":"users","id":identity.user}
        });
        let bytes = Secret::new(serde_json::to_vec(&body).map_err(|_| Error)?);
        Self::checked(identity, bytes, limit)
    }

    fn checked(identity: Identity, bytes: Secret<Vec<u8>>, limit: usize) -> Result<Self, Error> {
        validate(identity, bytes.expose(), limit)?;
        Ok(Self(bytes))
    }

    /// The only plaintext handoff, to the bounded private Notify transport; retries use these
    /// bytes unchanged and never round-trip them through JSON serialization.
    pub fn bytes(&self) -> &[u8] {
        self.0.expose()
    }
}

/// A versioned authenticated envelope, server-only even though its payload is encrypted.
pub struct Envelope(Secret<Vec<u8>>);

impl fmt::Debug for Envelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Envelope(<redacted>)")
    }
}

impl Envelope {
    /// Takes bounded stored bytes without interpreting or logging their secret contents.
    pub fn stored(bytes: Secret<Vec<u8>>, limit: usize) -> Result<Self, Error> {
        if bytes.expose().len() > limit.saturating_add(33) {
            return Err(Error);
        }
        framing(bytes.expose())?;
        Ok(Self(bytes))
    }

    /// The server-only SQL representation; never a public API resource attribute.
    pub fn bytes(&self) -> &[u8] {
        self.0.expose()
    }
}

fn framing(bytes: &[u8]) -> Result<([u8; 12], &[u8]), Error> {
    if bytes.len() < 33 || bytes[0] != 1 {
        return Err(Error);
    }
    let nonce = bytes[1..13].try_into().map_err(|_| Error)?;
    let length = u32::from_be_bytes(bytes[13..17].try_into().map_err(|_| Error)?);
    if usize::try_from(length).map_err(|_| Error)?.checked_add(33) != Some(bytes.len()) {
        return Err(Error);
    }
    Ok((nonce, &bytes[17..]))
}

struct KeyLength;
impl hkdf::KeyType for KeyLength {
    fn len(&self) -> usize {
        32
    }
}

/// The purpose-separated delivery key; it cannot be logged or serialized.
pub struct Key(Secret<[u8; 32]>);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeliveryKey(<redacted>)")
    }
}

impl Key {
    /// HKDF-SHA256 over the decoded existing master; no second bootstrap secret/keyring.
    pub fn derive(master: &Secret<[u8; 32]>) -> Result<Self, Error> {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, b"kn-identity/delivery-intent/v1").extract(master.expose());
        let mut key = [0; 32];
        prk.expand(&[b"aes-256-gcm"], KeyLength)
            .map_err(|_| Error)?
            .fill(&mut key)
            .map_err(|_| Error)?;
        Ok(Self(Secret::new(key)))
    }

    fn cipher(&self) -> Result<aead::LessSafeKey, Error> {
        Ok(aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, self.0.expose()).map_err(|_| Error)?,
        ))
    }

    /// Uses a fresh OS CSPRNG nonce for every production seal. No public nonce injection API.
    pub fn seal(&self, identity: Identity, request: &FrozenRequest) -> Result<Envelope, Error> {
        self.seal_nonce(identity, request, crate::util::random_bytes::<12>())
    }

    fn seal_nonce(&self, identity: Identity, request: &FrozenRequest, nonce: [u8; 12]) -> Result<Envelope, Error> {
        let length = u32::try_from(request.bytes().len()).map_err(|_| Error)?;
        let mut ciphertext = request.bytes().to_vec();
        self.cipher()?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(identity.aad()),
                &mut ciphertext,
            )
            .map_err(|_| Error)?;
        let mut envelope = Vec::with_capacity(ciphertext.len().saturating_add(17));
        envelope.push(1);
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&length.to_be_bytes());
        envelope.extend_from_slice(&ciphertext);
        Ok(Envelope(Secret::new(envelope)))
    }

    /// Authenticates immutable row identity, then validates the original request without
    /// rebuilding it. Any mismatch retains the stored evidence; there is no plaintext fallback.
    pub fn open(&self, identity: Identity, envelope: &Envelope, limit: usize) -> Result<FrozenRequest, Error> {
        let (nonce, ciphertext) = framing(envelope.bytes())?;
        if ciphertext.len() > limit.saturating_add(16) {
            return Err(Error);
        }
        let mut bytes = ciphertext.to_vec();
        let plaintext = self
            .cipher()?
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(identity.aad()),
                &mut bytes,
            )
            .map_err(|_| Error)?;
        FrozenRequest::checked(identity, Secret::new(plaintext.to_vec()), limit)
    }
}

#[cfg(test)]
mod tests;
