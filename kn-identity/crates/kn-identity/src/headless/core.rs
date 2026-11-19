//! Core's portal-signup routes (kn-dev spec p5/11 → Core's signup route, Activation, Cleanup), each
//! behind `KN_INTERNAL_TOKEN` and a `Kn-System-Call` with `sub` `kn-identity`
//! ([`crate::delivery::notify::Client::signed_post`]). [`SignupCore`] is the seam: kn-identity runs
//! [`HttpSignups`]; tests run a stand-in.

use std::time::Duration;

use futures::future::BoxFuture;
use jiff::Timestamp;
use serde::Deserialize;
use uuid::Uuid;

/// `POST /internal/tenants/{tenantId}/portal-signups`.
pub const CREATE: &str = "/internal/tenants/{tenantId}/portal-signups";
/// `POST /internal/tenants/{tenantId}/portal-signups/{userId}/activation`.
pub const ACTIVATION: &str = "/internal/tenants/{tenantId}/portal-signups/{userId}/activation";
/// `POST /internal/tenants/{tenantId}/portal-signups/expired`.
pub const EXPIRED: &str = "/internal/tenants/{tenantId}/portal-signups/expired";
/// The largest answer read: a small JSON object, or an error document.
const MAX_ANSWER_BYTES: usize = 16 * 1024;

/// What the signup work asks core for (kn-protocol `schemas/internal/portal-signup.v1`).
#[derive(Clone, Debug)]
pub struct NewSignup<'a> {
    /// The portal app.
    pub client_id: &'a str,
    /// The normalized address.
    pub email: &'a str,
    /// The request's names, trimmed; `None` when absent.
    pub first_name: Option<&'a str>,
    /// See `first_name`.
    pub last_name: Option<&'a str>,
    /// now + `identity.portal-signup.ttl-seconds`.
    pub expires_at: Timestamp,
}

/// Core's `201` or `200`: the signup user and its subject generation after the write.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signed {
    /// The signup user.
    pub user_id: Uuid,
    /// p2/17's tuple after the write: the generation the link is minted against.
    pub subject_generation: String,
}

/// Why core refused a signup (its `409` codes), or did not answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// `QUOTA_EXCEEDED`: the portal seat limit.
    SeatLimit,
    /// `PORTAL_SIGNUP_PENDING_LIMIT`.
    PendingLimit,
    /// `PORTAL_SIGNUP_EMAIL_TAKEN`: a user that is not a signup user has the address.
    EmailTaken,
    /// `PORTAL_SIGNUP_OFF`: the app has no `selfSignup` (or its profile no longer qualifies).
    SignupOff,
    /// Unreachable, late, or any other answer.
    Unavailable,
}

/// Activation's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activation {
    /// `200`: the user's subject generation after activation; `activated` when this call wrote
    /// it (so `portal-signup.completed` is recorded once).
    Active {
        /// The new generation, which the redemption compares.
        subject_generation: String,
        /// Whether this call activated the user (a retry after a crash answers `false`).
        activated: bool,
    },
    /// `404` or `409`: the link is revoked `ineligible`.
    Ineligible,
    /// Unreachable or any other answer: `503`, the link stays open.
    Unavailable,
}

/// One cleanup call's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct Expired {
    /// Signups anonymized by this call.
    pub anonymized: u64,
    /// Whether more expired signups wait.
    pub more: bool,
}

/// Core's portal-signup routes.
pub trait SignupCore: Send + Sync {
    /// Creates or resets a signup user.
    fn create<'a>(
        &'a self,
        tenant: Uuid,
        signup: &'a NewSignup<'a>,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<Signed, Refused>>;

    /// Activates `user` when it is still the signup user the link was minted for.
    fn activate<'a>(
        &'a self,
        tenant: Uuid,
        user: Uuid,
        email: &'a str,
        client_id: &'a str,
        subject_generation: &'a str,
        timeout: Duration,
    ) -> BoxFuture<'a, Activation>;

    /// Anonymizes up to the cleanup batch of the tenant's expired signups.
    fn expired(&self, tenant: Uuid, timeout: Duration) -> BoxFuture<'_, Result<Expired, ()>>;
}

/// [`SignupCore`] over core's internal listener.
#[derive(Debug)]
pub struct HttpSignups {
    client: crate::delivery::notify::Client,
}

impl HttpSignups {
    /// Over `client`, the system-call client of core's internal base.
    pub fn new(client: crate::delivery::notify::Client) -> Self {
        Self { client }
    }
}

fn path(template: &str, tenant: Uuid, user: Option<Uuid>) -> String {
    let path = template.replace("{tenantId}", &tenant.hyphenated().to_string());
    match user {
        Some(user) => path.replace("{userId}", &user.hyphenated().to_string()),
        None => path,
    }
}

