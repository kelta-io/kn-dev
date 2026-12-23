//! The run routes (kn-dev spec p10/06 R6, R13, R15, R20, R21, R25): create, list, one, cancel and
//! close (`PATCH` of `status`), the subjects and the subject retries. A run is read by a caller
//! who holds its kind's permission; the node reach is the database's. Every answer is `no-store`.

use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::error::ApiError;
use core_authz::records::{Identity, RecordCaller};
use core_calculations::policy::Failure;
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_jobs::{NewJob, NodeContext};
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::create::{Creator, Request, create, invalid};
use super::store::{self, Run};
use super::{CALCULATION_RUNS, CHUNK_KIND, CalcSettings, Calculations};

/// The collection path.
pub(crate) const PATH: &str = "/{slug}/api/calculation-runs";
/// One run.
pub(crate) const ONE_PATH: &str = "/{slug}/api/calculation-runs/{id}";
/// Its subjects.
pub(crate) const SUBJECTS_PATH: &str = "/{slug}/api/calculation-runs/{id}/subjects";
/// The subject retries.
pub(crate) const RETRIES_PATH: &str = "/{slug}/api/calculation-runs/{id}/subject-retries";

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn error(status: StatusCode, code: &str, detail: &str, meta: &[(&str, Value)]) -> ApiError {
    let error = ApiError::new(status, code, detail);
    if meta.is_empty() {
        error
    } else {
        error.with_meta(meta.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }
}

fn not_found() -> ApiError {
    error(StatusCode::NOT_FOUND, "NOT_FOUND", "no such calculation run", &[])
}

fn parse_id(state: &Calculations, text: &str) -> Result<Uuid, ApiError> {
    state
        .records
        .stored_id(CALCULATION_RUNS, text)
        .or_else(|| Uuid::try_parse(text).ok())
        .ok_or_else(not_found)
}

/// One request's reader or writer.
struct Opened<'db> {
    identity: Identity,
    caller: RecordCaller,
    tx: TenantTx<'db>,
    limits: CalcSettings,
}

async fn open<'db>(state: &'db Calculations, head: &RequestHead, write: bool) -> Result<Opened<'db>, ApiError> {
    let gate = state.records.gate();
    let identity = gate.identify(head).await?;
    if gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let scope = gate.scope(&identity);
    let binding = gate.binding(&identity);
    let db = state.records.db();
    let mut tx = if write {
        db.begin_tenant(&scope, binding).await
    } else {
        db.begin_tenant_read(&scope, binding).await
    }
    .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    let limits = CalcSettings::of(state.records.settings(), scope.id()).await;
    Ok(Opened {
        identity,
        caller,
        tx,
        limits,
    })
}

impl Opened<'_> {
    /// Whether the caller holds `API_ACCESS` and `permission`.
    fn holds(&self, state: &Calculations, permission: &str) -> bool {
        let gate = state.records.gate();
        gate.permission_result(&self.caller, core_api::records::API_ACCESS)
            .unwrap_or(false)
            && gate.permission_result(&self.caller, permission).unwrap_or(false)
    }

    fn user(&self, state: &Calculations) -> Result<Uuid, ApiError> {
        match state.records.gate().actor(&self.caller) {
            Some(core_metadata::Actor::User { user_id, .. }) => Ok(user_id),
            _ => Err(ApiError::forbidden("create", CALCULATION_RUNS)),
        }
    }
}

/// The run `id` the caller may read (its kind's permission), `404` otherwise.
async fn visible(state: &Calculations, opened: &mut Opened<'_>, id: &str) -> Result<Run, ApiError> {
    let id = parse_id(state, id)?;
    let run = store::get_run(&mut opened.tx, id)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(not_found)?;
    let permission = store::permissions(&mut opened.tx, std::slice::from_ref(&run.kind))
        .await
        .map_err(|e| ApiError::internal(&e))?
        .remove(&run.kind)
        .unwrap_or_else(|| "RUN_CALCULATIONS".to_owned());
    if !opened.holds(state, &permission) {
        return Err(not_found());
    }
    Ok(run)
}

