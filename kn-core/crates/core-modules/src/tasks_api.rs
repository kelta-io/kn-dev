//! The module task routes (kn-dev spec p4/04 C12, C14, C15a): what a module calls while an async
//! action's step waits, with its install's principal token.
//!
//! - `GET /{slug}/api/module-tasks/{id}`: an install's principal reads its own task; anyone else
//!   is answered by the generic record read of the `module-tasks` collection (`VIEW_SETUP`).
//! - `PATCH /{slug}/api/module-tasks/{id}`: the module completes its task, once.
//! - `POST /{slug}/api/module-task-heartbeats`: the module gets its current principal token.
//!
//! There is no task token: the task's id and the principal's token identify the caller. The
//! checks run in the contract's order, and a refused request changes nothing. The heartbeat's
//! answer carries a token: `Cache-Control: no-store`, and nothing here logs a body.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_api::routes::NONE;
use core_authz::Caller;
use core_authz::error::{ApiError, document, enveloped, meta};
use core_authz::package_apply;
use core_flow_runs::module_tasks::{self, Outcome, Settled, Task};
use core_identity_data::users::SERVICE;
use kn_db::TenantTx;
use kn_service::{RequestId, Routes};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actions::{max_response_bytes, output_problem};
use crate::api::{self as versions, ModulesState};
use crate::contributors::actions::tool_key;
use crate::health_api::related;
use crate::installs::store::{self, Install};
use crate::token::TokenFor;

/// The resource type of a task.
pub const TASKS: &str = module_tasks::MODULE_TASKS;
/// The resource type of a heartbeat.
pub const HEARTBEATS: &str = "module-task-heartbeats";

/// A task's route.
pub const TASK_PATH: &str = "/{slug}/api/module-tasks/{id}";
/// The heartbeats' route.
pub const HEARTBEATS_PATH: &str = "/{slug}/api/module-task-heartbeats";

/// Adds the module task routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModulesState: FromRef<S>,
{
    routes
        .get_api(TASK_PATH, &core_api::routes::GET, get_route)
        .patch_api(TASK_PATH, &NONE, enveloped(complete_route))
        .post_api(HEARTBEATS_PATH, &NONE, enveloped(heartbeat_route))
}

fn timestamp(micros: i64) -> Value {
    jiff::Timestamp::from_microsecond(micros).map_or(Value::Null, |at| json!(at.to_string()))
}

/// The `module-tasks` resource of `task` (kn-protocol `module-task.v1`).
fn resource(slug: &str, task: &Task) -> Value {
    json!({
        "type": TASKS,
        "id": task.id,
        "attributes": {
            "action": task.action,
            "status": task.status,
            "output": task.output,
            "error": task.error,
            "expiresAt": timestamp(task.expires_at),
            "lastHeartbeatAt": task.last_heartbeat_at.map_or(Value::Null, timestamp),
            "createdAt": timestamp(task.created_at),
            "completedAt": task.completed_at.map_or(Value::Null, timestamp),
        },
        "relationships": {
            "tenantModule": {"data": {"type": crate::installs::TYPE, "id": task.tenant_module_id}},
            "run": {"data": {"type": "flow-runs", "id": task.run_id}},
            "step": {"data": {"type": "flow-run-steps", "id": task.step_id}},
        },
        "links": {"self": format!("/{slug}/api/{TASKS}/{}", task.id)},
    })
}

const FORBIDDEN: &str = "Only a module install's own principal may do this";

/// Check 1: the install whose service principal the caller is.
async fn own_install(tx: &mut TenantTx<'_>, caller: &Caller) -> Result<Install, ApiError> {
    if caller.principal.user_type != SERVICE {
        return Err(ApiError::forbidden(FORBIDDEN));
    }
    store::by_principal(tx, caller.principal.user_id)
        .await?
        .ok_or_else(|| ApiError::forbidden(FORBIDDEN))
}

/// Check 2: the task `raw`, when it is `install`'s. Another install's, another tenant's and an
/// unknown id are the same `404`.
async fn own_task(state: &ModulesState, tx: &mut TenantTx<'_>, install: &Install, raw: &str) -> Result<Task, ApiError> {
    let id = state
        .records
        .stored_id(TASKS, raw)
        .or_else(|| Uuid::try_parse(raw).ok())
        .ok_or_else(|| versions::not_found(raw))?;
    module_tasks::get(tx, id, false)
        .await?
        .filter(|task| task.tenant_module_id == install.id)
        .ok_or_else(|| versions::not_found(raw))
}

fn task_final(status: &str) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "MODULE_TASK_FINAL",
        "The module task is already final",
    )
    .with_meta(meta(&[("status", json!(status))]))
}

