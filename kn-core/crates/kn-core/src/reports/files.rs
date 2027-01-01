//! A saved report as a file (kn-dev spec p11/05 R14 to R19, R22). **Security path.**
//!
//! - `POST /{slug}/api/report-files`: `202` with the file queued; [`super::filing`]'s job makes it as
//!   the person who asked.
//! - `GET /{slug}/api/report-files/{id}` and `…/content`: the person's own, while their access is what
//!   it was made with and they may still export it.
//! - `PATCH /{slug}/api/report-files/{id}`: mails it to the person themself ([`super::mailing`]).
//! - `DELETE /{slug}/api/report-files/{id}`: deletes it, or stops it being made.
//! - `GET /internal/report-files/{tenantId}/{id}/content?recipient=…`: kn-notify's read right before
//!   it mails one. It answers under the same checks, as the person the file was made for.
//!
//! Anyone else's file is not there, for an administrator too.

use axum::extract::{FromRef, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use bytes::Bytes;
use core_api::Gate as _;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::{API_ACCESS, context};
use core_authz::RecordGate;
use core_authz::records::{Identity, RecordCaller};
use core_metadata::store::Tx;
use core_settings::api::RequestHead;
use kn_db::{TenantId, TenantTx};
use kn_jobs::NewJob;
use kn_jsonapi::Policy;
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde_json::{Map, Value, json};
use sqlx::types::Json;
use uuid::Uuid;

use super::concurrency::busy;
use super::contents::{self, EXPORT_RECORDS, EXPORT_REPORTS, Format};
use super::rules::REPORTS;
use super::runs::{commit, fingerprint, write};
use super::{Asked, Definition, Ready, Records, ai, answered, filing, internal, mailing, malformed, member};
use super::{no_report, ready, refused, sent};
use crate::calculations::acting::{Unavailable, acting_at};
use crate::documents::read::disposition;
use crate::form_documents::seal::{Plain, REPORT_FILE, Sealer};
use crate::internal::InternalCalls;

const PATH: &str = "/{slug}/api/report-files";
const ONE_PATH: &str = "/{slug}/api/report-files/{id}";
const CONTENT_PATH: &str = "/{slug}/api/report-files/{id}/content";
/// kn-notify's read (R22), on the internal listener.
const DELIVERY_PATH: &str = "/internal/report-files/{tenantId}/{id}/content";
/// The type.
pub(super) const FILES: &str = "report-files";

const MAX_WAITING: &str = "reports.background.max-per-user";
const HOURLY: &str = "reports.files.max-per-user-per-hour";
const TENANT_BYTES: &str = "reports.files.max-tenant-bytes";
const KEEP_HOURS: &str = "reports.files.retention-hours";

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
    InternalCalls: FromRef<S>,
{
    routes
        .post_api(PATH, &Policy::NONE, create)
        .get_api(ONE_PATH, &Policy::NONE, one)
        .patch_api(ONE_PATH, &Policy::NONE, change)
        .delete_api(ONE_PATH, &Policy::NONE, remove)
        .get_api(CONTENT_PATH, &Policy::NONE, content)
        .get(DELIVERY_PATH, delivery)
}

/// The hours a file is kept.
pub(super) fn keep_hours(view: &View) -> i32 {
    i32::try_from(view.u64_or(KEEP_HOURS, 24)).unwrap_or(i32::MAX)
}

/// A file's row, without its bytes.
#[derive(sqlx::FromRow)]
pub(super) struct Row {
    pub(super) id: Uuid,
    pub(super) report_id: Uuid,
    pub(super) user_id: Uuid,
    node_id: Uuid,
    assignment_id: Option<Uuid>,
    pub(super) status: String,
    format: String,
    dataset: Option<String>,
    pub(super) name: Option<String>,
    pub(super) size: i64,
    records: bool,
    fingerprint: Option<Vec<u8>>,
    problem: Option<Json<Value>>,
    email_me: bool,
    pub(super) mailed: bool,
    created_at: String,
    expires_at: String,
}

const COLUMNS: &str = "SELECT id, report_id, user_id, node_id, assignment_id, status, format, dataset, name, size, \
     records, fingerprint, problem, email_me, mailed_at IS NOT NULL AS mailed, \
     to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
     to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS expires_at \
     FROM report_file WHERE tenant_id = $1 AND id = $2 AND user_id = $3 AND status <> 'deleted' AND expires_at > now()";

impl Row {
    /// What it is; `None` for a format this build does not know.
    pub(super) fn format(&self) -> Option<Format> {
        Format::named(&self.format)
    }
}

fn no_file() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "There is no report file with this id, or it is no longer kept.",
    )
}

