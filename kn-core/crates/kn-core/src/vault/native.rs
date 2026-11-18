//! A module-owned credential type's test, run by its owner (kn-dev spec p4/07 C23; spec p3/05
//! C17). **Security path** (the vault, CODEOWNERS).
//!
//! A `credential-types` row owned by `module:<id>` with `testable: true` is tested by that module
//! when it is a distribution module with a native capability: core opens the credential in the
//! vault (tx1, as before) and sends `POST {native address}/credential-tests/{type}` as a native
//! call ([`core_modules::native`]): signed for `kn-native://<id>`, not through `kn-egress`, no
//! `Kn-Access-Token`. A `platform` credential's test is the one platform-scope call: no tenant
//! claims, `scope: "platform"`. The body (kn-protocol `credential-test-call.v1`) is the type's key,
//! the credential's properties, the opened secret and `timeoutMs`; it is built here, sent and
//! dropped, and neither it nor the answer is logged. The deadline is the test's own `timeoutMs`
//! plus [`SLACK`] (rule 8); at most [`MAX_ANSWER`] bytes are read. A module that is not admitted
//! (kn-dev spec p4/07 C17: no distribution version with a native capability, no address in this
//! process, a tenant that is not `ACTIVE`), any transport failure, a status other than `200` and
//! a malformed answer are [`Unavailable`]: the test answers `503` and no row is recorded.

use std::time::Duration;

use core_modules::call::Body;
use core_modules::native::{self, Capability, NativeClient, NativeRequest, Scope};
use core_tenancy::TenantRegistry;
use core_vault::SecretValue;
use http::Method;
use kn_config::Secret;
use kn_db::Db;
use kn_settings::Settings;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::credential_test::Outcome;

/// Time beyond the test's own timeout for the owner to answer.
pub(crate) const SLACK: Duration = Duration::from_secs(5);

/// The most answer bytes read: the answer has three short members.
pub(crate) const MAX_ANSWER: usize = 4096;

/// The owner could not run the test.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("the credential type's owner cannot run its test")]
pub(crate) struct Unavailable;

/// Whom a test is for: a tenant's credential, or a platform credential (the platform-scope call).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TestScope {
    /// A tenant's credential.
    Tenant(Uuid),
    /// A platform credential.
    Platform,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    status: String,
    code: String,
    #[allow(dead_code)] // core measures its own duration
    duration_ms: u64,
}

/// The owners' side of the tests: the native call client, the registry reads and the tenants.
#[derive(Clone)]
pub(crate) struct Owners {
    native: Option<NativeClient>,
    db: Db,
    tenants: TenantRegistry,
    settings: Settings,
}

impl std::fmt::Debug for Owners {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Owners")
            .field("native", &self.native)
            .finish_non_exhaustive()
    }
}

/// The body of a test (kn-protocol `credential-test-call.v1`): the type, the properties, the
/// opened secret and the deadline.
pub(crate) fn body(
    credential_type: &str,
    properties: &Value,
    secret: &SecretValue,
    timeout_ms: u64,
) -> Secret<Vec<u8>> {
    let object = |value: &Value| if value.is_object() { value.clone() } else { json!({}) };
    let body = json!({
        "credentialType": credential_type,
        "properties": object(properties),
        "secret": object(secret.expose()),
        "timeoutMs": timeout_ms,
    });
    let bytes = Secret::new(body.to_string().into_bytes());
    drop(body);
    bytes
}

/// The test's outcome from the owner's `200` body: `{status, code, durationMs}` whose status is
/// the code's (`PASSED` for `OK`, else `FAILED`).
pub(crate) fn outcome(body: &[u8]) -> Result<Outcome, Unavailable> {
    let answer: Answer = serde_json::from_slice(body).map_err(|_| Unavailable)?;
    let code = super::credential_test::known_code(&answer.code);
    let expected = if code == "OK" { "PASSED" } else { "FAILED" };
    if answer.status != expected {
        return Err(Unavailable);
    }
    Ok(Outcome::of(code))
}

impl Owners {
    /// The owners reached by `native` (none: every owner's test is `503`).
    pub(crate) fn new(native: Option<NativeClient>, db: Db, tenants: TenantRegistry, settings: Settings) -> Self {
        Self {
            native,
            db,
            tenants,
            settings,
        }
    }

