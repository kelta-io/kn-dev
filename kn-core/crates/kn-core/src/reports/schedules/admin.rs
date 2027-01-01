//! `/{slug}/api/admin/report-schedule-registrations` (kn-dev spec p11/06 R24): every schedule of the
//! workspace, for whoever looks after its reports. **Security path.** Whose it is, of what kind, how
//! many it names and when it runs next. They can stop one, and start or change none.

use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::context;
use core_authz::records::Identity;
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_jsonapi::Policy;
use kn_service::{RequestId, Routes};
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::extension::person;
use super::super::rules::REPORTS;
use super::super::runs::{commit, write};
use super::super::transfers::MANAGE_REPORTS;
use super::super::{Records, ai, answered, internal, malformed, member, sent};
use super::api::{asked, domains_of, reading, window};
use super::{REGISTRATIONS, no_schedule, notices, parsed, wire_time};

const PATH: &str = "/{slug}/api/admin/report-schedule-registrations";
const ONE: &str = "/{slug}/api/admin/report-schedule-registrations/{id}";

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes
        .get_api(PATH, &const { Policy::new().page() }, list)
        .patch_api(ONE, &Policy::NONE, change)
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    report_id: Uuid,
    title: String,
    owner_id: Uuid,
    first_name: Option<String>,
    last_name: Option<String>,
    email: Option<String>,
    data: String,
    recipients: i64,
    addresses: Vec<String>,
    active: bool,
    paused_reason: Option<String>,
    next_run_at: Option<String>,
}

const ROWS: &str = concat!(
    "SELECT s.id, s.report_id, r.display_name AS title, s.owner_id, u.first_name, u.last_name, u.email, s.data, \
     (SELECT count(*) FROM report_schedule_recipient c WHERE c.tenant_id = $1 AND c.schedule_id = s.id) AS recipients, \
     ARRAY(SELECT c.address FROM report_schedule_recipient c WHERE c.tenant_id = $1 AND c.schedule_id = s.id \
         AND c.address IS NOT NULL) AS addresses, \
     s.active, s.paused_reason, ",
    wire_time!("s.next_run_at"),
    " AS next_run_at FROM report_schedule s JOIN report r ON r.tenant_id = $1 AND r.id = s.report_id \
     LEFT JOIN platform_user u ON u.tenant_id = $1 AND u.id = s.owner_id AND u.status <> 'ANONYMIZED' \
     WHERE s.tenant_id = $1 AND ($2::uuid IS NULL OR s.id = $2) \
     ORDER BY s.created_at DESC, s.id DESC OFFSET $3 LIMIT $4"
);

impl Row {
    fn resource(&self, state: &Records) -> Value {
        json!({
            "type": REGISTRATIONS,
            "id": self.id.to_string(),
            "attributes": {
                "reportTitle": self.title,
                "ownerName": person(self.first_name.as_deref(), self.last_name.as_deref(), self.email.as_deref()),
                "data": self.data,
                "recipients": self.recipients,
                "domains": domains_of(self.addresses.iter().map(String::as_str)),
                "active": self.active,
                "pausedReason": self.paused_reason,
                "nextRunAt": self.next_run_at.as_ref().filter(|_| self.active),
            },
            "relationships": {
                "owner": {"data": {"type": "users", "id": state.wire_id("users", self.owner_id)}},
                "report": {"data": {"type": REPORTS, "id": state.wire_id(REPORTS, self.report_id)}},
            },
        })
    }
}

/// The caller's snapshot, once they may look after the workspace's reports.
async fn admitted<'s>(state: &'s Records, identity: &Identity, action: &'static str) -> Result<TenantTx<'s>, ApiError> {
    let mut tx = reading(state, identity, REGISTRATIONS).await?;
    let gate = state.gate();
    let caller = gate.caller(identity, &mut tx).await?;
    if !gate.permission_result(&caller, MANAGE_REPORTS)? {
        return Err(ApiError::forbidden(action, REGISTRATIONS));
    }
    if !tx.is_root() {
        return Err(ApiError::org_node_not_enforced());
    }
    Ok(tx)
}

async fn rows(tx: &mut TenantTx<'_>, id: Option<Uuid>, page: (i64, i64)) -> Result<Vec<Row>, ApiError> {
    sqlx::query_as(ROWS)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(page.0)
        .bind(page.1)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal(&error))
}

async fn list(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    let work = async {
        let (identity, _, view) = member(&state, &head).await?;
        let mut tx = admitted(&state, &identity, "read").await?;
        let (page, _) = asked(&head, &view, &[])?;
        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM report_schedule WHERE tenant_id = $1")
            .bind(tx.tenant().as_uuid())
            .fetch_one(tx.conn())
            .await
            .map_err(|error| internal(&error))?;
        let rows = rows(&mut tx, None, window(&page)).await?;
        let data = rows.iter().map(|row| row.resource(&state)).collect();
        let path = ctx.links.path(&["admin", REGISTRATIONS]);
        let total = u64::try_from(total).unwrap_or(0);
        let document = core_api::jsonapi::paged(&path, data, total, &page, &[]);
        Ok(ctx.document(StatusCode::OK, &document))
    };
    answered(&state, &ctx, work).await
}

async fn change(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, stop(&state, &ctx, &head, &id, &bytes)).await
}

/// Stops one. Its owner is told, and cannot start it again.
async fn stop(
    state: &Records,
    ctx: &Context,
    head: &RequestHead,
    id: &str,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let (identity, _, _) = member(state, head).await?;
    ai::in_person(&identity)?;
    drop(admitted(state, &identity, "update").await?);
    let sent = sent(bytes, Target::Update(REGISTRATIONS, id), &["active"], &[])?;
    if sent.attributes.get("active") != Some(&Value::Bool(false)) {
        return Err(malformed(
            "/data/attributes/active",
            "This is false: a schedule can only be stopped here.",
        ));
    }
    let id = parsed(id)?;
    let mut tx = write(state, &identity).await?;
    state.gate().lock_caller(&identity, &mut tx).await?;
    let stopped = sqlx::query(
        "UPDATE report_schedule SET active = false, paused_reason = 'stoppedByAdmin', updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND paused_reason IS DISTINCT FROM 'stoppedByAdmin'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .execute(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    if stopped.rows_affected() == 1 {
        let told = notices::tell(&mut tx, id, "stoppedByAdmin").await;
        told.map_err(|error| ApiError::busy(&error.to_string()))?;
    }
    let row = rows(&mut tx, Some(id), (0, 1))
        .await?
        .into_iter()
        .next()
        .ok_or_else(no_schedule)?;
    commit(tx).await?;
    core_jobs::engine::queue().wake();
    Ok(ctx.document(StatusCode::OK, &json!({"data": row.resource(state)})))
}
