//! Reports that are sent by themselves (kn-dev spec p11/06; kn-protocol `openapi/core/reports.yaml`;
//! runbook `docs/runbooks/reports.md` → Schedules). **Security path.** This reads records as people
//! who are not there and mails what it read.
//!
//! - [`form`]: what a schedule says, read and checked; [`store`]: its rows; [`api`]: the owner's
//!   routes. A schedule is its owner's alone and no collection (R1).
//! - [`clock`]: the slots, on `core_jobs`' one clock (R5).
//! - [`turns`]: the queue kind `core.report.deliver`, one piece of work at a time (R8): [`opening`]
//!   a run (who may still send it, whom it reaches, a copy's one reading), then one delivery after
//!   the other ([`sending`]), each read as the one who gets it ([`reading`]).
//! - [`settling`]: what became of the messages, and a schedule that keeps failing (R11, R15).
//! - [`flow_sends`]: the run a flow begins (kn-dev spec p11/07 R17).
//! - [`files`]: what kn-notify fetches for a mail, and the one-click stop (R19).
//! - [`runs`], [`subscriptions`], [`admin`]: what the owner, a recipient and whoever looks after the
//!   workspace's reports see of it.
//!
//! What an owner may learn of other people's own figures is decided in one place, [`runs::told`].

mod admin;
mod api;
pub(crate) mod clock;
mod copies;
mod files;
pub(super) mod flow_sends;
pub(super) mod form;
mod metrics;
pub(crate) mod notices;
mod opening;
mod reading;
mod recipients;
mod runs;
mod sending;
pub(crate) mod settling;
mod store;
mod subscriptions;
pub(super) mod terms;
pub(crate) mod turns;

use axum::extract::FromRef;
use axum::http::StatusCode;
use core_api::error::ApiError;
use core_authz::RecordGate;
use core_authz::records::RecordCaller;
use kn_db::TenantTx;
use kn_service::Routes;
use kn_settings::View;
use serde_json::{Value, json};
use uuid::Uuid;

use super::Records;
use crate::documents::Documents;
use crate::internal::InternalCalls;

/// The types.
const SCHEDULES: &str = "report-schedules";
const PREVIEWS: &str = "report-schedule-previews";
const RUNS: &str = "report-schedule-runs";
const DELIVERIES: &str = "report-deliveries";
const SUBSCRIPTIONS: &str = "report-subscriptions";
const REGISTRATIONS: &str = "report-schedule-registrations";

/// "Send figures from your own access to others" (R21).
pub(crate) const SEND_REPORT_COPIES: &str = "SEND_REPORT_COPIES";

const MIN_INTERVAL: &str = "reports.schedules.min-interval-minutes";
const MAX_PER_USER: &str = "reports.schedules.max-per-user";
const MAX_RECIPIENTS: &str = "reports.schedules.max-recipients";
const MAX_RUNS: &str = "reports.schedules.max-runs-per-day";
const MAX_TESTS: &str = "reports.schedules.max-tests-per-hour";
const MAX_AT_ONCE: &str = "reports.deliveries.max-at-once";
const MAX_DELAY: &str = "reports.deliveries.max-delay-minutes";
const TENANT_BYTES: &str = "reports.deliveries.max-tenant-bytes";
const FIGURES_IN_MAIL: &str = "reports.deliveries.figures-in-mail";
const DOMAINS: &str = "reports.copies.allowed-domains";

/// A timestamp column as the wire has it.
macro_rules! wire_time {
    ($column:literal) => {
        concat!(
            "to_char(",
            $column,
            " AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')"
        )
    };
}
use wire_time;

/// An outside address as it is kept once nothing is on its way there (R25): its first letter and its
/// domain.
macro_rules! masked {
    ($column:literal) => {
        concat!("regexp_replace(", $column, ", '^(.).*@', '\\1…@')")
    };
}
use masked;

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
    Documents: FromRef<S>,
    InternalCalls: FromRef<S>,
{
    let routes = api::add(routes);
    let routes = runs::add(routes);
    let routes = subscriptions::add(routes);
    let routes = admin::add(routes);
    files::add(routes)
}

/// The domains a copy may be mailed to (R25): none while the list is empty.
fn domains(view: &View) -> Vec<String> {
    let listed: Vec<String> = view.get_or(DOMAINS, Vec::new());
    listed
        .into_iter()
        .map(|domain| domain.trim().to_ascii_lowercase())
        .collect()
}

/// The chat channels an administrator set up, by name (p10/13 R15).
async fn chats(tx: &mut TenantTx<'_>) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT target FROM channel_provider p, jsonb_object_keys(coalesce(p.targets, '{}')) AS target \
         WHERE p.tenant_id = $1 AND p.channel = 'chat' AND p.enabled ORDER BY target",
    )
    .bind(tx.tenant().as_uuid())
    .fetch_all(tx.conn())
    .await
}

/// What the caller may do with a schedule (`report-options.v1` → `delivery`).
pub(super) async fn offered(
    gate: &RecordGate,
    tx: &mut TenantTx<'_>,
    caller: &RecordCaller,
    view: &View,
    in_person: bool,
) -> Result<Value, ApiError> {
    use core_api::Gate as _;
    let holds = |permission: &str| gate.permission_result(caller, permission);
    let schedules = in_person && !is_portal(caller);
    let others = schedules && holds(super::extension::SHARE_REPORTS)?;
    let copies = schedules && others && holds(SEND_REPORT_COPIES)? && holds(super::contents::EXPORT_REPORTS)?;
    let chat = if others {
        chats(tx).await.map_err(|error| super::internal(&error))?
    } else {
        Vec::new()
    };
    Ok(json!({
        "schedules": schedules,
        "others": others,
        "copies": copies,
        "domains": if copies { domains(view) } else { Vec::new() },
        "chat": chat,
        "minIntervalMinutes": view.u64_or(MIN_INTERVAL, 15),
        "maxRecipients": view.u64_or(MAX_RECIPIENTS, 200),
    }))
}

fn is_portal(caller: &RecordCaller) -> bool {
    matches!(caller, RecordCaller::User(principal) if principal.user_type == "PORTAL")
}

/// An executed erasure deletes every message that waits, with its files, and what conditions are
/// remembered by: a figure can hold a value that was erased. A run under way ends. Schedules stay.
pub(super) async fn forget(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    for sql in [
        "DELETE FROM report_delivery_part WHERE tenant_id = $1",
        "DELETE FROM report_condition_state WHERE tenant_id = $1",
        concat!(
            "UPDATE report_delivery d SET settled = true, address = ",
            masked!("d.address"),
            ", status = CASE WHEN status = 'waiting' THEN 'notSent' ELSE status END, \
             reason = CASE WHEN status = 'waiting' THEN 'paused' ELSE reason END \
             WHERE tenant_id = $1 AND NOT settled"
        ),
        "UPDATE report_schedule_run SET request = NULL, going = false, opened = true, \
         status = CASE WHEN status = 'running' THEN 'done' ELSE status END \
         WHERE tenant_id = $1 AND (going OR request IS NOT NULL)",
    ] {
        sqlx::query(sql).bind(tenant).execute(tx.conn()).await?;
    }
    Ok(())
}

/// One answer for a schedule that is not there and one of somebody else (R1).
fn no_schedule() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "There is no schedule with this id.")
}

fn parsed(id: &str) -> Result<Uuid, ApiError> {
    id.parse().map_err(|_| no_schedule())
}
