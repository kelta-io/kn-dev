//! `/{slug}/api/report-subscriptions` (kn-dev spec p11/06 R19, R30): the schedules that send
//! something to the caller, and the one thing they may change of one, whether it still does.

use std::collections::BTreeMap;

use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::context;
use core_authz::records::Identity;
use core_identity_data::assignments;
use core_settings::api::RequestHead;
use kn_jsonapi::Policy;
use kn_service::{RequestId, Routes};
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::rules::REPORTS;
use super::super::runs::{commit, write};
use super::super::{Records, ai, answered, internal, malformed, member, sent};
use super::api::{asked, filtered, reading, repeated, workspace};
use super::form::Data;
use super::recipients::{self, Owner, Reached, Report, Who};
use super::store::{self, Schedule};
use super::{MAX_RECIPIENTS, SUBSCRIPTIONS, parsed, runs};

const PATH: &str = "/{slug}/api/report-subscriptions";
const ONE: &str = "/{slug}/api/report-subscriptions/{id}";
/// The most that are looked at for one person.
const MOST: i64 = 500;

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes
        .get_api(PATH, &const { Policy::new().page().filter() }, list)
        .patch_api(ONE, &Policy::NONE, change)
}

/// Running schedules that name the user `$2` in any way: themself, a profile they have or an org node
/// they work at.
const REACHING: &str = "SELECT DISTINCT s.id FROM report_schedule s \
     JOIN report_schedule_recipient c ON c.tenant_id = s.tenant_id AND c.schedule_id = s.id \
     WHERE s.tenant_id = $1 AND s.active AND ($5::uuid IS NULL OR s.report_id = $5) AND ($6::uuid IS NULL OR s.id = $6) \
     AND (c.user_id = $2 OR c.profile_id = ANY($3) OR (NOT c.include_below AND c.node_id = ANY($4)) \
         OR (c.include_below AND EXISTS (SELECT 1 FROM org_node_closure o WHERE o.tenant_id = $1 \
             AND o.ancestor_id = c.node_id AND o.descendant_id = ANY($4)))) \
     ORDER BY s.id DESC LIMIT $7";

/// One of them.
struct Got {
    schedule: Schedule,
    stopped: bool,
    /// Whether they can open the report.
    opens: bool,
}

/// What reaches the caller: of one report, or the one schedule `only`.
async fn reaching(
    state: &Records,
    identity: &Identity,
    user: Uuid,
    report: Option<Uuid>,
    only: Option<Uuid>,
    most: u64,
) -> Result<Vec<Got>, ApiError> {
    let failed = |error: sqlx::Error| internal(&error);
    let mut tx = workspace(state, identity).await?;
    let places = assignments::live_of(&mut tx, user).await.map_err(failed)?;
    let profiles: Vec<Uuid> = places.iter().map(|place| place.profile_id).collect();
    let nodes: Vec<Uuid> = places.iter().map(|place| place.org_node_id).collect();
    let ids: Vec<Uuid> = sqlx::query_scalar(REACHING)
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(&profiles)
        .bind(&nodes)
        .bind(report)
        .bind(only)
        .bind(MOST)
        .fetch_all(tx.conn())
        .await
        .map_err(failed)?;
    let mut out = Vec::new();
    for id in ids {
        let Some(schedule) = store::any(&mut tx, id).await.map_err(failed)? else {
            continue;
        };
        let named = store::recipients(&mut tx, id).await.map_err(failed)?;
        let owner = Owner {
            user: schedule.owner_id,
            node: schedule.node_id,
            assignment: schedule.assignment_id,
        };
        let reached = recipients::reached(&mut tx, owner, &named, most)
            .await
            .map_err(failed)?;
        let one: Option<Reached> = reached.into_iter().find(|one| one.who == Who::User(user));
        let Some(one) = one else { continue };
        let about = Report {
            id: schedule.report_id,
            owner: schedule.report_owner,
        };
        let opens = recipients::opens(state, &mut tx, &one, about).await?;
        // Own figures of a report they cannot open reach nobody, and that there is one is not said.
        if !opens && schedule.data() == Data::Own {
            continue;
        }
        let stopped = store::is_stopped(&mut tx, &schedule, Some(user), None)
            .await
            .map_err(failed)?;
        out.push(Got {
            schedule,
            stopped,
            opens,
        });
    }
    Ok(out)
}

