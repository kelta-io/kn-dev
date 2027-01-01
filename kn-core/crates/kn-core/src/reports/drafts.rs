//! Ask (kn-dev spec p11/03 R19, R25 to R28): a question about data and the report proposed for it.
//! **Security path.**
//!
//! - `POST /{slug}/api/report-drafts`: `202` with the draft queued; [`super::drafting`]'s job works
//!   on it.
//! - `GET /{slug}/api/report-drafts/{id}`: the person's own, while their access is what it was made
//!   with.
//! - `PATCH /{slug}/api/report-drafts/{id}`: stops it.
//!
//! The question and what came of it are one sealed value. The open columns say only how it went.

use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::{API_ACCESS, context};
use core_authz::RecordGate;
use core_authz::records::Identity;
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_jobs::NewJob;
use kn_jsonapi::Policy;
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::ai::{self, Ai, Kind};
use super::extension::hides;
use super::rules::REPORTS;
use super::runs::{commit, mark, write};
use super::{CREATE_REPORTS, Definition, Records, answered, facts, internal, malformed, member, no_report};
use super::{drafting, invalid, own_zone, ready, sent, session, sources, zone_of};
use crate::form_documents::seal::{REPORT_DRAFT, Sealer};
use crate::metric_definitions::Session;

const PATH: &str = "/{slug}/api/report-drafts";
const ONE_PATH: &str = "/{slug}/api/report-drafts/{id}";
const DRAFTS: &str = "report-drafts";
/// The most characters of a question.
const QUESTION: usize = 2000;
/// The questions before this one that are carried on.
const EARLIER: usize = 10;

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes
        .post_api(PATH, &Policy::NONE, create)
        .get_api(ONE_PATH, &Policy::NONE, one)
        .patch_api(ONE_PATH, &Policy::NONE, change)
}

/// What `report_draft.content` seals.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Content {
    pub(super) question: String,
    pub(super) earlier: Vec<String>,
    pub(super) time_zone: String,
    /// The collection one of whose records it is about (kn-dev spec p11/07 R8). Which record is not
    /// told.
    #[serde(default)]
    pub(super) about: Option<String>,
    /// The saved report it changes.
    report: Option<Uuid>,
    previous: Option<Uuid>,
    /// The definition it changes.
    pub(super) base: Option<Value>,
    /// The collections chosen, for a job that had to wait after it chose.
    pub(super) picked: Option<Vec<String>>,
    /// The milliseconds worked on it before a wait.
    pub(super) spent: u64,
    pub(super) made: Option<Made>,
}

/// What came of a question.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Made {
    pub(super) title: Option<String>,
    pub(super) definition: Option<Value>,
    pub(super) reading: Vec<Value>,
    pub(super) assumptions: Vec<String>,
    pub(super) questions: Vec<Value>,
    pub(super) suggestions: Vec<String>,
    pub(super) personal_left_out: bool,
    /// The collections it speaks of: the access it was made with is read of these.
    pub(super) sources: Vec<String>,
}

/// A draft's row.
#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    status: String,
    step: Option<String>,
    reason: Option<String>,
    content: Vec<u8>,
    fingerprint: Option<Vec<u8>>,
    created_at: String,
    ended_at: Option<String>,
}

const ROW: &str = "SELECT id, status, step, reason, content, fingerprint, \
     to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
     to_char(ended_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS ended_at \
     FROM report_draft WHERE tenant_id = $1 AND id = $2 AND user_id = $3 AND expires_at > now()";

fn no_draft() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "There is no draft with this id, or it is no longer kept.",
    )
}

/// `user`'s own draft: anyone else's is not there (R19).
async fn own(tx: &mut TenantTx<'_>, id: Uuid, user: Uuid) -> Result<Row, ApiError> {
    sqlx::query_as(ROW)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(user)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?
        .ok_or_else(no_draft)
}

/// The caller's own draft `id` with its content, the transaction closed.
async fn opened(state: &Records, identity: &Identity, user: Uuid, id: Uuid) -> Result<(Row, Content), ApiError> {
    let gate = state.gate();
    let row = {
        let mut tx = write(state, identity).await?;
        let caller = gate.caller(identity, &mut tx).await?;
        if !gate.permission_result(&caller, API_ACCESS)? {
            return Err(ApiError::forbidden("read", DRAFTS));
        }
        own(&mut tx, id, user).await?
    };
    let content = unsealed(state, gate.scope(identity).id(), id, &row.content).await?;
    Ok((row, content))
}