fn outdated() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "REPORT_RESULT_OUTDATED",
        "What you can see, or the report, changed since this file was made. Make it again.",
    )
}

/// `user`'s own file `id`: anyone else's is not there.
pub(super) async fn own(tx: &mut TenantTx<'_>, id: Uuid, user: Uuid) -> Result<Row, ApiError> {
    sqlx::query_as(COLUMNS)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(user)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?
        .ok_or_else(no_file)
}

/// Whether `caller` may take reports out of Kelta (R17). Portal users never may, whatever their
/// profile says.
pub(super) fn exports(gate: &RecordGate, caller: &RecordCaller) -> Result<bool, ApiError> {
    let is_portal = matches!(caller, RecordCaller::User(principal) if principal.user_type == "PORTAL");
    Ok(!is_portal && gate.permission_result(caller, EXPORT_REPORTS)?)
}

/// Whether the person of `row`, as `identity`, may still have it: they open the report, may export
/// what is in it, and see what they saw when it was made. `404` for a report they no longer open.
pub(super) async fn still(state: &Records, identity: Identity, view: &View, row: &Row) -> Result<(), ApiError> {
    let assignment = state.gate().bound(&identity).map(|(_, assignment)| assignment);
    let report = Definition::Saved(row.report_id);
    let mut ready = ready(state, identity, row.user_id, view, report, None, FILES).await?;
    let gate = state.gate();
    let may = exports(gate, &ready.session.caller)?
        && (!row.records || gate.permission_result(&ready.session.caller, EXPORT_RECORDS)?);
    if !may || row.fingerprint.as_ref() != Some(&fingerprint(&mut ready, assignment).await?) {
        return Err(outdated());
    }
    Ok(())
}

/// The bytes of `row`. No transaction may be open: the key may have to be fetched.
async fn bytes_of(state: &Records, tenant: TenantId, sealed: &[u8], row: &Row) -> Result<Plain, ApiError> {
    Sealer::of(state.engine(), tenant)?
        .open(REPORT_FILE, row.id, sealed)
        .await
}

async fn sealed(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Vec<u8>, ApiError> {
    let content: Option<Option<Vec<u8>>> =
        sqlx::query_scalar("SELECT content FROM report_file WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| internal(&error))?;
    content.flatten().ok_or_else(no_file)
}

/// `row` as a `report-files` resource.
fn resource(state: &Records, ctx: &Context, row: &Row) -> Value {
    let mut attributes = Map::from_iter([
        ("status".to_owned(), json!(row.status)),
        ("format".to_owned(), json!(row.format)),
        ("emailMe".to_owned(), json!(row.email_me)),
        ("mailed".to_owned(), json!(row.mailed)),
        ("createdAt".to_owned(), json!(row.created_at)),
        ("expiresAt".to_owned(), json!(row.expires_at)),
    ]);
    let mut put = |name: &str, value: Value| attributes.insert(name.to_owned(), value);
    if let Some(dataset) = &row.dataset {
        put("dataset", json!(dataset));
    }
    if row.status == "completed" {
        put("name", json!(row.name));
        put("bytes", json!(row.size));
    }
    if let Some(problem) = &row.problem {
        put("problem", problem.0.clone());
    }
    let id = row.id.to_string();
    json!({
        "type": FILES,
        "id": id,
        "attributes": attributes,
        "relationships": {"report": {"data": {"type": REPORTS, "id": state.wire_id(REPORTS, row.report_id)}}},
        "links": {"self": ctx.links.path(&[FILES, id.as_str()])},
    })
}

// ---- POST -------------------------------------------------------------------------------------

async fn create(State(state): State<Records>, request_id: RequestId, head: RequestHead, bytes: Bytes) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, queue(&state, &ctx, &head, &bytes)).await
}

/// What a body asks for.
struct Wanted {
    report: Uuid,
    format: Format,
    dataset: Option<String>,
    email_me: bool,
    asked: Asked,
}

