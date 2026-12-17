//! Kn-dev spec p10/16 on PostgreSQL with forced tenant RLS: the request store's claim, conditional
//! finish, windows and outbox events (R11, R12, R18, R27, R31, R32), and the inbound decision
//! (R22, R23). The call function itself runs here over the real store.

use core_connectors::call::{
    self, Admission, Answer, Call, Caller, Claim, Deps, NewRow, SendInput, Sender, Settings, Store,
};
use core_connectors::config::{CallerKind, Connector, Kind, Mode, Operation};
use core_connectors::errors::Failure;
use core_connectors::inbound::Matching;
use core_connectors::limits::Limits;
use core_connectors::status::Status;
use kn_db::SchemaName;

use super::*;
use crate::connectors::inbound::{self as receive, Delivery};
use crate::connectors::store::{StoreSettings, TenantStore};

struct Fixture {
    _tdb: TestDatabase,
    db: Db,
    scope: TenantScope,
    emitter: Emitter,
}

impl Fixture {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let tenant = TenantId::generate();
        let schema = format!("t_{}", tenant.as_uuid().simple());
        let mut tx = db.begin_platform("test: connector tenant").await.unwrap();
        tx.security_metadata_exclusive(tenant).await.unwrap();
        sqlx::query(
            "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) \
            VALUES ($1, $2, $3, 'Test tenant', 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant.as_uuid())
        .bind(format!("t-{}", tenant.as_uuid().simple()))
        .bind(&schema)
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let scope = TenantScope::new(tenant, SchemaName::parse(&schema).unwrap());
        let emitter = crate::testing::emitter_on(&db).await;
        Self {
            _tdb: tdb,
            db,
            scope,
            emitter,
        }
    }

    fn store(&self) -> TenantStore {
        TenantStore::new(
            self.db.clone(),
            self.scope.clone(),
            self.emitter.clone(),
            StoreSettings::default(),
            kn_jobs::JobQueue::core(),
        )
    }

