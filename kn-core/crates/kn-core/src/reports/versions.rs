//! The versions of a saved report (kn-dev spec p11/04 R6 to R8). **Security path.** An earlier
//! definition may name what its owner took out before they shared or published it, so:
//!
//! - each save that changes the title, the description or the definition keeps one, in the save's own
//!   transaction, whoever writes it ([`Versions`]);
//! - `GET /{slug}/api/report-versions?filter[report]=` and `…/{id}` serve them to the owner alone, and
//!   those of a workspace report to a publisher at the root. For anyone else there is nothing here;
//! - only the present version changes hands ([`Versions`], a new owner), outlives its owner
//!   ([`keep_last`]) and an erasure ([`forget`]).

use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::Gate as _;
use core_api::error::{ApiError, Context};
use core_api::records::{API_ACCESS, context, query_params};
use core_metadata::WriteError;
use core_metadata::hooks::{EffectHook, HookContext};
use core_metadata::store::{Record, Tx};
use core_query::{Page, PageLimits};
use core_settings::api::RequestHead;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jsonapi::{Policy, Source};
use kn_outbox::PendingReceipt;
use kn_service::{RequestId, Routes};
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use super::ai::in_person;
use super::extension::{PUBLISH_REPORTS, person};
use super::rules::{REPORTS, id_of, limit, no_tenant, on_conn, text, view};
use super::{Records, answered, internal, member};

const PATH: &str = "/{slug}/api/report-versions";
const ONE_PATH: &str = "/{slug}/api/report-versions/{id}";
const VERSIONS: &str = "report-versions";
const MAX: &str = "reports.versions.max-per-report";
/// The versions of one page, and the most of one.
const PAGE: u64 = 50;

/// Keeps a version of each save (R6), and only the present one for a new owner (R8).
pub(super) struct Versions(pub(super) Settings);

const NEW: &str = "INSERT INTO report_version \
     (id, tenant_id, report_id, owner_id, number, title, description, definition, saved_by) \
     SELECT $3, $1, $2, $4, coalesce(max(number), 0) + 1, $5, $6, $7, $8 \
     FROM report_version WHERE tenant_id = $1 AND report_id = $2 RETURNING number";
/// Deletes all but the newest `$3`.
const CUT: &str = "DELETE FROM report_version WHERE tenant_id = $1 AND report_id = $2 AND number <= \
     (SELECT max(number) FROM report_version WHERE tenant_id = $1 AND report_id = $2) - $3";

