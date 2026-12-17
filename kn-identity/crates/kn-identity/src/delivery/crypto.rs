//! The reviewed delivery-intent binary encoding, using the existing aws-lc stack.
//! Neither plaintext, the derived key nor the sealed envelope implements `Serialize`.
//!
//! Envelope version 2 (spec p4/07 C25) seals the body of core's `POST /internal/port-calls`
//! (`port`, `op`, `input`, `idempotencyKey`); the tenant and the intent stay bound by the
//! envelope's AAD, never by the frozen bytes. Version 1 (spec p2/17) sealed kn-notify's former
//! internal intake body (`tenantId`, `source`, …): a pending version-1 row is opened and mapped
//! once to the version-2 body at send, and no migration rewrites rows. Every new seal is
//! version 2.

use std::collections::BTreeMap;
use std::fmt;

use aws_lc_rs::{aead, hkdf};
use kn_config::Secret;
use serde::Deserialize;
use uuid::Uuid;

/// The one authenticated producer name of a version-1 envelope; it is not selected by a caller.
/// In version 2 the producer is the signed system call's `sub`, not a body member.
pub const SOURCE: &str = "kn-identity";
/// The port every intent is sent through (kn-protocol `schemas/ports/kn-notify.send.v1`).
pub const PORT: &str = "kn-notify.send";
/// The port's one operation.
pub const OP: &str = "send";

/// The envelope version every new seal writes.
const VERSION: u8 = 2;
/// The pre-broker envelope, read only to send a row sealed before the upgrade.
const VERSION_1: u8 = 1;

/// The closed purposes and their fixed binary tags in the reviewed contract.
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
    /// Linkless notice following an admin unlock that lifted a lock (kn-dev spec p5/04 C10).
    AccountUnlocked = 5,
    /// A sign-in link a portal user asked for on the sign-in page (kn-dev spec p5/10).
    MagicLink = 6,
    /// A sign-in link an admin's invite of a portal user mailed (kn-dev spec p5/10).
    PortalInvite = 7,
    /// Self-service password reset (kn-dev spec p5/03); a credential may or may not exist.
    PasswordReset = 8,
    /// Email verification (kn-dev spec p5/03 C9); sets no credential.
    EmailVerification = 9,
    /// Linkless notice following an enrolment of a second factor (kn-dev spec p5/05 C12). Tags 6 and 7
    /// are kn-dev spec p5/10's sign-in links; 8 and 9 are p5/03's.
    MfaEnrolled = 10,
    /// Linkless notice following an admin reset of the second factor (C12).
    MfaReset = 11,
    /// Linkless notice following a lock of the second factor (C12).
    MfaLocked = 12,
    /// A self-signup's confirmation link-code (kn-dev spec p5/11): redeemed only at the token
    /// endpoint, it activates the signup user.
    PortalSignup = 13,
    /// Linkless notice of a node invitation to a user who can already sign in (kn-dev spec p9/07
    /// R22): "You now have access to {node}", with the tenant's sign-in page.
    AccessGranted = 14,
    /// Linkless notice to the target of a staff impersonation (kn-dev spec p10/14 R52): "A member of
    /// this organization's staff opened a support session as you". It names no actor and no reason.
    ImpersonationNotice = 15,
}

