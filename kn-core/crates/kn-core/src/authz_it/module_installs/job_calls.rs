//! Kn-dev spec p4/04 C15–C18 on the core process as `serve` wires it, with the recording module
//! of spec p4/03's cases: a module's job type runs by calling the tenant's install of the module.

use super::*;

const MODULE: &str = "acc-jobs";
const JOB: &str = "nightly-sync";
const SCHEDULE: &str = "acc-jobs-nightly-sync";
const SCHEDULES: &str = "scheduled-jobs";
const RUNS: &str = "job-runs";

fn job_type_key() -> String {
    format!("{MODULE}.{JOB}")
}

/// The package's `job-types` row of the job (C15).
fn job_type_row() -> Value {
    json!({
        "key": job_type_key(),
        "displayName": "Nightly sync",
        "description": "Syncs the module's data once a night.",
        "owner": format!("module:{MODULE}"),
        "scopes": ["tenant"],
        "runsAs": "system",
        "parametersSchema": {"type": "object", "additionalProperties": false,
            "properties": {"full": {"type": "boolean"}}},
        "outputSchema": {"type": "object"},
        "timeoutSeconds": 30,
        "retry": {"maxAttempts": 3, "backoffSeconds": 60}
    })
}

/// A schedule of the job that no test's clock reaches: 1 January, midnight.
fn schedule_row(name: &str) -> Value {
    json!({
        "name": name,
        "description": "The module's own schedule.",
        "jobType": job_type_key(),
        "parameters": {"full": true},
        "cron": "0 0 1 1 *",
        "timeZone": "UTC",
        "active": true,
        "overlap": "skip",
        "missedRuns": "once"
    })
}

/// A version with one job, its type and its packaged schedule (C15, C16).
fn with_job(version: &str) -> Version<'_> {
    Version {
        id: MODULE,
        version,
        files: vec![
            records("job-types", json!([job_type_row()])),
            records(SCHEDULES, json!([schedule_row(SCHEDULE)])),
        ],
        permissions: json!({}),
    }
}

fn manifest_jobs() -> Value {
    json!({"jobs": [{"key": JOB, "timeoutMs": 30_000}]})
}

/// Stores and installs the version; the install's id once its `installed` notice settled.
async fn installed(f: &Fixture) -> Uuid {
    let version = f.stored_with(&with_job("1.0.0"), &manifest_jobs()).await;
    let (install, _) = f.install(&version).await;
    assert_eq!(f.settled(install).await.status, "active");
    install
}

/// The ids of tenant `b`'s schedules named `name`.
async fn schedules(f: &Fixture, name: &str) -> Vec<String> {
    let path = api_path(&f.h.b, &format!("{SCHEDULES}?filter[name][eq]={name}"));
    let (status, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect()
}

/// A run now of `schedule` (spec p3/01 C10); the run's id.
async fn run_now(f: &Fixture, schedule: &str) -> String {
    let body = json!({"data": {"type": RUNS, "attributes": {}, "relationships": {
        "scheduledJob": {"data": {"type": SCHEDULES, "id": schedule}}}}});
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, RUNS),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["jobType"], job_type_key(), "{body}");
    resource_id(&body)
}