/// The `code` of the first error of a JSON:API error document, or of a bare `{code}` object.
fn error_code(bytes: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let code = value
        .get("errors")
        .and_then(|errors| errors.get(0))
        .and_then(|error| error.get("code"))
        .or_else(|| value.get("code"))?;
    code.as_str().map(str::to_owned)
}

/// Core's `409` code as a refusal.
pub fn refusal_of(code: Option<&str>) -> Refused {
    match code {
        Some("QUOTA_EXCEEDED") => Refused::SeatLimit,
        Some("PORTAL_SIGNUP_PENDING_LIMIT") => Refused::PendingLimit,
        Some("PORTAL_SIGNUP_EMAIL_TAKEN") => Refused::EmailTaken,
        Some("PORTAL_SIGNUP_OFF") => Refused::SignupOff,
        _ => Refused::Unavailable,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Activated {
    subject_generation: String,
    #[serde(default = "yes")]
    activated: bool,
}

fn yes() -> bool {
    true
}

impl SignupCore for HttpSignups {
    fn create<'a>(
        &'a self,
        tenant: Uuid,
        signup: &'a NewSignup<'a>,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<Signed, Refused>> {
        Box::pin(async move {
            let mut body = serde_json::json!({
                "clientId": signup.client_id,
                "email": signup.email,
                "expiresAt": signup.expires_at.to_string(),
            });
            if let Some(first) = signup.first_name {
                body["firstName"] = first.into();
            }
            if let Some(last) = signup.last_name {
                body["lastName"] = last.into();
            }
            let body = serde_json::to_vec(&body).map_err(|_| Refused::Unavailable)?;
            let (status, bytes) = self
                .client
                .signed_post(&path(CREATE, tenant, None), tenant, body, MAX_ANSWER_BYTES, timeout)
                .await
                .map_err(|_| Refused::Unavailable)?;
            match status {
                200 | 201 => serde_json::from_slice(&bytes).map_err(|_| Refused::Unavailable),
                409 => Err(refusal_of(error_code(&bytes).as_deref())),
                _ => Err(Refused::Unavailable),
            }
        })
    }

    fn activate<'a>(
        &'a self,
        tenant: Uuid,
        user: Uuid,
        email: &'a str,
        client_id: &'a str,
        subject_generation: &'a str,
        timeout: Duration,
    ) -> BoxFuture<'a, Activation> {
        Box::pin(async move {
            let body = serde_json::json!({
                "email": email,
                "clientId": client_id,
                "subjectGeneration": subject_generation,
            });
            let Ok(body) = serde_json::to_vec(&body) else {
                return Activation::Unavailable;
            };
            let answered = self
                .client
                .signed_post(
                    &path(ACTIVATION, tenant, Some(user)),
                    tenant,
                    body,
                    MAX_ANSWER_BYTES,
                    timeout,
                )
                .await;
            match answered {
                Ok((200, bytes)) => match serde_json::from_slice::<Activated>(&bytes) {
                    Ok(done) => Activation::Active {
                        subject_generation: done.subject_generation,
                        activated: done.activated,
                    },
                    Err(_) => Activation::Unavailable,
                },
                Ok((404 | 409, _)) => Activation::Ineligible,
                _ => Activation::Unavailable,
            }
        })
    }

    fn expired(&self, tenant: Uuid, timeout: Duration) -> BoxFuture<'_, Result<Expired, ()>> {
        Box::pin(async move {
            let (status, bytes) = self
                .client
                .signed_post(
                    &path(EXPIRED, tenant, None),
                    tenant,
                    b"{}".to_vec(),
                    MAX_ANSWER_BYTES,
                    timeout,
                )
                .await
                .map_err(drop)?;
            if status != 200 {
                return Err(());
            }
            serde_json::from_slice(&bytes).map_err(drop)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_codes_map_onto_reasons() {
        assert_eq!(refusal_of(Some("QUOTA_EXCEEDED")), Refused::SeatLimit);
        assert_eq!(refusal_of(Some("PORTAL_SIGNUP_PENDING_LIMIT")), Refused::PendingLimit);
        assert_eq!(refusal_of(Some("PORTAL_SIGNUP_EMAIL_TAKEN")), Refused::EmailTaken);
        assert_eq!(refusal_of(Some("PORTAL_SIGNUP_OFF")), Refused::SignupOff);
        assert_eq!(refusal_of(Some("SOMETHING_ELSE")), Refused::Unavailable);
        assert_eq!(refusal_of(None), Refused::Unavailable);
        assert_eq!(
            error_code(br#"{"errors":[{"status":"409","code":"PORTAL_SIGNUP_OFF"}]}"#).as_deref(),
            Some("PORTAL_SIGNUP_OFF")
        );
        assert_eq!(
            error_code(br#"{"code":"QUOTA_EXCEEDED"}"#).as_deref(),
            Some("QUOTA_EXCEEDED")
        );
    }
}