/// `GET /{slug}/api/module-tasks/{id}`.
async fn get_route(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: core_settings::api::RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    let caller = match package_apply::signed_in(&state.authz, &head).await {
        Ok(caller) => caller,
        Err(error) => return error.into_response(),
    };
    if caller.principal.user_type != SERVICE {
        // An admin's read is the collection's (`VIEW_SETUP`, sparse fieldsets).
        return core_api::records::get(
            State(state.records.clone()),
            request_id,
            head,
            Path((slug, TASKS.to_owned(), id)),
        )
        .await;
    }
    let read = async {
        let mut tx = state
            .db()
            .begin_tenant_read(
                &caller.tenant.scope(),
                kn_db::NodeBinding::root("core-modules:tasks_api"),
            )
            .await?;
        let install = own_install(&mut tx, &caller).await?;
        let task = own_task(&state, &mut tx, &install, &id).await?;
        tx.commit().await?;
        Ok::<_, ApiError>(task)
    };
    match read.await {
        Ok(task) => document(StatusCode::OK, json!({"data": resource(&slug, &task)})),
        Err(error) => error.into_response(),
    }
}

fn invalid(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

fn is_error_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.split('.').all(|part| {
            let mut chars = part.chars();
            chars.next().is_some_and(|first| first.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric())
        })
}

/// Check 3, the body's shape (kn-protocol `module-task.v1` `$defs/update`): `{status:
/// "SUCCEEDED", output}` or `{status: "FAILED", error: {name, cause?}}`; anything else is `400`
/// at its pointer.
fn parse_completion(bytes: &[u8], id: &str, max_bytes: usize) -> Result<Outcome, ApiError> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid("The body is not a JSON:API document", ""))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A document needs data", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(TASKS) {
        return Err(invalid("The type must be module-tasks", "/data/type"));
    }
    if data.get("id").and_then(Value::as_str) != Some(id) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "ID_MISMATCH",
            "The id must be the URL's",
            "/data/id",
        ));
    }
    if let Some(member) = data
        .keys()
        .find(|member| !["type", "id", "attributes"].contains(&member.as_str()))
    {
        return Err(invalid(
            &format!("A completion takes no {member}"),
            &format!("/data/{member}"),
        ));
    }
    let empty = Map::new();
    let attributes = data.get("attributes").and_then(Value::as_object).unwrap_or(&empty);
    if let Some(name) = attributes
        .keys()
        .find(|name| !["status", "output", "error"].contains(&name.as_str()))
    {
        return Err(invalid(
            &format!("A completion takes no attribute {name}"),
            &format!("/data/attributes/{name}"),
        ));
    }
    let at = |name: &str| format!("/data/attributes/{name}");
    match attributes.get("status").and_then(Value::as_str) {
        Some(module_tasks::SUCCEEDED) => {
            if attributes.contains_key("error") {
                return Err(invalid("A succeeded task has no error", &at("error")));
            }
            let Some(output @ Value::Object(_)) = attributes.get("output") else {
                return Err(ApiError::at(
                    StatusCode::BAD_REQUEST,
                    "type",
                    "output is an object",
                    &at("output"),
                ));
            };
            let size = serde_json::to_vec(output).map_or(usize::MAX, |bytes| bytes.len());
            if size > max_bytes {
                return Err(ApiError::at(
                    StatusCode::BAD_REQUEST,
                    "maxBytes",
                    format!("output is {size} bytes; the limit is {max_bytes}"),
                    &at("output"),
                ));
            }
            Ok(Outcome::Succeeded(output.clone()))
        }
        Some(module_tasks::FAILED) => {
            if attributes.contains_key("output") {
                return Err(invalid("A failed task has no output", &at("output")));
            }
            let Some(Value::Object(error)) = attributes.get("error") else {
                return Err(ApiError::at(
                    StatusCode::BAD_REQUEST,
                    "type",
                    "error is an object",
                    &at("error"),
                ));
            };
            if let Some(member) = error
                .keys()
                .find(|member| !["name", "cause"].contains(&member.as_str()))
            {
                return Err(invalid(
                    &format!("An error takes no {member}"),
                    &format!("{}/{member}", at("error")),
                ));
            }
            let name = error.get("name").and_then(Value::as_str).unwrap_or_default();
            if !is_error_name(name) {
                return Err(ApiError::at(
                    StatusCode::BAD_REQUEST,
                    "pattern",
                    "error.name is an error name",
                    &format!("{}/name", at("error")),
                ));
            }
            match error.get("cause") {
                None => {}
                Some(Value::String(cause)) if cause.len() <= 2000 => {}
                Some(_) => {
                    return Err(ApiError::at(
                        StatusCode::BAD_REQUEST,
                        "maxLength",
                        "error.cause is text of at most 2000 characters",
                        &format!("{}/cause", at("error")),
                    ));
                }
            }
            Ok(Outcome::Failed(Value::Object(error.clone())))
        }
        _ => Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            "enum",
            "status is SUCCEEDED or FAILED",
            &at("status"),
        )),
    }
}

