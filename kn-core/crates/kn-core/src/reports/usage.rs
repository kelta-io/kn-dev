//! `GET /{slug}/api/admin/report-usage` (kn-dev spec p11/07 R26): what the reports people ran cost,
//! slowest first. **Security path.** It counts what people ran themselves, now or in the background:
//! never a delivery or a flow's answer, since those counts are their owner's alone. Who ran one is not
//! said, nor how many when they are few, nor with which values.

use axum::extract::{FromRef, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::error::{ApiError, Context};
use core_api::records::{API_ACCESS, Gate, PAGE_SIZE_DEFAULT, PAGE_SIZE_MAX_HTTP, context, query_params};
use core_query::{Page, PageLimits};
use core_settings::api::RequestHead;
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use serde_json::{Value, json};
use uuid::Uuid;

use super::extension::person;
use super::rules::REPORTS;
use super::transfers::MANAGE_REPORTS;
use super::{Records, answered, internal, member};

const PATH: &str = "/{slug}/api/admin/report-usage";
const USAGE: &str = "report-usage";
const DAYS: &str = "filter[days]";
/// Fewer people than this are not counted: with one or two, a count says who it was.
const FEWEST_PEOPLE: i64 = 3;

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes.get_api(PATH, &const { Policy::new().page().filter() }, list)
}

async fn list(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, read(&state, &ctx, &head)).await
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    display_name: String,
    first_name: Option<String>,
    last_name: Option<String>,
    email: Option<String>,
    runs: i64,
    people: i64,
    failures: i64,
    median_ms: Option<i64>,
    longest_ms: Option<i32>,
    database_ms: Option<i64>,
    rows_read: Option<i64>,
    reports: i64,
}

/// The reports run in the last `$2` days. A run that is not over yet is none.
const ROWS: &str = "WITH used AS ( \
         SELECT n.report_id, count(*) AS runs, count(DISTINCT n.user_id) AS people, \
             count(*) FILTER (WHERE n.status IN ('failed', 'timedOut')) AS failures, \
             percentile_disc(0.5) WITHIN GROUP (ORDER BY n.duration_ms)::bigint AS median_ms, \
             max(n.duration_ms) AS longest_ms, \
             percentile_disc(0.5) WITHIN GROUP (ORDER BY n.database_ms)::bigint AS database_ms, \
             percentile_disc(0.5) WITHIN GROUP (ORDER BY n.rows_read)::bigint AS rows_read \
         FROM report_run n WHERE n.tenant_id = $1 AND n.created_at > now() - $2::integer * interval '1 day' \
             AND n.status IN ('completed', 'timedOut', 'failed') GROUP BY n.report_id) \
     SELECT r.id, r.name, r.display_name, o.first_name, o.last_name, o.email, u.runs, u.people, u.failures, \
         u.median_ms, u.longest_ms, u.database_ms, u.rows_read, count(*) OVER () AS reports \
     FROM used u JOIN report r ON r.tenant_id = $1 AND r.id = u.report_id \
     LEFT JOIN platform_user o ON o.tenant_id = $1 AND o.id = r.owner_id AND o.status <> 'ANONYMIZED' \
     ORDER BY u.median_ms DESC NULLS LAST, r.id OFFSET $3 LIMIT $4";

async fn read(state: &Records, ctx: &Context, head: &RequestHead) -> Result<Response, ApiError> {
    let (identity, _, view) = member(state, head).await?;
    let gate = state.gate();
    let mut tx = state
        .db()
        .begin_tenant_read(&gate.scope(&identity), gate.binding(&identity))
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    if !(gate.permission_result(&caller, API_ACCESS)? && gate.permission_result(&caller, MANAGE_REPORTS)?) {
        return Err(ApiError::forbidden("read", USAGE));
    }
    if !tx.is_root() {
        return Err(ApiError::org_node_not_enforced());
    }
    let params = query_params(head);
    let (mut number, mut size, mut days) = (None, None, "7");
    let refused = |parameter: &str, detail: String| {
        ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail)
            .with_source(Source::Parameter(parameter.to_owned()))
    };
    for (key, value) in &params {
        match key.as_str() {
            "page[number]" => number = Some(value.as_str()),
            "page[size]" => size = Some(value.as_str()),
            DAYS if matches!(value.as_str(), "7" | "30") => days = value,
            DAYS => return Err(refused(DAYS, "The period is 7 or 30 days.".to_owned())),
            other => return Err(refused(other, format!("{other} is not a parameter of this route"))),
        }
    }
    let limits = PageLimits {
        default_size: view.u64_or(PAGE_SIZE_DEFAULT, 20),
        max_size: view.u64_or(PAGE_SIZE_MAX_HTTP, 200),
    };
    let page = Page::parse(number, size, &limits);
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    let rows: Vec<Row> = sqlx::query_as(ROWS)
        .bind(tx.tenant().as_uuid())
        .bind(if days == "30" { 30 } else { 7 })
        .bind(i64::try_from(offset).unwrap_or(i64::MAX))
        .bind(i64::try_from(page.size).unwrap_or(i64::MAX))
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let total = rows.first().map_or(0, |row| row.reports);
    let data = rows.iter().map(|row| resource(state, row)).collect();
    let path = ctx.links.path(&["admin", USAGE]);
    let total = u64::try_from(total).unwrap_or(0);
    let repeated = [(DAYS.to_owned(), days.to_owned())];
    let document = core_api::jsonapi::paged(&path, data, total, &page, &repeated);
    Ok(ctx.document(StatusCode::OK, &document))
}

fn resource(state: &Records, row: &Row) -> Value {
    json!({
        "type": USAGE,
        "id": state.wire_id(REPORTS, row.id),
        "attributes": {
            "name": row.name,
            "displayName": row.display_name,
            "ownerName": person(row.first_name.as_deref(), row.last_name.as_deref(), row.email.as_deref()),
            "runs": row.runs,
            "people": (row.people >= FEWEST_PEOPLE).then_some(row.people),
            "failures": row.failures,
            "medianMs": row.median_ms,
            "longestMs": row.longest_ms,
            "databaseMs": row.database_ms,
            "rowsRead": row.rows_read,
        },
    })
}
