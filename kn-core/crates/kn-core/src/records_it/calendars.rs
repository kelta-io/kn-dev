//! Kn-dev spec p10/20 on migrated PostgreSQL: the calendar collections' rules, the range keys the
//! migration names, the rescan job and the scheduler's slot arithmetic (R1–R9, R21–R24).

use core_calendars::slots::OnNonWorkingDay;
use core_jobs::scheduler::Scheduler;
use jiff::Timestamp;

use super::jobs::{job, runs, settings, tenants};
use super::*;

async fn calendar(h: &Harness, key: &str, parent: Option<&str>) -> String {
    let attributes = json!({"key": key, "displayName": key, "timeZone": "Europe/Amsterdam"});
    let doc = linked(attributes, &[("parent", "calendars", parent)]);
    h.create_document("calendars", doc).await["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn rule(h: &Harness, calendar: &str, from: &str, to: Option<&str>) -> (StatusCode, Value) {
    let mut attributes = json!({"effectiveFrom": from, "workDays": [1, 2, 3, 4, 5]});
    if let Some(to) = to {
        attributes["effectiveTo"] = json!(to);
    }
    h.call(
        Method::POST,
        "calendar-rules",
        Some(linked(attributes, &[("calendar", "calendars", Some(calendar))])),
    )
    .await
}

async fn scheduler(h: &Harness) -> Scheduler {
    core_jobs::engine::scheduler(h.db.clone(), tenants(h).await, settings(h).await)
}

/// The migration hardcodes each range key's constraint name; they are the names the DDL computes.
#[test]
fn migration_range_key_names_are_the_computed_ones() {
    let sql = include_str!("../../migrations/0280_calendars.sql");
    for (table, key) in [
        ("calendar_rule", vec!["calendar"]),
        ("period_schedule", vec!["calendar", "key"]),
        ("cutoff_rule", vec!["calendar", "key"]),
    ] {
        let columns: Vec<String> = key
            .iter()
            .map(|k| format!("{k}{}", if *k == "calendar" { "_id" } else { "" }))
            .collect();
        let name = kn_db::ddl::names::range_key(
            table,
            &columns,
            "effective_from",
            "effective_to",
            kn_db::ddl::RangeKind::Date,
            kn_db::UniqueScope::Tenant,
        );
        assert!(sql.contains(&format!("CONSTRAINT {name} EXCLUDE")), "{table}: {name}");
    }
}

/// R3: a timezone, a parent that makes a loop, a chain that is too deep.
#[sqlx::test(migrations = false)]
async fn calendar_rules_answer_at_the_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .call(
            Method::POST,
            "calendars",
            Some(document(
                json!({"key": "bad", "displayName": "Bad", "timeZone": "Mars/Base"}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "timeZoneUnknown");
    let a = calendar(&h, "a", None).await;
    let b = calendar(&h, "b", Some(&a)).await;
    // a -> b -> a
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("calendars/{a}"),
            Some(linked(json!({}), &[("parent", "calendars", Some(&b))])),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "CALENDAR_CYCLE");
    // Five calendars deep is the default limit; a sixth is `calendarDepth`.
    let mut parent = b;
    for n in 0..3 {
        parent = calendar(&h, &format!("c{n}"), Some(&parent)).await;
    }
    let doc = linked(
        json!({"key": "deep", "displayName": "d", "timeZone": "UTC"}),
        &[("parent", "calendars", Some(parent.as_str()))],
    );
    let (status, body) = h.call(Method::POST, "calendars", Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "calendarDepth");
    h.stop().await;
}

/// R3: two writes that each close the loop only with the other: one commits, one is refused.
#[sqlx::test(migrations = false)]
async fn concurrent_parent_writes_cannot_close_a_loop(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a = calendar(&h, "a", None).await;
    let b = calendar(&h, "b", None).await;
    let set = |from: &str, to: &str| {
        let path = format!("calendars/{from}");
        let doc = linked(json!({}), &[("parent", "calendars", Some(to))]);
        let h = &h;
        async move { h.call(Method::PATCH, &path, Some(doc)).await }
    };
    let (first, second) = tokio::join!(set(&a, &b), set(&b, &a));
    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT], "{first:?} {second:?}");
    let refused = if first.0 == StatusCode::CONFLICT {
        &first.1
    } else {
        &second.1
    };
    assert_eq!(code(refused), "CALENDAR_CYCLE");
    h.stop().await;
}

