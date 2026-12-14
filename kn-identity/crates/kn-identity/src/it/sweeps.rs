//! Spec p1/09b → Ending access (R12, C12, C13, findings 1, 2 and 21), over a migrated database:
//! `identity_sweeps::it::*`. The handlers are called the way their consumers call them; the
//! tenant consumer and the `reloaded` trigger also run on NATS.

use std::sync::Arc;

use super::*;
use crate::sweeps::{self, Handled};

/// A signed-in user: the principal, the browser's session key, and the access token.
struct SignedIn {
    user: Principal,
    key: String,
    access: String,
}

async fn signed_in(s: &Stack, email: &str) -> SignedIn {
    let user = s.user_with_password(email, PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, _) = s.tokens(&mut jar, email).await;
    let key = s.session_key_of(user.user_id, &jar);
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    SignedIn { user, key, access }
}

/// A `kn.inval.principal.<userId>` event as core's outbox publishes it.
pub(crate) fn principal_event(tenant: Uuid, user: Uuid) -> (String, String, Vec<u8>) {
    let event = json!({
        "eventId": Uuid::now_v7(),
        "eventType": "kn.cache.invalidated",
        "tenantId": tenant,
        "correlationId": null,
        "userId": null,
        "timestamp": Timestamp::now().to_string(),
        "payload": { "cache": "principal", "key": user.to_string() },
    });
    (
        format!("kn.inval.principal.{user}"),
        tenant.to_string(),
        event.to_string().into_bytes(),
    )
}

/// A `kn.config.tenants.changed.<tenantId>` event.
fn tenant_event(tenant: Uuid) -> (String, String, Vec<u8>) {
    let event = json!({
        "eventId": Uuid::now_v7(),
        "eventType": "kn.config.changed",
        "tenantId": tenant,
        "correlationId": null,
        "userId": null,
        "timestamp": Timestamp::now().to_string(),
        "payload": {
            "collection": "tenants", "recordId": tenant, "change": "updated", "version": null,
            "changedFields": ["status"], "parents": {},
        },
    });
    (
        format!("kn.config.tenants.changed.{tenant}"),
        tenant.to_string(),
        event.to_string().into_bytes(),
    )
}

async fn on_principal(s: &Stack, user: Uuid) -> Handled {
    let (subject, header, payload) = principal_event(s.tenant, user);
    sweeps::on_principal_event(&s.h.state, &subject, Some(&header), None, &payload).await
}

async fn on_tenant(s: &Stack) -> Handled {
    let (subject, header, payload) = tenant_event(s.tenant);
    sweeps::on_tenant_event(&s.h.state, &subject, Some(&header), None, &payload, &()).await
}

fn listings(s: &Stack) -> usize {
    s.h.kv.calls().iter().filter(|(op, ..)| *op == "keys").count()
}

/// R12: the user left `ACTIVE`: every grant (`user-inactive`) and every session end.
#[sqlx::test(migrations = false)]
async fn inval_for_inactive_user_ends_everything(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = signed_in(&s, "ada@example.test").await;
    let mut phone = Jar::default();
    s.tokens(&mut phone, "ada@example.test").await;
    let phone_key = s.session_key_of(ada.user.user_id, &phone);
    s.h.core
        .change_principal(s.tenant, ada.user.user_id, |p| p.status = "INACTIVE".to_owned());
    assert_eq!(on_principal(&s, ada.user.user_id).await, Handled::Done);
    assert_eq!(s.live_grants(ada.user.user_id).await, 0);
    assert_eq!(
        s.revoke_reasons(ada.user.user_id).await,
        ["user-inactive", "user-inactive"]
    );
    assert!(!s.has_session(&ada.key).await && !s.has_session(&phone_key).await);
    assert_eq!(s.userinfo(&ada.access).await.status, 401);
    // A message for another tenant than its header says, or with no header, is dropped.
    let (subject, _, payload) = principal_event(s.tenant, ada.user.user_id);
    let other = Uuid::now_v7().to_string();
    assert_eq!(
        sweeps::on_principal_event(&s.h.state, &subject, Some(&other), None, &payload).await,
        Handled::Done
    );
    assert_eq!(
        sweeps::on_principal_event(&s.h.state, &subject, None, None, &payload).await,
        Handled::Done
    );
    // Core down: the event is redelivered.
    s.h.core.set_failing(true);
    assert_eq!(on_principal(&s, ada.user.user_id).await, Handled::Retry);
}

