//! Integration tests of slice p2/32 (spec p2/32 §6 test map, `core_search::it::…`): search,
//! the index, its consumer, its jobs and coverage, on a migrated database with core's hooks. They
//! live here because only the core service has the migrations and the definition hooks wired
//! together; the search routes run behind the same test gate as the record routes.

use std::time::Duration;

use core_metadata::store::Tx;
use core_metadata::{Request, WriteError};
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_search::api::SearchState;
use core_search::consumer::{CONSUMER, SearchIndexer};
use core_search::indexer::{Indexer, Outcome};
use core_search::jobs::Jobs;
use core_search::metrics::Metrics;
use kn_nats::work::{DeadLetter, WorkFailure, WorkHandler, WorkMessage};
use tokio_util::sync::CancellationToken;

use super::*;

/// The search routes behind the test gate, as a process on a loopback port.
async fn search_server(h: &Harness) -> (Server, Indexer) {
    let indexer = indexer(h);
    let gate = TestGate {
        tenants: vec![(SLUG, h.scope.clone())],
        user: h.admin,
        rules: h.rules.clone(),
    };
    let tenants = h.tenants.clone();
    let settings = crate::settings::over(&h.db, &tenants);
    settings.load().await.unwrap();
    let state = SearchState::new(gate, h.engine.clone(), h.db.clone(), settings.clone(), indexer.clone());
    let routes = core_search::api::add::<SearchState<TestGate>, TestGate>(Routes::new()).with_state(state);
    let service = Service::new("search-test", routes);
    let timings = Timings {
        drain_delay: Duration::ZERO,
        ..Timings::default()
    };
    let process = Process::new(crate::BUILD).timings(timings).service(service);
    let readiness = process.readiness();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, signals) = Signals::channel();
    let task = tokio::spawn(process.run(vec![listener], signals));
    while !readiness.is_ready() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (Server { addr, stop, task }, indexer)
}

fn indexer(h: &Harness) -> Indexer {
    Indexer::new(h.pipeline.registry().catalog().clone(), Metrics::global())
}

fn settings_of(h: &Harness) -> kn_settings::Settings {
    crate::settings::over(&h.db, &h.tenants)
}

async fn loaded_settings(h: &Harness) -> kn_settings::Settings {
    let settings = settings_of(h);
    settings.load().await.unwrap();
    settings
}

async fn jobs(h: &Harness) -> Jobs {
    Jobs::new(
        h.db.clone(),
        Arc::new(Scopes(h.tenants.clone())),
        loaded_settings(h).await,
        indexer(h),
    )
}

pub(super) async fn consumer(h: &Harness) -> SearchIndexer {
    SearchIndexer::new(
        h.db.clone(),
        Arc::new(Scopes(h.tenants.clone())),
        loaded_settings(h).await,
        indexer(h),
    )
}

/// `tickets`: `subject` (the display field), `body`, `code` (exact), `size`, `note`.
pub(super) async fn tickets(h: &Harness) -> (Uuid, BTreeMap<String, Uuid>) {
    let id = h
        .define(
            "tickets",
            Some("subject"),
            json!([
                {"name": "subject", "type": "STRING"},
                {"name": "body", "type": "TEXT"},
                {"name": "code", "type": "EXTERNAL_ID"},
                {"name": "size", "type": "INTEGER"},
                {"name": "note", "type": "STRING"},
            ]),
            true,
        )
        .await;
    let fields = field_ids(h, id).await;
    for name in ["body", "code"] {
        h.system_update("fields", fields[name], json!({"searchable": true}), true)
            .await;
    }
    (id, fields)
}

async fn field_ids(h: &Harness, collection: Uuid) -> BTreeMap<String, Uuid> {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let rows: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT name, id FROM field WHERE tenant_id = $1 AND collection_id = $2")
            .bind(h.scope.id().as_uuid())
            .bind(collection)
            .fetch_all(tx.conn())
            .await
            .unwrap();
    tx.rollback().await.unwrap();
    rows.into_iter().collect()
}

pub(super) async fn index(h: &Harness, record: Uuid) -> Outcome {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let done = indexer(h)
        .index(&mut tx, "tickets", record, "english", 262_144)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    done
}

pub(super) async fn ticket(h: &Harness, attributes: Value) -> Uuid {
    let created = h.create("tickets", attributes).await;
    crate::testing::parse_any(created["id"].as_str().unwrap()).unwrap()
}

async fn indexed_ticket(h: &Harness, attributes: Value) -> Uuid {
    let id = ticket(h, attributes).await;
    index(h, id).await;
    id
}

/// The index rows: `(record, field)`.
async fn rows(h: &Harness) -> BTreeSet<(Uuid, Uuid)> {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as("SELECT record_id, field_id FROM kn_data.search_document")
        .fetch_all(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    rows.into_iter().collect()
}

async fn scalar_i64(h: &Harness, sql: &'static str) -> i64 {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let n: i64 = sqlx::query_scalar(sql).fetch_one(tx.conn()).await.unwrap();
    tx.rollback().await.unwrap();
    n
}

/// `sql` with `$1` bound to `id`.
async fn scalar_of(h: &Harness, sql: &'static str, id: Uuid) -> i64 {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let n: i64 = sqlx::query_scalar(sql).bind(id).fetch_one(tx.conn()).await.unwrap();
    tx.rollback().await.unwrap();
    n
}

fn search_url(server: &Server, params: &[(&str, &str)]) -> reqwest::Url {
    reqwest::Url::parse_with_params(&format!("http://{}/{SLUG}/api/_search", server.addr), params).unwrap()
}

async fn search(h: &Harness, server: &Server, query: &str) -> (StatusCode, Value) {
    read(
        h.http
            .get(search_url(server, &[("filter[text]", query)]))
            .send()
            .await
            .unwrap(),
    )
    .await
}

fn hit_ids(body: &Value) -> Vec<String> {
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit["id"].as_str().unwrap().to_owned())
        .collect()
}

pub(super) fn message(h: &Harness, record: Uuid, change: &str, slim: bool) -> WorkMessage {
    let tenant = h.scope.id().to_string();
    let mut payload = json!({"collectionName": "tickets", "recordId": record, "changeType": change});
    if slim {
        payload["payloadOmitted"] = json!(true);
    }
    let body =
        json!({"eventId": Uuid::now_v7(), "tenantId": tenant, "timestamp": "2026-11-07T00:00:00Z", "payload": payload});
    WorkMessage {
        subject: format!("kelta.record.changed.{tenant}.tickets"),
        headers: vec![("X-Tenant-Id".to_owned(), tenant)],
        payload: serde_json::to_vec(&body).unwrap().into(),
        message_id: None,
        stream_seq: 7,
        deliveries: 1,
    }
}

async fn field_update(h: &Harness, field: Uuid, body: Value) -> Result<(), WriteError> {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let fields = h.pipeline.registry().get(FIELDS).unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .update(&mut Tx::Tenant(&mut tx), &request, fields, field, record(body))
        .await?;
    h.commit(tx, written.pending, true).await;
    Ok(())
}

