//! A saved report run by whoever opens it (kn-dev spec p11/02 R7, R26–R28). **Security path.**
//!
//! - `POST /{slug}/api/report-runs`: `live` answers the figures with the run and keeps none of them,
//!   or, asked with `maxAgeSeconds`, for a few minutes ([`super::reuse`]); `background` queues [`super::background`]'s job.
//! - `GET /{slug}/api/report-runs[/{id}]`: the generic reads, of the caller's own runs.
//! - `PATCH /{slug}/api/report-runs/{id}`: stops a waiting or running one.
//! - `GET /{slug}/api/report-runs/{id}/result`: a background run's result, for the person who ran it,
//!   while their access is what it was built with.
//!
//! A run's row holds no figure, so it outlives the access of the person who ran it; a result does
//! not.

use std::sync::Arc;

use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::{Gate, context};
use core_api::routes;
use core_authz::RecordGate;
use core_authz::records::Identity;
use core_metadata::store::Tx;
use core_reporting::facts::{Gathered, Rules};
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_jobs::NewJob;
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use sqlx::types::Json;
use uuid::Uuid;

use super::concurrency::{Limits, Runs, busy};
use super::facts::{Cost, Counted};
use super::reuse::{self, Hit, Mark};
use super::rules::{REPORTS, RUNS};
use super::summaries::{self, Noted};
use super::{Asked, Definition, Ready, Records, ai, answered, background, bound, broken, internal, live_until};
use super::{malformed, measured, member, no_report, ready, refused, sent};
use crate::form_documents::seal::{REPORT_RESULT, Sealer};

/// The runs.
pub(super) const PATH: &str = "/{slug}/api/report-runs";
/// One run.
pub(super) const ONE_PATH: &str = "/{slug}/api/report-runs/{id}";
/// Its kept result.
pub(super) const RESULT_PATH: &str = "/{slug}/api/report-runs/{id}/result";
/// The type of a run's figures.
const RESULTS: &str = "report-results";
const MAX_WAITING: &str = "reports.background.max-per-user";

pub(super) fn add<S>(routes: Routes<S>, runs: Arc<Runs>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes
        .get_api(PATH, &routes::LIST, list)
        .post_api(
            PATH,
            &routes::NONE,
            move |state: State<Records>, id: RequestId, head: RequestHead, bytes: Bytes| {
                let runs = runs.clone();
                async move { create(state, id, head, bytes, &runs).await }
            },
        )
        .get_api(ONE_PATH, &routes::GET, one)
        .patch_api(ONE_PATH, &routes::NONE, change)
        .get_api(RESULT_PATH, &routes::NONE, result)
}

/// `GET /{slug}/api/report-runs`: the generic list.
async fn list(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let params = core_api::records::query_params(&head);
    core_api::records::list_with(State(state), request_id, head, RUNS, &params).await
}

/// `GET /{slug}/api/report-runs/{id}`: the generic read.
async fn one(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let params = core_api::records::query_params(&head);
    let mut response = core_api::records::get_with(State(state), request_id, head, RUNS, id, &params).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `POST /{slug}/api/report-runs` (R26).
async fn create(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
    runs: &Runs,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, run(&state, &ctx, &head, &bytes, runs)).await
}

/// `PATCH /{slug}/api/report-runs/{id}` (R27).
async fn change(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, cancel(&state, &ctx, &head, &id, &bytes)).await
}

/// `GET /{slug}/api/report-runs/{id}/result` (R28).
async fn result(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, kept(&state, &ctx, &head, &id)).await
}

/// A run's row.
#[derive(sqlx::FromRow)]
struct Run {
    id: Uuid,
    report_id: Uuid,
    user_id: Uuid,
    mode: String,
    status: String,
    parameters: Json<Value>,
    started_at: Option<String>,
    duration_ms: Option<i32>,
    datasets: Json<Value>,
    database_ms: Option<i32>,
    rows_read: Option<i64>,
    definition_hash: String,
    result_until: Option<String>,
    created_at: String,
    updated_at: String,
}

const RUN: &str = "SELECT id, report_id, user_id, mode, status, parameters, \
     to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS started_at, duration_ms, \
     datasets, database_ms, rows_read, definition_hash, \
     to_char(result_until AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS result_until, \
     to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
     to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS updated_at \
     FROM report_run WHERE tenant_id = $1 AND id = $2 AND user_id = $3";