impl Wanted {
    fn read(state: &Records, bytes: &[u8]) -> Result<Wanted, ApiError> {
        let mut sent = sent(
            bytes,
            Target::Create(FILES),
            &["format", "dataset", "parameters", "timeZone", "emailMe"],
            &[("report", REPORTS)],
        )?;
        let format = sent
            .attributes
            .remove("format")
            .and_then(|format| Format::named(format.as_str()?))
            .ok_or_else(|| malformed("/data/attributes/format", "The format is pdf, xlsx or csv."))?;
        let dataset = match sent.attributes.remove("dataset") {
            None => None,
            Some(Value::String(key)) => Some(key),
            Some(_) => return Err(malformed("/data/attributes/dataset", "A dataset is named by its key.")),
        };
        let email_me = match sent.attributes.remove("emailMe") {
            None => false,
            Some(Value::Bool(email_me)) => email_me,
            Some(_) => return Err(malformed("/data/attributes/emailMe", "This is true or false.")),
        };
        let report = sent
            .named
            .remove("report")
            .ok_or_else(|| malformed("/data/relationships/report", "Name the report to make a file of."))?;
        Ok(Wanted {
            report: state.stored_id(REPORTS, &report).ok_or_else(no_report)?,
            format,
            dataset,
            email_me,
            asked: Asked::read(sent.attributes)?,
        })
    }
}

fn not_allowed() -> ApiError {
    ApiError::forbidden("create", FILES)
}

/// What would refuse the file refuses it here; the rest waits in the queue.
async fn queue(state: &Records, ctx: &Context, head: &RequestHead, bytes: &[u8]) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let wanted = Wanted::read(state, bytes)?;
    let zone = {
        let report = Definition::Saved(wanted.report);
        let zone = wanted.asked.zone.clone();
        let ready: Ready<'_, RecordGate> = ready(state, identity.clone(), user, &view, report, zone, FILES).await?;
        if !exports(state.gate(), &ready.session.caller)? {
            return Err(not_allowed());
        }
        let choice = contents::choose(&ready, wanted.format, wanted.dataset.as_deref())?;
        if let Some(sound) = &ready.checked.sound {
            core_reporting::admits(sound, &wanted.asked.parameters, Some(&choice.datasets), &ready.facts)
                .map_err(refused)?;
        }
        ready.facts.clock.time_zone
    };
    let gate = state.gate();
    let mut tx = write(state, &identity).await?;
    gate.lock_caller(&identity, &mut tx).await?;
    room(&mut tx, user, &view).await?;
    let place = ai::place(state, &mut tx, &identity, user).await?;
    let id = Uuid::now_v7();
    let stored = sqlx::query(
        "INSERT INTO report_file (id, tenant_id, report_id, user_id, node_id, assignment_id, format, dataset, \
         request, email_me, expires_at) \
         SELECT $2, $1, id, $4, $5, $6, $7, $8, $9, $10, now() + make_interval(hours => $11) \
         FROM report WHERE tenant_id = $1 AND id = $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(wanted.report)
    .bind(user)
    .bind(place.node())
    .bind(place.assignment())
    .bind(wanted.format.name())
    .bind(wanted.dataset)
    .bind(Json(json!({"parameters": wanted.asked.parameters, "timeZone": zone})))
    .bind(wanted.email_me)
    .bind(keep_hours(&view))
    .execute(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    if stored.rows_affected() == 0 {
        return Err(no_report());
    }
    let job = NewJob::new(filing::KIND, json!({"file": id})).with_policy(filing::policy(&view));
    core_jobs::engine::queue()
        .enqueue(&mut tx, &place, job)
        .await
        .map_err(|error| ApiError::internal(&error))?;
    let row = own(&mut tx, id, user).await?;
    commit(tx).await?;
    let data = resource(state, ctx, &row);
    let location = data["links"]["self"].as_str().map(HeaderValue::from_str);
    let mut response = ctx.document(StatusCode::ACCEPTED, &json!({"data": data}));
    if let Some(Ok(location)) = location {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// Whether `user` may have another file now (R19). From here this transaction is the only one that
/// counts theirs or adds one.
async fn room(tx: &mut TenantTx<'_>, user: Uuid, view: &View) -> Result<(), ApiError> {
    let tenant = tx.tenant().as_uuid();
    core_metadata::store::advisory_lock(&mut Tx::Tenant(&mut *tx), &format!("report-files/{tenant}/{user}")).await?;
    let most = view.u64_or(HOURLY, 30);
    let skip = i64::try_from(most).unwrap_or(i64::MAX).saturating_sub(1).max(0);
    let (waiting, leaves): (i64, Option<f64>) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM report_file WHERE tenant_id = $1 AND user_id = $2 \
                 AND status IN ('queued', 'running')), \
                (SELECT extract(epoch FROM created_at + interval '1 hour' - now())::float8 FROM report_file \
                 WHERE tenant_id = $1 AND user_id = $2 AND created_at > now() - interval '1 hour' \
                 ORDER BY created_at DESC OFFSET $3 LIMIT 1)",
    )
    .bind(tenant)
    .bind(user)
    .bind(skip)
    .fetch_one(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    let leaves = if most == 0 { Some(3600.0) } else { leaves };
    if let Some(seconds) = leaves {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let seconds = seconds.ceil().clamp(1.0, 3600.0) as u32;
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "REPORT_FILE_LIMIT",
            "You made as many report files this hour as the workspace allows. Try again later.",
        )
        .with_retry_after(seconds));
    }
    if u64::try_from(waiting).unwrap_or(0) >= view.u64_or(MAX_WAITING, 2) {
        return Err(busy());
    }
    // Files being made are not in it: a soft bound, which nothing has to lock the workspace for.
    let kept: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(size), 0)::bigint FROM report_file WHERE tenant_id = $1 AND expires_at > now()",
    )
    .bind(tenant)
    .fetch_one(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    if u64::try_from(kept).unwrap_or(0) >= view.u64_or(TENANT_BYTES, 1 << 30) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REPORT_FILE_STORAGE_FULL",
            "The workspace keeps as many report files as it may. Delete one, or try again tomorrow.",
        ));
    }
    Ok(())
}