fn outcome_invalid(constraint: &str, pointer: &str, detail: String) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "MODULE_TASK_OUTCOME_INVALID", detail)
        .with_meta(meta(&[("constraint", json!(constraint)), ("pointer", json!(pointer))]))
}

/// Check 3, against the action: the output fits the row's `outputSchema`, and the error's name is
/// one the row lists. A row that is gone (the action was dropped by an upgrade) checks nothing:
/// the waiting step takes the outcome as it is.
fn fits(contract: Option<&(Option<Value>, Vec<String>)>, outcome: &Outcome) -> Result<(), ApiError> {
    let Some((schema, errors)) = contract else {
        return Ok(());
    };
    match outcome {
        Outcome::Succeeded(output) => match output_problem(schema.as_ref(), output) {
            Some((constraint, path)) => Err(outcome_invalid(
                constraint,
                &path,
                format!("The output does not match the action's outputSchema ({constraint} at '{path}')"),
            )),
            None => Ok(()),
        },
        Outcome::Failed(error) => {
            let name = error.get("name").and_then(Value::as_str).unwrap_or_default();
            if errors.iter().any(|listed| listed == name) {
                Ok(())
            } else {
                Err(outcome_invalid(
                    "enum",
                    "/name",
                    format!("The action does not list the error {name}"),
                ))
            }
        }
    }
}

/// `PATCH /{slug}/api/module-tasks/{id}` (C12).
async fn complete_route(
    State(state): State<ModulesState>,
    head: core_settings::api::RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    let queue = state
        .installs
        .as_deref()
        .map(|parts| parts.queue.clone())
        .ok_or_else(|| versions::internal(&"the task routes need the install parts"))?;
    let mut tx = state
        .db()
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-modules:tasks_api"),
        )
        .await?;
    let install = own_install(&mut tx, &caller).await?;
    let task = own_task(&state, &mut tx, &install, &id).await?;
    let outcome = parse_completion(&bytes, &id, max_response_bytes(&state.settings().platform()))?;
    let contract = module_tasks::contract(&mut tx, &tool_key(&install.module_id, &task.action)).await?;
    fits(contract.as_ref(), &outcome)?;
    let settled = module_tasks::complete(&mut tx, &queue, task.id, &outcome)
        .await
        .map_err(|e| versions::internal(&e))?;
    let (task, wake) = match settled {
        Settled::Done(task) => (task, true),
        Settled::Same(task) => (task, false),
        Settled::Final(status) => return Err(task_final(&status)),
        Settled::Missing => return Err(versions::not_found(&id)),
    };
    tx.commit().await?;
    if wake {
        queue.wake();
    }
    Ok(document(StatusCode::OK, json!({"data": resource(&slug, &task)})))
}

fn token_unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "MODULE_TOKEN_UNAVAILABLE",
        "The module's access token is unavailable",
    )
    .with_retry_after(1)
}