/// Opens a draft's content. No transaction may be open: the key may have to be fetched.
pub(super) async fn unsealed(
    state: &Records,
    tenant: kn_db::TenantId,
    id: Uuid,
    sealed: &[u8],
) -> Result<Content, ApiError> {
    let plain = Sealer::of(state.engine(), tenant)?
        .open(REPORT_DRAFT, id, sealed)
        .await?;
    serde_json::from_slice(plain.expose()).map_err(|error| ApiError::internal(&error))
}

/// The fingerprint of the caller's access to what `made` speaks of (R27).
pub(super) async fn access(
    session: &mut Session<'_, RecordGate>,
    assignment: Option<Uuid>,
    sources: &[String],
) -> Result<Vec<u8>, ApiError> {
    let mut scopes = Map::new();
    for name in sources {
        let decision = session.asks().decided(name).await?;
        scopes.insert(name.clone(), json!(decision.map(|decision| decision.scope.mark())));
    }
    mark(&mut session.tx, assignment, "", scopes).await
}

fn outdated() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "REPORT_RESULT_OUTDATED",
        "What you can see changed since this was drafted. Ask again.",
    )
}

/// `made` for its person, when their access is what it was made with, and its page.
async fn served(
    state: &Records,
    identity: Identity,
    user: Uuid,
    view: &View,
    row: &Row,
    content: &Content,
    made: &Made,
) -> Result<Option<Value>, ApiError> {
    let assignment = state.gate().bound(&identity).map(|(_, assignment)| assignment);
    let mut session = session(state, identity, user, view.clone(), DRAFTS).await?;
    let now = access(&mut session, assignment, &made.sources).await?;
    if row.fingerprint.as_ref() != Some(&now) {
        return Err(outdated());
    }
    let Some(definition) = &made.definition else {
        return Ok(None);
    };
    let zone = match zone_of(&content.time_zone) {
        Some(zone) => (content.time_zone.clone(), zone),
        None => own_zone(&mut session.asks()).await?,
    };
    let (paged, checked, _) = facts::page(&mut session.asks(), view, definition, zone).await?;
    // It passed as this caller when it was made. One that no longer does is not served (R24).
    if !checked.valid() || hides(&checked) {
        return Err(outdated());
    }
    let title = made.title.as_deref().unwrap_or_default();
    Ok(Some(paged.json(title, None, &[])))
}

/// `row` as a `report-drafts` resource.
fn resource(state: &Records, ctx: &Context, row: &Row, content: &Content, page: Option<Value>) -> Value {
    let mut attributes = Map::from_iter([
        ("status".to_owned(), json!(row.status)),
        ("question".to_owned(), json!(content.question)),
        ("earlier".to_owned(), json!(content.earlier)),
        ("createdAt".to_owned(), json!(row.created_at)),
        ("endedAt".to_owned(), json!(row.ended_at)),
    ]);
    let mut put = |name: &str, value: Value| attributes.insert(name.to_owned(), value);
    if let Some(step) = row.step.as_ref().filter(|_| row.status == "running") {
        put("step", json!(step));
    }
    if let Some(reason) = &row.reason {
        put("reason", json!(reason));
    }
    let mut meta = Map::new();
    if let Some(made) = content.made.as_ref().filter(|_| row.fingerprint.is_some()) {
        if let Some(title) = &made.title {
            put("title", json!(title));
        }
        if let (Some(definition), Some(page)) = (&made.definition, page) {
            put("definition", definition.clone());
            put("page", page);
            put("reading", json!(made.reading));
            put("assumptions", json!(made.assumptions));
            put("suggestions", json!(made.suggestions));
        }
        put("questions", json!(made.questions));
        meta.insert("personalFieldsLeftOut".to_owned(), json!(made.personal_left_out));
    }
    let mut relationships = Map::new();
    if let Some(report) = content.report {
        let id = state.wire_id(REPORTS, report);
        relationships.insert("report".to_owned(), json!({"data": {"type": REPORTS, "id": id}}));
    }
    if let Some(previous) = content.previous {
        let id = previous.to_string();
        relationships.insert("previous".to_owned(), json!({"data": {"type": DRAFTS, "id": id}}));
    }
    let id = row.id.to_string();
    let mut data = json!({
        "type": DRAFTS,
        "id": id,
        "attributes": attributes,
        "links": {"self": ctx.links.path(&[DRAFTS, id.as_str()])},
    });
    if !relationships.is_empty() {
        data["relationships"] = json!(relationships);
    }
    if !meta.is_empty() {
        data["meta"] = json!(meta);
    }
    data
}

/// `GET /{slug}/api/report-drafts/{id}` (R19, R27).
async fn one(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, read(&state, &ctx, &head, &id)).await
}