    /// Runs the test of a `credential_type` credential owned by `module_id`, with `properties`
    /// and `secret`, within `timeout_ms`.
    pub(crate) async fn test(
        &self,
        module_id: &str,
        credential_type: &str,
        scope: TestScope,
        properties: &Value,
        secret: &SecretValue,
        timeout_ms: u64,
    ) -> Result<Outcome, Unavailable> {
        let version = native::distribution_in(&self.db, module_id).await.map_err(|error| {
            tracing::warn!(%error, "a credential test could not read the registry");
            Unavailable
        })?;
        native::admit(self.native.as_ref(), version.as_ref(), module_id, Capability::Any).map_err(|_| Unavailable)?;
        let client = self.native.as_ref().ok_or(Unavailable)?;
        let tenant = match scope {
            TestScope::Tenant(id) => {
                let tenant = kn_db::TenantId::from_uuid(id)
                    .ok()
                    .and_then(|id| self.tenants.get(id))
                    .filter(|tenant| tenant.is_routable())
                    .ok_or(Unavailable)?;
                Some(tenant)
            }
            TestScope::Platform => None,
        };
        let scope = match &tenant {
            Some(tenant) => Scope::Tenant {
                id: tenant.id.as_uuid(),
                slug: &tenant.slug,
            },
            None => Scope::Platform,
        };
        let bytes = body(credential_type, properties, secret, timeout_ms);
        let path = format!("/credential-tests/{credential_type}");
        let request = NativeRequest {
            module_id,
            scope,
            method: Method::POST,
            path: &path,
            query: None,
            body: Some(Body {
                content_type: "application/json",
                bytes: bytes.expose().clone().into(),
            }),
            idempotency_key: None,
            caller: None,
            traceparent: None,
            route: None,
            headers: Vec::new(),
        };
        drop(bytes);
        let limit = Duration::from_millis(timeout_ms) + SLACK;
        let connect = core_modules::health::Breaker::read(&self.settings.platform()).connect;
        let limits = kn_egress::Limits {
            connect: connect.min(limit),
            total: limit,
            max_body: MAX_ANSWER,
        };
        let response = tokio::time::timeout(limit + Duration::from_secs(1), client.send(request, limits))
            .await
            .map_err(|_| Unavailable)?
            .map_err(|_| Unavailable)?;
        if response.status.as_u16() != 200 {
            return Err(Unavailable);
        }
        outcome(&response.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_the_codes_status() {
        assert_eq!(
            outcome(br#"{"status": "PASSED", "code": "OK", "durationMs": 412}"#).unwrap(),
            Outcome::of("OK")
        );
        assert_eq!(
            outcome(br#"{"status": "FAILED", "code": "TLS_REQUIRED", "durationMs": 0}"#).unwrap(),
            Outcome::of("TLS_REQUIRED")
        );
        assert_eq!(
            outcome(br#"{"status": "FAILED", "code": "SOMETHING", "durationMs": 0}"#).unwrap(),
            Outcome::of("UNEXPECTED_ANSWER")
        );
        assert!(outcome(br#"{"status": "PASSED", "code": "REJECTED", "durationMs": 0}"#).is_err());
        assert!(outcome(br#"{"status": "PASSED", "code": "OK", "durationMs": 0, "reply": "x"}"#).is_err());
        assert!(outcome(b"").is_err());
    }

    #[test]
    fn the_body_is_the_contracts() {
        let secret: SecretValue = Secret::new(json!({"password": "pw"}));
        let bytes = body("smtp-login", &json!({"host": "smtp.example.com"}), &secret, 10_000);
        let sent: Value = serde_json::from_slice(bytes.expose()).unwrap();
        assert_eq!(
            sent,
            json!({
                "credentialType": "smtp-login",
                "properties": {"host": "smtp.example.com"},
                "secret": {"password": "pw"},
                "timeoutMs": 10_000,
            })
        );
        let empty = body("x-type", &Value::Null, &secret, 1000);
        let sent: Value = serde_json::from_slice(empty.expose()).unwrap();
        assert_eq!(sent["properties"], json!({}));
    }
}
