//! What the owner sees of the runs (kn-dev spec p11/06 R11 to R14, R28, R29), and the two they start
//! themself: a test and Send now. **Security path.** [`told`] is the one place that says what an
//! owner may know of another person's figures: nothing.

use std::collections::BTreeMap;

use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::context;
use core_metadata::store::Tx;
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::extension::{PUBLISH_REPORTS, person};
use super::super::rules::REPORTS;
use super::super::runs::{commit, write};
use super::super::{Definition, Records, ai, answered, internal, malformed, member, no_report, ready, sent, zone_of};
use super::api::{asked, filtered, fits, not_stopped, reading, repeated, window};
use super::clock::{self, New};
use super::form::{TESTED, What};
use super::terms::Request;
use super::{
    DELIVERIES, MAX_TESTS, MIN_INTERVAL, RUNS, SCHEDULES, is_portal, no_schedule, parsed, store, turns, wire_time,
};

const PATH: &str = "/{slug}/api/report-schedule-runs";
const ONE: &str = "/{slug}/api/report-schedule-runs/{id}";
const DELIVERED: &str = "/{slug}/api/report-deliveries";

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes
        .get_api(PATH, &const { Policy::new().page().filter() }, list)
        .post_api(PATH, &Policy::NONE, create)
        .get_api(ONE, &Policy::NONE, one)
        .get_api(DELIVERED, &const { Policy::new().page().filter() }, deliveries)
}

/// A person: their id, first name, last name and email address.
type Person = (Uuid, Option<String>, Option<String>, Option<String>);

/// The names of `users`, without those who are former members.
pub(super) async fn names(tx: &mut TenantTx<'_>, users: &[Uuid]) -> Result<BTreeMap<Uuid, Value>, sqlx::Error> {
    let rows: Vec<Person> = sqlx::query_as(
        "SELECT id, first_name, last_name, email FROM platform_user \
         WHERE tenant_id = $1 AND id = ANY($2) AND status <> 'ANONYMIZED'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(users)
    .fetch_all(tx.conn())
    .await?;
    let named = |(id, first, last, email): Person| (id, person(first.as_deref(), last.as_deref(), email.as_deref()));
    Ok(rows.into_iter().map(named).collect())
}

// ---- Runs -------------------------------------------------------------------------------------

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    schedule_id: Option<Uuid>,
    report_id: Uuid,
    slot: Option<String>,
    test: bool,
    flow: Option<String>,
    status: String,
    reason: Option<String>,
    recipients: i32,
    conditional: bool,
    created_at: String,
}

macro_rules! run_where {
    ($condition:literal) => {
        concat!(
            "SELECT n.id, n.schedule_id, n.report_id, ",
            wire_time!("n.slot"),
            " AS slot, n.test, f.flow, n.status, n.reason, n.recipients, n.conditional, ",
            wire_time!("n.created_at"),
            " AS created_at FROM report_schedule_run n \
             LEFT JOIN report_flow_sender f ON f.tenant_id = n.tenant_id AND f.id = n.sender_id WHERE n.tenant_id = $1 AND n.owner_id = $2 AND ",
            $condition
        )
    };
}

impl Row {
    /// `report-schedule-run.v1` → `run`. How long it took is nowhere in it (R13).
    fn resource(&self, state: &Records, ctx: &Context) -> Value {
        let id = self.id.to_string();
        let schedule = self.schedule_id.map(|id| json!({"type": SCHEDULES, "id": id}));
        json!({
            "type": RUNS,
            "id": id,
            "attributes": {
                "slot": self.slot,
                "test": self.test,
                "flow": self.flow,
                "status": self.status,
                "reason": self.reason,
                "recipients": self.recipients,
                "conditional": self.conditional,
                "createdAt": self.created_at,
            },
            "relationships": {
                "schedule": {"data": schedule},
                "report": {"data": {"type": REPORTS, "id": state.wire_id(REPORTS, self.report_id)}},
            },
            "links": {"self": ctx.links.path(&[RUNS, id.as_str()])},
        })
    }
}

fn needs(filter: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "INVALID_QUERY",
        format!("This list needs {filter}."),
    )
    .with_source(Source::Parameter(filter.to_owned()))
}