async fn field_create(h: &Harness, collection: Uuid, name: &str) -> Result<(), WriteError> {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let fields = h.pipeline.registry().get(FIELDS).unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let body = record(json!({"collectionId": collection.to_string(), "name": name, "fieldType": "STRING"}));
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, fields, body)
        .await?;
    h.commit(tx, written.pending, true).await;
    Ok(())
}

/// Holds the indexer's lock (`FOR SHARE` on `tickets`) in an open transaction.
async fn indexer_holds<'a>(h: &'a Harness, record: Uuid) -> TenantTx<'a> {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    indexer(h)
        .index(&mut tx, "tickets", record, "english", 262_144)
        .await
        .unwrap();
    tx
}

fn no_deadlock(result: &Result<(), WriteError>) {
    if let Err(error) = result {
        assert!(!error.to_string().contains("deadlock"), "{error}");
    }
}

// --- R7, C6, C11: admission inside the statement ------------------------------------------

/// R7, C6: a row-conditioned scope applies inside the candidate statement.
#[sqlx::test(migrations = false)]
async fn row_conditions_apply_inside_the_statement(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tickets(&h).await;
    let small = indexed_ticket(&h, json!({"subject": "alpha small", "size": 1})).await;
    let large = indexed_ticket(&h, json!({"subject": "alpha large", "size": 5})).await;
    let (server, _) = search_server(&h).await;
    let (_, body) = search(&h, &server, "alpha").await;
    assert_eq!(hit_ids(&body).len(), 2, "{body}");
    h.narrow("tickets", 3);
    let (status, body) = search(&h, &server, "alpha").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(hit_ids(&body), vec![large.to_string()], "{body}");
    assert!(!hit_ids(&body).contains(&small.to_string()));
}

/// R7, C6: rows the caller cannot read take no place on the page, however well they match.
#[sqlx::test(migrations = false)]
async fn denied_rows_do_not_crowd_out_a_readable_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tickets(&h).await;
    for _ in 0..12 {
        indexed_ticket(&h, json!({"subject": "beta beta beta", "body": "beta beta", "size": 1})).await;
    }
    let readable = indexed_ticket(&h, json!({"subject": "beta", "size": 9})).await;
    h.narrow("tickets", 3);
    let (server, _) = search_server(&h).await;
    let url = search_url(&server, &[("filter[text]", "beta"), ("page[size]", "2")]);
    let (status, body) = read(h.http.get(url).send().await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(hit_ids(&body), vec![readable.to_string()], "{body}");
    // Spec p2/40 rule 5: links are path-absolute under `/{slug}/api`, once.
    assert_eq!(body["links"]["self"], json!(format!("/{SLUG}/api/_search")), "{body}");
    assert_eq!(
        body["data"][0]["links"]["self"],
        json!(format!("/{SLUG}/api/tickets/{readable}")),
        "{body}"
    );
}

/// C11: rank reads only admitted field rows: a hidden field neither matches nor ranks.
#[sqlx::test(migrations = false)]
async fn rank_reads_only_admitted_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tickets(&h).await;
    let plain = indexed_ticket(&h, json!({"subject": "gamma"})).await;
    let loud = indexed_ticket(&h, json!({"subject": "gamma", "body": "gamma gamma gamma gamma"})).await;
    let (server, _) = search_server(&h).await;
    let (_, body) = search(&h, &server, "gamma").await;
    assert_eq!(hit_ids(&body), vec![loud.to_string(), plain.to_string()], "{body}");
    h.rules.lock().unwrap().fields.insert(
        "tickets".to_owned(),
        ["id", "subject", "size", "code", "note"].map(str::to_owned).into(),
    );
    let (_, body) = search(&h, &server, "gamma").await;
    // Equal scores: the tie-break is the record id.
    assert_eq!(hit_ids(&body), vec![plain.to_string(), loud.to_string()], "{body}");
}

// --- R8, C7: only indexable columns -------------------------------------------------------

/// R8, C7: the indexer reads and writes only indexable columns.
#[sqlx::test(migrations = false)]
async fn indexer_selects_only_indexable_columns(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, fields) = tickets(&h).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let collection = core_storage::definition::load_one(&mut tx, id).await.unwrap().unwrap();
    tx.rollback().await.unwrap();
    let columns: BTreeSet<Uuid> = core_search::indexer::columns(&collection, h.pipeline.registry().catalog())
        .into_iter()
        .map(|c| c.field)
        .collect();
    assert_eq!(
        columns,
        BTreeSet::from([fields["subject"], fields["body"], fields["code"]])
    );
    let record = indexed_ticket(
        &h,
        json!({"subject": "s", "body": "b", "code": "c", "note": "n", "size": 3}),
    )
    .await;
    let held: BTreeSet<Uuid> = rows(&h)
        .await
        .into_iter()
        .filter(|(r, _)| *r == record)
        .map(|(_, f)| f)
        .collect();
    assert_eq!(held, columns);
}

// --- R11 and §9.5: definition changes ------------------------------------------------------

/// R11: turning `searchable` off purges the field's rows in the definition write's transaction.
#[sqlx::test(migrations = false)]
async fn purge_commits_with_the_definition_change(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, fields) = tickets(&h).await;
    let record = indexed_ticket(&h, json!({"subject": "s", "body": "delta"})).await;
    assert!(rows(&h).await.contains(&(record, fields["body"])));
    field_update(&h, fields["body"], json!({"searchable": false}))
        .await
        .unwrap();
    assert!(!rows(&h).await.contains(&(record, fields["body"])));
}

/// §9.5: one case per row of the definition-change table.
#[sqlx::test(migrations = false)]
async fn every_definition_change_keeps_or_purges(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, fields) = tickets(&h).await;
    let record = indexed_ticket(&h, json!({"subject": "s", "body": "b", "code": "c", "note": "n"})).await;
    let active_jobs = "SELECT count(*) FROM search_reindex WHERE state IN ('PENDING', 'RUNNING')";
    // Becomes indexable: a job.
    let before = scalar_i64(&h, active_jobs).await;
    field_update(&h, fields["note"], json!({"searchable": true}))
        .await
        .unwrap();
    assert!(scalar_i64(&h, active_jobs).await >= before.max(1));
    index(&h, record).await;
    assert!(rows(&h).await.contains(&(record, fields["note"])));
    // Deactivated: purged.
    field_update(&h, fields["note"], json!({"active": false}))
        .await
        .unwrap();
    assert!(!rows(&h).await.contains(&(record, fields["note"])));
    // The display field moves: the old one, not searchable, is purged.
    h.system_update(
        COLLECTIONS,
        id,
        json!({"displayFieldId": fields["code"].to_string()}),
        true,
    )
    .await;
    assert!(!rows(&h).await.contains(&(record, fields["subject"])));
    // Deleted: purged.
    h.system_write(FIELDS, Some(fields["body"]), json!({})).await;
    assert!(!rows(&h).await.contains(&(record, fields["body"])));
    // The collection deactivated: every row goes; reactivated: a job.
    h.system_update(COLLECTIONS, id, json!({"active": false}), true).await;
    assert!(rows(&h).await.is_empty());
    h.system_update(COLLECTIONS, id, json!({"active": true}), true).await;
    assert!(scalar_i64(&h, active_jobs).await >= 1);
}