/// `user`'s own run `id`: anyone else's is not there (R7).
async fn own(tx: &mut TenantTx<'_>, id: Uuid, user: Uuid) -> Result<Run, ApiError> {
    sqlx::query_as(RUN)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(user)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?
        .ok_or_else(no_run)
}

fn no_run() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "There is no report run with this id.",
    )
}

/// `run` as a `report-runs` resource; `answers` when its figures stand beside it.
fn resource(state: &Records, ctx: &Context, run: &Run, answers: bool) -> Value {
    let id = state.wire_id(RUNS, run.id);
    let to_one = |kind: &str, id: String| json!({"data": {"type": kind, "id": id}});
    let mut relationships = Map::from_iter([
        (
            "report".to_owned(),
            to_one(REPORTS, state.wire_id(REPORTS, run.report_id)),
        ),
        ("user".to_owned(), to_one("users", state.wire_id("users", run.user_id))),
    ]);
    if answers {
        relationships.insert("result".to_owned(), to_one(RESULTS, id.clone()));
    }
    json!({
        "type": RUNS,
        "id": id,
        "attributes": {
            "mode": run.mode,
            "status": run.status,
            "parameters": run.parameters,
            "startedAt": run.started_at,
            "durationMs": run.duration_ms,
            "datasets": run.datasets,
            "databaseMs": run.database_ms,
            "rowsRead": run.rows_read,
            "definitionHash": run.definition_hash,
            "resultUntil": run.result_until,
            "createdAt": run.created_at,
            "updatedAt": run.updated_at,
        },
        "relationships": relationships,
        "links": {"self": ctx.links.path(&[RUNS, id.as_str()])},
    })
}

/// Each dataset of `result` and how it ended.
pub(super) fn ended(result: &Value) -> Value {
    let datasets = result["datasets"].as_array().map(Vec::as_slice).unwrap_or_default();
    datasets
        .iter()
        .map(|dataset| json!({"key": dataset["key"], "status": dataset["status"]}))
        .collect()
}

/// How a run that answered ended.
pub(super) fn status_of(timed_out: bool) -> &'static str {
    if timed_out { "timedOut" } else { "completed" }
}

/// A run to store.
struct New<'a> {
    id: Uuid,
    report: Uuid,
    user: Uuid,
    mode: &'static str,
    status: &'static str,
    parameters: &'a Map<String, Value>,
    /// When a live one began, and how long it took.
    began: Option<(jiff::Timestamp, i32)>,
    datasets: Value,
    hash: &'a str,
    /// What a background run needs to run again as its person.
    request: Option<Value>,
    /// What it cost; `None` for one that has not run.
    cost: Option<Cost>,
}

/// Logs the run that the file of a report was made from, and answers its id (kn-dev spec p11/05 R14).
pub(super) async fn filed(
    tx: &mut TenantTx<'_>,
    report: Uuid,
    user: Uuid,
    parameters: &Map<String, Value>,
    began: (jiff::Timestamp, i32),
    read: &super::contents::Read,
) -> Result<Uuid, ApiError> {
    let new = New {
        id: Uuid::now_v7(),
        report,
        user,
        mode: "background",
        status: "completed",
        parameters,
        began: Some(began),
        datasets: read.contents.ended(),
        hash: &read.hash,
        request: None,
        cost: Some(read.cost),
    };
    Ok(insert(tx, new).await?.id)
}

/// Stores `new` and answers it. The report may be gone since it was read.
async fn insert(tx: &mut TenantTx<'_>, new: New<'_>) -> Result<Run, ApiError> {
    let stored = sqlx::query(
        "INSERT INTO report_run (id, tenant_id, report_id, user_id, mode, status, parameters, started_at, \
         duration_ms, datasets, definition_hash, request, database_ms, rows_read, created_by, updated_by) \
         SELECT $2, $1, id, $4, $5, $6, $7, $8::text::timestamptz, $9, $10, $11, $12, $13, $14, $4, $4 \
         FROM report WHERE tenant_id = $1 AND id = $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(new.id)
    .bind(new.report)
    .bind(new.user)
    .bind(new.mode)
    .bind(new.status)
    .bind(Json(new.parameters))
    .bind(new.began.map(|(at, _)| at.to_string()))
    .bind(new.began.map(|(_, took)| took))
    .bind(Json(new.datasets))
    .bind(new.hash)
    .bind(new.request.map(Json))
    .bind(new.cost.map(Cost::database_ms))
    .bind(new.cost.map(Cost::rows_read))
    .execute(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    if stored.rows_affected() == 0 {
        return Err(no_report());
    }
    own(tx, new.id, new.user).await
}

pub(super) async fn write<'s>(state: &'s Records, identity: &Identity) -> Result<TenantTx<'s>, ApiError> {
    let gate = state.gate();
    state
        .db()
        .begin_tenant(&gate.scope(identity), gate.binding(identity))
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))
}

