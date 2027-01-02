//! Spec p3/04 on migrated PostgreSQL: the engine every retention type shares (run on
//! `core.job-runs.retention`), and the rules of the config and record version, token, quota,
//! job-run and flow-run types. The spec names them `core_jobs::retention::…`, `core_history::retention::…`,
//! `core_pats::retention::…`, `core_quotas::retention::…` and `core_metadata::seed::…`; they live
//! here because only the core service has the migrations. The audit type's are in
//! `crate::audit::retention_it`.

use core_jobs::retention::flow_runs::FlowRuns;
use core_jobs::retention::history::History;
use core_jobs::retention::idempotency::Idempotency;
use core_jobs::retention::invitations::Invitations;
use core_jobs::retention::job_runs::JobRuns;
use core_jobs::retention::pats::Pats;
use core_jobs::retention::quota::QuotaUsage;
use core_jobs::retention::transitions::Transitions;
use core_jobs::retention::{Bounds, Extra, Log, Retention};

use super::history_it::{fields, tracked};
use super::jobs::{RETENTION, drain, job, run_now, runs, seeded, settings, workers};
use super::*;

/// Every core retention type and its seeded job row (spec p3/04 §1, C2; kn-dev spec p6/09 C15's
/// bulk jobs, kn-dev spec p6/12's documents), and kn-identity's, which the platform package
/// installs in every tenant (kn-dev spec p5/08 C24).
const SEEDED_ROWS: [(&str, &str); 17] = [
    ("job-runs-retention", "core.job-runs.retention"),
    ("flow-runs-retention", "core.flow-runs.retention"),
    ("history-retention", "core.history.retention"),
    ("audit-retention", "core.audit.retention"),
    ("pats-retention", "core.pats.retention"),
    ("quota-usage-retention", "core.quota-usage.retention"),
    ("org-node-invitations-retention", "core.org-node-invitations.retention"),
    ("bulk-jobs-retention", "core.bulk-jobs.retention"),
    ("documents-retention", "core.documents.retention"),
    ("snapshots-retention", "core.snapshots.retention"),
    ("calculations-retention", "core.calculations.retention"),
    ("reports-retention", "core.reports.retention"),
    ("llm-calls-retention", "core.llm-calls.retention"),
    ("connectors-retention", "core.connectors.retention"),
    ("atomic-idempotency-retention", "core.atomic.idempotency.retention"),
    ("authorization-retention", "kn-identity.authorization.retention"),
    ("lifecycle-transitions-retention", "core.lifecycles.retention"),
];

fn bounds(dry_run: bool, batch_size: u64, max_batches: u64) -> Bounds {
    Bounds {
        max_age_days: 60,
        dry_run,
        batch_size,
        max_batches,
    }
}

fn armed() -> Bounds {
    bounds(false, 2, 20)
}

async fn sweep_of<L: Log>(h: &Harness, log: L) -> Retention<L> {
    Retention::new(h.db.clone(), settings(h).await, log)
}

/// A number from the superuser's connection, past RLS.
async fn number(h: &Harness, sql: &'static str) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar(sql).fetch_one(&mut admin).await.unwrap()
}

/// A tenant's setting value.
async fn tenant_setting(h: &Harness, tenant: &TenantScope, key: &str, value: &str) {
    h.tdb
        .run_as_platform(&format!(
            "DELETE FROM setting_value WHERE tenant_id = '{tenant}' AND scope = 'tenant' AND key = '{key}'; \
             INSERT INTO setting_value (id, tenant_id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), '{tenant}', 'tenant', '{key}', '{value}', now())",
            tenant = tenant.id().as_uuid()
        ))
        .await;
}

/// Final runs of `job` in `tenant` that ended `days` ago, and one in progress queued 400 days ago.
async fn ended_runs(h: &Harness, tenant: &TenantScope, job: &str, days: &[i32]) {
    let tenant = tenant.id().as_uuid();
    for day in days {
        h.tdb
            .run_as_platform(&format!(
                "INSERT INTO job_run (id, tenant_id, scheduled_job_id, job_type, trigger, due_at, status, \
                 queued_at, finished_at, updated_at) \
                 VALUES (gen_random_uuid(), '{tenant}', '{job}', '{RETENTION}', 'SCHEDULE', now(), 'SUCCEEDED', \
                 now() - make_interval(days => {day}), now() - make_interval(days => {day}), now())"
            ))
            .await;
    }
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO job_run (id, tenant_id, scheduled_job_id, job_type, trigger, due_at, status, \
             queued_at, updated_at) \
             VALUES (gen_random_uuid(), '{tenant}', '{job}', '{RETENTION}', 'SCHEDULE', now(), 'RUNNING', \
             now() - make_interval(days => 400), now())"
        ))
        .await;
}

/// The ages in whole days of `job`'s final runs, oldest first.
async fn final_ages(h: &Harness, job: &str) -> Vec<i32> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT round(extract(epoch FROM now() - finished_at) / 86400)::integer FROM job_run \
         WHERE scheduled_job_id = $1 AND finished_at IS NOT NULL ORDER BY finished_at",
    )
    .bind(crate::testing::parse_any(job).unwrap())
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