/// R11, §9.5: a definition write locks the collection row before its DDL and purge, so it waits
/// for an indexer's `FOR SHARE`, and an indexer after it reads the new rule.
#[sqlx::test(migrations = false)]
async fn indexer_racing_a_purge_writes_nothing_after_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, fields) = tickets(&h).await;
    let record = ticket(&h, json!({"subject": "s", "body": "epsilon"})).await;
    let held = indexer_holds(&h, record).await;
    let purge = field_update(&h, fields["body"], json!({"searchable": false}));
    let commit = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        held.commit().await.unwrap();
    };
    let (purged, ()) = tokio::join!(purge, commit);
    purged.unwrap();
    assert!(!rows(&h).await.contains(&(record, fields["body"])));
    index(&h, record).await;
    assert!(!rows(&h).await.contains(&(record, fields["body"])));
}

/// §9.5 step 1: the lock on the collection row comes first.
#[sqlx::test(migrations = false)]
async fn definition_write_locks_the_collection_before_ddl_and_purge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, fields) = tickets(&h).await;
    let record = ticket(&h, json!({"subject": "s"})).await;
    let held = indexer_holds(&h, record).await;
    let write = field_update(&h, fields["note"], json!({"searchable": true}));
    let probe = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        // The write waits on the collection row, not inside its DDL: no `field` row lock yet,
        // and no DDL lock held.
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid \
             WHERE NOT l.granted AND l.locktype = 'transactionid'",
        )
        .fetch_one(tx.conn())
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        held.commit().await.unwrap();
        waiting
    };
    let (written, waiting) = tokio::join!(write, probe);
    written.unwrap();
    assert!(waiting >= 1, "the definition write did not wait for the indexer");
    assert_eq!(field_ids(&h, id).await.len(), fields.len());
}

/// §9.5: an indexer's `FOR SHARE` and a field add do not deadlock.
#[sqlx::test(migrations = false)]
async fn indexer_racing_a_field_add_does_not_deadlock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    let record = ticket(&h, json!({"subject": "s"})).await;
    let held = indexer_holds(&h, record).await;
    let add = field_create(&h, id, "extra");
    let commit = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        held.commit().await.unwrap();
    };
    let (added, ()) = tokio::join!(add, commit);
    added.unwrap();
}

/// §9.5: the `NO KEY UPDATE` lock replaces stage 1a's `KEY SHARE`, so two field creates
/// serialize instead of deadlocking.
#[sqlx::test(migrations = false)]
async fn two_concurrent_field_creates_do_not_deadlock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    let (a, b) = tokio::join!(field_create(&h, id, "one"), field_create(&h, id, "two"));
    a.unwrap();
    b.unwrap();
}

/// §9.5: a field update takes the collection first, so it cannot cycle with a collection delete.
#[sqlx::test(migrations = false)]
async fn field_update_racing_a_collection_delete_does_not_deadlock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, fields) = tickets(&h).await;
    let delete = async {
        let actor = h.actor();
        let request = Request::testing(&actor, None, None);
        let collections = h.pipeline.registry().get(COLLECTIONS).unwrap();
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let deleted = h
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, collections, id, false)
            .await;
        match deleted {
            Ok(written) => {
                h.commit(tx, written.pending, true).await;
                Ok(())
            }
            Err(error) => Err(error),
        }
    };
    let (updated, deleted) = tokio::join!(field_update(&h, fields["note"], json!({"searchable": true})), delete);
    no_deadlock(&updated);
    no_deadlock(&deleted);
}

/// §9.5: past `metadata.ddl.lock-timeout-ms` a definition write answers `503 DATABASE_BUSY`.
#[sqlx::test(migrations = false)]
async fn a_definition_write_on_a_busy_collection_answers_503(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("metadata.ddl.lock-timeout-ms", "200")]).await;
    let (_, fields) = tickets(&h).await;
    let record = ticket(&h, json!({"subject": "s"})).await;
    let held = indexer_holds(&h, record).await;
    let error = field_update(&h, fields["note"], json!({"searchable": true}))
        .await
        .unwrap_err();
    assert!(error.is_busy(), "{error}");
    held.rollback().await.unwrap();
}

/// §9.5: a unique change (DDL on the table) and an indexer do not deadlock.
#[sqlx::test(migrations = false)]
async fn indexer_racing_a_unique_change_does_not_deadlock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, fields) = tickets(&h).await;
    let record = ticket(&h, json!({"subject": "s", "code": "u1"})).await;
    let held = indexer_holds(&h, record).await;
    let change = field_update(&h, fields["code"], json!({"uniqueConstraint": true}));
    let commit = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        held.commit().await.unwrap();
    };
    let (changed, ()) = tokio::join!(change, commit);
    no_deadlock(&changed);
    changed.unwrap();
}

// --- R13, C12: the consumer ----------------------------------------------------------------

/// R13: a slim event names the record; the indexer re-reads it.
#[sqlx::test(migrations = false)]
async fn a_slim_event_indexes_its_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, fields) = tickets(&h).await;
    let record = ticket(&h, json!({"subject": "zeta"})).await;
    consumer(&h)
        .await
        .handle(&message(&h, record, "CREATED", true))
        .await
        .unwrap();
    assert!(rows(&h).await.contains(&(record, fields["subject"])));
}

/// C12: events out of order end on the latest committed row.
#[sqlx::test(migrations = false)]
async fn events_out_of_order_end_on_the_latest_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, fields) = tickets(&h).await;
    let record = ticket(&h, json!({"subject": "first", "body": "omega"})).await;
    let (status, _) = h
        .call(
            Method::PATCH,
            &format!("tickets/{record}"),
            Some(document(json!({"body": null}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let handler = consumer(&h).await;
    handler.handle(&message(&h, record, "UPDATED", false)).await.unwrap();
    handler.handle(&message(&h, record, "CREATED", false)).await.unwrap();
    let held = rows(&h).await;
    assert!(held.contains(&(record, fields["subject"])));
    assert!(!held.contains(&(record, fields["body"])));
}

/// C12: deliveries run out: one `search_retry` row of ids and an error class, never a value;
/// the task's retry indexes the record and deletes the row.
#[sqlx::test(migrations = false)]
async fn a_failure_retries_then_records_the_id_without_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, fields) = tickets(&h).await;
    let record = ticket(&h, json!({"subject": "secretword"})).await;
    let handler = consumer(&h).await;
    let letter = DeadLetter {
        consumer: CONSUMER.to_owned(),
        stream: "KELTA_RECORDS",
        message: message(&h, record, "CREATED", false),
        last_error: "database: connection refused secretword".to_owned(),
    };
    handler.dead_letter(&letter).await.unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let row: Value = sqlx::query_scalar("SELECT to_jsonb(r) - 'id' - 'created_at' - 'updated_at' - 'next_attempt_at' - 'first_failed_at' FROM search_retry r")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(!row.to_string().contains("secretword"), "{row}");
    assert_eq!(row["record_id"], json!(record));
    assert_eq!(row["error_class"], json!("database"));
    let jobs = jobs(&h).await;
    let limits = core_search::settings::IndexSettings::of(&loaded_settings(&h).await.platform());
    jobs.retry(&h.scope, &limits, "english").await.unwrap();
    assert!(rows(&h).await.contains(&(record, fields["subject"])));
    assert_eq!(scalar_i64(&h, "SELECT count(*) FROM search_retry").await, 0);
}

/// C12: a retry that fails in SQL backs off, and at the cap it is no longer claimed.
#[sqlx::test(migrations = false)]
async fn a_retry_row_failing_in_sql_is_retried_with_backoff_and_capped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(
        pool,
        connect,
        &[
            ("search.retry.max-attempts", "2"),
            ("search.retry.base-delay-seconds", "0"),
        ],
    )
    .await;
    let (id, _) = tickets(&h).await;
    let record = ticket(&h, json!({"subject": "s"})).await;
    let tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let table = tx.user_table("tickets").unwrap().quoted();
    tx.rollback().await.unwrap();
    // The record's re-read fails: its column is gone under the definition.
    h.tdb
        .run_as_platform(&format!("ALTER TABLE {table} RENAME COLUMN subject TO gone"))
        .await;
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO search_retry (id, tenant_id, collection_id, record_id, error_class, attempts, next_attempt_at, \
             first_failed_at, updated_at) VALUES (gen_random_uuid(), '{}', '{id}', '{record}', 'database', 0, now(), now(), now())",
            h.scope.id()
        ))
        .await;
    let jobs = jobs(&h).await;
    let limits = core_search::settings::IndexSettings::of(&loaded_settings(&h).await.platform());
    for _ in 0..4 {
        jobs.retry(&h.scope, &limits, "english").await.unwrap();
    }
    assert_eq!(scalar_i64(&h, "SELECT attempts::bigint FROM search_retry").await, 2);
}

