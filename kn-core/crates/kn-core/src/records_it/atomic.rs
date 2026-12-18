//! Integration tests of slice p10/02 (kn-dev spec p10/02 §6): `POST /api/operations` over the
//! record routes' stages on a migrated database. The spec names some of them
//! `core_api::atomic::…`; they live here because only the core service has the migrations and the
//! hooks wired together.

use super::*;
use sqlx::Connection as _;

const EXT: &str = "application/vnd.api+json; ext=\"https://jsonapi.org/ext/atomic\"";

/// A request to `/operations` with the extension media type and `headers` besides.
async fn atomic(h: &Harness, query: &str, body: &Value, headers: &[(&str, &str)]) -> (StatusCode, Value) {
    let mut all = vec![("content-type", EXT)];
    all.extend_from_slice(headers);
    let rest = format!("operations{query}");
    let response = h.send(Method::POST, &rest, Some(&body.to_string()), &all).await;
    read(response).await
}

fn add(collection: &str, lid: &str, attributes: Value) -> Value {
    json!({"op": "add", "data": {"type": collection, "lid": lid, "attributes": attributes}})
}

/// The `outbox` rows of `gadgets` record events.
async fn events(h: &Harness) -> Vec<Value> {
    let subject = format!("kelta.record.changed.{}.gadgets", h.scope.id().as_uuid());
    let mut admin = h.tdb.admin().await;
    let rows: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT payload FROM outbox WHERE tenant_id = $1 AND kind = $2 ORDER BY seq")
            .bind(h.scope.id().as_uuid())
            .bind(&subject)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    rows.iter().map(|p| serde_json::from_slice(p).unwrap()).collect()
}

async fn key_rows(h: &Harness) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM idempotency_key")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// R5, R6, R7, R23: the operations run in order as the single writes; a later one resolves a lid;
/// the answer has one result per operation; one request id and one event per write.
#[sqlx::test(migrations = false)]
async fn a_group_commits_in_order_with_lids(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let before = events(&h).await.len();
    let (status, body) = atomic(
        &h,
        "",
        &json!({"atomic:operations": [
            add("gadgets", "a", json!({"name": "alpha", "size": 1})),
            add("gadgets", "b", json!({"name": "beta", "size": 2})),
            {"op": "update", "ref": {"type": "gadgets", "lid": "a"}, "data": {"type": "gadgets", "attributes": {"size": 5}}},
        ]}),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let results = body["atomic:results"].as_array().unwrap();
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["data"]["attributes"]["name"], "alpha");
    assert_eq!(results[2]["data"]["attributes"]["size"], 5);
    assert_eq!(results[2]["data"]["id"], results[0]["data"]["id"]);
    assert!(results[0]["data"]["meta"]["etag"].is_string());
    assert_eq!(body["meta"]["operations"], 3);
    assert_eq!(h.count("gadgets").await, 2);
    let after = events(&h).await;
    assert_eq!(after.len() - before, 3, "one event per write");
    h.stop().await;
}