/// R12: an event for a user whose status did not change since the grants (a profile change)
/// ends nothing.
#[sqlx::test(migrations = false)]
async fn inval_for_unchanged_status_changes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = signed_in(&s, "ada@example.test").await;
    assert_eq!(on_principal(&s, ada.user.user_id).await, Handled::Done);
    assert_eq!(s.live_grants(ada.user.user_id).await, 1);
    assert!(s.has_session(&ada.key).await);
    assert_eq!(s.userinfo(&ada.access).await.status, 200);
}

/// R12, C12: a deactivation undone before the event is handled still ends what was created
/// before it; what is created after the reactivation lives.
#[sqlx::test(migrations = false)]
async fn reactivated_before_the_event_still_ends_older_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = signed_in(&s, "ada@example.test").await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    s.h.core
        .change_principal(s.tenant, ada.user.user_id, |p| p.status = "INACTIVE".to_owned());
    s.h.core
        .change_principal(s.tenant, ada.user.user_id, |p| p.status = "ACTIVE".to_owned());
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(on_principal(&s, ada.user.user_id).await, Handled::Done);
    assert_eq!(s.live_grants(ada.user.user_id).await, 0);
    assert!(!s.has_session(&ada.key).await);
    let mut fresh = Jar::default();
    let (tokens, _) = s.tokens(&mut fresh, "ada@example.test").await;
    assert_eq!(on_principal(&s, ada.user.user_id).await, Handled::Done);
    assert_eq!(
        s.live_grants(ada.user.user_id).await,
        1,
        "created after the change: lives"
    );
    assert_eq!(s.userinfo(tokens["access_token"].as_str().unwrap()).await.status, 200);
}

/// Missed events: the gap sweep finds a deactivation whose event was lost and leaves the others.
#[sqlx::test(migrations = false)]
async fn gap_sweep_catches_a_missed_deactivation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = signed_in(&s, "ada@example.test").await;
    let bob = signed_in(&s, "bob@example.test").await;
    s.h.core
        .change_principal(s.tenant, ada.user.user_id, |p| p.status = "INACTIVE".to_owned());
    let ended = sweeps::gap_sweep(&s.h.state).await;
    assert_eq!((ended.grants, ended.sessions, ended.failed), (1, 1, 0));
    assert_eq!(s.live_grants(ada.user.user_id).await, 0);
    assert!(!s.has_session(&ada.key).await);
    assert_eq!(s.live_grants(bob.user.user_id).await, 1);
    assert!(s.has_session(&bob.key).await);
    let again = sweeps::gap_sweep(&s.h.state).await;
    assert_eq!((again.grants, again.sessions, again.failed), (0, 0, 0), "idempotent");
}

/// C13: a tenant that left `ACTIVE` loses every grant (`tenant-inactive`) and session; a second
/// run changes nothing.
#[sqlx::test(migrations = false)]
async fn tenant_sweep_is_idempotent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = signed_in(&s, "ada@example.test").await;
    let bob = signed_in(&s, "bob@example.test").await;
    s.h.core.set_status(s.tenant, "SUSPENDED");
    assert_eq!(on_tenant(&s).await, Handled::Done);
    for user in [&ada, &bob] {
        assert_eq!(s.live_grants(user.user.user_id).await, 0);
        assert_eq!(s.revoke_reasons(user.user.user_id).await, ["tenant-inactive"]);
        assert!(!s.has_session(&user.key).await);
    }
    let revoked_at = |user: Uuid| {
        let s = &s;
        async move {
            let mut admin = s.tdb.admin().await;
            sqlx::query_scalar::<_, String>(
                "SELECT revoked_at::text FROM identity.grant WHERE user_id = $1 ORDER BY id",
            )
            .bind(user)
            .fetch_all(&mut admin)
            .await
            .unwrap()
        }
    };
    let first = revoked_at(ada.user.user_id).await;
    assert_eq!(on_tenant(&s).await, Handled::Done);
    assert_eq!(
        revoked_at(ada.user.user_id).await,
        first,
        "nothing changes the second time"
    );
}