/// `run` as a `calculation-runs` resource (R6).
fn resource(state: &Calculations, slug: &str, run: &Run, current: bool) -> Value {
    let id = state.records.wire_id(CALCULATION_RUNS, run.id);
    let mut relationships = Map::new();
    relationships.insert(
        "owner".to_owned(),
        json!({"data": {"type": "users", "id": state.records.wire_id("users", run.owner_id)}}),
    );
    for (name, id) in [
        ("snapshot", run.snapshot_id.map(|i| ("data-snapshots", i))),
        ("supersedes", run.supersedes_id.map(|i| (CALCULATION_RUNS, i))),
        ("verifies", run.verifies_id.map(|i| (CALCULATION_RUNS, i))),
    ] {
        if let Some((kind, id)) = id {
            relationships.insert(
                name.to_owned(),
                json!({"data": {"type": kind, "id": state.records.wire_id(kind, id)}}),
            );
        }
    }
    json!({
        "type": CALCULATION_RUNS,
        "id": id,
        "attributes": {
            "kind": run.kind,
            "key": run.key,
            "version": run.version,
            "mode": run.mode,
            "asOf": run.as_of,
            "params": run.params,
            "subjects": run.subjects,
            "failurePolicy": run.failure_policy,
            "status": run.stage(),
            "engine": run.engine,
            "subjectsTotal": run.subjects_total,
            "subjectsSkipped": run.subjects_skipped,
            "subjectsSucceeded": run.subjects_succeeded,
            "subjectsFailed": run.subjects_failed,
            "subjectsMatched": run.subjects_matched,
            "subjectsDiffer": run.subjects_differ,
            "subjectsMissing": run.subjects_missing,
            "chunksTotal": run.chunks_total,
            "chunksDone": run.chunks_done,
            "resultRecords": run.result_records,
            "errorCode": run.error_code,
            "reason": run.reason,
            "current": current,
        },
        "relationships": relationships,
        "links": {"self": format!("/{slug}/api/calculation-runs/{id}")},
    })
}

fn parse_create(state: &Calculations, bytes: &[u8]) -> Result<Request, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "the body is not a JSON document",
        )
    })?;
    if document.pointer("/data/type").and_then(Value::as_str) != Some(CALCULATION_RUNS) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "the resource's type is calculation-runs",
        ));
    }
    let attributes = document
        .pointer("/data/attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("kind", "required", "kind is required"))?;
    let text = |name: &str, required: bool| -> Result<Option<String>, ApiError> {
        match attributes.get(name) {
            Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
            None | Some(Value::Null) if !required => Ok(None),
            None | Some(Value::Null) => Err(invalid(name, "required", &format!("{name} is required"))),
            Some(_) => Err(invalid(name, "type", &format!("{name} is a string"))),
        }
    };
    let relation = |name: &str| -> Option<Uuid> {
        document
            .pointer(&format!("/data/relationships/{name}/data/id"))
            .and_then(Value::as_str)
            .and_then(|s| parse_id(state, s).ok())
    };
    for name in ["version", "status", "snapshot"] {
        if attributes.contains_key(name) {
            return Err(invalid(name, "readOnly", &format!("{name} is set by the server")));
        }
    }
    Ok(Request {
        kind: text("kind", true)?.unwrap_or_default(),
        key: text("key", true)?.unwrap_or_default(),
        mode: text("mode", false)?.unwrap_or_else(|| "CALCULATE".to_owned()),
        as_of: text("asOf", false)?,
        params: attributes.get("params").cloned().unwrap_or_else(|| json!({})),
        subjects: attributes.get("subjects").cloned().unwrap_or(Value::Null),
        failure_policy: attributes
            .get("failurePolicy")
            .cloned()
            .unwrap_or_else(|| json!({"mode": "stop"})),
        reason: text("reason", false)?,
        verifies: relation("verifies"),
        snapshot_from: text("snapshotFrom", false)?
            .map(|id| {
                parse_id(state, &id)
                    .map_err(|_| invalid("snapshotFrom", "type", "snapshotFrom is a calculation run id"))
            })
            .transpose()?,
    })
}