async fn run_count(h: &Harness, job: &str) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM job_run WHERE scheduled_job_id = $1")
        .bind(crate::testing::parse_any(job).unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// C1: a run reads its window and dry-run once, at its start; a change applies to the next run.
#[sqlx::test(migrations = false)]
async fn reads_window_and_dry_run_at_the_run_start(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    ended_runs(&h, &h.scope, &job, &[100, 40, 1]).await;
    let sweep = sweep_of(&h, JobRuns).await;
    let (started, extra) = sweep.bounds(&h.scope).await;
    assert_eq!((started.max_age_days, started.dry_run), (60, true));
    assert_eq!(extra, Extra::None);
    tenant_setting(&h, &h.scope, "jobs.log-retention.max-age-days", "30").await;
    tenant_setting(&h, &h.scope, "jobs.log-retention.dry-run", "false").await;
    // The run that started keeps what it read: a dry run of the 60-day window.
    let out = sweep.sweep(&h.scope, started, &extra).await.unwrap();
    assert_eq!((out.matched, out.deleted), (1, 0));
    // The next run reads the change.
    let next = sweep_of(&h, JobRuns).await;
    let (changed, extra) = next.bounds(&h.scope).await;
    assert_eq!((changed.max_age_days, changed.dry_run), (30, false));
    let out = next.sweep(&h.scope, changed, &extra).await.unwrap();
    assert_eq!((out.matched, out.deleted), (2, 2));
    assert_eq!(final_ages(&h, &job).await, vec![1]);
    h.stop().await;
}

/// C4: oldest first, in batches of `batch-size`, at most `max-batches` per run.
#[sqlx::test(migrations = false)]
async fn deletes_oldest_first_in_bounded_batches(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    ended_runs(&h, &h.scope, &job, &[300, 200, 100, 90, 80, 1]).await;
    let sweep = sweep_of(&h, JobRuns).await;
    let out = sweep.sweep(&h.scope, bounds(false, 2, 1), &Extra::None).await.unwrap();
    assert_eq!((out.matched, out.deleted, out.remaining), (2, 2, true));
    assert_eq!(final_ages(&h, &job).await, vec![100, 90, 80, 1]);
    let out = sweep.sweep(&h.scope, armed(), &Extra::None).await.unwrap();
    assert_eq!((out.matched, out.deleted, out.remaining), (3, 3, false));
    assert_eq!(final_ages(&h, &job).await, vec![1]);
    h.stop().await;
}

/// C3, C4: `remaining` says the run stopped at its bound.
#[sqlx::test(migrations = false)]
async fn remaining_is_true_at_the_bound(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    ended_runs(&h, &h.scope, &job, &[300, 200, 100, 90, 1]).await;
    let sweep = sweep_of(&h, JobRuns).await;
    let cases = [
        // Below the bound.
        (bounds(true, 3, 2), 4, false),
        // Exactly at it: the run cannot know whether more match.
        (bounds(true, 2, 2), 4, true),
        // Past it.
        (bounds(true, 1, 3), 3, true),
    ];
    for (bounds, matched, remaining) in cases {
        let out = sweep.sweep(&h.scope, bounds, &Extra::None).await.unwrap();
        assert_eq!((out.matched, out.remaining), (matched, remaining), "{bounds:?}");
    }
    h.stop().await;
}

/// R5, C3, C4: a dry run matches what an armed run deletes and deletes nothing.
#[sqlx::test(migrations = false)]
async fn dry_run_matches_the_same_rows_and_deletes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    ended_runs(&h, &h.scope, &job, &[300, 200, 100, 90, 1]).await;
    let sweep = sweep_of(&h, JobRuns).await;
    let dry = sweep.sweep(&h.scope, bounds(true, 2, 20), &Extra::None).await.unwrap();
    assert_eq!((dry.matched, dry.deleted, dry.remaining), (4, 0, false));
    assert_eq!(dry.output().output["dryRun"], true);
    assert_eq!(dry.output().dry_run, Some(true));
    assert_eq!(final_ages(&h, &job).await, vec![300, 200, 100, 90, 1]);
    let armed = sweep.sweep(&h.scope, armed(), &Extra::None).await.unwrap();
    assert_eq!((armed.matched, armed.deleted), (dry.matched, dry.matched));
    assert_eq!(final_ages(&h, &job).await, vec![1]);
    h.stop().await;
}

/// The core types, for the checks over every type's statements.
async fn every_type(h: &Harness) -> Vec<(&'static str, Vec<&'static str>, Vec<&'static str>)> {
    async fn of<L: Log>(h: &Harness, log: L) -> (&'static str, Vec<&'static str>, Vec<&'static str>) {
        let key = log.key();
        let names = log.tables().iter().map(|t| t.name).collect();
        (key, names, sweep_of(h, log).await.statements())
    }
    vec![
        of(h, JobRuns).await,
        of(h, FlowRuns).await,
        of(h, History).await,
        of(h, Pats).await,
        of(h, QuotaUsage::new(Vec::new())).await,
        of(h, Invitations).await,
        of(h, Idempotency).await,
        of(h, Transitions).await,
        of(h, crate::reports::retention::Reports).await,
        of(h, crate::llm::retention::LlmCalls).await,
    ]
}

/// C4: no statement a run issues counts a table; the one `count(*)` is over the batch the audit
/// sweep just deleted.
#[sqlx::test(migrations = false)]
async fn no_count_star(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for (key, _, statements) in every_type(&h).await {
        for statement in statements {
            let lower = statement.to_lowercase();
            let counts = lower.matches("count(").count();
            let over_the_batch = lower.matches("count(*)::bigint as rows from d)").count();
            assert_eq!(counts, over_the_batch, "{key}: {statement}");
        }
    }
    h.stop().await;
}

/// The index each log table's selects go through (C4, §7).
fn index_of(table: &str) -> &'static str {
    match table {
        "job_run" => "job_run_finished",
        "flow_run" => "flow_run_finished",
        "record_version" => "record_version_by_time",
        "data_record_version" => "data_record_version_created",
        "audit_event" => "audit_event_tenant_occurred",
        "personal_access_token" => "personal_access_token_ended",
        "quota_usage" => "quota_usage_period",
        "org_node_period_usage" => "org_node_period_usage_period",
        "org_node_invitation" => "org_node_invitation_created",
        "idempotency_key" => "idempotency_key_created",
        "record_transition" => "record_transition_age",
        "report_run_result" => "report_run_result_old",
        "report_draft" => "report_draft_old",
        "report_summary" => "report_summary_old",
        "report_file" => "report_file_old",
        "report_delivery_part" => "report_delivery_part_old",
        "report_run" => "report_run_old",
        "report_schedule_run" => "report_schedule_run_old",
        "report_schedule_gone" => "report_schedule_gone_old",
        "llm_call" => "llm_call_old",
        "llm_recording" => "llm_recording_old",
        other => panic!("no index named for {other}"),
    }
}