/// C12: a message with no usable tenant stores nothing and acks after counting.
#[sqlx::test(migrations = false)]
async fn an_unparsable_message_stores_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tickets(&h).await;
    let handler = consumer(&h).await;
    let mut garbage = message(&h, Uuid::now_v7(), "CREATED", false);
    garbage.payload = b"{not json".to_vec().into();
    assert!(matches!(handler.handle(&garbage).await, Err(WorkFailure::Permanent(_))));
    let letter = DeadLetter {
        consumer: CONSUMER.to_owned(),
        stream: "KELTA_RECORDS",
        message: garbage,
        last_error: "no usable tenant".to_owned(),
    };
    handler.dead_letter(&letter).await.unwrap();
    assert_eq!(scalar_i64(&h, "SELECT count(*) FROM search_retry").await, 0);
}

/// C12: an unknown tenant retries; on the last delivery it acks and stores nothing.
#[sqlx::test(migrations = false)]
async fn an_unknown_tenant_on_the_last_delivery_acks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tickets(&h).await;
    let handler = consumer(&h).await;
    let stranger = Uuid::now_v7().to_string();
    let mut unknown = message(&h, Uuid::now_v7(), "CREATED", false);
    unknown.subject = format!("kelta.record.changed.{stranger}.tickets");
    unknown.headers = vec![("X-Tenant-Id".to_owned(), stranger.clone())];
    let mut body: Value = serde_json::from_slice(&unknown.payload).unwrap();
    body["tenantId"] = json!(stranger);
    unknown.payload = serde_json::to_vec(&body).unwrap().into();
    assert!(matches!(handler.handle(&unknown).await, Err(WorkFailure::Transient(_))));
    let letter = DeadLetter {
        consumer: CONSUMER.to_owned(),
        stream: "KELTA_RECORDS",
        message: unknown,
        last_error: "unknown tenant".to_owned(),
    };
    handler.dead_letter(&letter).await.unwrap();
    assert_eq!(scalar_i64(&h, "SELECT count(*) FROM search_retry").await, 0);
}

// --- C13, C21, C22: the query -------------------------------------------------------------

/// C13: a failing index answers `503`, never an empty page.
#[sqlx::test(migrations = false)]
async fn a_failed_query_is_503(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("search.text-config", "\"no_such_config\"")]).await;
    tickets(&h).await;
    indexed_ticket(&h, json!({"subject": "theta"})).await;
    let (server, _) = search_server(&h).await;
    let (status, body) = search(&h, &server, "theta").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
}

/// C21: a value past `search.index.max-field-bytes` is cut and counted; words past the cut do
/// not match.
#[sqlx::test(migrations = false)]
async fn an_over_long_value_is_cut_and_counted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tickets(&h).await;
    let record = ticket(&h, json!({"subject": "s", "body": "kappa lambda mu omicron"})).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    indexer(&h)
        .index(&mut tx, "tickets", record, "english", 12)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (server, _) = search_server(&h).await;
    assert_eq!(
        hit_ids(&search(&h, &server, "lambda").await.1),
        vec![record.to_string()]
    );
    assert!(hit_ids(&search(&h, &server, "omicron").await.1).is_empty());
}

/// C22: the query text reaches no log line or span field of the search path.
#[sqlx::test(migrations = false)]
async fn query_text_reaches_no_log_or_span(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tracing_subscriber::layer::SubscriberExt as _;
    let h = Harness::new(pool, connect).await;
    tickets(&h).await;
    indexed_ticket(&h, json!({"subject": "xylophonist"})).await;
    let (server, _) = search_server(&h).await;
    let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
    let writer = {
        let buffer = buffer.clone();
        move || CaptureWriter(buffer.clone())
    };
    let subscriber = tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_writer(writer)
            .with_span_events(tracing_subscriber::fmt::format::FmtSpan::FULL),
    );
    let guard = tracing::dispatcher::set_default(&tracing::Dispatch::new(subscriber));
    let (status, _) = search(&h, &server, "xylophonist").await;
    tracing::info!("search done");
    drop(guard);
    assert_eq!(status, StatusCode::OK);
    let logged = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("search done"), "the capture saw nothing");
    assert!(!logged.contains("xylophonist"), "{logged}");
}

struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for CaptureWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// --- R14, C19, C20: the table --------------------------------------------------------------

/// R14: every search table has the tenant-isolation policy, forced.
#[sqlx::test(migrations = false)]
async fn catalog_policy_is_tenant_isolation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let mut admin = tdb.admin().await;
    for (schema, table) in [
        ("kn_data", "search_document"),
        ("public", "search_reindex"),
        ("public", "search_retry"),
        ("public", "search_coverage"),
    ] {
        let (forced, policies): (bool, i64) = sqlx::query_as(
            "SELECT c.relforcerowsecurity, (SELECT count(*) FROM pg_policies p \
             WHERE p.schemaname = $1 AND p.tablename = $2 AND p.policyname = 'tenant_isolation') \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2",
        )
        .bind(schema)
        .bind(table)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert!(forced && policies == 1, "{schema}.{table}");
    }
}

/// R14: a transaction bound to no tenant sees no index row.
#[sqlx::test(migrations = false)]
async fn an_unbound_transaction_sees_no_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tickets(&h).await;
    indexed_ticket(&h, json!({"subject": "iota"})).await;
    assert!(!rows(&h).await.is_empty());
    let mut app = h.tdb.app_connection().await;
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM kn_data.search_document")
        .fetch_one(&mut app)
        .await
        .unwrap();
    assert_eq!(seen, 0);
}