/// `report-subscription.v1` → `subscription`.
fn resource(state: &Records, user: Uuid, got: &Got, names: &BTreeMap<Uuid, Value>) -> Value {
    let schedule = &got.schedule;
    let report = got
        .opens
        .then(|| json!({"type": REPORTS, "id": state.wire_id(REPORTS, schedule.report_id)}));
    json!({
        "type": SUBSCRIPTIONS,
        "id": schedule.id.to_string(),
        "attributes": {
            "reportTitle": got.opens.then_some(&schedule.title),
            "senderName": names.get(&schedule.owner_id),
            "cron": schedule.cron,
            "timeZone": schedule.time_zone,
            "conditional": schedule.what().condition.is_some(),
            "copy": schedule.data() == Data::Copy,
            "mine": schedule.owner_id == user,
            "stopped": got.stopped,
        },
        "relationships": {"report": {"data": report}},
    })
}

async fn names(state: &Records, identity: &Identity, got: &[Got]) -> Result<BTreeMap<Uuid, Value>, ApiError> {
    let owners: Vec<Uuid> = got.iter().map(|got| got.schedule.owner_id).collect();
    let mut tx = workspace(state, identity).await?;
    runs::names(&mut tx, &owners).await.map_err(|error| internal(&error))
}

async fn list(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    let work = async {
        let (identity, user, view) = member(&state, &head).await?;
        let filter = "filter[report]";
        let (page, named) = asked(&head, &view, &[filter])?;
        let report = filtered(&named, filter, |id| state.stored_id(REPORTS, id))?;
        drop(reading(&state, &identity, SUBSCRIPTIONS).await?);
        let most = view.u64_or(MAX_RECIPIENTS, 200);
        let got = reaching(&state, &identity, user, report, None, most).await?;
        let names = names(&state, &identity, &got).await?;
        let skip = usize::try_from(page.number.saturating_sub(1).saturating_mul(page.size)).unwrap_or(usize::MAX);
        let take = usize::try_from(page.size).unwrap_or(usize::MAX);
        let shown = got.iter().skip(skip).take(take);
        let data = shown.map(|got| resource(&state, user, got, &names)).collect();
        let path = ctx.links.path(&[SUBSCRIPTIONS]);
        let document = core_api::jsonapi::paged(&path, data, got.len() as u64, &page, &repeated(&named));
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

/// Stops one, or lets it come again: the one who gets it says so, and nobody for them.
async fn stop(
    state: &Records,
    ctx: &Context,
    head: &RequestHead,
    id: &str,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let sent = sent(bytes, Target::Update(SUBSCRIPTIONS, id), &["stopped"], &[])?;
    let stopped = sent.attributes.get("stopped").and_then(Value::as_bool);
    let stopped = stopped.ok_or_else(|| malformed("/data/attributes/stopped", "This is true or false."))?;
    drop(reading(state, &identity, SUBSCRIPTIONS).await?);
    let most = view.u64_or(MAX_RECIPIENTS, 200);
    let mut got = reaching(state, &identity, user, None, Some(parsed(id)?), most).await?;
    let Some(one) = got.first_mut() else {
        return Err(super::no_schedule());
    };
    let mut tx = write(state, &identity).await?;
    state.gate().lock_caller(&identity, &mut tx).await?;
    let stored = if stopped {
        store::stop(&mut tx, one.schedule.id, Some(user), None).await
    } else {
        store::resume(&mut tx, &one.schedule, user).await
    };
    stored.map_err(|error| internal(&error))?;
    commit(tx).await?;
    one.stopped = stopped;
    let names = names(state, &identity, &got).await?;
    let data = got.first().map(|one| resource(state, user, one, &names));
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}
