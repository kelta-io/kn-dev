//! An in-memory [`Store`] built from the shared vectors' calendars, counting its queries.

use jiff::civil::Date;
use serde_json::Value;
use uuid::Uuid;

use crate::model::{Anchor, Calendar, CutoffRule, DayKind, Exception, Roll, Schedule, Unit, WorkRule};
use crate::{Store, StoreError, tz};

/// The fixtures of `kn-protocol/schemas/calendars/vectors.json`.
pub(crate) const VECTORS: &str = include_str!("../../../../schemas/calendars/vectors.json");

/// The in-memory rows.
#[derive(Default)]
pub(crate) struct Fake {
    pub(crate) calendars: Vec<Calendar>,
    pub(crate) rules: Vec<WorkRule>,
    pub(crate) schedules: Vec<Schedule>,
    pub(crate) cutoffs: Vec<CutoffRule>,
    pub(crate) days: Vec<Exception>,
    /// How many times `days` was asked, with the window.
    pub(crate) day_queries: Vec<(Date, Date)>,
    /// How many times `rows` was asked.
    pub(crate) row_queries: usize,
}

fn date(value: &Value) -> Date {
    value.as_str().expect("date string").parse().expect("date")
}

fn opt_date(value: Option<&Value>) -> Option<Date> {
    value.filter(|v| !v.is_null()).map(date)
}

impl Fake {
    /// Builds the fixtures of the shared vectors.
    pub(crate) fn from_vectors() -> (Self, Value) {
        let vectors: Value = serde_json::from_str(VECTORS).expect("vectors parse");
        let mut fake = Self::default();
        let list = vectors["calendars"].as_array().expect("calendars").clone();
        let ids: Vec<(String, Uuid)> = list
            .iter()
            .map(|c| (c["key"].as_str().expect("key").to_owned(), Uuid::now_v7()))
            .collect();
        let id_of = |key: &str| {
            ids.iter()
                .find(|(k, _)| k == key)
                .map(|(_, id)| *id)
                .expect("known calendar")
        };
        for calendar in &list {
            let key = calendar["key"].as_str().expect("key");
            let id = id_of(key);
            let zone_name = calendar["timeZone"].as_str().expect("zone");
            fake.calendars.push(Calendar {
                id,
                key: key.to_owned(),
                zone: tz::zone(zone_name).expect("zone"),
                time_zone: zone_name.to_owned(),
                parent: calendar.get("parent").and_then(Value::as_str).map(id_of),
                active: true,
            });
            for rule in calendar.get("rules").and_then(Value::as_array).into_iter().flatten() {
                fake.rules.push(WorkRule {
                    calendar: id,
                    from: date(&rule["from"]),
                    to: opt_date(rule.get("to")),
                    work_days: WorkRule::bits(
                        rule["workDays"]
                            .as_array()
                            .expect("days")
                            .iter()
                            .map(|d| d.as_u64().expect("day") as u8),
                    ),
                });
            }
            for day in calendar.get("days").and_then(Value::as_array).into_iter().flatten() {
                fake.days.push(Exception {
                    calendar: id,
                    date: date(&day["date"]),
                    kind: if day["kind"] == "HOLIDAY" {
                        DayKind::Holiday
                    } else {
                        DayKind::Working
                    },
                });
            }
            for s in calendar
                .get("schedules")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                fake.schedules.push(Schedule {
                    calendar: id,
                    key: s["key"].as_str().expect("key").to_owned(),
                    from: date(&s["from"]),
                    to: opt_date(s.get("to")),
                    unit: Unit::parse(s["unit"].as_str().expect("unit")).expect("unit"),
                    every: i32::try_from(s["every"].as_i64().expect("every")).expect("every"),
                    anchor: date(&s["anchorDate"]),
                    days_of_month: s
                        .get("daysOfMonth")
                        .and_then(Value::as_array)
                        .map(|d| d.iter().map(|d| d.as_u64().expect("day") as u8).collect())
                        .unwrap_or_default(),
                });
            }
            for c in calendar
                .get("cutoffRules")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                fake.cutoffs.push(CutoffRule {
                    calendar: id,
                    key: c["key"].as_str().expect("key").to_owned(),
                    from: date(&c["from"]),
                    to: opt_date(c.get("to")),
                    schedule: c.get("schedule").and_then(Value::as_str).map(str::to_owned),
                    anchor: Anchor::parse(c["anchor"].as_str().expect("anchor")).expect("anchor"),
                    offset: i32::try_from(c["offsetWorkingDays"].as_i64().expect("offset")).expect("offset"),
                    roll: c
                        .get("roll")
                        .and_then(Value::as_str)
                        .and_then(Roll::parse)
                        .unwrap_or_default(),
                    local_time: tz::parse_time(c.get("localTime").and_then(Value::as_str).unwrap_or("23:59:59"))
                        .expect("time"),
                });
            }
        }
        (fake, vectors)
    }
}

impl Store for Fake {
    async fn calendar_by_key(&mut self, key: &str) -> Result<Option<Calendar>, StoreError> {
        Ok(self.calendars.iter().find(|c| c.key == key).cloned())
    }

    async fn calendar_by_id(&mut self, id: Uuid) -> Result<Option<Calendar>, StoreError> {
        Ok(self.calendars.iter().find(|c| c.id == id).cloned())
    }

    async fn rows(
        &mut self,
        calendars: &[Uuid],
    ) -> Result<(Vec<WorkRule>, Vec<Schedule>, Vec<CutoffRule>), StoreError> {
        self.row_queries += 1;
        Ok((
            self.rules
                .iter()
                .filter(|r| calendars.contains(&r.calendar))
                .cloned()
                .collect(),
            self.schedules
                .iter()
                .filter(|r| calendars.contains(&r.calendar))
                .cloned()
                .collect(),
            self.cutoffs
                .iter()
                .filter(|r| calendars.contains(&r.calendar))
                .cloned()
                .collect(),
        ))
    }

    async fn days(&mut self, calendars: &[Uuid], from: Date, to: Date) -> Result<Vec<Exception>, StoreError> {
        self.day_queries.push((from, to));
        Ok(self
            .days
            .iter()
            .filter(|d| calendars.contains(&d.calendar) && from <= d.date && d.date <= to)
            .copied()
            .collect())
    }
}