impl Purpose {
    /// The fixed system template for this purpose.
    pub fn template(self) -> &'static str {
        match self {
            Self::FirstPassword => "user.invite",
            Self::AdminReset => "user.password_reset",
            Self::PasswordChanged => "user.password_changed",
            Self::AccountLocked => "user.account_locked",
            Self::AccountUnlocked => "user.account_unlocked",
            Self::PasswordReset => "user.password_recovery",
            Self::EmailVerification => "user.email_verification",
            Self::MagicLink => "user.magic_link",
            Self::PortalInvite => "user.portal_invite",
            Self::MfaEnrolled => "user.mfa_enrolled",
            Self::MfaReset => "user.mfa_reset",
            Self::MfaLocked => "user.mfa_locked",
            Self::PortalSignup => "user.portal_signup",
            Self::AccessGranted => "user.access_granted",
            Self::ImpersonationNotice => "user.impersonation_notice",
        }
    }

    /// Canonical SQL/protocol purpose name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FirstPassword => "FIRST_PASSWORD",
            Self::AdminReset => "ADMIN_RESET",
            Self::PasswordChanged => "PASSWORD_CHANGED",
            Self::AccountLocked => "ACCOUNT_LOCKED",
            Self::AccountUnlocked => "ACCOUNT_UNLOCKED",
            Self::PasswordReset => "PASSWORD_RESET",
            Self::EmailVerification => "EMAIL_VERIFICATION",
            Self::MagicLink => "MAGIC_LINK",
            Self::PortalInvite => "PORTAL_INVITE",
            Self::MfaEnrolled => "MFA_ENROLLED",
            Self::MfaReset => "MFA_RESET",
            Self::MfaLocked => "MFA_LOCKED",
            Self::PortalSignup => "PORTAL_SIGNUP",
            Self::AccessGranted => "ACCESS_GRANTED",
            Self::ImpersonationNotice => "IMPERSONATION_NOTICE",
        }
    }
    /// Parses only the closed persisted purpose vocabulary.
    pub fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "FIRST_PASSWORD" => Ok(Self::FirstPassword),
            "ADMIN_RESET" => Ok(Self::AdminReset),
            "PASSWORD_CHANGED" => Ok(Self::PasswordChanged),
            "ACCOUNT_LOCKED" => Ok(Self::AccountLocked),
            "ACCOUNT_UNLOCKED" => Ok(Self::AccountUnlocked),
            "PASSWORD_RESET" => Ok(Self::PasswordReset),
            "EMAIL_VERIFICATION" => Ok(Self::EmailVerification),
            "MAGIC_LINK" => Ok(Self::MagicLink),
            "PORTAL_INVITE" => Ok(Self::PortalInvite),
            "MFA_ENROLLED" => Ok(Self::MfaEnrolled),
            "MFA_RESET" => Ok(Self::MfaReset),
            "MFA_LOCKED" => Ok(Self::MfaLocked),
            "PORTAL_SIGNUP" => Ok(Self::PortalSignup),
            "ACCESS_GRANTED" => Ok(Self::AccessGranted),
            "IMPERSONATION_NOTICE" => Ok(Self::ImpersonationNotice),
            _ => Err(Error),
        }
    }

    /// Whether a link identity is mandatory (rather than forbidden).
    pub fn has_link(self) -> bool {
        matches!(
            self,
            Self::FirstPassword
                | Self::AdminReset
                | Self::PasswordReset
                | Self::EmailVerification
                | Self::MagicLink
                | Self::PortalInvite
                | Self::PortalSignup
        )
    }

    /// Whether redeeming the link sets a password: the claim page redeems only these (kn-dev spec
    /// p5/03 → The reset, step 1). The match is closed: a new purpose redeems nowhere until a
    /// spec names its page.
    pub fn sets_password(self) -> bool {
        match self {
            Self::FirstPassword | Self::AdminReset | Self::PasswordReset => true,
            Self::EmailVerification
            | Self::MagicLink
            | Self::PortalInvite
            | Self::PasswordChanged
            | Self::AccountLocked
            | Self::AccountUnlocked
            | Self::MfaEnrolled
            | Self::MfaReset
            | Self::MfaLocked
            | Self::PortalSignup
            | Self::AccessGranted
            | Self::ImpersonationNotice => false,
        }
    }

    /// A sign-in link (kn-dev spec p5/10): redeeming it starts a session and sets no password.
    pub fn signs_in(self) -> bool {
        matches!(self, Self::MagicLink | Self::PortalInvite)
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
            5 => Ok(Self::AccountUnlocked),
            6 => Ok(Self::MagicLink),
            7 => Ok(Self::PortalInvite),
            8 => Ok(Self::PasswordReset),
            9 => Ok(Self::EmailVerification),
            10 => Ok(Self::MfaEnrolled),
            11 => Ok(Self::MfaReset),
            12 => Ok(Self::MfaLocked),
            13 => Ok(Self::PortalSignup),
            14 => Ok(Self::AccessGranted),
            15 => Ok(Self::ImpersonationNotice),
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

    /// The exact reviewed AAD of the current envelope version, independent of JSON map order or
    /// platform alignment.
    pub fn aad(self) -> Vec<u8> {
        self.aad_for(VERSION)
    }

    /// The AAD of `version`: version 1 binds the template and the producer name, version 2 the
    /// template, the port and the op. Both bind the tenant, intent, link and purpose.
    fn aad_for(self, version: u8) -> Vec<u8> {
        let mut bytes = b"KN-ID-INTENT\0".to_vec();
        bytes.push(version);
        bytes.extend_from_slice(self.tenant.as_bytes());
        bytes.extend_from_slice(self.intent.as_bytes());
        bytes.push(u8::from(self.link.is_some()));
        if let Some(link) = self.link {
            bytes.extend_from_slice(link.as_bytes());
        }
        bytes.push(self.purpose as u8);
        let texts: &[&str] = if version == VERSION_1 {
            &[self.purpose.template(), SOURCE]
        } else {
            &[self.purpose.template(), PORT, OP]
        };
        for text in texts {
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

/// The version-1 frozen body (kn-notify's former internal intake), read only to map it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestV1 {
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

/// The version-2 frozen body: core's `POST /internal/port-calls` request without `timeoutMs`
/// (kn-protocol `schemas/modules/port-calls.v1#/$defs/systemRequest`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    port: String,
    op: String,
    input: Input,
    idempotency_key: Uuid,
}

/// The `kn-notify.send` input (kn-protocol `schemas/ports/kn-notify.send.v1#/$defs/input`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    to: String,
    template_key: String,
    #[serde(default, deserialize_with = "optional_string")]
    locale: Option<String>,
    variables: Variables,
    record: Record,
    /// The recipient's default node (kn-dev spec p9/08 R17), never the root.
    #[serde(default)]
    org_node: Option<Uuid>,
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
    #[serde(default, deserialize_with = "optional_string")]
    unlocked_at: Option<String>,
    #[serde(default, deserialize_with = "optional_string")]
    email: Option<String>,
    locked_until: Option<String>,
    #[serde(default, deserialize_with = "optional_string")]
    node_name: Option<String>,
    #[serde(default, deserialize_with = "optional_string")]
    sign_in_url: Option<String>,
    /// `IMPERSONATION_NOTICE` only (kn-dev spec p10/14 R52): when it opened and when it ends.
    #[serde(default, deserialize_with = "optional_string")]
    opened_at: Option<String>,
    #[serde(default, deserialize_with = "optional_string")]
    until: Option<String>,
    /// `read-only` or `read-write`.
    #[serde(default, deserialize_with = "optional_string")]
    mode: Option<String>,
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

fn bounded(bytes: &[u8], limit: usize) -> Result<(), Error> {
    if bytes.len() > limit || u32::try_from(bytes.len()).is_err() {
        return Err(Error);
    }
    Ok(())
}

/// The checks both versions share: the recipient, template, locale, record and the purpose's
/// closed variables.
fn check_input(
    identity: Identity,
    to: &str,
    template_key: &str,
    locale: Option<&str>,
    variables: &Variables,
    record: &Record,
) -> Result<(), Error> {
    if template_key != identity.purpose.template()
        || record.kind != "users"
        || record.id != identity.user
        || to.len() > 254
        || to.contains(['\r', '\n'])
        || to.parse::<lettre::Address>().is_err()
        || locale.is_some_and(|locale| !valid_locale(locale))
    {
        return Err(Error);
    }
    let present = |value: &Option<String>| value.as_ref().is_some_and(|v| !v.is_empty());
    let timestamp = |value: &Option<String>| value.as_ref().is_some_and(|v| v.parse::<jiff::Timestamp>().is_ok());
    let valid = match identity.purpose {
        Purpose::FirstPassword
        | Purpose::AdminReset
        | Purpose::PasswordReset
        | Purpose::MagicLink
        | Purpose::PortalInvite => {
            present(&variables.action_url)
                && timestamp(&variables.expires_at)
                && variables.changed_at.is_none()
                && variables.unlock_at.is_none()
                && variables.unlocked_at.is_none()
                && variables.email.is_none()
        }
        // The signup mail carries no name (kn-dev spec p5/11 finding 7).
        Purpose::PortalSignup => {
            present(&variables.action_url)
                && timestamp(&variables.expires_at)
                && variables.first_name.is_none()
                && variables.changed_at.is_none()
                && variables.unlock_at.is_none()
                && variables.unlocked_at.is_none()
                && variables.email.is_none()
                && variables.locked_until.is_none()
        }
        Purpose::EmailVerification => {
            present(&variables.action_url)
                && timestamp(&variables.expires_at)
                && variables.email.as_deref() == Some(to)
                && variables.changed_at.is_none()
                && variables.unlock_at.is_none()
                && variables.unlocked_at.is_none()
                && variables.locked_until.is_none()
        }
        Purpose::PasswordChanged | Purpose::MfaEnrolled | Purpose::MfaReset => {
            timestamp(&variables.changed_at)
                && variables.action_url.is_none()
                && variables.expires_at.is_none()
                && variables.unlock_at.is_none()
                && variables.unlocked_at.is_none()
                && variables.locked_until.is_none()
        }
        Purpose::MfaLocked => {
            timestamp(&variables.changed_at)
                && timestamp(&variables.locked_until)
                && variables.action_url.is_none()
                && variables.expires_at.is_none()
                && variables.unlock_at.is_none()
                && variables.unlocked_at.is_none()
        }
        Purpose::AccountLocked => {
            timestamp(&variables.unlock_at)
                && variables.action_url.is_none()
                && variables.expires_at.is_none()
                && variables.changed_at.is_none()
                && variables.unlocked_at.is_none()
                && variables.locked_until.is_none()
        }
        Purpose::AccountUnlocked => {
            timestamp(&variables.unlocked_at)
                && variables.action_url.is_none()
                && variables.expires_at.is_none()
                && variables.changed_at.is_none()
                && variables.unlock_at.is_none()
                && variables.locked_until.is_none()
        }
        // Kn-dev spec p9/07 R22: the node and the sign-in page, no link of its own.
        Purpose::AccessGranted => {
            present(&variables.node_name)
                && present(&variables.sign_in_url)
                && variables.action_url.is_none()
                && variables.expires_at.is_none()
                && variables.changed_at.is_none()
                && variables.unlock_at.is_none()
                && variables.unlocked_at.is_none()
                && variables.locked_until.is_none()
        }
        // Kn-dev spec p10/14 R52: when it opened, when it ends and its mode. No actor, no reason.
        Purpose::ImpersonationNotice => {
            timestamp(&variables.opened_at)
                && timestamp(&variables.until)
                && matches!(variables.mode.as_deref(), Some("read-only" | "read-write"))
                && variables.action_url.is_none()
                && variables.expires_at.is_none()
                && variables.changed_at.is_none()
                && variables.unlock_at.is_none()
                && variables.unlocked_at.is_none()
                && variables.locked_until.is_none()
        }
    } && (identity.purpose == Purpose::EmailVerification || variables.email.is_none())
        && (identity.purpose == Purpose::ImpersonationNotice
            || (variables.opened_at.is_none() && variables.until.is_none() && variables.mode.is_none()))
        && (identity.purpose == Purpose::AccessGranted
            || (variables.node_name.is_none() && variables.sign_in_url.is_none()));
    // Parse optional fields as concrete strings; null is never an admitted optional variable.
    // The builder below omits absent firstName/locale instead of serializing null.
    if !valid || variables.first_name.as_ref().is_some_and(|v| v.is_empty()) {
        return Err(Error);
    }
    Ok(())
}

/// Version 2: the port and op are the fixed constants and the idempotency key is the intent.
fn validate(identity: Identity, bytes: &[u8], limit: usize) -> Result<(), Error> {
    bounded(bytes, limit)?;
    let request: Request = serde_json::from_slice(bytes).map_err(|_| Error)?;
    if request.port != PORT || request.op != OP || request.idempotency_key != identity.intent {
        return Err(Error);
    }
    let input = &request.input;
    // Kn-dev spec p9/08 R17: the root is never sent as a node.
    if input
        .org_node
        .is_some_and(|node| node == identity.tenant || node.is_nil())
    {
        return Err(Error);
    }
    check_input(
        identity,
        &input.to,
        &input.template_key,
        input.locale.as_deref(),
        &input.variables,
        &input.record,
    )
}

/// Version 1: its `source` must be `kn-identity` and its `tenantId` the row's tenant.
fn validate_v1(identity: Identity, bytes: &[u8], limit: usize) -> Result<(), Error> {
    bounded(bytes, limit)?;
    let request: RequestV1 = serde_json::from_slice(bytes).map_err(|_| Error)?;
    if request.tenant_id != identity.tenant || request.source != SOURCE || request.idempotency_key != identity.intent {
        return Err(Error);
    }
    check_input(
        identity,
        &request.to,
        &request.template_key,
        request.locale.as_deref(),
        &request.variables,
        &request.record,
    )
}

/// Maps a checked version-1 body to the version-2 body: `tenantId`, `source` and
/// `idempotencyKey` leave the input, which keeps every other member as it was frozen.
fn map_v1(identity: Identity, bytes: &[u8]) -> Result<Secret<Vec<u8>>, Error> {
    let serde_json::Value::Object(mut input) = serde_json::from_slice(bytes).map_err(|_| Error)? else {
        return Err(Error);
    };
    for member in ["tenantId", "source", "idempotencyKey"] {
        input.remove(member).ok_or(Error)?;
    }
    body(identity, serde_json::Value::Object(input))
}

/// The version-2 body around `input`, members in the contract's order.
fn body(identity: Identity, input: serde_json::Value) -> Result<Secret<Vec<u8>>, Error> {
    let body = serde_json::json!({
        "port": PORT, "op": OP, "input": input, "idempotencyKey": identity.intent,
    });
    Ok(Secret::new(serde_json::to_vec(&body).map_err(|_| Error)?))
}

/// The original immutable port-call bytes. Debug and serialization cannot expose them.
pub struct FrozenRequest(Secret<Vec<u8>>);

impl fmt::Debug for FrozenRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FrozenRequest(<redacted>)")
    }
}