/// `POST /{slug}/api/module-task-heartbeats` (C14): the task's `lastHeartbeatAt`, and the
/// install's current token. It never extends the task, and a final or expired task gets no
/// token.
async fn heartbeat_route(
    State(state): State<ModulesState>,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    let mut tx = state
        .db()
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-modules:tasks_api"),
        )
        .await?;
    let install = own_install(&mut tx, &caller).await?;
    let raw = related(&bytes, HEARTBEATS, "task", TASKS)?;
    let task = own_task(&state, &mut tx, &install, &raw).await?;
    let task = match module_tasks::heartbeat(&mut tx, task.id).await? {
        Settled::Done(task) | Settled::Same(task) => task,
        Settled::Final(status) => return Err(task_final(&status)),
        Settled::Missing => return Err(versions::not_found(&raw)),
    };
    tx.commit().await?;
    let calls = state
        .invocation
        .as_deref()
        .and_then(|parts| parts.calls.as_ref())
        .ok_or_else(token_unavailable)?;
    let who = TokenFor {
        install: install.id,
        principal: install.principal_id,
        tenant_id: caller.tenant.id.as_uuid(),
        tenant_slug: &caller.tenant.slug,
    };
    let (token, expires_at) = calls
        .tokens()
        .token_expiring(&who)
        .await
        .map_err(|_| token_unavailable())?;
    // Rule 5: the one place the principal token leaves core in an answer.
    let attributes = json!({
        "accessToken": token.expose(),
        "accessTokenExpiresAt": expires_at.to_string(),
        "taskExpiresAt": timestamp(task.expires_at),
    });
    let mut response = document(
        StatusCode::CREATED,
        json!({"data": {
            "type": HEARTBEATS,
            "id": Uuid::now_v7(),
            "attributes": attributes,
            "relationships": {"task": {"data": {"type": TASKS, "id": task.id}}},
        }}),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const ID: &str = "0193f5a2-9d00-7000-8000-000000000001";

    fn completion(attributes: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"data": {"type": TASKS, "id": ID, "attributes": attributes}})).unwrap()
    }

    fn refused(attributes: Value) -> String {
        format!("{:?}", parse_completion(&completion(attributes), ID, 1024).unwrap_err())
    }

    #[test]
    fn a_completion_is_an_output_or_an_error() {
        assert_eq!(
            parse_completion(
                &completion(json!({"status": "SUCCEEDED", "output": {"rows": 42}})),
                ID,
                1024
            )
            .unwrap(),
            Outcome::Succeeded(json!({"rows": 42}))
        );
        assert_eq!(
            parse_completion(
                &completion(json!({"status": "FAILED", "error": {"name": "Orders.NotFound", "cause": "no A-17"}})),
                ID,
                1024
            )
            .unwrap(),
            Outcome::Failed(json!({"name": "Orders.NotFound", "cause": "no A-17"}))
        );
        for (attributes, pointer) in [
            (json!({"status": "PENDING"}), "/data/attributes/status"),
            (json!({"status": "CANCELLED"}), "/data/attributes/status"),
            (json!({}), "/data/attributes/status"),
            (json!({"status": "SUCCEEDED"}), "/data/attributes/output"),
            (json!({"status": "SUCCEEDED", "output": [1]}), "/data/attributes/output"),
            (
                json!({"status": "SUCCEEDED", "output": {}, "error": {"name": "X"}}),
                "/data/attributes/error",
            ),
            (
                json!({"status": "SUCCEEDED", "output": {}, "expiresAt": "2030-01-01T00:00:00Z"}),
                "/data/attributes/expiresAt",
            ),
            (json!({"status": "FAILED"}), "/data/attributes/error"),
            (
                json!({"status": "FAILED", "error": {"name": "not a name"}}),
                "/data/attributes/error/name",
            ),
            (
                json!({"status": "FAILED", "error": {"name": "X", "extra": 1}}),
                "/data/attributes/error/extra",
            ),
            (
                json!({"status": "FAILED", "error": {"name": "X", "cause": 5}}),
                "/data/attributes/error/cause",
            ),
            (
                json!({"status": "FAILED", "error": {"name": "X"}, "output": {}}),
                "/data/attributes/output",
            ),
        ] {
            let error = refused(attributes.clone());
            assert!(error.contains(pointer), "{attributes}: {error}");
        }
        // The output's size is bounded by `modules.actions.max-response-bytes`.
        let big = json!({"status": "SUCCEEDED", "output": {"text": "x".repeat(2000)}});
        assert!(refused(big).contains("maxBytes"));
        // The id is the URL's.
        let other = serde_json::to_vec(&json!({"data": {"type": TASKS, "id": "other", "attributes": {}}})).unwrap();
        assert!(format!("{:?}", parse_completion(&other, ID, 1024).unwrap_err()).contains("ID_MISMATCH"));
    }

    #[test]
    fn an_outcome_fits_the_actions_row() {
        let contract = (
            Some(json!({"type": "object", "required": ["rows"], "properties": {"rows": {"type": "integer"}}})),
            vec!["Orders.NotFound".to_owned()],
        );
        assert!(fits(Some(&contract), &Outcome::Succeeded(json!({"rows": 1}))).is_ok());
        assert!(fits(Some(&contract), &Outcome::Failed(json!({"name": "Orders.NotFound"}))).is_ok());
        let wrong = fits(Some(&contract), &Outcome::Succeeded(json!({}))).unwrap_err();
        assert!(format!("{wrong:?}").contains("MODULE_TASK_OUTCOME_INVALID"));
        let unlisted = fits(Some(&contract), &Outcome::Failed(json!({"name": "Orders.Other"}))).unwrap_err();
        assert!(format!("{unlisted:?}").contains("MODULE_TASK_OUTCOME_INVALID"));
        // A row that is gone checks nothing.
        assert!(fits(None, &Outcome::Succeeded(json!({}))).is_ok());
    }

    #[test]
    fn error_names_follow_the_flow_grammar() {
        for name in ["Orders.NotFound", "X", "A1.B2"] {
            assert!(is_error_name(name), "{name}");
        }
        for name in ["", ".", "Orders.", "1x", "a b", "a-b"] {
            assert!(!is_error_name(name), "{name}");
        }
    }
}
