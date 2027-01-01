//! The rows of a schedule (migration `0453_report_schedules.sql`), and a schedule as its owner reads
//! it.

use std::collections::BTreeMap;

use core_api::error::{ApiError, Context};
use core_reporting::condition::Condition;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use sqlx::types::Json;
use uuid::Uuid;

use super::super::extension::person;
use super::super::rules::REPORTS;
use super::super::{Records, internal};
use super::form::{Attach, Data, Form, Recipient, What};
use super::{SCHEDULES, no_schedule, wire_time};

/// A schedule with the title of its report.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(super) struct Schedule {
    pub(super) id: Uuid,
    pub(super) report_id: Uuid,
    pub(super) owner_id: Uuid,
    pub(super) node_id: Uuid,
    pub(super) assignment_id: Option<Uuid>,
    name: Option<String>,
    pub(super) active: bool,
    pub(super) cron: String,
    pub(super) time_zone: String,
    calendar: Option<String>,
    on_non_working_day: String,
    parameters: Json<Map<String, Value>>,
    condition: Option<Json<Condition>>,
    channels: Vec<String>,
    attach: Json<Vec<Attach>>,
    summary: bool,
    data: String,
    pub(super) confirmed: Option<Vec<u8>>,
    pub(super) paused_reason: Option<String>,
    pub(super) title: String,
    pub(super) report_owner: Option<Uuid>,
    next_run_at: Option<String>,
    last_run_at: Option<String>,
    last_result: Option<String>,
    created_at: String,
    updated_at: String,
}

macro_rules! schedule_where {
    ($condition:literal) => {
        concat!(
            "SELECT s.id, s.report_id, s.owner_id, s.node_id, s.assignment_id, s.name, s.active, s.cron, \
             s.time_zone, s.calendar, s.on_non_working_day, s.parameters, s.condition, s.channels, s.attach, \
             s.summary, s.data, s.confirmed, s.paused_reason, r.display_name AS title, \
             r.owner_id AS report_owner, ",
            wire_time!("s.next_run_at"),
            " AS next_run_at, ",
            wire_time!("l.created_at"),
            " AS last_run_at, l.status AS last_result, ",
            wire_time!("s.created_at"),
            " AS created_at, ",
            wire_time!("s.updated_at"),
            " AS updated_at \
             FROM report_schedule s JOIN report r ON r.tenant_id = s.tenant_id AND r.id = s.report_id \
             LEFT JOIN LATERAL (SELECT n.created_at, n.status FROM report_schedule_run n \
                 WHERE n.tenant_id = s.tenant_id AND n.schedule_id = s.id \
                 ORDER BY n.created_at DESC, n.id DESC LIMIT 1) l ON true \
             WHERE s.tenant_id = $1 AND ",
            $condition
        )
    };
}

impl Schedule {
    pub(super) fn data(&self) -> Data {
        if self.data == "copy" { Data::Copy } else { Data::Own }
    }

    pub(super) fn what(&self) -> What {
        What {
            time_zone: self.time_zone.clone(),
            parameters: self.parameters.0.clone(),
            condition: self.condition.as_ref().map(|condition| condition.0.clone()),
            channels: self.channels.clone(),
            attach: self.attach.0.clone(),
            summary: self.summary,
        }
    }

    /// What its owner would have written.
    pub(super) fn form(&self, recipients: Vec<Recipient>) -> Form {
        Form {
            name: self.name.clone(),
            cron: self.cron.clone(),
            time_zone: self.time_zone.clone(),
            calendar: self.calendar.clone(),
            on_non_working_day: self.on_non_working_day.clone(),
            what: self.what(),
            data: self.data(),
            recipients,
            active: self.active,
        }
    }

    pub(super) fn is_stopped(&self) -> bool {
        self.paused_reason.as_deref() == Some("stoppedByAdmin")
    }