/// `POST /{slug}/api/calculation-runs` (R15).
pub(crate) async fn add(
    State(state): State<Calculations>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, true).await?;
        let request = parse_create(&state, &bytes)?;
        let kind = store::kind(&mut opened.tx, &request.kind)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "NOT_FOUND", "no such calculation kind", &[]))?;
        let permitted = opened.holds(&state, &kind.permission);
        let user = opened.user(&state)?;
        let gate = state.records.gate();
        let assignment = match gate.bound(&opened.identity).map(|(_, assignment)| assignment) {
            Some(assignment) => Some(assignment),
            None => sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1 \
                 AND status = 'ACTIVE'",
            )
            .bind(opened.tx.tenant().as_uuid())
            .bind(user)
            .fetch_optional(opened.tx.conn())
            .await
            .map_err(|e| ApiError::internal(&e))?,
        };
        let context = NodeContext::bound(&mut opened.tx, assignment, Some(user), &core_org_tree::hop::HopCheck)
            .await
            .map_err(|e| {
                ApiError::new(
                    StatusCode::FORBIDDEN,
                    "FORBIDDEN",
                    format!("the caller's context ended: {e}"),
                )
            })?;
        let limits = opened.limits;
        let creator = Creator {
            user,
            identity: &opened.identity,
            context: &context,
            permitted,
        };
        let run = create(&state, &mut opened.tx, &creator, &request, &limits).await?;
        let actor = gate.actor(&opened.caller).ok_or_else(ApiError::unauthorized)?;
        let receipt = super::audit::record(
            &state,
            &mut opened.tx,
            &actor,
            request_id.as_str(),
            None,
            "calculation-run.created",
            &run,
            &json!({"kind": run.kind, "key": run.key, "version": run.version, "mode": run.mode}),
        )
        .await?;
        state
            .emitter
            .outbox()
            .commit(opened.tx, vec![receipt])
            .await
            .map_err(|e| ApiError::internal(&e))?;
        Ok::<_, ApiError>(run)
    }
    .await;
    no_store(match answer {
        Err(error) => ctx.error(error),
        Ok(run) => {
            let document = json!({
                "links": {"self": format!("/{slug}/api/calculation-runs/{}", state.records.wire_id(CALCULATION_RUNS, run.id))},
                "data": resource(&state, &slug, &run, false),
            });
            let mut response = ctx.document(StatusCode::CREATED, &document);
            if let Ok(location) = HeaderValue::from_str(&format!(
                "/{slug}/api/calculation-runs/{}",
                state.records.wire_id(CALCULATION_RUNS, run.id)
            )) {
                response.headers_mut().insert(header::LOCATION, location);
            }
            response
        }
    })
}

fn query_pairs(raw: Option<&str>) -> Vec<(String, String)> {
    raw.map(|r| url::form_urlencoded::parse(r.as_bytes()).into_owned().collect())
        .unwrap_or_default()
}