/// Kn-dev spec p6/03 C5: the stack's tenant is a sandbox; its parent's suspension alone (core's
/// derived change names the sandbox) ends the sandbox's grants and sessions, with no write to the
/// sandbox's own status.
#[sqlx::test(migrations = false)]
async fn a_parent_suspension_ends_the_sandbox_sessions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let parent = s.h.core.add_tenant("parent");
    s.h.core.set_parent(s.tenant, parent);
    let ada = signed_in(&s, "ada@example.test").await;
    // The parent is ACTIVE: the sandbox's derived change ends nothing new.
    assert_eq!(on_tenant(&s).await, Handled::Done);
    assert_eq!(s.live_grants(ada.user.user_id).await, 1);
    assert!(s.has_session(&ada.key).await);

    s.h.core.set_status(parent, "SUSPENDED");
    assert_eq!(on_tenant(&s).await, Handled::Done);
    assert_eq!(s.live_grants(ada.user.user_id).await, 0);
    assert_eq!(s.revoke_reasons(ada.user.user_id).await, ["tenant-inactive"]);
    assert!(!s.has_session(&ada.key).await);
}

/// C13: a `reloaded` delivery of `kn.config.tenants.>` runs the tenant part of the sweep, here
/// through the tenant-sweep task on NATS.
#[sqlx::test(migrations = false)]
async fn reloaded_applies_the_tenant_rule(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (_server, nats) = nats().await;
    kn_nats::streams::provision(&nats, &kn_nats::streams::CORE_STREAMS, kn_nats::StreamDecl::defaults)
        .await
        .unwrap();
    let ada = signed_in(&s, "ada@example.test").await;
    let reloaded = Arc::new(tokio::sync::Notify::new());
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = {
        let (state, jetstream, reloaded, cancel) = (
            s.h.state.clone(),
            nats.jetstream().clone(),
            reloaded.clone(),
            cancel.clone(),
        );
        tokio::spawn(async move { sweeps::run_tenant_sweep(&state, &jetstream, reloaded, cancel).await })
    };
    s.h.core.set_status(s.tenant, "SUSPENDED");
    let dispatcher = crate::wiring::dispatcher(
        &s.h.state.settings,
        &s.h.state.tenants,
        reloaded,
        &s.h.state.hasher,
        &s.h.state.core_keys,
        &s.h.state.job_calls,
    );
    dispatcher.deliver(kn_nats::testing::reloaded_delivery()).await.unwrap();
    assert!(
        !s.h.state.tenants.by_id(s.tenant).unwrap().is_routable(),
        "the registry reloaded first"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.live_grants(ada.user.user_id).await != 0 {
        assert!(Instant::now() < deadline, "reloaded did not run the tenant part");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!s.has_session(&ada.key).await);
    cancel.cancel();
    task.await.unwrap().unwrap();
}

/// C13: a tenant suspended and reactivated before the event is handled still loses what was
/// created before the reactivation. The event goes through `kn-identity-tenant-sweep` on NATS.
#[sqlx::test(migrations = false)]
async fn tenant_reactivated_before_the_event_still_loses_older_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (_server, nats) = nats().await;
    kn_nats::streams::provision(&nats, &kn_nats::streams::CORE_STREAMS, kn_nats::StreamDecl::defaults)
        .await
        .unwrap();
    let ada = signed_in(&s, "ada@example.test").await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = {
        let (state, jetstream, cancel) = (s.h.state.clone(), nats.jetstream().clone(), cancel.clone());
        let reloaded = Arc::new(tokio::sync::Notify::new());
        tokio::spawn(async move { sweeps::run_tenant_sweep(&state, &jetstream, reloaded, cancel).await })
    };
    let consumer_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let stream = nats.jetstream().get_stream("KN_CONFIG").await.unwrap();
        if stream.consumer_info(sweeps::TENANT_CONSUMER).await.is_ok() {
            break;
        }
        assert!(Instant::now() < consumer_deadline, "no consumer");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(5)).await;
    s.h.core.set_status(s.tenant, "SUSPENDED");
    s.h.core.set_status(s.tenant, "ACTIVE");
    let (subject, header, payload) = tenant_event(s.tenant);
    let mut headers = async_nats::HeaderMap::new();
    headers.insert(kn_nats::headers::TENANT_ID, header.as_str());
    nats.jetstream()
        .publish_with_headers(subject, headers, payload.into())
        .await
        .unwrap()
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.live_grants(ada.user.user_id).await != 0 {
        assert!(
            Instant::now() < deadline,
            "the tenant event did not end the older grant"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!s.has_session(&ada.key).await);
    assert_eq!(s.revoke_reasons(ada.user.user_id).await, ["tenant-inactive"]);
    cancel.cancel();
    task.await.unwrap().unwrap();
}