    async fn count(&self, sql: &'static str) -> i64 {
        let mut tx = self
            .db
            .begin_tenant_read(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let n = sqlx::query_scalar(sql).fetch_one(tx.conn()).await.unwrap();
        tx.rollback().await.unwrap();
        n
    }
}

fn new_row(key: &str) -> NewRow {
    NewRow {
        connector: "screening".into(),
        operation: "check".into(),
        status: Status::Sending,
        idempotency_key: key.into(),
        input_hash: "a".repeat(64),
        correlation: None,
        caller_kind: CallerKind::Flow,
        caller: "run-1".into(),
        mode: Mode::Live,
        request: json!({}),
        request_bytes: 2,
        error: None,
        key_reaches_vendor: true,
        input: None,
        timeout_ms: None,
    }
}

#[derive(Default)]
struct Counting(std::sync::atomic::AtomicU32);

impl Sender for Counting {
    async fn send(&self, _: &SendInput<'_>) -> Result<Answer, Failure> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let body = json!({"ref": "r-1"});
        Ok(Answer {
            status: 200,
            bytes: body.to_string().len(),
            body,
            retry_after: None,
        })
    }
}

fn validate(_: &Value, _: &Value) -> Result<(), String> {
    Ok(())
}

fn connector() -> Connector {
    Connector {
        name: "screening".into(),
        enabled: true,
        kind: Some(Kind::Api),
        api: Some("v".into()),
        ..Connector::default()
    }
}

fn operation() -> Operation {
    Operation {
        key: "check".into(),
        reference: Some("/ref".into()),
        awaits_callback: true,
        idempotent: true,
        ..Operation::default()
    }
}

/// R12: eight concurrent calls with one key send once and answer the same request.
#[sqlx::test(migrations = false)]
async fn concurrent_calls_with_one_key_send_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let fixture = Fixture::new(pool, connect).await;
    let (store, sender) = (fixture.store(), Counting::default());
    let (c, o) = (connector(), operation());
    let deps = Deps {
        store: &store,
        sender: &sender,
        validate,
        settings: Settings::default(),
        unit: || 0.0,
    };
    let calls = (0..8).map(|_| {
        call::call(
            &deps,
            Call {
                connector: &c,
                operation: &o,
                caller: Caller {
                    kind: CallerKind::Flow,
                    id: "run-1",
                },
                system_callers: &[],
                input: json!({"subject": "s"}),
                idempotency_key: "k1".into(),
                correlation: None,
                asynchronous: false,
                timeout_ms: None,
                now: 1_700_000_000,
                secrets: &[],
            },
        )
    });
    let outcomes = futures::future::join_all(calls).await;
    assert_eq!(sender.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    let ids: std::collections::BTreeSet<_> = outcomes.iter().map(|o| o.as_ref().unwrap().request_id).collect();
    assert_eq!(ids.len(), 1, "one request");
    assert_eq!(fixture.count("SELECT count(*) FROM connector_request").await, 1);
}

/// R18: two writers cannot both finish a request.
#[sqlx::test(migrations = false)]
async fn two_writers_cannot_both_finish(pool: PgPoolOptions, connect: PgConnectOptions) {
    let fixture = Fixture::new(pool, connect).await;
    let store = fixture.store();
    let Claim::Inserted(id) = store.claim(new_row("k1")).await.unwrap() else {
        panic!("new row")
    };
    let update = |status| call::Update {
        status,
        http_status: Some(200),
        external_reference: None,
        error: None,
        response: json!({}),
        response_bytes: 0,
        duration_ms: 1,
        output: None,
        next_attempt_after: None,
    };
    let (a, b) = tokio::join!(
        store.finish(id, Status::Sending, update(Status::Succeeded)),
        store.finish(id, Status::Sending, update(Status::Failed)),
    );
    assert_eq!([a.unwrap(), b.unwrap()].iter().filter(|won| **won).count(), 1);
    // A terminal row never changes.
    assert!(
        !store
            .finish(id, Status::Succeeded, update(Status::Failed))
            .await
            .unwrap()
    );
    // The same key now answers the stored row.
    assert!(matches!(store.claim(new_row("k1")).await.unwrap(), Claim::Existing(row) if row.status.is_terminal()));
}

/// R27: a request's creation and completion go through the outbox in the claim's transaction.
#[sqlx::test(migrations = false)]
async fn events_go_through_the_outbox(pool: PgPoolOptions, connect: PgConnectOptions) {
    let fixture = Fixture::new(pool, connect).await;
    let store = fixture.store();
    let Claim::Inserted(id) = store.claim(new_row("k1")).await.unwrap() else {
        panic!("new row")
    };
    let done = call::Update {
        status: Status::Failed,
        http_status: Some(422),
        external_reference: None,
        error: Some(Failure::new(
            core_connectors::errors::ErrorName::Rejected,
            "vendor-rejected",
        )),
        response: json!({}),
        response_bytes: 0,
        duration_ms: 1,
        output: None,
        next_attempt_after: None,
    };
    assert!(store.finish(id, Status::Sending, done).await.unwrap());
    let types = fixture
        .count("SELECT count(*) FROM outbox WHERE convert_from(payload, 'UTF8') LIKE '%connector-request.%'")
        .await;
    assert_eq!(types, 3, "created, updated, completed");
}

/// R31, R32: two stores (two pods) share one window.
#[sqlx::test(migrations = false)]
async fn two_pods_share_one_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let fixture = Fixture::new(pool, connect).await;
    let (a, b) = (fixture.store(), fixture.store());
    let limits = Limits {
        per_minute: Some(3),
        ..Limits::default()
    };
    let mut granted = 0;
    for i in 0..6 {
        let store = if i % 2 == 0 { &a } else { &b };
        if store.admit("screening", &limits, 1_700_000_000).await.unwrap() == Admission::Granted {
            granted += 1;
            store.release("screening").await.unwrap();
        }
    }
    assert_eq!(granted, 3);
    // A vendor pause fails fast until it ends (R33).
    a.pause("screening", 1_700_000_100, 30).await.unwrap();
    assert!(matches!(
        b.admit("screening", &Limits::default(), 1_700_000_110).await.unwrap(),
        Admission::Wait(20)
    ));
    // The tenant's own budget (R32): three calls are counted already.
    let tight = TenantStore::new(
        fixture.db.clone(),
        fixture.scope.clone(),
        fixture.emitter.clone(),
        StoreSettings {
            tenant_per_minute: 4,
            ..StoreSettings::default()
        },
        kn_jobs::JobQueue::core(),
    );
    assert_eq!(
        tight.admit("other", &Limits::default(), 1_700_000_000).await.unwrap(),
        Admission::Granted
    );
    assert!(matches!(
        tight.admit("third", &Limits::default(), 1_700_000_000).await.unwrap(),
        Admission::Wait(_)
    ));
}

fn matching() -> Matching {
    serde_json::from_value(json!({
        "eventIdPath": "/id", "referencePath": "/data/ref", "statusPath": "/data/state",
        "statusMap": {"done": "SUCCEEDED", "rejected": "FAILED", "working": "PENDING"}}))
    .unwrap()
}