/// R5, R12, R13, R14: one failed operation rolls the group back; every failure is reported at its
/// own pointer, the status is the first's; dependants of a failed add are skipped and named.
#[sqlx::test(migrations = false)]
async fn a_failed_operation_rolls_everything_back(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let (status, body) = atomic(
        &h,
        "",
        &json!({"atomic:operations": [
            add("gadgets", "a", json!({"name": "alpha"})),
            add("gadgets", "b", json!({"size": 1})),
            {"op": "update", "ref": {"type": "gadgets", "lid": "b"}, "data": {"type": "gadgets", "attributes": {"size": 2}}},
            add("gadgets", "c", json!({"name": "gamma", "size": "x"})),
        ]}),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let errors = body["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2, "{body}");
    assert_eq!(
        errors[0]["source"]["pointer"],
        "/atomic:operations/1/data/attributes/name"
    );
    assert_eq!(errors[0]["meta"]["operation"], 1);
    assert_eq!(errors[0]["meta"]["lid"], "b");
    assert!(
        errors[1]["source"]["pointer"]
            .as_str()
            .unwrap()
            .starts_with("/atomic:operations/3/")
    );
    assert_eq!(body["meta"]["skipped"], json!([2]));
    assert_eq!(h.count("gadgets").await, 0, "nothing was written");
    assert!(events(&h).await.is_empty(), "no event");
    h.stop().await;
}

/// R1, R2, R3, R4: structural faults are 400 at their pointers before any write; the media type
/// without the extension is 415; the ext is admitted on this route only.
#[sqlx::test(migrations = false)]
async fn the_document_is_checked_before_any_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let (status, body) = h
        .send(
            Method::POST,
            "operations",
            Some(&json!({"atomic:operations": [add("gadgets", "a", json!({"name": "x"}))]}).to_string()),
            &[("content-type", JSON_API)],
        )
        .await
        .pipe_read()
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNSUPPORTED_MEDIA_TYPE, "UNSUPPORTED_MEDIA_TYPE"),
        "{body}"
    );
    let (status, body) = atomic(&h, "", &json!({"atomic:operations": []}), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["errors"][0]["source"]["pointer"], "/atomic:operations");
    let (status, body) = atomic(
        &h,
        "",
        &json!({"atomic:operations": [
            add("gadgets", "a", json!({"name": "x"})),
            {"op": "add", "data": {"type": "gadgets", "id": "7", "attributes": {"name": "y"}}},
            {"op": "add", "href": "/gadgets", "data": {"type": "gadgets"}},
        ]}),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let codes: Vec<&str> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["CLIENT_ID_UNSUPPORTED", "unsupportedOperation"]);
    assert_eq!(h.count("gadgets").await, 0);
    // The ext on another route is refused.
    let response = h
        .send(
            Method::POST,
            "gadgets",
            Some(&document(json!({"name": "z"})).to_string()),
            &[("content-type", EXT)],
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    h.stop().await;
}

/// R15: `dryRun` runs every operation, answers like the real one and writes nothing.
#[sqlx::test(migrations = false)]
async fn a_dry_run_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let (status, body) = atomic(
        &h,
        "?dryRun=true",
        &json!({"atomic:operations": [add("gadgets", "a", json!({"name": "alpha"}))]}),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["dryRun"], true);
    assert_eq!(body["atomic:results"][0]["data"]["attributes"]["name"], "alpha");
    assert_eq!(h.count("gadgets").await, 0);
    assert!(events(&h).await.is_empty());
    let (status, body) = atomic(
        &h,
        "?dryRun=maybe",
        &json!({"atomic:operations": [add("gadgets", "a", json!({"name": "alpha"}))]}),
        &[],
    )
    .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
        "{body}"
    );
    h.stop().await;
}

/// R16, R17, R18, R19: the key row commits with the writes; the same key and body replays the
/// stored answer without writing again; another body is 409; a rolled-back request leaves no row.
#[sqlx::test(migrations = false)]
async fn the_key_row_commits_with_the_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let request = json!({"atomic:operations": [add("gadgets", "a", json!({"name": "alpha"}))]});
    let key = [("idempotency-key", "k-1")];
    let (status, first) = atomic(&h, "", &request, &key).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(key_rows(&h).await, 1);
    let (status, again) = atomic(&h, "", &request, &key).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["meta"]["replayed"], true);
    assert_eq!(again["meta"]["requestId"], first["meta"]["requestId"]);
    assert_eq!(again["atomic:results"], first["atomic:results"]);
    assert_eq!(h.count("gadgets").await, 1, "the replay wrote nothing");
    let other = json!({"atomic:operations": [add("gadgets", "a", json!({"name": "beta"}))]});
    let (status, body) = atomic(&h, "", &other, &key).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "IDEMPOTENCY_KEY_REUSED"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["source"]["header"], "Idempotency-Key");
    // A failed request keeps no key: the retry with the same key runs.
    let bad = json!({"atomic:operations": [add("gadgets", "a", json!({"size": 1}))]});
    let (status, _) = atomic(&h, "", &bad, &[("idempotency-key", "k-2")]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(key_rows(&h).await, 1);
    // A malformed key, and a key with a dry run.
    let (status, body) = atomic(&h, "", &request, &[("idempotency-key", "no good")]).await;
    assert_eq!(
        (status, body["errors"][0]["source"]["header"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Idempotency-Key"))
    );
    let (status, _) = atomic(&h, "?dryRun=true", &request, &key).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    h.stop().await;
}

/// R19: an answer over `atomic.max-stored-response-bytes` is stored as ids only, and replays so.
#[sqlx::test(migrations = false)]
async fn an_oversize_answer_replays_compact(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("atomic.max-stored-response-bytes", "1024")]).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let ops: Vec<Value> = (0..8)
        .map(|i| {
            add(
                "gadgets",
                &format!("g{i}"),
                json!({"name": format!("gadget-{i}-{}", "x".repeat(40))}),
            )
        })
        .collect();
    let request = json!({ "atomic:operations": ops });
    let key = [("idempotency-key", "big")];
    let (status, first) = atomic(&h, "", &request, &key).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (_, again) = atomic(&h, "", &request, &key).await;
    assert_eq!(again["meta"]["replayedCompact"], true);
    assert_eq!(
        again["atomic:results"][0]["data"]["id"],
        first["atomic:results"][0]["data"]["id"]
    );
    assert!(again["atomic:results"][0]["data"].get("attributes").is_none());
    h.stop().await;
}