/// Finding 1: the tenant sweep takes each user's lock, as a redemption does: while a user's lock
/// is held, that user's grants stay and the sweep waits.
#[sqlx::test(migrations = false)]
async fn tenant_sweep_goes_user_by_user_under_the_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = signed_in(&s, "ada@example.test").await;
    let bob = signed_in(&s, "bob@example.test").await;
    s.h.core.set_status(s.tenant, "SUSPENDED");
    let mut barrier =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sql::lock_user(&mut barrier, ada.user.user_id).await.unwrap();
    let (handled, ()) = tokio::join!(on_tenant(&s), async {
        s.wait_for_lock_waiters(1).await;
        assert_eq!(
            s.live_grants(ada.user.user_id).await,
            1,
            "ada's lock is held: hers stay"
        );
        assert!(s.has_session(&ada.key).await);
        barrier.commit().await.unwrap();
    });
    assert_eq!(handled, Handled::Done);
    assert_eq!(s.live_grants(ada.user.user_id).await, 0);
    assert_eq!(s.live_grants(bob.user.user_id).await, 0);
    assert!(!s.has_session(&ada.key).await && !s.has_session(&bob.key).await);
}

/// Finding 21: the `ACTIVE` branch skips the session listing when the status change is older
/// than the platform session max-age (no live session can predate it); a recent change lists
/// and ends only the older sessions.
#[sqlx::test(migrations = false)]
async fn active_branch_skips_the_listing_for_an_old_change(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = signed_in(&s, "ada@example.test").await;
    let mut principal = ada.user.clone();
    principal.status_changed_at = Timestamp::now() - jiff::SignedDuration::from_hours(9);
    s.h.core.put_principal(principal.clone());
    let before = listings(&s);
    assert_eq!(on_principal(&s, ada.user.user_id).await, Handled::Done);
    assert_eq!(listings(&s), before, "a change older than 8 h: no listing");
    assert!(s.has_session(&ada.key).await);

    principal.status_changed_at = Timestamp::now() - jiff::SignedDuration::from_hours(1);
    s.h.core.put_principal(principal.clone());
    assert_eq!(on_principal(&s, ada.user.user_id).await, Handled::Done);
    assert_eq!(listings(&s), before + 1, "a recent change lists");
    assert!(s.has_session(&ada.key).await, "the session is newer than the change");
    assert_eq!(s.live_grants(ada.user.user_id).await, 1);

    tokio::time::sleep(Duration::from_millis(5)).await;
    s.h.core.change_principal(s.tenant, ada.user.user_id, |_| {});
    assert_eq!(on_principal(&s, ada.user.user_id).await, Handled::Done);
    assert!(!s.has_session(&ada.key).await, "older than the change: ended");
    assert_eq!(s.live_grants(ada.user.user_id).await, 0);
}

/// Review finding 1: a user whose rule fails inside the gap sweep is logged, counted and left
/// for the next run; the sweep goes on with the others.
#[sqlx::test(migrations = false)]
async fn one_failing_user_does_not_stop_the_gap_sweep(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = signed_in(&s, "ada@example.test").await;
    let bob = signed_in(&s, "bob@example.test").await;
    for user in [&ada, &bob] {
        s.h.core
            .change_principal(s.tenant, user.user.user_id, |p| p.status = "INACTIVE".to_owned());
    }
    s.h.core.fail_principal(ada.user.user_id);
    let swept = sweeps::gap_sweep(&s.h.state).await;
    assert_eq!((swept.grants, swept.sessions, swept.failed), (1, 1, 1));
    assert_eq!(s.live_grants(ada.user.user_id).await, 1, "left for the next run");
    assert!(s.has_session(&ada.key).await);
    assert_eq!(s.live_grants(bob.user.user_id).await, 0);
    assert!(!s.has_session(&bob.key).await);
}

