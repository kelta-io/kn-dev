//! The Postgres [`Store`]: one `TenantTx`, the five calendar tables (spec p10/20 R16).
//!
//! Dates travel as text (`to_char`) and parse with `jiff`, so the crate needs no second date
//! library. Every query names the tenant beside row security, as the other stores do.

use jiff::civil::Date;
use kn_db::TenantTx;
use sqlx::Row as _;
use uuid::Uuid;

use crate::eval::{Store, StoreError};
use crate::model::{Anchor, Calendar, CutoffRule, DayKind, Exception, Roll, Schedule, Unit, WorkRule};
use crate::tz;

/// A [`Store`] over a request's transaction.
pub struct PgStore<'a, 'tx> {
    tx: &'a mut TenantTx<'tx>,
}

impl<'a, 'tx> PgStore<'a, 'tx> {
    /// Reads through `tx`.
    pub fn new(tx: &'a mut TenantTx<'tx>) -> Self {
        Self { tx }
    }
}

fn date(text: &str) -> Result<Date, StoreError> {
    text.parse::<Date>()
        .map_err(|e| StoreError::from(format!("stored date {text}: {e}")))
}

fn optional_date(text: Option<String>) -> Result<Option<Date>, StoreError> {
    text.as_deref().map(date).transpose()
}

fn calendar(row: &sqlx::postgres::PgRow) -> Result<Calendar, StoreError> {
    let time_zone: String = row.try_get("time_zone")?;
    let zone = tz::zone(&time_zone).ok_or_else(|| StoreError::from(format!("stored time zone {time_zone}")))?;
    Ok(Calendar {
        id: row.try_get("id")?,
        key: row.try_get("key")?,
        zone,
        time_zone,
        parent: row.try_get("parent_id")?,
        active: row.try_get("active")?,
    })
}

impl Store for PgStore<'_, '_> {
    async fn calendar_by_key(&mut self, key: &str) -> Result<Option<Calendar>, StoreError> {
        let row =
            sqlx::query("SELECT id, key, time_zone, parent_id, active FROM calendar WHERE tenant_id = $1 AND key = $2")
                .bind(self.tx.tenant().as_uuid())
                .bind(key)
                .fetch_optional(self.tx.conn())
                .await?;
        row.as_ref().map(calendar).transpose()
    }

    async fn calendar_by_id(&mut self, id: Uuid) -> Result<Option<Calendar>, StoreError> {
        let row =
            sqlx::query("SELECT id, key, time_zone, parent_id, active FROM calendar WHERE tenant_id = $1 AND id = $2")
                .bind(self.tx.tenant().as_uuid())
                .bind(id)
                .fetch_optional(self.tx.conn())
                .await?;
        row.as_ref().map(calendar).transpose()
    }

    async fn rows(
        &mut self,
        calendars: &[Uuid],
    ) -> Result<(Vec<WorkRule>, Vec<Schedule>, Vec<CutoffRule>), StoreError> {
        let tenant = self.tx.tenant().as_uuid();
        let mut work = Vec::new();
        let rules = sqlx::query(
            "SELECT calendar_id, to_char(effective_from, 'YYYY-MM-DD') AS f, to_char(effective_to, 'YYYY-MM-DD') AS t, work_days \
             FROM calendar_rule WHERE tenant_id = $1 AND calendar_id = ANY($2) ORDER BY effective_from"
        )
        .bind(tenant)
        .bind(calendars)
        .fetch_all(self.tx.conn())
        .await?;
        for row in rules {
            let days: serde_json::Value = row.try_get("work_days")?;
            let bits = WorkRule::bits(
                days.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| d.as_u64().and_then(|d| u8::try_from(d).ok())),
            );
            work.push(WorkRule {
                calendar: row.try_get("calendar_id")?,
                from: date(&row.try_get::<String, _>("f")?)?,
                to: optional_date(row.try_get("t")?)?,
                work_days: bits,
            });
        }

