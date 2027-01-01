//! The slots of a schedule (kn-dev spec p11/06 R5, R8, R32): `report_schedule` on `core_jobs`' one
//! clock. A slot is a run's row and, when it goes, a place in the queue; nothing is read here.

use core_jobs::clock::{Skipped, Slots, Statements, Timetable};
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::TenantTx;
use kn_settings::{Settings, View};
use serde_json::Value;
use sqlx::types::Json;
use uuid::Uuid;

use super::{MAX_RUNS, turns};

/// The table `report_schedule` as the scheduler and the calendars' rescan hold it.
pub(crate) struct Reports {
    settings: Settings,
}

/// A due schedule.
#[derive(sqlx::FromRow)]
pub(crate) struct Row {
    #[sqlx(flatten)]
    slots: Slots,
    report_id: Uuid,
    owner_id: Uuid,
    node_id: Uuid,
    assignment_id: Option<Uuid>,
    data: String,
    confirmed: Option<Vec<u8>>,
    conditional: bool,
}

impl AsRef<Slots> for Row {
    fn as_ref(&self) -> &Slots {
        &self.slots
    }
}

/// A run to write.
pub(super) struct New<'a> {
    pub(super) schedule: Option<Uuid>,
    /// The flow it is of (kn-dev spec p11/07 R17).
    pub(super) sender: Option<Uuid>,
    pub(super) report: Uuid,
    pub(super) owner: Uuid,
    pub(super) node: Uuid,
    pub(super) assignment: Option<Uuid>,
    pub(super) slot: Option<Timestamp>,
    pub(super) conditional: bool,
    pub(super) data: &'a str,
    /// What the owner of a copy has agreed to (R23).
    pub(super) agreed: Option<&'a [u8]>,
    /// What the form of a test holds (R28), or what a flow sends.
    pub(super) request: Option<Value>,
}

/// Writes a run, or with `skipped` one that ended at once.
pub(super) async fn begin(tx: &mut TenantTx<'_>, new: &New<'_>, skipped: Option<&str>) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO report_schedule_run (id, tenant_id, schedule_id, report_id, owner_id, node_id, assignment_id, \
         slot, test, status, reason, conditional, data, request, agreed, going, sender_id) \
         VALUES ($2, $1, $3, $4, $5, $6, $7, timestamptz 'epoch' + $8::bigint * interval '1 microsecond', $9, \
         CASE WHEN $10::text IS NULL THEN 'running' ELSE 'skipped' END, $10, $11, $12, $13, $14, $10::text IS NULL, $15)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(new.schedule)
    .bind(new.report)
    .bind(new.owner)
    .bind(new.node)
    .bind(new.assignment)
    .bind(new.slot.map(Timestamp::as_microsecond))
    .bind(new.schedule.is_none() && new.sender.is_none())
    .bind(skipped)
    .bind(new.conditional)
    .bind(new.data)
    .bind(new.request.as_ref().map(Json))
    .bind(new.agreed)
    .bind(new.sender)
    .execute(tx.conn())
    .await?;
    Ok(id)
}

/// Whether `owner` has had as many runs in a day as they may (R32). Tests and flows are not counted.
pub(super) async fn over_limit(tx: &mut TenantTx<'_>, owner: Uuid, view: &View) -> Result<bool, sqlx::Error> {
    let most = i64::try_from(view.u64_or(MAX_RUNS, 200)).unwrap_or(i64::MAX);
    let used: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM report_schedule_run WHERE tenant_id = $1 AND owner_id = $2 AND schedule_id IS NOT NULL \
         AND status <> 'skipped' AND created_at > now() - interval '1 day'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(owner)
    .fetch_one(tx.conn())
    .await?;
    Ok(used >= most)
}

impl Row {
    fn opening(&self, slot: Timestamp) -> New<'_> {
        New {
            schedule: Some(self.slots.id),
            sender: None,
            report: self.report_id,
            owner: self.owner_id,
            node: self.node_id,
            assignment: self.assignment_id,
            slot: Some(slot),
            conditional: self.conditional,
            data: &self.data,
            agreed: self.confirmed.as_deref(),
            request: None,
        }
    }
}

/// Whether a run of the schedule `id` is still going.
pub(super) async fn is_going(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM report_schedule_run WHERE tenant_id = $1 AND schedule_id = $2 AND going)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_one(tx.conn())
    .await
}

impl Reports {
    pub(crate) fn new(settings: Settings) -> Self {
        Self { settings }
    }

    async fn view(&self, tx: &TenantTx<'_>) -> kn_jobs::Result<View> {
        let view = self.settings.tenant(tx.tenant()).await;
        view.map_err(|error| kn_jobs::JobError::Invalid(format!("the settings cannot be read: {error}")))
    }
}

impl Timetable for Reports {
    type Row = Row;

    const STATEMENTS: Statements = core_jobs::timetable_statements!(
        "report_schedule",
        "report_id, owner_id, node_id, assignment_id, data, confirmed, condition IS NOT NULL AS conditional"
    );
    const NAME: &'static str = "report schedule";

    fn in_progress<'a>(&'a self, tx: &'a mut TenantTx<'_>, row: &'a Row) -> BoxFuture<'a, kn_jobs::Result<bool>> {
        Box::pin(async move { Ok(is_going(tx, row.slots.id).await?) })
    }

    fn start<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        row: &'a Row,
        slot: Timestamp,
    ) -> BoxFuture<'a, kn_jobs::Result<bool>> {
        Box::pin(async move {
            let view = self.view(tx).await?;
            if over_limit(tx, row.owner_id, &view).await? {
                begin(tx, &row.opening(slot), Some("limitReached")).await?;
                return Ok(false);
            }
            begin(tx, &row.opening(slot), None).await?;
            turns::ensure(tx, &view, None).await?;
            Ok(true)
        })
    }

    fn skip<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        row: &'a Row,
        slot: Timestamp,
        why: Skipped,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        let reason = match why {
            // Never asked for: a missed slot is made up for by one run.
            Skipped::Missed | Skipped::Overlap => "overlap",
            Skipped::NonWorkingDay => "nonWorkingDay",
        };
        Box::pin(async move {
            begin(tx, &row.opening(slot), Some(reason)).await?;
            Ok(())
        })
    }

    fn undefined<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        row: &'a Row,
        slot: Timestamp,
        _detail: &'a str,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            begin(tx, &row.opening(slot), Some("calendarUndefined")).await?;
            Ok(())
        })
    }

    /// A run whose job was lost goes on here.
    fn upkeep<'a>(&'a self, tx: &'a mut TenantTx<'_>) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            if turns::stands(tx).await? {
                let view = self.view(tx).await?;
                turns::ensure(tx, &view, None).await?;
            }
            Ok(())
        })
    }
}
