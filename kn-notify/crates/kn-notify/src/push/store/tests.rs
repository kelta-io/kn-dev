#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::store::tests::{Stack, setup};
use kn_db::TenantScope;
use kn_db::testing::predicate_only_tx;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

const APP: &str = "ABCDE12345.io.example.app";

async fn user(stack: &Stack, scope: &TenantScope) -> Uuid {
    let id = Uuid::now_v7();
    let mut admin = stack.tdb.admin().await;
    sqlx::query("INSERT INTO public.platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,$3,'INTERNAL','ACTIVE',now())")
        .bind(id).bind(scope.id().as_uuid()).bind(format!("{id}@example.com"))
        .execute(&mut admin).await.unwrap();
    id
}

async fn register_as(
    stack: &Stack,
    scope: &TenantScope,
    user: Uuid,
    token: &str,
    locale: &str,
) -> (Uuid, bool) {
    let mut tx = stack
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let token = Secret::new(token.to_owned());
    let Registered::Device { device, created } = register(
        &mut tx,
        Registration {
            user,
            platform: "apple",
            token: &token,
            environment: "sandbox",
            app_id: APP,
            locale,
        },
    )
    .await
    .unwrap() else {
        unreachable!("under the limit")
    };
    tx.commit().await.unwrap();
    (device.id, created)
}