async fn list(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    let work = async {
        let (identity, user, view) = member(&state, &head).await?;
        let filter = "filter[schedule]";
        let (page, named) = asked(&head, &view, &[filter])?;
        let schedule = filtered(&named, filter, |id| id.parse().ok())?.ok_or_else(|| needs(filter))?;
        let mut tx = reading(&state, &identity, RUNS).await?;
        store::own(&mut tx, schedule, user).await?;
        let failed = |error: sqlx::Error| internal(&error);
        let total: i64 =
            sqlx::query_scalar("SELECT count(*) FROM report_schedule_run WHERE tenant_id = $1 AND schedule_id = $2")
                .bind(tx.tenant().as_uuid())
                .bind(schedule)
                .fetch_one(tx.conn())
                .await
                .map_err(failed)?;
        let (offset, limit) = window(&page);
        let rows: Vec<Row> = sqlx::query_as(run_where!(
            "n.schedule_id = $3 ORDER BY n.created_at DESC, n.id DESC OFFSET $4 LIMIT $5"
        ))
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(schedule)
        .bind(offset)
        .bind(limit)
        .fetch_all(tx.conn())
        .await
        .map_err(failed)?;
        let data = rows.iter().map(|row| row.resource(&state, &ctx)).collect();
        let path = ctx.links.path(&[RUNS]);
        let total = u64::try_from(total).unwrap_or(0);
        let document = core_api::jsonapi::paged(&path, data, total, &page, &repeated(&named));
        Ok(ctx.document(StatusCode::OK, &document))
    };
    answered(&state, &ctx, work).await
}

fn no_run() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "There is no run with this id.")
}

async fn own(tx: &mut TenantTx<'_>, id: Uuid, user: Uuid) -> Result<Row, ApiError> {
    let row: Option<Row> = sqlx::query_as(run_where!("n.id = $3"))
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    row.ok_or_else(no_run)
}

async fn one(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    let work = async {
        let (identity, user, _) = member(&state, &head).await?;
        let mut tx = reading(&state, &identity, RUNS).await?;
        let row = own(&mut tx, id.parse().map_err(|_| no_run())?, user).await?;
        Ok(ctx.document(StatusCode::OK, &json!({"data": row.resource(&state, &ctx)})))
    };
    answered(&state, &ctx, work).await
}

// ---- A test and Send now ----------------------------------------------------------------------

async fn create(State(state): State<Records>, request_id: RequestId, head: RequestHead, bytes: Bytes) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, start(&state, &ctx, &head, &bytes)).await
}

fn later(code: &'static str, detail: &str, seconds: f64) -> ApiError {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "at least one second, a day at most"
    )]
    let seconds = seconds.ceil().clamp(1.0, 86_400.0) as u32;
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, code, detail).with_retry_after(seconds)
}