/// C19: `config` is a text column, compared with the tenant's setting by coverage.
#[sqlx::test(migrations = false)]
async fn config_is_a_text_column(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let mut admin = tdb.admin().await;
    let kind: String = sqlx::query_scalar(
        "SELECT data_type FROM information_schema.columns \
         WHERE table_schema = 'kn_data' AND table_name = 'search_document' AND column_name = 'config'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(kind, "text");
}

/// C20: no function search uses is LEAKPROOF after the migrations.
#[sqlx::test(migrations = false)]
async fn no_search_function_is_leakproof(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let mut admin = tdb.admin().await;
    let leakproof: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_proc WHERE proleakproof AND proname IN \
         ('ts_match_vq', 'ts_match_qv', 'ts_match_tt', 'ts_match_tq', 'ts_rank', 'to_tsquery', 'to_tsvector')",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(leakproof, 0);
}

/// C20, C22: the startup report names each wrong setting and nothing else.
#[sqlx::test(migrations = false)]
async fn startup_reports_database_settings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let mut admin = tdb.admin().await;
    let length: String = sqlx::query_scalar("SELECT current_setting('log_parameter_max_length')")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let problems = core_search::database::problems(&tdb.db()).await.unwrap();
    assert_eq!(
        problems.iter().any(|p| p.contains("log_parameter_max_length")),
        length != "0"
    );
    assert!(!problems.iter().any(|p| p.contains("LEAKPROOF")));
    sqlx::query("ALTER FUNCTION pg_catalog.ts_match_vq(tsvector, tsquery) LEAKPROOF")
        .execute(&mut admin)
        .await
        .unwrap();
    let problems = core_search::database::problems(&tdb.db()).await.unwrap();
    sqlx::query("ALTER FUNCTION pg_catalog.ts_match_vq(tsvector, tsquery) NOT LEAKPROOF")
        .execute(&mut admin)
        .await
        .unwrap();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("ts_match_vq") && p.contains("LEAKPROOF")),
        "{problems:?}"
    );
}

// --- C14: reindex jobs --------------------------------------------------------------------

async fn enqueue(h: &Harness, collection: Option<Uuid>) -> Uuid {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let id = core_storage::search::enqueue(&mut tx, collection, None).await.unwrap();
    tx.commit().await.unwrap();
    id
}

async fn reindex(h: &Harness) {
    let jobs = jobs(h).await;
    let limits = core_search::settings::IndexSettings::of(&loaded_settings(h).await.platform());
    jobs.reindex(&h.scope, &limits, "english", &CancellationToken::new())
        .await
        .unwrap();
}

async fn job_state(h: &Harness, job: Uuid) -> String {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM search_reindex WHERE id = $1")
        .bind(job)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    state
}

/// The records of `tickets` in id order.
async fn ticket_ids(h: &Harness, n: usize) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for i in 0..n {
        ids.push(ticket(h, json!({"subject": format!("rho {i}")})).await);
    }
    ids.sort();
    ids
}

/// A job claimed by a pod that died: `RUNNING`, its lease over, its cursor at `cursor`.
async fn crashed_job(h: &Harness, collection: Uuid, cursor: Uuid, generation: i32) -> Uuid {
    let job = enqueue(h, Some(collection)).await;
    h.tdb
        .run_as_platform(&format!(
            "UPDATE search_reindex SET state = 'RUNNING', lease_id = gen_random_uuid(), \
             leased_until = now() - interval '1 second', pass_generation = 1, generation = {generation}, \
             cursor_collection = '{collection}', cursor_record = '{cursor}' WHERE id = '{job}'"
        ))
        .await;
    job
}

/// C14: a crash resumes at the cursor once the lease ends.
#[sqlx::test(migrations = false)]
async fn reindex_resumes_after_a_crash(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("search.reindex.batch-size", "2")]).await;
    let (id, _) = tickets(&h).await;
    let ids = ticket_ids(&h, 5).await;
    h.tdb.run_as_platform("DELETE FROM search_reindex").await;
    let job = crashed_job(&h, id, ids[2], 1).await;
    reindex(&h).await;
    let indexed: BTreeSet<Uuid> = rows(&h).await.into_iter().map(|(r, _)| r).collect();
    assert_eq!(indexed, BTreeSet::from([ids[3], ids[4]]));
    assert_eq!(job_state(&h, job).await, "DONE");
}

/// C14: an enqueue during a pass runs it again from the start.
#[sqlx::test(migrations = false)]
async fn an_enqueue_during_a_job_restarts_its_pass(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    let ids = ticket_ids(&h, 3).await;
    h.tdb.run_as_platform("DELETE FROM search_reindex").await;
    let job = crashed_job(&h, id, ids[2], 1).await;
    // The enqueue raises the generation of the active job.
    assert_eq!(enqueue(&h, Some(id)).await, job);
    reindex(&h).await;
    let indexed: BTreeSet<Uuid> = rows(&h).await.into_iter().map(|(r, _)| r).collect();
    assert_eq!(indexed, ids.iter().copied().collect());
    assert_eq!(job_state(&h, job).await, "DONE");
}

/// C14: the raised generation survives a crash: the resumed pass still runs again.
#[sqlx::test(migrations = false)]
async fn an_enqueue_then_a_crash_still_restarts_the_pass(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    let ids = ticket_ids(&h, 3).await;
    h.tdb.run_as_platform("DELETE FROM search_reindex").await;
    let job = crashed_job(&h, id, ids[1], 2).await;
    reindex(&h).await;
    let indexed: BTreeSet<Uuid> = rows(&h).await.into_iter().map(|(r, _)| r).collect();
    assert_eq!(indexed, ids.iter().copied().collect());
    assert_eq!(job_state(&h, job).await, "DONE");
}

/// C14: search keeps answering while a job runs: nothing is emptied first.
#[sqlx::test(migrations = false)]
async fn search_answers_during_reindex(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    let record = indexed_ticket(&h, json!({"subject": "sigma"})).await;
    let job = crashed_job(&h, id, record, 1).await;
    let (server, _) = search_server(&h).await;
    assert_eq!(job_state(&h, job).await, "RUNNING");
    assert_eq!(hit_ids(&search(&h, &server, "sigma").await.1), vec![record.to_string()]);
}

/// C14: a pass removes rows of records that no longer exist.
#[sqlx::test(migrations = false)]
async fn reindex_removes_rows_of_deleted_records(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    let record = indexed_ticket(&h, json!({"subject": "tau"})).await;
    let tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let table = tx.user_table("tickets").unwrap().quoted();
    tx.rollback().await.unwrap();
    h.tdb.run_as_platform(&format!("DELETE FROM {table}")).await;
    enqueue(&h, Some(id)).await;
    reindex(&h).await;
    assert!(rows(&h).await.iter().all(|(r, _)| *r != record));
}