/// Review finding 1: the invalidation consumer runs beside the gap sweep. With the sweep held on
/// one user's lock and another user failing, an event is still handled, and the run goes on
/// after the sweep finishes with a failure.
#[sqlx::test(migrations = false)]
async fn consumer_runs_beside_a_stuck_or_failing_sweep(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (_server, nats) = nats().await;
    kn_nats::streams::provision(&nats, &kn_nats::streams::CORE_STREAMS, kn_nats::StreamDecl::defaults)
        .await
        .unwrap();
    let ada = signed_in(&s, "ada@example.test").await;
    let bob = signed_in(&s, "bob@example.test").await;
    let carol = signed_in(&s, "carol@example.test").await;
    s.h.core.fail_principal(ada.user.user_id);
    s.h.core
        .change_principal(s.tenant, ada.user.user_id, |p| p.status = "INACTIVE".to_owned());
    s.h.core
        .change_principal(s.tenant, bob.user.user_id, |p| p.status = "INACTIVE".to_owned());
    // The sweep reaches bob and waits on his lock.
    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, bob.user.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = {
        let (state, jetstream, cancel) = (s.h.state.clone(), nats.jetstream().clone(), cancel.clone());
        tokio::spawn(async move { crate::claim::run_revocations(&state, &jetstream, cancel).await })
    };
    s.wait_for_lock_waiters(1).await;
    let stream = nats.jetstream().get_stream(crate::claim::INVAL_STREAM).await.unwrap();
    assert!(
        stream.consumer_info(crate::claim::INVAL_CONSUMER).await.is_ok(),
        "the consumer exists before the sweep ends"
    );
    // Carol leaves ACTIVE now: only her event can end her grant while the sweep is stuck.
    s.h.core
        .change_principal(s.tenant, carol.user.user_id, |p| p.status = "INACTIVE".to_owned());
    let (subject, tenant, payload) = principal_event(s.tenant, carol.user.user_id);
    let mut headers = async_nats::HeaderMap::new();
    headers.insert(kn_nats::headers::TENANT_ID, tenant.as_str());
    nats.jetstream()
        .publish_with_headers(subject, headers, payload.into())
        .await
        .unwrap()
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.live_grants(carol.user.user_id).await != 0 {
        assert!(Instant::now() < deadline, "the event waited on the sweep");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(s.live_grants(bob.user.user_id).await, 1, "the sweep is still stuck");
    sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.live_grants(bob.user.user_id).await != 0 {
        assert!(Instant::now() < deadline, "the sweep did not finish");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        s.live_grants(ada.user.user_id).await,
        1,
        "ada failed: left for the next run"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!task.is_finished(), "a failed user never ends the run");
    cancel.cancel();
    task.await.unwrap().unwrap();
}

/// Review finding 8: the tenant rule reports progress before its listing and before each user,
/// so a large tenant's event never outlives the consumer's `ack_wait`.
#[sqlx::test(migrations = false)]
async fn tenant_rule_reports_progress_per_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    struct Counted(std::sync::atomic::AtomicUsize);
    impl sweeps::Progress for Counted {
        fn progress(&self) -> futures::future::BoxFuture<'_, ()> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(std::future::ready(()))
        }
    }
    let s = stack(pool, connect).await;
    signed_in(&s, "ada@example.test").await;
    signed_in(&s, "bob@example.test").await;
    let counted = Counted(std::sync::atomic::AtomicUsize::new(0));
    let swept = sweeps::tenant_rule(&s.h.state, s.tenant, None, &counted).await.unwrap();
    assert_eq!((swept.grants, swept.failed), (2, 0));
    assert_eq!(
        counted.0.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "the listing, then each of two users"
    );
}

#[sqlx::test(migrations = false)]
async fn principal_reads_follow_the_setting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    for email in ["one@example.test", "two@example.test", "three@example.test"] {
        signed_in(&s, email).await;
    }
    for limit in [2, 1] {
        s.h.layers.update_platform(|layers| {
            layers.values.retain(|value| value.key != crate::settings::SWEEP_READS);
            layers.values.push(kn_settings::PlatformValue {
                scope: kn_settings::Scope::Platform,
                tier_id: None,
                key: crate::settings::SWEEP_READS.to_owned(),
                value: json!(limit),
            });
        });
        s.h.state
            .settings
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
        s.h.core.track_principal_reads(40);
        assert_eq!(sweeps::gap_sweep(&s.h.state).await.failed, 0);
        assert_eq!(s.h.core.peak_principal_reads(), limit);
    }
}

#[tokio::test]
async fn failed_event_is_redelivered_after_the_setting() {
    use async_nats::jetstream::consumer::{AckPolicy, pull};
    use futures::StreamExt as _;
    let (_server, nats) = nats().await;
    kn_nats::streams::provision(&nats, &kn_nats::streams::CORE_STREAMS, kn_nats::StreamDecl::defaults)
        .await
        .unwrap();
    let stream = nats
        .jetstream()
        .get_stream(kn_nats::streams::KN_INVAL.name)
        .await
        .unwrap();
    let consumer = stream
        .create_consumer(pull::Config {
            ack_policy: AckPolicy::Explicit,
            filter_subject: "kn.inval.principal.>".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    let mut messages = consumer.messages().await.unwrap();
    nats.jetstream()
        .publish("kn.inval.principal.test", "test".into())
        .await
        .unwrap()
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), messages.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let values = crate::settings::tests::values_with(&[(crate::settings::SWEEP_RETRY, json!(400))]);
    sweeps::settle(&first, Handled::Retry, values.sweep_retry())
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), messages.next())
            .await
            .is_err()
    );
    let retry = tokio::time::timeout(Duration::from_secs(5), messages.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(retry.info().unwrap().delivered, 2);
    sweeps::settle(&retry, Handled::Done, values.sweep_retry())
        .await
        .unwrap();
}