pub(super) async fn commit(tx: TenantTx<'_>) -> Result<(), ApiError> {
    tx.commit().await.map_err(|error| ApiError::busy(&error.to_string()))
}

fn began(ctx: &Context, status: StatusCode, data: Value, included: Option<Value>) -> Response {
    let location = data["links"]["self"]
        .as_str()
        .and_then(|link| HeaderValue::from_str(link).ok());
    let mut document = json!({"data": data});
    if let Some(included) = included {
        document["included"] = json!([included]);
    }
    let mut response = ctx.document(status, &document);
    if let Some(location) = location {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}

async fn run(
    state: &Records,
    ctx: &Context,
    head: &RequestHead,
    bytes: &[u8],
    runs: &Runs,
) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let mut sent = sent(
        bytes,
        Target::Create(RUNS),
        &["parameters", "timeZone", "datasets", "mode", "summary", "maxAgeSeconds"],
        &[("report", REPORTS)],
    )?;
    let queued = match sent.attributes.remove("mode") {
        None => false,
        Some(mode) if mode == "live" => false,
        Some(mode) if mode == "background" => true,
        Some(_) => return Err(malformed("/data/attributes/mode", "The mode is live or background.")),
    };
    let summary = match sent.attributes.remove("summary") {
        None => false,
        Some(Value::Bool(summary)) => summary,
        Some(_) => return Err(malformed("/data/attributes/summary", "This is true or false.")),
    };
    if summary {
        ai::in_person(&identity)?;
    }
    let max_age = reuse::max_age(sent.attributes.remove("maxAgeSeconds"), &view)?;
    if max_age.is_some() && (queued || summary) {
        return Err(malformed(
            "/data/attributes/maxAgeSeconds",
            "Only a live run without a summary can answer with figures from before.",
        ));
    }
    // Kn-dev spec p11/07 R5: one who asks for the person keeps nothing and gets nothing kept.
    let max_age = max_age.filter(|_| !ai::is_stand_in(&identity));
    let asked = Asked::read(sent.attributes)?;
    let named = sent
        .named
        .remove("report")
        .ok_or_else(|| malformed("/data/relationships/report", "Name the report to run."))?;
    let report = state.stored_id(REPORTS, &named).ok_or_else(no_report)?;
    if queued {
        return queue(state, ctx, identity, user, &view, report, asked).await;
    }
    let tenant = state.gate().scope(&identity).id();
    let reader = identity.clone();
    let (done, began_at, took) = measured(tenant, async {
        // As a preview: the place before the transaction, and the transaction gone with this block,
        // so the row below is written after the snapshot closed.
        let _place = runs.enter(tenant, user, &Limits::of(&view)).await?;
        let ends = live_until(&view);
        let (began, clock) = (jiff::Timestamp::now(), std::time::Instant::now());
        let wants = Wants { summary, max_age, ends };
        let done = figures(state, reader, user, &view, report, &asked, wants).await?;
        let took = i32::try_from(clock.elapsed().as_millis()).unwrap_or(i32::MAX);
        let timed_out = matches!(&done, Figures::Ran(done) if done.0.ran.timed_out);
        Ok(((done, began, took), timed_out))
    })
    .await?;
    let (Finished { ran, hash, cost, .. }, noted, mark) = match done {
        Figures::Kept(hit) => return again(state, ctx, &identity, user, hit).await,
        Figures::Ran(done) => *done,
    };
    let id = Uuid::now_v7();
    // Sealed before the transaction: its key may have to be fetched.
    let sealed = match mark.filter(|_| reuse::is_whole(&ran.result)) {
        Some(mark) => {
            let sealer = Sealer::of(state.engine(), tenant)?;
            let result = ran.result.to_string();
            Some((mark, sealer.sealed(REPORT_RESULT, id, result.as_bytes()).await?))
        }
        None => None,
    };
    let new = New {
        id,
        report,
        user,
        mode: "live",
        status: status_of(ran.timed_out),
        parameters: &asked.parameters,
        began: Some((began_at, took)),
        datasets: ended(&ran.result),
        hash: &hash,
        request: None,
        cost: Some(cost),
    };
    let mut tx = write(state, &identity).await?;
    let mut row = insert(&mut tx, new).await?;
    if let Some((mark, sealed)) = sealed {
        reuse::keep(&mut tx, id, &mark, &sealed).await?;
        row = own(&mut tx, id, user).await?;
    }
    commit(tx).await?;
    // The figures never wait for the words, nor fail with them (kn-dev spec p11/03 R30).
    let summary = match noted {
        None => None,
        Some(noted) => summaries::ask(state, &identity, user, &view, row.id, noted)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(code = error.code(), "a report ran without its summary");
                None
            }),
    };
    let mut data = resource(state, ctx, &row, true);
    if let Some(id) = summary {
        data["relationships"]["summary"] = json!({"data": {"type": summaries::SUMMARIES, "id": id.to_string()}});
    }
    let included = json!({"type": RESULTS, "id": state.wire_id(RUNS, row.id), "attributes": ran.result});
    Ok(began(ctx, StatusCode::CREATED, data, Some(included)))
}