fn param<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// `GET /{slug}/api/calculation-runs`.
pub(crate) async fn list(
    State(state): State<Calculations>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let pairs = query_pairs(raw.as_deref());
        let size = param(&pairs, "page[size]")
            .and_then(|s| s.parse::<usize>().ok())
            .map_or(50, |n| n.clamp(1, 200));
        let mut filter = store::Filter {
            kind: param(&pairs, "filter[kind]").map(str::to_owned),
            key: param(&pairs, "filter[key]").map(str::to_owned),
            status: param(&pairs, "filter[status]").map(str::to_owned),
            mode: param(&pairs, "filter[mode]").map(str::to_owned),
            after: None,
        };
        if let Some(after) = param(&pairs, "page[after]") {
            let id = parse_id(&state, after)?;
            filter.after = store::list_runs(
                &mut opened.tx,
                &store::Filter {
                    kind: None,
                    key: None,
                    status: None,
                    mode: None,
                    after: None,
                },
                1_000_000,
            )
            .await
            .map_err(|e| ApiError::internal(&e))?
            .into_iter()
            .find(|(run, _)| run.id == id)
            .map(|(run, micros)| (micros, run.id));
        }
        let mut page: Vec<Run> = Vec::new();
        let mut more = false;
        loop {
            let batch = store::list_runs(&mut opened.tx, &filter, i64::try_from(size + 1).unwrap_or(51))
                .await
                .map_err(|e| ApiError::internal(&e))?;
            let fetched = batch.len();
            let Some(last) = batch.last() else { break };
            filter.after = Some((last.1, last.0.id));
            let kinds: Vec<String> = batch.iter().map(|(r, _)| r.kind.clone()).collect();
            let permissions = store::permissions(&mut opened.tx, &kinds)
                .await
                .map_err(|e| ApiError::internal(&e))?;
            for (run, _) in batch {
                let permission = permissions.get(&run.kind).map_or("RUN_CALCULATIONS", String::as_str);
                if !opened.holds(&state, permission) {
                    continue;
                }
                if page.len() == size {
                    more = true;
                    break;
                }
                page.push(run);
            }
            if more || fetched <= size {
                break;
            }
        }
        let mut data = Vec::with_capacity(page.len());
        for run in &page {
            let current = store::current(&mut opened.tx, &run.kind, &run.key)
                .await
                .map_err(|e| ApiError::internal(&e))?
                == Some(run.id);
            data.push(resource(&state, &slug, run, current));
        }
        let mut links = Map::new();
        links.insert("self".to_owned(), json!(format!("/{slug}/api/calculation-runs")));
        if more && let Some(last) = page.last() {
            links.insert(
                "next".to_owned(),
                json!(format!(
                    "/{slug}/api/calculation-runs?page[after]={}&page[size]={size}",
                    last.id
                )),
            );
        }
        Ok(json!({"links": links, "data": data}))
    }
    .await;
    no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// `GET /{slug}/api/calculation-runs/{id}`.
pub(crate) async fn get(
    State(state): State<Calculations>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let run = visible(&state, &mut opened, &id).await?;
        let current = store::current(&mut opened.tx, &run.kind, &run.key)
            .await
            .map_err(|e| ApiError::internal(&e))?
            == Some(run.id);
        Ok(json!({
            "links": {"self": format!("/{slug}/api/calculation-runs/{}", state.records.wire_id(CALCULATION_RUNS, run.id))},
            "data": resource(&state, &slug, &run, current),
        }))
    }
    .await;
    no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// Run review uses lifecycle permissions and guards without giving the generic record writer