        let mut schedules = Vec::new();
        let rows = sqlx::query(
            "SELECT calendar_id, key, to_char(effective_from, 'YYYY-MM-DD') AS f, to_char(effective_to, 'YYYY-MM-DD') AS t, \
                    unit, every, to_char(anchor_date, 'YYYY-MM-DD') AS a, days_of_month \
             FROM period_schedule WHERE tenant_id = $1 AND calendar_id = ANY($2) ORDER BY key, effective_from"
        )
        .bind(tenant)
        .bind(calendars)
        .fetch_all(self.tx.conn())
        .await?;
        for row in rows {
            let unit: String = row.try_get("unit")?;
            let days: serde_json::Value = row.try_get("days_of_month")?;
            schedules.push(Schedule {
                calendar: row.try_get("calendar_id")?,
                key: row.try_get("key")?,
                from: date(&row.try_get::<String, _>("f")?)?,
                to: optional_date(row.try_get("t")?)?,
                unit: Unit::parse(&unit).ok_or_else(|| StoreError::from(format!("stored unit {unit}")))?,
                every: row.try_get("every")?,
                anchor: date(&row.try_get::<String, _>("a")?)?,
                days_of_month: days
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| d.as_u64().and_then(|d| u8::try_from(d).ok()))
                    .collect(),
            });
        }

        let mut cutoffs = Vec::new();
        let rows = sqlx::query(
            "SELECT calendar_id, key, to_char(effective_from, 'YYYY-MM-DD') AS f, to_char(effective_to, 'YYYY-MM-DD') AS t, \
                    schedule, anchor, offset_working_days, roll, local_time \
             FROM cutoff_rule WHERE tenant_id = $1 AND calendar_id = ANY($2) ORDER BY key, effective_from"
        )
        .bind(tenant)
        .bind(calendars)
        .fetch_all(self.tx.conn())
        .await?;
        for row in rows {
            let anchor: String = row.try_get("anchor")?;
            let roll: String = row.try_get("roll")?;
            let time: String = row.try_get("local_time")?;
            cutoffs.push(CutoffRule {
                calendar: row.try_get("calendar_id")?,
                key: row.try_get("key")?,
                from: date(&row.try_get::<String, _>("f")?)?,
                to: optional_date(row.try_get("t")?)?,
                schedule: row.try_get("schedule")?,
                anchor: Anchor::parse(&anchor).ok_or_else(|| StoreError::from(format!("stored anchor {anchor}")))?,
                offset: row.try_get("offset_working_days")?,
                roll: Roll::parse(&roll).ok_or_else(|| StoreError::from(format!("stored roll {roll}")))?,
                local_time: tz::parse_time(&time).ok_or_else(|| StoreError::from(format!("stored time {time}")))?,
            });
        }
        Ok((work, schedules, cutoffs))
    }

    async fn days(&mut self, calendars: &[Uuid], from: Date, to: Date) -> Result<Vec<Exception>, StoreError> {
        let rows = sqlx::query(
            "SELECT calendar_id, to_char(calendar_date, 'YYYY-MM-DD') AS d, kind FROM calendar_day \
             WHERE tenant_id = $1 AND calendar_id = ANY($2) AND calendar_date BETWEEN $3::date AND $4::date",
        )
        .bind(self.tx.tenant().as_uuid())
        .bind(calendars)
        .bind(from.to_string())
        .bind(to.to_string())
        .fetch_all(self.tx.conn())
        .await?;
        rows.iter()
            .map(|row| {
                let kind: String = row.try_get("kind")?;
                Ok(Exception {
                    calendar: row.try_get("calendar_id")?,
                    date: date(&row.try_get::<String, _>("d")?)?,
                    kind: if kind == "WORKING" {
                        DayKind::Working
                    } else {
                        DayKind::Holiday
                    },
                })
            })
            .collect()
    }
}
