//! Spec p3/01 on migrated PostgreSQL: the `scheduled-jobs` rules, run now, the scheduler, the
//! run handler and `core.job-runs.retention`.

use core_jobs::engine;
use core_jobs::retention::Extra;
use core_jobs::retention::job_runs::JobRuns;
use core_jobs::scheduler::{Pass, Scheduler};
use kn_jobs::Workers;

use super::*;

/// The seeded job (spec p3/01 C15).
pub(super) const SEEDED: &str = "job-runs-retention";
pub(super) const RETENTION: &str = "core.job-runs.retention";

pub(super) async fn settings(h: &Harness) -> kn_settings::Settings {
    let settings = crate::settings::over(&h.db, &h.tenants);
    settings.load().await.unwrap();
    settings
}

/// The tenants as a process that started after the harness provisioned them sees them.
pub(super) async fn tenants(h: &Harness) -> TenantRegistry {
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    tenants
}

async fn scheduler(h: &Harness) -> Scheduler {
    engine::scheduler(h.db.clone(), tenants(h).await, settings(h).await)
}

pub(super) async fn workers(h: &Harness) -> Workers {
    engine::workers(h.db.clone(), tenants(h).await, settings(h).await, engines(h).await)
}

/// What the job types need beyond the database: no module is reachable.
pub(super) async fn engines(h: &Harness) -> engine::Engines {
    engine::Engines {
        audit_queue: crate::testing::audit_queue_on(&h.db).await,
        monthly_quotas: core_settings::quota::monthly_keys(),
        module_jobs: None,
        types: Vec::new(),
        handlers: Vec::new(),
        work: Vec::new(),
    }
}

/// Runs every due queue job.
pub(super) async fn drain(workers: &Workers) {
    while workers.run_once().await.unwrap() {}
}