/// access to engine-owned status transitions.
async fn admit_review_stage(
    state: &Calculations,
    tx: &mut TenantTx<'_>,
    caller: &RecordCaller,
    run: &Run,
    to: &str,
    reason: Option<&str>,
) -> Result<(), ApiError> {
    use core_metadata::lifecycles::{TRANSITION_NOT_ALLOWED, host_guard, lock_calculation_stages};
    lock_calculation_stages(tx).await.map_err(ApiError::from)?;
    let entries = core_storage::definition::stored_lifecycles(tx, CALCULATION_RUNS)
        .await
        .map_err(|error| ApiError::internal(&error))?;
    let Some(lifecycle) = entries.first() else {
        return if to == "CLOSED" && run.stage() == "CALCULATED" {
            Ok(())
        } else {
            Err(invalid("status", "enum", "no calculation review stage applies"))
        };
    };
    let transition = lifecycle
        .transitions
        .iter()
        .find(|entry| entry.to == to && entry.from.iter().any(|from| from == run.stage()))
        .ok_or_else(|| {
            error(
                StatusCode::CONFLICT,
                TRANSITION_NOT_ALLOWED,
                "The requested stage does not follow the run's current stage",
                &[],
            )
        })?;
    if transition.approval_only
        || transition
            .permission
            .as_deref()
            .is_some_and(|p| !state.records.gate().holds(caller, p))
    {
        return Err(ApiError::forbidden("transition", CALCULATION_RUNS));
    }
    match (transition.reason, reason) {
        (core_model::Need::Required, None) => return Err(invalid("reason", "required", "a reason is required")),
        (core_model::Need::None, Some(_)) if to != "CLOSED" => {
            return Err(invalid("reason", "unknownAttribute", "this transition takes no reason"));
        }
        _ => {}
    }
    let resolved = state
        .records
        .engine()
        .resolve(tx, CALCULATION_RUNS, core_query::Fresh::Registry)
        .await?;
    let mut resource = resource(state, "", run, false);
    let before = resource["attributes"].take().as_object().cloned().unwrap_or_default();
    let mut after = before.clone();
    after.insert("status".to_owned(), json!(to));
    if let Some(reason) = reason {
        after.insert("reason".to_owned(), json!(reason));
    }
    host_guard(
        state.records.settings(),
        tx.tenant(),
        &resolved.collection,
        lifecycle,
        transition,
        &before,
        &after,
    )
    .await
    .map_err(ApiError::from)
}

/// R21, R25: closes `run` (locked, in `tx`): `CALCULATED` with nothing pending and the failure
/// policy met, else `409`. The run route and the flow tool `calculation.close` share it.
pub(crate) async fn close_in(
    state: &Calculations,
    tx: &mut TenantTx<'_>,
    attribution: (&RecordCaller, &core_metadata::Actor),
    correlation: &str,
    run: &Run,
    reason: Option<&str>,
) -> Result<kn_outbox::PendingReceipt, ApiError> {
    if run.status == "CLOSED" {
        return Err(error(
            StatusCode::CONFLICT,
            "CALCULATION_RUN_CLOSED",
            "the run is already closed",
            &[],
        ));
    }
    let pending = store::pending_count(tx, run.id)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let policy = Failure::parse(&run.failure_policy).unwrap_or(Failure::Stop);
    let failed = u64::try_from(run.subjects_failed).unwrap_or(0);
    if run.mode != "CALCULATE" || run.status != "CALCULATED" || pending > 0 || !policy.closable(failed) {
        return Err(error(
            StatusCode::CONFLICT,
            "CALCULATION_RUN_NOT_COMPLETE",
            "the run is not complete",
            &[("pending", json!(pending)), ("failed", json!(run.subjects_failed))],
        ));
    }
    let (caller, actor) = attribution;
    admit_review_stage(state, tx, caller, run, "CLOSED", reason).await?;
    store::finish_run(tx, run.id, "CLOSED", reason)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let user = actor.stamp(tx.tenant()).unwrap_or(run.owner_id);
    super::audit::stage(
        &state.emitter,
        tx,
        run,
        (Some(run.stage()), "CLOSED"),
        user,
        correlation,
        None,
    )
    .await?;
    super::audit::record(
        state,
        tx,
        actor,
        correlation,
        None,
        "calculation-run.closed",
        run,
        &json!({"kind": run.kind, "key": run.key, "version": run.version, "subjects": run.subjects_total}),
    )
    .await
}