/// C4: each type's selects, as planned with their parameters, go through the table's age index.
/// The cutoff is a day back, older than every row, as a sweep's is: with the tables analyzed, a
/// cutoff that every row precedes plans a scan of the tenant's rows instead. The batch is
/// `retention.batch-size`'s minimum, below the config versions a new tenant's seed writes, as a
/// sweep's batch is below a real tenant's rows: the history cap pass reads every version from the
/// cutoff on, and with a batch above the tenant's rows a sort of them is the cheaper plan.
#[sqlx::test(migrations = false)]
async fn each_predicate_uses_its_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let cutoff = jiff::Timestamp::now().as_microsecond() - 86_400_000_000;
    let logs: Vec<(Vec<core_jobs::retention::Table>, Extra)> = vec![
        (JobRuns.tables().to_vec(), Extra::None),
        (FlowRuns.tables().to_vec(), Extra::None),
        (History.tables().to_vec(), Extra::Int(5)),
        (Pats.tables().to_vec(), Extra::None),
        (
            QuotaUsage::new(Vec::new()).tables().to_vec(),
            Extra::Texts(vec!["records".to_owned()]),
        ),
        (Invitations.tables().to_vec(), Extra::None),
        (Idempotency.tables().to_vec(), Extra::None),
        (Transitions.tables().to_vec(), Extra::None),
        (crate::reports::retention::Reports.tables().to_vec(), Extra::None),
        (crate::llm::retention::LlmCalls.tables().to_vec(), Extra::None),
    ];
    for (tables, extra) in logs {
        for table in tables {
            for select in [table.select, table.select_locked] {
                let explain: &'static str = Box::leak(format!("EXPLAIN {select}").into_boxed_str());
                let mut tx =
                    h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                        .await
                        .unwrap();
                sqlx::query("SET LOCAL enable_seqscan = off")
                    .execute(tx.conn())
                    .await
                    .unwrap();
                // These tables are empty here, so every index of the tenant costs the same: only the
                // age index also gives the order.
                if table.name.starts_with("report_") || table.name.starts_with("llm_") {
                    sqlx::query("SET LOCAL enable_sort = off")
                        .execute(tx.conn())
                        .await
                        .unwrap();
                }
                let query = sqlx::query_scalar::<_, String>(explain)
                    .bind(h.scope.id().as_uuid())
                    .bind(cutoff)
                    .bind(0_i64)
                    .bind(Uuid::nil())
                    .bind(100_i64);
                let query = match (&extra, table.extra) {
                    (Extra::Int(value), true) => query.bind(*value),
                    (Extra::Texts(values), true) => query.bind(values.clone()),
                    _ => query,
                };
                let query = if select.contains("::uuid[]") {
                    query.bind(Vec::<Uuid>::new()).bind(Vec::<Uuid>::new())
                } else {
                    query
                };
                let plan = query.fetch_all(tx.conn()).await.unwrap().join("\n");
                tx.rollback().await.unwrap();
                assert!(plan.contains(index_of(table.name)), "{}: {select}\n{plan}", table.name);
            }
        }
    }
    h.stop().await;
}

/// C5: two replicas sweeping one tenant at once delete each row once, and the queue runs a
/// tenant's run once.
#[sqlx::test(migrations = false)]
async fn two_replicas_run_a_tenant_sweep_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    ended_runs(&h, &h.scope, &job, &[300, 250, 200, 150, 100, 70, 1]).await;
    let (a, b) = (sweep_of(&h, JobRuns).await, sweep_of(&h, JobRuns).await);
    let (x, y) = tokio::join!(
        a.sweep(&h.scope, bounds(false, 1, 20), &Extra::None),
        b.sweep(&h.scope, bounds(false, 1, 20), &Extra::None)
    );
    assert_eq!(x.unwrap().deleted + y.unwrap().deleted, 6);
    assert_eq!(final_ages(&h, &job).await, vec![1]);
    h.tdb
        .run_as_platform("UPDATE job_run SET status = 'FAILED', finished_at = now() WHERE status = 'RUNNING'")
        .await;
    h.create_document("job-runs", run_now(&job)).await;
    let (one, two) = (workers(&h).await, workers(&h).await);
    tokio::join!(drain(&one), drain(&two));
    let manual: Vec<(String, i32)> = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_as("SELECT status, attempts FROM job_run WHERE trigger = 'MANUAL'")
            .fetch_all(&mut admin)
            .await
            .unwrap()
    };
    assert_eq!(manual, vec![("SUCCEEDED".to_owned(), 1)]);
    h.stop().await;
}

