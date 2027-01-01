//! `/{slug}/api/report-subscriptions` (kn-dev spec p11/06 R19, R30): the schedules that send
//! something to the caller and the flows that did (spec p11/07 R17b), and the one thing they may
//! change of one, whether it still does.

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
use kn_db::TenantTx;
use kn_jsonapi::Policy;
use kn_service::{RequestId, Routes};
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::rules::REPORTS;
use super::super::runs::{commit, write};
use super::super::{Records, ai, answered, internal, malformed, member, sent};
use super::api::{asked, filtered, reading, repeated, workspace};
use super::form::{Data, Recipient};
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
    origin: Origin,
    report: Uuid,
    title: String,
    /// Whose it is; nobody, once all a flow sent is forgotten.
    owner: Option<Uuid>,
    data: Data,
    stopped: bool,
    /// Whether they can open the report.
    opens: bool,
}

enum Origin {
    Schedule(Box<Schedule>),
    /// A flow by its sender, and its name.
    Flow(Uuid, String),
}

impl Origin {
    fn id(&self) -> Uuid {
        match self {
            Origin::Schedule(schedule) => schedule.id,
            Origin::Flow(sender, _) => *sender,
        }
    }
}

/// The flows that sent the user `$2` something, or whose reports they stopped: what the newest run
/// that reached them says of it.
const SENT_BY_FLOWS: &str = "WITH got AS ( \
         SELECT DISTINCT ON (r.sender_id) r.sender_id, r.owner_id, r.node_id, r.assignment_id, r.data \
         FROM report_delivery d JOIN report_schedule_run r ON r.tenant_id = d.tenant_id AND r.id = d.run_id \
         WHERE d.tenant_id = $1 AND d.user_id = $2 AND d.status = 'sent' AND r.sender_id IS NOT NULL \
         ORDER BY r.sender_id, r.created_at DESC) \
     SELECT s.id, s.flow, s.report_id, p.display_name AS title, p.owner_id AS report_owner, \
         g.owner_id, g.node_id, g.assignment_id, g.data, x.id IS NOT NULL AS stopped \
     FROM report_flow_sender s JOIN report p ON p.tenant_id = s.tenant_id AND p.id = s.report_id \
     LEFT JOIN got g ON g.sender_id = s.id \
     LEFT JOIN report_delivery_stop x ON x.tenant_id = s.tenant_id AND x.schedule_id = s.id AND x.user_id = $2 \
     WHERE s.tenant_id = $1 AND (g.sender_id IS NOT NULL OR x.id IS NOT NULL) \
         AND ($3::uuid IS NULL OR s.report_id = $3) AND ($4::uuid IS NULL OR s.id = $4) \
     ORDER BY s.id DESC LIMIT $5";

#[derive(sqlx::FromRow)]
struct FromFlow {
    id: Uuid,
    flow: String,
    report_id: Uuid,
    title: String,
    report_owner: Option<Uuid>,
    owner_id: Option<Uuid>,
    node_id: Option<Uuid>,
    assignment_id: Option<Uuid>,
    data: Option<String>,
    stopped: bool,
}

/// The flows among what reaches the caller.
async fn from_flows(
    state: &Records,
    tx: &mut TenantTx<'_>,
    user: Uuid,
    report: Option<Uuid>,
    only: Option<Uuid>,
) -> Result<Vec<Got>, ApiError> {
    let failed = |error: sqlx::Error| internal(&error);
    let rows: Vec<FromFlow> = sqlx::query_as(SENT_BY_FLOWS)
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(report)
        .bind(only)
        .bind(MOST)
        .fetch_all(tx.conn())
        .await
        .map_err(failed)?;
    let mut out = Vec::new();
    for row in rows {
        // Without a run that is known, they are where they work.
        let owner = Owner {
            user: row.owner_id.unwrap_or_default(),
            node: row.node_id.unwrap_or_default(),
            assignment: row.assignment_id,
        };
        let reached = recipients::reached(tx, owner, &[Recipient::User(user)], 1).await;
        let Some(one) = reached.map_err(failed)?.into_iter().next() else {
            continue;
        };
        let about = Report {
            id: row.report_id,
            owner: row.report_owner,
        };
        out.push(Got {
            opens: recipients::opens(state, tx, &one, about).await?,
            origin: Origin::Flow(row.id, row.flow),
            report: row.report_id,
            title: row.title,
            owner: row.owner_id,
            data: if row.data.as_deref() == Some(Data::Copy.name()) {
                Data::Copy
            } else {
                Data::Own
            },
            stopped: row.stopped,
        });
    }
    // As for a schedule: own figures of a report they cannot open reach nobody. What they stopped
    // stays, so that they can take it back.
    out.retain(|got| got.opens || got.stopped || got.data == Data::Copy);
    Ok(out)
}

/// What reaches the caller: of one report, or the one schedule or flow `only`.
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
            report: schedule.report_id,
            title: schedule.title.clone(),
            owner: Some(schedule.owner_id),
            data: schedule.data(),
            origin: Origin::Schedule(Box::new(schedule)),
            stopped,
            opens,
        });
    }
    out.extend(from_flows(state, &mut tx, user, report, only).await?);
    Ok(out)
}

/// `report-subscription.v1` → `subscription`.
fn resource(state: &Records, user: Uuid, got: &Got, names: &BTreeMap<Uuid, Value>) -> Value {
    let (schedule, flow) = match &got.origin {
        Origin::Schedule(schedule) => (Some(schedule), None),
        Origin::Flow(_, flow) => (None, Some(flow)),
    };
    let report = got
        .opens
        .then(|| json!({"type": REPORTS, "id": state.wire_id(REPORTS, got.report)}));
    json!({
        "type": SUBSCRIPTIONS,
        "id": got.origin.id().to_string(),
        "attributes": {
            "reportTitle": got.opens.then_some(&got.title),
            "senderName": got.owner.and_then(|owner| names.get(&owner)),
            "flow": flow,
            "cron": schedule.map(|schedule| &schedule.cron),
            "timeZone": schedule.map(|schedule| &schedule.time_zone),
            "conditional": schedule.is_some_and(|schedule| schedule.what().condition.is_some()),
            "copy": got.data == Data::Copy,
            "mine": got.owner == Some(user),
            "stopped": got.stopped,
        },
        "relationships": {"report": {"data": report}},
    })
}

async fn names(state: &Records, identity: &Identity, got: &[Got]) -> Result<BTreeMap<Uuid, Value>, ApiError> {
    let owners: Vec<Uuid> = got.iter().filter_map(|got| got.owner).collect();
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
    let stored = match &one.origin {
        origin if stopped => store::stop(&mut tx, origin.id(), Some(user), None).await,
        Origin::Schedule(schedule) => store::resume(&mut tx, schedule, user).await,
        Origin::Flow(sender, _) => store::resume_sender(&mut tx, *sender, user).await,
    };
    stored.map_err(|error| internal(&error))?;
    commit(tx).await?;
    one.stopped = stopped;
    let names = names(state, &identity, &got).await?;
    let data = got.first().map(|one| resource(state, user, one, &names));
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}