impl EffectHook for Versions {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(report) = id_of(stored, "id") else {
                return Ok(Vec::new());
            };
            let changed = |field: &str| previous.is_none_or(|previous| previous.get(field) != stored.get(field));
            let tenant = tx.tenant().ok_or_else(no_tenant)?;
            let owner = id_of(stored, "ownerId");
            if ["displayName", "description", "definition"].into_iter().any(changed) {
                let keep = limit(&view(&self.0, tx).await?, MAX, 50);
                let new = sqlx::query(NEW)
                    .bind(tenant.as_uuid())
                    .bind(report)
                    .bind(Uuid::now_v7())
                    .bind(owner)
                    .bind(text(stored, "displayName").unwrap_or_default())
                    .bind(text(stored, "description"))
                    .bind(stored.get("definition").cloned().unwrap_or_default())
                    .bind(context.actor.stamp(tenant));
                on_conn!(tx, |conn| new.execute(conn))?;
                let cut = sqlx::query(CUT).bind(tenant.as_uuid()).bind(report).bind(keep);
                on_conn!(tx, |conn| cut.execute(conn))?;
            }
            if previous.is_some() && changed("ownerId") {
                let cut = sqlx::query(CUT).bind(tenant.as_uuid()).bind(report).bind(1_i64);
                on_conn!(tx, |conn| cut.execute(conn))?;
                let owned =
                    sqlx::query("UPDATE report_version SET owner_id = $3 WHERE tenant_id = $1 AND report_id = $2")
                        .bind(tenant.as_uuid())
                        .bind(report)
                        .bind(owner);
                on_conn!(tx, |conn| owned.execute(conn))?;
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}

/// How many versions of `report` a new owner would not get.
pub(super) async fn earlier(tx: &mut TenantTx<'_>, report: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT greatest(count(*) - 1, 0) FROM report_version WHERE tenant_id = $1 AND report_id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(report)
        .fetch_one(tx.conn())
        .await
}

/// Deletes all but the present version of each report of `owner`, who left (R8).
pub(super) async fn keep_last(tx: &mut Tx<'_, '_>, owner: Uuid) -> Result<(), WriteError> {
    let tenant = tx.tenant().ok_or_else(no_tenant)?.as_uuid();
    let gone = sqlx::query(
        "DELETE FROM report_version v WHERE v.tenant_id = $1 AND v.owner_id = $2 AND EXISTS \
         (SELECT 1 FROM report_version n WHERE n.tenant_id = $1 AND n.report_id = v.report_id AND n.number > v.number)",
    )
    .bind(tenant)
    .bind(owner);
    on_conn!(tx, |conn| gone.execute(conn))?;
    Ok(())
}

/// An executed erasure forgets every earlier version of its tenant (R8): an old filter can name what
/// was erased.
pub(super) async fn forget(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM report_version v WHERE v.tenant_id = $1 AND EXISTS \
         (SELECT 1 FROM report_version n WHERE n.tenant_id = $1 AND n.report_id = v.report_id AND n.number > v.number)",
    )
    .bind(tx.tenant().as_uuid())
    .execute(tx.conn())
    .await?;
    Ok(())
}

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes
        .get_api(PATH, &const { Policy::new().filter().page() }, list)
        .get_api(ONE_PATH, &Policy::NONE, one)
}

async fn list(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, page(&state, &ctx, &head)).await
}

async fn one(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, read(&state, &ctx, &head, &id)).await
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    report_id: Uuid,
    number: i32,
    title: String,
    description: Option<String>,
    definition: Option<Value>,
    first_name: Option<String>,
    last_name: Option<String>,
    email: Option<String>,
    saved_at: String,
    present: bool,
}

/// `report_version v` as [`Row`]s: with `$2`, the caller, and `$3`, whether they write the
/// workspace's reports here, it holds only those they may read (R7). `$definition` is the one
/// column a list leaves out.
macro_rules! rows {
    ($definition:literal, $rest:literal) => {
        concat!(
            "SELECT v.id, v.report_id, v.number, v.title, v.description, ",
            $definition,
            " AS definition, u.first_name, u.last_name, u.email, \
             to_char(v.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS saved_at, \
             NOT EXISTS (SELECT 1 FROM report_version n WHERE n.tenant_id = $1 AND n.report_id = v.report_id \
                 AND n.number > v.number) AS present \
             FROM report_version v \
             JOIN report r ON r.tenant_id = $1 AND r.id = v.report_id \
                 AND (r.owner_id = $2 OR (r.owner_id IS NULL AND $3)) \
             LEFT JOIN platform_user u ON u.tenant_id = $1 AND u.id = v.saved_by AND u.status <> 'ANONYMIZED' \
             WHERE v.tenant_id = $1 AND ",
            $rest
        )
    };
}
const LIST: &str = rows!(
    "NULL::jsonb",
    "v.report_id = $4 ORDER BY v.number DESC OFFSET $5 LIMIT $6"
);
const ONE: &str = rows!("v.definition", "v.id = $4");
/// How many versions the report `$4` has for the caller; no row for a report that is not theirs.
const COUNT: &str = "SELECT (SELECT count(*) FROM report_version v WHERE v.tenant_id = $1 AND v.report_id = r.id) \
     FROM report r WHERE r.tenant_id = $1 AND r.id = $4 AND (r.owner_id = $2 OR (r.owner_id IS NULL AND $3))";