/// `200` with the run `hit` came from, and its figures (kn-dev spec p11/07 R5).
async fn again(
    state: &Records,
    ctx: &Context,
    identity: &Identity,
    user: Uuid,
    hit: Hit,
) -> Result<Response, ApiError> {
    let tenant = state.gate().scope(identity).id();
    let plain = Sealer::of(state.engine(), tenant)?
        .open(REPORT_RESULT, hit.run, &hit.sealed)
        .await?;
    let attributes: Value = serde_json::from_slice(plain.expose()).map_err(|error| ApiError::internal(&error))?;
    let row = {
        let mut tx = write(state, identity).await?;
        own(&mut tx, hit.run, user).await?
    };
    let included = json!({"type": RESULTS, "id": state.wire_id(RUNS, row.id), "attributes": attributes});
    Ok(began(
        ctx,
        StatusCode::OK,
        resource(state, ctx, &row, true),
        Some(included),
    ))
}

/// What a live run is asked for beside its figures.
struct Wants {
    summary: bool,
    /// How old figures may be, in seconds.
    max_age: Option<u64>,
    ends: tokio::time::Instant,
}

/// What came of a live run.
enum Figures {
    /// Someone asked the same a moment ago.
    Kept(Hit),
    /// It ran; with what its summary is made from when there will be one, and what it is kept as.
    Ran(Box<(Finished, Option<Noted>, Option<Mark>)>),
}

/// The figures of the saved report `report` as `user`.
async fn figures(
    state: &Records,
    identity: Identity,
    user: Uuid,
    view: &View,
    report: Uuid,
    asked: &Asked,
    wants: Wants,
) -> Result<Figures, ApiError> {
    let assignment = state.gate().bound(&identity).map(|(_, assignment)| assignment);
    let mut ready = ready(
        state,
        identity,
        user,
        view,
        Definition::Saved(report),
        asked.zone.clone(),
        RUNS,
    )
    .await?;
    let mark = match wants.max_age {
        Some(seconds) => match reuse::look(&mut ready, report, assignment, asked, seconds).await? {
            (_, Some(hit)) => return Ok(Figures::Kept(hit)),
            (mark, None) => Some(mark),
        },
        None => None,
    };
    let plan = match wants.summary {
        true => summaries::plan(&mut ready, view, report, assignment).await?,
        false => None,
    };
    let rules = plan.as_ref().map(|plan| &plan.rules);
    let mut done = finish(ready, &asked.parameters, asked.datasets.as_deref(), wants.ends, rules).await?;
    let noted = plan
        .zip(done.gathered.take())
        .and_then(|(plan, gathered)| plan.noted(gathered));
    Ok(Figures::Ran(Box::new((done, noted, mark))))
}

/// A run that answered.
pub(super) struct Finished {
    pub(super) ran: core_reporting::Ran,
    pub(super) hash: String,
    /// What a summary is made from, for the rules given.
    gathered: Option<Gathered>,
    pub(super) cost: Cost,
}