/// C14: a record that fails in SQL goes to `search_retry`; the job moves on and finishes.
#[sqlx::test(migrations = false)]
async fn a_record_failing_in_sql_does_not_stop_a_job(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("search.index.max-field-bytes", "4000000")]).await;
    let (id, _) = tickets(&h).await;
    let good = ticket(&h, json!({"subject": "upsilon"})).await;
    let bad = ticket(&h, json!({"subject": "upsilon"})).await;
    let tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let table = tx.user_table("tickets").unwrap().quoted();
    tx.rollback().await.unwrap();
    // A body whose tsvector is past PostgreSQL's 1 MB limit.
    h.tdb
        .run_as_platform(&format!(
            "UPDATE {table} SET body = (SELECT string_agg(md5(i::text), ' ') FROM generate_series(1, 60000) i) WHERE id = '{bad}'"
        ))
        .await;
    h.tdb.run_as_platform("DELETE FROM search_reindex").await;
    let job = enqueue(&h, Some(id)).await;
    reindex(&h).await;
    assert_eq!(job_state(&h, job).await, "DONE");
    let indexed: BTreeSet<Uuid> = rows(&h).await.into_iter().map(|(r, _)| r).collect();
    assert!(indexed.contains(&good) && !indexed.contains(&bad), "{indexed:?}");
    assert_eq!(scalar_i64(&h, "SELECT count(*) FROM search_retry").await, 1);
}

/// §9.5: a deleted collection takes its job, retry and coverage rows with it.
#[sqlx::test(migrations = false)]
async fn purge_collection_clears_its_job_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    let record = indexed_ticket(&h, json!({"subject": "phi"})).await;
    enqueue(&h, Some(id)).await;
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO search_retry (id, tenant_id, collection_id, record_id, error_class, attempts, next_attempt_at, \
             first_failed_at, updated_at) VALUES (gen_random_uuid(), '{t}', '{id}', '{record}', 'database', 0, now(), now(), now()); \
             INSERT INTO search_coverage (id, tenant_id, collection_id, due_at, updated_at) \
             VALUES (gen_random_uuid(), '{t}', '{id}', now(), now()) ON CONFLICT DO NOTHING",
            t = h.scope.id()
        ))
        .await;
    h.system_write(COLLECTIONS, Some(id), json!({})).await;
    for sql in [
        "SELECT count(*) FROM kn_data.search_document",
        "SELECT count(*) FROM search_retry",
        "SELECT count(*) FROM search_coverage",
    ] {
        assert_eq!(scalar_i64(&h, sql).await, 0, "{sql}");
    }
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM search_reindex WHERE state IN ('PENDING', 'RUNNING')"
        )
        .await,
        0
    );
}

/// §9.7: one active job per collection, and one for all collections; a second enqueue raises
/// its generation.
#[sqlx::test(migrations = false)]
async fn one_active_job_for_every_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    h.tdb.run_as_platform("DELETE FROM search_reindex").await;
    let one = enqueue(&h, Some(id)).await;
    assert_eq!(enqueue(&h, Some(id)).await, one);
    let all = enqueue(&h, None).await;
    assert_ne!(all, one);
    assert_eq!(enqueue(&h, None).await, all);
    assert_eq!(
        scalar_of(&h, "SELECT generation::bigint FROM search_reindex WHERE id = $1", one).await,
        2
    );
}

// --- C16: coverage ------------------------------------------------------------------------

async fn cover(h: &Harness) {
    let jobs = jobs(h).await;
    let limits = core_search::settings::IndexSettings::of(&loaded_settings(h).await.platform());
    jobs.cover(&h.scope, &limits, "english", &CancellationToken::new())
        .await
        .unwrap();
}

async fn coverage(h: &Harness, collection: Uuid) -> (i64, i64, i64, i64, i64) {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    // -1: not published.
    let row: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT coalesce(indexable, -1)::bigint, coalesce(indexed, -1)::bigint, coalesce(missing, -1)::bigint, \
         coalesce(stale, -1)::bigint, coalesce(orphan, -1)::bigint FROM search_coverage WHERE collection_id = $1",
    )
    .bind(collection)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    row
}

const NO_GRACE: (&str, &str) = ("search.coverage.grace-seconds", "0");

/// C16: one missing, one stale and one orphan row are found; missing and stale go to retry.
#[sqlx::test(migrations = false)]
async fn coverage_finds_a_missing_stale_and_orphan_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[NO_GRACE]).await;
    let (id, fields) = tickets(&h).await;
    let fine = indexed_ticket(&h, json!({"subject": "chi"})).await;
    let missing = ticket(&h, json!({"subject": "chi"})).await;
    let stale = indexed_ticket(&h, json!({"subject": "chi"})).await;
    let orphan = indexed_ticket(&h, json!({"subject": "chi", "note": "n"})).await;
    h.tdb
        .run_as_platform(&format!(
            "UPDATE kn_data.search_document SET updated_at = updated_at - interval '1 minute' WHERE record_id = '{stale}'; \
             INSERT INTO kn_data.search_document (id, tenant_id, collection_id, record_id, field_id, config, tsv, updated_at) \
             VALUES (gen_random_uuid(), '{t}', '{id}', '{orphan}', '{note}', 'english', to_tsvector('english', 'n'), now())",
            t = h.scope.id().as_uuid(),
            note = fields["note"]
        ))
        .await;
    h.tdb
        .run_as_platform("DELETE FROM search_coverage; UPDATE search_reindex SET state = 'DONE'")
        .await;
    cover(&h).await;
    cover(&h).await;
    let (indexable, indexed, found_missing, found_stale, orphans) = coverage(&h, id).await;
    assert_eq!(
        (indexable, indexed, found_missing, found_stale, orphans),
        (4, 2, 1, 1, 1)
    );
    let queued: BTreeSet<Uuid> = {
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let ids: Vec<Uuid> = sqlx::query_scalar("SELECT record_id FROM search_retry")
            .fetch_all(tx.conn())
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        ids.into_iter().collect()
    };
    assert_eq!(queued, BTreeSet::from([missing, stale]));
    assert!(!rows(&h).await.contains(&(orphan, fields["note"])));
    let _ = fine;
}

/// C16: what coverage queues, the retry repairs.
#[sqlx::test(migrations = false)]
async fn coverage_feeds_ids_to_search_retry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[NO_GRACE]).await;
    let (_, fields) = tickets(&h).await;
    let missing = ticket(&h, json!({"subject": "psi"})).await;
    h.tdb.run_as_platform("DELETE FROM search_coverage").await;
    cover(&h).await;
    cover(&h).await;
    let jobs = jobs(&h).await;
    let limits = core_search::settings::IndexSettings::of(&loaded_settings(&h).await.platform());
    jobs.retry(&h.scope, &limits, "english").await.unwrap();
    assert!(rows(&h).await.contains(&(missing, fields["subject"])));
}

/// C16: an `exact` row holds `simple` and is never another configuration's.
#[sqlx::test(migrations = false)]
async fn exact_rows_are_not_stale_against_the_text_config(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[NO_GRACE]).await;
    let (id, _) = tickets(&h).await;
    indexed_ticket(&h, json!({"subject": "s", "code": "AB-12"})).await;
    h.tdb
        .run_as_platform("DELETE FROM search_coverage; DELETE FROM search_reindex")
        .await;
    cover(&h).await;
    cover(&h).await;
    assert_eq!(scalar_i64(&h, "SELECT count(*) FROM search_reindex").await, 0);
    assert_eq!(coverage(&h, id).await.2, 0);
    // A fulltext row of another configuration enqueues a reindex.
    h.tdb
        .run_as_platform("UPDATE kn_data.search_document SET config = 'simple' WHERE config = 'english'")
        .await;
    h.tdb.run_as_platform("UPDATE search_coverage SET due_at = now()").await;
    cover(&h).await;
    assert_eq!(scalar_i64(&h, "SELECT count(*) FROM search_reindex").await, 1);
}