/// The seeded job's id.
pub(super) async fn seeded(h: &Harness) -> String {
    let (status, body) = h
        .call(Method::GET, &format!("scheduled-jobs?filter[name][eq]={SEEDED}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"][0]["id"].as_str().unwrap().to_owned()
}

pub(super) fn run_now(job: &str) -> Value {
    linked(json!({}), &[("scheduledJob", "scheduled-jobs", Some(job))])
}

/// `(status, reason, errorCode)` of every run of `job`, oldest first.
pub(super) async fn runs(h: &Harness, job: &str) -> Vec<(String, Option<String>, Option<String>)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as("SELECT status, reason, error_code FROM job_run WHERE scheduled_job_id = $1 ORDER BY queued_at, id")
        .bind(crate::testing::parse_any(job).unwrap())
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

/// Moves `job`'s next slot `hours` back.
pub(super) async fn due(h: &Harness, job: &str, hours: i32) {
    h.tdb
        .run_as_platform(&format!(
            "UPDATE scheduled_job SET next_run_at = now() - make_interval(hours => {hours}) WHERE id = '{job}'"
        ))
        .await;
}

pub(super) async fn job(h: &Harness, name: &str, attributes: Value) -> String {
    let mut body = json!({"name": name, "jobType": RETENTION, "cron": "0 * * * *"});
    body.as_object_mut()
        .unwrap()
        .extend(attributes.as_object().unwrap().clone());
    h.create("scheduled-jobs", body).await["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// C2–C5, C11, C16: each rule answers `400` at its field with its constraint code.
#[sqlx::test(migrations = false)]
async fn scheduled_job_rules_answer_at_the_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let cases = [
        (json!({"cron": "61 * * * *"}), "/data/attributes/cron", "cronInvalid"),
        (
            json!({"timeZone": "Mars/Base"}),
            "/data/attributes/timeZone",
            "timeZoneUnknown",
        ),
        (
            json!({"timeoutSeconds": 900}),
            "/data/attributes/timeoutSeconds",
            "timeoutAboveType",
        ),
        (
            json!({"runAs": "admin@tenant-a.example.com"}),
            "/data/attributes/runAs",
            "runAsNotAllowed",
        ),
        (
            json!({"parameters": {"dryRun": false}}),
            "/data/attributes/parameters/dryRun",
            "",
        ),
    ];
    for (attributes, pointer, constraint) in cases {
        let mut body = json!({"name": "nightly", "jobType": RETENTION, "cron": "0 3 * * *"});
        body.as_object_mut()
            .unwrap()
            .extend(attributes.as_object().unwrap().clone());
        let (status, error) = h.call(Method::POST, "scheduled-jobs", Some(document(body))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{attributes}: {error}");
        assert_eq!(error["errors"][0]["source"]["pointer"], pointer, "{error}");
        if !constraint.is_empty() {
            assert_eq!(code(&error), constraint, "{error}");
        }
    }
    let (status, error) = h
        .call(
            Method::POST,
            "scheduled-jobs",
            Some(document(
                json!({"name": "nightly", "jobType": "no.such.type", "cron": "0 3 * * *"}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(
        error["errors"][0]["source"]["pointer"], "/data/attributes/jobType",
        "{error}"
    );
    h.stop().await;
}

/// R1, R7: a saved job has its next slot in its zone; an inactive one has none.
#[sqlx::test(migrations = false)]
async fn the_next_slot_follows_the_schedule(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let created = h
        .create(
            "scheduled-jobs",
            json!({"name": "nightly", "jobType": RETENTION, "cron": "30 2 * * *", "timeZone": "Europe/Amsterdam"}),
        )
        .await;
    let next: jiff::Timestamp = created["attributes"]["nextRunAt"].as_str().unwrap().parse().unwrap();
    let local = next.to_zoned(core_jobs::cron::zone("Europe/Amsterdam").unwrap());
    assert_eq!((local.hour(), local.minute()), (2, 30));
    assert!(next > jiff::Timestamp::now());
    let id = created["id"].as_str().unwrap();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("scheduled-jobs/{id}"),
            Some(document(json!({"active": false}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["nextRunAt"], Value::Null);
    // The scheduler's columns are not the caller's.
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("scheduled-jobs/{id}"),
            Some(document(json!({"lastStatus": "SUCCEEDED"}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    h.stop().await;
}

/// R8, C8, C17: run now queues one run, a second answers `409` while it is in progress, the
/// worker runs it to `SUCCEEDED`, and nobody edits or deletes a run.
#[sqlx::test(migrations = false)]
async fn run_now_runs_once_and_runs_are_read_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    let run = h.create_document("job-runs", run_now(&job)).await;
    assert_eq!(run["attributes"]["status"], "QUEUED");
    assert_eq!(run["attributes"]["trigger"], "MANUAL");
    assert_eq!(run["attributes"]["jobType"], RETENTION);
    assert_eq!(related(&run, "requestedBy"), &json!(h.admin.to_string()));
    let (status, conflict) = h.call(Method::POST, "job-runs", Some(run_now(&job))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(code(&conflict), "JOB_RUN_IN_PROGRESS");
    assert_eq!(conflict["errors"][0]["meta"]["runId"], run["id"]);
    let id = run["id"].as_str().unwrap();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("job-runs/{id}"),
            Some(document(json!({"reason": "x"}))),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h.call(Method::DELETE, &format!("job-runs/{id}"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    drain(&workers(&h).await).await;
    let (status, body) = h.call(Method::GET, &format!("job-runs/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let done = &body["data"]["attributes"];
    assert_eq!(done["status"], "SUCCEEDED", "{body}");
    assert_eq!(done["dryRun"], true);
    assert_eq!(done["output"]["dryRun"], true);
    assert_eq!(done["attempts"], 1);
    let (_, body) = h.call(Method::GET, &format!("scheduled-jobs/{job}"), None).await;
    assert_eq!(body["data"]["attributes"]["lastStatus"], "SUCCEEDED");
    // Done, so a second run now queues.
    h.create_document("job-runs", run_now(&job)).await;
    h.stop().await;
}

/// R3: two schedulers on one slot queue one run.
#[sqlx::test(migrations = false)]
async fn two_schedulers_enqueue_a_slot_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    due(&h, &job, 1).await;
    let (a, b) = (scheduler(&h).await, scheduler(&h).await);
    let (x, y) = tokio::join!(a.tick_tenant(&h.scope), b.tick_tenant(&h.scope));
    let total = x.unwrap().queued + y.unwrap().queued;
    assert_eq!(total, 1);
    assert_eq!(runs(&h, &job).await.len(), 1);
    assert_eq!(a.tick_tenant(&h.scope).await.unwrap(), Pass::default());
    h.stop().await;
}

/// R5, C6: `once` collapses missed slots into one run; `skip` records them as one skipped run.
#[sqlx::test(migrations = false)]
async fn missed_slots_collapse_or_skip_by_policy(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let once = job(&h, "once", json!({})).await;
    let skip = job(&h, "skip", json!({"missedRuns": "skip"})).await;
    due(&h, &once, 5).await;
    due(&h, &skip, 5).await;
    let pass = scheduler(&h).await.tick_tenant(&h.scope).await.unwrap();
    assert_eq!((pass.queued, pass.skipped), (1, 1), "{pass:?}");
    assert_eq!(runs(&h, &once).await, vec![("QUEUED".into(), None, None)]);
    assert_eq!(
        runs(&h, &skip).await,
        vec![("SKIPPED".into(), Some("MISSED".into()), None)]
    );
    h.stop().await;
}

/// C7: with `overlap: skip`, a slot due while a run is in progress is a skipped run.
#[sqlx::test(migrations = false)]
async fn overlap_skip_records_a_skipped_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    h.create_document("job-runs", run_now(&job)).await;
    due(&h, &job, 1).await;
    let pass = scheduler(&h).await.tick_tenant(&h.scope).await.unwrap();
    assert_eq!((pass.queued, pass.skipped), (0, 1), "{pass:?}");
    assert_eq!(
        runs(&h, &job).await,
        vec![
            ("QUEUED".into(), None, None),
            ("SKIPPED".into(), Some("OVERLAP".into()), None)
        ]
    );
    h.stop().await;
}

/// C3: parameters the type's schema refuses at run time fail the run with `PARAMETERS_INVALID`.
#[sqlx::test(migrations = false)]
async fn invalid_parameters_at_run_time_fail_with_parameters_invalid(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    h.create_document("job-runs", run_now(&job)).await;
    h.tdb
        .run_as_platform(&format!(
            "UPDATE scheduled_job SET parameters = '{{\"dryRun\": false}}' WHERE id = '{job}'"
        ))
        .await;
    drain(&workers(&h).await).await;
    assert_eq!(
        runs(&h, &job).await,
        vec![("FAILED".into(), None, Some("PARAMETERS_INVALID".into()))]
    );
    h.stop().await;
}

/// Final runs of `job` that ended `days` ago, and one in progress.
pub(super) async fn old_runs(h: &Harness, job: &str, days: &[i32]) {
    for day in days {
        h.tdb
            .run_as_platform(&format!(
                "INSERT INTO job_run (id, tenant_id, scheduled_job_id, job_type, trigger, due_at, status, \
                 queued_at, finished_at, updated_at) \
                 VALUES (gen_random_uuid(), '{tenant}', '{job}', '{RETENTION}', 'SCHEDULE', now(), 'SUCCEEDED', \
                 now() - make_interval(days => {day}), now() - make_interval(days => {day}), now())",
                tenant = h.scope.id().as_uuid()
            ))
            .await;
    }
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO job_run (id, tenant_id, scheduled_job_id, job_type, trigger, due_at, status, \
             queued_at, updated_at) \
             VALUES (gen_random_uuid(), '{tenant}', '{job}', '{RETENTION}', 'SCHEDULE', now(), 'RUNNING', \
             now() - make_interval(days => 400), now())",
            tenant = h.scope.id().as_uuid()
        ))
        .await;
}

fn bounds(dry_run: bool) -> core_jobs::retention::Bounds {
    core_jobs::retention::Bounds {
        max_age_days: 60,
        dry_run,
        batch_size: 2,
        max_batches: 20,
    }
}

/// Spec p3/04 C3: a dry run counts what it would delete and deletes nothing.
#[sqlx::test(migrations = false)]
async fn dry_run_counts_and_deletes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    old_runs(&h, &job, &[300, 200, 100, 90, 1]).await;
    let sweep = core_jobs::retention::Retention::new(h.db.clone(), settings(&h).await, JobRuns);
    let out = sweep
        .sweep(&h.scope, bounds(true), &Extra::None)
        .await
        .unwrap()
        .output();
    assert_eq!(out.output["matched"], 4, "{}", out.output);
    assert_eq!(out.output["deleted"], 0);
    assert_eq!(runs(&h, &job).await.len(), 6);
    h.stop().await;
}

/// C15, spec p3/04 C1, C4, C8: a run deletes final runs older than the window, oldest first in
/// batches, keeps the newest final run and every run in progress, and says when it stopped
/// early.
#[sqlx::test(migrations = false)]
async fn deletes_only_final_runs_older_than_max_age(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    let other = job_with_old_runs(&h).await;
    old_runs(&h, &job, &[300, 200, 100, 90, 1]).await;
    let sweep = core_jobs::retention::Retention::new(h.db.clone(), settings(&h).await, JobRuns);
    let capped = core_jobs::retention::Bounds {
        max_batches: 1,
        ..bounds(false)
    };
    let out = sweep.sweep(&h.scope, capped, &Extra::None).await.unwrap().output();
    assert_eq!(
        (out.output["deleted"].as_u64(), out.output["remaining"].as_bool()),
        (Some(2), Some(true))
    );
    let out = sweep
        .sweep(&h.scope, bounds(false), &Extra::None)
        .await
        .unwrap()
        .output();
    assert_eq!(out.output["deleted"], 3, "{}", out.output);
    assert_eq!(out.output["remaining"], false);
    // The 1-day-old run and the one in progress.
    assert_eq!(runs(&h, &job).await.len(), 2);
    // A job whose every final run is old keeps its newest.
    assert_eq!(runs(&h, &other).await.len(), 2);
    h.stop().await;
}

async fn job_with_old_runs(h: &Harness) -> String {
    let other = job(h, "other", json!({})).await;
    old_runs(h, &other, &[500, 400]).await;
    other
}

/// C17: a scheduled job's tree item holds its config; the scheduler's attributes never reach it,
/// so an apply that changes nothing moves nothing.
#[sqlx::test(migrations = false)]
async fn scheduled_jobs_round_trip_without_computed_attributes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    h.create_document("job-runs", run_now(&job)).await;
    drain(&workers(&h).await).await;
    let collection = h.pipeline.registry().get("scheduled-jobs").unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let stored = core_metadata::store::find(
        &mut Tx::Tenant(&mut tx),
        collection,
        crate::testing::parse_any(&job).unwrap(),
        false,
    )
    .await
    .unwrap()
    .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(stored["lastStatus"], "SUCCEEDED");
    let form = core_metadata::config::item_form(collection, &stored, &mut |_, id| Some(id.to_owned()));
    let keys: Vec<&str> = form.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "name",
            "description",
            "jobType",
            "parameters",
            "cron",
            "timeZone",
            "active",
            "overlap",
            "missedRuns",
            "onNonWorkingDay"
        ]
    );
    h.stop().await;
}