    /// `report-schedule.v1` → `schedule`.
    pub(super) fn resource(&self, state: &Records, ctx: &Context, named: &[Named]) -> Value {
        let id = self.id.to_string();
        json!({
            "type": SCHEDULES,
            "id": id,
            "attributes": {
                "name": self.name,
                "cron": self.cron,
                "timeZone": self.time_zone,
                "calendar": self.calendar,
                "onNonWorkingDay": self.on_non_working_day,
                "parameters": self.parameters.0,
                "condition": self.condition.as_ref().map(|condition| &condition.0),
                "channels": self.channels,
                "attach": self.attach.0,
                "summary": self.summary,
                "data": self.data,
                "recipients": named.iter().map(|named| named.json(state)).collect::<Vec<_>>(),
                "active": self.active,
                "pausedReason": self.paused_reason,
                "nextRunAt": self.next_run_at.as_ref().filter(|_| self.active),
                "lastRunAt": self.last_run_at,
                "lastResult": self.last_result,
                "reportTitle": self.title,
                "createdAt": self.created_at,
                "updatedAt": self.updated_at,
            },
            "relationships": {
                "report": {"data": {"type": REPORTS, "id": state.wire_id(REPORTS, self.report_id)}},
            },
            "links": {"self": ctx.links.path(&[SCHEDULES, id.as_str()])},
        })
    }
}

/// The schedule `id`, whoever's it is: for the platform's own work.
pub(super) async fn any(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Schedule>, sqlx::Error> {
    sqlx::query_as(schedule_where!("s.id = $2"))
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// `user`'s own schedule `id`: anyone else's is not there (R1).
pub(super) async fn own(tx: &mut TenantTx<'_>, id: Uuid, user: Uuid) -> Result<Schedule, ApiError> {
    any(tx, id)
        .await
        .map_err(|error| internal(&error))?
        .filter(|schedule| schedule.owner_id == user)
        .ok_or_else(no_schedule)
}

/// `user`'s own schedules, of one report or of all, newest first; and how many there are.
pub(super) async fn all(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    report: Option<Uuid>,
    page: (i64, i64),
) -> Result<(Vec<Schedule>, i64), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let total = sqlx::query_scalar(
        "SELECT count(*) FROM report_schedule WHERE tenant_id = $1 AND owner_id = $2 \
         AND ($3::uuid IS NULL OR report_id = $3)",
    )
    .bind(tenant)
    .bind(user)
    .bind(report)
    .fetch_one(tx.conn())
    .await?;
    let rows = sqlx::query_as(schedule_where!(
        "s.owner_id = $2 AND ($3::uuid IS NULL OR s.report_id = $3) \
         ORDER BY s.created_at DESC, s.id DESC OFFSET $4 LIMIT $5"
    ))
    .bind(tenant)
    .bind(user)
    .bind(report)
    .bind(page.0)
    .bind(page.1)
    .fetch_all(tx.conn())
    .await?;
    Ok((rows, total))
}

/// One of whom a schedule names, with the name to show.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(super) struct Named {
    schedule_id: Uuid,
    user_id: Option<Uuid>,
    profile_id: Option<Uuid>,
    node_id: Option<Uuid>,
    include_below: bool,
    address: Option<String>,
    chat: Option<String>,
    first_name: Option<String>,
    last_name: Option<String>,
    email: Option<String>,
    other: Option<String>,
    stopped: bool,
}

/// Whether the stop `x` is of the schedule `$schedule` of `$owner` for `$report`, or of one of theirs
/// that was gone when this one was `$made` (R19).
macro_rules! stop_of {
    ($schedule:literal, $owner:literal, $report:literal, $made:literal) => {
        concat!(
            "(x.schedule_id = ",
            $schedule,
            " OR (x.owner_id = ",
            $owner,
            " AND x.report_id = ",
            $report,
            " AND EXISTS (SELECT 1 FROM report_schedule_gone g WHERE g.tenant_id = $1 AND g.id = x.schedule_id \
              AND g.created_at <= ",
            $made,
            ")))"
        )
    };
}

