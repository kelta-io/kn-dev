//! The health check on demand and the computed attributes of `tenant-modules` (kn-dev spec p4/04
//! C20, C31, C32).
//!
//! `POST /{slug}/api/tenant-module-health-checks` sends one probe now, whatever the breaker's
//! state. It is a created check, not a `GET` with a side effect (rule 2), and it is not stored.
//! [`InstallAttributes`] adds `health`, `resolvedSettings` and `deadLetters` (kn-dev spec p4/05 C17) to every `tenant-modules` answer of
//! the generic record routes: neither is a column of the install.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::extension::{Computed, RecordExtension};
use core_api::routes::NONE;
use core_authz::error::{ApiError, document, enveloped};
use core_authz::package_apply;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_service::Routes;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::{self as versions, ModulesState};
use crate::health::{self, Breaker, Monitor, Subject};
use crate::installs::store;
use crate::installs::{self, TYPE};
use crate::module_settings;
use crate::status::Status;

/// The resource type of a health check.
pub const CHECKS: &str = "tenant-module-health-checks";

/// The route.
pub const CHECKS_PATH: &str = "/{slug}/api/tenant-module-health-checks";

const REFUSAL: &str = "A health check needs VIEW_SETUP";

/// Adds the health check route.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModulesState: FromRef<S>,
{
    routes.post_api(CHECKS_PATH, &NONE, enveloped(check_route))
}

fn invalid(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

/// The install id of a `{data: {type, relationships: {<name>: {data: {type, id}}}}}` body: the
/// closed shape of a check (and of slice p4/04's other created resources).
pub(crate) fn related(bytes: &[u8], kind: &str, name: &str, target: &str) -> Result<String, ApiError> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid("The body is not a JSON:API document", ""))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A document needs data", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(invalid(&format!("The type must be {kind}"), "/data/type"));
    }
    // An empty `attributes` object is a resource with no attributes (JSON:API 1.1 §7.2), which
    // clients send; any attribute is still refused (kn-dev spec p4/04 C32, p4/05 C18).
    let empty_attributes =
        |member: &str, value: &Value| member == "attributes" && value.as_object().is_some_and(Map::is_empty);
    if let Some(member) = data.iter().find_map(|(member, value)| {
        (!["type", "relationships"].contains(&member.as_str()) && !empty_attributes(member, value)).then_some(member)
    }) {
        return Err(invalid(
            &format!("{kind} takes no {member}"),
            &format!("/data/{member}"),
        ));
    }
    let empty = Map::new();
    let relationships = data.get("relationships").and_then(Value::as_object).unwrap_or(&empty);
    if let Some(other) = relationships.keys().find(|other| other.as_str() != name) {
        return Err(invalid(
            &format!("{kind} takes no relationship {other}"),
            &format!("/data/relationships/{other}"),
        ));
    }
    let pointer = format!("/data/relationships/{name}/data");
    let linkage = relationships
        .get(name)
        .and_then(|relationship| relationship.get("data"))
        .and_then(Value::as_object)
        .ok_or_else(|| invalid(&format!("{kind} names its {name}"), &pointer))?;
    if linkage.get("type").and_then(Value::as_str) != Some(target) {
        return Err(invalid(
            &format!("{name} is of type {target}"),
            &format!("{pointer}/type"),
        ));
    }
    linkage
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| invalid(&format!("{name} has an id"), &format!("{pointer}/id")))
}

fn not_active() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "MODULE_NOT_ACTIVE",
        "The module install is not active",
    )
}

fn too_many(seconds: u32) -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "RATE_LIMIT_EXCEEDED",
        "Too many health checks of this install; retry later",
    )
    .with_retry_after(seconds.max(1))
}

/// `POST /{slug}/api/tenant-module-health-checks` (C32).
async fn check_route(
    State(state): State<ModulesState>,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    let raw = related(&bytes, CHECKS, "tenantModule", TYPE)?;
    if caller.principal.user_type == "PORTAL" || !caller.principal.has(core_settings::authz::VIEW_SETUP) {
        return Err(ApiError::forbidden(REFUSAL));
    }
    let id = state
        .records
        .stored_id(TYPE, &raw)
        .or_else(|| Uuid::try_parse(&raw).ok())
        .ok_or_else(|| versions::not_found(&raw))?;
    let scope = caller.tenant.scope();
    let monitor = Monitor::new(state.clone());

    let mut tx = state
        .db()
        .begin_tenant(&scope, kn_db::NodeBinding::root("core-modules:health_api"))
        .await?;
    let install = store::get(&mut tx, id, false)
        .await?
        .ok_or_else(|| versions::not_found(&raw))?;
    if install.status != Status::Active.as_str() || install.base_url.is_none() {
        return Err(not_active());
    }
    let policy = Breaker::read(&state.settings().platform());
    let taken = store::take_budget(&mut tx, id, store::Budget::HealthCheck, policy.checks_per_minute).await?;
    // The count is kept whether or not the check is admitted.
    tx.commit().await?;
    if let Err(seconds) = taken {
        return Err(too_many(seconds));
    }

    let result = monitor.probe(&scope, &install).await;

    let mut tx = state
        .db()
        .begin_tenant(&scope, kn_db::NodeBinding::root("core-modules:health_api"))
        .await?;
    // The install may have been disabled or removed during the call: then nothing is recorded.
    let after = match store::get(&mut tx, id, false).await? {
        Some(found) if found.status == Status::Active.as_str() => {
            let (pending, wake) = monitor
                .settle(&mut tx, Subject::of(&found), None, &result)
                .await
                .map_err(|e| versions::internal(&e))?;
            let after = health::read(&mut tx, id).await?;
            versions::commit_tenant(&state, tx, pending).await?;
            if wake && let Some(parts) = state.installs.as_deref() {
                parts.queue.wake();
            }
            after
        }
        _ => {
            tx.commit().await?;
            None
        }
    };
    let attributes = json!({
        "healthy": result.healthy,
        "status": result.status,
        "code": result.code,
        "durationMs": u64::try_from(result.duration.as_millis()).unwrap_or(u64::MAX),
        "health": health::attribute(after.as_ref()),
    });
    Ok(document(
        StatusCode::CREATED,
        json!({"data": {
            "type": CHECKS,
            "id": Uuid::now_v7(),
            "attributes": attributes,
            "relationships": {"tenantModule": {"data": {"type": TYPE, "id": id}}},
        }}),
    ))
}

