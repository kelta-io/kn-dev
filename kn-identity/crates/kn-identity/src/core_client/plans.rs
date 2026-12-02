//! Core's operation-plan routes and the via-keyed principal read (kn-dev spec p8/06 R5(a), R12;
//! kn-protocol `openapi/internal/operation-plans.yaml`, `openapi/internal/tenancy.yaml`), each with
//! `KN_INTERNAL_TOKEN` and bounded by `identity.core-call.timeout-ms` (rule 8).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{CoreError, HttpCore, Principal};

/// `POST /internal/operation-plans/{id}/reservations`, as [`super::ROUTES`] names it.
pub const RESERVATIONS: &str = "/internal/operation-plans/{id}/reservations";
/// `POST /internal/operation-plans/{id}/outcomes`, as [`super::ROUTES`] names it.
pub const OUTCOMES: &str = "/internal/operation-plans/{id}/outcomes";
/// The cap of one answer (a `409` error document).
pub const MAX_ANSWER_BYTES: usize = 16 << 10;
/// At most this many error codes go with an outcome (kn-protocol `operation-plan.v1`
/// `$defs/outcome`).
pub const MAX_ERROR_CODES: usize = 20;
/// The longest error code an outcome carries.
pub const MAX_ERROR_CODE_CHARS: usize = 64;

/// The principal of `GET /internal/principals/{tenantId}/{userId}?via=<act.sub>`: the two-sided
/// meet of the caller and the install whose service principal is `via` (R5(a)).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViaPrincipal {
    /// The meet: `systemPermissions` are those both sides hold, `platformAdmin` is `false`.
    #[serde(flatten)]
    pub principal: Principal,
    /// The read-only meet: each passes a read only, never a write.
    #[serde(default)]
    pub read_only_system_permissions: Vec<String>,
    /// The install's service principal the answer was computed through.
    pub via: Uuid,
}

/// `POST …/reservations`'s body (kn-protocol `operation-plan.v1` `$defs/reservation`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reservation {
    /// The URL's tenant.
    pub tenant_id: Uuid,
    /// The person who sends the request.
    pub actor: Uuid,
    /// The request's `amr` (`oidc`, `pat`, …): core refuses anything but `oidc` (`session`).
    pub amr: String,
    /// The matched route's `operationId`.
    pub operation: String,
    /// The request digest of the request as parsed (`kn_service::operation_plan`).
    pub request_digest: String,
}

/// Core's answer to a reservation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reserved {
    /// `204`: the plan is `reserved` for this request.
    Reserved,
    /// `409 PLAN_MISMATCH`: `meta.reason` (`state`, `session`, `actor`, `operation`, `digest`).
    Mismatch {
        /// Core's `meta.reason`.
        reason: String,
    },
}

/// The `reason` a `409` carries, if it is a `PLAN_MISMATCH` with one.
fn mismatch_reason(bytes: &[u8]) -> Option<String> {
    let document: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let error = document.get("errors")?.as_array()?.first()?;
    if error.get("code")?.as_str()? != "PLAN_MISMATCH" {
        return None;
    }
    let reason = error.get("meta")?.get("reason")?.as_str()?;
    matches!(reason, "state" | "session" | "actor" | "operation" | "digest").then(|| reason.to_owned())
}

/// One bounded `POST` to core: the status and at most [`MAX_ANSWER_BYTES`] of the body.
async fn post(core: &HttpCore, path: &str, body: Vec<u8>, route: &'static str) -> Result<(u16, Vec<u8>), CoreError> {
    let url = core.url(path)?;
    let call = async {
        let mut response = core
            .client
            .post(url)
            .header("authorization", format!("Bearer {}", core.token.expose()))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| CoreError::Unavailable(e.to_string()))?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| CoreError::Unavailable(e.to_string()))?
        {
            if bytes.len() + chunk.len() > MAX_ANSWER_BYTES {
                return Err(CoreError::Unavailable(format!("answer over {MAX_ANSWER_BYTES} bytes")));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, bytes))
    };
    let result = match tokio::time::timeout(core.timeout.get(), call).await {
        Ok(result) => result,
        Err(_) => Err(CoreError::Unavailable("timed out".to_owned())),
    };
    if let Err(CoreError::Unavailable(error)) = &result {
        tracing::warn!(route, %error, metric = super::FAILURES_METRIC, "core call failed");
    }
    result
}