impl FrozenRequest {
    /// Serializes trusted recipient/template variables exactly once and validates the complete
    /// closed port-call shape. `variables` must contain only the fixed purpose's system fields.
    /// `org_node` is the recipient's default node (kn-dev spec p9/08 R17, [`super::node`]): the
    /// input `orgNode`, absent for the root (`None`).
    pub fn freeze(
        identity: Identity,
        recipient: &str,
        variables: BTreeMap<&str, &str>,
        org_node: Option<Uuid>,
        limit: usize,
    ) -> Result<Self, Error> {
        let mut input = serde_json::json!({
            "to": recipient, "templateKey": identity.purpose.template(), "variables": variables,
            "record": {"type":"users","id":identity.user}
        });
        if let Some(node) = org_node {
            input["orgNode"] = serde_json::json!(node);
        }
        Self::checked(identity, body(identity, input)?, limit)
    }

    fn checked(identity: Identity, bytes: Secret<Vec<u8>>, limit: usize) -> Result<Self, Error> {
        validate(identity, bytes.expose(), limit)?;
        Ok(Self(bytes))
    }

    /// The only plaintext handoff, to the bounded private broker transport; retries use these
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

/// The version, nonce and ciphertext of a version-1 or version-2 envelope (one framing).
fn framing(bytes: &[u8]) -> Result<(u8, [u8; 12], &[u8]), Error> {
    if bytes.len() < 33 || !matches!(bytes[0], VERSION_1 | VERSION) {
        return Err(Error);
    }
    let nonce = bytes[1..13].try_into().map_err(|_| Error)?;
    let length = u32::from_be_bytes(bytes[13..17].try_into().map_err(|_| Error)?);
    if usize::try_from(length).map_err(|_| Error)?.checked_add(33) != Some(bytes.len()) {
        return Err(Error);
    }
    Ok((bytes[0], nonce, &bytes[17..]))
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
    /// HKDF-SHA256 over the decoded existing master; no second bootstrap secret/keyring. The
    /// derivation is unchanged by the envelope version.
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
        self.seal_raw(identity, VERSION, request.bytes(), crate::util::random_bytes::<12>())
    }