/// C5: a run stopped mid-way keeps the batches it committed; the next run deletes the rest.
#[sqlx::test(migrations = false)]
async fn a_killed_run_keeps_committed_batches(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO job_run (id, tenant_id, scheduled_job_id, job_type, trigger, due_at, status, \
             queued_at, finished_at, updated_at) \
             SELECT gen_random_uuid(), '{tenant}', '{job}', '{RETENTION}', 'SCHEDULE', now(), 'SUCCEEDED', \
             now() - make_interval(days => d), now() - make_interval(days => d), now() \
             FROM generate_series(1, 300) d",
            tenant = h.scope.id().as_uuid()
        ))
        .await;
    let before = run_count(&h, &job).await;
    let sweep = Arc::new(sweep_of(&h, JobRuns).await);
    let task = tokio::spawn({
        let sweep = sweep.clone();
        let scope = h.scope.clone();
        async move { sweep.sweep(&scope, bounds(false, 1, 1000), &Extra::None).await }
    });
    tokio::time::timeout(Duration::from_secs(30), async {
        while run_count(&h, &job).await == before {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    let _ = task.await;
    let kept = run_count(&h, &job).await;
    assert!(kept < before, "{kept} of {before}");
    // Days 1–59 are inside the window.
    let out = sweep
        .sweep(&h.scope, bounds(false, 100, 20), &Extra::None)
        .await
        .unwrap();
    assert_eq!(i64::try_from(out.deleted).unwrap(), kept - 59);
    assert_eq!(run_count(&h, &job).await, 59);
    h.stop().await;
}

/// C6: a delete publishes nothing and writes no version.
#[sqlx::test(migrations = false)]
async fn deletes_publish_no_event_and_write_no_version(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let job = seeded(&h).await;
    ended_runs(&h, &h.scope, &job, &[300, 200, 1]).await;
    token(&h, "ended", 100, Some(100)).await;
    const OUTBOX: &str = "SELECT count(*) FROM outbox";
    const VERSIONS: &str = "SELECT (SELECT count(*) FROM record_version) + (SELECT count(*) FROM data_record_version)";
    let (outbox, versions) = (number(&h, OUTBOX).await, number(&h, VERSIONS).await);
    let runs = sweep_of(&h, JobRuns)
        .await
        .sweep(&h.scope, armed(), &Extra::None)
        .await
        .unwrap();
    let tokens = sweep_of(&h, Pats)
        .await
        .sweep(
            &h.scope,
            Bounds {
                max_age_days: 90,
                ..armed()
            },
            &Extra::None,
        )
        .await
        .unwrap();
    assert_eq!((runs.deleted, tokens.deleted), (2, 1));
    assert_eq!(number(&h, OUTBOX).await, outbox);
    assert_eq!(number(&h, VERSIONS).await, versions);
    h.stop().await;
}

/// C7: a run sweeps its own tenant's rows only.
#[sqlx::test(migrations = false)]
async fn a_run_touches_only_its_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (other, _) = h.other_tenant("tenant-b").await;
    let job = seeded(&h).await;
    let theirs: Uuid = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM scheduled_job WHERE tenant_id = $1 AND name = 'job-runs-retention'")
            .bind(other.id().as_uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    let theirs = theirs.to_string();
    ended_runs(&h, &h.scope, &job, &[300, 1]).await;
    ended_runs(&h, &other, &theirs, &[300, 1]).await;
    let out = sweep_of(&h, JobRuns)
        .await
        .sweep(&h.scope, armed(), &Extra::None)
        .await
        .unwrap();
    assert_eq!(out.deleted, 1);
    assert_eq!(final_ages(&h, &job).await, vec![1]);
    assert_eq!(final_ages(&h, &theirs).await, vec![300, 1]);
    h.stop().await;
}

/// C8: runs in progress stay, and each scheduled job keeps its newest final run however old.
#[sqlx::test(migrations = false)]
async fn job_runs_keeps_non_final_and_each_jobs_newest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let seeded = seeded(&h).await;
    let other = job(&h, "other", json!({})).await;
    ended_runs(&h, &h.scope, &seeded, &[300, 200]).await;
    ended_runs(&h, &h.scope, &other, &[500, 400, 1]).await;
    let out = sweep_of(&h, JobRuns)
        .await
        .sweep(&h.scope, armed(), &Extra::None)
        .await
        .unwrap();
    assert_eq!(out.deleted, 3);
    assert_eq!(final_ages(&h, &seeded).await, vec![200]);
    assert_eq!(final_ages(&h, &other).await, vec![1]);
    // Each job's run in progress, queued 400 days ago, stays.
    for job in [&seeded, &other] {
        let running = runs(&h, job).await.into_iter().filter(|(s, ..)| s == "RUNNING").count();
        assert_eq!(running, 1);
    }
    h.stop().await;
}

/// A collection of the tenant, for config versions (`record_version` references it).
async fn a_collection(h: &Harness) -> Uuid {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 ORDER BY id LIMIT 1")
        .bind(h.scope.id().as_uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Versions 1, 2, … of `record` in `table`, created `ages` days ago.
async fn versions(h: &Harness, table: &str, collection: Uuid, record: Uuid, ages: &[i32]) {
    for (number, age) in ages.iter().enumerate() {
        h.tdb
            .run_as_platform(&format!(
                "INSERT INTO {table} (id, tenant_id, collection_id, record_id, version_number, change_type, \
                 change_source, changed_fields, snapshot, created_at) \
                 VALUES (gen_random_uuid(), '{tenant}', '{collection}', '{record}', {version}, 'UPDATED', 'API', \
                 '[]', '{{}}', now() - make_interval(days => {age}))",
                tenant = h.scope.id().as_uuid(),
                version = number + 1,
            ))
            .await;
    }
}

/// The version numbers of `record` in `table`.
async fn version_numbers(h: &Harness, table: &str, record: Uuid) -> Vec<i32> {
    let sql: &'static str = Box::leak(
        format!("SELECT version_number FROM {table} WHERE record_id = $1 ORDER BY version_number").into_boxed_str(),
    );
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar(sql)
        .bind(record)
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

const VERSION_TABLES: [&str; 2] = ["record_version", "data_record_version"];

fn yearly() -> Bounds {
    Bounds {
        max_age_days: 365,
        ..armed()
    }
}

/// R4, C11: the window and the per-record cap both apply, to config and to record versions.
#[sqlx::test(migrations = false)]
async fn age_and_cap_both_apply_to_config_and_record_versions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = a_collection(&h).await;
    let records: Vec<(&str, Uuid)> = VERSION_TABLES.iter().map(|t| (*t, Uuid::now_v7())).collect();
    for (table, record) in &records {
        versions(&h, table, collection, *record, &[400, 380, 10, 5, 1]).await;
    }
    let sweep = sweep_of(&h, History).await;
    let (read, extra) = sweep.bounds(&h.scope).await;
    assert_eq!((read.max_age_days, read.dry_run, extra), (365, true, Extra::Int(0)));
    let out = sweep.sweep(&h.scope, yearly(), &Extra::Int(0)).await.unwrap();
    assert_eq!(out.deleted, 4);
    for (table, record) in &records {
        assert_eq!(version_numbers(&h, table, *record).await, vec![3, 4, 5], "{table}");
    }
    tenant_setting(&h, &h.scope, "history.retention.max-versions-per-record", "2").await;
    let sweep = sweep_of(&h, History).await;
    let (_, extra) = sweep.bounds(&h.scope).await;
    assert_eq!(extra, Extra::Int(2));
    sweep.sweep(&h.scope, yearly(), &extra).await.unwrap();
    for (table, record) in &records {
        assert_eq!(version_numbers(&h, table, *record).await, vec![4, 5], "{table}");
    }
    h.stop().await;
}

/// C11: a record keeps its newest version, whatever its age and the cap.
#[sqlx::test(migrations = false)]
async fn a_records_newest_version_is_never_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = a_collection(&h).await;
    for table in VERSION_TABLES {
        let (single, pair) = (Uuid::now_v7(), Uuid::now_v7());
        versions(&h, table, collection, single, &[1000]).await;
        versions(&h, table, collection, pair, &[900, 800]).await;
        let sweep = sweep_of(&h, History).await;
        sweep.sweep(&h.scope, yearly(), &Extra::Int(1)).await.unwrap();
        assert_eq!(version_numbers(&h, table, single).await, vec![1], "{table}");
        assert_eq!(version_numbers(&h, table, pair).await, vec![2], "{table}");
    }
    h.stop().await;
}

/// C11: a removed version answers `404` on `_history/{version}` and `_diff`.
#[sqlx::test(migrations = false)]
async fn a_removed_version_is_404_on_history_and_diff(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let created = h.create("gadgets", json!({"name": "a"})).await;
    let id = created["id"].as_str().unwrap().to_owned();
    for size in [1, 2] {
        let (status, body) = h
            .call(
                Method::PATCH,
                &format!("gadgets/{id}"),
                Some(document(json!({"size": size}))),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    h.tdb
        .run_as_platform(&format!(
            "UPDATE data_record_version SET created_at = now() - interval '400 days' \
             WHERE record_id = '{id}' AND version_number < 3"
        ))
        .await;
    let out = sweep_of(&h, History)
        .await
        .sweep(&h.scope, yearly(), &Extra::Int(0))
        .await
        .unwrap();
    assert_eq!(out.deleted, 2);
    for route in ["_history/1", "_diff?fromVersion=1&toVersion=3"] {
        let (status, body) = h.call(Method::GET, &format!("gadgets/{id}/{route}"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {body}");
    }
    let (status, body) = h.call(Method::GET, &format!("gadgets/{id}/_history/3"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.call(Method::GET, &format!("gadgets/{id}/_history"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1, "{body}");
    h.stop().await;
}

/// Kn-dev spec p10/08 R33: a collection hold keeps every version of its collection from the history
/// retention job, and a subject hold keeps its subject's and its children's; both resume the
/// sweep once released. `history_skips_held_versions`.
#[sqlx::test(migrations = false)]
async fn history_skips_held_versions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let id = h.create("gadgets", json!({"name": "a"})).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for size in [1, 2] {
        let (status, body) = h
            .call(
                Method::PATCH,
                &format!("gadgets/{id}"),
                Some(document(json!({"size": size}))),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    h.tdb
        .run_as_platform(&format!(
            "UPDATE data_record_version SET created_at = now() - interval '400 days' \
             WHERE record_id = '{id}' AND version_number < 3"
        ))
        .await;
    let hold = h
        .create_document(
            "legal-holds",
            document(
                json!({"name": "case 7", "scopeType": "subject", "subjectCollection": "gadgets", "subjectId": id}),
            ),
        )
        .await;
    let sweep = sweep_of(&h, History).await;
    let out = sweep.sweep(&h.scope, yearly(), &Extra::Int(0)).await.unwrap();
    assert_eq!(out.deleted, 0, "a held record keeps its versions");
    let hold_id = hold["id"].as_str().unwrap();
    let released = json!({"data": {"type": "legal-holds", "id": hold_id, "attributes": {"status": "RELEASED"}}});
    let (status, body) = h
        .call(Method::PATCH, &format!("legal-holds/{hold_id}"), Some(released))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let out = sweep.sweep(&h.scope, yearly(), &Extra::Int(0)).await.unwrap();
    assert_eq!(out.deleted, 2, "released: the old versions go");
    h.stop().await;
}

/// A token of the harness admin named `name`, expiring in `expires` days (negative: ago) and
/// revoked `revoked` days ago.
async fn token(h: &Harness, name: &str, expires: i32, revoked: Option<i32>) {
    let revoked = revoked.map_or("NULL".to_owned(), |days| {
        format!("now() - make_interval(days => {days})")
    });
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO personal_access_token (id, tenant_id, user_id, name, token_prefix, token_hash, \
             expires_at, created_at, revoked_at) \
             VALUES (gen_random_uuid(), '{tenant}', '{user}', '{name}', 'klt_abcd', \
             decode(md5(random()::text) || md5(random()::text), 'hex'), \
             now() + make_interval(days => {expires}), now() - interval '2 years', {revoked})",
            tenant = h.scope.id().as_uuid(),
            user = h.admin,
        ))
        .await;
}

/// C12: a token goes once its end (revoked, or expired) is older than the window; a live token
/// never does.
#[sqlx::test(migrations = false)]
async fn ended_tokens_go_after_the_window_live_ones_never(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    token(&h, "revoked-long-ago", 100, Some(100)).await;
    token(&h, "expired-long-ago", -100, None).await;
    token(&h, "revoked-lately", 100, Some(10)).await;
    token(&h, "expired-lately", -10, None).await;
    token(&h, "live", 30, None).await;
    token(&h, "live-for-years", 3000, None).await;
    let sweep = sweep_of(&h, Pats).await;
    let (read, _) = sweep.bounds(&h.scope).await;
    assert_eq!((read.max_age_days, read.dry_run), (90, true));
    let out = sweep
        .sweep(
            &h.scope,
            Bounds {
                max_age_days: 90,
                ..armed()
            },
            &Extra::None,
        )
        .await
        .unwrap();
    assert_eq!(out.deleted, 2);
    let names: Vec<String> = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar("SELECT name FROM personal_access_token ORDER BY name")
            .fetch_all(&mut admin)
            .await
            .unwrap()
    };
    assert_eq!(names, ["expired-lately", "live", "live-for-years", "revoked-lately"]);
    h.stop().await;
}

/// An invitation row of the harness admin to the root, written `days` days ago.
async fn invitation(h: &Harness, days: i32) -> Uuid {
    let id = Uuid::now_v7();
    let tenant = h.scope.id().as_uuid();
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO org_node_invitation (id, tenant_id, org_node_id, inviter_id, binding_node_id, \
             profile_id, org_assignment_id, user_id, existing_user, user_type, subject_generation, \
             initiator, created_at) \
             VALUES ('{id}', '{tenant}', '{tenant}', '{user}', '{tenant}', gen_random_uuid(), \
             gen_random_uuid(), '{user}', true, 'INTERNAL', repeat('A', 130), '{{}}'::jsonb, \
             now() - make_interval(days => {days}))",
            user = h.admin,
        ))
        .await;
    id
}

/// Kn-dev spec p9/07 R23: an invitation row goes once it is older than the window (30 days by
/// default, not a dry run); a newer one stays.
#[sqlx::test(migrations = false)]
async fn invitations_go_after_the_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invitation(&h, 45).await;
    invitation(&h, 31).await;
    let kept = [invitation(&h, 29).await, invitation(&h, 0).await];
    let sweep = sweep_of(&h, Invitations).await;
    let (read, _) = sweep.bounds(&h.scope).await;
    assert_eq!((read.max_age_days, read.dry_run), (30, false));
    let out = sweep
        .sweep(
            &h.scope,
            Bounds {
                max_age_days: read.max_age_days,
                ..armed()
            },
            &Extra::None,
        )
        .await
        .unwrap();
    assert_eq!(out.deleted, 2);
    let left: Vec<Uuid> = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM org_node_invitation ORDER BY created_at DESC")
            .fetch_all(&mut admin)
            .await
            .unwrap()
    };
    assert_eq!(left, [kept[1], kept[0]]);
    h.stop().await;
}

/// A usage row of `key` for the period starting at `start` (SQL).
async fn usage(h: &Harness, key: &str, start: &str) {
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO quota_usage (id, tenant_id, key, period_start, used, updated_at) \
             VALUES (gen_random_uuid(), '{tenant}', '{key}', {start}, 1, now())",
            tenant = h.scope.id().as_uuid(),
        ))
        .await;
}