/// `POST /internal/operation-plans/{plan}/reservations`.
pub(crate) async fn reserve(core: &HttpCore, plan: Uuid, reservation: &Reservation) -> Result<Reserved, CoreError> {
    let body = serde_json::to_vec(reservation).map_err(|e| CoreError::Unavailable(e.to_string()))?;
    let (status, bytes) = post(
        core,
        &format!("/internal/operation-plans/{plan}/reservations"),
        body,
        RESERVATIONS,
    )
    .await?;
    match status {
        204 => Ok(Reserved::Reserved),
        409 => mismatch_reason(&bytes)
            .map(|reason| Reserved::Mismatch { reason })
            .ok_or_else(|| CoreError::Unavailable("409 without a PLAN_MISMATCH reason".to_owned())),
        status => Err(CoreError::Unavailable(format!("status {status}"))),
    }
}

/// `POST /internal/operation-plans/{plan}/outcomes`: the status and at most
/// [`MAX_ERROR_CODES`] codes, each at most [`MAX_ERROR_CODE_CHARS`].
pub(crate) async fn outcome(
    core: &HttpCore,
    plan: Uuid,
    tenant: Uuid,
    status: u16,
    codes: &[String],
) -> Result<(), CoreError> {
    let codes: Vec<&String> = codes
        .iter()
        .filter(|code| !code.is_empty() && code.chars().count() <= MAX_ERROR_CODE_CHARS)
        .take(MAX_ERROR_CODES)
        .collect();
    let body = serde_json::to_vec(&serde_json::json!({"tenantId": tenant, "status": status, "errorCodes": codes}))
        .map_err(|e| CoreError::Unavailable(e.to_string()))?;
    let (answer, _) = post(
        core,
        &format!("/internal/operation-plans/{plan}/outcomes"),
        body,
        OUTCOMES,
    )
    .await?;
    match answer {
        204 => Ok(()),
        status => Err(CoreError::Unavailable(format!("status {status}"))),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_mismatch_names_one_of_the_five_reasons() {
        let document = |code: &str, reason: &str| {
            serde_json::to_vec(
                &serde_json::json!({"errors": [{"status": "409", "code": code, "meta": {"reason": reason}}]}),
            )
            .unwrap()
        };
        for reason in ["state", "session", "actor", "operation", "digest"] {
            assert_eq!(
                mismatch_reason(&document("PLAN_MISMATCH", reason)).as_deref(),
                Some(reason)
            );
        }
        assert_eq!(mismatch_reason(&document("PLAN_MISMATCH", "other")), None);
        assert_eq!(mismatch_reason(&document("CONFLICT", "state")), None);
        assert_eq!(mismatch_reason(b"not json"), None);
    }

    #[test]
    fn a_via_principal_reads_the_read_only_meet() {
        let row = r#"{"userId":"00000000-0000-7000-8000-000000000002","tenantId":"00000000-0000-7000-8000-000000000001","email":"a@x.test","userType":"INTERNAL","status":"ACTIVE","statusChangedAt":"2026-01-01T00:00:00Z","systemPermissions":["API_ACCESS"],"readOnlySystemPermissions":["MANAGE_USERS"],"platformAdmin":false,"via":"00000000-0000-7000-8000-000000000009"}"#;
        let read: ViaPrincipal = serde_json::from_str(row).unwrap();
        assert_eq!(read.read_only_system_permissions, ["MANAGE_USERS"]);
        assert_eq!(read.principal.system_permissions, ["API_ACCESS"]);
        assert_eq!(read.via, Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_0009));
    }
}