/// R2, R20: the operation count and the written-row caps, from settings; a group over the row
/// cap writes nothing and says `ATOMIC_TOO_LARGE` with the limit.
#[sqlx::test(migrations = false)]
async fn the_limits_are_settings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(
        pool,
        connect,
        &[("atomic.max-operations", "3"), ("atomic.max-written-rows", "2")],
    )
    .await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let adds = |n: usize| -> Value {
        let ops: Vec<Value> = (0..n)
            .map(|i| add("gadgets", &format!("g{i}"), json!({"name": format!("g{i}")})))
            .collect();
        json!({ "atomic:operations": ops })
    };
    let (status, body) = atomic(&h, "", &adds(4), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["code"], "maxItems");
    assert_eq!(body["errors"][0]["meta"]["limit"], 3);
    let (status, body) = atomic(&h, "", &adds(3), &[]).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "ATOMIC_TOO_LARGE"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["limit"], 2);
    assert_eq!(h.count("gadgets").await, 0);
    let (status, body) = atomic(&h, "", &adds(2), &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.count("gadgets").await, 2);
    h.stop().await;
}

/// R20: a request that hits its deadline while updating a locked row rolls back earlier writes.
#[sqlx::test(migrations = false)]
async fn deadline_drops_the_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("atomic.deadline-ms", "1000")]).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let blocked = id(&h.create("gadgets", json!({"name": "blocked", "size": 1})).await);
    let before = events(&h).await.len();
    let mut admin = h.tdb.admin().await;
    let mut lock = admin.begin().await.unwrap();
    let schema = h.scope.data_schema().quoted();
    sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT id FROM {schema}.gadgets WHERE name = "))
        .push_bind("blocked")
        .push(" FOR UPDATE")
        .build()
        .fetch_one(&mut *lock)
        .await
        .unwrap();

    let (status, body) = atomic(&h, "", &json!({"atomic:operations": [
        add("gadgets", "first", json!({"name": "rolled-back"})),
        {"op": "update", "ref": {"type": "gadgets", "id": blocked}, "data": {"type": "gadgets", "attributes": {"size": 2}}},
    ]}), &[("idempotency-key", "deadline")]).await;
    lock.rollback().await.unwrap();
    assert_eq!(
        (status, code(&body)),
        (StatusCode::GATEWAY_TIMEOUT, "ATOMIC_TIMEOUT"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["limit"], 1000);
    assert_eq!(h.count("gadgets").await, 1, "the earlier add was rolled back");
    assert_eq!(events(&h).await.len(), before, "no record events escaped the request");
    assert_eq!(key_rows(&h).await, 0, "the request did not store a replay key");
    h.stop().await;
}