/// R5, R8, R9: effective ranges of one calendar may not overlap; adjacent ones stand.
#[sqlx::test(migrations = false)]
async fn overlapping_rules_answer_409(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a = calendar(&h, "a", None).await;
    let (status, body) = rule(&h, &a, "2026-01-01", Some("2026-12-31")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = rule(&h, &a, "2026-12-31", None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "RANGE_OVERLAP");
    let (status, body) = rule(&h, &a, "2027-01-01", None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The work week is a set of ISO weekdays.
    let doc = linked(
        json!({"effectiveFrom": "2000-01-01", "effectiveTo": "2000-12-31", "workDays": [1, 1]}),
        &[("calendar", "calendars", Some(a.as_str()))],
    );
    let (status, body) = h.call(Method::POST, "calendar-rules", Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "uniqueItems");
    h.stop().await;
}

/// R1: a calendar with rows or a job is `IN_USE`.
#[sqlx::test(migrations = false)]
async fn a_calendar_in_use_is_not_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a = calendar(&h, "a", None).await;
    rule(&h, &a, "2020-01-01", None).await;
    let (status, body) = h.call(Method::DELETE, &format!("calendars/{a}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    h.stop().await;
}

async fn pending_rescans(h: &Harness) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM job_queue WHERE kind = 'core.calendar.rescan'")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// R24: a write enqueues one rescan in its own transaction; more writes before it runs add none.
#[sqlx::test(migrations = false)]
async fn rescan_is_enqueued_in_the_write_and_deduped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a = calendar(&h, "a", None).await;
    assert_eq!(pending_rescans(&h).await, 1);
    rule(&h, &a, "2020-01-01", None).await;
    let day = linked(
        json!({"date": "2026-12-25", "kind": "HOLIDAY"}),
        &[("calendar", "calendars", Some(a.as_str()))],
    );
    h.create_document("calendar-days", day).await;
    assert_eq!(pending_rescans(&h).await, 1);
    // A refused write enqueues nothing (the same transaction rolls back).
    let (status, _) = rule(&h, &a, "2020-06-01", None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(pending_rescans(&h).await, 1);
    h.stop().await;
}

async fn follower(h: &Harness, calendar: &str, mode: &str, cron: &str, first: &str) -> String {
    let id = job(
        h,
        &format!("follow-{calendar}-{mode}"),
        json!({"cron": cron, "timeZone": "UTC", "calendar": calendar, "onNonWorkingDay": mode, "missedRuns": "once"}),
    )
    .await;
    h.tdb
        .run_as_platform(&format!(
            "UPDATE scheduled_job SET next_run_at = '{first}' WHERE id = '{id}'"
        ))
        .await;
    id
}

async fn next_run(h: &Harness, id: &str) -> Timestamp {
    let mut admin = h.tdb.admin().await;
    let text: String = sqlx::query_scalar("SELECT to_char(next_run_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') FROM scheduled_job WHERE id = $1")
        .bind(crate::testing::parse_any(id).unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    text.parse().unwrap()
}

/// R22: 2026-02-28 is a Saturday. `skip` records one `SKIPPED` run, `next` runs the same local time
/// on the Monday, `previous` on the Friday, and a date outside every rule is `FAILED`.
#[sqlx::test(migrations = false)]
async fn a_job_skips_moves_or_fails_on_a_non_working_day(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a = calendar(&h, "a", None).await;
    rule(&h, &a, "2020-01-01", None).await;
    let narrow = calendar(&h, "narrow", None).await;
    rule(&h, &narrow, "2020-01-01", Some("2025-12-31")).await;
    let cron = "0 9 28 2 *";
    let first = "2026-02-28T09:00:00Z";
    let skip = follower(&h, "a", "skip", cron, first).await;
    let next = follower(&h, "a", "next", cron, first).await;
    let previous = follower(&h, "a", "previous", cron, first).await;
    let undefined = follower(&h, "narrow", "skip", cron, first).await;
    let pass = scheduler(&h).await.tick().await.unwrap();
    assert!(pass.queued >= 2 && pass.skipped >= 2, "{pass:?}");
    let first_run = |id: &str| {
        let id = id.to_owned();
        let h = &h;
        async move { runs(h, &id).await }
    };
    let skipped = first_run(&skip).await;
    assert_eq!(
        skipped[0],
        ("SKIPPED".into(), Some("NON_WORKING_DAY".into()), None),
        "{skipped:?}"
    );
    let moved = first_run(&next).await;
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(moved[0].0, "QUEUED");
    assert_eq!(
        next_run(&h, &next).await,
        "2027-03-01T09:00:00Z".parse::<Timestamp>().unwrap()
    );
    let earlier = first_run(&previous).await;
    assert_eq!(earlier.len(), 1, "{earlier:?}");
    let mut admin = h.tdb.admin().await;
    let due: String = sqlx::query_scalar(
        "SELECT to_char(due_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI') FROM job_run WHERE scheduled_job_id = $1",
    )
    .bind(crate::testing::parse_any(&previous).unwrap())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(due, "2026-02-27T09:00");
    let failed = first_run(&undefined).await;
    assert_eq!(failed[0].0, "FAILED", "{failed:?}");
    assert_eq!(failed[0].2.as_deref(), Some("CALENDAR_NOT_DEFINED"));
    h.stop().await;
}

/// R23: two replicas ticking at once make one run of a shifted slot.
#[sqlx::test(migrations = false)]
async fn shifted_slots_run_once_across_replicas(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a = calendar(&h, "a", None).await;
    rule(&h, &a, "2020-01-01", None).await;
    let id = follower(&h, "a", "next", "0 9 28 2 *", "2026-02-28T09:00:00Z").await;
    let (one, two) = (scheduler(&h).await, scheduler(&h).await);
    let (x, y) = tokio::join!(one.tick(), two.tick());
    x.unwrap();
    y.unwrap();
    assert_eq!(runs(&h, &id).await.len(), 1);
    h.stop().await;
}

/// R22, R23 on a fixed clock: a daily slot moved over a weekend and Monday's own slot are one run.
#[sqlx::test(migrations = false)]
async fn two_slots_on_one_date_are_one_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a = calendar(&h, "a", None).await;
    rule(&h, &a, "2020-01-01", None).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let cron = core_jobs::cron::Cron::parse("0 9 * * *").unwrap();
    let zone = core_jobs::cron::zone("UTC").unwrap();
    // 2026-12-12 is a Saturday: Saturday and Sunday move to Monday 14th, which has its own slot.
    let first: Timestamp = "2026-12-12T09:00:00Z".parse().unwrap();
    let now: Timestamp = "2026-12-14T10:00:00Z".parse().unwrap();
    let events = core_jobs::scheduler::calendar_events(
        &mut tx,
        core_calendars::Limits::default(),
        "a",
        OnNonWorkingDay::Next,
        &cron,
        &zone,
        first,
        now,
    )
    .await
    .unwrap()
    .unwrap();
    let due: Vec<String> = events
        .iter()
        .filter(|(at, _)| *at <= now)
        .map(|(at, _)| at.to_string())
        .collect();
    assert_eq!(due, ["2026-12-14T09:00:00Z"], "{events:?}");
    h.stop().await;
}

/// R24: the scheduler reads the calendar again at the due time, so a stale `next_run_at` that a
/// holiday made wrong is corrected there.
#[sqlx::test(migrations = false)]
async fn stale_next_run_at_is_corrected_at_due_time(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a = calendar(&h, "a", None).await;
    rule(&h, &a, "2020-01-01", None).await;
    // 2026-03-02 is a Monday; a holiday added after the slot was stored moves it to the Tuesday.
    let day = linked(
        json!({"date": "2026-03-02", "kind": "HOLIDAY"}),
        &[("calendar", "calendars", Some(a.as_str()))],
    );
    h.create_document("calendar-days", day).await;
    let id = follower(&h, "a", "next", "0 9 2 3 *", "2026-03-02T09:00:00Z").await;
    scheduler(&h).await.tick().await.unwrap();
    assert_eq!(runs(&h, &id).await.len(), 1);
    assert_eq!(
        next_run(&h, &id).await,
        "2027-03-02T09:00:00Z".parse::<Timestamp>().unwrap()
    );
    h.stop().await;
}

/// R21: a non-`run` choice needs a calendar, and the calendar must exist.
#[sqlx::test(migrations = false)]
async fn a_job_names_a_calendar_it_needs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let base = json!({"name": "j", "jobType": super::jobs::RETENTION, "cron": "0 3 * * *"});
    for (extra, pointer, constraint) in [
        (
            json!({"onNonWorkingDay": "skip"}),
            "/data/attributes/onNonWorkingDay",
            "calendarRequired",
        ),
        (
            json!({"calendar": "ghost", "onNonWorkingDay": "skip"}),
            "/data/attributes/calendar",
            "reference",
        ),
    ] {
        let mut attributes = base.clone();
        attributes
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (status, body) = h.call(Method::POST, "scheduled-jobs", Some(document(attributes))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["errors"][0]["source"]["pointer"], pointer, "{body}");
        assert_eq!(code(&body), constraint, "{body}");
    }
    h.stop().await;
}

async fn orders(h: &Harness) -> Uuid {
    h.define(
        "orders",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true, "unique": true},
            {"name": "due", "type": "DATE"},
        ]),
        true,
    )
    .await
}

