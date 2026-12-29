#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use kn_db::{
    Db, DbOptions, SchemaName, TenantId, TenantScope,
    testing::{TestDatabase, predicate_only_tx},
};
use kn_outbox::QueueSchema;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

pub(crate) struct Stack {
    pub(crate) tdb: TestDatabase,
    pub(crate) db: Db,
    pub(crate) outbox: Outbox,
    pub(crate) a: TenantScope,
    pub(crate) b: TenantScope,
}
pub(crate) async fn setup(pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    let tdb = TestDatabase::provision(pool, connect).await;
    kn_db::migrate::run(
        &tdb.database(),
        &[kn_core::schema::migrations(), migrations()],
        &[],
        &DbOptions::default(),
    )
    .await
    .unwrap();
    let db = tdb.db();
    let a = TenantScope::new(TenantId::generate(), SchemaName::parse("data").unwrap());
    let b = TenantScope::new(TenantId::generate(), SchemaName::parse("data").unwrap());
    let mut admin = tdb.admin().await;
    for (scope, slug) in [(&a, "alpha"), (&b, "beta")] {
        sqlx::query("INSERT INTO public.tenant(id,slug,name,edition,status,updated_at) VALUES($1,$2,$2,'PROFESSIONAL','ACTIVE',now())")
            .bind(scope.id().as_uuid()).bind(slug).execute(&mut admin).await.unwrap();
    }
    let outbox = Outbox::connect_in(
        &db,
        QueueSchema::named(&SchemaName::parse("notify").unwrap()),
    )
    .await
    .unwrap();
    let mut tx = db.begin_platform("notify-table-shape-test").await.unwrap();
    kn_outbox::testing::check_queue_tables_in(&mut tx, outbox.schema())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    Stack {
        tdb,
        db,
        outbox,
        a,
        b,
    }
}
fn rendered() -> Rendered {
    Rendered {
        subject: Secret::new("Welcome".to_owned()),
        html: Secret::new("<p>SECRET-TOKEN</p>".to_owned()),
        text: Some(Secret::new("SECRET-TOKEN".to_owned())),
    }
}
pub(crate) async fn add(
    stack: &Stack,
    scope: &TenantScope,
    source: &str,
    key: Option<&str>,
) -> Uuid {
    add_with(stack, scope, source, key, None, None).await
}
/// [`add`] with the message's org node (kn-dev spec p9/08 R19) and the caller's headers.
pub(crate) async fn add_with(
    stack: &Stack,
    scope: &TenantScope,
    source: &str,
    key: Option<&str>,
    org_node: Option<Uuid>,
    headers: Option<&crate::admission::Headers>,
) -> Uuid {
    let id = Uuid::now_v7();
    let rendered = rendered();
    let recipient = Secret::new("ada@example.com".to_owned());
    let mut tx = stack
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    lock(&mut tx).await.unwrap();
    let (_, pending) = enqueue(
        &mut tx,
        &stack.outbox,
        New {
            id,
            recipient: &recipient,
            template_key: "user.invite",
            locale: "en-US",
            version: 1,
            rendered: &rendered,
            source,
            idempotency_key: key,
            record: None,
            sent_by: None,
            flow_run: None,
            module: None,
            bulk: false,
            suppressed: None,
            headers,
            message_id: None,
            org_node,
        },
        &EventContext::default(),
    )
    .await
    .unwrap();
    stack
        .outbox
        .commit(tx, pending.into_iter().collect())
        .await
        .unwrap();
    id
}
#[sqlx::test(migrations = false)]
async fn atomic_outbox_replay_and_tenant_isolation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = setup(pool, connect).await;
    let id = add(&stack, &stack.a, "kn-identity", Some("intent-1")).await;
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    lock(&mut tx).await.unwrap();
    let summary = replay(&mut tx, "kn-identity", "intent-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.id, id);
    assert!(summary.replayed);
    let raw: Vec<u8> = sqlx::query_scalar("SELECT payload FROM notify.outbox WHERE tenant_id=$1")
        .bind(stack.a.id().as_uuid())
        .fetch_one(tx.conn())
        .await
        .unwrap();
    let text = String::from_utf8(raw.clone()).unwrap();
    assert!(!text.contains("SECRET-TOKEN"));
    assert!(!text.contains("ada@example.com"));
    let event: PlatformEvent<Queued> = serde_json::from_slice(&raw).unwrap();
    assert_eq!(event.tenant_id, Some(stack.a.id().as_uuid()));
    assert_eq!(event.payload.message_id, id);
    assert!(rate_delay(&mut tx, Cap::Api, 1).await.unwrap().is_none());
    tx.commit().await.unwrap();
    let mut other = stack
        .db
        .begin_tenant(&stack.b, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(
        replay(&mut other, "kn-identity", "intent-1")
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        claim(&mut other, id, Duration::from_secs(120), 5)
            .await
            .unwrap(),
        Claim::Ack
    ));
    other.commit().await.unwrap();
    let mut bypass = predicate_only_tx(&stack.db, &stack.b, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(
        replay(&mut bypass, "kn-identity", "intent-1")
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        claim(&mut bypass, id, Duration::from_secs(120), 5)
            .await
            .unwrap(),
        Claim::Ack
    ));
    bypass.commit().await.unwrap();
    // An aborted enqueue leaves neither its sensitive body nor a publishable work item.
    let rolled_back = Uuid::now_v7();
    let rendered = rendered();
    let recipient = Secret::new("other@example.com".to_owned());
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let (_, rolled_back_receipt) = enqueue(
        &mut tx,
        &stack.outbox,
        New {
            id: rolled_back,
            recipient: &recipient,
            template_key: "user.invite",
            locale: "en",
            version: 1,
            rendered: &rendered,
            source: "api",
            idempotency_key: None,
            record: None,
            sent_by: None,
            flow_run: None,
            module: None,
            bulk: false,
            suppressed: None,
            headers: None,
            message_id: None,
            org_node: None,
        },
        &EventContext::default(),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    drop(rolled_back_receipt);
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notify.email_message WHERE tenant_id=$1 AND id=$2",
    )
    .bind(stack.a.id().as_uuid())
    .bind(rolled_back)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(count, 0);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.outbox WHERE tenant_id=$1")
        .bind(stack.a.id().as_uuid())
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(count, 1);
    tx.commit().await.unwrap();
    add(&stack, &stack.a, "api", None).await;
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    lock(&mut tx).await.unwrap();
    assert!(rate_delay(&mut tx, Cap::Api, 1).await.unwrap().is_some());
    assert_eq!(
        rate_delay(&mut tx, Cap::Api, 0).await.unwrap(),
        Some(Duration::from_secs(3600))
    );
    tx.commit().await.unwrap();
    stack.db.close().await;
}
#[sqlx::test(migrations = false)]
async fn active_lease_crash_recovery_is_fenced_and_terminal_states_clear_parts(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = setup(pool, connect).await;
    let id = add(&stack, &stack.a, "api", None).await;
    let lease = Duration::from_secs(120);
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let Claim::Send(first) = claim(&mut tx, id, lease, 5).await.unwrap() else {
        panic!("claim")
    };
    assert_eq!(first.fence, 1);
    tx.commit().await.unwrap();
    // A second delivery during the live lease must retain the broker work; the first process
    // may crash before it records the relay outcome.
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(matches!(
        claim(&mut tx, id, lease, 5).await.unwrap(),
        Claim::Defer(_)
    ));
    tx.commit().await.unwrap();
    let mut admin = stack.tdb.admin().await;
    sqlx::query(
        "UPDATE notify.email_message SET lease_until=now()-interval '1 second' WHERE id=$1",
    )
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let Claim::Send(second) = claim(&mut tx, id, lease, 5).await.unwrap() else {
        panic!("reclaim")
    };
    assert_eq!(second.fence, 2);
    assert!(second.rendered.html.expose().contains("SECRET-TOKEN"));
    tx.commit().await.unwrap();
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(
        !sent(&mut tx, id, first.fence, "<stale@example.com>", "platform")
            .await
            .unwrap()
    );
    assert!(!renew(&mut tx, id, first.fence, lease).await.unwrap());
    assert!(
        failed(
            &mut tx,
            id,
            first.fence,
            Failure::Connection,
            5,
            Duration::from_secs(60),
            "platform",
        )
        .await
        .unwrap()
        .is_none()
    );
    assert!(renew(&mut tx, id, second.fence, lease).await.unwrap());
    assert!(matches!(
        failed(
            &mut tx,
            id,
            second.fence,
            Failure::Connection,
            5,
            Duration::from_secs(60),
            "platform",
        )
        .await
        .unwrap(),
        Some(AfterFailure::Retry(_))
    ));
    tx.commit().await.unwrap();
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(matches!(
        claim(&mut tx, id, lease, 5).await.unwrap(),
        Claim::Defer(_)
    ));
    tx.commit().await.unwrap();
    sqlx::query(
        "UPDATE notify.email_message SET next_attempt_at=now()-interval '1 second' WHERE id=$1",
    )
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let Claim::Send(third) = claim(&mut tx, id, lease, 5).await.unwrap() else {
        panic!("retry")
    };
    assert_eq!(third.fence, 3);
    assert!(matches!(
        failed(
            &mut tx,
            id,
            third.fence,
            Failure::RelayRejected(550),
            5,
            Duration::from_secs(60),
            "platform",
        )
        .await
        .unwrap(),
        Some(AfterFailure::Failed(_))
    ));
    tx.commit().await.unwrap();
    let (status, html, text, error): (String, Option<Vec<u8>>, Option<Vec<u8>>, String) =
        sqlx::query_as(
            "SELECT status,body_html,body_text,last_error FROM notify.email_message WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(status, "FAILED");
    assert!(html.is_none() && text.is_none());
    assert_eq!(error, Failure::RelayRejected(550).diagnostic());
    assert!(!error.contains("ada"));
    assert!(!error.contains("SECRET"));
    let accepted = add(&stack, &stack.a, "api", None).await;
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let Claim::Send(attempt) = claim(&mut tx, accepted, lease, 5).await.unwrap() else {
        panic!("send")
    };
    assert!(
        sent(
            &mut tx,
            accepted,
            attempt.fence,
            "<generated@example.com>",
            "platform"
        )
        .await
        .unwrap()
    );
    tx.commit().await.unwrap();
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM notify.email_message WHERE id=$1 AND status='SENT' AND body_html IS NULL AND body_text IS NULL AND sent_at IS NOT NULL").bind(accepted).fetch_one(&mut admin).await.unwrap();
    assert_eq!(count, 1);
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(matches!(
        claim(&mut tx, id, lease, 5).await.unwrap(),
        Claim::Ack
    ));
    assert!(matches!(
        claim(&mut tx, accepted, lease, 5).await.unwrap(),
        Claim::Ack
    ));
    tx.commit().await.unwrap();
    let exhausted = add(&stack, &stack.a, "api", None).await;
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(matches!(
        claim(&mut tx, exhausted, lease, 1).await.unwrap(),
        Claim::Send(_)
    ));
    tx.commit().await.unwrap();
    sqlx::query(
        "UPDATE notify.email_message SET lease_until=now()-interval '1 second' WHERE id=$1",
    )
    .bind(exhausted)
    .execute(&mut admin)
    .await
    .unwrap();
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(matches!(
        claim(&mut tx, exhausted, lease, 1).await.unwrap(),
        Claim::Exhausted { .. }
    ));
    tx.commit().await.unwrap();
    let (attempts,error,html):(i32,String,Option<Vec<u8>>) = sqlx::query_as("SELECT attempts,last_error,body_html FROM notify.email_message WHERE id=$1 AND status='FAILED'")
        .bind(exhausted).fetch_one(&mut admin).await.unwrap();
    assert_eq!(attempts, 1);
    assert_eq!(error, Failure::AttemptsExhausted.diagnostic());
    assert!(html.is_none());
    stack.db.close().await;
}

#[sqlx::test(migrations = false)]
async fn concurrent_public_enqueues_cannot_exceed_rolling_cap(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = setup(pool, connect).await;
    let sends = (0..8).map(|_| async {
        let mut tx = stack
            .db
            .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        lock(&mut tx).await.unwrap();
        if rate_delay(&mut tx, Cap::Api, 1).await.unwrap().is_some() {
            tx.rollback().await.unwrap();
            return false;
        }
        let rendered = rendered();
        let recipient = Secret::new("ada@example.com".to_owned());
        let (_, pending) = enqueue(
            &mut tx,
            &stack.outbox,
            New {
                id: Uuid::now_v7(),
                recipient: &recipient,
                template_key: "user.invite",
                locale: "en",
                version: 1,
                rendered: &rendered,
                source: "api",
                idempotency_key: None,
                record: None,
                sent_by: None,
                flow_run: None,
                module: None,
                bulk: false,
                suppressed: None,
                headers: None,
                message_id: None,
                org_node: None,
            },
            &EventContext::default(),
        )
        .await
        .unwrap();
        stack
            .outbox
            .commit(tx, pending.into_iter().collect())
            .await
            .unwrap();
        true
    });
    assert_eq!(
        futures::future::join_all(sends)
            .await
            .into_iter()
            .filter(|accepted| *accepted)
            .count(),
        1
    );
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.outbox WHERE tenant_id=$1")
        .bind(stack.a.id().as_uuid())
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(count, 1);
    tx.commit().await.unwrap();
    stack.db.close().await;
}

/// Kn-dev spec p9/01 C6: schema `notify` follows spec p1/02's conventions, its
/// `tenant_isolation` policies in the init-plan form; the queue tables are the exceptions
/// kn-outbox names for the schema.
#[sqlx::test(migrations = false)]
async fn notify_schema_follows_the_conventions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    let mut tx = s.db.begin_platform("test: catalog").await.unwrap();
    let mut exceptions = kn_outbox::testing::catalog_exceptions_in(QueueSchema::named(
        &SchemaName::parse("notify").unwrap(),
    ));
    // The push tables stamp rows with `clock_timestamp()`, not the transaction's `now()`
    // (migration 0009): a device registered and a message queued in one transaction keep their order.
    for table in [
        "notify.push_device",
        "notify.push_message",
        "notify.channel_message",
    ] {
        exceptions.push(kn_db::testing::Exception::new(
            table,
            kn_db::testing::Convention::Types,
            "created_at defaults to clock_timestamp() (migration 0009)",
        ));
    }
    // Kn-dev spec p10/13: the tenant-wide counters, idempotency answers and verification codes
    // have no node (they never reach a node-bound read) and stamp `clock_timestamp()`.
    for table in [
        "notify.channel_usage",
        "notify.notification_send",
        "notify.destination_verification",
    ] {
        for convention in [
            kn_db::testing::Convention::Types,
            kn_db::testing::Convention::TreeScoped,
        ] {
            exceptions.push(kn_db::testing::Exception::new(
                table,
                convention,
                "tenant-wide channel bookkeeping, root-bound, no node (kn-dev spec p10/13 R49, R51)",
            ));
        }
    }
    exceptions.push(kn_db::testing::Exception::new(
        "notify.channel_usage",
        kn_db::testing::Convention::Ids,
        "keyed by (channel, span, window), counters not entities (kn-dev spec p10/13 R49)",
    ));
    for (convention, why) in [
        (
            kn_db::testing::Convention::Ids,
            "keyed by the edge's 16-byte nonce, a replay receipt not an entity (kn-dev spec p6/14 A7)",
        ),
        (
            kn_db::testing::Convention::TreeScoped,
            "one replay boundary per tenant, no node (kn-dev spec p6/14 A7)",
        ),
    ] {
        exceptions.push(kn_db::testing::Exception::new(
            "notify.web_push_enrollment_receipt",
            convention,
            why,
        ));
    }
    // Kn-dev spec p9/03 R12, R38: kn-notify's own tables, read and written root-bound.
    for table in [
        "notify.email_message",
        "notify.push_device",
        "notify.push_message",
        "notify.channel_message",
    ] {
        exceptions.push(kn_db::testing::Exception::new(
            table,
            kn_db::testing::Convention::TreeScoped,
            "kn-notify's own table, root-bound (kn-dev spec p9/03 R12, R38)",
        ));
    }
    if let Err(violations) = kn_db::testing::check_catalog(&mut tx, &["notify"], &exceptions).await
    {
        panic!("schema notify breaks the conventions:\n{violations}");
    }
    tx.rollback().await.unwrap();
}