/// A `kn.inval.org-node.<nodeId>` event as core's outbox publishes it (kn-dev spec p9/02 R30).
fn node_event(tenant: Uuid, node: Uuid) -> (String, String, Vec<u8>) {
    let event = json!({
        "eventId": Uuid::now_v7(),
        "eventType": "kn.cache.invalidated",
        "tenantId": tenant,
        "correlationId": null,
        "userId": null,
        "timestamp": Timestamp::now().to_string(),
        "payload": { "cache": "org-node", "key": node.to_string() },
    });
    (
        format!("kn.inval.org-node.{node}"),
        tenant.to_string(),
        event.to_string().into_bytes(),
    )
}

async fn on_node(s: &Stack, node: Uuid) -> Handled {
    let (subject, header, payload) = node_event(s.tenant, node);
    sweeps::on_node_event(&s.h.state, &subject, Some(&header), None, &payload).await
}

/// A signed-in user switched to a new assignment at `node`.
async fn at_node(s: &Stack, email: &str, node: Uuid) -> (Principal, Uuid) {
    let user = s.user_with_password(email, PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), email).await;
    let team = s.h.core.add_assignment(s.tenant, user.user_id, node, "Sales", &[]);
    let switched = crate::it::switch::switch(s, &mut refresh, &team.to_string()).await;
    assert_eq!(switched.status, 200, "{}", switched.body);
    (user, team)
}

/// Kn-dev spec p9/02 R29, R34: the user rule reads cutoffs, not statuses: a grant bound at or
/// before its assignment's cutoff ends even after a resume (`assignment-suspended`), a grant of a
/// removed assignment ends (`assignment-removed`), a grant bound after an old cutoff stays.
#[sqlx::test(migrations = false)]
async fn the_user_rule_reads_the_cutoff(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let root = |user: Uuid| crate::testing::root_assignment(s.tenant, user);
    let ada = signed_in(&s, "ada@example.test").await.user;
    s.h.core.suspend_assignment(root(ada.user_id), Timestamp::now());
    s.h.core.resume_assignment(root(ada.user_id));
    assert_eq!(on_principal(&s, ada.user_id).await, Handled::Done);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["assignment-suspended"]);

    let bob = signed_in(&s, "bob@example.test").await.user;
    s.h.core.remove_assignment(root(bob.user_id));
    assert_eq!(on_principal(&s, bob.user_id).await, Handled::Done);
    assert_eq!(s.revoke_reasons(bob.user_id).await, ["assignment-removed"]);

    let cy = s.user_with_password("cy@example.test", PASSWORD).await;
    s.h.core.change_assignment(root(cy.user_id), |a| {
        a.cutoff = Some(Timestamp::now() - jiff::SignedDuration::from_hours(1));
    });
    s.tokens(&mut Jar::default(), "cy@example.test").await;
    assert_eq!(on_principal(&s, cy.user_id).await, Handled::Done);
    assert_eq!(s.live_grants(cy.user_id).await, 1, "bound after the cutoff");
}

/// Kn-dev spec p9/02 R29, R30: the gap sweep runs the assignment rules for users whose events it
/// missed, a node's cutoff included.
#[sqlx::test(migrations = false)]
async fn the_gap_sweep_runs_the_assignment_rules(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = signed_in(&s, "ada@example.test").await.user;
    let bob = signed_in(&s, "bob@example.test").await.user;
    let node = s.h.core.add_node("Sales", None);
    let (cy, _) = at_node(&s, "cy@example.test", node).await;
    s.h.core
        .suspend_assignment(crate::testing::root_assignment(s.tenant, ada.user_id), Timestamp::now());
    s.h.core.suspend_node(node, true, Timestamp::now());
    let swept = sweeps::gap_sweep(&s.h.state).await;
    assert_eq!(swept.failed, 0);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["assignment-suspended"]);
    assert_eq!(s.revoke_reasons(cy.user_id).await, ["node-suspended"]);
    assert_eq!(s.live_grants(bob.user_id).await, 1);
}