async fn start(state: &Records, ctx: &Context, head: &RequestHead, bytes: &[u8]) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let related = [("schedule", SCHEDULES), ("report", REPORTS)];
    let sent = sent(bytes, Target::Create(RUNS), TESTED, &related)?;
    let (test, schedule) = match (sent.named.get("schedule"), sent.named.get("report")) {
        (None, Some(report)) => {
            let report = state.stored_id(REPORTS, report).ok_or_else(no_report)?;
            let mut what = What::new();
            what.take(&sent.attributes)?;
            let zone = zone_of(&what.time_zone).map(|zone| (what.time_zone.clone(), zone));
            let saved = Definition::Saved(report);
            let ready = ready(state, identity.clone(), user, &view, saved, zone, RUNS).await?;
            if is_portal(&ready.session.caller) {
                return Err(ApiError::forbidden("create", RUNS));
            }
            fits(&ready, &what)?;
            (Some((report, what)), None)
        }
        (Some(schedule), None) => {
            if let Some(name) = sent.attributes.keys().next() {
                let pointer = format!("/data/attributes/{name}");
                return Err(malformed(
                    &pointer,
                    "A schedule is sent as it is: only a test takes this.",
                ));
            }
            (None, Some(parsed(schedule)?))
        }
        _ => {
            let detail = "Name the schedule to send now, or the report to test.";
            return Err(malformed("/data/relationships", detail));
        }
    };
    let gate = state.gate();
    drop(reading(state, &identity, RUNS).await?);
    let mut tx = write(state, &identity).await?;
    gate.lock_caller(&identity, &mut tx).await?;
    let tenant = tx.tenant().as_uuid();
    core_metadata::store::advisory_lock(&mut Tx::Tenant(&mut tx), &format!("report-runs/{tenant}/{user}")).await?;
    let failed = |error: sqlx::Error| internal(&error);
    let id = if let Some((report, what)) = test {
        may_test(&mut tx, user, &view).await?;
        let place = ai::place(state, &mut tx, &identity, user).await?;
        let new = New {
            schedule: None,
            sender: None,
            report,
            owner: user,
            node: place.node(),
            assignment: place.assignment(),
            slot: None,
            conditional: false,
            data: "own",
            agreed: None,
            request: Some(
                serde_json::to_value(Request {
                    what,
                    recipients: Vec::new(),
                })
                .map_err(|error| ApiError::internal(&error))?,
            ),
        };
        clock::begin(&mut tx, &new, None).await.map_err(failed)?
    } else {
        let schedule = schedule.ok_or_else(no_schedule)?;
        now(&mut tx, schedule, user, &view).await?
    };
    let queued = turns::ensure(&mut tx, &view, None).await;
    queued.map_err(|error| ApiError::busy(&error.to_string()))?;
    let row = own(&mut tx, id, user).await?;
    commit(tx).await?;
    core_jobs::engine::queue().wake();
    let data = row.resource(state, ctx);
    let location = data["links"]["self"].as_str().map(HeaderValue::from_str);
    let mut response = ctx.document(StatusCode::ACCEPTED, &json!({"data": data}));
    if let Some(Ok(location)) = location {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

async fn may_test(tx: &mut TenantTx<'_>, user: Uuid, view: &View) -> Result<(), ApiError> {
    let most = i64::try_from(view.u64_or(MAX_TESTS, 10)).unwrap_or(i64::MAX);
    let (used, wait): (i64, f64) = sqlx::query_as(
        "SELECT count(*), coalesce(extract(epoch FROM min(created_at) + interval '1 hour' - now()), 3600)::float8 \
         FROM report_schedule_run WHERE tenant_id = $1 AND owner_id = $2 AND test \
         AND created_at > now() - interval '1 hour'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .fetch_one(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    if used >= most {
        let detail = "You sent yourself as many tests as you can in an hour. Try again later.";
        return Err(later("REPORT_TEST_LIMIT", detail, wait));
    }
    Ok(())
}

/// Starts a run of `schedule` beside its clock (R29).
async fn now(tx: &mut TenantTx<'_>, schedule: Uuid, user: Uuid, view: &View) -> Result<Uuid, ApiError> {
    let failed = |error: sqlx::Error| internal(&error);
    let tenant = tx.tenant().as_uuid();
    // The clock takes the same lock before it begins a run.
    sqlx::query("SELECT 1 FROM report_schedule WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(tenant)
        .bind(schedule)
        .execute(tx.conn())
        .await
        .map_err(failed)?;
    let row = store::own(tx, schedule, user).await?;
    not_stopped(&row)?;
    match row.paused_reason.as_deref() {
        None | Some("byOwner") => {}
        Some("copyChanged") => return Err(super::api::unconfirmed()),
        Some(_) => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "REPORT_SCHEDULE_STOPPED",
                "This schedule is paused. Start it again first.",
            ));
        }
    }
    // R13: asked before whether the last run still goes, and said alike, so that asking again and again
    // does not tell when it ended.
    let detail = "It was sent a moment ago. Try again later.";
    let least = i32::try_from(view.u64_or(MIN_INTERVAL, 15)).unwrap_or(i32::MAX);
    let wait: Option<f64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM max(created_at) + make_interval(mins => $3) - now())::float8 \
         FROM report_schedule_run WHERE tenant_id = $1 AND schedule_id = $2 AND status <> 'skipped'",
    )
    .bind(tenant)
    .bind(schedule)
    .bind(least)
    .fetch_one(tx.conn())
    .await
    .map_err(failed)?;
    if let Some(wait) = wait.filter(|wait| *wait > 0.0) {
        return Err(later("REPORT_SCHEDULE_TOO_SOON", detail, wait));
    }
    if clock::is_going(tx, schedule).await.map_err(failed)? {
        return Err(later("REPORT_SCHEDULE_TOO_SOON", detail, 60.0));
    }
    if clock::over_limit(tx, user, view).await.map_err(failed)? {
        let detail = "Your schedules ran as often as they can in a day. Try again later.";
        return Err(later("REPORT_SCHEDULE_TOO_SOON", detail, 3600.0));
    }
    let new = New {
        schedule: Some(schedule),
        sender: None,
        report: row.report_id,
        owner: user,
        node: row.node_id,
        assignment: row.assignment_id,
        slot: None,
        conditional: row.what().condition.is_some(),
        data: row.data().name(),
        agreed: row.confirmed.as_deref(),
        request: None,
    };
    clock::begin(tx, &new, None).await.map_err(failed)
}