async fn deliver(fixture: &Fixture, body: Value) -> receive::Outcome {
    let m = matching();
    let pointers = std::collections::BTreeMap::from([("check".to_owned(), vec!["/data/ref".to_owned()])]);
    let raw = body.to_string();
    receive::receive(
        &fixture.db,
        &fixture.scope,
        &fixture.emitter,
        &kn_jobs::JobQueue::core(),
        &Delivery {
            connector: "screening",
            matching: &m,
            source: "vendor",
            body: &body,
            raw: raw.as_bytes(),
            response_pointers: &pointers,
            secrets: &[],
            max_bytes: 16384,
            max_orphans: 2,
        },
    )
    .await
    .unwrap()
}

/// R22, R23: a signed event finishes its request; a redelivery changes nothing; a late callback
/// for a terminal request changes nothing; an event for no request is an orphan, bounded.
#[sqlx::test(migrations = false)]
async fn inbound_events_match_by_reference(pool: PgPoolOptions, connect: PgConnectOptions) {
    let fixture = Fixture::new(pool, connect).await;
    let store = fixture.store();
    let Claim::Inserted(id) = store.claim(new_row("k1")).await.unwrap() else {
        panic!("new row")
    };
    let pending = call::Update {
        status: Status::Pending,
        http_status: Some(202),
        external_reference: Some("r-9".into()),
        error: None,
        response: json!({}),
        response_bytes: 0,
        duration_ms: 1,
        output: None,
        next_attempt_after: None,
    };
    assert!(store.finish(id, Status::Sending, pending).await.unwrap());
    // A progress notice changes nothing; a result finishes it; its redelivery changes nothing.
    let progress = json!({"id": "e1", "data": {"ref": "r-9", "state": "working"}});
    assert_eq!(deliver(&fixture, progress).await, receive::Outcome::NoChange(id));
    let result = json!({"id": "e2", "data": {"ref": "r-9", "state": "done"}});
    assert_eq!(
        deliver(&fixture, result.clone()).await,
        receive::Outcome::Applied(id, Status::Succeeded)
    );
    assert_eq!(deliver(&fixture, result).await, receive::Outcome::Duplicate);
    // A late callback for the terminal request is stored and ignored.
    let late = json!({"id": "e3", "data": {"ref": "r-9", "state": "rejected"}});
    assert_eq!(deliver(&fixture, late).await, receive::Outcome::Ignored(id));
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM connector_request WHERE status = 'SUCCEEDED'")
            .await,
        1
    );
    // Orphans are kept, and bounded.
    for n in 0..4 {
        let orphan = json!({"id": format!("o{n}"), "data": {"ref": "nobody", "state": "done"}});
        assert_eq!(deliver(&fixture, orphan).await, receive::Outcome::Orphan);
    }
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM connector_event WHERE NOT matched")
            .await,
        2
    );
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM connector_event WHERE matched")
            .await,
        3
    );
}

/// R26: a run that ends cancels the `PENDING` requests it awaited, with their two events; a
/// request already terminal is left as it is.
#[sqlx::test(migrations = false)]
async fn cancelling_a_pending_request_moves_only_pending_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let fixture = Fixture::new(pool, connect).await;
    let store = fixture.store();
    let update = |status| call::Update {
        status,
        http_status: Some(202),
        external_reference: None,
        error: None,
        response: json!({}),
        response_bytes: 0,
        duration_ms: 1,
        output: None,
        next_attempt_after: None,
    };
    let mut ids = Vec::new();
    for (key, status) in [("p", Status::Pending), ("s", Status::Succeeded)] {
        let Claim::Inserted(id) = store.claim(new_row(key)).await.unwrap() else {
            panic!("new row")
        };
        assert!(store.finish(id, Status::Sending, update(status)).await.unwrap());
        ids.push(id);
    }
    let mut tx = fixture
        .db
        .begin_tenant(&fixture.scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    crate::connectors::flow_tool::cancel_requests(&fixture.emitter, &mut tx, &ids)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM connector_request WHERE status = 'CANCELLED'")
            .await,
        1
    );
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM connector_request WHERE status = 'SUCCEEDED'")
            .await,
        1
    );
    let cancelled = fixture
        .count("SELECT count(*) FROM outbox WHERE convert_from(payload, 'UTF8') LIKE '%CANCELLED%'")
        .await;
    assert_eq!(cancelled, 2, "updated and completed, for the one cancelled request");
}
