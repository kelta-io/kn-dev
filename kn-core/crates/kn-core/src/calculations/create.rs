//! Create (kn-dev spec p10/06 R7, R13, R15): the kind and the body checked, the version taken
//! under the key's lock, the run stored `QUEUED` and its plan job enqueued, in one transaction.

use axum::http::StatusCode;
use core_api::error::ApiError;
use core_authz::records::Identity;
use core_metadata::{FieldError, WriteError};
use kn_db::TenantTx;
use kn_jobs::{NewJob, NodeContext};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::store::{self, Run};
use super::{CalcSettings, Calculations, PLAN_KIND};

/// A create's body, parsed (R6, R13).
#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub(crate) kind: String,
    pub(crate) key: String,
    pub(crate) mode: String,
    pub(crate) as_of: Option<String>,
    pub(crate) params: Value,
    pub(crate) subjects: Value,
    pub(crate) failure_policy: Value,
    pub(crate) reason: Option<String>,
    pub(crate) verifies: Option<Uuid>,
    pub(crate) snapshot_from: Option<Uuid>,
}

/// Who creates: the owner and the node context the run is bound at (R22, R23).
pub(crate) struct Creator<'a> {
    pub(crate) user: Uuid,
    pub(crate) identity: &'a Identity,
    pub(crate) context: &'a NodeContext,
    /// Whether the creator holds the kind's permission, checked by the caller.
    pub(crate) permitted: bool,
}

/// A `400` at `member` of `/data/attributes`.
pub(crate) fn invalid(member: &str, code: &str, detail: &str) -> ApiError {
    ApiError::from(WriteError::Validation(vec![FieldError::new(member, code, detail)]))
}

fn conflict(state: &Calculations, code: &'static str, detail: &str, run: Uuid) -> ApiError {
    let mut meta = Map::new();
    meta.insert(
        "runId".to_owned(),
        json!(state.records.wire_id(super::CALCULATION_RUNS, run)),
    );
    ApiError::new(StatusCode::CONFLICT, code, detail).with_meta(meta)
}

/// R7: exactly one of `filter` and `ids`, the ids within `calc.max-explicit-subjects`.
async fn check_subjects(
    state: &Calculations,
    tx: &mut TenantTx<'_>,
    collection: &str,
    subjects: &Value,
    limits: &CalcSettings,
) -> Result<(), ApiError> {
    let object = subjects.as_object();
    let filter = object.and_then(|o| o.get("filter")).filter(|v| !v.is_null());
    let ids = object.and_then(|o| o.get("ids")).filter(|v| !v.is_null());
    match (filter, ids) {
        (Some(filter), None) if filter.is_object() => Ok(()),
        (None, Some(Value::Array(ids))) => {
            if ids.len() as u64 > limits.max_explicit_subjects {
                return Err(invalid(
                    "subjects/ids",
                    "maxSubjects",
                    "the list names more subjects than calc.max-explicit-subjects",
                ));
            }
            let resolved = state
                .records
                .engine()
                .resolve(tx, collection, core_query::Fresh::Registry)
                .await?;
            if ids.iter().all(|id| {
                id.as_str()
                    .is_some_and(|id| resolved.collection.prefixes.stored_or_bare(collection, id).is_ok())
            }) {
                Ok(())
            } else {
                Err(invalid(
                    "subjects/ids",
                    "type",
                    "every id names a record of the subject collection",
                ))
            }
        }
        _ => Err(invalid(
            "subjects",
            "required",
            "subjects is exactly one of filter and ids",
        )),
    }
}