/// `GET /{slug}/api/calculation-runs/{id}/subjects` (R16).
pub(crate) async fn subjects(
    State(state): State<Calculations>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, false).await?;
        let run = visible(&state, &mut opened, &id).await?;
        let pairs = query_pairs(raw.as_deref());
        let size = param(&pairs, "page[size]")
            .and_then(|s| s.parse::<i64>().ok())
            .map_or(100, |n| n.clamp(1, 1000));
        let after = param(&pairs, "page[after]")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0);
        let rows = store::list_subjects(
            &mut opened.tx,
            run.id,
            param(&pairs, "filter[status]"),
            param(&pairs, "filter[errorCode]"),
            after,
            size + 1,
        )
        .await
        .map_err(|e| ApiError::internal(&e))?;
        let more = i64::try_from(rows.len()).unwrap_or(0) > size;
        let page: Vec<_> = rows.into_iter().take(usize::try_from(size).unwrap_or(100)).collect();
        let mut links = Map::new();
        let base = format!(
            "/{slug}/api/calculation-runs/{}/subjects",
            state.records.wire_id(CALCULATION_RUNS, run.id)
        );
        links.insert("self".to_owned(), json!(base));
        if more && let Some(last) = page.last() {
            links.insert(
                "next".to_owned(),
                json!(format!("{base}?page[after]={}&page[size]={size}", last.ordinal)),
            );
        }
        let data: Vec<Value> = page
            .iter()
            .map(|s| {
                json!({
                    "type": "calculation-subjects",
                    "id": s.id.to_string(),
                    "attributes": {
                        "ordinal": s.ordinal,
                        "subjectId": s.subject_id.to_string(),
                        "status": s.status,
                        "attempts": s.attempts,
                        "inputHash": s.input_hash,
                        "resultHash": s.result_hash,
                        "engineDigest": s.engine_digest,
                        "errorCode": s.error_code,
                        "errorCause": s.error_cause,
                        "durationMs": s.duration_ms,
                    },
                })
            })
            .collect();
        Ok(json!({"links": links, "data": data}))
    }
    .await;
    no_store(match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    })
}

/// Move a calculation to a review stage, cancel it, or close it (R8, R13, R21, R25).
pub(crate) async fn patch(
    State(state): State<Calculations>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, true).await?;
        let document: Value = serde_json::from_slice(&bytes).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "the body is not a JSON document",
            )
        })?;
        let attributes = document
            .pointer("/data/attributes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for name in attributes.keys() {
            if name != "status" && name != "reason" {
                return Err(invalid(
                    name,
                    "immutable",
                    "a calculation run's attributes never change",
                ));
            }
        }
        let want = match attributes.get("status").and_then(Value::as_str) {
            Some(status) if !status.is_empty() && status.len() <= 50 => status.to_owned(),
            _ => return Err(invalid("status", "enum", "status names a calculation stage")),
        };
        let reason = attributes.get("reason").and_then(Value::as_str).map(str::to_owned);
        let seen = visible(&state, &mut opened, &id).await?;
        let run = store::lock_run(&mut opened.tx, seen.id)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(not_found)?;
        let actor = state
            .records
            .gate()
            .actor(&opened.caller)
            .ok_or_else(ApiError::unauthorized)?;
        let receipt = if want == "CANCELLED" {
            match run.status.as_str() {
                "CANCELLED" => None,
                "CLOSED" => {
                    return Err(error(
                        StatusCode::CONFLICT,
                        "CALCULATION_RUN_CLOSED",
                        "a closed run cannot be cancelled",
                        &[],
                    ));
                }
                "FAILED" => {
                    return Err(error(
                        StatusCode::CONFLICT,
                        "CALCULATION_RUN_FINAL",
                        "the run has already ended",
                        &[],
                    ));
                }
                _ => {
                    store::finish_run(&mut opened.tx, run.id, "CANCELLED", reason.as_deref())
                        .await
                        .map_err(|e| ApiError::internal(&e))?;
                    Some(
                        super::audit::record(
                            &state,
                            &mut opened.tx,
                            &actor,
                            request_id.as_str(),
                            None,
                            "calculation-run.cancelled",
                            &run,
                            &json!({
                                "kind": run.kind, "key": run.key, "version": run.version,
                                "reason": reason.clone().unwrap_or_else(|| "CANCELLED".to_owned()),
                            }),
                        )
                        .await?,
                    )
                }
            }
        } else if want == "CLOSED" {
            Some(
                close_in(
                    &state,
                    &mut opened.tx,
                    (&opened.caller, &actor),
                    request_id.as_str(),
                    &run,
                    reason.as_deref(),
                )
                .await?,
            )
        } else {
            if core_calculations::stages::engine_owned(&want) || run.status != "CALCULATED" || run.mode != "CALCULATE" {
                return Err(invalid(
                    "status",
                    "enum",
                    "the requested calculation stage is engine-owned or unavailable",
                ));
            }
            admit_review_stage(&state, &mut opened.tx, &opened.caller, &run, &want, reason.as_deref()).await?;
            store::set_review_stage(&mut opened.tx, run.id, &want)
                .await
                .map_err(|error| ApiError::internal(&error))?;
            None
        };
        let after = store::get_run(&mut opened.tx, run.id)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(not_found)?;
        if after.stage() != "CLOSED" {
            let user = actor.stamp(opened.tx.tenant()).unwrap_or(run.owner_id);
            super::audit::stage(
                &state.emitter,
                &mut opened.tx,
                &run,
                (Some(run.stage()), after.stage()),
                user,
                request_id.as_str(),
                None,
            )
            .await?;
        }
        state
            .emitter
            .outbox()
            .commit(opened.tx, receipt.into_iter().collect())
            .await
            .map_err(|e| ApiError::internal(&e))?;
        Ok::<_, ApiError>(after)
    }
    .await;
    no_store(match answer {
        Ok(run) => ctx.document(
            StatusCode::OK,
            &json!({
                "links": {"self": format!("/{slug}/api/calculation-runs/{}", state.records.wire_id(CALCULATION_RUNS, run.id))},
                "data": resource(&state, &slug, &run, false),
            }),
        ),
        Err(error) => ctx.error(error),
    })
}