/// The record extension of `tenant-modules`: `health` (C31), `resolvedSettings` (C20) and
/// `deadLetters` (kn-dev spec p4/05 C17, the install's count), read in the request's transaction.
#[derive(Clone, Copy, Debug, Default)]
pub struct InstallAttributes;

const SETTINGS_OF: &str = "SELECT m.id, m.settings, m.setting_defaults, \
     (SELECT count(*) FROM event_dead_letter d WHERE d.tenant_id = m.tenant_id AND d.tenant_module_id = m.id) \
     FROM tenant_module m WHERE m.tenant_id = $1 AND m.id = ANY($2)";

impl RecordExtension for InstallAttributes {
    fn input_only(&self) -> &'static [&'static str] {
        &[]
    }

    fn computed<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<Computed, core_api::error::ApiError>> {
        Box::pin(async move {
            let internal = |e: sqlx::Error| core_api::error::ApiError::internal(&e);
            let tenant = tx.tenant().as_uuid();
            let rows: Vec<(Uuid, Value, Value, i64)> = sqlx::query_as(SETTINGS_OF)
                .bind(tenant)
                .bind(ids)
                .fetch_all(tx.conn())
                .await
                .map_err(internal)?;
            let health = health::read_many(tx, ids).await.map_err(internal)?;
            let mut computed = Computed::new();
            for (id, settings, defaults, dead_letters) in rows {
                let mut attributes = Map::new();
                attributes.insert(
                    "resolvedSettings".to_owned(),
                    module_settings::resolve(&defaults, &settings),
                );
                attributes.insert("health".to_owned(), health::attribute(health.get(&id)));
                attributes.insert("deadLetters".to_owned(), Value::from(dead_letters));
                computed.insert(id, attributes);
            }
            Ok(computed)
        })
    }
}

/// The collection [`InstallAttributes`] extends.
pub const EXTENDED: &str = installs::TYPE;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn body(value: &Value) -> Vec<u8> {
        serde_json::to_vec(value).unwrap()
    }

    fn pointer(error: &ApiError) -> String {
        format!("{error:?}")
    }

    #[test]
    fn a_check_names_one_install() {
        let id = "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b";
        let good = json!({"data": {"type": CHECKS, "relationships": {
            "tenantModule": {"data": {"type": "tenant-modules", "id": id}}}}});
        assert_eq!(related(&body(&good), CHECKS, "tenantModule", TYPE).unwrap(), id);
        let with_empty_attributes = json!({"data": {"type": CHECKS, "attributes": {}, "relationships": {
            "tenantModule": {"data": {"type": "tenant-modules", "id": id}}}}});
        assert_eq!(
            related(&body(&with_empty_attributes), CHECKS, "tenantModule", TYPE).unwrap(),
            id
        );
        for (bad, at) in [
            (json!({}), "/data"),
            (json!({"data": {"type": "nope"}}), "/data/type"),
            (
                json!({"data": {"type": CHECKS, "attributes": {"x": 1}}}),
                "/data/attributes",
            ),
            (json!({"data": {"type": CHECKS, "attributes": []}}), "/data/attributes"),
            (json!({"data": {"type": CHECKS, "id": id}}), "/data/id"),
            (
                json!({"data": {"type": CHECKS}}),
                "/data/relationships/tenantModule/data",
            ),
            (
                json!({"data": {"type": CHECKS, "relationships": {"other": {}}}}),
                "/data/relationships/other",
            ),
            (
                json!({"data": {"type": CHECKS, "relationships": {
                    "tenantModule": {"data": {"type": "users", "id": id}}}}}),
                "/data/relationships/tenantModule/data/type",
            ),
            (
                json!({"data": {"type": CHECKS, "relationships": {
                    "tenantModule": {"data": {"type": "tenant-modules"}}}}}),
                "/data/relationships/tenantModule/data/id",
            ),
        ] {
            let error = related(&body(&bad), CHECKS, "tenantModule", TYPE).unwrap_err();
            assert!(pointer(&error).contains(at), "{bad}: {error:?}");
        }
        assert!(related(b"{", CHECKS, "tenantModule", TYPE).is_err());
    }
}