/// R21: the atomic transaction is the deadlock victim and its earlier update rolls back.
#[sqlx::test(migrations = false)]
async fn deadlock_is_503_without_a_partial_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let a = id(&h.create("gadgets", json!({"name": "a", "size": 1})).await);
    let b = id(&h.create("gadgets", json!({"name": "b", "size": 1})).await);
    let before = events(&h).await.len();
    let mut admin = h.tdb.admin().await;
    let mut lock = admin.begin().await.unwrap();
    sqlx::query("SET LOCAL deadlock_timeout = '10s'")
        .execute(&mut *lock)
        .await
        .unwrap();
    let locker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *lock)
        .await
        .unwrap();
    let schema = h.scope.data_schema().quoted();
    let lock_statement =
        || sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT id FROM {schema}.gadgets WHERE name = "));
    lock_statement()
        .push_bind("b")
        .push(" FOR UPDATE")
        .build()
        .fetch_one(&mut *lock)
        .await
        .unwrap();

    let operations = [a, b].map(|id| {
        json!({
            "op": "update", "ref": {"type": "gadgets", "id": id}, "data": {"type": "gadgets", "attributes": {"size": 2}}
        })
    });
    let body = json!({"atomic:operations": operations}).to_string();
    let request = h.send(
        Method::POST,
        "operations",
        Some(&body),
        &[("content-type", EXT), ("idempotency-key", "deadlock")],
    );
    let collide = async {
        let mut observer = h.tdb.admin().await;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let waiting: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)))",
                )
                .bind(locker)
                .fetch_one(&mut observer)
                .await
                .unwrap();
                if waiting {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("the atomic request is waiting for row b");
        // The API connection detects the cycle before this fixture connection's 10 s timer.
        lock_statement()
            .push_bind("a")
            .push(" FOR UPDATE")
            .build()
            .fetch_one(&mut *lock)
            .await
            .unwrap();
        lock.rollback().await.unwrap();
    };
    let (response, ()) = tokio::join!(request, collide);
    assert!(response.headers().contains_key("retry-after"));
    let (status, body) = read(response).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "DATABASE_BUSY"),
        "{body}"
    );
    assert_eq!(events(&h).await.len(), before);
    assert_eq!(key_rows(&h).await, 0);
    let rows: i64 =
        sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT count(*) FROM {schema}.gadgets WHERE size = 2"))
            .build_query_scalar()
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(rows, 0, "neither update committed");
    h.stop().await;
}

/// R22, R24: a definition write does not join a data write; a group check registered by nobody
/// leaves the group as it was.
#[sqlx::test(migrations = false)]
async fn definitions_do_not_mix_with_data(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let (status, body) = atomic(
        &h,
        "",
        &json!({"atomic:operations": [
            add("gadgets", "a", json!({"name": "alpha"})),
            {"op": "add", "data": {"type": "fields", "attributes": {"name": "extra", "type": "STRING"}}},
        ]}),
        &[],
    )
    .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "ATOMIC_DDL_MIXED"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["source"]["pointer"], "/atomic:operations/1");
    assert_eq!(h.count("gadgets").await, 0);
    h.stop().await;
}

/// R9: an operation is refused as the single route would refuse it: a collection the gate denies
/// fails its own operation, and the group writes nothing.
#[sqlx::test(migrations = false)]
async fn each_operation_is_the_single_writes_decision(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.define(
        "widgets",
        Some("name"),
        json!([{"name": "name", "type": "STRING"}]),
        true,
    )
    .await;
    h.rules.lock().unwrap().deny.insert("widgets".to_owned());
    let (status, single) = h
        .call(Method::POST, "widgets", Some(document(json!({"name": "w"}))))
        .await;
    let (grouped_status, body) = atomic(
        &h,
        "",
        &json!({"atomic:operations": [
            add("gadgets", "a", json!({"name": "alpha"})),
            add("widgets", "w", json!({"name": "w"})),
        ]}),
        &[],
    )
    .await;
    assert_eq!((grouped_status, code(&body)), (status, code(&single)), "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"]
            .as_str()
            .unwrap()
            .split('/')
            .nth(2),
        Some("1")
    );
    assert_eq!(h.count("gadgets").await, 0);
    h.stop().await;
}

trait PipeRead {
    async fn pipe_read(self) -> (StatusCode, Value);
}

impl PipeRead for reqwest::Response {
    async fn pipe_read(self) -> (StatusCode, Value) {
        read(self).await
    }
}