/// C13: a period goes once it ended before the cutoff, by its key's period length; the current
/// period of a key never does.
#[sqlx::test(migrations = false)]
async fn ended_periods_go_the_current_one_never(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    const DAY: &str = "date_trunc('day', now())";
    const MONTH: &str = "date_trunc('month', now())";
    for (key, start) in [
        ("test.daily", format!("{DAY} - interval '36 days'")),
        ("test.daily", format!("{DAY} - interval '34 days'")),
        ("test.daily", DAY.to_owned()),
        ("test.monthly", format!("{MONTH} - interval '3 months'")),
        ("test.monthly", format!("{MONTH} - interval '1 month'")),
        ("test.monthly", MONTH.to_owned()),
    ] {
        usage(&h, key, &start).await;
    }
    let monthly = vec!["test.monthly".to_owned()];
    let sweep = sweep_of(&h, QuotaUsage::new(monthly.clone())).await;
    let (read, extra) = sweep.bounds(&h.scope).await;
    assert_eq!((read.max_age_days, read.dry_run), (400, true));
    assert_eq!(extra, Extra::Texts(monthly.clone()));
    let out = sweep
        .sweep(
            &h.scope,
            Bounds {
                max_age_days: 35,
                ..armed()
            },
            &Extra::Texts(monthly),
        )
        .await
        .unwrap();
    assert_eq!(out.deleted, 2);
    let left: Vec<(String, i32)> = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_as(
            "SELECT key, round(extract(epoch FROM date_trunc('day', now()) - period_start) / 86400)::integer \
             FROM quota_usage WHERE key LIKE 'test.%' ORDER BY key, period_start",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap()
    };
    let daily: Vec<i32> = left
        .iter()
        .filter(|(k, _)| k == "test.daily")
        .map(|(_, d)| *d)
        .collect();
    assert_eq!(daily, vec![34, 0]);
    assert_eq!(left.iter().filter(|(k, _)| k == "test.monthly").count(), 2, "{left:?}");
    // The period length comes from the quota catalog.
    let catalog = sweep_of(&h, QuotaUsage::new(core_settings::quota::monthly_keys())).await;
    assert_eq!(
        catalog.bounds(&h.scope).await.1,
        Extra::Texts(core_settings::quota::monthly_keys())
    );
    h.stop().await;
}