async fn read(state: &Records, ctx: &Context, head: &RequestHead, id: &str) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let id = id.parse().map_err(|_| no_draft())?;
    let (row, content) = opened(state, &identity, user, id).await?;
    let page = match content.made.as_ref().filter(|_| row.fingerprint.is_some()) {
        Some(made) => served(state, identity, user, &view, &row, &content, made).await?,
        None => None,
    };
    let data = resource(state, ctx, &row, &content, page);
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}

/// `PATCH /{slug}/api/report-drafts/{id}` (R19).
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

async fn cancel(
    state: &Records,
    ctx: &Context,
    head: &RequestHead,
    id: &str,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let (identity, user, _) = member(state, head).await?;
    ai::in_person(&identity)?;
    let sent = sent(bytes, Target::Update(DRAFTS, id), &["status"], &[])?;
    if sent.attributes.get("status").and_then(Value::as_str) != Some("cancelled") {
        return Err(malformed("/data/attributes/status", "A draft can only be cancelled."));
    }
    let id = id.parse().map_err(|_| no_draft())?;
    // Its content first: opening it may fetch a key, and no transaction may be open then.
    let (_, content) = opened(state, &identity, user, id).await?;
    let mut tx = write(state, &identity).await?;
    let stopped = sqlx::query(
        "UPDATE report_draft SET status = 'cancelled', step = NULL, ended_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND user_id = $3 AND status IN ('queued', 'running')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(user)
    .execute(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    let row = own(&mut tx, id, user).await?;
    if stopped.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REPORT_RUN_ENDED",
            "This draft has ended, so there is nothing to stop.",
        ));
    }
    commit(tx).await?;
    let data = resource(state, ctx, &row, &content, None);
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}

/// `POST /{slug}/api/report-drafts` (R19).
async fn create(State(state): State<Records>, request_id: RequestId, head: RequestHead, bytes: Bytes) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, ask(&state, &ctx, &head, &bytes)).await
}

fn off() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "REPORT_AI_OFF",
        "This workspace has not switched this on.",
    )
}

fn hidden() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "REPORT_USES_HIDDEN_FIELDS",
        "This report uses something you cannot see, so it cannot be changed as you.",
    )
}

/// The definition to change, once it passed as the caller: a saved report's or one in the request.
async fn base(
    state: &Records,
    identity: &Identity,
    user: Uuid,
    view: &View,
    definition: Definition,
) -> Result<Value, ApiError> {
    let is_saved = matches!(definition, Definition::Saved(_));
    let ready = ready(state, identity.clone(), user, view, definition, None, DRAFTS).await?;
    if is_saved && hides(&ready.checked) {
        return Err(hidden());
    }
    if !ready.checked.valid() {
        return Err(invalid(&ready.checked));
    }
    if hides(&ready.checked) {
        return Err(hidden());
    }
    Ok(ready.definition)
}

/// The collection `about` names, when the caller can start a report from it. Like the sources' own
/// answer it does not say whether a name is unknown or closed to them.
async fn subject(
    state: &Records,
    identity: &Identity,
    user: Uuid,
    view: &View,
    about: &Value,
) -> Result<String, ApiError> {
    let only = about.as_object().filter(|own| own.len() == 1);
    let name = only.and_then(|own| own.get("collection")?.as_str()).unwrap_or_default();
    let mut session = session(state, identity.clone(), user, view.clone(), DRAFTS).await?;
    let zone = own_zone(&mut session.asks()).await?;
    if !sources::is_source(&mut session.asks(), view, zone, name).await? {
        return Err(malformed(
            "/data/attributes/about",
            "Name a collection that a report can start from.",
        ));
    }
    Ok(name.to_owned())
}

