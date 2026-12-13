//! Spec p1/09b → kn-identity's outbox (C18, finding 4), over a migrated database: the queue
//! tables in schema `identity`, the catalog, and `identity_outbox::it::*` with kn-identity's and
//! core's relays on NATS 2.11.

use kn_config::Live;
use kn_db::testing::check_catalog;
use kn_nats::buckets::KN_REVOCATIONS;
use kn_outbox::{Outbox, OutboxMessage, PartitionKey, Relay, RelaySettings, Subject};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::store::outbox_schema;

/// Spec 09b → Storage: the queue tables in schema `identity` have exactly kn-outbox's shape
/// (`kn_outbox::testing::check_queue_tables_in`), 16 partitions, and an empty dead list that
/// kn-outbox's operations read by schema.
#[sqlx::test(migrations = false)]
async fn queue_tables_have_kn_outboxs_shape(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let mut tx = s.h.state.db.begin_platform("test: queue tables").await.unwrap();
    if let Err(mismatch) = kn_outbox::testing::check_queue_tables_in(&mut tx, outbox_schema()).await {
        panic!("{mismatch}");
    }
    let partitions: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.outbox_partition")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(partitions, 16);
    let dead = kn_outbox::dead::list_in(&mut tx, outbox_schema(), 10).await.unwrap();
    assert!(dead.is_empty());
    tx.rollback().await.unwrap();
    assert_eq!(s.h.state.outbox.partitions(), Some(16));
    assert_eq!(s.h.state.outbox.schema().name(), "identity");
}

/// Spec 09b → Storage: schema `identity` follows spec 02's conventions; the queue tables are
/// the exceptions kn-outbox names for that schema (`catalog_exceptions_in`), as core's are.
/// Kn-dev spec p9/01 C6: so does the audit queue's schema, `identity_audit_queue`, whose
/// `tenant_isolation` policies are in the init-plan form too.
#[sqlx::test(migrations = false)]
async fn identity_schema_follows_the_conventions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let mut tx = s.h.state.db.begin_platform("test: catalog").await.unwrap();
    let mut exceptions = kn_outbox::testing::catalog_exceptions_in(outbox_schema());
    exceptions.extend(kn_outbox::testing::catalog_exceptions_in(
        crate::store::audit_queue_schema(),
    ));
    // Kn-dev spec p9/03 R12, R38: kn-identity's own tables, read and written root-bound (a grant
    // records its assignment's node as data, spec p9/02).
    for table in [
        "app_consent",
        "audit_pending",
        "audit_window",
        "claim_link",
        "connected_app_secret",
        "credential_security",
        "delivery_intent",
        "delivery_work",
        "federated_identity",
        "grant",
        "grant_token",
        "mfa_factor",
        "mfa_recovery_code",
        "password_credential",
        "password_history",
    ] {
        exceptions.push(kn_db::testing::Exception::new(
            format!("{}.{table}", crate::store::SCHEMA),
            kn_db::testing::Convention::TreeScoped,
            "kn-identity's own table, root-bound (kn-dev spec p9/03 R12, R38)",
        ));
    }
    let schemas = [crate::store::SCHEMA, crate::store::AUDIT_QUEUE_SCHEMA];
    if let Err(violations) = check_catalog(&mut tx, &schemas, &exceptions).await {
        panic!("schema identity breaks the conventions:\n{violations}");
    }
    tx.rollback().await.unwrap();
}

fn fast(settings: RelaySettings) -> RelaySettings {
    RelaySettings {
        tasks: 1,
        poll: Duration::from_millis(50),
        ack_timeout: Duration::from_secs(2),
        ..settings
    }
}

/// Rows in one of the queue tables this file watches (static SQL only: spec p1/02 C6).
async fn count(s: &Stack, table: &str) -> i64 {
    let sql = match table {
        "public.outbox" => "SELECT count(*) FROM public.outbox",
        "identity.outbox" => "SELECT count(*) FROM identity.outbox",
        "identity.outbox_dead" => "SELECT count(*) FROM identity.outbox_dead",
        other => panic!("not a watched table: {other}"),
    };
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar(sql).fetch_one(&mut admin).await.unwrap()
}

