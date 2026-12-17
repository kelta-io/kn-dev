//! Core's impersonation decision (kn-dev spec p10/14 R40): `POST
//! /internal/tenants/{tenantId}/impersonation-checks` (kn-protocol
//! `openapi/internal/impersonation-checks.yaml`), with `KN_INTERNAL_TOKEN` and bounded by
//! `identity.core-call.timeout-ms`. Core answers `200` with the target's binding, or refuses with a
//! JSON:API error: kn-identity re-emits the refusal's status and code and decides nothing itself.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::HttpCore;

/// The route, as [`super::ROUTES`] names it.
pub const IMPERSONATION_CHECKS: &str = "/internal/tenants/{tenantId}/impersonation-checks";

/// The cap of one answer (the target, or an error envelope).
pub const MAX_ANSWER_BYTES: usize = 16 << 10;

/// The staff user and the binding of the request's credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    /// The staff user.
    pub user_id: Uuid,
    /// The credential's bound node (`nid`).
    pub node: Uuid,
    /// The credential's bound assignment (`aid`).
    pub assignment: Uuid,
}

/// The user to act as, and optionally the assignment to bind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    /// The target.
    pub user_id: Uuid,
    /// The target's assignment, else core picks the most recently used live one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment: Option<Uuid>,
}

/// One check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    /// The staff user.
    pub actor: Actor,
    /// The target.
    pub target: Target,
    /// `read-only` or `read-write`.
    pub mode: &'static str,
}

/// The target as core reads it: what the token's claims are minted from.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllowedTarget {
    /// The target.
    pub user_id: Uuid,
    /// `INTERNAL` or `PORTAL`.
    pub user_type: String,
    /// The bound node.
    pub org_node: Uuid,
    /// The bound assignment.
    pub assignment: Uuid,
    /// The target's profile at that assignment.
    pub profile_id: Uuid,
    /// Its name.
    pub profile_name: String,
}

/// Core's allow.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Allowed {
    /// Always true; a `200` without it is unreadable.
    pub allow: bool,
    /// The target's binding.
    pub target: AllowedTarget,
    /// The mode core decided on.
    pub mode: String,
}

/// Why a check did not allow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckError {
    /// Core refused: the status, the error code and its `meta`.
    Refused {
        /// The HTTP status.
        status: u16,
        /// The error `code`.
        code: String,
        /// The error's `meta`, if any.
        meta: Option<Value>,
    },
    /// Core did not answer in time, or the answer is unreadable.
    Unavailable(String),
}

fn refusal(status: u16, body: &[u8]) -> Option<CheckError> {
    let document: Value = serde_json::from_slice(body).ok()?;
    let first = document.get("errors")?.as_array()?.first()?;
    Some(CheckError::Refused {
        status,
        code: first.get("code")?.as_str()?.to_owned(),
        meta: first.get("meta").cloned(),
    })
}

/// `POST /internal/tenants/{tenant}/impersonation-checks` over HTTP.
pub(crate) async fn check(core: &HttpCore, tenant: Uuid, request: &Check) -> Result<Allowed, CheckError> {
    let url = core
        .url(&format!("/internal/tenants/{tenant}/impersonation-checks"))
        .map_err(|e| CheckError::Unavailable(e.to_string()))?;
    let body = serde_json::to_vec(request).map_err(|e| CheckError::Unavailable(e.to_string()))?;
    let call = async {
        let mut response = core
            .client
            .post(url)
            .header("authorization", format!("Bearer {}", core.token.expose()))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| CheckError::Unavailable(e.to_string()))?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| CheckError::Unavailable(e.to_string()))?
        {
            if bytes.len() + chunk.len() > MAX_ANSWER_BYTES {
                return Err(CheckError::Unavailable(format!("answer over {MAX_ANSWER_BYTES} bytes")));
            }
            bytes.extend_from_slice(&chunk);
        }
        match status {
            200 => match serde_json::from_slice::<Allowed>(&bytes) {
                Ok(allowed) if allowed.allow => Ok(allowed),
                _ => Err(CheckError::Unavailable("unreadable answer".to_owned())),
            },
            400 | 403 | 404 | 409 => Err(refusal(status, &bytes)
                .unwrap_or_else(|| CheckError::Unavailable(format!("status {status} without a code")))),
            status => Err(CheckError::Unavailable(format!("status {status}"))),
        }
    };
    let result = match tokio::time::timeout(core.timeout.get(), call).await {
        Ok(result) => result,
        Err(_) => Err(CheckError::Unavailable("timed out".to_owned())),
    };
    let result = match result {
        Ok(allowed) if allowed.target.user_id != request.target.user_id => {
            Err(CheckError::Unavailable("another user's answer".to_owned()))
        }
        other => other,
    };
    if let Err(CheckError::Unavailable(error)) = &result {
        tracing::warn!(route = IMPERSONATION_CHECKS, %error, metric = super::FAILURES_METRIC, "core call failed");
    }
    result
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    /// R40: a refusal keeps core's status, code and meta; a body without a code is an outage.
    #[test]
    fn a_refusal_carries_core_s_code_and_meta() {
        let body = serde_json::to_vec(&json!({"errors": [{
            "status": "403", "code": "PROFILE_NOT_ASSIGNABLE", "meta": {"reason": "permission-above-ceiling"}
        }]}))
        .unwrap();
        assert_eq!(
            refusal(403, &body),
            Some(CheckError::Refused {
                status: 403,
                code: "PROFILE_NOT_ASSIGNABLE".to_owned(),
                meta: Some(json!({"reason": "permission-above-ceiling"})),
            })
        );
        assert_eq!(refusal(403, b"{}"), None);
        assert_eq!(refusal(403, b"nope"), None);
    }

    /// R40: the body names the actor's binding and, only when given, the assignment to bind.
    #[test]
    fn the_request_is_core_s_contract() {
        let (actor, node, assignment, target) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let body = serde_json::to_value(Check {
            actor: Actor {
                user_id: actor,
                node,
                assignment,
            },
            target: Target {
                user_id: target,
                assignment: None,
            },
            mode: "read-only",
        })
        .unwrap();
        assert_eq!(
            body,
            json!({
                "actor": {"userId": actor, "node": node, "assignment": assignment},
                "target": {"userId": target},
                "mode": "read-only",
            })
        );
    }
}
