//! Integration tests against the spike's Postgres 15 + NATS 2.10 containers
//! (`KN_DATABASE_URL`, `KN_NATS_URL`; `run-suite.sh` starts them). Every test uses its own
//! uniquely named tables and stream, so they run in parallel.

use std::time::Duration;

use async_nats::jetstream::{self, stream};
use kn_db::queue::{self, Hold, QueueOrder, QueueTable, VacuumTuning};
use kn_db::{
    BypassPolicy, CollectionDef, Db, FieldDef, FieldType, TenantId, Value, begin_platform,
    begin_tenant, create_collection, insert,
};
use kn_outbox::envelope::ChangeType;
use kn_outbox::jobs::{Backoff, Jobs, Outcome, Worker, WorkerConfig};
use kn_outbox::outbox::{NotifyMode, Outbox, RecordChange};
use kn_outbox::relay::{Relay, RelayConfig};
use kn_outbox::{Error, schema};
use tokio_util::sync::CancellationToken;

fn url() -> String {
    std::env::var("KN_DATABASE_URL").expect("KN_DATABASE_URL (run-suite.sh sets it)")
}

fn uniq(prefix: &str) -> String {
    format!("{prefix}_{}", fastrand::u32(..))
}

struct Fixture {
    db: Db,
    orders: CollectionDef,
    outbox: QueueTable,
    jobs: QueueTable,
}

async fn fixture(partitions: i16) -> Fixture {
    let db = schema::connect(&url(), 8, "kn-test").await.unwrap();
    let orders = CollectionDef::new(
        &uniq("orders"),
        vec![
            FieldDef::new("note", FieldType::String).unwrap(),
            FieldDef::new("version", FieldType::Long).unwrap(),
        ],
    )
    .unwrap();
    let outbox = QueueTable::new(&uniq("ob"), QueueOrder::Partitioned { partitions }).unwrap();
    let jobs = QueueTable::new(&uniq("jq"), QueueOrder::Scheduled).unwrap();
    let mut tx = begin_platform(&db).await.unwrap();
    create_collection(&mut tx, &orders, BypassPolicy::PlatformRole).await.unwrap();
    queue::create_queue(&mut tx, &outbox, VacuumTuning::Queue { dead_rows: 1000 }).await.unwrap();
    queue::create_queue(&mut tx, &jobs, VacuumTuning::Default).await.unwrap();
    tx.commit().await.unwrap();
    Fixture { db, orders, outbox, jobs }
}

fn tenant(n: u8) -> TenantId {
    TenantId::parse(&format!("00000000-0000-4000-8000-0000000000{n:02x}")).unwrap()
}