/// Kn-dev spec p9/02 R30: the node rule ends the grants bound in the suspended node's subtree,
/// user by user, and nothing elsewhere.
#[sqlx::test(migrations = false)]
async fn node_rule_ends_the_subtree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let region = s.h.core.add_node("Region", None);
    let team = s.h.core.add_node("Team", Some(region));
    let other = s.h.core.add_node("Other", None);
    let (ada, _) = at_node(&s, "ada@example.test", team).await;
    let (bob, _) = at_node(&s, "bob@example.test", region).await;
    let (cy, _) = at_node(&s, "cy@example.test", other).await;
    let dee = signed_in(&s, "dee@example.test").await.user;
    s.h.core.suspend_node(region, true, Timestamp::now());
    assert_eq!(on_node(&s, region).await, Handled::Done);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["node-suspended"]);
    assert_eq!(s.revoke_reasons(bob.user_id).await, ["node-suspended"]);
    assert_eq!(s.live_grants(cy.user_id).await, 1);
    assert_eq!(s.live_grants(dee.user_id).await, 1);
    assert_eq!(on_node(&s, region).await, Handled::Done, "idempotent");
}

/// Kn-dev spec p9/02 R30, R34: a node resumed before the rule runs still ends what was bound at
/// or before its cutoff.
#[sqlx::test(migrations = false)]
async fn a_resume_before_the_node_rule_still_revokes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let node = s.h.core.add_node("Sales", None);
    let (ada, _) = at_node(&s, "ada@example.test", node).await;
    s.h.core.suspend_node(node, true, Timestamp::now());
    s.h.core.suspend_node(node, false, Timestamp::now());
    assert_eq!(on_node(&s, node).await, Handled::Done);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["node-suspended"]);
}

/// The rows of `user` left in each table the anonymized erasure covers (kn-dev spec p9/12 R50).
async fn credential_rows(s: &Stack, user: Uuid) -> BTreeMap<&'static str, i64> {
    let mut admin = s.tdb.admin().await;
    let mut rows = BTreeMap::new();
    // One static statement per table: no SQL is built at run time.
    let statements: [(&str, &str); 9] = [
        (
            "password_credential",
            "SELECT count(*) FROM identity.password_credential WHERE tenant_id = $1 AND user_id = $2",
        ),
        (
            "password_history",
            "SELECT count(*) FROM identity.password_history WHERE tenant_id = $1 AND user_id = $2",
        ),
        (
            "credential_security",
            "SELECT count(*) FROM identity.credential_security WHERE tenant_id = $1 AND user_id = $2",
        ),
        (
            "mfa_factor",
            "SELECT count(*) FROM identity.mfa_factor WHERE tenant_id = $1 AND user_id = $2",
        ),
        (
            "federated_identity",
            "SELECT count(*) FROM identity.federated_identity WHERE tenant_id = $1 AND user_id = $2",
        ),
        (
            "app_consent",
            "SELECT count(*) FROM identity.app_consent WHERE tenant_id = $1 AND user_id = $2",
        ),
        (
            "claim_link",
            "SELECT count(*) FROM identity.claim_link WHERE tenant_id = $1 AND user_id = $2",
        ),
        (
            "delivery_intent",
            "SELECT count(*) FROM identity.delivery_intent WHERE tenant_id = $1 AND user_id = $2",
        ),
        (
            "delivery_work",
            "SELECT count(*) FROM identity.delivery_work WHERE tenant_id = $1 AND user_id = $2",
        ),
    ];
    for (table, statement) in statements {
        let count: i64 = sqlx::query_scalar(statement)
            .bind(s.tenant)
            .bind(user)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        rows.insert(table, count);
    }
    let codes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.mfa_recovery_code c JOIN identity.mfa_factor f \
         ON f.tenant_id = c.tenant_id AND f.id = c.factor_id WHERE f.tenant_id = $1 AND f.user_id = $2",
    )
    .bind(s.tenant)
    .bind(user)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    rows.insert("mfa_recovery_code", codes);
    rows
}