/// A flow of the tenant, with `retention_days` when given.
async fn a_flow(h: &Harness, name: &str, retention_days: Option<i32>) -> Uuid {
    let id = Uuid::now_v7();
    let days = retention_days.map_or("NULL".to_owned(), |d| d.to_string());
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO flow (id, tenant_id, name, display_name, trigger, definition, retention_days, updated_at) \
             VALUES ('{id}', '{tenant}', '{name}', '{name}', '{{\"type\": \"manual\"}}', '{{}}', {days}, now())",
            tenant = h.scope.id().as_uuid()
        ))
        .await;
    id
}

/// A run of `flow` (none: its flow was deleted) under `parent` (none: a root), `status`, ended
/// `days` ago when final; and `steps` step rows.
async fn a_run(h: &Harness, flow: Option<Uuid>, parent: Option<Uuid>, status: &str, days: i32, steps: i32) -> Uuid {
    let id = Uuid::now_v7();
    let tenant = h.scope.id().as_uuid();
    let flow_id = flow.map_or("NULL".to_owned(), |f| format!("'{f}'"));
    let parent_id = parent.map_or("NULL".to_owned(), |p| format!("'{p}'"));
    let root = match parent {
        None => format!("'{id}'"),
        Some(p) => format!("(SELECT root_run_id FROM flow_run WHERE id = '{p}')"),
    };
    let finished = if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&status) {
        format!("now() - make_interval(days => {days})")
    } else {
        "NULL".to_owned()
    };
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO flow_run (id, tenant_id, flow_id, flow_name, flow_display_name, flow_version, status, trigger, \
             actor_source, queued_at, finished_at, parent_run_id, root_run_id, org_node_id, bound_at) \
             VALUES ('{id}', '{tenant}', {flow_id}, 'f', 'f', 1, '{status}', '{{\"type\": \"manual\"}}', 'CALLER', \
             now() - make_interval(days => {days}), {finished}, {parent_id}, {root}, '{tenant}', now())"
        ))
        .await;
    for sequence in 1..=steps {
        h.tdb
            .run_as_platform(&format!(
                "INSERT INTO flow_run_step (id, tenant_id, run_id, sequence, state_name, state_type, status, started_at, \
                 org_node_id) VALUES (gen_random_uuid(), '{tenant}', '{id}', {sequence}, 's', 'Pass', 'SUCCEEDED', now(), \
                 '{tenant}')"
            ))
            .await;
    }
    id
}