async fn calendar_rule_doc(collection: Uuid, kind: &str, name: &str, formula: &str) -> Value {
    let key = if kind == "validation-rules" {
        "errorConditionFormula"
    } else {
        "condition"
    };
    let mut attributes = json!({"name": name, "errorMessage": "refused"});
    attributes[key] = json!(formula);
    if kind == "seal-rules" {
        attributes["operations"] = json!(["update"]);
        attributes["allowedFields"] = json!([]);
    }
    json!({"data": {"type": kind, "attributes": attributes,
        "relationships": {"collectionId": {"data": {"type": "collections", "id": collection.to_string()}}}}})
}

/// R25, R26: a validation rule calls the calendar functions; a literal calendar is checked when
/// the rule is saved, a date the calendar covers is judged by the calendar.
#[sqlx::test(migrations = false)]
async fn a_validation_rule_reads_the_calendar(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ops = calendar(&h, "ops", None).await;
    let (status, body) = rule(&h, &ops, "2020-01-01", None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let orders = orders(&h).await;
    // An unknown literal calendar is refused at save.
    let doc = calendar_rule_doc(orders, "validation-rules", "bad", "NOT(ISWORKINGDAY(due, 'nope'))").await;
    let (status, body) = h.call(Method::POST, "validation-rules", Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let doc = calendar_rule_doc(orders, "validation-rules", "weekday", "NOT(ISWORKINGDAY(due, 'ops'))").await;
    let (status, body) = h.call(Method::POST, "validation-rules", Some(doc)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 2026-01-03 is a Saturday, 2026-01-05 a Monday.
    let (status, body) = h
        .call(
            Method::POST,
            "orders",
            Some(document(json!({"name": "a", "due": "2026-01-03"}))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_RULE_FAILED"),
        "{body}"
    );
    let (status, body) = h
        .call(
            Method::POST,
            "orders",
            Some(document(json!({"name": "b", "due": "2026-01-05"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    h.stop().await;
}

/// R27: a seal condition reading the calendar fails closed when the calendar does not cover the
/// date (`CALENDAR_NOT_DEFINED`).
#[sqlx::test(migrations = false)]
async fn a_seal_rule_on_the_calendar_fails_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ops = calendar(&h, "ops", None).await;
    let (status, body) = rule(&h, &ops, "2026-01-01", Some("2026-02-01")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let orders = orders(&h).await;
    let doc = calendar_rule_doc(orders, "seal-rules", "frozen", "ISWORKINGDAY(due, 'ops')").await;
    let (status, body) = h.call(Method::POST, "seal-rules", Some(doc)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created = h.create("orders", json!({"name": "a", "due": "2026-01-05"})).await;
    let id = super::id(&created);
    // A working day seals the record.
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("orders/{id}"),
            Some(document(json!({"name": "a2"}))),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "RECORD_SEALED"), "{body}");
    // A date no rule covers is an error, not "not sealed".
    let other = h.create("orders", json!({"name": "b", "due": "2030-01-07"})).await;
    let id = super::id(&other);
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("orders/{id}"),
            Some(document(json!({"name": "b2"}))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "SEAL_RULE_ERROR"),
        "{body}"
    );
    h.stop().await;
}
