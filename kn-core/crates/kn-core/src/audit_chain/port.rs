//! The port `kn-core.audit` (kn-dev spec p10/19 R16): core provides it in process. A module install
//! defines an audit type of its own (`define`) and records rows of it (`record`), as the install's
//! service principal: the actor is the verified call's, never the input's, and the input has no
//! actor, tenant or client member. The type is a row of the tenant's `audit_custom_type` with
//! `owner_module` the caller's module id, so the writer, the chain class and the retention treat it
//! as any `custom.*` type; the tenant's own `audit-records` route and tool never reach it.
//! **Security path.**

use axum::http::StatusCode;
use bytes::Bytes;
use core_authz::ApiError;
use core_modules::ports::{Answer, CorePort, PortError, PortRequest, Requester, Sensitive};
use core_tenancy::registry::Tenant;
use futures::future::BoxFuture;
use kn_audit::AuditEvent;
use kn_audit::catalog::is_custom_name;
use kn_db::Db;
use kn_outbox::Outbox;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::record::{schema_problem, target_of, validate_details};

/// The port.
pub const PORT: &str = "kn-core.audit";
/// The label of the port's root binding (`scans::ROOT_BINDINGS`).
const BINDING: &str = "kn-core:audit_chain/port";
const MAX_DETAILS_BYTES: usize = 8 * 1024;
const MAX_SCHEMA_BYTES: usize = 16 * 1024;

/// What the port needs.
#[derive(Clone)]
pub struct AuditPort {
    db: Db,
    settings: Settings,
    queue: kn_audit::AuditQueue,
}

impl std::fmt::Debug for AuditPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuditPort").finish_non_exhaustive()
    }
}

fn at(status: StatusCode, code: &'static str, detail: impl Into<String>, member: &str) -> PortError {
    PortError::Core(ApiError::at(
        status,
        code,
        detail,
        &format!("/data/attributes/input/{member}"),
    ))
}

fn invalid(detail: impl Into<String>, member: &str) -> PortError {
    at(StatusCode::BAD_REQUEST, "VALIDATION_FAILED", detail, member)
}

fn internal(error: impl std::fmt::Display) -> PortError {
    PortError::Core(ApiError::internal(&error))
}

impl AuditPort {
    /// The port over `db`, writing to `queue`.
    pub fn new(db: Db, settings: Settings, queue: kn_audit::AuditQueue) -> Self {
        Self { db, settings, queue }
    }

    fn outbox(&self) -> &Outbox {
        self.queue.outbox()
    }