/// Runs what is `ready` and closes its snapshot.
pub(super) async fn finish(
    ready: Ready<'_, RecordGate>,
    parameters: &Map<String, Value>,
    datasets: Option<&[String]>,
    ends: tokio::time::Instant,
    rules: Option<&Rules>,
) -> Result<Finished, ApiError> {
    let Ready {
        mut session,
        checked,
        facts,
        hash,
        ..
    } = ready;
    let sound = checked.sound.as_ref().ok_or_else(broken)?;
    bound(&mut session, ends).await?;
    let mut reads = Counted::new(&mut session);
    let (ran, gathered) = core_reporting::noting(sound, parameters, datasets, &facts, &mut reads, rules)
        .await
        .map_err(refused)?;
    Ok(Finished {
        ran,
        hash,
        gathered,
        cost: reads.cost,
    })
}

/// R27: what would refuse the run refuses it here; the rest waits in the queue.
async fn queue(
    state: &Records,
    ctx: &Context,
    identity: Identity,
    user: Uuid,
    view: &View,
    report: Uuid,
    asked: Asked,
) -> Result<Response, ApiError> {
    if identity.is_delegated() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "An assistant or an app runs a report live. Only its person can queue one.",
        ));
    }
    let (hash, zone) = {
        let zone = asked.zone.clone();
        let ready = ready(
            state,
            identity.clone(),
            user,
            view,
            Definition::Saved(report),
            zone,
            RUNS,
        )
        .await?;
        let sound = ready.checked.sound.as_ref().ok_or_else(broken)?;
        core_reporting::admits(sound, &asked.parameters, asked.datasets.as_deref(), &ready.facts).map_err(refused)?;
        (ready.hash, ready.facts.clock.time_zone)
    };
    let gate = state.gate();
    let mut tx = write(state, &identity).await?;
    gate.lock_caller(&identity, &mut tx).await?;
    let tenant = tx.tenant().as_uuid();
    // Two requests of one person count one after the other.
    core_metadata::store::advisory_lock(&mut Tx::Tenant(&mut tx), &format!("report-runs/{tenant}/{user}")).await?;
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM report_run WHERE tenant_id = $1 AND user_id = $2 AND mode = 'background' \
         AND status IN ('queued', 'running')",
    )
    .bind(tenant)
    .bind(user)
    .fetch_one(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    if u64::try_from(active).unwrap_or(0) >= view.u64_or(MAX_WAITING, 2) {
        return Err(busy());
    }
    let new = New {
        id: Uuid::now_v7(),
        report,
        user,
        mode: "background",
        status: "queued",
        parameters: &asked.parameters,
        began: None,
        datasets: json!([]),
        hash: &hash,
        request: Some(json!({"timeZone": zone, "datasets": asked.datasets})),
        cost: None,
    };
    let row = insert(&mut tx, new).await?;
    let job = NewJob::new(background::KIND, json!({"run": row.id})).with_policy(background::policy(view));
    ai::enqueue(state, &mut tx, &identity, user, job).await?;
    commit(tx).await?;
    Ok(began(
        ctx,
        StatusCode::ACCEPTED,
        resource(state, ctx, &row, false),
        None,
    ))
}

async fn cancel(
    state: &Records,
    ctx: &Context,
    head: &RequestHead,
    id: &str,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let (identity, user, _) = member(state, head).await?;
    let sent = sent(bytes, Target::Update(RUNS, id), &["status"], &[])?;
    if sent.attributes.get("status").and_then(Value::as_str) != Some("cancelled") {
        return Err(malformed("/data/attributes/status", "A run can only be cancelled."));
    }
    let run = state.stored_id(RUNS, id).ok_or_else(no_run)?;
    let gate = state.gate();
    let mut tx = write(state, &identity).await?;
    let caller = gate.caller(&identity, &mut tx).await?;
    if !gate.permission_result(&caller, core_api::records::API_ACCESS)? {
        return Err(ApiError::forbidden("edit", RUNS));
    }
    let stopped = sqlx::query(
        "UPDATE report_run SET status = 'cancelled', request = NULL, updated_at = now(), updated_by = $3 \
         WHERE tenant_id = $1 AND id = $2 AND user_id = $3 AND status IN ('queued', 'running')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run)
    .bind(user)
    .execute(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    let row = own(&mut tx, run, user).await?;
    if stopped.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REPORT_RUN_ENDED",
            "This run has ended, so there is nothing to stop.",
        ));
    }
    commit(tx).await?;
    Ok(ctx.document(StatusCode::OK, &json!({"data": resource(state, ctx, &row, false)})))
}