/// The caller's transaction, who they are, and whether they write the workspace's reports here. Only
/// the person themself reads versions (R7).
async fn opened<'s>(state: &'s Records, head: &RequestHead) -> Result<(TenantTx<'s>, Uuid, bool), ApiError> {
    let (identity, user, _) = member(state, head).await?;
    in_person(&identity)?;
    let gate = state.gate();
    let mut tx = state
        .db()
        .begin_tenant_read(&gate.scope(&identity), gate.binding(&identity))
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    if !gate.permission_result(&caller, API_ACCESS)? {
        return Err(ApiError::forbidden("read", VERSIONS));
    }
    let publishes = tx.is_root() && gate.permission_result(&caller, PUBLISH_REPORTS)?;
    Ok((tx, user, publishes))
}

fn no_version() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "There is no version with this id, or it is no longer kept.",
    )
}

/// `GET /{slug}/api/report-versions?filter[report]=` (R7).
async fn page(state: &Records, ctx: &Context, head: &RequestHead) -> Result<Response, ApiError> {
    let (mut number, mut size, mut report) = (None, None, None);
    let params = query_params(head);
    for (key, value) in &params {
        match key.as_str() {
            "page[number]" => number = Some(value.as_str()),
            "page[size]" => size = Some(value.as_str()),
            "filter[report]" => report = Some(value.as_str()),
            other => {
                let detail = format!("{other} is not a parameter of this route");
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail)
                    .with_source(Source::Parameter(other.to_owned())));
            }
        }
    }
    let (mut tx, user, publishes) = opened(state, head).await?;
    let report = report.ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_QUERY",
            "Name the report with filter[report].",
        )
        .with_source(Source::Parameter("filter[report]".to_owned()))
    })?;
    let id = state.stored_id(REPORTS, report).ok_or_else(super::no_report)?;
    let tenant = tx.tenant().as_uuid();
    let total: Option<i64> = sqlx::query_scalar(COUNT)
        .bind(tenant)
        .bind(user)
        .bind(publishes)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let total = total.ok_or_else(super::no_report)?;
    let limits = PageLimits {
        default_size: PAGE,
        max_size: PAGE,
    };
    let page = Page::parse(number, size, &limits);
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    let rows: Vec<Row> = sqlx::query_as(LIST)
        .bind(tenant)
        .bind(user)
        .bind(publishes)
        .bind(id)
        .bind(i64::try_from(offset).unwrap_or(i64::MAX))
        .bind(i64::try_from(page.size).unwrap_or(i64::MAX))
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let data = rows.into_iter().map(|row| resource(state, ctx, row)).collect();
    let path = ctx.links.path(&[VERSIONS]);
    let own = [("filter[report]".to_owned(), report.to_owned())];
    let document = core_api::jsonapi::paged(&path, data, u64::try_from(total).unwrap_or(0), &page, &own);
    Ok(ctx.document(StatusCode::OK, &document))
}

/// `GET /{slug}/api/report-versions/{id}` (R7).
async fn read(state: &Records, ctx: &Context, head: &RequestHead, id: &str) -> Result<Response, ApiError> {
    let (mut tx, user, publishes) = opened(state, head).await?;
    let id: Uuid = id.parse().map_err(|_| no_version())?;
    let row: Option<Row> = sqlx::query_as(ONE)
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(publishes)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let data = resource(state, ctx, row.ok_or_else(no_version)?);
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}

fn resource(state: &Records, ctx: &Context, row: Row) -> Value {
    let id = row.id.to_string();
    let mut attributes = json!({
        "number": row.number,
        "title": row.title,
        "description": row.description,
        "savedByName": person(row.first_name.as_deref(), row.last_name.as_deref(), row.email.as_deref()),
        "savedAt": row.saved_at,
        "present": row.present,
    });
    if let Some(definition) = row.definition {
        attributes["definition"] = definition;
    }
    json!({
        "type": VERSIONS,
        "id": id,
        "attributes": attributes,
        "relationships": {"report": {"data": {"type": REPORTS, "id": state.wire_id(REPORTS, row.report_id)}}},
        "links": {"self": ctx.links.path(&[VERSIONS, id.as_str()])},
    })
}