/// The recipients of the schedules `ids`, in their own order.
pub(super) async fn named(tx: &mut TenantTx<'_>, ids: &[Uuid]) -> Result<BTreeMap<Uuid, Vec<Named>>, sqlx::Error> {
    let rows: Vec<Named> = sqlx::query_as(concat!(
        "SELECT c.schedule_id, c.user_id, c.profile_id, c.node_id, c.include_below, c.address, c.chat, \
         u.first_name, u.last_name, u.email, coalesce(p.name, n.name) AS other, \
         ",
        // `address_hash`, in SQL.
        "EXISTS (SELECT 1 FROM report_delivery_stop x WHERE x.tenant_id = $1 AND (x.user_id = c.user_id \
         OR x.address_hash = sha256(uuid_send(c.tenant_id) || convert_to(c.address, 'UTF8'))) AND ",
        stop_of!("s.id", "s.owner_id", "s.report_id", "s.created_at"),
        ") AS stopped \
         FROM report_schedule_recipient c \
         JOIN report_schedule s ON s.tenant_id = c.tenant_id AND s.id = c.schedule_id \
         LEFT JOIN platform_user u ON u.tenant_id = c.tenant_id AND u.id = c.user_id AND u.status <> 'ANONYMIZED' \
         LEFT JOIN profile p ON p.tenant_id = c.tenant_id AND p.id = c.profile_id \
         LEFT JOIN org_node n ON n.tenant_id = c.tenant_id AND n.id = c.node_id \
         WHERE c.tenant_id = $1 AND c.schedule_id = ANY($2) ORDER BY c.schedule_id, c.position, c.id"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(ids)
    .fetch_all(tx.conn())
    .await?;
    let mut out: BTreeMap<Uuid, Vec<Named>> = BTreeMap::new();
    for row in rows {
        out.entry(row.schedule_id).or_default().push(row);
    }
    Ok(out)
}

impl Named {
    pub(super) fn recipient(&self) -> Option<Recipient> {
        Some(match (self.user_id, self.profile_id, self.node_id) {
            (Some(id), _, _) => Recipient::User(id),
            (_, Some(id), _) => Recipient::Profile(id),
            (_, _, Some(id)) => Recipient::Node {
                id,
                below: self.include_below,
            },
            _ => match (&self.address, &self.chat) {
                (Some(address), _) => Recipient::Address(address.clone()),
                (_, Some(chat)) => Recipient::Chat(chat.clone()),
                _ => return None,
            },
        })
    }

    fn json(&self, state: &Records) -> Value {
        match self.recipient() {
            Some(Recipient::User(id)) => {
                let name = person(
                    self.first_name.as_deref(),
                    self.last_name.as_deref(),
                    self.email.as_deref(),
                );
                let mut out = json!({"kind": "user", "id": state.wire_id("users", id), "name": name});
                if self.stopped {
                    out["stopped"] = json!(true);
                }
                out
            }
            Some(Recipient::Profile(id)) => {
                json!({"kind": "profile", "id": state.wire_id("profiles", id), "name": self.other})
            }
            Some(Recipient::Node { id, below }) => json!({
                "kind": "node", "id": state.wire_id("org-nodes", id), "includeBelow": below, "name": self.other,
            }),
            Some(Recipient::Address(address)) => {
                let mut out = json!({"kind": "address", "address": address, "name": address});
                if self.stopped {
                    out["stopped"] = json!(true);
                }
                out
            }
            Some(Recipient::Chat(target)) => json!({"kind": "chat", "target": target, "name": target}),
            None => Value::Null,
        }
    }
}

/// The recipients of the schedule `id` as it names them.
pub(super) async fn recipients(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Vec<Recipient>, sqlx::Error> {
    let named = named(tx, &[id]).await?;
    Ok(named
        .into_values()
        .flatten()
        .filter_map(|named| named.recipient())
        .collect())
}

/// Where and for whom a new schedule is.
pub(super) struct Place {
    pub(super) report: Uuid,
    pub(super) owner: Uuid,
    pub(super) node: Uuid,
    pub(super) assignment: Option<Uuid>,
}

/// What a save stores beside what the owner wrote.
pub(super) struct Kept<'a> {
    pub(super) form: &'a Form,
    /// The hash of what a copy's owner agreed to (R23).
    pub(super) confirmed: Option<Vec<u8>>,
    /// Why it does not run; its `active` follows.
    pub(super) paused: Option<&'a str>,
    pub(super) next: Option<jiff::Timestamp>,
}

/// Stores a new schedule; `false` when its report is gone.
pub(super) async fn insert(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    place: &Place,
    kept: &Kept<'_>,
) -> Result<bool, sqlx::Error> {
    let stored = sqlx::query(
        "INSERT INTO report_schedule (id, tenant_id, report_id, owner_id, node_id, assignment_id, active, cron, \
         time_zone, channels, paused_reason) \
         SELECT $2, $1, id, $4, $5, $6, false, '@daily', 'UTC', ARRAY['email'], 'byOwner' \
         FROM report WHERE tenant_id = $1 AND id = $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(place.report)
    .bind(place.owner)
    .bind(place.node)
    .bind(place.assignment)
    .execute(tx.conn())
    .await?;
    if stored.rows_affected() == 0 {
        return Ok(false);
    }
    update(tx, id, kept).await?;
    Ok(true)
}

/// Writes all an owner may say over the row, and whom it names.
pub(super) async fn update(tx: &mut TenantTx<'_>, id: Uuid, kept: &Kept<'_>) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let form = kept.form;
    sqlx::query(
        "UPDATE report_schedule SET name = $3, active = $4, paused_reason = $5, \
         failures = CASE WHEN $4 AND NOT active THEN 0 ELSE failures END, cron = $6, time_zone = $7, calendar = $8, \
         on_non_working_day = $9, next_run_at = timestamptz 'epoch' + $10::bigint * interval '1 microsecond', \
         parameters = $11, condition = $12, channels = $13, attach = $14, summary = $15, data = $16, confirmed = $17, \
         updated_at = now() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(id)
    .bind(&form.name)
    .bind(kept.paused.is_none())
    .bind(kept.paused)
    .bind(&form.cron)
    .bind(&form.time_zone)
    .bind(&form.calendar)
    .bind(&form.on_non_working_day)
    .bind(kept.next.map(jiff::Timestamp::as_microsecond))
    .bind(Json(&form.what.parameters))
    .bind(form.what.condition.as_ref().map(Json))
    .bind(&form.what.channels)
    .bind(Json(&form.what.attach))
    .bind(form.what.summary)
    .bind(form.data.name())
    .bind(kept.confirmed.as_deref())
    .execute(tx.conn())
    .await?;
    sqlx::query("DELETE FROM report_schedule_recipient WHERE tenant_id = $1 AND schedule_id = $2")
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?;
    for (position, recipient) in form.recipients.iter().enumerate() {
        let (mut user, mut profile, mut node, mut below) = (None, None, None, false);
        let (mut address, mut chat) = (None, None);
        match recipient {
            Recipient::User(id) => user = Some(*id),
            Recipient::Profile(id) => profile = Some(*id),
            Recipient::Node { id, below: is_below } => (node, below) = (Some(*id), *is_below),
            Recipient::Address(text) => address = Some(text),
            Recipient::Chat(text) => chat = Some(text),
        }
        sqlx::query(
            "INSERT INTO report_schedule_recipient (id, tenant_id, schedule_id, position, user_id, profile_id, \
             node_id, include_below, address, chat) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(id)
        .bind(i32::try_from(position).unwrap_or(i32::MAX))
        .bind(user)
        .bind(profile)
        .bind(node)
        .bind(below)
        .bind(address)
        .bind(chat)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

/// Pauses the schedule `id` because of `why`; `false` when it was paused already.
pub(super) async fn pause(tx: &mut TenantTx<'_>, id: Uuid, why: &str) -> Result<bool, sqlx::Error> {
    let paused = sqlx::query(
        "UPDATE report_schedule SET active = false, paused_reason = $3, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND active",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(why)
    .execute(tx.conn())
    .await?;
    Ok(paused.rows_affected() == 1)
}

/// An outside address as a stop keeps it: one workspace's hash says nothing in another.
pub(super) fn address_hash(tenant: Uuid, address: &str) -> Vec<u8> {
    let mut digest = Sha256::new();
    digest.update(tenant.as_bytes());
    digest.update(address.to_ascii_lowercase().as_bytes());
    digest.finalize().to_vec()
}

/// Whether the recipient stopped the schedule (R19).
pub(super) async fn is_stopped(
    tx: &mut TenantTx<'_>,
    schedule: &Schedule,
    user: Option<Uuid>,
    address: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM report_schedule s JOIN report_delivery_stop x ON x.tenant_id = s.tenant_id \
         WHERE s.tenant_id = $1 AND s.id = $4 AND (x.user_id = $2 OR x.address_hash = $3) AND ",
        stop_of!("s.id", "s.owner_id", "s.report_id", "s.created_at"),
        ")"
    ))
    .bind(tenant)
    .bind(user)
    .bind(address.map(|address| address_hash(tenant, address)))
    .bind(schedule.id)
    .fetch_one(tx.conn())
    .await
}

/// Whether `user` stopped the flow `sender` (kn-dev spec p11/07 R17b).
pub(super) async fn is_sender_stopped(
    tx: &mut TenantTx<'_>,
    sender: Uuid,
    user: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM report_delivery_stop WHERE tenant_id = $1 AND schedule_id = $2 AND user_id = $3)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(sender)
    .bind(user)
    .fetch_one(tx.conn())
    .await
}

/// The sender of the flow `flow` and `report`: made at its first message, and the same ever after.
pub(super) async fn sender(tx: &mut TenantTx<'_>, flow: &str, report: Uuid) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO report_flow_sender (id, tenant_id, flow, report_id) VALUES ($2, $1, $3, $4) \
         ON CONFLICT (tenant_id, flow, report_id) DO UPDATE SET flow = excluded.flow RETURNING id",
    )
    .bind(tx.tenant().as_uuid())
    .bind(Uuid::now_v7())
    .bind(flow)
    .bind(report)
    .fetch_one(tx.conn())
    .await
}

/// Takes back the stop of `user` of the flow `sender`.
pub(super) async fn resume_sender(tx: &mut TenantTx<'_>, sender: Uuid, user: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM report_delivery_stop WHERE tenant_id = $1 AND schedule_id = $2 AND user_id = $3")
        .bind(tx.tenant().as_uuid())
        .bind(sender)
        .bind(user)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Deletes the schedule `id` of `owner` and its runs, and keeps what a stop of it needs; `false` when
/// they have none such.
pub(super) async fn delete(tx: &mut TenantTx<'_>, id: Uuid, owner: Uuid) -> Result<bool, sqlx::Error> {
    let gone = sqlx::query(
        "WITH gone AS (DELETE FROM report_schedule WHERE tenant_id = $1 AND id = $2 AND owner_id = $3 \
         RETURNING id, tenant_id, report_id, owner_id) \
         INSERT INTO report_schedule_gone (id, tenant_id, report_id, owner_id) \
         SELECT id, tenant_id, report_id, owner_id FROM gone",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(owner)
    .execute(tx.conn())
    .await?;
    Ok(gone.rows_affected() == 1)
}

/// Stops the schedule `id`, also when it is gone, or the flow with the sender `id`, for one recipient,
/// once.
pub(super) async fn stop(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    user: Option<Uuid>,
    address: Option<&str>,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO report_delivery_stop (id, tenant_id, schedule_id, report_id, owner_id, user_id, address_hash) \
         SELECT $3, $1, s.id, s.report_id, s.owner_id, $4, $5 FROM ( \
             SELECT id, report_id, owner_id FROM report_schedule WHERE tenant_id = $1 AND id = $2 \
             UNION ALL \
             SELECT id, report_id, owner_id FROM report_schedule_gone WHERE tenant_id = $1 AND id = $2 \
             UNION ALL \
             SELECT id, report_id, NULL FROM report_flow_sender WHERE tenant_id = $1 AND id = $2) s \
         ON CONFLICT DO NOTHING",
    )
    .bind(tenant)
    .bind(id)
    .bind(Uuid::now_v7())
    .bind(user)
    .bind(address.map(|address| address_hash(tenant, address)))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Takes back the stop of `user`, an earlier one for the same owner and report too.
pub(super) async fn resume(tx: &mut TenantTx<'_>, schedule: &Schedule, user: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(concat!(
        "DELETE FROM report_delivery_stop x USING report_schedule s \
         WHERE s.tenant_id = $1 AND s.id = $3 AND x.tenant_id = $1 AND x.user_id = $2 AND ",
        stop_of!("s.id", "s.owner_id", "s.report_id", "s.created_at")
    ))
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .bind(schedule.id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Writes only whether it runs, and its name.
pub(super) async fn say(tx: &mut TenantTx<'_>, id: Uuid, kept: &Kept<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE report_schedule SET name = $3, active = $4, paused_reason = $5, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(&kept.form.name)
    .bind(kept.paused.is_none())
    .bind(kept.paused)
    .execute(tx.conn())
    .await?;
    Ok(())
}
