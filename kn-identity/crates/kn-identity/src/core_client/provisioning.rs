//! Just-in-time provisioning (kn-dev spec p5/07): what kn-identity reads of a provider's
//! `provisioning` (only which call to make and which claim pointers to send: core evaluates the
//! rules from its own row) and the call `POST /internal/tenants/{tenantId}/federated-users`
//! (kn-protocol `openapi/internal/federated-users.yaml`), bounded by `identity.core-call.timeout-ms`.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::HttpCore;

/// The route, as [`super::ROUTES`] names it.
pub const FEDERATED_USERS: &str = "/internal/tenants/{tenantId}/federated-users";

/// The cap of one answer (a user object, or an error envelope).
pub const MAX_ANSWER_BYTES: usize = 64 << 10;

/// At most this many claim pointers are sent (kn-protocol `federated-user.v1` `claims`).
pub const MAX_CLAIMS: usize = 71;
/// A claim string's length bounds, in characters.
const MAX_CLAIM_CHARS: usize = 1024;
/// A claim array's length bound.
const MAX_CLAIM_ITEMS: usize = 500;

/// A provider's `provisioning` (kn-protocol `identity/oidc-provider-provisioning.v1`), as far as
/// kn-identity reads it. Unknown members are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provisioning {
    /// Whether a verified first sign-in that matches no user creates one.
    pub create: bool,
    /// Whether the rules run again at each sign-in of a linked user.
    pub reapply: bool,
    /// The conditions every create and reapply must meet.
    #[serde(default)]
    pub require: Vec<Condition>,
    /// The profile rules.
    #[serde(default)]
    pub profile: ProfileRules,
    /// The users fields each claim pointer maps to.
    #[serde(default = "default_attributes")]
    pub attributes: BTreeMap<String, String>,
    /// Where a created user is placed (kn-dev spec p10/14 R5): only the claim pointer is read.
    #[serde(default)]
    pub placement: Option<Placement>,
}

/// `placement`: only the claim pointer of `by: claim` is read here.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Placement {
    /// The claim pointer, with `by: claim`.
    #[serde(default)]
    pub claim: Option<String>,
}

/// A condition, or a rule's condition: only its claim pointer is read here.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Condition {
    /// The claim pointer.
    pub claim: String,
}

/// `profile`: only the rules' claim pointers are read here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ProfileRules {
    /// The rules, in order.
    #[serde(default)]
    pub rules: Vec<Condition>,
}

/// The schema's default `attributes`.
fn default_attributes() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("firstName".to_owned(), "/given_name".to_owned()),
        ("lastName".to_owned(), "/family_name".to_owned()),
    ])
}

impl Provisioning {
    /// Every claim pointer the provisioning names (`require`, `profile.rules`, `attributes`),
    /// sorted and once each.
    pub fn pointers(&self) -> BTreeSet<&str> {
        self.require
            .iter()
            .chain(&self.profile.rules)
            .map(|c| c.claim.as_str())
            .chain(self.attributes.values().map(String::as_str))
            .chain(self.placement.iter().filter_map(|p| p.claim.as_deref()))
            .collect()
    }

    /// The claim value of each named pointer in the verified ID token's `payload`, and no other:
    /// a string, or an array of strings, within the contract's bounds; an absent claim, or one of
    /// another form, is left out. At most [`MAX_CLAIMS`] pointers.
    pub fn claims(&self, payload: &Map<String, Value>) -> Map<String, Value> {
        let root = Value::Object(payload.clone());
        self.pointers()
            .into_iter()
            .take(MAX_CLAIMS)
            .filter_map(|pointer| {
                let value = root.pointer(pointer)?;
                sendable(value).then(|| (pointer.to_owned(), value.clone()))
            })
            .collect()
    }
}

fn text_ok(text: &str) -> bool {
    let chars = text.chars().count();
    (1..=MAX_CLAIM_CHARS).contains(&chars)
}

/// A claim value the contract carries: a string, or an array of 1–500 strings, each 1–1024
/// characters.
fn sendable(value: &Value) -> bool {
    match value {
        Value::String(text) => text_ok(text),
        Value::Array(items) => {
            (1..=MAX_CLAIM_ITEMS).contains(&items.len()) && items.iter().all(|item| item.as_str().is_some_and(text_ok))
        }
        _ => false,
    }
}

/// `mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// A first sign-in that matched no user.
    Create,
    /// A linked user's sign-in.
    Reapply,
    /// A first sign-in of an identity whose verified email matches a `PENDING_ACTIVATION` user
    /// (kn-dev spec p10/14 R2): core makes the user `ACTIVE`.
    Activate,
}