    fn seal_raw(&self, identity: Identity, version: u8, plaintext: &[u8], nonce: [u8; 12]) -> Result<Envelope, Error> {
        let length = u32::try_from(plaintext.len()).map_err(|_| Error)?;
        let mut ciphertext = plaintext.to_vec();
        self.cipher()?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(identity.aad_for(version)),
                &mut ciphertext,
            )
            .map_err(|_| Error)?;
        let mut envelope = Vec::with_capacity(ciphertext.len().saturating_add(17));
        envelope.push(version);
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&length.to_be_bytes());
        envelope.extend_from_slice(&ciphertext);
        Ok(Envelope(Secret::new(envelope)))
    }

    /// Authenticates immutable row identity, then validates the original request without
    /// rebuilding it. A version-1 envelope's body is checked as version 1, then mapped once to
    /// the version-2 body and checked again. Any mismatch retains the stored evidence; there is
    /// no plaintext fallback.
    pub fn open(&self, identity: Identity, envelope: &Envelope, limit: usize) -> Result<FrozenRequest, Error> {
        let (version, nonce, ciphertext) = framing(envelope.bytes())?;
        if ciphertext.len() > limit.saturating_add(16) {
            return Err(Error);
        }
        let mut bytes = ciphertext.to_vec();
        let plaintext = self
            .cipher()?
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(identity.aad_for(version)),
                &mut bytes,
            )
            .map_err(|_| Error)?;
        let plaintext = Secret::new(plaintext.to_vec());
        if version == VERSION_1 {
            validate_v1(identity, plaintext.expose(), limit)?;
            return FrozenRequest::checked(identity, map_v1(identity, plaintext.expose())?, limit);
        }
        FrozenRequest::checked(identity, plaintext, limit)
    }
}

#[cfg(test)]
mod tests;