/// Kn-dev spec p9/12 R50: core anonymized a user. The user rule revokes every grant
/// (`user-anonymized`, with a marker for each live access token), ends the sessions, and in the
/// same transaction deletes the password and its history, the MFA factor and its recovery codes,
/// the federated identity, the app consent, the open invitation (its link, intent and work) and
/// the credential epoch. A second run changes nothing.
#[sqlx::test(migrations = false)]
async fn anonymized_user_loses_every_credential(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_events::invitations::{Initiator, Origin};
    let s = stack(pool, connect).await;
    let caller = crate::it::delivery::fixture_command_manager(&s).await;
    s.h.core.automatic_policy_value(true);
    let ada = s.user("ada@example.test").await;
    let user = ada.user_id;
    // An open invitation: the work, its committed intent and the first-password link.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let trigger = crate::it::delivery::core_creation_trigger_fixture(
        &s,
        user,
        Origin::RuntimeUser,
        Initiator::Oidc {
            tenant_id: s.tenant,
            user_id: caller.user_id,
        },
        deadline,
    )
    .await;
    assert_eq!(
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &kn_nats::EventContext::default())
            .await
            .unwrap(),
        crate::delivery::store::Decision::IntentCommitted
    );
    assert_eq!(s.open_links(user).await, 1);
    // A password, signed in on the web (a grant and a session) and on a device.
    let values = s.h.state.settings.platform();
    let hash =
        s.h.state
            .hasher
            .hash(Secret::new(PASSWORD.to_owned()), values.argon2(), values.hash_queue())
            .await
            .unwrap()
            .unwrap();
    s.store_hash(user, &hash).await;
    let mut jar = Jar::default();
    let (tokens, _) = s.tokens(&mut jar, "ada@example.test").await;
    let key = s.session_key_of(user, &jar);
    s.seed_native(&ada, &crate::oidc::dpop::testing::DeviceKey::new(), Some("watch"))
        .await;
    // An earlier password, an MFA factor with recovery codes, a federated identity and a consent.
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "INSERT INTO identity.password_history (id, tenant_id, user_id, password_hash, replaced_at) \
         VALUES ($1, $2, $3, 'old-hash', now())",
    )
    .bind(Uuid::now_v7())
    .bind(s.tenant)
    .bind(user)
    .execute(&mut admin)
    .await
    .unwrap();
    let factor = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO identity.mfa_factor (id, tenant_id, user_id, kind, seed_sealed, key_id, last_step) \
         VALUES ($1, $2, $3, 'totp', $4, '0000abcd', 0)",
    )
    .bind(factor)
    .bind(s.tenant)
    .bind(user)
    .bind(vec![7_u8; 60])
    .execute(&mut admin)
    .await
    .unwrap();
    for n in 0_u8..2 {
        sqlx::query(
            "INSERT INTO identity.mfa_recovery_code (id, tenant_id, factor_id, code_hash) VALUES ($1, $2, $3, $4)",
        )
        .bind(Uuid::now_v7())
        .bind(s.tenant)
        .bind(factor)
        .bind(vec![n; 32])
        .execute(&mut admin)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO identity.federated_identity \
         (id, tenant_id, user_id, provider, issuer, subject, linked_via, email_at_link) \
         VALUES ($1, $2, $3, 'idp', 'https://idp.example.test', 'subject-1', 'verified-email', 'ada@example.test')",
    )
    .bind(Uuid::now_v7())
    .bind(s.tenant)
    .bind(user)
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO identity.app_consent (id, tenant_id, user_id, client_id, scopes, updated_at) \
         VALUES ($1, $2, $3, 'third-party', ARRAY['openid'], now())",
    )
    .bind(Uuid::now_v7())
    .bind(s.tenant)
    .bind(user)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let before = credential_rows(&s, user).await;
    for (table, count) in &before {
        assert!(*count > 0, "{table}: the fixture holds a row");
    }
    assert_eq!(s.live_grants(user).await, 2);
    let markers = s.marker_subjects().await.len();

    s.h.core.change_principal(s.tenant, user, |p| {
        p.status = sweeps::ANONYMIZED.to_owned();
        p.email = None;
    });
    assert_eq!(on_principal(&s, user).await, Handled::Done);
    for (table, count) in credential_rows(&s, user).await {
        assert_eq!(count, 0, "{table}");
    }
    assert_eq!(s.live_grants(user).await, 0);
    assert_eq!(s.revoke_reasons(user).await, ["user-anonymized", "user-anonymized"]);
    assert!(
        s.marker_subjects().await.len() > markers,
        "a revocation marker for the edge"
    );
    assert!(!s.has_session(&key).await);
    assert_eq!(s.userinfo(tokens["access_token"].as_str().unwrap()).await.status, 401);

    // The gap sweep and a redelivery find nothing left.
    assert_eq!(on_principal(&s, user).await, Handled::Done);
    assert_eq!(s.revoke_reasons(user).await, ["user-anonymized", "user-anonymized"]);
}
