//! The MFA ticket (kn-dev spec p5/05 C6): `KN_IDENTITY_TICKETS`, key `m.<sha256(ticket)>`, TTL
//! `identity.authorize.pending-ttl-seconds`. The ticket itself (32 random bytes, base64url, the
//! pages' hidden field `mfa_request`) is never stored: only its hash names the key.

use jiff::Timestamp;
use kn_config::Secret;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::oidc::{PENDING_OVERHEAD_BYTES, Pending};
use crate::settings::Values;
use crate::store::kv::Expires;
use crate::util::sha256_hex;

/// What a ticket value holds beyond its pending request: the ids, the login, the sealed seed, a
/// federated identity, the binding and the expiry.
pub const TICKET_OVERHEAD_BYTES: usize = 2048;

/// The key of `ticket`: `m.<sha256(ticket)>`.
pub fn key(ticket: &str) -> String {
    format!("m.{}", hash(ticket))
}

/// The hex SHA-256 of `ticket`: the key's suffix, and part of an enrolment seed's AAD.
pub fn hash(ticket: &str) -> String {
    sha256_hex(ticket.as_bytes())
}

/// The largest ticket value of `values`' pending request.
pub fn max_bytes(values: &Values) -> usize {
    values.max_request_bytes() + PENDING_OVERHEAD_BYTES + TICKET_OVERHEAD_BYTES
}

/// The step a ticket is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    /// The user is enrolled: a TOTP or recovery code (C7).
    Challenge,
    /// The user enrols (C8): the ticket holds the sealed seed.
    Enrol,
    /// The enrolment committed; the codes page was shown (C8 → continuation).
    Codes,
}

/// A sealed enrolment seed, AAD `tenant ‖ user ‖ ticket hash` (C6).
#[derive(Clone)]
pub struct SealedSeed {
    /// Nonce, ciphertext and tag.
    pub bytes: Secret<Vec<u8>>,
    /// The sealing key's id.
    pub key_id: String,
}

impl std::fmt::Debug for SealedSeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedSeed")
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

/// The federated part of a sign-in whose step is due (C6): the identity it signs in with and its
/// link, written only by the completion.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Federated {
    /// The `oidc-providers` row's name.
    pub provider: String,
    /// The IdP's issuer.
    pub issuer: String,
    /// The IdP's `sub`.
    pub subject: String,
    /// The ID token's `auth_time`, or the callback's time.
    pub auth_time: Timestamp,
    /// `sign-in.succeeded`'s `provisioned` (kn-dev spec p5/07).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provisioned: Option<String>,
    /// (kn-dev spec p10/14) The ID token's `sid` and the provider's cap, for the session.
    #[serde(default, skip_serializing_if = "crate::federation::Upstream::is_empty")]
    pub upstream: crate::federation::Upstream,
    /// An existing link, re-read by the completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Uuid>,
    /// A pending link's `via` (`verified-email` or `confirm-password`), written by the completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// A ticket in `KN_IDENTITY_TICKETS` (`m.<sha256(ticket)>`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MfaTicket {
    /// The tenant.
    pub tenant_id: Uuid,
    /// The user.
    pub user_id: Uuid,
    /// The user's email at sign-in (core's lookup of the completion).
    pub login: String,
    /// The `auth-methods` row that succeeded.
    pub method: String,
    /// Its kind (`password` or `oidc`).
    pub method_kind: String,
    /// (kn-dev spec p9/09 R34) Its id: the completion finds this row again, never another of the
    /// same name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method_id: Option<Uuid>,
    /// The step.
    pub step: Step,
    /// The factor (a challenge, a continuation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factor_id: Option<Uuid>,
    /// The enrolment's sealed seed (an enrolment only).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "sealed")]
    pub seed: Option<SealedSeed>,
    /// The pending authorization request the sign-in took.
    pub pending: Pending,
    /// The SHA-256 of the browser's cookie: only that browser may post the pages.
    pub binding: String,
    /// The credential epoch of the password check (method `password`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_epoch: Option<i64>,
    /// A password change still due after the step (C6 → Order): `false` forced, `true` expired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then_change: Option<bool>,
    /// A federated sign-in's identity and link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub federation: Option<Federated>,
    /// Wrong enrolment codes so far (C8).
    #[serde(default)]
    pub failures: u32,
    /// The end.
    pub expires_at: Timestamp,
}

impl Expires for MfaTicket {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// The ticket's sealed seed as base64url text: ciphertext, bound by its AAD to the ticket.
mod sealed {
    use super::SealedSeed;
    use kn_config::Secret;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Wire {
        sealed: String,
        key_id: String,
    }

    #[allow(clippy::ref_option)]
    pub(super) fn serialize<S: Serializer>(value: &Option<SealedSeed>, serializer: S) -> Result<S::Ok, S::Error> {
        value
            .as_ref()
            .map(|seed| Wire {
                sealed: crate::util::b64url(seed.bytes.expose()),
                key_id: seed.key_id.clone(),
            })
            .serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<SealedSeed>, D::Error> {
        let wire = Option::<Wire>::deserialize(deserializer)?;
        wire.map(|w| {
            crate::util::b64url_decode(&w.sealed)
                .map(|bytes| SealedSeed {
                    bytes: Secret::new(bytes),
                    key_id: w.key_id,
                })
                .ok_or_else(|| serde::de::Error::custom("sealed seed"))
        })
        .transpose()
    }
}