    async fn record(
        &self,
        tenant: &Tenant,
        requester: &Requester,
        input: Map<String, Value>,
    ) -> Result<Value, PortError> {
        if let Some(name) = input
            .keys()
            .find(|k| !["eventType", "target", "details"].contains(&k.as_str()))
        {
            return Err(invalid(format!("a recording has no member {name}"), name));
        }
        let event_type = input
            .get("eventType")
            .and_then(Value::as_str)
            .filter(|name| is_custom_name(name))
            .ok_or_else(|| invalid("eventType is an audit type of this module", "eventType"))?
            .to_owned();
        let details = input.get("details").cloned().unwrap_or_else(|| json!({}));
        if !details.is_object() || details.to_string().len() > MAX_DETAILS_BYTES {
            return Err(invalid("details are an object of at most 8 KiB", "details"));
        }
        let target = input
            .get("target")
            .filter(|v| !v.is_null())
            .map(target_of)
            .transpose()
            .map_err(PortError::Core)?;
        let mut tx = self
            .db
            .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root(BINDING))
            .await
            .map_err(internal)?;
        let schema: Option<Value> = sqlx::query_scalar(
            "SELECT details_schema FROM audit_custom_type WHERE tenant_id = $1 AND name = $2 AND owner_module = $3",
        )
        .bind(tenant.id.as_uuid())
        .bind(&event_type)
        .bind(requester.module_id())
        .fetch_optional(tx.conn())
        .await
        .map_err(internal)?;
        let Some(schema) = schema else {
            // Not defined, or another module's: the same answer, so a name's owner is not probed.
            return Err(invalid("this module defines no such audit type", "eventType"));
        };
        validate_details(&schema, &details).map_err(PortError::Core)?;
        let actor = match requester {
            Requester::Install { principal, .. } => {
                kn_audit::Actor::user(*principal).with_kind(kn_audit::ActorKind::Service)
            }
            Requester::System { .. } => kn_audit::Actor::system(),
        };
        let user = match requester {
            Requester::Install { principal, .. } => Some(*principal),
            Requester::System { .. } => None,
        };
        let now = jiff::Timestamp::now();
        let event = AuditEvent::builder(&event_type)
            .at(now)
            .actor(actor)
            .user(user)
            .target(target)
            .details(&details)
            .build()
            .map_err(|e| invalid(e.to_string(), "details"))?;
        let (id, at_time) = (event.id(), now.to_string());
        let receipt = kn_audit::enqueue(&self.queue, &mut tx, event).await.map_err(|e| {
            match core_metadata::audit::refused(e) {
                core_metadata::WriteError::Limited { retry_after_secs, .. } => PortError::Core(
                    ApiError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        core_metadata::audit::AUDIT_LIMIT_EXCEEDED,
                        core_metadata::audit::LIMIT_DETAIL,
                    )
                    .with_retry_after(retry_after_secs),
                ),
                core_metadata::WriteError::Unavailable { retry_after_secs, .. } => PortError::Core(
                    ApiError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        core_metadata::audit::AUDIT_UNAVAILABLE,
                        core_metadata::audit::UNAVAILABLE_DETAIL,
                    )
                    .with_retry_after(retry_after_secs),
                ),
                other => internal(other),
            }
        })?;
        self.outbox().commit(tx, vec![receipt]).await.map_err(internal)?;
        Ok(json!({"id": id, "occurredAt": at_time, "eventType": event_type}))
    }

    async fn define(
        &self,
        tenant: &Tenant,
        requester: &Requester,
        input: Map<String, Value>,
    ) -> Result<Value, PortError> {
        if let Some(name) = input
            .keys()
            .find(|k| !["eventType", "detailsSchema", "severity", "description"].contains(&k.as_str()))
        {
            return Err(invalid(format!("a definition has no member {name}"), name));
        }
        let name = input
            .get("eventType")
            .and_then(Value::as_str)
            .filter(|name| is_custom_name(name))
            .ok_or_else(|| invalid("eventType is custom.<segment>", "eventType"))?
            .to_owned();
        let schema = input
            .get("detailsSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object"}));
        if schema.to_string().len() > MAX_SCHEMA_BYTES {
            return Err(invalid("detailsSchema is at most 16 KiB", "detailsSchema"));
        }
        if let Some(problem) = schema_problem(&schema) {
            return Err(invalid(problem, "detailsSchema"));
        }
        let severity = match input.get("severity").and_then(Value::as_str) {
            None => "info",
            Some(s @ ("info" | "warning")) => s,
            Some(_) => return Err(invalid("severity is info or warning", "severity")),
        };
        let description = input
            .get("description")
            .and_then(Value::as_str)
            .map(|d| d.chars().take(500).collect::<String>());
        let module = requester.module_id();
        let tenant_id = tenant.id.as_uuid();
        let mut tx = self
            .db
            .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root(BINDING))
            .await
            .map_err(internal)?;
        let existing: Option<(Option<String>, Value)> = sqlx::query_as(
            "SELECT owner_module, details_schema FROM audit_custom_type WHERE tenant_id = $1 AND name = $2 FOR UPDATE",
        )
        .bind(tenant_id)
        .bind(&name)
        .fetch_optional(tx.conn())
        .await
        .map_err(internal)?;
        match existing {
            Some((owner, _)) if owner.as_deref() != Some(module) => {
                return Err(at(
                    StatusCode::CONFLICT,
                    "UNIQUE_VIOLATION",
                    "This audit type is taken",
                    "eventType",
                ));
            }
            Some((_, stored)) if stored == schema => {}
            Some(_) => {
                let used: Option<i32> =
                    sqlx::query_scalar("SELECT 1 FROM audit_event WHERE tenant_id = $1 AND event_type = $2 LIMIT 1")
                        .bind(tenant_id)
                        .bind(&name)
                        .fetch_optional(tx.conn())
                        .await
                        .map_err(internal)?;
                if used.is_some() {
                    return Err(at(
                        StatusCode::CONFLICT,
                        "IN_USE",
                        "Audit rows of this type exist; its schema is kept with them",
                        "detailsSchema",
                    ));
                }
                sqlx::query(
                    "UPDATE audit_custom_type SET details_schema = $3, severity = $4, description = $5 \
                     WHERE tenant_id = $1 AND name = $2",
                )
                .bind(tenant_id)
                .bind(&name)
                .bind(&schema)
                .bind(severity)
                .bind(&description)
                .execute(tx.conn())
                .await
                .map_err(internal)?;
            }
            None => {
                let max = self
                    .settings
                    .tenant(tenant.id)
                    .await
                    .map_or(50, |view| view.u64_or("audit.custom-types.max", 50))
                    .clamp(1, 500);
                let count: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_custom_type WHERE tenant_id = $1")
                    .bind(tenant_id)
                    .fetch_one(tx.conn())
                    .await
                    .map_err(internal)?;
                if u64::try_from(count).unwrap_or(0) >= max {
                    return Err(at(
                        StatusCode::CONFLICT,
                        "AUDIT_CUSTOM_TYPES_LIMIT",
                        format!("A tenant has at most {max} custom audit types"),
                        "eventType",
                    ));
                }
                sqlx::query(
                    "INSERT INTO audit_custom_type (id, tenant_id, name, category, severity, retention_class, \
                     details_schema, description, owner_module) VALUES ($1, $2, $3, 'custom', $4, 'default', $5, $6, $7)",
                )
                .bind(Uuid::now_v7())
                .bind(tenant_id)
                .bind(&name)
                .bind(severity)
                .bind(&schema)
                .bind(&description)
                .bind(module)
                .execute(tx.conn())
                .await
                .map_err(internal)?;
            }
        }
        tx.commit().await.map_err(internal)?;
        Ok(json!({"eventType": name}))
    }
}

