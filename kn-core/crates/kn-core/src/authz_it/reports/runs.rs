//! Runs in the background and the results they leave (kn-dev spec p11/02 R7, R27, R28).

use core_jobs::run::{TypeHandler as _, TypeRun};

use super::*;

const RUNS: &str = "report-runs";

impl World {
    /// `report` queued by `user`.
    async fn queued(&self, user: Uuid, at: Option<Binding>, report: &str) -> String {
        let body = json!({"data": {"type": RUNS, "attributes": {"mode": "background"}, "relationships": {
            "report": {"data": {"type": REPORTS, "id": report}},
        }}});
        let (status, body) = self.call(user, at, Method::POST, RUNS, Some(body)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        assert_eq!(body["data"]["attributes"]["status"], "queued", "{body}");
        id_in(&body)
    }

    /// Waits until the run `id` of `user` ended; its attributes.
    async fn ended(&self, user: Uuid, id: &str) -> Value {
        let mut last = Value::Null;
        for _ in 0..300 {
            let (status, body) = self.call(user, None, Method::GET, &format!("{RUNS}/{id}"), None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            last = body["data"]["attributes"].clone();
            if !["queued", "running"].contains(&last["status"].as_str().unwrap()) {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("never ended: {last}");
    }

    pub(super) async fn result(&self, user: Uuid, at: Option<Binding>, id: &str) -> (StatusCode, Value) {
        self.call(user, at, Method::GET, &format!("{RUNS}/{id}/result"), None)
            .await
    }

    async fn outdated(&self, at: Option<Binding>, id: &str, why: &str) {
        let (mut status, mut body) = (StatusCode::OK, Value::Null);
        // A grant takes a moment to arrive.
        for _ in 0..200 {
            (status, body) = self.result(self.reader, at, id).await;
            if status != StatusCode::OK {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(
            (status, code(&body)),
            (StatusCode::CONFLICT, "REPORT_RESULT_OUTDATED"),
            "{why}: {body}"
        );
    }

    async fn sql(&self, sql: &'static str, id: Uuid) {
        self.h.execute(sql, self.h.b.uuid(), id).await;
    }
}

/// R27: a run in the background is its person's as they are when it starts. While it waits the
/// report is taken from them, so it fails and says no more; someone it is still shared with gets
/// their figures, sealed and theirs alone.
#[sqlx::test(migrations = false)]
async fn background_runs_as_the_caller_now(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let mine = w.create(w.owner, None, "mine").await;
    let (status, body) = w
        .share(w.owner, &mine, ("profile", "profiles", w.readers), json!({}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = w.queued(w.reader, None, &mine).await;
    let ended = w.ended(w.reader, &run).await;
    assert_eq!(ended["status"], "completed", "{ended}");
    assert_eq!(ended["datasets"], json!([{"key": "jobs", "status": "ok"}]), "{ended}");
    let (status, body) = w.result(w.reader, None, &run).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["datasets"][0]["key"], "jobs", "{body}");
    // Nobody else's, the report's owner and an administrator among them (R7).
    for user in [w.owner, w.portal, t.admin] {
        let (status, body) = w.call(user, None, Method::GET, &format!("{RUNS}/{run}"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let (status, body) = w.result(user, None, &run).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let (_, body) = w.call(user, None, Method::GET, RUNS, None).await;
        assert_eq!(body["data"], json!([]), "{body}");
    }
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT result FROM report_run_result WHERE tenant_id = $1")
        .bind(t.uuid())
        .fetch_one(&mut w.h.tdb.admin().await)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("jobs"), "it is sealed");

    // The queue stands still while the share goes. Three waiting are one too many.
    let mut admin = w.h.tdb.admin().await;
    sqlx::query("CREATE OR REPLACE FUNCTION kn_test_hold() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN IF NEW.kind = 'core.report.run' THEN NEW.run_at := now() + interval '1 hour'; END IF; RETURN NEW; END $$")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER kn_test_hold BEFORE INSERT ON job_queue FOR EACH ROW EXECUTE FUNCTION kn_test_hold()")
        .execute(&mut admin)
        .await
        .unwrap();
    let first = w.queued(w.reader, None, &mine).await;
    let second = w.queued(w.reader, None, &mine).await;
    let third = json!({"data": {"type": RUNS, "attributes": {"mode": "background"}, "relationships": {
        "report": {"data": {"type": REPORTS, "id": mine}},
    }}});
    let (status, body) = w.call(w.reader, None, Method::POST, RUNS, Some(third)).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::TOO_MANY_REQUESTS, "REPORT_BUSY"),
        "{body}"
    );
    let (status, body) = w.result(w.reader, None, &first).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REPORT_RUN_NOT_ENDED"),
        "{body}"
    );
    let stop = |id: &str| Some(json!({"data": {"type": RUNS, "id": id, "attributes": {"status": "cancelled"}}}));
    let (status, body) = w
        .call(w.owner, None, Method::PATCH, &format!("{RUNS}/{second}"), stop(&second))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = w
        .call(
            w.reader,
            None,
            Method::PATCH,
            &format!("{RUNS}/{second}"),
            stop(&second),
        )
        .await;
    assert_eq!(
        (status, &body["data"]["attributes"]["status"]),
        (StatusCode::OK, &json!("cancelled")),
        "{body}"
    );
    let (status, body) = w
        .call(
            w.reader,
            None,
            Method::PATCH,
            &format!("{RUNS}/{second}"),
            stop(&second),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REPORT_RUN_ENDED"),
        "{body}"
    );
    w.unshare(&mine).await;
    sqlx::query("UPDATE job_queue SET run_at = now() WHERE kind = 'core.report.run'")
        .execute(&mut admin)
        .await
        .unwrap();
    let ended = w.ended(w.reader, &first).await;
    assert_eq!(
        (&ended["status"], &ended["datasets"]),
        (&json!("failed"), &json!([])),
        "{ended}"
    );
}

/// R28: a kept answer is served only while everything it was built with stands. Each case gets a
/// run of its own.
#[sqlx::test(migrations = false)]
async fn a_result_dies_with_its_access(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let north = Some(w.north[&w.reader]);
    let mine = w.create(w.owner, None, "mine").await;
    let (status, body) = w.share(w.owner, &mine, ("user", "users", w.reader), json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let fresh = async |at: Option<Binding>| {
        let run = w.queued(w.reader, at, &mine).await;
        assert_eq!(w.ended(w.reader, &run).await["status"], "completed");
        let (status, body) = w.result(w.reader, at, &run).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        run
    };
    // Built at one place, it is not another's.
    let run = fresh(None).await;
    w.outdated(north, &run, "another place").await;
    // The tree below that place.
    let run = fresh(north).await;
    let (status, body) =
        w.h.post(
            t,
            t.admin,
            "org-nodes",
            json!({"name": "north 2", "typeId": Value::Null, "parentId": w.tree.north}),
        )
        .await;
    if status == StatusCode::CREATED {
        w.outdated(north, &run, "a new node below").await;
    } else {
        // The type is this tenant's to name: move an existing node instead.
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        w.sql(
            "DELETE FROM org_node_closure WHERE tenant_id = $1 AND descendant_id = $2 AND depth > 0",
            w.tree.north_1,
        )
        .await;
        w.outdated(north, &run, "a node moved away").await;
    }
    // The definition.
    let run = fresh(None).await;
    let mut other = count_of_jobs();
    other["datasets"][0]["title"] = json!("All jobs");
    let patch = json!({"data": {"type": REPORTS, "id": mine, "attributes": {"definition": other}}});
    let (status, body) = w
        .call(w.owner, None, Method::PATCH, &format!("{REPORTS}/{mine}"), Some(patch))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    w.outdated(None, &run, "the definition").await;
    // A field that goes out of sight.
    let run = fresh(None).await;
    let title: Uuid = sqlx::query_scalar(
        "SELECT f.id FROM field f JOIN collection c ON c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = $2 AND f.name = 'title'",
    )
    .bind(t.uuid())
    .bind(JOBS)
    .fetch_one(&mut w.h.tdb.admin().await)
    .await
    .unwrap();
    let hide = json!({"profileId": w.readers, "fieldId": title, "visibility": "HIDDEN"});
    let (status, body) = w.h.post(t, t.admin, "profile-field-permissions", hide).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.outdated(None, &run, "a hidden field").await;
    // An erasure takes every result with it (R28).
    let run = fresh(None).await;
    let scope = w.h.scope(t).await;
    let mut tx =
        w.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    crate::reports::runs::forget_results(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    let (status, body) = w.result(w.reader, None, &run).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // The report itself, taken away: the run stays theirs, the figures do not.
    let run = fresh(None).await;
    w.unshare(&mine).await;
    let (status, body) = w.result(w.reader, None, &run).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// R7, R32: old runs and results past their time go; what waits or is new stays.
#[sqlx::test(migrations = false)]
async fn retention_deletes_old_runs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    w.h.off_the_clock(&["reports-retention"]).await;
    let t = &w.h.b;
    let mine = crate::testing::parse_any(&w.create(w.owner, None, "mine").await).unwrap();
    let mut admin = w.h.tdb.admin().await;
    let mut runs = BTreeMap::new();
    for (name, status, days, kept) in [
        ("old", "completed", 91, None),
        ("waiting", "queued", 91, None),
        ("recent", "completed", 89, Some("1 hour")),
        ("expired", "completed", 2, Some("-1 minute")),
    ] {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO report_run (id, tenant_id, report_id, user_id, mode, status, parameters, datasets, \
             definition_hash, created_by, updated_by, created_at) \
             VALUES ($1, $2, $3, $4, 'background', $5, '{}', '[]', repeat('0', 64), $4, $4, \
             now() - make_interval(days => $6))",
        )
        .bind(id)
        .bind(t.uuid())
        .bind(mine)
        .bind(w.owner)
        .bind(status)
        .bind(days)
        .execute(&mut admin)
        .await
        .unwrap();
        if let Some(kept) = kept {
            sqlx::query(
                "INSERT INTO report_run_result (id, tenant_id, result, fingerprint, expires_at) \
                 VALUES ($1, $2, decode(repeat('00', 47), 'hex'), decode(repeat('00', 32), 'hex'), now() + $3::text::interval)",
            )
            .bind(id)
            .bind(t.uuid())
            .bind(kept)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        runs.insert(id, name);
    }
    for (name, kept) in [("kept file", "1 hour"), ("expired file", "-1 minute")] {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO report_file (id, tenant_id, report_id, user_id, node_id, status, format, expires_at) \
             VALUES ($1, $2, $3, $4, $1, 'deleted', 'pdf', now() + $5::text::interval)",
        )
        .bind(id)
        .bind(t.uuid())
        .bind(mine)
        .bind(w.owner)
        .bind(kept)
        .execute(&mut admin)
        .await
        .unwrap();
        runs.insert(id, name);
    }
    // What is left of a deleted schedule: kept for the window, and while somebody's stop names it.
    for (name, days, stopped) in [
        ("gone lately", 89, false),
        ("gone", 91, false),
        ("gone and stopped", 91, true),
    ] {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO report_schedule_gone (id, tenant_id, report_id, owner_id, created_at) \
             VALUES ($1, $2, $3, $4, now() - make_interval(days => $5))",
        )
        .bind(id)
        .bind(t.uuid())
        .bind(mine)
        .bind(w.owner)
        .bind(days)
        .execute(&mut admin)
        .await
        .unwrap();
        if stopped {
            sqlx::query(
                "INSERT INTO report_delivery_stop (id, tenant_id, schedule_id, report_id, owner_id, user_id) \
                 VALUES ($1, $2, $3, $4, $5, $5)",
            )
            .bind(Uuid::now_v7())
            .bind(t.uuid())
            .bind(id)
            .bind(mine)
            .bind(w.owner)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        runs.insert(id, name);
    }
    let tenants = core_tenancy::TenantRegistry::new(w.h.db.clone());
    tenants.load().await.unwrap();
    let settings = crate::settings::over(&w.h.db, &tenants);
    settings.load().await.unwrap();
    let handler = core_jobs::retention::Retention::new(w.h.db.clone(), settings, crate::reports::retention::Reports);
    let (scope, parameters) = (w.h.scope(t).await, json!({}));
    let run = TypeRun {
        tenant: &scope,
        run_id: Uuid::now_v7(),
        parameters: &parameters,
        run_as: None,
        fan_out: None,
        due_at: jiff::Timestamp::now(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(60),
        attempt: 1,
    };
    let answer = handler.run(run).await.map_err(|error| format!("{error:?}")).unwrap();
    assert_eq!(
        (&answer.output["deleted"], &answer.output["remaining"]),
        (&json!(4), &json!(false))
    );
    let mut names = async |sql: &'static str| {
        let ids: Vec<Uuid> = sqlx::query_scalar(sql)
            .bind(t.uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap();
        ids.iter().map(|id| runs[id]).collect::<BTreeSet<_>>()
    };
    assert_eq!(
        names("SELECT id FROM report_run WHERE tenant_id = $1").await,
        BTreeSet::from(["expired", "recent", "waiting"])
    );
    assert_eq!(
        names("SELECT id FROM report_run_result WHERE tenant_id = $1").await,
        BTreeSet::from(["recent"])
    );
    assert_eq!(
        names("SELECT id FROM report_file WHERE tenant_id = $1").await,
        BTreeSet::from(["kept file"])
    );
    assert_eq!(
        names("SELECT id FROM report_schedule_gone WHERE tenant_id = $1").await,
        BTreeSet::from(["gone lately", "gone and stopped"])
    );
}