/// Whether run `id` is still there.
async fn run_exists(h: &Harness, id: Uuid) -> bool {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM flow_run WHERE id = $1)")
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// C9: an old final root goes with its descendants and their step rows; `deleted` counts roots.
/// A recent root, and a waiting one, stay.
#[sqlx::test(migrations = false)]
async fn root_runs_go_with_descendants_and_steps(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let flow = a_flow(&h, "old_tree", None).await;
    let root = a_run(&h, Some(flow), None, "SUCCEEDED", 100, 2).await;
    let child = a_run(&h, Some(flow), Some(root), "SUCCEEDED", 100, 1).await;
    let grandchild = a_run(&h, Some(flow), Some(child), "FAILED", 100, 1).await;
    let recent = a_run(&h, Some(flow), None, "SUCCEEDED", 10, 1).await;
    let waiting = a_run(&h, Some(flow), None, "WAITING", 100, 1).await;
    let out = sweep_of(&h, FlowRuns)
        .await
        .sweep(&h.scope, armed(), &Extra::None)
        .await
        .unwrap();
    assert_eq!((out.matched, out.deleted), (1, 1));
    for gone in [root, child, grandchild] {
        assert!(!run_exists(&h, gone).await);
    }
    assert!(run_exists(&h, recent).await && run_exists(&h, waiting).await);
    assert_eq!(number(&h, "SELECT count(*) FROM flow_run_step").await, 2);
    h.stop().await;
}

/// C9 (spec p3/08 C13): a run's signals go with it, a delivered one and a discarded one alike;
/// a kept run keeps its signals.
#[sqlx::test(migrations = false)]
async fn signals_go_with_their_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let flow = a_flow(&h, "signalled", None).await;
    let old = a_run(&h, Some(flow), None, "SUCCEEDED", 100, 1).await;
    let recent = a_run(&h, Some(flow), None, "CANCELLED", 10, 0).await;
    for (run, status) in [(old, "DELIVERED"), (old, "DISCARDED"), (recent, "DISCARDED")] {
        h.tdb
            .run_as_platform(&format!(
                "INSERT INTO flow_signal (id, tenant_id, run_id, name, payload, status, org_node_id) \
                 VALUES (gen_random_uuid(), '{tenant}', '{run}', 'go', '{{}}', '{status}', '{tenant}')",
                tenant = h.scope.id().as_uuid()
            ))
            .await;
    }
    let out = sweep_of(&h, FlowRuns)
        .await
        .sweep(&h.scope, armed(), &Extra::None)
        .await
        .unwrap();
    assert_eq!((out.matched, out.deleted), (1, 1));
    assert!(!run_exists(&h, old).await && run_exists(&h, recent).await);
    assert_eq!(number(&h, "SELECT count(*) FROM flow_signal").await, 1);
    h.stop().await;
}

/// C9: a flow's `retentionDays` replaces the setting, shorter or longer.
#[sqlx::test(migrations = false)]
async fn a_flows_retention_days_replaces_the_setting_both_ways(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let short = a_flow(&h, "short", Some(5)).await;
    let long = a_flow(&h, "long", Some(365)).await;
    let short_gone = a_run(&h, Some(short), None, "SUCCEEDED", 10, 0).await;
    let short_kept = a_run(&h, Some(short), None, "SUCCEEDED", 2, 0).await;
    let long_kept = a_run(&h, Some(long), None, "FAILED", 100, 0).await;
    let long_gone = a_run(&h, Some(long), None, "CANCELLED", 400, 0).await;
    let out = sweep_of(&h, FlowRuns)
        .await
        .sweep(&h.scope, armed(), &Extra::None)
        .await
        .unwrap();
    assert_eq!(out.deleted, 2);
    assert!(!run_exists(&h, short_gone).await && !run_exists(&h, long_gone).await);
    assert!(run_exists(&h, short_kept).await && run_exists(&h, long_kept).await);
    h.stop().await;
}

/// C9, p3/03 C17: a run whose flow was deleted keeps its name and uses the setting's window.
#[sqlx::test(migrations = false)]
async fn a_deleted_flows_runs_use_the_setting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let old = a_run(&h, None, None, "SUCCEEDED", 61, 1).await;
    let recent = a_run(&h, None, None, "SUCCEEDED", 59, 1).await;
    let out = sweep_of(&h, FlowRuns)
        .await
        .sweep(&h.scope, armed(), &Extra::None)
        .await
        .unwrap();
    assert_eq!(out.deleted, 1);
    assert!(!run_exists(&h, old).await && run_exists(&h, recent).await);
    h.stop().await;
}

/// C9: a child never goes without its root: an old final child of a running root stays, and so
/// does an old final root with a run still open below it.
#[sqlx::test(migrations = false)]
async fn a_child_of_a_running_root_stays(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let flow = a_flow(&h, "parent", None).await;
    let running = a_run(&h, Some(flow), None, "RUNNING", 100, 0).await;
    let child = a_run(&h, Some(flow), Some(running), "SUCCEEDED", 100, 1).await;
    let ended = a_run(&h, Some(flow), None, "FAILED", 100, 0).await;
    let open = a_run(&h, Some(flow), Some(ended), "WAITING", 100, 0).await;
    let out = sweep_of(&h, FlowRuns)
        .await
        .sweep(&h.scope, armed(), &Extra::None)
        .await
        .unwrap();
    assert_eq!((out.matched, out.deleted), (0, 0));
    for kept in [running, child, ended, open] {
        assert!(run_exists(&h, kept).await);
    }
    h.stop().await;
}