/// The run's attributes once it is final (20 s at most): the process's own job workers run it.
async fn finished(f: &Fixture, run: &str) -> Value {
    let path = api_path(&f.h.b, &format!("{RUNS}/{run}"));
    let mut last = Value::Null;
    for _ in 0..200 {
        let (status, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        last = body["data"]["attributes"].clone();
        if matches!(
            last["status"].as_str(),
            Some("SUCCEEDED" | "FAILED" | "SKIPPED" | "CANCELLED")
        ) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the run never ended: {last}");
}

/// The module's requests to its job.
fn job_calls(f: &Fixture) -> Vec<super::super::module_calls::Seen> {
    f.module
        .requests()
        .into_iter()
        .filter(|seen| seen.target().starts_with("/jobs/"))
        .collect()
}

async fn health_rows(f: &Fixture) -> i64 {
    f.h.count("SELECT count(*) FROM tenant_module_health WHERE tenant_id = $1", &f.h.b)
        .await
}

/// R12, C15, C17 (Annex B): a run now of a module's job type calls `POST {baseUrl}/jobs/{key}`,
/// signed, with the principal token, the run's id as the idempotency key and the `job-call.v1`
/// body; the module's output is stored on the run, which ends `SUCCEEDED`.
#[sqlx::test(migrations = false)]
async fn a_run_of_a_modules_job_type_calls_the_modules_job(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    installed(&f).await;
    let schedule = schedules(&f, SCHEDULE).await.remove(0);
    f.module.answer(Answer::ok(r#"{"output": {"rows": 42}}"#));

    let run = run_now(&f, &schedule).await;
    let done = finished(&f, &run).await;
    assert_eq!(done["status"], "SUCCEEDED", "{done}");
    assert_eq!(done["output"], json!({"rows": 42}), "{done}");
    assert_eq!(done["attempts"], 1, "{done}");
    assert_eq!(done["errorCode"], Value::Null, "{done}");

    let calls = job_calls(&f);
    assert_eq!(calls.len(), 1, "one call for one attempt");
    let seen = &calls[0];
    assert!(
        seen.head.starts_with("POST /jobs/nightly-sync HTTP/1.1\r\n"),
        "{}",
        seen.head
    );
    let assertion = seen.header("authorization").unwrap();
    assert!(
        assertion.starts_with("Bearer ") && assertion.len() > 100,
        "a signed call"
    );
    assert_eq!(seen.header("kn-access-token").as_deref(), Some(TOKEN_CANARY));
    assert_eq!(seen.header("idempotency-key").as_deref(), Some(run.as_str()));
    assert_eq!(seen.header("content-type").as_deref(), Some("application/json"));
    let body: Value = serde_json::from_slice(&seen.body).unwrap();
    let mut members: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    members.sort_unstable();
    assert_eq!(
        members,
        [
            "attempt",
            "dueAt",
            "job",
            "parameters",
            "runId",
            "settings",
            "timeoutMs"
        ]
    );
    assert_eq!(body["runId"], run.as_str());
    assert_eq!(body["job"], JOB);
    assert_eq!(body["attempt"], 1);
    assert_eq!(body["parameters"], json!({"full": true}));
    assert_eq!(body["settings"], json!({}));
    assert!(
        body["dueAt"].as_str().unwrap().parse::<jiff::Timestamp>().is_ok(),
        "{body}"
    );
    let timeout = body["timeoutMs"].as_u64().unwrap();
    assert!((1..=30_000).contains(&timeout), "{body}");

    // A success on a healthy install writes nothing to the breaker (C28).
    assert_eq!(health_rows(&f).await, 0);
    let path = api_path(&f.h.b, &format!("{SCHEDULES}/{schedule}"));
    let (_, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    assert_eq!(body["data"]["attributes"]["lastStatus"], "SUCCEEDED", "{body}");
}

/// C17, C29: a `4xx` fails the run `HANDLER_FAILED` with the module's first error code, is not
/// retried although the type allows three attempts, and never counts against the breaker; `202`
/// fails it `MODULE_ANSWER_INVALID`.
#[sqlx::test(migrations = false)]
async fn a_jobs_4xx_fails_the_run_handler_failed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    installed(&f).await;
    let schedule = schedules(&f, SCHEDULE).await.remove(0);
    f.module.answer(Answer {
        status: 422,
        ..Answer::ok(r#"{"errors": [{"status": "422", "code": "SYNC_WINDOW_CLOSED", "detail": "Not now"}]}"#)
    });

    let run = run_now(&f, &schedule).await;
    let done = finished(&f, &run).await;
    assert_eq!(done["status"], "FAILED", "{done}");
    assert_eq!(done["errorCode"], "HANDLER_FAILED", "{done}");
    assert_eq!(done["errorDetail"], "SYNC_WINDOW_CLOSED", "{done}");
    assert_eq!(done["attempts"], 1, "{done}");
    assert_eq!(job_calls(&f).len(), 1, "a 4xx is final: no second attempt");
    assert_eq!(health_rows(&f).await, 0, "a 4xx never counts against the breaker");
    let queued =
        f.h.count(
            "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'core.job-run'",
            &f.h.b,
        )
        .await;
    assert_eq!(queued, 0, "the queue job ended with the run");

    // A job has no async form.
    f.module.answer(Answer {
        status: 202,
        ..Answer::ok("{}")
    });
    let run = run_now(&f, &schedule).await;
    let done = finished(&f, &run).await;
    assert_eq!(done["status"], "FAILED", "{done}");
    assert_eq!(done["errorCode"], "HANDLER_FAILED", "{done}");
    assert_eq!(done["errorDetail"], "MODULE_ANSWER_INVALID", "{done}");
    assert_eq!(job_calls(&f).len(), 2);
    assert_eq!(health_rows(&f).await, 0);
}

/// C18: a run of an install that is not `active` is `SKIPPED` with reason `MODULE_NOT_ACTIVE`,
/// a run now included, and the module is not called.
#[sqlx::test(migrations = false)]
async fn a_disabled_installs_job_run_is_skipped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let install = installed(&f).await;
    let schedule = schedules(&f, SCHEDULE).await.remove(0);
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.settled(install).await.status, "disabled");

    let run = run_now(&f, &schedule).await;
    let done = finished(&f, &run).await;
    assert_eq!(done["status"], "SKIPPED", "{done}");
    assert_eq!(done["reason"], "MODULE_NOT_ACTIVE", "{done}");
    assert_eq!(done["errorCode"], Value::Null, "{done}");
    assert_eq!(done["output"], Value::Null, "{done}");
    assert!(job_calls(&f).is_empty(), "a disabled module is not called");
    assert_eq!(health_rows(&f).await, 0);
    let path = api_path(&f.h.b, &format!("{SCHEDULES}/{schedule}"));
    let (_, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    assert_eq!(body["data"]["attributes"]["lastStatus"], "SKIPPED", "{body}");
}

/// C16: the package's schedule of its own job type exists after the install, and the uninstall
/// removes it with the type.
#[sqlx::test(migrations = false)]
async fn a_packaged_schedule_is_created_at_install_and_removed_at_uninstall(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, &[]).await;
    assert!(schedules(&f, SCHEDULE).await.is_empty());
    let install = installed(&f).await;
    let found = schedules(&f, SCHEDULE).await;
    assert_eq!(found.len(), 1, "the packaged schedule");
    let path = api_path(&f.h.b, &format!("{SCHEDULES}/{}", found[0]));
    let (_, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    let row = &body["data"]["attributes"];
    assert_eq!(row["jobType"], job_type_key(), "{body}");
    assert_eq!(row["cron"], "0 0 1 1 *", "{body}");
    assert_eq!(row["runAs"], Value::Null, "{body}");
    let types = api_path(&f.h.b, &format!("job-types?filter[key][eq]={}", job_type_key()));
    let (_, body) = f.h.get(&types, &f.h.b, f.h.b.admin).await;
    assert_eq!(body["data"].as_array().map(Vec::len), Some(1), "{body}");

    f.applied(&uninstall_of(install, false), true).await;
    assert!(
        schedules(&f, SCHEDULE).await.is_empty(),
        "the schedule goes with the install"
    );
    let (_, body) = f.h.get(&types, &f.h.b, f.h.b.admin).await;
    assert_eq!(body["data"].as_array().map(Vec::len), Some(0), "{body}");
}

/// C16: a schedule the tenant added of the module's job type goes with the type. The uninstall
/// plan lists it under `destructive`, keeps no row as `in-use`, and the apply needs the consent.
#[sqlx::test(migrations = false)]
async fn a_tenants_own_schedule_of_the_job_type_goes_with_the_uninstall(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    const OWN: &str = "acc-tenant-own";
    let f = Fixture::new(pool, connect, &[]).await;
    let install = installed(&f).await;
    let body = json!({"data": {"type": SCHEDULES, "attributes": {
        "name": OWN, "jobType": job_type_key(), "parameters": {}, "cron": "0 0 1 1 *", "timeZone": "UTC"}}});
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, SCHEDULES),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let planned = uninstall_of(install, false);
    let (status, plan) = f.plan(&planned).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let attributes = &plan["data"]["attributes"];
    assert_eq!(attributes["blockers"], json!([]), "{plan}");
    let destructive = attributes["destructive"].as_array().unwrap();
    for (kind, key) in [
        ("job-types", job_type_key()),
        (SCHEDULES, SCHEDULE.to_owned()),
        (SCHEDULES, OWN.to_owned()),
    ] {
        let row = json!({"type": kind, "key": key});
        assert_eq!(destructive.iter().filter(|d| **d == row).count(), 1, "{row} in {plan}");
    }
    assert_eq!(attributes["package"]["kept"], json!([]), "{plan}");

    let digest = plan["data"]["id"].as_str().unwrap();
    let (status, body) = f.apply(&planned, digest, false).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(schedules(&f, OWN).await.len(), 1, "a refused apply removes nothing");

    let (status, body) = f.apply(&planned, digest, true).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(
        schedules(&f, OWN).await.is_empty(),
        "the tenant's schedule goes with the type"
    );
    assert!(schedules(&f, SCHEDULE).await.is_empty());
    let types = api_path(&f.h.b, &format!("job-types?filter[key][eq]={}", job_type_key()));
    let (_, body) = f.h.get(&types, &f.h.b, f.h.b.admin).await;
    assert_eq!(body["data"].as_array().map(Vec::len), Some(0), "{body}");
}