/// `POST /{slug}/api/calculation-runs/{id}/subject-retries` (R20): `status: FAILED` or `subjects`.
pub(crate) async fn retries(
    State(state): State<Calculations>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, true).await?;
        let document: Value = serde_json::from_slice(&bytes).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "the body is not a JSON document",
            )
        })?;
        let attributes = document
            .pointer("/data/attributes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let ids: Option<Vec<Uuid>> = match (attributes.get("status"), attributes.get("subjects")) {
            (Some(Value::String(s)), None) if s == "FAILED" => None,
            (None, Some(Value::Array(list))) => Some(
                list.iter()
                    .map(|v| v.as_str().and_then(|s| s.parse().ok()))
                    .collect::<Option<Vec<Uuid>>>()
                    .ok_or_else(|| invalid("subjects", "type", "every subject is a UUID"))?,
            ),
            _ => {
                return Err(invalid(
                    "status",
                    "required",
                    "name status FAILED or a list of subjects",
                ));
            }
        };

        let seen = visible(&state, &mut opened, &id).await?;
        let run = store::lock_run(&mut opened.tx, seen.id)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(not_found)?;
        if !matches!(run.status.as_str(), "CALCULATED" | "CALCULATING" | "FAILED") || run.mode != "CALCULATE" {
            return Err(error(
                StatusCode::CONFLICT,
                "CALCULATION_RUN_CLOSED",
                "the run is closed or cancelled",
                &[],
            ));
        }
        let reset = store::retry_failed(&mut opened.tx, run.id, ids.as_deref())
            .await
            .map_err(|e| ApiError::internal(&e))?;
        if reset > 0 {
            let limits = opened.limits;
            let kind = store::kind(&mut opened.tx, &run.kind)
                .await
                .map_err(|e| ApiError::internal(&e))?;
            let _ = kind;
            let user = opened.user(&state)?;
            super::audit::stage(
                &state.emitter,
                &mut opened.tx,
                &run,
                (Some(run.stage()), "CALCULATING"),
                user,
                request_id.as_str(),
                None,
            )
            .await?;
            let gate = state.records.gate();
            let assignment = gate.bound(&opened.identity).map(|(_, assignment)| assignment);
            let context = NodeContext::bound(&mut opened.tx, assignment, Some(user), &core_org_tree::hop::HopCheck)
                .await
                .map_err(|e| {
                    ApiError::new(
                        StatusCode::FORBIDDEN,
                        "FORBIDDEN",
                        format!("the caller's context ended: {e}"),
                    )
                })?;
            let first = i64::from(run.chunks_total).min(i64::try_from(limits.max_parallel_chunks).unwrap_or(4));
            for chunk in 0..first {
                state
                    .queue
                    .enqueue(
                        &mut opened.tx,
                        &context,
                        NewJob::new(
                            CHUNK_KIND,
                            json!({"run": run.id, "chunk": chunk, "generation": run.chunk_generation + 1}),
                        )
                        .with_policy(limits.chunk_policy()),
                    )
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
            }
        }
        opened.tx.commit().await.map_err(|e| ApiError::internal(&e))?;
        Ok::<_, ApiError>((run.id, reset))
    }
    .await;
    no_store(match answer {
        Ok((run, reset)) => ctx.document(
            StatusCode::CREATED,
            &json!({
                "data": {
                    "type": "calculation-subject-retries",
                    "id": Uuid::now_v7().to_string(),
                    "attributes": {"reset": reset},
                    "relationships": {"run": {"data": {"type": CALCULATION_RUNS, "id": run.to_string()}}},
                },
                "links": {"self": format!("/{slug}/api/calculation-runs/{run}")},
            }),
        ),
        Err(error) => ctx.error(error),
    })
}