impl CorePort for AuditPort {
    fn call<'a>(
        &'a self,
        tenant: &'a Tenant,
        requester: &'a Requester,
        version: u64,
        request: &'a PortRequest,
    ) -> BoxFuture<'a, Result<Answer, PortError>> {
        Box::pin(async move {
            if request.port != PORT || version != 1 {
                return Err(PortError::UnknownOperation);
            }
            let input: Value =
                serde_json::from_slice(request.input.expose()).map_err(|_| invalid("input is a JSON object", ""))?;
            let Value::Object(input) = input else {
                return Err(invalid("input is a JSON object", ""));
            };
            let output = match request.op.as_str() {
                "record" => self.record(tenant, requester, input).await?,
                "define" => self.define(tenant, requester, input).await?,
                _ => return Err(PortError::UnknownOperation),
            };
            let bytes = serde_json::to_vec(&output).map_err(internal)?;
            Ok(Answer::Output(Sensitive::new(Bytes::from(bytes))))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R16: the input has no actor, tenant or client member; every member outside the schema is
    /// refused at its own pointer.
    #[test]
    fn the_input_names_no_actor() {
        let port = |op: &str| PortRequest {
            port: PORT.to_owned(),
            op: op.to_owned(),
            input: Sensitive::new(Bytes::new()),
            idempotency_key: None,
            timeout_ms: None,
        };
        assert_eq!(port("record").op, "record");
        for member in ["actor", "tenantId", "client", "occurredAt", "userId"] {
            let error = invalid(format!("a recording has no member {member}"), member);
            let PortError::Core(error) = error else { panic!() };
            assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        }
    }
}