// ---- GET, PATCH, DELETE -----------------------------------------------------------------------

async fn one(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, read(&state, &ctx, &head, &id)).await
}

/// The caller, and their own file `id`.
struct Opened {
    identity: Identity,
    user: Uuid,
    view: View,
    row: Row,
}

async fn opened(state: &Records, head: &RequestHead, id: &str) -> Result<Opened, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let id = id.parse().map_err(|_| no_file())?;
    let gate = state.gate();
    let row = {
        let mut tx = write(state, &identity).await?;
        let caller = gate.caller(&identity, &mut tx).await?;
        if !gate.permission_result(&caller, API_ACCESS)? {
            return Err(ApiError::forbidden("read", FILES));
        }
        own(&mut tx, id, user).await?
    };
    Ok(Opened {
        identity,
        user,
        view,
        row,
    })
}

async fn read(state: &Records, ctx: &Context, head: &RequestHead, id: &str) -> Result<Response, ApiError> {
    let Opened {
        identity, view, row, ..
    } = opened(state, head, id).await?;
    if row.status == "completed" {
        still(state, identity, &view, &row).await?;
    }
    Ok(ctx.document(StatusCode::OK, &json!({"data": resource(state, ctx, &row)})))
}

async fn change(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, mail(&state, &ctx, &head, &id, &bytes)).await
}

/// R26, R27: `emailMe`, asked later or taken back. The mail goes when the file is there.
async fn mail(
    state: &Records,
    ctx: &Context,
    head: &RequestHead,
    id: &str,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let Opened {
        identity,
        user,
        view,
        row,
    } = opened(state, head, id).await?;
    let sent = sent(bytes, Target::Update(FILES, id), &["emailMe"], &[])?;
    let Some(wanted) = sent.attributes.get("emailMe").and_then(Value::as_bool) else {
        return Err(malformed("/data/attributes/emailMe", "This is true or false."));
    };
    if row.status == "completed" {
        still(state, identity.clone(), &view, &row).await?;
    }
    let mut tx = write(state, &identity).await?;
    // Its job stores the file under the same row lock, so one of the two queues the mail.
    let asked: Option<String> = sqlx::query_scalar(
        "UPDATE report_file SET email_me = $4 WHERE tenant_id = $1 AND id = $2 AND user_id = $3 \
         AND status IN ('queued', 'running', 'completed') AND email_me <> $4 AND mailed_at IS NULL \
         RETURNING status",
    )
    .bind(tx.tenant().as_uuid())
    .bind(row.id)
    .bind(user)
    .bind(wanted)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    // One taken back finds nothing to mail.
    if wanted && asked.as_deref() == Some("completed") {
        ai::enqueue(state, &mut tx, &identity, user, mailing::job(row.id)).await?;
    }
    let row = own(&mut tx, row.id, user).await?;
    if row.status == "failed" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REPORT_RUN_ENDED",
            "This file could not be made, so there is nothing to mail.",
        ));
    }
    commit(tx).await?;
    Ok(ctx.document(StatusCode::OK, &json!({"data": resource(state, ctx, &row)})))
}

async fn remove(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, delete(&state, &head, &id)).await
}