// ---- Deliveries -------------------------------------------------------------------------------

#[derive(sqlx::FromRow)]
struct Delivery {
    id: Uuid,
    user_id: Option<Uuid>,
    address: Option<String>,
    chat: Option<String>,
    status: String,
    reason: Option<String>,
    known: Option<String>,
    refused: bool,
    channels: Value,
}

/// What an owner is told of a delivery.
#[derive(Debug, PartialEq)]
struct Told<'a> {
    status: &'a str,
    reason: Option<&'a str>,
    channels: Value,
}

/// Who asks, and about which run.
struct Asks {
    owner: Uuid,
    copy: bool,
    /// Whether the owner says who can open the report, and so may know who cannot (R3).
    keeps: bool,
}

/// R13: of another person's own figures, only what was known before anyone looked at them. In all
/// else every one of them reads the same, sent or not, done or not.
fn told<'a>(asks: &Asks, delivery: &'a Delivery) -> Told<'a> {
    if asks.copy || delivery.user_id == Some(asks.owner) {
        return Told {
            status: &delivery.status,
            reason: delivery.reason.as_deref(),
            channels: delivery.channels.clone(),
        };
    }
    let known = delivery
        .known
        .as_deref()
        .filter(|known| *known != "noAccess" || asks.keeps);
    Told {
        status: if known.is_some() { "notSent" } else { "handled" },
        reason: known,
        channels: json!([]),
    }
}

async fn deliveries(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    let work = async {
        let (identity, user, view) = member(&state, &head).await?;
        let filter = "filter[run]";
        let (page, named) = asked(&head, &view, &[filter])?;
        let run = filtered(&named, filter, |id| id.parse().ok())?.ok_or_else(|| needs(filter))?;
        let mut tx = reading(&state, &identity, DELIVERIES).await?;
        let failed = |error: sqlx::Error| internal(&error);
        let tenant = tx.tenant().as_uuid();
        let asks: Option<(String, Option<Uuid>)> = sqlx::query_as(
            "SELECT n.data, r.owner_id FROM report_schedule_run n \
             JOIN report r ON r.tenant_id = n.tenant_id AND r.id = n.report_id \
             WHERE n.tenant_id = $1 AND n.id = $2 AND n.owner_id = $3",
        )
        .bind(tenant)
        .bind(run)
        .bind(user)
        .fetch_optional(tx.conn())
        .await
        .map_err(failed)?;
        let (data, report_owner) = asks.ok_or_else(no_run)?;
        let keeps = match report_owner {
            Some(owner) => owner == user,
            None => {
                let gate = state.gate();
                let caller = gate.caller(&identity, &mut tx).await?;
                tx.is_root() && gate.permission_result(&caller, PUBLISH_REPORTS)?
            }
        };
        let asks = Asks {
            owner: user,
            copy: data == "copy",
            keeps,
        };
        let total: i64 =
            sqlx::query_scalar("SELECT count(*) FROM report_delivery WHERE tenant_id = $1 AND run_id = $2")
                .bind(tenant)
                .bind(run)
                .fetch_one(tx.conn())
                .await
                .map_err(failed)?;
        let (offset, limit) = window(&page);
        let rows: Vec<Delivery> = sqlx::query_as(
            "SELECT id, user_id, address, chat, status, reason, known, refused, channels FROM report_delivery \
             WHERE tenant_id = $1 AND run_id = $2 ORDER BY position, id OFFSET $3 LIMIT $4",
        )
        .bind(tenant)
        .bind(run)
        .bind(offset)
        .bind(limit)
        .fetch_all(tx.conn())
        .await
        .map_err(failed)?;
        let users: Vec<Uuid> = rows.iter().filter_map(|row| row.user_id).collect();
        let names = names(&mut tx, &users).await.map_err(failed)?;
        let data = rows.iter().map(|row| delivery(&asks, run, row, &names)).collect();
        let path = ctx.links.path(&[DELIVERIES]);
        let total = u64::try_from(total).unwrap_or(0);
        let document = core_api::jsonapi::paged(&path, data, total, &page, &repeated(&named));
        Ok(ctx.document(StatusCode::OK, &document))
    };
    answered(&state, &ctx, work).await
}

