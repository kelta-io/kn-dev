//! Explicit test-double observations. These exercise the production closed parsers and
//! request bindings; they are NOT Core authorization, grant-policy or end-to-end proof.
#![allow(clippy::unwrap_used)]
use super::*;

pub(crate) fn actor(request: &AdmissionRequest) -> (Uuid, Uuid) {
    (request.actor.tenant_id, request.actor.user_id)
}
pub(crate) fn target(request: &AdmissionRequest) -> Uuid {
    request.target.tenant_id
}
/// The assignment the request's credential is bound to (kn-dev spec p9/07 R24).
pub(crate) fn assignment(request: &AdmissionRequest) -> Uuid {
    request.actor.org_assignment_id
}
/// The user the request targets: a `USER` resource's, or a work's `userId`.
pub(crate) fn target_user(request: &AdmissionRequest) -> Option<Uuid> {
    match request.target.resource {
        Resource::User { user_id } => Some(user_id),
        Resource::DeliveryWork { user_id, .. } => user_id,
        Resource::DeliveryWorkCollection {} => None,
    }
}
pub(crate) fn admission_fixture(
    request: AdmissionRequest,
    row: &core_identity_data::security::TargetProjection,
    profile: Uuid,
    platform_admin: bool,
    now: Timestamp,
    ttl: Duration,
    deadline: Instant,
) -> Result<CallerAdmission, Error> {
    let bytes=serde_json::to_vec(&serde_json::json!({
        "schemaVersion":1,"requestId":request.request_id,"actor":request.actor,"action":request.action,"target":request.target,
        "admissionId":Uuid::now_v7(),"admittedAt":now.to_string(),"expiresAt":(now+ttl).to_string(),
        "caller":{"tenantActive":true,"userActiveInternal":true,"profileId":profile,"manageUsers":true,"platformAdmin":platform_admin,
        "coordination":{"incarnation":row.coordination.incarnation,"revision":row.coordination.revision},"authorization":{"revision":"0","inputHash":"a".repeat(64)}}
    })).map_err(|_|Error::Unavailable)?;
    admission(&bytes, request, deadline)
}
pub(crate) fn subject_fixture(
    row: &core_identity_data::security::TargetProjection,
    platform_admin: bool,
    now: Timestamp,
    ttl: Duration,
    deadline: Instant,
) -> Result<SubjectObservation, Error> {
    let request = SubjectRequest {
        schema_version: 1,
        request_id: Uuid::now_v7(),
        tenant_id: row.tenant_id.as_uuid(),
        user_id: row.user_id,
    };
    let bytes=serde_json::to_vec(&serde_json::json!({
        "schemaVersion":1,"requestId":request.request_id,"tenantId":request.tenant_id,"userId":request.user_id,
        "subjectGeneration":row.subject_generation,"platformAdmin":platform_admin,"observedAt":now.to_string(),"expiresAt":(now+ttl).to_string(),
        "coordination":{"incarnation":row.coordination.incarnation,"revision":row.coordination.revision}
    })).map_err(|_|Error::Unavailable)?;
    subject(&bytes, &request, deadline)
}

/// Typed immutable source evidence read from an actual Core-produced database receipt.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreationEvidence {
    subject_generation: String,
    origin: Origin,
    initiator: Initiator,
}
pub(crate) fn creation_fixture(
    tenant: Uuid,
    user: Uuid,
    operation: Uuid,
    evidence: CreationEvidence,
    now: Timestamp,
    ttl: Duration,
    deadline: Instant,
) -> Result<CreationReceipt, Error> {
    let request = CreationRequest {
        schema_version: 1,
        request_id: Uuid::now_v7(),
        tenant_id: tenant,
        user_id: user,
        operation_id: operation,
    };
    let bytes=serde_json::to_vec(&serde_json::json!({"schemaVersion":1,"requestId":request.request_id,"tenantId":tenant,"userId":user,"operationId":operation,
        "subjectGeneration":evidence.subject_generation,"origin":evidence.origin,"initiator":evidence.initiator,"observedAt":now.to_string(),"expiresAt":(now+ttl).to_string()})).map_err(|_|Error::Unavailable)?;
    creation(&bytes, &request, deadline)
}

/// The password policy observation (version 2, the seeded defaults) with some values replaced (`{"identity.password.history-depth": 5}`).
pub(crate) fn password_fixture_with(
    tenant: Uuid,
    now: Timestamp,
    ttl: Duration,
    deadline: Instant,
    overrides: serde_json::Value,
) -> Result<PasswordPolicy, Error> {
    let request = PolicyRequest {
        schema_version: 2,
        request_id: Uuid::now_v7(),
        tenant_id: tenant,
        origin: None,
    };
    let values = serde_json::json!({"identity.password.min-length":15,"identity.password.max-length":128,"identity.password.dictionary-check":true,
        "identity.password.personal-data-check":true,"identity.password.argon2":{"memoryKib":19456,"iterations":2,"parallelism":1},
        "identity.password.history-depth":3,"identity.password.history-refusal-limit":5,"identity.password.required-character-classes":[]});
    let mut values = values;
    for (key, value) in overrides.as_object().ok_or(Error::Unavailable)? {
        values[key] = value.clone();
    }
    let sources=values.as_object().ok_or(Error::Unavailable)?.iter().map(|(key,value)|(key.clone(),serde_json::json!({"kind":"PACKAGED_DEFAULT","key":key,"catalogVersion":"1.0.0","definitionHash":"a".repeat(64),"value":value}))).collect::<serde_json::Map<_,_>>();
    let bytes=serde_json::to_vec(&serde_json::json!({"schemaVersion":2,"requestId":request.request_id,"tenantId":tenant,"values":values,"sources":sources,"observedAt":now.to_string(),"expiresAt":(now+ttl).to_string()})).map_err(|_|Error::Unavailable)?;
    password(&bytes, &request, deadline)
}

pub(crate) fn automatic_fixture(
    tenant: Uuid,
    origin: Origin,
    value: bool,
    now: Timestamp,
    ttl: Duration,
    deadline: Instant,
) -> Result<AutomaticPolicy, Error> {
    let request = PolicyRequest {
        schema_version: 1,
        request_id: Uuid::now_v7(),
        tenant_id: tenant,
        origin: Some(origin),
    };
    let (value, source) = match origin {
        Origin::RuntimeFirstAdmin => (
            true,
            serde_json::json!({"kind":"FIRST_ADMIN_INDEPENDENT","policyVersion":1,"value":true}),
        ),
        Origin::RuntimeUser if !value => (
            false,
            serde_json::json!({"kind":"TENANT","id":Uuid::from_u128(1),"etag":"\"fixture-revision1\""}),
        ),
        // A node invitation reads no policy P (kn-dev spec p9/07 R22).
        Origin::NodeInvitation => return Err(Error::Unavailable),
        Origin::RuntimeUser => (
            value,
            serde_json::json!({"kind":"PACKAGED_DEFAULT","key":"identity.auto-invite-on-create","catalogVersion":"1.0.0","definitionHash":"a".repeat(64),"value":value}),
        ),
    };
    let bytes=serde_json::to_vec(&serde_json::json!({"schemaVersion":1,"requestId":request.request_id,"tenantId":tenant,"origin":origin,"value":value,"source":source,"observedAt":now.to_string(),"expiresAt":(now+ttl).to_string()})).map_err(|_|Error::Unavailable)?;
    automatic(&bytes, &request, deadline)
}