async fn wait_until_empty(s: &Stack, table: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while count(s, table).await != 0 {
        assert!(Instant::now() < deadline, "{table} did not drain");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// C18 (finding 4): with `KN_REVOCATIONS` missing, kn-identity's relay keeps its markers
/// pending (a transient failure, never a dead row) while core's relay, on the same database and
/// NATS, keeps draining core's outbox. Once the bucket exists the markers arrive as spec 10's
/// values. Core's relay here is kn-outbox's `Relay` over core's tables, as kn-core runs it.
#[sqlx::test(migrations = false)]
async fn bucket_failure_stalls_only_the_identity_relay(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (_server, nats) = nats().await;
    kn_nats::streams::provision(&nats, &kn_nats::streams::CORE_STREAMS, kn_nats::StreamDecl::defaults)
        .await
        .unwrap();
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let revoked = s
        .revoke_with(&[("client_id", CLIENT)], &[("cookie", refresh.header())])
        .await;
    assert_eq!(revoked.status, 200, "{}", revoked.body);
    assert_eq!(s.queued().await.len(), 1);
    let jti = claims_of(&access_of(&tokens))["jti"].as_str().unwrap().to_owned();

    // Core's outbox: one event in a tenant transaction, on its own tables (`public`).
    let db = &s.h.state.db;
    let core_outbox = Outbox::connect(db).await.unwrap();
    for _ in 0..3 {
        let mut tx = db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let message = OutboxMessage::new(
            Subject::new(format!("kn.inval.principal.{}", ada.user_id)).unwrap(),
            json!({ "eventId": Uuid::now_v7() }).to_string(),
            PartitionKey::new(["principal", ada.user_id.to_string().as_str()]),
        );
        let pending = core_outbox.enqueue(&mut tx, message).await.unwrap();
        core_outbox.commit(tx, vec![pending]).await.unwrap();
    }
    assert_eq!(count(&s, "public.outbox").await, 3);

    let cancel = CancellationToken::new();
    let settings = s.h.state.settings.clone();
    let identity_relay = Relay::new(
        db,
        s.h.state.outbox.clone(),
        Arc::new(nats.clone()),
        Live::from_fn(move || fast(settings.platform().relay())),
    );
    let core_relay = Relay::new(
        db,
        core_outbox,
        Arc::new(nats.clone()),
        Live::from_fn(|| fast(RelaySettings::default())),
    );
    let tasks = [identity_relay, core_relay].map(|relay| {
        let cancel = cancel.clone();
        tokio::spawn(async move { relay.run(cancel).await })
    });

    wait_until_empty(&s, "public.outbox").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(count(&s, "identity.outbox").await, 1, "the marker waits for its bucket");
    assert_eq!(
        count(&s, "identity.outbox_dead").await,
        0,
        "a missing bucket is transient"
    );
    let stream = nats.jetstream().get_stream("KN_INVAL").await.unwrap();
    assert_eq!(stream.cached_info().state.messages, 3, "core's events were published");

    kn_nats::buckets::provision(&nats, &[KN_REVOCATIONS]).await.unwrap();
    wait_until_empty(&s, "identity.outbox").await;
    let bucket = nats.jetstream().get_key_value(KN_REVOCATIONS.name).await.unwrap();
    let value = bucket.get(format!("j.{jti}")).await.unwrap().expect("the marker");
    let marker: Value = serde_json::from_slice(&value).unwrap();
    let exp_ms = claims_of(&access_of(&tokens))["exp"].as_i64().unwrap() * 1000;
    assert!(
        (marker["expiresAtMs"].as_i64().unwrap() - (exp_ms + 120_000)).abs() < 1000,
        "{marker}"
    );
    assert!(marker["revokedAtMs"].as_i64().is_some(), "{marker}");
    assert_eq!(count(&s, "identity.outbox_dead").await, 0);

    cancel.cancel();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
}