/// The tenant's `(name, jobType, active)` of the seeded retention rows.
async fn seeded_rows(h: &Harness, tenant: &TenantScope) -> Vec<(String, String, bool)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT name, job_type, active FROM scheduled_job WHERE tenant_id = $1 AND name LIKE '%-retention' \
         ORDER BY name",
    )
    .bind(tenant.id().as_uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// Core's own rows: kn-notify's `email-log-retention` comes with its registered version (kn-dev
/// spec p4/07 C27), which this stack does not have.
fn expected_rows() -> Vec<(String, String, bool)> {
    let mut rows: Vec<(String, String, bool)> = SEEDED_ROWS
        .iter()
        .map(|(name, ty)| ((*name).to_owned(), (*ty).to_owned(), true))
        .collect();
    rows.sort();
    rows
}

/// C2: every tenant has one active row per retention type, each at its own time.
#[sqlx::test(migrations = false)]
async fn every_tenant_gets_each_retention_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (other, _) = h.other_tenant("tenant-b").await;
    for tenant in [&h.scope, &other] {
        assert_eq!(seeded_rows(&h, tenant).await, expected_rows());
    }
    let crons: BTreeSet<String> = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar("SELECT cron FROM scheduled_job WHERE tenant_id = $1 AND name LIKE '%-retention'")
            .bind(h.scope.id().as_uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap()
            .into_iter()
            .collect()
    };
    assert_eq!(crons.len(), expected_rows().len(), "{crons:?}");
    h.stop().await;
}

/// C2: `migrate` gives a tenant that existed before the slice its rows: one whose installed
/// packages are older and that has no retention row.
#[sqlx::test(migrations = false)]
async fn migrate_seeds_rows_for_existing_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = h.scope.id().as_uuid();
    h.tdb
        .run_as_platform(&format!(
            "DELETE FROM package_resource WHERE tenant_id = '{tenant}' AND resource_type = 'scheduled-jobs'; \
             DELETE FROM scheduled_job WHERE tenant_id = '{tenant}' AND name LIKE '%-retention'; \
             UPDATE package_install SET package_hash = 'before-p3-04' WHERE tenant_id = '{tenant}'"
        ))
        .await;
    assert!(seeded_rows(&h, &h.scope).await.is_empty());
    kn_db::migrate::run(
        &h.tdb.database(),
        &[crate::schema::migrations()],
        &crate::migrate::database_steps(CoreSegments::new(None)),
        &DbOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(seeded_rows(&h, &h.scope).await, expected_rows());
    h.stop().await;
}

/// An idempotency key row of the harness admin, created `hours` hours ago.
async fn key_row(h: &Harness, key: &str, hours: i32) {
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO idempotency_key (id, tenant_id, principal, key, request_digest, request_id, created_at) \
             VALUES (gen_random_uuid(), '{tenant}', '{user}', '{key}', repeat('a', 64), 'r', \
                     now() - make_interval(hours => {hours}))",
            tenant = h.scope.id().as_uuid(),
            user = h.admin,
        ))
        .await;
}

/// Kn-dev spec p10/02 R19: a key goes once it is older than `atomic.idempotency-ttl-hours`, counted
/// in hours (a day's window does not keep a key for days); a younger one stays.
#[sqlx::test(migrations = false)]
async fn idempotency_keys_go_after_their_window_in_hours(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    key_row(&h, "old-a", 30).await;
    key_row(&h, "old-b", 25).await;
    key_row(&h, "young-a", 23).await;
    key_row(&h, "young-b", 1).await;
    let sweep = sweep_of(&h, Idempotency).await;
    let (read, _) = sweep.bounds(&h.scope).await;
    assert_eq!((read.max_age_days, read.dry_run), (24, false));
    let out = sweep
        .sweep(
            &h.scope,
            Bounds {
                max_age_days: 24,
                ..armed()
            },
            &Extra::None,
        )
        .await
        .unwrap();
    assert_eq!(out.deleted, 2);
    let keys: Vec<String> = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar("SELECT key FROM idempotency_key ORDER BY key")
            .fetch_all(&mut admin)
            .await
            .unwrap()
    };
    assert_eq!(keys, ["young-a", "young-b"]);
    h.stop().await;
}

/// A transition row of the harness tenant created `days` ago (the root node, a made-up record).
async fn transition_row(h: &Harness, days: i32) {
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO record_transition (id, tenant_id, org_node_id, collection_name, record_id, lifecycle, \
             transition, from_state, to_state, change_source, created_at) \
             SELECT gen_random_uuid(), '{tenant}', n.id, 'quotes', gen_random_uuid(), 'quote-flow', 'send', \
             'draft', 'sent', 'API', now() - make_interval(days => {days}) \
             FROM org_node n WHERE n.tenant_id = '{tenant}' AND n.parent_id IS NULL",
            tenant = h.scope.id().as_uuid(),
        ))
        .await;
}

/// Kn-dev spec p10/01 R27: the seeded window `0` keeps every transition record (a run does
/// nothing); a window deletes only the rows older than it, oldest first, and a dry run matches
/// the same rows and deletes none. The select goes through `record_transition_age` (`each_predicate_uses_its_index`)
/// and counts no table (`no_count_star`).
#[sqlx::test(migrations = false)]
async fn transition_records_are_kept_until_a_window_is_set(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for days in [400, 200, 40, 1] {
        transition_row(&h, days).await;
    }
    const ROWS: &str = "SELECT count(*) FROM record_transition";
    let sweep = sweep_of(&h, Transitions).await;
    assert!(sweep.kept(&h.scope).await, "the seeded window keeps every row");
    assert_eq!(number(&h, ROWS).await, 4);

    tenant_setting(&h, &h.scope, "lifecycles.transition-retention-days", "90").await;
    let sweep = sweep_of(&h, Transitions).await;
    assert!(!sweep.kept(&h.scope).await);
    let (read, extra) = sweep.bounds(&h.scope).await;
    assert_eq!((read.max_age_days, read.dry_run), (90, false));
    let dry = sweep
        .sweep(
            &h.scope,
            Bounds {
                max_age_days: 90,
                ..bounds(true, 100, 10)
            },
            &extra,
        )
        .await
        .unwrap();
    assert_eq!((dry.matched, dry.deleted), (2, 0));
    assert_eq!(number(&h, ROWS).await, 4);
    let out = sweep
        .sweep(
            &h.scope,
            Bounds {
                max_age_days: 90,
                ..armed()
            },
            &extra,
        )
        .await
        .unwrap();
    assert_eq!(out.deleted, 2);
    assert_eq!(number(&h, ROWS).await, 2);
    h.stop().await;
}
