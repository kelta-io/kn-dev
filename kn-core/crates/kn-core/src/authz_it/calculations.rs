//! Calculation runs (kn-dev spec p10/06) on the core process as `serve` wires it: the create
//! route, the plan and chunk jobs the process's own workers run as the run's owner, the result
//! rows, cancel and close. The engine is a fake that doubles a subject's `points`.

use std::future::Future;
use std::pin::Pin;

use super::*;
use crate::calculations::{Engine, Engines, TEST_ENGINES, Verdict};

pub(crate) const RUNS: &str = "calculation-runs";

static FLIP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct Doubling;

impl Engine for Doubling {
    fn digest(&self) -> String {
        "sha256:fake-doubling".to_owned()
    }

    fn calculate<'a>(&'a self, input: &'a str, _: Duration) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async move {
            let doc: Value = serde_json::from_str(input).unwrap();
            if doc["subject"]["title"] == json!("bad") {
                return Verdict::Refused {
                    code: "BAD_SUBJECT".to_owned(),
                    cause: "the subject is bad".to_owned(),
                };
            }
            let points = doc["subject"]["points"].as_i64().unwrap_or(0);
            let extra = i64::from(FLIP.load(std::sync::atomic::Ordering::SeqCst));
            let mut outputs = json!({"score": [{"points": points * 2 + extra}]});
            if doc["subject"]["title"] == "unbalanced" {
                outputs["entry"] = json!([{"title": "Unbalanced entry", "account": "cash",
                    "amount": {"amount": "1.00", "currency": "USD"}, "effectiveOn": "2026-12-01"}]);
            }
            Verdict::Ok(json!({"outputs": outputs}))
        })
    }
}

struct Fake;

impl Engines for Fake {
    fn engine<'a>(
        &'a self,
        _: kn_db::TenantId,
        _: &'a Value,
        _: Option<&'a Value>,
    ) -> Pin<Box<dyn Future<Output = Option<Arc<dyn Engine>>> + Send + 'a>> {
        Box::pin(async { Some(Arc::new(Doubling) as Arc<dyn Engine>) })
    }
}