async fn ask(state: &Records, ctx: &Context, head: &RequestHead, bytes: &[u8]) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let settings = Ai::of(&view);
    let own = {
        let mut session = session(state, identity.clone(), user, view.clone(), DRAFTS).await?;
        if !settings.on(Kind::Draft) || ai::model_output(&mut session.tx, &settings.model).await?.is_none() {
            return Err(off());
        }
        own_zone(&mut session.asks()).await?.0
    };
    let mut sent = sent(
        bytes,
        Target::Create(DRAFTS),
        &["question", "definition", "timeZone", "about"],
        &[("report", REPORTS), ("previous", DRAFTS)],
    )?;
    let question = sent.attributes.remove("question");
    let question = question.as_ref().and_then(Value::as_str).map(str::trim);
    let question = question
        .filter(|text| !text.is_empty() && text.chars().count() <= QUESTION)
        .ok_or_else(|| malformed("/data/attributes/question", "Ask in 1 to 2,000 characters."))?
        .to_owned();
    let time_zone = match sent.attributes.remove("timeZone") {
        None => own,
        Some(name) => {
            let known = name.as_str().filter(|name| zone_of(name).is_some());
            let known =
                known.ok_or_else(|| malformed("/data/attributes/timeZone", "This is not a known time zone."))?;
            known.to_owned()
        }
    };
    let about = sent.attributes.remove("about");
    let mut content = Content {
        question,
        earlier: Vec::new(),
        time_zone,
        about: None,
        report: None,
        previous: None,
        base: None,
        picked: None,
        spent: 0,
        made: None,
    };
    let change = (
        sent.named.remove("report"),
        sent.attributes.remove("definition"),
        sent.named.remove("previous"),
    );
    match change {
        (None, None, None) => {
            if let Some(about) = &about {
                content.about = Some(subject(state, &identity, user, &view, about).await?);
            }
        }
        _ if about.is_some() => {
            return Err(malformed(
                "/data/attributes/about",
                "Only a new report can be about a collection's records.",
            ));
        }
        (Some(report), None, None) => {
            let id = state.stored_id(REPORTS, &report).ok_or_else(no_report)?;
            content.base = Some(base(state, &identity, user, &view, Definition::Saved(id)).await?);
            content.report = Some(id);
        }
        (None, Some(definition), None) if definition.is_object() => {
            content.base = Some(base(state, &identity, user, &view, Definition::Given(definition)).await?);
        }
        (None, None, Some(previous)) => {
            let id: Uuid = previous.parse().map_err(|_| no_draft())?;
            let (row, before) = opened(state, &identity, user, id).await?;
            let made = before.made.as_ref().filter(|_| row.fingerprint.is_some());
            if let Some(made) = made {
                served(state, identity.clone(), user, &view, &row, &before, made).await?;
            }
            let drafted = made.and_then(|made| made.definition.clone());
            // An answer to what the model asked back is still about the same.
            let asked_back = made.is_some_and(|made| !made.questions.is_empty());
            if drafted.is_none() || asked_back {
                content.about.clone_from(&before.about);
            }
            content.base = match drafted.or_else(|| before.base.clone()) {
                Some(definition) => Some(base(state, &identity, user, &view, Definition::Given(definition)).await?),
                None => None,
            };
            content.earlier = before.earlier;
            content.earlier.push(before.question);
            let over = content.earlier.len().saturating_sub(EARLIER);
            content.earlier.drain(..over);
            content.report = before.report;
            content.previous = Some(id);
        }
        _ => {
            return Err(malformed(
                "/data",
                "Change one thing: a saved report, a definition or an earlier draft.",
            ));
        }
    }
    let (row, tx) = add_row(state, &identity, user, &settings, &content).await?;
    commit(tx).await?;
    let data = resource(state, ctx, &row, &content, None);
    let mut response = ctx.document(StatusCode::ACCEPTED, &json!({"data": data}));
    let location = data["links"]["self"].as_str();
    if let Some(location) = location.and_then(|link| HeaderValue::from_str(link).ok()) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// Stores the draft and queues its job, when the hour has room for it (R17).
async fn add_row<'s>(
    state: &'s Records,
    identity: &Identity,
    user: Uuid,
    settings: &Ai,
    content: &Content,
) -> Result<(Row, TenantTx<'s>), ApiError> {
    let gate = state.gate();
    let id = Uuid::now_v7();
    let sealer = Sealer::of(state.engine(), gate.scope(identity).id())?;
    let plain = serde_json::to_vec(content).map_err(|e| ApiError::internal(&e))?;
    let sealed = sealer.sealed(REPORT_DRAFT, id, &plain).await?;
    let mut tx = write(state, identity).await?;
    gate.lock_caller(identity, &mut tx).await?;
    let caller = gate.caller(identity, &mut tx).await?;
    if !gate.permission_result(&caller, CREATE_REPORTS)? {
        return Err(ApiError::forbidden("create", DRAFTS));
    }
    if let Some(seconds) = ai::over_limit(&mut tx, user, settings).await? {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "REPORT_AI_LIMIT",
            "You asked as often as this workspace allows in an hour. Try again later.",
        )
        .with_retry_after(seconds));
    }
    sqlx::query(
        "INSERT INTO report_draft (id, tenant_id, user_id, status, content, expires_at) \
         VALUES ($2, $1, $3, 'queued', $4, now() + make_interval(hours => $5))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(user)
    .bind(sealed)
    .bind(settings.keep_hours)
    .execute(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    let job = NewJob::new(drafting::KIND, json!({"draft": id})).with_policy(settings.policy());
    ai::enqueue(state, &mut tx, identity, user, job).await?;
    let row = own(&mut tx, id, user).await?;
    Ok((row, tx))
}