/// `report-delivery.v1` → `delivery`.
fn delivery(asks: &Asks, run: Uuid, row: &Delivery, names: &BTreeMap<Uuid, Value>) -> Value {
    let (kind, name) = match (row.user_id, &row.address, &row.chat) {
        (_, Some(address), _) => ("address", json!(address)),
        (_, _, Some(chat)) => ("chat", json!(chat)),
        (user, _, _) => ("user", json!(user.and_then(|user| names.get(&user)))),
    };
    let told = told(asks, row);
    json!({
        "type": DELIVERIES,
        "id": row.id.to_string(),
        "attributes": {
            "kind": kind,
            "name": name,
            "status": told.status,
            "reason": told.reason,
            "refused": row.refused,
            "channels": told.channels,
        },
        "relationships": {"run": {"data": {"type": RUNS, "id": run.to_string()}}},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(user: Uuid, status: &str, reason: Option<&str>, known: Option<&str>) -> Delivery {
        Delivery {
            id: Uuid::now_v7(),
            user_id: Some(user),
            address: None,
            chat: None,
            status: status.to_owned(),
            reason: reason.map(str::to_owned),
            known: known.map(str::to_owned),
            refused: false,
            channels: json!([{"channel": "email", "status": "sent"}]),
        }
    }

    /// R13: whatever came of another person's own figures, their row reads the same.
    #[test]
    fn others_read_alike() {
        let (owner, other) = (Uuid::now_v7(), Uuid::now_v7());
        let asks = Asks {
            owner,
            copy: false,
            keeps: false,
        };
        let alike = Told {
            status: "handled",
            reason: None,
            channels: json!([]),
        };
        for (status, reason) in [
            ("waiting", None),
            ("sent", None),
            ("notSent", Some("conditionNotMet")),
            ("notSent", Some("nothingVisible")),
            ("notSent", Some("noAccess")),
            ("notSent", Some("switchedOff")),
            ("notSent", Some("paused")),
            ("failed", Some("late")),
            ("failed", Some("tooLarge")),
            ("failed", Some("mailRefused")),
            ("failed", Some("unreachable")),
            ("failed", Some("broken")),
        ] {
            assert_eq!(
                told(&asks, &row(other, status, reason, None)),
                alike,
                "{status} {reason:?}"
            );
        }
        // What was known before is said, and who cannot open it only to the one who decides that.
        assert_eq!(
            told(&asks, &row(other, "notSent", Some("stopped"), Some("stopped"))).reason,
            Some("stopped")
        );
        let closed = row(other, "notSent", Some("noAccess"), Some("noAccess"));
        assert_eq!(told(&asks, &closed), alike);
        let keeps = Asks {
            owner,
            copy: false,
            keeps: true,
        };
        assert_eq!(told(&keeps, &closed).reason, Some("noAccess"));
        // Their own, and a copy, in full.
        assert_eq!(
            told(&asks, &row(owner, "failed", Some("broken"), None)).reason,
            Some("broken")
        );
        let copy = Asks {
            owner,
            copy: true,
            keeps: false,
        };
        assert_eq!(told(&copy, &row(other, "sent", None, None)).status, "sent");
    }
}