/// `DELETE /{slug}/api/calculation-runs/{id}` (R29): a `CANCELLED` or `FAILED` run only; it
/// enqueues `core.calculation.purge` and answers `202`.
pub(crate) async fn remove(
    State(state): State<Calculations>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = open(&state, &head, true).await?;
        let seen = visible(&state, &mut opened, &id).await?;
        let run = store::lock_run(&mut opened.tx, seen.id)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(not_found)?;
        match run.status.as_str() {
            "CANCELLED" | "FAILED" => {}
            "CLOSED" => {
                return Err(error(
                    StatusCode::CONFLICT,
                    "CALCULATION_RUN_CLOSED",
                    "a closed run is deleted only by retention",
                    &[],
                ));
            }
            _ => {
                return Err(error(
                    StatusCode::CONFLICT,
                    "CALCULATION_RUN_ACTIVE",
                    "the run is not final",
                    &[("runId", json!(state.records.wire_id(CALCULATION_RUNS, run.id)))],
                ));
            }
        }
        let user = opened.user(&state)?;
        let gate = state.records.gate();
        let assignment = gate.bound(&opened.identity).map(|(_, assignment)| assignment);
        let context = NodeContext::bound(&mut opened.tx, assignment, Some(user), &core_org_tree::hop::HopCheck)
            .await
            .map_err(|e| {
                ApiError::new(
                    StatusCode::FORBIDDEN,
                    "FORBIDDEN",
                    format!("the caller's context ended: {e}"),
                )
            })?;
        state
            .queue
            .enqueue(
                &mut opened.tx,
                &context,
                NewJob::new(super::PURGE_KIND, json!({"run": run.id})).with_policy(opened.limits.chunk_policy()),
            )
            .await
            .map_err(|e| ApiError::internal(&e))?;
        opened.tx.commit().await.map_err(|e| ApiError::internal(&e))?;
        Ok::<_, ApiError>(())
    }
    .await;
    no_store(match answer {
        Ok(()) => ctx.document(StatusCode::ACCEPTED, &json!({"meta": {"purging": true}})),
        Err(error) => ctx.error(error),
    })
}