/// The request body (kn-protocol `federated-user.v1` `$defs/request`). Core never receives `sub`:
/// only its SHA-256.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    /// `create` or `reapply`.
    pub mode: Mode,
    /// The `oidc-providers` row's name.
    pub provider: String,
    /// The state's issuer.
    pub issuer: String,
    /// The lower-case hex SHA-256 of `sub` (UTF-8).
    pub subject_sha256: String,
    /// Create: the verified email.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Reapply: the linked user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<Uuid>,
    /// Create: `true` only when the ID token said `email_verified: true` (kn-dev spec p5/03 C9,
    /// review finding 6); absent otherwise, so an `asserted` provider's user starts unverified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_verified: Option<bool>,
    /// The named claims' values.
    pub claims: Map<String, Value>,
}

/// The lower-case hex SHA-256 of `subject`.
pub fn subject_sha256(subject: &str) -> String {
    crate::util::sha256(subject.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What core did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Create: the user was created.
    Created,
    /// Create: the receipt of this identity names the user; nothing was written.
    Existing,
    /// Reapply: the user was changed.
    Updated,
    /// Reapply: nothing differed.
    Unchanged,
}

/// The answer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provisioned {
    /// What core did.
    pub outcome: Outcome,
    /// The user.
    pub user: User,
    /// (kn-dev spec p9/09 R16, R17) A node-bound provider's answer: the email domain's node.
    #[serde(default)]
    pub org_node: Option<Uuid>,
    /// (kn-dev spec p9/09 R16, R17) The user's assignment at `org_node`, if any.
    #[serde(default)]
    pub assignment: Option<Uuid>,
}

/// The answered user (the user-lookup object plus `status`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    /// The user.
    pub user_id: Uuid,
    /// The email.
    pub email: String,
    /// The profile, or none (`PENDING_ACTIVATION`).
    #[serde(default)]
    pub profile_id: Option<Uuid>,
    /// The profile's name.
    #[serde(default)]
    pub profile_name: Option<String>,
    /// `INTERNAL`.
    pub user_type: String,
    /// The display name.
    pub display_name: String,
    /// The first name.
    #[serde(default)]
    pub first_name: Option<String>,
    /// The last name.
    #[serde(default)]
    pub last_name: Option<String>,
    /// The user's last change.
    pub updated_at: Timestamp,
    /// When `status` last changed.
    pub status_changed_at: Timestamp,
    /// `ACTIVE`, `INACTIVE`, `LOCKED` or `PENDING_ACTIVATION`.
    pub status: String,
    /// `users.emailVerifiedAt` is set (kn-dev spec p5/03 C9). Absent: `false`.
    #[serde(default)]
    pub email_verified: bool,
}

impl User {
    /// The user as a lookup match.
    pub fn login_match(&self) -> super::LoginMatch {
        super::LoginMatch {
            user_id: self.user_id,
            email: self.email.clone(),
            profile_id: self.profile_id,
            profile_name: self.profile_name.clone(),
            user_type: self.user_type.clone(),
            display_name: self.display_name.clone(),
            first_name: self.first_name.clone(),
            last_name: self.last_name.clone(),
            updated_at: Some(self.updated_at),
            status_changed_at: self.status_changed_at,
            email_verified: self.email_verified,
            // The step reads the live assignments itself (kn-dev spec p9/02 R11).
            assignments: Vec::new(),
        }
    }
}

/// Why the call did not answer a user.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProvisionError {
    /// A `404` or `409` with its error code (`meta.claim` on `PROVISIONING_CONDITION`).
    #[error("refused: {status} {code}")]
    Refused {
        /// The status.
        status: u16,
        /// `errors[0].code`.
        code: String,
        /// `errors[0].meta.claim`.
        claim: Option<String>,
    },
    /// Unreachable, over the timeout or the cap, unreadable, or any other answer.
    #[error("unavailable: {0}")]
    Unavailable(String),
}

#[derive(Deserialize)]
struct Envelope {
    errors: Vec<ErrorObject>,
}

#[derive(Deserialize)]
struct ErrorObject {
    code: Option<String>,
    #[serde(default)]
    meta: Option<Map<String, Value>>,
}