/// The nodes at and below the transaction's own, as one value: a move, a new node or a removed one
/// changes it.
const TREE: &str = "SELECT count(*) || ':' || coalesce(sum(hashtextextended(descendant_id || ':' || depth, 0)), 0) \
     FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2";

/// R28: what a result was built with: where its reader works, the tree there, the definition, and
/// for each collection it names the rows and the fields they may read. Read in the snapshot the
/// figures come from.
pub(super) async fn fingerprint(
    ready: &mut Ready<'_, RecordGate>,
    assignment: Option<Uuid>,
) -> Result<Vec<u8>, ApiError> {
    let scopes = ready
        .facts
        .collections
        .iter()
        .map(|(name, scoped)| (name.clone(), json!(scoped.as_ref().map(|scoped| scoped.scope.mark()))))
        .collect();
    mark(&mut ready.session.tx, assignment, &ready.hash, scopes).await
}

/// The digest of an access: the place, its tree, the definition and what may be read of each
/// collection.
pub(super) async fn mark(
    tx: &mut TenantTx<'_>,
    assignment: Option<Uuid>,
    definition: &str,
    scopes: Map<String, Value>,
) -> Result<Vec<u8>, ApiError> {
    let node = tx.node();
    let tree: String = sqlx::query_scalar(TREE)
        .bind(tx.tenant().as_uuid())
        .bind(node)
        .fetch_one(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let access = json!({
        "node": node,
        "assignment": assignment,
        "tree": tree,
        "definition": definition,
        "collections": scopes,
    });
    Ok(Sha256::digest(access.to_string().as_bytes()).to_vec())
}

const KEPT: &str = "SELECT fingerprint, result FROM report_run_result \
     WHERE tenant_id = $1 AND id = $2 AND expires_at > now()";

async fn kept(state: &Records, ctx: &Context, head: &RequestHead, id: &str) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let run = state.stored_id(RUNS, id).ok_or_else(no_run)?;
    let tenant = state.gate().scope(&identity).id();
    let assignment = state.gate().bound(&identity).map(|(_, assignment)| assignment);
    let row = {
        let mut tx = write(state, &identity).await?;
        own(&mut tx, run, user).await?
    };
    if matches!(row.status.as_str(), "queued" | "running") {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REPORT_RUN_NOT_ENDED",
            "This run has not ended yet.",
        ));
    }
    // `404` for a report they may no longer open.
    let mut ready = ready(
        state,
        identity,
        user,
        &view,
        Definition::Saved(row.report_id),
        None,
        RUNS,
    )
    .await?;
    let now = fingerprint(&mut ready, assignment).await?;
    let found: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(KEPT)
        .bind(tenant.as_uuid())
        .bind(run)
        .fetch_optional(ready.session.tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    // The key may have to be fetched, so no transaction stays open.
    drop(ready);
    let (then, sealed) = found.ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "The result of this run is no longer kept.",
        )
    })?;
    if then != now {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REPORT_RESULT_OUTDATED",
            "What you can see, or the report, changed since this ran. Run it again.",
        ));
    }
    let plain = Sealer::of(state.engine(), tenant)?
        .open(REPORT_RESULT, run, &sealed)
        .await?;
    let attributes: Value = serde_json::from_slice(plain.expose()).map_err(|error| ApiError::internal(&error))?;
    let data = json!({"type": RESULTS, "id": state.wire_id(RUNS, run), "attributes": attributes});
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}

/// An executed erasure forgets every kept result of its tenant (R28): a figure can hold a value that
/// was erased. A run that waits or is under way would store one from before, so it fails.
pub(crate) async fn forget_results(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    reuse::forget(tx).await?;
    ai::forget(tx).await?;
    super::versions::forget(tx).await?;
    super::files::forget(tx).await?;
    super::schedules::forget(tx).await?;
    sqlx::query("DELETE FROM report_run_result WHERE tenant_id = $1")
        .bind(tenant)
        .execute(tx.conn())
        .await?;
    sqlx::query(
        "UPDATE report_run SET status = CASE WHEN status IN ('queued', 'running') THEN 'failed' ELSE status END, \
         result_until = NULL, reuse_key = NULL, request = NULL, updated_at = now() \
         WHERE tenant_id = $1 AND (status IN ('queued', 'running') OR result_until IS NOT NULL)",
    )
    .bind(tenant)
    .execute(tx.conn())
    .await?;
    Ok(())
}