/// A check that notes each group it saw and refuses one that wrote more than `limit` records.
struct Sum {
    seen: Arc<Mutex<Vec<Vec<core_metadata::Touched>>>>,
    limit: usize,
}

impl core_metadata::GroupCheck for Sum {
    fn name(&self) -> &'static str {
        "sum"
    }

    fn check<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        touched: &'a [core_metadata::Touched],
    ) -> BoxFuture<'a, Result<(), core_metadata::Refusal>> {
        Box::pin(async move {
            self.seen.lock().unwrap().push(touched.to_vec());
            if touched.len() > self.limit {
                return Err(core_metadata::Refusal::at(
                    0,
                    core_metadata::WriteError::Internal("the group is over its size".into()),
                ));
            }
            Ok(())
        })
    }
}

/// R22: a registered check runs once after the last operation with every record the group wrote,
/// a refusal rolls the whole group back, and a single write hands the same check one entry.
#[sqlx::test(migrations = false)]
async fn a_group_check_runs_once_and_can_refuse(pool: PgPoolOptions, connect: PgConnectOptions) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let checks = core_metadata::GroupChecks::new(vec![Arc::new(Sum {
        seen: seen.clone(),
        limit: 10,
    })]);
    let h = Harness::with_checks(pool, connect, checks).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let (status, body) = atomic(
        &h,
        "",
        &json!({"atomic:operations": [
            add("gadgets", "a", json!({"name": "alpha", "size": 1})),
            add("gadgets", "b", json!({"name": "beta", "size": 2})),
        ]}),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "once for the group");
        assert_eq!(seen[0].len(), 2);
        assert_eq!(seen[0][1].operation, 1);
        assert_eq!(seen[0][0].change, core_metadata::Change::Add);
    }
    h.create("gadgets", json!({"name": "solo", "size": 3})).await;
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "a single write is checked too");
        assert_eq!(seen[1].len(), 1);
    }
    assert_eq!(h.count("gadgets").await, 3);
    h.stop().await;
}

/// R22: a refusing check fails the request and nothing is written.
#[sqlx::test(migrations = false)]
async fn a_refusing_group_check_rolls_the_group_back(pool: PgPoolOptions, connect: PgConnectOptions) {
    let checks = core_metadata::GroupChecks::new(vec![Arc::new(Sum {
        seen: Arc::new(Mutex::new(Vec::new())),
        limit: 1,
    })]);
    let h = Harness::with_checks(pool, connect, checks).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let (status, body) = atomic(
        &h,
        "",
        &json!({"atomic:operations": [
            add("gadgets", "a", json!({"name": "alpha", "size": 1})),
            add("gadgets", "b", json!({"name": "beta", "size": 2})),
        ]}),
        &[],
    )
    .await;
    assert!(status.is_client_error() || status.is_server_error(), "{status} {body}");
    assert_eq!(body["errors"][0]["source"]["pointer"], "/atomic:operations/0", "{body}");
    assert_eq!(h.count("gadgets").await, 0);
    assert!(events(&h).await.is_empty());
    let (status, _) = h
        .call(
            Method::POST,
            "gadgets",
            Some(document(json!({"name": "big", "size": 9}))),
        )
        .await;
    assert!(status.is_success(), "a single write is one entry: {status}");
    assert_eq!(h.count("gadgets").await, 1);
    h.stop().await;
}

/// R23: the events of a group commit with its writes, and every one carries the request's id as
/// its correlation id (the request id header's value), one per write.
#[sqlx::test(migrations = false)]
async fn atomic_request_events_share_a_correlation_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let before = events(&h).await.len();
    let (status, body) = atomic(
        &h,
        "",
        &json!({"atomic:operations": [
            add("gadgets", "a", json!({"name": "alpha"})),
            add("gadgets", "b", json!({"name": "beta"})),
        ]}),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let request = body["meta"]["requestId"].as_str().unwrap().to_owned();
    let all = events(&h).await;
    let ours = &all[before..];
    assert_eq!(ours.len(), 2);
    for event in ours {
        let text = event.to_string();
        assert!(text.contains(&request), "the event names the request {request}: {text}");
    }
    h.stop().await;
}