#[sqlx::test(migrations = false)]
async fn a_token_moves_to_its_new_caller_and_stays_in_its_tenant(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = setup(pool, connect).await;
    let (ada, bob) = (user(&stack, &stack.a).await, user(&stack, &stack.a).await);
    let token = "ab".repeat(32);
    let (id, created) = register_as(&stack, &stack.a, ada, &token, "en-US").await;
    assert!(created);
    let (again, created) = register_as(&stack, &stack.a, bob, &token, "de").await;
    assert_eq!((again, created), (id, false), "the same row, now bob's");
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(devices(&mut tx, ada).await.unwrap().is_empty());
    let bobs = devices(&mut tx, bob).await.unwrap();
    assert_eq!(bobs.len(), 1);
    assert_eq!(bobs[0].locale, "de");
    assert_eq!(
        device_locale(&mut tx, bob).await.unwrap().as_deref(),
        Some("de")
    );
    assert!(
        !unregister(&mut tx, ada, id).await.unwrap(),
        "another user's device is not found"
    );
    tx.commit().await.unwrap();
    // The other tenant sees nothing, with RLS off too (the predicate alone isolates).
    let mut tx = predicate_only_tx(&stack.db, &stack.b, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(targets(&mut tx, bob).await.unwrap().is_empty());
    assert!(!unregister(&mut tx, bob, id).await.unwrap());
    tx.rollback().await.unwrap();
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(unregister(&mut tx, bob, id).await.unwrap());
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn a_user_has_at_most_the_device_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = setup(pool, connect).await;
    let ada = user(&stack, &stack.a).await;
    for n in 0..super::super::MAX_DEVICES_PER_USER {
        register_as(&stack, &stack.a, ada, &format!("{n:064x}"), "en").await;
    }
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let token = Secret::new("f".repeat(64));
    let refused = register(
        &mut tx,
        Registration {
            user: ada,
            platform: "apple",
            token: &token,
            environment: "sandbox",
            app_id: APP,
            locale: "en",
        },
    )
    .await
    .unwrap();
    assert!(matches!(refused, Registered::TooMany));
    // Re-registering a token the user has is not a new device.
    let known = Secret::new(format!("{:064x}", 0));
    let again = register(
        &mut tx,
        Registration {
            user: ada,
            platform: "apple",
            token: &known,
            environment: "production",
            app_id: APP,
            locale: "en",
        },
    )
    .await
    .unwrap();
    assert!(matches!(again, Registered::Device { created: false, .. }));
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn a_push_is_queued_through_the_outbox_and_clears_its_parts(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = setup(pool, connect).await;
    let ada = user(&stack, &stack.a).await;
    let id = Uuid::now_v7();
    let (title, body) = (
        Secret::new("Case opened".to_owned()),
        Secret::new("SECRET-BODY".to_owned()),
    );
    let params = json!({"id": "1"});
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let pending = enqueue(
        &mut tx,
        &stack.outbox,
        New {
            id,
            recipient: ada,
            sent_by: ada,
            template_key: "case.opened",
            locale: "en",
            version: 1,
            title: &title,
            body: &body,
            route: "records.detail",
            params: &params,
            web_path: "/items/42",
        },
        &EventContext::default(),
    )
    .await
    .unwrap();
    stack.outbox.commit(tx, vec![pending]).await.unwrap();
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let Claim::Send(attempt) = claim(&mut tx, id, Duration::from_secs(60), 3)
        .await
        .unwrap()
    else {
        unreachable!("due work is claimed")
    };
    tx.commit().await.unwrap();
    assert_eq!(attempt.body.expose(), "SECRET-BODY");
    // A redelivery during the lease defers.
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(matches!(
        claim(&mut tx, id, Duration::from_secs(60), 3)
            .await
            .unwrap(),
        Claim::Defer(_)
    ));
    // An Android provider's delay survives the database fence and is enforced on redelivery.
    let provider_delay = Duration::from_secs(90);
    assert_eq!(
        failed(
            &mut tx,
            id,
            attempt.fence,
            Failure::Temporary,
            3,
            Duration::from_secs(2),
            provider_delay
        )
        .await
        .unwrap(),
        Some(After::Retry(provider_delay))
    );
    let Claim::Defer(delay) = claim(&mut tx, id, Duration::from_secs(60), 3)
        .await
        .unwrap()
    else {
        panic!("the persisted provider delay should defer redelivery");
    };
    assert!(delay > Duration::from_secs(85));
    sqlx::query("UPDATE notify.push_message SET next_attempt_at=clock_timestamp() WHERE tenant_id=$1 AND id=$2")
        .bind(stack.a.id().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await
        .unwrap();
    let Claim::Send(attempt) = claim(&mut tx, id, Duration::from_secs(60), 3)
        .await
        .unwrap()
    else {
        panic!("the next attempt should be claimable after the delay");
    };
    assert!(sent(&mut tx, id, attempt.fence, 2).await.unwrap());
    assert!(
        !sent(&mut tx, id, attempt.fence, 2).await.unwrap(),
        "the fence is spent"
    );
    let message = message(&mut tx, id).await.unwrap().unwrap();
    assert_eq!((message.status.as_str(), message.delivered), ("SENT", 2));
    let parts: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT title,body FROM notify.push_message WHERE tenant_id=$1 AND id=$2")
            .bind(stack.a.id().as_uuid())
            .bind(id)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert_eq!(parts, (None, None), "a terminal push keeps no content");
    tx.commit().await.unwrap();
}

/// Kn-dev spec p6/14 R6, R10, R11: a browser makes its member reachable only while Web Push is
/// usable, and a gone answer deletes only the enrollment it was about.
#[sqlx::test(migrations = false)]
async fn a_gone_browser_is_pruned_by_its_revision(pool: PgPoolOptions, connect: PgConnectOptions) {
    const WEB_APP: &str = "kca_00000000000000000000000001";
    let stack = setup(pool, connect).await;
    let (ada, bob) = (user(&stack, &stack.a).await, user(&stack, &stack.a).await);
    let (id, first, second) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let kid = vec![7u8; 16];
    let mut envelope = b"KV\x02".to_vec();
    envelope.extend_from_slice(&kid);
    envelope.extend_from_slice(&[9u8; 28]);
    let mut admin = stack.tdb.admin().await;
    sqlx::query("INSERT INTO notify.push_device(id,tenant_id,user_id,platform,environment,app_id,locale,web_revision,web_key_version,web_origin,web_public_key,web_endpoint_digest,web_envelope,web_kid) VALUES($1,$2,$3,'web','production',$4,'de',$5,'v1','https://app.example.test',$6,$7,$8,$9)")
        .bind(id).bind(stack.a.id().as_uuid()).bind(ada).bind(WEB_APP).bind(first)
        .bind("BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU")
        .bind("a".repeat(43)).bind(&envelope).bind(&kid)
        .execute(&mut admin).await.unwrap();
    // The predicates alone isolate: RLS is off here.
    let mut tx = predicate_only_tx(&stack.db, &stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(reachable(&mut tx, ada, true).await.unwrap());
    assert!(!reachable(&mut tx, ada, false).await.unwrap());
    assert!(!reachable(&mut tx, bob, true).await.unwrap());
    assert!(
        targets(&mut tx, ada).await.unwrap().is_empty(),
        "no native device"
    );
    assert_eq!(
        device_locale(&mut tx, ada).await.unwrap().as_deref(),
        Some("de")
    );
    let sent_to = web_targets(&mut tx, ada).await.unwrap().remove(0);
    assert_eq!((sent_to.id, sent_to.web_revision), (id, first));
    tx.commit().await.unwrap();
    let mut other = predicate_only_tx(&stack.db, &stack.b, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(!reachable(&mut other, ada, true).await.unwrap());
    assert!(!prune_web(&mut other, ada, &sent_to).await.unwrap());
    other.commit().await.unwrap();
    // The browser signs up again while the send is out: the old answer deletes nothing.
    sqlx::query("UPDATE notify.push_device SET web_revision=$2 WHERE id=$1")
        .bind(id)
        .bind(second)
        .execute(&mut admin)
        .await
        .unwrap();
    let mut tx = stack
        .db
        .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    assert!(!prune_web(&mut tx, ada, &sent_to).await.unwrap());
    let current = web_targets(&mut tx, ada).await.unwrap().remove(0);
    assert_eq!(current.web_revision, second);
    assert!(!prune_web(&mut tx, bob, &current).await.unwrap());
    assert!(prune_web(&mut tx, ada, &current).await.unwrap());
    assert!(!reachable(&mut tx, ada, true).await.unwrap());
    tx.commit().await.unwrap();
}