/// A refusal's code and claim from a JSON:API error envelope; `None` when it has no code.
pub(crate) fn refusal(status: u16, body: &[u8]) -> Option<ProvisionError> {
    let envelope: Envelope = serde_json::from_slice(body).ok()?;
    let first = envelope.errors.into_iter().next()?;
    let claim = first
        .meta
        .as_ref()
        .and_then(|m| m.get("claim"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(ProvisionError::Refused {
        status,
        code: first.code?,
        claim,
    })
}

/// `POST /internal/tenants/{tenant}/federated-users` over HTTP.
pub(crate) async fn provision(core: &HttpCore, tenant: Uuid, request: &Request) -> Result<Provisioned, ProvisionError> {
    let url = core
        .url(&format!("/internal/tenants/{tenant}/federated-users"))
        .map_err(|e| ProvisionError::Unavailable(e.to_string()))?;
    let body = serde_json::to_vec(request).map_err(|e| ProvisionError::Unavailable(e.to_string()))?;
    let call = async {
        let mut response = core
            .client
            .post(url)
            .header("authorization", format!("Bearer {}", core.token.expose()))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| ProvisionError::Unavailable(e.to_string()))?;
        let status = response.status().as_u16();
        let mut bytes = bytes::BytesMut::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| ProvisionError::Unavailable(e.to_string()))?
        {
            if bytes.len() + chunk.len() > MAX_ANSWER_BYTES {
                return Err(ProvisionError::Unavailable(format!(
                    "answer over {MAX_ANSWER_BYTES} bytes"
                )));
            }
            bytes.extend_from_slice(&chunk);
        }
        match status {
            200 => serde_json::from_slice::<Provisioned>(&bytes)
                .map_err(|_| ProvisionError::Unavailable("unreadable answer".to_owned())),
            404 | 409 => Err(refusal(status, &bytes)
                .unwrap_or_else(|| ProvisionError::Unavailable(format!("status {status} without a code")))),
            status => Err(ProvisionError::Unavailable(format!("status {status}"))),
        }
    };
    let result = match tokio::time::timeout(core.timeout.get(), call).await {
        Ok(Ok(answer)) if request.user_id.is_none_or(|id| id == answer.user.user_id) => Ok(answer),
        Ok(Ok(_)) => Err(ProvisionError::Unavailable("another user's answer".to_owned())),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(ProvisionError::Unavailable("timed out".to_owned())),
    };
    if let Err(ProvisionError::Unavailable(error)) = &result {
        tracing::warn!(route = FEDERATED_USERS, %error, metric = super::FAILURES_METRIC, "core call failed");
    }
    result
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn provisioning(value: Value) -> Provisioning {
        serde_json::from_value(value).unwrap()
    }

    /// kn-dev spec p5/07 → Route: only the named claims, of the contract's forms, are sent.
    #[test]
    fn claims_are_only_the_named_pointers() {
        let p = provisioning(json!({
            "create": true, "reapply": false, "emailDomains": ["example.test"],
            "require": [{"claim": "/hd", "oneOf": ["example.test"]}],
            "profile": {"rules": [{"claim": "/realm_access/roles", "oneOf": ["a"], "profile": "P"}], "default": null},
            "attributes": {"firstName": "/given_name", "locale": "/locale"},
        }));
        assert_eq!(
            p.pointers().into_iter().collect::<Vec<_>>(),
            ["/given_name", "/hd", "/locale", "/realm_access/roles"]
        );
        let payload = json!({
            "sub": "s", "email": "a@example.test", "hd": "example.test", "given_name": "Ada",
            "realm_access": {"roles": ["a", "b"]}, "locale": 7, "groups": ["x"],
        });
        let claims = p.claims(payload.as_object().unwrap());
        assert_eq!(
            Value::Object(claims),
            json!({"/given_name": "Ada", "/hd": "example.test", "/realm_access/roles": ["a", "b"]})
        );
    }

    /// The schema's default `attributes` names `given_name` and `family_name`.
    #[test]
    fn attributes_default_to_the_names() {
        let p = provisioning(json!({"create": true, "reapply": true, "profile": {"default": null}}));
        assert_eq!(
            p.pointers().into_iter().collect::<Vec<_>>(),
            ["/family_name", "/given_name"]
        );
    }

    #[test]
    fn out_of_bounds_values_are_left_out() {
        assert!(!sendable(&json!("")));
        assert!(!sendable(&json!("x".repeat(1025))));
        assert!(sendable(&json!("x".repeat(1024))));
        assert!(!sendable(&json!([])));
        assert!(!sendable(&json!(["a", 1])));
        assert!(!sendable(&json!(vec!["a"; 501])));
        assert!(!sendable(&json!(true)));
        assert!(!sendable(&json!({"a": "b"})));
    }

    #[test]
    fn the_subject_hash_is_lower_hex() {
        assert_eq!(
            subject_sha256("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_refusal_carries_its_code_and_claim() {
        let body = br#"{"errors":[{"status":"409","code":"PROVISIONING_CONDITION","meta":{"claim":"/groups"}}]}"#;
        assert_eq!(
            refusal(409, body),
            Some(ProvisionError::Refused {
                status: 409,
                code: "PROVISIONING_CONDITION".to_owned(),
                claim: Some("/groups".to_owned()),
            })
        );
        assert_eq!(refusal(409, b"{}"), None);
    }
}