pub(crate) async fn define(h: &Harness, name: &str, fields: Value) {
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition(name, fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// `people` (subjects) and `scores` (results, one per run and person), and the kind `doubling`.
async fn setup(h: &Harness, people: usize) {
    define(
        h,
        "people",
        json!([{"name": "title", "type": "STRING"}, {"name": "points", "type": "INTEGER"}]),
    )
    .await;
    define(
        h,
        "scores",
        json!([
            {"name": "title", "type": "STRING"},
            {"name": "points", "type": "INTEGER"},
            {"name": "run", "type": "LOOKUP", "reference": {"collection": RUNS}},
            {"name": "person", "type": "LOOKUP", "reference": {"collection": "people"}},
        ]),
    )
    .await;
    for i in 0..people {
        let (status, body) = h
            .call(
                Method::POST,
                &api_path(&h.b, "people"),
                &h.b,
                Some(h.b.admin),
                Some(json!({"data": {"type": "people", "attributes": {"title": format!("p{i}"), "points": i + 1}}})),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO calculation_kind (id, tenant_id, key, display_name, description, owner, engine, \
         subject_collection, as_of_required, outputs) VALUES ($1, $2, 'doubling', 'Doubling', 'x', 'core', \
         '{\"type\":\"capability\"}'::jsonb, 'people', false, $3)",
    )
    .bind(Uuid::now_v7())
    .bind(h.b.uuid())
    .bind(json!([{"key": "score", "collection": "scores", "runField": "run", "subjectField": "person"}]))
    .execute(&mut admin)
    .await
    .unwrap();
}

pub(crate) async fn run_row(h: &Harness, id: &str) -> Value {
    let (status, body) = h.get(&api_path(&h.b, &format!("{RUNS}/{id}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    attributes(&body).clone()
}

pub(crate) async fn settled(h: &Harness, id: &str, want: &str) -> Value {
    for _ in 0..600 {
        let row = run_row(h, id).await;
        if row["status"] == json!(want) {
            return row;
        }
        assert!(
            !matches!(row["status"].as_str(), Some("FAILED" | "CANCELLED" | "CLOSED")) || row["status"] == json!(want),
            "{row}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("run {id} never reached {want}: {}", run_row(h, id).await);
}

#[sqlx::test(migrations = false)]
async fn a_run_calculates_every_subject_and_closes(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::new(pool, connect).await;
    setup(&h, 5).await;
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, RUNS),
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": RUNS, "attributes": {
                "kind": "doubling", "key": "2026-01", "subjects": {"filter": {}}}}})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let row = settled(&h, &id, "CALCULATED").await;
    assert_eq!(row["subjectsTotal"], json!(5), "{row}");
    assert_eq!(row["subjectsSucceeded"], json!(5), "{row}");
    assert_eq!(row["resultRecords"], json!(5), "{row}");
    let (status, scores) = h.get(&api_path(&h.b, "scores?page[size]=50"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{scores}");
    let mut points: Vec<i64> = scores["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["attributes"]["points"].as_i64().unwrap())
        .collect();
    points.sort_unstable();
    assert_eq!(points, vec![2, 4, 6, 8, 10]);
    let (status, closed) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("{RUNS}/{id}")),
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": RUNS, "attributes": {"status": "CLOSED"}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(attributes(&closed)["status"], json!("CLOSED"));
}

pub(crate) async fn create_run(h: &Harness, key: &str, extra: Value) -> (StatusCode, Value) {
    let mut attributes = json!({"kind": "doubling", "key": key, "subjects": {"filter": {}}});
    attributes
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    h.call(
        Method::POST,
        &api_path(&h.b, RUNS),
        &h.b,
        Some(h.b.admin),
        Some(json!({"data": {"type": RUNS, "attributes": attributes}})),
    )
    .await
}

/// R34: an output can suppress record events while committing its result rows.
#[sqlx::test(migrations = false)]
async fn calculation_output_can_suppress_record_events(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::new(pool, connect).await;
    setup(&h, 1).await;
    let mut admin = h.tdb.admin().await;
    let set_events = "UPDATE calculation_kind SET outputs = jsonb_set(outputs, '{0,events}', $2) \
                      WHERE tenant_id = $1 AND key = 'doubling'";
    sqlx::query(set_events)
        .bind(h.b.uuid())
        .bind(json!(false))
        .execute(&mut admin)
        .await
        .unwrap();

    let (status, body) = create_run(&h, "quiet", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let row = settled(&h, &resource_id(&body), "CALCULATED").await;
    assert_eq!(row["resultRecords"], 1);
    let (status, scores) = h.get(&api_path(&h.b, "scores"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{scores}");
    assert_eq!(scores["data"][0]["attributes"]["points"], 2);

    let subject = format!("kelta.record.changed.{}.scores", h.b.uuid());
    let queued: bool = sqlx::query_scalar("SELECT EXISTS (SELECT FROM outbox WHERE tenant_id = $1 AND kind = $2)")
        .bind(h.b.uuid())
        .bind(&subject)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert!(!queued, "the calculation enqueued an event with events disabled");
    let stream = h
        .nats
        .jetstream()
        .get_stream(kn_nats::streams::KELTA_RECORDS.name)
        .await
        .unwrap();
    let absent = stream.get_last_raw_message_by_subject(&subject).await.unwrap_err();
    assert_eq!(
        absent.kind(),
        async_nats::jetstream::stream::LastRawMessageErrorKind::NoMessageFound
    );

    sqlx::query(set_events)
        .bind(h.b.uuid())
        .bind(json!(true))
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = create_run(&h, "with-events", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    settled(&h, &resource_id(&body), "CALCULATED").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if stream.get_last_raw_message_by_subject(&subject).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("an output with events enabled is published");
}

/// R18: the ledger group check rejects a subject's unbalanced output and rolls back its other
/// output. A different subject still commits in the same chunk.
#[sqlx::test(migrations = false)]
async fn a_refused_group_check_rolls_back_just_its_subject(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::new(pool, connect).await;
    setup(&h, 1).await;
    let mut books = definition(
        "books",
        json!([
            {"name": "title", "type": "STRING"},
            {"name": "account", "type": "STRING", "required": true},
            {"name": "amount", "type": "MONEY", "required": true, "money": {"currency": {"mode": "variable"}}},
            {"name": "effectiveOn", "type": "DATE", "required": true},
            {"name": "run", "type": "LOOKUP", "reference": {"collection": RUNS}},
            {"name": "person", "type": "LOOKUP", "reference": {"collection": "people"}}
        ]),
    );
    books["data"]["attributes"]["ledger"] =
        json!({"account": "account", "amount": "amount", "effectiveDate": "effectiveOn", "dimensions": []});
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(books),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .post(&h.b, h.b.admin, "people", json!({"title": "unbalanced", "points": 99}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE calculation_kind SET outputs = outputs || $2 WHERE tenant_id = $1 AND key = 'doubling'")
        .bind(h.b.uuid())
        .bind(json!([{"key": "entry", "collection": "books", "runField": "run", "subjectField": "person"}]))
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = create_run(
        &h,
        "subject-check",
        json!({"failurePolicy": {"mode": "tolerate", "count": 1}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = resource_id(&body);
    let row = settled(&h, &run, "CALCULATED").await;
    assert_eq!(row["subjectsSucceeded"], 1, "{row}");
    assert_eq!(row["subjectsFailed"], 1, "{row}");
    assert_eq!(row["resultRecords"], 1, "{row}");
    let cause: String =
        sqlx::query_scalar("SELECT error_cause FROM calculation_subject WHERE tenant_id = $1 AND status = 'FAILED'")
            .bind(h.b.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(cause, "LEDGER_UNBALANCED");
    let (status, scores) = h.get(&api_path(&h.b, "scores"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{scores}");
    let scores = scores["data"].as_array().unwrap();
    assert_eq!(scores.len(), 1);
    assert_eq!(scores[0]["attributes"]["points"], 2);
}

async fn patch_status(h: &Harness, id: &str, status: &str) -> (StatusCode, Value) {
    h.call(
        Method::PATCH,
        &api_path(&h.b, &format!("{RUNS}/{id}")),
        &h.b,
        Some(h.b.admin),
        Some(json!({"data": {"type": RUNS, "attributes": {"status": status}}})),
    )
    .await
}

struct WaitingEngine {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl Engine for WaitingEngine {
    fn digest(&self) -> String {
        Doubling.digest()
    }

    fn calculate<'a>(&'a self, input: &'a str, limit: Duration) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async move {
            self.entered.notify_one();
            self.release.notified().await;
            Doubling.calculate(input, limit).await
        })
    }
}

struct WaitingEngines(Arc<WaitingEngine>);

impl Engines for WaitingEngines {
    fn engine<'a>(
        &'a self,
        _: kn_db::TenantId,
        _: &'a Value,
        _: Option<&'a Value>,
    ) -> Pin<Box<dyn Future<Output = Option<Arc<dyn Engine>>> + Send + 'a>> {
        Box::pin(async { Some(self.0.clone() as Arc<dyn Engine>) })
    }
}

/// R18, R21 and R26: cancel while the calculator is outside its transaction, after a second
/// plan has hit the active cap. The expired queued run still fails when it wakes with capacity.
#[sqlx::test(migrations = false)]
async fn cancellation_discards_in_flight_results_and_an_expired_plan_stays_expired(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let engine = Arc::new(WaitingEngine {
        entered: Default::default(),
        release: Default::default(),
    });
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(WaitingEngines(engine.clone())));
    let h = Harness::with_settings(
        pool,
        connect,
        &[
            ("calc.max-active-runs", "1"),
            ("calc.queue-timeout-minutes", "1"),
            ("calc.subject-timeout-ms", "25000"),
        ],
    )
    .await;
    setup(&h, 1).await;

    let (status, first) = create_run(&h, "in-flight", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let first = resource_id(&first);
    tokio::time::timeout(Duration::from_secs(15), engine.entered.notified())
        .await
        .unwrap();
    assert_eq!(run_row(&h, &first).await["status"], "CALCULATING");

    let (status, second) = create_run(&h, "queued", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let second = resource_id(&second);
    let mut db = h.tdb.admin().await;
    let queued = crate::testing::parse_any(&second).expect("calculation run wire id");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let delayed: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM job_queue WHERE tenant_id = $1 AND kind = 'core.calculation.plan' \
                 AND payload->>'run' = $2 AND run_at > now() AND lease IS NULL AND attempts = 0)",
            )
            .bind(h.b.uuid())
            .bind(queued.to_string())
            .fetch_one(&mut db)
            .await
            .unwrap();
            if delayed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(run_row(&h, &second).await["status"], "QUEUED");

    for _ in 0..2 {
        let (status, body) = patch_status(&h, &first, "CANCELLED").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(attributes(&body)["status"], "CANCELLED");
    }
    engine.release.notify_one();
    sqlx::query(
        "UPDATE calculation_run SET queued_at = now() - interval '61 seconds' WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(queued)
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query("UPDATE job_queue SET run_at = now() WHERE tenant_id = $1 AND kind = 'core.calculation.plan' AND payload->>'run' = $2")
        .bind(h.b.uuid()).bind(queued.to_string()).execute(&mut db).await.unwrap();
    let expired = settled(&h, &second, "FAILED").await;
    assert_eq!(expired["errorCode"], "QUEUE_TIMEOUT", "{expired}");

    let chunk = crate::testing::parse_any(&first)
        .expect("calculation run wire id")
        .to_string();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let pending: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM job_queue WHERE tenant_id = $1 AND kind = 'core.calculation.chunk' AND payload->>'run' = $2)",
            ).bind(h.b.uuid()).bind(&chunk).fetch_one(&mut db).await.unwrap();
            if !pending { break; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }).await.unwrap();
    let (status, subjects) = h
        .get(&api_path(&h.b, &format!("{RUNS}/{first}/subjects")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{subjects}");
    assert_eq!(subjects["data"][0]["attributes"]["status"], "PENDING", "{subjects}");
    let (status, scores) = h.get(&api_path(&h.b, "scores"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{scores}");
    assert_eq!(scores["data"], json!([]), "{scores}");
}

/// R17: the queue admits only the configured chunk window and replaces a finished chunk.
#[sqlx::test(migrations = false)]
async fn calculation_chunks_refill_the_bounded_queue(pool: PgPoolOptions, connect: PgConnectOptions) {
    let engine = Arc::new(WaitingEngine {
        entered: Default::default(),
        release: Default::default(),
    });
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(WaitingEngines(engine.clone())));
    let h = Harness::with_settings(
        pool,
        connect,
        &[
            ("calc.chunk-size", "1"),
            ("calc.max-parallel-chunks", "1"),
            ("calc.subject-timeout-ms", "25000"),
        ],
    )
    .await;
    setup(&h, 3).await;

    let (status, body) = create_run(&h, "chunk-window", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let run = crate::testing::parse_any(&id)
        .expect("calculation run wire id")
        .to_string();
    let mut db = h.tdb.admin().await;
    for expected in 0..3 {
        tokio::time::timeout(Duration::from_secs(15), engine.entered.notified())
            .await
            .expect("the next chunk reached the engine");
        let chunks: Vec<i64> = sqlx::query_scalar(
            "SELECT (payload->>'chunk')::bigint FROM job_queue WHERE tenant_id = $1 \
             AND kind = 'core.calculation.chunk' AND payload->>'run' = $2",
        )
        .bind(h.b.uuid())
        .bind(&run)
        .fetch_all(&mut db)
        .await
        .unwrap();
        assert_eq!(chunks, [expected]);
        engine.release.notify_one();
    }
    let result = settled(&h, &id, "CALCULATED").await;
    assert_eq!(result["chunksDone"], 3, "{result}");
    assert_eq!(result["subjectsSucceeded"], 3, "{result}");
}

/// R27: a tenant with leased calculation work and more subjects still pending does not
/// block a flow from reaching a worker under a different tenant's context.
#[sqlx::test(migrations = false)]
async fn a_calculation_backlog_does_not_starve_another_tenants_flow(pool: PgPoolOptions, connect: PgConnectOptions) {
    let engine = Arc::new(WaitingEngine {
        entered: Default::default(),
        release: Default::default(),
    });
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(WaitingEngines(engine.clone())));
    let h = Harness::with_settings(
        pool,
        connect,
        &[
            ("jobs.workers", "2"),
            ("jobs.max-concurrent-per-tenant", "1"),
            ("calc.chunk-size", "1"),
            ("calc.max-parallel-chunks", "2"),
            ("calc.subject-timeout-ms", "25000"),
        ],
    )
    .await;
    setup(&h, 4).await;
    let (status, flow) = h
        .post(
            &h.a,
            h.a.admin,
            "flows",
            json!({
                "name": "quiet-tenant", "displayName": "Quiet tenant", "active": true,
                "trigger": {"type": "manual", "config": {}},
                "definition": {"startAt": "Done", "states": {"Done": {"type": "succeed"}}}
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{flow}");

    let (status, busy) = create_run(&h, "busy-tenant", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{busy}");
    let busy = resource_id(&busy);
    tokio::time::timeout(Duration::from_secs(15), engine.entered.notified())
        .await
        .expect("the first chunk holds a worker");
    let (status, quiet) = h
        .call(
            Method::POST,
            &api_path(&h.a, "flow-runs"),
            &h.a,
            Some(h.a.admin),
            Some(json!({"data": {"type": "flow-runs", "attributes": {"input": {}},
            "relationships": {"flow": {"data": {"type": "flows", "id": resource_id(&flow)}}}}})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{quiet}");
    let quiet_path = api_path(&h.a, &format!("flow-runs/{}", resource_id(&quiet)));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (status, row) = h.get(&quiet_path, &h.a, h.a.admin).await;
            assert_eq!(status, StatusCode::OK, "{row}");
            match attributes(&row)["status"].as_str() {
                Some("SUCCEEDED") => break,
                Some("QUEUED" | "RUNNING" | "WAITING") => tokio::time::sleep(Duration::from_millis(50)).await,
                _ => panic!("quiet tenant's flow ended unsuccessfully: {row}"),
            }
        }
    })
    .await
    .expect("the quiet tenant's flow finishes while the calculator is blocked");
    let row = run_row(&h, &busy).await;
    assert_eq!(row["status"], "CALCULATING", "{row}");
    assert_eq!(row["subjectsSucceeded"], 0, "{row}");
    assert_eq!(row["chunksTotal"], 4, "{row}");
    let run = crate::testing::parse_any(&busy)
        .expect("calculation run wire id")
        .to_string();
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(lease) FROM job_queue WHERE tenant_id = $1 \
         AND kind = 'core.calculation.chunk' AND payload->>'run' = $2",
    )
    .bind(h.b.uuid())
    .bind(run)
    .fetch_one(&mut h.tdb.admin().await)
    .await
    .unwrap();
    assert_eq!(counts, (2, 1), "the busy tenant has one leased chunk and one waiting");
    let (status, body) = patch_status(&h, &busy, "CANCELLED").await;
    engine.release.notify_one();
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R15: a new version replaces a run still `CALCULATED`: the old one is cancelled as superseded.
#[sqlx::test(migrations = false)]
async fn a_new_version_supersedes_a_calculated_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::new(pool, connect).await;
    setup(&h, 2).await;
    let (status, body) = create_run(&h, "k", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first = resource_id(&body);
    settled(&h, &first, "CALCULATED").await;
    let (status, body) = create_run(&h, "k", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = create_run(&h, "k", json!({"reason": "again"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["version"], json!(2), "{body}");
    let old = run_row(&h, &first).await;
    assert_eq!(old["status"], json!("CANCELLED"), "{old}");
    assert_eq!(old["reason"], json!("SUPERSEDED"), "{old}");
    let (status, body) = patch_status(&h, &first, "CLOSED").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

/// R24: with the `stop` policy a refused subject fails the run; the other subjects are not lost.
#[sqlx::test(migrations = false)]
async fn a_refused_subject_fails_a_stop_run_and_a_tolerated_one_does_not(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::new(pool, connect).await;
    setup(&h, 2).await;
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "people"),
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": "people", "attributes": {"title": "bad", "points": 9}}})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, body) = create_run(&h, "stop", json!({})).await;
    let row = settled(&h, &resource_id(&body), "FAILED").await;
    assert_eq!(row["subjectsFailed"], json!(1), "{row}");
    let (status, body) = create_run(
        &h,
        "tolerate",
        json!({"failurePolicy": {"mode": "tolerate", "count": 1}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let row = settled(&h, &id, "CALCULATED").await;
    assert_eq!(row["subjectsFailed"], json!(1), "{row}");
    assert_eq!(row["subjectsSucceeded"], json!(2), "{row}");
    let (status, body) = patch_status(&h, &id, "CLOSED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, subjects) = h
        .get(
            &api_path(&h.b, &format!("{RUNS}/{id}/subjects?filter[status]=FAILED")),
            &h.b,
            h.b.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{subjects}");
    assert_eq!(
        subjects["data"][0]["attributes"]["errorCode"],
        json!("BAD_SUBJECT"),
        "{subjects}"
    );
}

async fn verify_run(h: &Harness, of: &str) -> (StatusCode, Value) {
    h.call(
        Method::POST,
        &api_path(&h.b, RUNS),
        &h.b,
        Some(h.b.admin),
        Some(json!({"data": {"type": RUNS,
            "attributes": {"kind": "doubling", "key": "x", "mode": "VERIFY"},
            "relationships": {"verifies": {"data": {"type": RUNS, "id": of}}}}})),
    )
    .await
}

/// R30: a replay matches a closed run and writes nothing; a changed result is `NON_DETERMINISTIC`.
#[sqlx::test(migrations = false)]
async fn a_verify_run_matches_a_closed_run_and_flags_a_changed_result(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::new(pool, connect).await;
    setup(&h, 3).await;
    let (_, body) = create_run(&h, "v", json!({})).await;
    let id = resource_id(&body);
    settled(&h, &id, "CALCULATED").await;
    let (status, body) = patch_status(&h, &id, "CLOSED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = verify_run(&h, &id).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let ok = settled(&h, &resource_id(&body), "CALCULATED").await;
    assert_eq!(ok["subjectsMatched"], json!(3), "{ok}");
    assert_eq!(ok["subjectsDiffer"], json!(0), "{ok}");
    assert_eq!(ok["resultRecords"], json!(0), "{ok}");
    let (_, scores) = h.get(&api_path(&h.b, "scores?page[size]=50"), &h.b, h.b.admin).await;
    assert_eq!(scores["data"].as_array().unwrap().len(), 3, "{scores}");
    FLIP.store(true, std::sync::atomic::Ordering::SeqCst);
    let (status, body) = verify_run(&h, &id).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let bad = settled(&h, &resource_id(&body), "FAILED").await;
    assert_eq!(bad["errorCode"], json!("NON_DETERMINISTIC"), "{bad}");
    assert_eq!(bad["subjectsDiffer"], json!(3), "{bad}");
}

/// An action engine whose answer changes with every call: the sampled second call disagrees.
struct Churn(std::sync::atomic::AtomicI64);

struct ChurnEngine(Arc<Churn>);

impl Engine for ChurnEngine {
    fn digest(&self) -> String {
        "sha256:fake-churn".to_owned()
    }

    fn calculate<'a>(&'a self, _: &'a str, _: Duration) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async move {
            let n = (self.0).0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Verdict::Ok(json!({"outputs": {"score": [{"points": n}]}}))
        })
    }
}

impl Engines for Churn {
    fn engine<'a>(
        &'a self,
        _: kn_db::TenantId,
        _: &'a Value,
        _: Option<&'a Value>,
    ) -> Pin<Box<dyn Future<Output = Option<Arc<dyn Engine>>> + Send + 'a>> {
        Box::pin(async {
            Some(Arc::new(ChurnEngine(Arc::new(Churn(std::sync::atomic::AtomicI64::new(0))))) as Arc<dyn Engine>)
        })
    }
}

/// R31: an action engine's sampled subject is called twice, and a result that differs fails the
/// subject `NON_DETERMINISTIC`. The default sample is 1 percent, which always takes ordinal 0.
#[sqlx::test(migrations = false)]
async fn sampled_self_check_fails_a_nondeterministic_action(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Churn(std::sync::atomic::AtomicI64::new(0))));
    let h = Harness::new(pool, connect).await;
    setup(&h, 3).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE calculation_kind SET engine = '{\"type\":\"action\",\"tool\":\"mod.churn\"}'::jsonb WHERE key = 'doubling'")
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = create_run(&h, "r31", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let mut row = Value::Null;
    for _ in 0..600 {
        row = run_row(&h, &id).await;
        if matches!(row["status"].as_str(), Some("CALCULATED" | "FAILED")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(row["subjectsFailed"].as_i64().unwrap_or(0) >= 1, "{row}");
}

/// R5: an output collection admits no writer but a calculation run: even the tenant's admin gets
/// `403 derivedRow`, on a create, an update and a delete of a result row.
#[sqlx::test(migrations = false)]
async fn an_output_collection_refuses_every_writer_but_a_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::new(pool, connect).await;
    setup(&h, 2).await;
    let (_, body) = create_run(&h, "r5", json!({})).await;
    settled(&h, &resource_id(&body), "CALCULATED").await;
    let path = api_path(&h.b, "scores");
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": "scores", "attributes": {"title": "x", "points": 1}}})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("derivedRow"), "{body}");
    let (_, list) = h.get(&format!("{path}?page[size]=5"), &h.b, h.b.admin).await;
    let one = list["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("{path}/{one}"),
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": "scores", "id": one, "attributes": {"points": 99}}})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h
        .call(Method::DELETE, &format!("{path}/{one}"), &h.b, Some(h.b.admin), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// R29: a cancelled run is purged: its result rows, then the run.
#[sqlx::test(migrations = false)]
async fn a_cancelled_run_is_purged_with_its_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::new(pool, connect).await;
    setup(&h, 3).await;
    let (_, body) = create_run(&h, "p", json!({})).await;
    let id = resource_id(&body);
    settled(&h, &id, "CALCULATED").await;
    let path = api_path(&h.b, &format!("{RUNS}/{id}"));
    let (status, body) = h.call(Method::DELETE, &path, &h.b, Some(h.b.admin), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = patch_status(&h, &id, "CANCELLED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.call(Method::DELETE, &path, &h.b, Some(h.b.admin), None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    for _ in 0..300 {
        let (status, _) = h.get(&path, &h.b, h.b.admin).await;
        if status == StatusCode::NOT_FOUND {
            let (_, scores) = h.get(&api_path(&h.b, "scores?page[size]=50"), &h.b, h.b.admin).await;
            assert_eq!(scores["data"].as_array().unwrap().len(), 0, "{scores}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the run was never purged");
}

/// R28: planning more subjects than the month's quota fails the run `QUOTA_EXCEEDED`.
#[sqlx::test(migrations = false)]
async fn a_run_over_the_subject_quota_fails(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::with_settings(pool, connect, &[("quota.calculation-subjects-per-month", "2")]).await;
    setup(&h, 5).await;
    let (status, body) = create_run(&h, "q", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let row = {
        let id = resource_id(&body);
        for _ in 0..600 {
            let row = run_row(&h, &id).await;
            if row["status"] == json!("FAILED") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        run_row(&h, &id).await
    };
    assert_eq!(row["status"], json!("FAILED"), "{row}");
    assert_eq!(row["errorCode"], json!("QUOTA_EXCEEDED"), "{row}");
}

/// R9: install consent, rather than the run owner's unrestricted access, decides the
/// subject values supplied to the engine. The real installed principal's profile hides points.
#[sqlx::test(migrations = false)]
async fn module_calculation_reads_as_the_consented_principal(pool: PgPoolOptions, connect: PgConnectOptions) {
    use super::module_installs::{Fixture, Version};
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let fixture = Fixture::new(pool, connect, &[]).await;
    let h = &fixture.h;
    setup(h, 1).await;
    let version = fixture
        .stored(&Version {
            id: "acc-calculator-consent",
            version: "1.0.0",
            files: vec![],
            permissions: json!({"system": [], "objects": [{"collection": "people", "actions": ["read"]}],
            "fields": [{"collection": "people", "field": "points", "visibility": "HIDDEN"}]}),
        })
        .await;
    let (installed, _) = fixture.install(&version).await;
    assert_eq!(fixture.settled(installed).await.status, "active");
    let mut db = h.tdb.admin().await;
    sqlx::query(
        "UPDATE calculation_kind SET owner = 'module:acc-calculator-consent' WHERE tenant_id = $1 AND key = 'doubling'",
    )
    .bind(h.b.uuid())
    .execute(&mut db)
    .await
    .unwrap();
    let (status, body) = create_run(h, "module-consent", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let row = settled(h, &id, "CALCULATED").await;
    assert_eq!(row["subjectsSucceeded"], 1, "{row}");
    let stored: Value = sqlx::query_scalar("SELECT document FROM calculation_subject_input WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(stored["subject"]["title"], "p0");
    assert!(stored["subject"].get("points").is_none(), "{stored}");
    let (_, scores) = h.get(&api_path(&h.b, "scores"), &h.b, h.b.admin).await;
    assert_eq!(scores["data"][0]["attributes"]["points"], 0, "{scores}");
}

/// R20: a retry without failed subjects is a no-op. It must not leave the completed
/// run in CALCULATING with no queued jobs to move it forward.
#[sqlx::test(migrations = false)]
async fn retry_with_no_failed_subjects_preserves_the_completed_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::new(pool, connect).await;
    setup(&h, 1).await;
    let (status, body) = create_run(&h, "retry-no-op", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let before = settled(&h, &id, "CALCULATED").await;
    let (status, response) = h
        .post(
            &h.b,
            h.b.admin,
            &format!("{RUNS}/{id}/subject-retries"),
            json!({"status": "FAILED"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{response}");
    assert_eq!(run_row(&h, &id).await, before);
}

/// R19: the worker loses its job lease after committing the first result batch. A new real
/// worker claims the expired job while the original is blocked in the second transaction.
/// Once released, the original's completion rolls back and its replacement resumes safely.
#[sqlx::test(migrations = false)]
async fn a_reclaimed_chunk_keeps_committed_results_exactly_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(Fake));
    let h = Harness::with_settings(
        pool,
        connect,
        &[("calc.chunk-size", "11"), ("calc.max-rows-per-commit", "10")],
    )
    .await;
    setup(&h, 11).await;
    let mut blocker = h.tdb.admin().await;
    sqlx::query("SELECT pg_advisory_lock(10980619)")
        .execute(&mut blocker)
        .await
        .unwrap();
    sqlx::raw_sql("CREATE FUNCTION block_second_calculation_subject() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN\n       IF NEW.ordinal = 11 AND NEW.status = 'SUCCEEDED' THEN PERFORM pg_advisory_xact_lock(10980619); END IF; RETURN NEW; END $$;\n       CREATE TRIGGER block_second_subject BEFORE UPDATE ON calculation_subject FOR EACH ROW EXECUTE FUNCTION block_second_calculation_subject()").execute(&mut blocker).await.unwrap();
    let (status, body) = create_run(&h, "lease-recovery", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let run = crate::testing::parse_any(&id).unwrap();
    let mut db = h.tdb.admin().await;
    let lease: Uuid = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let lease: Option<Uuid> = sqlx::query_scalar("SELECT j.lease FROM job_queue j JOIN calculation_subject s ON s.tenant_id = j.tenant_id AND s.run_id::text = j.payload->>'run' WHERE j.tenant_id = $1 AND j.kind = 'core.calculation.chunk' AND s.run_id = $2 AND s.ordinal = 10 AND s.status = 'SUCCEEDED' AND j.lease IS NOT NULL")
                .bind(h.b.uuid()).bind(run).fetch_optional(&mut db).await.unwrap();
            if let Some(lease) = lease { break lease; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("first sub-batch committed before the second is released");
    sqlx::query("UPDATE job_queue SET leased_until = now() - interval '1 second' WHERE tenant_id = $1 AND kind = 'core.calculation.chunk' AND payload->>'run' = $2")
        .bind(h.b.uuid()).bind(run.to_string()).execute(&mut db).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let current: Option<Uuid> = sqlx::query_scalar("SELECT lease FROM job_queue WHERE tenant_id = $1 AND kind = 'core.calculation.chunk' AND payload->>'run' = $2 AND lease IS NOT NULL")
                .bind(h.b.uuid()).bind(run.to_string()).fetch_optional(&mut db).await.unwrap();
            if current.is_some_and(|current| current != lease) { break; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("a replacement worker reclaimed the expired job");
    sqlx::query("SELECT pg_advisory_unlock(10980619)")
        .execute(&mut blocker)
        .await
        .unwrap();
    let result = settled(&h, &id, "CALCULATED").await;
    assert_eq!(result["subjectsSucceeded"], 11, "{result}");
    assert_eq!(result["chunksDone"], 1, "{result}");
    assert_eq!(result["resultRecords"], 11, "{result}");
    let (_, scores) = h.get(&api_path(&h.b, "scores"), &h.b, h.b.admin).await;
    assert_eq!(scores["data"].as_array().unwrap().len(), 11, "{scores}");
}

struct RetryEngine(std::sync::atomic::AtomicBool);
impl Engine for RetryEngine {
    fn digest(&self) -> String {
        Doubling.digest()
    }
    fn calculate<'a>(&'a self, input: &'a str, _: Duration) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async move {
            let doc: Value = serde_json::from_str(input).unwrap();
            if doc["subject"]["points"] == 2 && !self.0.load(std::sync::atomic::Ordering::SeqCst) {
                return Verdict::Failed("temporary engine refusal".to_owned());
            }
            Verdict::Ok(json!({"outputs":{"score":[{"points":doc["subject"]["points"].as_i64().unwrap()*2}]}}))
        })
    }
}
struct RetryEngines(Arc<RetryEngine>);
impl Engines for RetryEngines {
    fn engine<'a>(
        &'a self,
        _: kn_db::TenantId,
        _: &'a Value,
        _: Option<&'a Value>,
    ) -> Pin<Box<dyn Future<Output = Option<Arc<dyn Engine>>> + Send + 'a>> {
        Box::pin(async { Some(self.0.clone() as Arc<dyn Engine>) })
    }
}

/// R20: even after the live source changes, only the failed ordinal is calculated again,
/// from the stored document and digest, and its succeeded peer keeps its original result.
#[sqlx::test(migrations = false)]
async fn retrying_failed_subjects_reuses_their_frozen_input(pool: PgPoolOptions, connect: PgConnectOptions) {
    let engine = Arc::new(RetryEngine(std::sync::atomic::AtomicBool::new(false)));
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(RetryEngines(engine.clone())));
    let h = Harness::new(pool, connect).await;
    setup(&h, 2).await;
    let (status, body) = create_run(
        &h,
        "retry-stored",
        json!({"failurePolicy":{"mode":"tolerate","count":1}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let row = settled(&h, &id, "CALCULATED").await;
    assert_eq!(row["subjectsSucceeded"], 1, "{row}");
    assert_eq!(row["subjectsFailed"], 1, "{row}");
    let (_, people) = h
        .get(&api_path(&h.b, "people?filter[points][eq]=2"), &h.b, h.b.admin)
        .await;
    let subject = people["data"][0]["id"].as_str().unwrap();
    let (status, body) = h.patch(&h.b, h.b.admin, "people", subject, json!({"points": 99})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    engine.0.store(true, std::sync::atomic::Ordering::SeqCst);
    let (status, response) = h
        .post(
            &h.b,
            h.b.admin,
            &format!("{RUNS}/{id}/subject-retries"),
            json!({"status":"FAILED"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{response}");
    let row = settled(&h, &id, "CALCULATED").await;
    assert_eq!(row["subjectsSucceeded"], 2, "{row}");
    assert_eq!(row["subjectsFailed"], 0, "{row}");
    let (_, scores) = h.get(&api_path(&h.b, "scores?sort=points"), &h.b, h.b.admin).await;
    let points: Vec<_> = scores["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["attributes"]["points"].as_i64().unwrap())
        .collect();
    assert_eq!(points, [2, 4]);
    let mut db = h.tdb.admin().await;
    let attempts: Vec<i32> =
        sqlx::query_scalar("SELECT attempts FROM calculation_subject WHERE tenant_id = $1 ORDER BY ordinal")
            .bind(h.b.uuid())
            .fetch_all(&mut db)
            .await
            .unwrap();
    assert_eq!(attempts, [1, 2]);
}

struct ActiveRetryEngine {
    retry: std::sync::atomic::AtomicBool,
    second_entered: tokio::sync::Notify,
    second_release: tokio::sync::Notify,
}
impl Engine for ActiveRetryEngine {
    fn digest(&self) -> String {
        Doubling.digest()
    }
    fn calculate<'a>(&'a self, input: &'a str, _: Duration) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async move {
            let doc: Value = serde_json::from_str(input).unwrap();
            let points = doc["subject"]["points"].as_i64().unwrap();
            if !self.retry.load(std::sync::atomic::Ordering::SeqCst) {
                if points == 1 {
                    return Verdict::Failed("temporary failure".to_owned());
                }
                self.second_entered.notify_one();
                self.second_release.notified().await;
            }
            Verdict::Ok(json!({"outputs":{"score":[{"points":points*2}]}}))
        })
    }
}
struct ActiveRetryEngines(Arc<ActiveRetryEngine>);
impl Engines for ActiveRetryEngines {
    fn engine<'a>(
        &'a self,
        _: kn_db::TenantId,
        _: &'a Value,
        _: Option<&'a Value>,
    ) -> Pin<Box<dyn Future<Output = Option<Arc<dyn Engine>>> + Send + 'a>> {
        Box::pin(async { Some(self.0.clone() as Arc<dyn Engine>) })
    }
}

/// R20: a retry during CALCULATING supersedes the earlier chunk walk. Its in-flight chunk
/// must not advance the new generation's counters or enqueue another copy of its successor.
#[sqlx::test(migrations = false)]
async fn a_retry_during_calculation_fences_the_old_chunk_generation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let engine = Arc::new(ActiveRetryEngine {
        retry: Default::default(),
        second_entered: Default::default(),
        second_release: Default::default(),
    });
    *TEST_ENGINES.lock().unwrap() = Some(Arc::new(ActiveRetryEngines(engine.clone())));
    let h = Harness::with_settings(
        pool,
        connect,
        &[
            ("calc.chunk-size", "1"),
            ("calc.max-parallel-chunks", "1"),
            ("calc.subject-timeout-ms", "25000"),
        ],
    )
    .await;
    setup(&h, 2).await;
    let (status, body) = create_run(
        &h,
        "active-retry",
        json!({"failurePolicy":{"mode":"tolerate","count":1}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    tokio::time::timeout(Duration::from_secs(20), engine.second_entered.notified())
        .await
        .expect("second chunk reached engine");
    let before = run_row(&h, &id).await;
    assert_eq!(before["status"], "CALCULATING", "{before}");
    assert_eq!(before["subjectsFailed"], 1, "{before}");
    engine.retry.store(true, std::sync::atomic::Ordering::SeqCst);
    let (status, response) = h
        .post(
            &h.b,
            h.b.admin,
            &format!("{RUNS}/{id}/subject-retries"),
            json!({"status":"FAILED"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{response}");
    engine.second_release.notify_one();
    let after = settled(&h, &id, "CALCULATED").await;
    assert_eq!(after["subjectsSucceeded"], 2, "{after}");
    assert_eq!(after["subjectsFailed"], 0, "{after}");
    assert_eq!(after["chunksDone"], 2, "{after}");
    assert_eq!(after["resultRecords"], 2, "{after}");
}