/// C16: a value with no token is blank, not missing.
#[sqlx::test(migrations = false)]
async fn a_value_with_no_tokens_is_not_missing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[NO_GRACE]).await;
    let (id, _) = tickets(&h).await;
    ticket(&h, json!({"subject": "-- ... --"})).await;
    h.tdb.run_as_platform("DELETE FROM search_coverage").await;
    cover(&h).await;
    cover(&h).await;
    let (indexable, _, missing, _, _) = coverage(&h, id).await;
    assert_eq!((indexable, missing), (0, 0));
}

/// C16: a walk is claimed by lease: a second pod finds nothing due.
#[sqlx::test(migrations = false)]
async fn one_pod_runs_a_coverage_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    h.tdb.run_as_platform("DELETE FROM search_coverage").await;
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO search_coverage (id, tenant_id, collection_id, due_at, lease_id, leased_until, updated_at) \
             VALUES (gen_random_uuid(), '{}', '{id}', now(), gen_random_uuid(), now() + interval '1 hour', now())",
            h.scope.id()
        ))
        .await;
    cover(&h).await;
    assert_eq!(
        scalar_i64(&h, "SELECT count(*) FROM search_coverage WHERE checked_at IS NOT NULL").await,
        0
    );
}

/// C16: a poll adds a coverage row for a collection that has none.
#[sqlx::test(migrations = false)]
async fn a_new_collection_gets_a_coverage_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    h.tdb.run_as_platform("DELETE FROM search_coverage").await;
    cover(&h).await;
    assert_eq!(
        scalar_of(&h, "SELECT count(*) FROM search_coverage WHERE collection_id = $1", id).await,
        1
    );
}

/// C16: readers see the counts of a finished walk only.
#[sqlx::test(migrations = false)]
async fn coverage_publishes_only_a_finished_walk(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[NO_GRACE, ("search.reindex.batch-size", "2")]).await;
    let (id, _) = tickets(&h).await;
    ticket_ids(&h, 5).await;
    h.tdb.run_as_platform("DELETE FROM search_coverage").await;
    cover(&h).await;
    // A walk that a pod left mid-way: its running counts are not the published ones.
    h.tdb
        .run_as_platform(&format!(
            "UPDATE search_coverage SET walk_missing = 2, cursor_record = gen_random_uuid(), \
             indexable = NULL, missing = NULL WHERE collection_id = '{id}'"
        ))
        .await;
    assert_eq!(coverage(&h, id).await.2, -1);
    h.tdb
        .run_as_platform(&format!(
            "UPDATE search_coverage SET walk_missing = 0, cursor_record = NULL, lease_id = NULL, due_at = now() \
             WHERE collection_id = '{id}'"
        ))
        .await;
    cover(&h).await;
    let (indexable, _, missing, _, _) = coverage(&h, id).await;
    assert_eq!((indexable, missing), (5, 5));
}

/// C16: a reindex pass ends a walk claimed before it, so the walk's older counts never replace the
/// pass's (inside the grace period a walk counts nothing).
#[sqlx::test(migrations = false)]
async fn a_reindex_pass_ends_a_walk_in_flight(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, _) = tickets(&h).await;
    indexed_ticket(&h, json!({"subject": "s"})).await;
    h.tdb
        .run_as_platform(&format!(
            "DELETE FROM search_reindex; DELETE FROM search_coverage; \
             INSERT INTO search_coverage (id, tenant_id, collection_id, due_at, updated_at, cursor_record, walk_indexable, \
             lease_id, leased_until) VALUES (gen_random_uuid(), '{}', '{id}', now(), now(), gen_random_uuid(), 3, \
             gen_random_uuid(), now() + interval '1 hour')",
            h.scope.id()
        ))
        .await;
    enqueue(&h, Some(id)).await;
    reindex(&h).await;
    assert_eq!(coverage(&h, id).await.1, 1);
    assert_eq!(
        scalar_of(
            &h,
            "SELECT count(*) FROM search_coverage WHERE collection_id = $1 AND lease_id IS NULL \
             AND leased_until IS NULL AND cursor_record IS NULL AND walk_indexable = 0",
            id
        )
        .await,
        1
    );
}

/// C16: the walk's last range is open: orphans past the last record are removed.
#[sqlx::test(migrations = false)]
async fn coverage_removes_orphans_past_the_last_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[NO_GRACE]).await;
    let (id, fields) = tickets(&h).await;
    indexed_ticket(&h, json!({"subject": "s"})).await;
    let past = Uuid::max();
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO kn_data.search_document (id, tenant_id, collection_id, record_id, field_id, config, tsv, updated_at) \
             VALUES (gen_random_uuid(), '{}', '{id}', '{past}', '{}', 'english', to_tsvector('english', 'x'), now()); \
             DELETE FROM search_coverage",
            h.scope.id(),
            fields["subject"]
        ))
        .await;
    cover(&h).await;
    cover(&h).await;
    assert!(rows(&h).await.iter().all(|(r, _)| *r != past));
    assert_eq!(coverage(&h, id).await.4, 1);
}

/// C16: a record whose retry row is capped stays capped: coverage does not reset it.
#[sqlx::test(migrations = false)]
async fn coverage_leaves_a_capped_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[NO_GRACE, ("search.retry.max-attempts", "3")]).await;
    let (id, _) = tickets(&h).await;
    let missing = ticket(&h, json!({"subject": "s"})).await;
    h.tdb
        .run_as_platform(&format!(
            "DELETE FROM search_coverage; INSERT INTO search_retry (id, tenant_id, collection_id, record_id, error_class, \
             attempts, next_attempt_at, first_failed_at, updated_at) VALUES (gen_random_uuid(), '{}', '{id}', '{missing}', \
             'database', 3, now() + interval '1 hour', now(), now())",
            h.scope.id()
        ))
        .await;
    cover(&h).await;
    cover(&h).await;
    assert_eq!(scalar_i64(&h, "SELECT attempts::bigint FROM search_retry").await, 3);
    assert_eq!(
        scalar_i64(&h, "SELECT count(*) FROM search_retry WHERE next_attempt_at > now()").await,
        1
    );
}

// --- kn-dev spec ops/db-query-load A1–A3: the configuration check -------------------------