async fn delete(state: &Records, head: &RequestHead, id: &str) -> Result<Response, ApiError> {
    let Opened {
        identity, user, row, ..
    } = opened(state, head, id).await?;
    let mut tx = write(state, &identity).await?;
    sqlx::query(
        "UPDATE report_file SET status = 'deleted', request = NULL, name = NULL, content = NULL, size = 0, \
         fingerprint = NULL, problem = NULL WHERE tenant_id = $1 AND id = $2 AND user_id = $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(row.id)
    .bind(user)
    .execute(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    commit(tx).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---- The bytes --------------------------------------------------------------------------------

async fn content(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, download(&state, &head, &id)).await
}

async fn download(state: &Records, head: &RequestHead, id: &str) -> Result<Response, ApiError> {
    let Opened {
        identity, view, row, ..
    } = opened(state, head, id).await?;
    match row.status.as_str() {
        "completed" => {}
        "failed" => return Err(no_file()),
        _ => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "REPORT_RUN_NOT_ENDED",
                "This file is still being made.",
            ));
        }
    }
    still(state, identity.clone(), &view, &row).await?;
    let sealed = {
        let mut tx = write(state, &identity).await?;
        sealed(&mut tx, row.id).await?
    };
    let tenant = state.gate().scope(&identity).id();
    let plain = bytes_of(state, tenant, &sealed, &row).await?;
    Ok(attachment(&row, plain.expose().to_vec()))
}

/// The file as an attachment, never sniffed (R16); `answered` and `delivered` say `no-store`.
fn attachment(row: &Row, bytes: Vec<u8>) -> Response {
    let media_type = row.format().map_or("application/octet-stream", Format::media_type);
    let mut response = (StatusCode::OK, bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(media_type));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if let Ok(name) = HeaderValue::from_str(&disposition(row.name.as_deref().unwrap_or_default())) {
        headers.insert(header::CONTENT_DISPOSITION, name);
    }
    response
}

/// Whom kn-notify is about to mail.
#[derive(serde::Deserialize)]
struct Recipient {
    recipient: Uuid,
}

/// R22: one answer for every no, so a caller learns nothing of a file that is not theirs to send.
async fn delivery(
    State(state): State<Records>,
    State(calls): State<InternalCalls>,
    headers: HeaderMap,
    Path((tenant, id)): Path<(Uuid, Uuid)>,
    Query(Recipient { recipient }): Query<Recipient>,
) -> Response {
    if !kn_service::is_internal_caller(&headers, calls.token()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut response = match delivered(&state, tenant, id, recipient).await {
        Ok(response) => response,
        Err(error) if error.status().is_server_error() => {
            tracing::warn!(code = error.code(), "a report file could not be read for its mail");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn delivered(state: &Records, tenant: Uuid, id: Uuid, recipient: Uuid) -> Result<Response, ApiError> {
    let tenant = TenantId::from_uuid(tenant).map_err(|_| no_file())?;
    let (identity, _, row) = kept(state, tenant, id, recipient).await?;
    let sealed = {
        let mut tx = write(state, &identity).await?;
        sealed(&mut tx, id).await?
    };
    let plain = bytes_of(state, tenant, &sealed, &row).await?;
    Ok(attachment(&row, plain.expose().to_vec()))
}

/// The finished file `id` of `user`, who may still have it, with them as its identity where they
/// worked when they asked.
pub(super) async fn kept(
    state: &Records,
    tenant: TenantId,
    id: Uuid,
    user: Uuid,
) -> Result<(Identity, View, Row), ApiError> {
    let row = {
        // Nobody asks for themself here, so the row says whose it is before anyone acts as them.
        let person = state.gate().run_identity(tenant, user, None);
        let person = person.ok_or_else(|| ApiError::busy("the workspace is not known yet"))?;
        let mut tx = write(state, &person).await?;
        own(&mut tx, id, user).await?
    };
    if row.status != "completed" {
        return Err(no_file());
    }
    let identity = match acting_at(state, tenant, user, row.node_id, row.assignment_id).await {
        Ok(acting) => acting.identity,
        Err(Unavailable::Busy(code)) => return Err(ApiError::busy(&code)),
        Err(Unavailable::Gone) => return Err(no_file()),
    };
    let view = state
        .settings()
        .tenant(tenant)
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))?;
    still(state, identity.clone(), &view, &row).await?;
    Ok((identity, view, row))
}

/// An executed erasure deletes every file of its tenant (R15): a figure can hold a value that was
/// erased. One being made then is not stored.
pub(super) async fn forget(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM report_file WHERE tenant_id = $1")
        .bind(tx.tenant().as_uuid())
        .execute(tx.conn())
        .await?;
    Ok(())
}