/// Kn-dev spec p9/06 R36, R37: a message's event names the caller's bound node, in the envelope
/// and on the outbox row (the relay's `X-Org-Node-Id`); a caller with no binding names the root.
#[sqlx::test(migrations = false)]
async fn events_name_the_actors_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = setup(pool, connect).await;
    let tenant = stack.a.id().as_uuid();
    let node = Uuid::now_v7();
    let rendered = rendered();
    let recipient = Secret::new("ada@example.com".to_owned());
    for (context, expected) in [
        (
            EventContext {
                org_node: Some(node),
                ..EventContext::default()
            },
            node,
        ),
        (EventContext::default(), tenant),
    ] {
        let mut tx = stack
            .db
            .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        lock(&mut tx).await.unwrap();
        let (_, pending) = enqueue(
            &mut tx,
            &stack.outbox,
            New {
                id: Uuid::now_v7(),
                recipient: &recipient,
                template_key: "user.invite",
                locale: "en-US",
                version: 1,
                rendered: &rendered,
                source: "api",
                idempotency_key: None,
                record: None,
                sent_by: None,
                flow_run: None,
                module: None,
                bulk: false,
                suppressed: None,
                headers: None,
                message_id: None,
                org_node: None,
            },
            &context,
        )
        .await
        .unwrap();
        let (row, raw): (Uuid, Vec<u8>) = sqlx::query_as(
            "SELECT org_node_id, payload FROM notify.outbox WHERE tenant_id=$1 ORDER BY seq DESC LIMIT 1",
        )
        .bind(tenant)
        .fetch_one(tx.conn())
        .await
        .unwrap();
        let event: PlatformEvent<Queued> = serde_json::from_slice(&raw).unwrap();
        assert_eq!(row, expected);
        assert_eq!(event.org_node_id, Some(expected));
        stack
            .outbox
            .commit(tx, pending.into_iter().collect())
            .await
            .unwrap();
    }
}