/// A1, A2: on a 20 000-document collection, `OTHER_CONFIG` seeks `ix_search_document_config`
/// with an index condition on `config`, and filters on `config` nowhere.
#[sqlx::test(migrations = false)]
async fn other_config_uses_the_config_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (id, fields) = tickets(&h).await;
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO kn_data.search_document (id, tenant_id, collection_id, record_id, field_id, config, tsv, updated_at) \
             SELECT gen_random_uuid(), '{t}', '{id}', gen_random_uuid(), \
             CASE WHEN g % 2 = 0 THEN '{body}'::uuid ELSE '{subject}'::uuid END, \
             'english', to_tsvector('english', 'word'), now() FROM generate_series(1, 20000) g; \
             ANALYZE kn_data.search_document",
            t = h.scope.id().as_uuid(),
            body = fields["body"],
            subject = fields["subject"],
        ))
        .await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let explain: &'static str =
        Box::leak(format!("EXPLAIN (FORMAT JSON) {}", core_search::jobs::OTHER_CONFIG).into_boxed_str());
    let plan: Value = sqlx::query_scalar(explain)
        .bind(h.scope.id().as_uuid())
        .bind(id)
        .bind(vec![fields["body"]])
        .bind("english")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let mut nodes = Vec::new();
    let mut stack = vec![&plan[0]["Plan"]];
    while let Some(node) = stack.pop() {
        nodes.push(node);
        stack.extend(node["Plans"].as_array().into_iter().flatten());
    }
    assert!(
        nodes.iter().any(|n| n["Index Name"] == "ix_search_document_config"
            && n["Index Cond"].as_str().is_some_and(|c| c.contains("config"))),
        "{plan:#}"
    );
    assert!(
        !nodes
            .iter()
            .any(|n| n["Filter"].as_str().is_some_and(|f| f.contains("config"))),
        "{plan:#}"
    );
    // The check still answers: nothing differs, then one row does.
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let other = |config: &'static str| {
        sqlx::query_scalar::<_, bool>(core_search::jobs::OTHER_CONFIG)
            .bind(h.scope.id().as_uuid())
            .bind(id)
            .bind(vec![fields["body"]])
            .bind(config)
    };
    assert!(!other("english").fetch_one(tx.conn()).await.unwrap());
    assert!(other("simple").fetch_one(tx.conn()).await.unwrap());
    tx.rollback().await.unwrap();
}

/// A3: a walk over three batches with one fulltext row of another configuration enqueues one
/// reindex, once, in the transaction that publishes the walk; with none, none.
#[sqlx::test(migrations = false)]
async fn other_config_runs_once_per_pass(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[NO_GRACE, ("search.reindex.batch-size", "2")]).await;
    let (id, _) = tickets(&h).await;
    for n in 0..5 {
        indexed_ticket(&h, json!({"subject": format!("s{n}"), "body": "words"})).await;
    }
    h.tdb
        .run_as_platform("DELETE FROM search_coverage; DELETE FROM search_reindex")
        .await;
    cover(&h).await;
    assert_eq!(coverage(&h, id).await.0, 5, "the walk read three batches");
    assert_eq!(scalar_i64(&h, "SELECT count(*) FROM search_reindex").await, 0);

    // One row of another configuration.
    h.tdb
        .run_as_platform(
            "UPDATE kn_data.search_document SET config = 'simple' \
             WHERE id = (SELECT id FROM kn_data.search_document WHERE config = 'english' ORDER BY id LIMIT 1)",
        )
        .await;
    h.tdb.run_as_platform("UPDATE search_coverage SET due_at = now()").await;
    cover(&h).await;
    assert_eq!(scalar_i64(&h, "SELECT count(*) FROM search_reindex").await, 1);
    // One enqueue (a second would raise the generation), in the publish's transaction: its
    // `now()` is the walk's `checked_at`.
    assert_eq!(scalar_i64(&h, "SELECT generation::bigint FROM search_reindex").await, 1);
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM search_reindex r JOIN search_coverage c \
             ON c.collection_id = r.collection_id AND c.checked_at = r.updated_at"
        )
        .await,
        1
    );
}

// --- Kn-dev spec p9/05 R5–R7, C1: search at an org node -----------------------------------

/// `tickets` at the nodes of [`super::tree::Tree`], indexed: one per node, subject `delta <name>`.
async fn tickets_at_nodes(h: &Harness) -> (super::tree::Tree, BTreeMap<&'static str, Uuid>) {
    tickets(h).await;
    let t = h.tree().await;
    let mut ids = BTreeMap::new();
    for (name, node) in [("r", t.root), ("a", t.a), ("a1", t.a1), ("b", t.b)] {
        let id = h.at("tickets", node, json!({"subject": format!("delta {name}")})).await;
        let id = crate::testing::parse_any(&id).unwrap();
        index(h, id).await;
        ids.insert(name, id);
    }
    (t, ids)
}

/// R5, R6: at a node each branch keeps only the reach, inside the statement: A finds A's and
/// A1's tickets, A1 its own, B its own; none finds the root's.
#[sqlx::test(migrations = false)]
async fn reach_is_inside_the_statement(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (t, ids) = tickets_at_nodes(&h).await;
    let (server, _) = search_server(&h).await;
    let (_, body) = search(&h, &server, "delta").await;
    assert_eq!(hit_ids(&body).len(), 4, "the root finds every ticket: {body}");
    for (node, names) in [(t.a, vec!["a", "a1"]), (t.a1, vec!["a1"]), (t.b, vec!["b"])] {
        h.bind(Some(node));
        let (status, body) = search(&h, &server, "delta").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let mut found = hit_ids(&body);
        found.sort();
        let mut expected: Vec<String> = names.iter().map(|n| ids[n].to_string()).collect();
        expected.sort();
        assert_eq!(found, expected, "at {names:?}: {body}");
    }
}

/// R5 (p2/32 C11): rank reads only admitted rows, so twelve better-ranked tickets at B never push
/// A's readable ones off A's page.
#[sqlx::test(migrations = false)]
async fn out_of_reach_rows_do_not_crowd_out(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (t, ids) = tickets_at_nodes(&h).await;
    for _ in 0..12 {
        let id = h
            .at(
                "tickets",
                t.b,
                json!({"subject": "delta delta delta", "body": "delta delta"}),
            )
            .await;
        index(&h, crate::testing::parse_any(&id).unwrap()).await;
    }
    let (server, _) = search_server(&h).await;
    let url = search_url(&server, &[("filter[text]", "delta"), ("page[size]", "2")]);
    let (_, body) = read(h.http.get(url.clone()).send().await.unwrap()).await;
    let first = hit_ids(&body);
    assert!(
        first
            .iter()
            .all(|id| *id != ids["a"].to_string() && *id != ids["a1"].to_string()),
        "the root's first page is B's better-ranked tickets: {body}"
    );
    h.bind(Some(t.a));
    let (status, body) = read(h.http.get(url).send().await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut found = hit_ids(&body);
    found.sort();
    let mut expected = vec![ids["a"].to_string(), ids["a1"].to_string()];
    expected.sort();
    assert_eq!(found, expected, "{body}");
}

/// C1: `search_document` carries no node, so a node's move changes what a binding finds at the
/// next request, with no reindex.
#[sqlx::test(migrations = false)]
async fn a_move_needs_no_reindex(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (t, ids) = tickets_at_nodes(&h).await;
    let (server, _) = search_server(&h).await;
    h.bind(Some(t.b));
    let (_, body) = search(&h, &server, "delta").await;
    assert_eq!(hit_ids(&body), vec![ids["b"].to_string()], "{body}");
    h.system_update(core_org_tree::NODES, t.a1, json!({"parent": t.b.to_string()}), false)
        .await;
    let (_, body) = search(&h, &server, "delta").await;
    let mut found = hit_ids(&body);
    found.sort();
    let mut expected = vec![ids["b"].to_string(), ids["a1"].to_string()];
    expected.sort();
    assert_eq!(found, expected, "{body}");
}
