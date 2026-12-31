//! `GET /{slug}/api/admin/report-registrations` (kn-dev spec p11/02 R17): every report of the
//! workspace, for whoever looks after them. **Security path.** It says that a report exists, whose it
//! is and how big it is, and never what is in it.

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
use super::rules::{FOLDERS, REPORTS};
use super::transfers::MANAGE_REPORTS;
use super::{Records, answered, internal, member};

/// The list.
pub(super) const PATH: &str = "/{slug}/api/admin/report-registrations";
const REGISTRATIONS: &str = "report-registrations";

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes.get_api(PATH, &const { Policy::new().page() }, list)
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
    owner_id: Option<Uuid>,
    first_name: Option<String>,
    last_name: Option<String>,
    email: Option<String>,
    folder_id: Option<Uuid>,
    folder: Option<String>,
    shared: bool,
    size: i64,
    ran: Option<String>,
    created_at: String,
    updated_at: String,
}

const ROWS: &str = "SELECT r.id, r.name, r.display_name, r.owner_id, o.first_name, o.last_name, o.email, \
     r.folder_id, f.display_name AS folder, \
     EXISTS (SELECT 1 FROM report_share s WHERE s.tenant_id = $1 AND s.report_id = r.id) AS shared, \
     octet_length(r.definition::text)::bigint AS size, \
     (SELECT to_char(max(n.created_at) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') FROM report_run n \
         WHERE n.tenant_id = $1 AND n.report_id = r.id) AS ran, \
     to_char(r.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
     to_char(r.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS updated_at \
     FROM report r \
     LEFT JOIN platform_user o ON o.tenant_id = $1 AND o.id = r.owner_id AND o.status <> 'ANONYMIZED' \
     LEFT JOIN report_folder f ON f.tenant_id = $1 AND f.id = r.folder_id \
     WHERE r.tenant_id = $1 ORDER BY lower(r.display_name), r.id OFFSET $2 LIMIT $3";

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
        return Err(ApiError::forbidden("read", REGISTRATIONS));
    }
    if !tx.is_root() {
        return Err(ApiError::org_node_not_enforced());
    }
    let params = query_params(head);
    let (mut number, mut size) = (None, None);
    for (key, value) in &params {
        match key.as_str() {
            "page[number]" => number = Some(value.as_str()),
            "page[size]" => size = Some(value.as_str()),
            other => {
                let detail = format!("{other} is not a parameter of this route");
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail)
                    .with_source(Source::Parameter(other.to_owned())));
            }
        }
    }
    let limits = PageLimits {
        default_size: view.u64_or(PAGE_SIZE_DEFAULT, 20),
        max_size: view.u64_or(PAGE_SIZE_MAX_HTTP, 200),
    };
    let page = Page::parse(number, size, &limits);
    let tenant = tx.tenant().as_uuid();
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM report WHERE tenant_id = $1")
        .bind(tenant)
        .fetch_one(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    let rows: Vec<Row> = sqlx::query_as(ROWS)
        .bind(tenant)
        .bind(i64::try_from(offset).unwrap_or(i64::MAX))
        .bind(i64::try_from(page.size).unwrap_or(i64::MAX))
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let data = rows.into_iter().map(|row| resource(state, row)).collect();
    let path = ctx.links.path(&["admin", REGISTRATIONS]);
    let total = u64::try_from(total).unwrap_or(0);
    let document = core_api::jsonapi::paged(&path, data, total, &page, &[]);
    Ok(ctx.document(StatusCode::OK, &document))
}

fn resource(state: &Records, row: Row) -> Value {
    let to_one = |collection: &str, id: Option<Uuid>| {
        let linkage = id.map(|id| json!({"type": collection, "id": state.wire_id(collection, id)}));
        json!({"data": linkage})
    };
    let visibility = match (row.owner_id, row.shared) {
        (None, _) => "workspace",
        (Some(_), true) => "shared",
        (Some(_), false) => "private",
    };
    json!({
        "type": REGISTRATIONS,
        "id": state.wire_id(REPORTS, row.id),
        "attributes": {
            "name": row.name,
            "displayName": row.display_name,
            "ownerName": person(row.first_name.as_deref(), row.last_name.as_deref(), row.email.as_deref()),
            "folderName": row.folder,
            "visibility": visibility,
            "size": row.size,
            "lastRunAt": row.ran,
            "createdAt": row.created_at,
            "updatedAt": row.updated_at,
        },
        "relationships": {
            "owner": to_one("users", row.owner_id),
            "folder": to_one(FOLDERS, row.folder_id),
        },
    })
}