/// Creates the run in `tx` and enqueues its plan job; the caller commits.
///
/// # Errors
/// `400` for a body member, `403` without the permission, `404` for an unknown kind, `409
/// CALCULATION_RUN_ACTIVE` while a version of the key is live.
pub(crate) async fn create(
    state: &Calculations,
    tx: &mut TenantTx<'_>,
    creator: &Creator<'_>,
    asked: &Request,
    limits: &CalcSettings,
) -> Result<Run, ApiError> {
    let internal = |e: sqlx::Error| ApiError::internal(&e);
    let kind = store::kind(tx, &asked.kind)
        .await
        .map_err(internal)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "no such calculation kind"))?;
    if !creator.permitted {
        return Err(ApiError::forbidden("create", super::CALCULATION_RUNS));
    }
    let replay;
    let request = if asked.mode == "VERIFY" {
        replay = replay_of(state, tx, asked).await?;
        &replay
    } else {
        asked
    };
    if request.key.is_empty() || request.key.chars().count() > 100 {
        return Err(invalid("key", "maxLength", "key is 1 to 100 characters"));
    }
    if !matches!(request.mode.as_str(), "CALCULATE" | "VERIFY") {
        return Err(invalid("mode", "enum", "mode is CALCULATE or VERIFY"));
    }
    if kind.as_of_required && request.as_of.is_none() && request.mode == "CALCULATE" {
        return Err(invalid("asOf", "required", "asOf is required for this kind"));
    }
    if let Some(violation) = core_catalogs::json_schema::validate(&kind.params, &request.params, 1000)
        .into_iter()
        .next()
    {
        return Err(invalid(
            &format!("params{}", violation.path),
            violation.code,
            &violation.message,
        ));
    }
    check_subjects(state, tx, &kind.subject_collection, &request.subjects, limits).await?;
    core_calculations::policy::Failure::parse(&request.failure_policy).ok_or_else(|| {
        invalid(
            "failurePolicy",
            "enum",
            "failurePolicy is {mode: stop} or {mode: tolerate, count}",
        )
    })?;
    store::lock_key(tx, &request.kind, &request.key)
        .await
        .map_err(internal)?;
    let (top, previous, live) = store::versions(tx, &request.kind, &request.key)
        .await
        .map_err(internal)?;
    if let Some(live) = live {
        return Err(conflict(
            state,
            "CALCULATION_RUN_ACTIVE",
            "a version of this key is queued, planning or calculating",
            live,
        ));
    }
    let version = top + 1;
    if version > 1 && request.mode != "VERIFY" && request.reason.as_deref().is_none_or(|r| r.trim().is_empty()) {
        return Err(invalid("reason", "required", "a new version needs a reason"));
    }
    let snapshot = match request.snapshot_from {
        Some(source) => Some(reuse_pin(state, tx, creator, request, source).await?),
        None => None,
    };
    let id = Uuid::now_v7();
    // R13: a CALCULATED version that is not closed is superseded by a new one.
    if let Some(previous) = previous
        && let Some(before) = store::lock_run(tx, previous).await.map_err(internal)?
        && before.status == "CALCULATED"
        && before.mode == "CALCULATE"
    {
        sqlx::query(
            "UPDATE calculation_run SET status = 'CANCELLED', reason = 'SUPERSEDED', finished_at = now(), \
             updated_at = now() WHERE tenant_id = $1 AND id = $2 AND status = 'CALCULATED' AND mode = 'CALCULATE'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(previous)
        .execute(tx.conn())
        .await
        .map_err(internal)?;
        super::audit::engine_stage(state, tx, &before, "CANCELLED")
            .await
            .map_err(|error| ApiError::internal(&error))?;
    }
    store::insert_run(
        tx,
        &store::New {
            id,
            org_node: creator.context.node(),
            kind: &request.kind,
            key: &request.key,
            version,
            mode: &request.mode,
            as_of: request.as_of.as_deref(),
            params: &request.params,
            subjects: &request.subjects,
            failure_policy: &request.failure_policy,
            snapshot,
            reason: request.reason.as_deref(),
            owner: creator.user,
            supersedes: previous,
            verifies: request.verifies,
        },
    )
    .await
    .map_err(internal)?;
    state
        .queue
        .enqueue(
            tx,
            creator.context,
            NewJob::new(PLAN_KIND, json!({"run": id})).with_policy(limits.plan_policy()),
        )
        .await
        .map_err(|e| ApiError::internal(&format!("enqueue the plan job: {e}")))?;
    let run = store::get_run(tx, id)
        .await
        .map_err(internal)?
        .ok_or_else(|| ApiError::internal(&"the run just created is gone"))?;
    super::audit::stage(
        &state.emitter,
        tx,
        &run,
        (None, "QUEUED"),
        creator.user,
        &id.to_string(),
        None,
    )
    .await?;
    Ok(run)
}