async fn create_order(f: &Fixture, ob: &Outbox, t: TenantId, note: &str) -> (String, i64) {
    let mut tx = begin_tenant(&f.db, t).await.unwrap();
    let rec = insert(
        &mut tx,
        &f.orders,
        &[("note", Value::Text(note.into())), ("version", Value::Int(1))],
    )
    .await
    .unwrap();
    let mut data = serde_json::Map::new();
    data.insert("note".into(), note.into());
    let em = ob
        .emit_record_changed(
            &mut tx,
            RecordChange {
                collection: f.orders.name(),
                record_id: &rec.id,
                change: ChangeType::Created,
                data: Some(data),
                previous: None,
                changed_fields: vec![],
                user_id: None,
                contains_masked_fields: false,
                owner_scoped: false,
            },
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (rec.id, em.seq)
}

async fn enqueue_jobs(f: &Fixture, n: usize, payload: &str, max_attempts: i32) {
    let jobs = Jobs::new(f.jobs.clone()).unwrap();
    for i in 0..n {
        let mut tx = begin_tenant(&f.db, tenant(u8::try_from(i % 3).unwrap())).await.unwrap();
        jobs.enqueue(&mut tx, "test", payload.as_bytes(), max_attempts, None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
}

fn worker(f: &Fixture, lease_ms: u64, batch: i64) -> Worker {
    Worker::new(
        f.db.clone(),
        Jobs::new(f.jobs.clone()).unwrap(),
        WorkerConfig {
            lease: Duration::from_millis(lease_ms),
            batch,
            backoff: Backoff {
                base: Duration::from_millis(200),
                cap: Duration::from_secs(5),
                jitter: 0.0,
            },
        },
    )
}

// ------------------------------------------------------------------------------- job queue

#[tokio::test]
async fn jobs_two_workers_claim_disjoint_sets() {
    let f = fixture(1).await;
    enqueue_jobs(&f, 100, "x", 3).await;
    let (a, b) = (worker(&f, 30_000, 60), worker(&f, 30_000, 60));
    let (ca, cb) = tokio::join!(a.claim(), b.claim());
    let (ca, cb) = (ca.unwrap(), cb.unwrap());
    let mut all: Vec<i64> = ca.iter().chain(&cb).map(|j| j.seq).collect();
    all.sort_unstable();
    all.dedup();
    assert_eq!(ca.len() + cb.len(), 100, "SKIP LOCKED hands out every job once");
    assert_eq!(all.len(), 100, "no job claimed twice");
    // Nothing left: all 100 are under live leases.
    assert!(worker(&f, 30_000, 60).claim().await.unwrap().is_empty());
}

#[tokio::test]
async fn jobs_lease_expiry_hands_the_job_on_and_fences_the_old_owner() {
    let f = fixture(1).await;
    enqueue_jobs(&f, 1, "x", 5).await;
    let a = worker(&f, 300, 10);
    let b = worker(&f, 300, 10);
    let ja = a.claim().await.unwrap();
    assert_eq!(ja.len(), 1);
    assert_eq!(ja[0].attempts, 1);
    assert!(b.claim().await.unwrap().is_empty(), "live lease: not claimable");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let jb = b.claim().await.unwrap();
    assert_eq!(jb.len(), 1, "expired lease: claimable again");
    assert_eq!(jb[0].seq, ja[0].seq);
    assert_eq!(jb[0].attempts, 2);
    // A finishes late: fenced, changes nothing, and its tenant tx must roll back.
    let jobs = Jobs::new(f.jobs.clone()).unwrap();
    let mut tx = begin_tenant(&f.db, ja[0].tenant).await.unwrap();
    assert!(matches!(jobs.complete_in(&mut tx, &ja[0]).await, Err(Error::LeaseLost { .. })));
    tx.rollback().await.unwrap();
    let mut tx = begin_tenant(&f.db, jb[0].tenant).await.unwrap();
    jobs.complete_in(&mut tx, &jb[0]).await.unwrap();
    tx.commit().await.unwrap();
    let mut p = begin_platform(&f.db).await.unwrap();
    assert_eq!(queue::depth(&mut p, &f.jobs).await.unwrap(), (0, 0));
}

#[tokio::test]
async fn jobs_failures_retry_with_exponential_backoff_then_dead_letter() {
    let f = fixture(1).await;
    enqueue_jobs(&f, 1, "x", 3).await;
    let w = worker(&f, 5_000, 10);
    let fail = |_db: Db, _jobs: Jobs, j: queue::Claimed| async move {
        Err::<(), _>(Error::Config(format!("boom {}", j.attempts)))
    };
    let mut seen = Vec::new();
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        for (_, o) in w.run_once(fail).await.unwrap() {
            seen.push((o, started.elapsed()));
        }
        if matches!(seen.last(), Some((Outcome::DeadLettered { .. }, _))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let outcomes: Vec<_> = seen.iter().map(|(o, _)| o.clone()).collect();
    assert_eq!(
        outcomes,
        vec![
            Outcome::Retried { attempt: 1, delay: Duration::from_millis(200) },
            Outcome::Retried { attempt: 2, delay: Duration::from_millis(400) },
            Outcome::DeadLettered { attempt: 3 },
        ]
    );
    // The job was not claimable before its backoff elapsed.
    let gap1 = seen[1].1 - seen[0].1;
    let gap2 = seen[2].1 - seen[1].1;
    assert!(gap1 >= Duration::from_millis(190), "{gap1:?}");
    assert!(gap2 >= Duration::from_millis(390), "{gap2:?}");
    let mut p = begin_platform(&f.db).await.unwrap();
    assert_eq!(queue::depth(&mut p, &f.jobs).await.unwrap(), (0, 1));
    let dead = queue::dead_items(&mut p, &f.jobs).await.unwrap();
    assert_eq!(dead[0].1, 3);
    assert!(dead[0].2.contains("boom 3"), "{dead:?}");
}

#[tokio::test]
async fn jobs_effect_outbox_event_and_completion_commit_atomically() {
    let f = fixture(4).await;
    enqueue_jobs(&f, 1, "x", 5).await;
    let ob = Outbox::new(f.outbox.clone(), NotifyMode::None).unwrap();
    let jobs = Jobs::new(f.jobs.clone()).unwrap();
    // Attempt 1 "crashes" after its writes, before commit (the TenantTx is dropped).
    let w = worker(&f, 300, 1);
    let j1 = w.claim().await.unwrap().remove(0);
    {
        let mut tx = begin_tenant(&f.db, j1.tenant).await.unwrap();
        insert(&mut tx, &f.orders, &[("note", Value::Text("job".into()))]).await.unwrap();
        jobs.complete_in(&mut tx, &j1).await.unwrap();
        drop(tx); // crash: rolled back
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    // Attempt 2 commits effect + event + completion together.
    let j2 = w.claim().await.unwrap().remove(0);
    assert_eq!((j2.seq, j2.attempts), (j1.seq, 2));
    let mut tx = begin_tenant(&f.db, j2.tenant).await.unwrap();
    let rec = insert(&mut tx, &f.orders, &[("note", Value::Text("job".into()))]).await.unwrap();
    ob.emit_record_changed(
        &mut tx,
        RecordChange {
            collection: f.orders.name(),
            record_id: &rec.id,
            change: ChangeType::Created,
            data: None,
            previous: None,
            changed_fields: vec![],
            user_id: None,
            contains_masked_fields: false,
            owner_scoped: false,
        },
    )
    .await
    .unwrap();
    jobs.complete_in(&mut tx, &j2).await.unwrap();
    tx.commit().await.unwrap();
    let mut p = begin_platform(&f.db).await.unwrap();
    let rows = kn_db::platform_scan(&mut p, &f.orders).await.unwrap();
    assert_eq!(rows.len(), 1, "exactly one effect");
    assert_eq!(queue::depth(&mut p, &f.jobs).await.unwrap(), (0, 0));
    assert_eq!(queue::depth(&mut p, &f.outbox).await.unwrap(), (1, 0));
}

// ---------------------------------------------------------------------------------- outbox

#[tokio::test]
async fn outbox_rolled_back_write_leaves_no_row_and_tenant_comes_from_the_tx() {
    let f = fixture(4).await;
    let ob = Outbox::new(f.outbox.clone(), NotifyMode::InTx).unwrap();
    let mut tx = begin_tenant(&f.db, tenant(1)).await.unwrap();
    let rec = insert(&mut tx, &f.orders, &[("note", Value::Text("rb".into()))]).await.unwrap();
    ob.emit_record_changed(
        &mut tx,
        RecordChange {
            collection: f.orders.name(),
            record_id: &rec.id,
            change: ChangeType::Created,
            data: None,
            previous: None,
            changed_fields: vec![],
            user_id: None,
            contains_masked_fields: false,
            owner_scoped: false,
        },
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    let (_, _) = create_order(&f, &ob, tenant(2), "ok").await;
    let mut p = begin_platform(&f.db).await.unwrap();
    assert_eq!(queue::depth(&mut p, &f.outbox).await.unwrap(), (1, 0));
    let mut found = Vec::new();
    for part in 0..4 {
        found.extend(queue::claim(&mut p, &f.outbox, Some(part), 10, Hold::Transaction).await.unwrap());
    }
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].tenant, tenant(2));
    assert_eq!(found[0].kind, format!("kelta.record.changed.{}.{}", tenant(2), f.orders.name()));
    let body: serde_json::Value = serde_json::from_slice(&found[0].payload).unwrap();
    assert_eq!(body["tenantId"], tenant(2).to_string());
    assert_eq!(body["eventId"], found[0].id.to_string());
}

#[tokio::test]
async fn outbox_partition_lock_is_exclusive_and_rotates() {
    let f = fixture(4).await;
    let ob = Outbox::new(f.outbox.clone(), NotifyMode::None).unwrap();
    // Find records landing in two different partitions.
    let mut parts = std::collections::BTreeSet::new();
    let mut i = 0;
    while parts.len() < 2 {
        let (_, seq) = create_order(&f, &ob, tenant(1), &format!("n{i}")).await;
        let mut p = begin_platform(&f.db).await.unwrap();
        for part in 0..4 {
            if queue::claim(&mut p, &f.outbox, Some(part), 100, Hold::Transaction)
                .await
                .unwrap()
                .iter()
                .any(|c| c.seq == seq)
            {
                parts.insert(part);
            }
        }
        p.rollback().await.unwrap();
        i += 1;
    }
    let mut a = begin_platform(&f.db).await.unwrap();
    let mut b = begin_platform(&f.db).await.unwrap();
    let mut c = begin_platform(&f.db).await.unwrap();
    let pa = queue::claim_partition(&mut a, &f.outbox, 0).await.unwrap().unwrap();
    let pb = queue::claim_partition(&mut b, &f.outbox, 0).await.unwrap().unwrap();
    assert_ne!(pa, pb, "a held partition is skipped");
    assert_eq!(queue::claim_partition(&mut c, &f.outbox, 0).await.unwrap(), None);
    drop(a); // crash of the holder: released at once
    let mut d = begin_platform(&f.db).await.unwrap();
    assert_eq!(queue::claim_partition(&mut d, &f.outbox, 0).await.unwrap(), Some(pa));
}

#[tokio::test]
async fn outbox_oversized_event_is_stored_slim() {
    let f = fixture(2).await;
    let ob = Outbox::new(f.outbox.clone(), NotifyMode::None).unwrap().with_max_event_bytes(2_000);
    let big = "x".repeat(5_000);
    create_order(&f, &ob, tenant(1), &big).await;
    let mut p = begin_platform(&f.db).await.unwrap();
    let mut found = Vec::new();
    for part in 0..2 {
        found.extend(queue::claim(&mut p, &f.outbox, Some(part), 10, Hold::Transaction).await.unwrap());
    }
    let body: serde_json::Value = serde_json::from_slice(&found[0].payload).unwrap();
    assert_eq!(body["payload"]["payloadOmitted"], true);
    assert!(body["payload"].get("data").is_none());
    assert!(found[0].payload.len() < 2_000);
}

async fn test_stream(js: &jetstream::Context, collection: &str) -> String {
    let name = uniq("TEST").to_uppercase();
    js.create_stream(stream::Config {
        name: name.clone(),
        subjects: vec![format!("kelta.record.changed.*.{collection}")],
        duplicate_window: Duration::from_secs(120),
        storage: stream::StorageType::File,
        ..Default::default()
    })
    .await
    .unwrap();
    name
}

async fn js() -> jetstream::Context {
    let client = async_nats::connect(std::env::var("KN_NATS_URL").expect("KN_NATS_URL")).await.unwrap();
    jetstream::new(client)
}

#[tokio::test]
async fn relay_publishes_dedups_and_dead_letters_a_poison_row_without_blocking() {
    let f = fixture(1).await; // one partition: strict order, so the poison row is a head row
    let js = js().await;
    let stream_name = test_stream(&js, f.orders.name()).await;
    // Limit far above the server's 1 MiB max_payload, so the oversized row reaches the relay.
    let ob = Outbox::new(f.outbox.clone(), NotifyMode::InTx).unwrap().with_max_event_bytes(4 << 20);
    create_order(&f, &ob, tenant(1), "first").await;
    create_order(&f, &ob, tenant(1), &"p".repeat(1_100_000)).await; // poison: > max_payload
    create_order(&f, &ob, tenant(2), "third").await;

    // Pre-publish the first row by hand, as a relay that crashed after the ack would have.
    let mut p = begin_platform(&f.db).await.unwrap();
    let rows = queue::claim(&mut p, &f.outbox, Some(0), 1, Hold::Transaction).await.unwrap();
    let ack = js
        .send_publish(
            rows[0].kind.clone(),
            async_nats::jetstream::message::PublishMessage::build()
                .payload(rows[0].payload.clone().into())
                .message_id(rows[0].id.to_string()),
        )
        .await
        .unwrap()
        .await
        .unwrap();
    assert!(!ack.duplicate);
    p.rollback().await.unwrap(); // "crash": the row stays

    let relay = Relay::new(
        f.db.clone(),
        js.clone(),
        f.outbox.clone(),
        RelayConfig { tasks: 2, poll: Duration::from_millis(50), ..RelayConfig::default() },
    );
    let stats = relay.stats();
    let cancel = CancellationToken::new();
    let run = tokio::spawn(relay.run(url(), cancel.clone()));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut p = begin_platform(&f.db).await.unwrap();
        let d = queue::depth(&mut p, &f.outbox).await.unwrap();
        p.rollback().await.unwrap();
        if d == (0, 1) || std::time::Instant::now() > deadline {
            assert_eq!(d, (0, 1), "drained, poison row dead-lettered");
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    cancel.cancel();
    run.await.unwrap().unwrap();
    use std::sync::atomic::Ordering::Relaxed;
    assert_eq!(stats.duplicates.load(Relaxed), 1, "the re-published first row was de-duplicated");
    assert_eq!(stats.dead_lettered.load(Relaxed), 1);
    let mut s = js.get_stream(&stream_name).await.unwrap();
    assert_eq!(s.info().await.unwrap().state.messages, 2, "first + third, once each");
    let mut p = begin_platform(&f.db).await.unwrap();
    let dead = queue::dead_items(&mut p, &f.outbox).await.unwrap();
    assert!(dead[0].2.contains("max payload"), "{dead:?}");
    js.delete_stream(&stream_name).await.unwrap();
}