/// R11: a later version may pin a completed run's snapshot for the same kind and key.
async fn reuse_pin(
    state: &Calculations,
    tx: &mut TenantTx<'_>,
    creator: &Creator<'_>,
    request: &Request,
    source: Uuid,
) -> Result<Uuid, ApiError> {
    let unavailable = || {
        invalid(
            "snapshotFrom",
            "reference",
            "no configuration pin is available from that run",
        )
    };
    let run = store::get_run(tx, source)
        .await
        .map_err(|error| ApiError::internal(&error))?
        .filter(|run| {
            run.kind == request.kind
                && run.key == request.key
                && run.mode == "CALCULATE"
                && matches!(run.status.as_str(), "CALCULATED" | "CLOSED")
        })
        .ok_or_else(unavailable)?;
    let id = run.snapshot_id.ok_or_else(unavailable)?;
    let snapshots = crate::data_snapshots::Snapshots::new(state.records.clone(), state.emitter.clone());
    match crate::data_snapshots::read::pin(&snapshots, creator.identity, tx.scope(), id).await {
        Ok(_) => Ok(id),
        Err(error) if matches!(error.status(), StatusCode::NOT_FOUND | StatusCode::FORBIDDEN) => Err(unavailable()),
        Err(error) => Err(error),
    }
}

/// R30: the request a `VERIFY` run stands for: the verified run's kind, `asOf`, `params` and
/// subjects under the key `verify:<run>`. `409` when the run is not calculated, its engine is gone
/// or its inputs were purged.
async fn replay_of(state: &Calculations, tx: &mut TenantTx<'_>, asked: &Request) -> Result<Request, ApiError> {
    let internal = |e: sqlx::Error| ApiError::internal(&e);
    let Some(id) = asked.verifies else {
        return Err(invalid(
            "verifies",
            "required",
            "a VERIFY run names the run it verifies",
        ));
    };
    if asked.snapshot_from.is_some_and(|source| source != id) {
        return Err(invalid(
            "snapshotFrom",
            "reference",
            "VERIFY uses the snapshot of the run it verifies",
        ));
    }
    let verified = store::get_run(tx, id)
        .await
        .map_err(internal)?
        .ok_or_else(|| invalid("verifies", "reference", "no such calculation run"))?;
    if verified.kind != asked.kind {
        return Err(invalid("kind", "reference", "the verified run is of another kind"));
    }
    if verified.mode != "CALCULATE" || !matches!(verified.status.as_str(), "CALCULATED" | "CLOSED") {
        return Err(conflict_with(
            "CALCULATION_RUN_NOT_COMPLETE",
            "only a calculated or closed run is verified",
        ));
    }
    if !store::has_inputs(tx, verified.id).await.map_err(internal)? {
        return Err(conflict_with(
            "CALCULATION_INPUTS_PURGED",
            "the run's stored inputs were removed by retention",
        ));
    }
    let kind = store::kind(tx, &verified.kind)
        .await
        .map_err(internal)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "no such calculation kind"))?;
    if state
        .engines
        .engine(tx.tenant(), &kind.engine, verified.engine.as_ref())
        .await
        .is_none()
    {
        return Err(conflict_with(
            "CALCULATION_ENGINE_UNAVAILABLE",
            "the engine the run recorded is not available",
        ));
    }
    Ok(Request {
        kind: verified.kind.clone(),
        key: format!("verify:{}", verified.id),
        mode: "VERIFY".to_owned(),
        as_of: verified.as_of.clone(),
        params: verified.params.clone(),
        subjects: verified.subjects.clone(),
        failure_policy: json!({"mode": "stop"}),
        reason: asked.reason.clone(),
        verifies: Some(verified.id),
        snapshot_from: None,
    })
}

fn conflict_with(code: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, detail)
}
