//! P2/17 durable credential fencing over the actual migrated PostgreSQL database.
use super::*;
use crate::delivery::store as delivery;

mod faults;

#[sqlx::test(migrations = false)]
async fn credential_epoch_is_once_per_committed_transaction_and_rolls_back(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let user = s.user("epoch@example.test").await;
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), 1);
    assert_eq!(delivery::advance_credential(&mut tx, &lock).await.unwrap(), 2);
    assert_eq!(delivery::advance_credential(&mut tx, &lock).await.unwrap(), 2);
    tx.commit().await.unwrap();

    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert_eq!(delivery::advance_credential(&mut tx, &lock).await.unwrap(), 3);
    tx.rollback().await.unwrap();

    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), 2);
    assert_eq!(delivery::advance_credential(&mut tx, &lock).await.unwrap(), 3);
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn credential_epoch_rejects_cross_transaction_lock_and_missing_existing_history(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let user = s.user_with_password("existing-epoch@example.test", PASSWORD).await;
    // Deliberately corrupt only the security history to exercise fail-closed recovery;
    // the existing credential is real and remains present.
    let mut admin = s.tdb.admin().await;
    sqlx::query("DELETE FROM identity.credential_security WHERE tenant_id=$1 AND user_id=$2")
        .bind(s.tenant)
        .bind(user.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert_eq!(
        delivery::credential_epoch(&mut tx, &lock).await.unwrap_err(),
        delivery::Error::Invalid
    );
    tx.rollback().await.unwrap();
    let mut other =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert_eq!(
        delivery::credential_epoch(&mut other, &lock).await.unwrap_err(),
        delivery::Error::Database
    );
    other.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn credential_writers_advance_but_failed_compare_does_not(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let user = s.user("writers-epoch@example.test").await;
    let scope = crate::store::scope(s.tenant_id());
    let first = Secret::new("synthetic-first-phc".to_owned());
    let next = Secret::new("synthetic-next-phc".to_owned());
    let wrong = Secret::new("synthetic-stale-phc".to_owned());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(
        sql::insert_credential(&mut tx, user.user_id, &first, sql::Standing::Chosen)
            .await
            .unwrap()
    );
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), 2);
    tx.commit().await.unwrap();

    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let row = sql::credential_for_update(&mut tx, &lock).await.unwrap().unwrap();
    assert!(
        !sql::change_password(&mut tx, &lock, row.id, &wrong, &next, 3, None)
            .await
            .unwrap()
    );
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), 2);
    assert!(
        sql::change_password(&mut tx, &lock, row.id, &first, &next, 3, None)
            .await
            .unwrap()
    );
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), 3);
    tx.commit().await.unwrap();

    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(sql::delete_credential(&mut tx, user.user_id).await.unwrap());
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), 4);
    // Delete/re-establish in this same physical transaction is one externally visible
    // credential mutation. Rolled-back substeps cannot reserve an epoch outside SQL.
    assert!(
        sql::insert_credential(&mut tx, user.user_id, &next, sql::Standing::Chosen)
            .await
            .unwrap()
    );
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), 4);
    tx.commit().await.unwrap();
}

/// Confirmed remote acceptance is evidence even after local capability cancellation/expiry.
/// It must not reopen the capability, forget ambiguity or choose a different logical message.
#[sqlx::test(migrations = false)]
async fn late_notify_acceptance_survives_canceled_and_expired_capability(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use crate::core_client::security::Generation;
    use crate::delivery::crypto::{FrozenRequest, Identity, Key, Purpose};
    let s = stack(pool, connect).await;
    let user = s.user("late-acceptance@example.test").await;
    let scope = crate::store::scope(s.tenant_id());
    let encoded =
        core_identity_data::security::generation(Uuid::now_v7(), s.tenant, user.user_id, 1, 1, Uuid::nil(), 0, 1)
            .unwrap();
    let generation = Generation::parse(&encoded, s.tenant, user.user_id).unwrap();
    let key = Key::derive(&Secret::new([9; 32])).unwrap();
    for expired in [false, true] {
        let id = Uuid::now_v7();
        let link = Uuid::now_v7();
        let token = crate::claim::new_token();
        let identity = Identity::new(s.tenant, id, user.user_id, Some(link), Purpose::FirstPassword).unwrap();
        let frozen = FrozenRequest::freeze(
            identity,
            "late-acceptance@example.test",
            BTreeMap::from([
                ("actionUrl", "https://synthetic.example/claim#synthetic"),
                ("expiresAt", "2026-11-04T00:00:00Z"),
            ]),
            None,
            65536,
        )
        .unwrap();
        let envelope = key.seal(identity, &frozen).unwrap();
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
        let epoch = delivery::credential_epoch(&mut tx, &lock).await.unwrap();
        let now = sql::fresh_now(&mut tx).await.unwrap();
        delivery::insert_link(
            &mut tx,
            &lock,
            delivery::NewLink {
                id: link,
                row: sql::NewLink {
                    user_id: user.user_id,
                    token_hash: &token.hash,
                    login: user.login(),
                    expires_at: now + Duration::from_secs(3600),
                    created_by_tenant_id: None,
                    created_by_user_id: None,
                    minted_by_platform_admin: false,
                },
                purpose: Purpose::FirstPassword,
                generation: &generation,
                credential_epoch: epoch,
                resume: None,
                headless: None,
                activates: false,
            },
        )
        .await
        .unwrap();
        delivery::insert_intent(
            &mut tx,
            &lock,
            delivery::NewIntent {
                identity,
                work: None,
                generation: &generation,
                credential_epoch: epoch,
                protected: false,
                envelope: &envelope,
                expires_at: Some(now + Duration::from_secs(3600)),
                org_node: None,
            },
        )
        .await
        .unwrap();
        assert!(
            delivery::dispatching(&mut tx, &lock, id, Duration::from_secs(5))
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
        delivery::cancel(&mut tx, &lock, id, expired).await.unwrap();
        tx.commit().await.unwrap();
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
        let message = Uuid::now_v7();
        delivery::accepted(&mut tx, &lock, id, message).await.unwrap();
        delivery::accepted(&mut tx, &lock, id, message).await.unwrap();
        assert_eq!(
            delivery::accepted(&mut tx, &lock, id, Uuid::now_v7())
                .await
                .unwrap_err(),
            delivery::Error::Integrity
        );
        tx.commit().await.unwrap();
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
        let row = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
        assert_eq!(
            row.state,
            if expired {
                delivery::State::Expired
            } else {
                delivery::State::Canceled
            }
        );
        assert_eq!(row.message, Some(message));
        assert!(!row.acceptance_unknown);
        assert!(row.envelope.is_none());
        tx.rollback().await.unwrap();
    }
}

#[sqlx::test(migrations = false)]
async fn final_fence_deadline_poison_rolls_back_and_pool_one_next_borrower_is_clean(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let user = s.user("deadline-fence@example.test").await;
    let scope = crate::store::scope(s.tenant_id());
    let mut database = s.tdb.database();
    database.pool_max = 1;
    let db = kn_db::Db::connect(
        &database,
        DbOptions {
            min_idle: 0,
            ..DbOptions::default()
        },
    )
    .unwrap();
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let lock = crate::delivery::fence::lock(&mut tx, user.user_id, deadline)
        .await
        .unwrap();
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), 1);
    tokio::time::sleep_until(deadline + Duration::from_millis(1)).await;
    assert!(delivery::advance_credential(&mut tx, &lock).await.is_err());
    assert!(tx.commit().await.is_err());
    let mut next = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity.credential_security WHERE tenant_id=$1 AND user_id=$2")
            .bind(s.tenant)
            .bind(user.user_id)
            .fetch_one(next.conn())
            .await
            .unwrap();
    assert_eq!(count, 0, "expired transaction left no credential epoch row");
    let next_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let lock = crate::delivery::fence::lock(&mut next, user.user_id, next_deadline)
        .await
        .unwrap();
    assert_eq!(delivery::credential_epoch(&mut next, &lock).await.unwrap(), 1);
    next.commit().await.unwrap();
}

// Command lifecycle tests below intentionally mock Core A policy. They exercise the SAME
// strict response parsers and real PostgreSQL Core projection/fences, SQL, outbox and KV;
// they are not Core authorization or deployed end-to-end proof.
pub(crate) async fn fixture_command_manager(s: &Stack) -> Principal {
    let mut caller = s.admin_caller().await;
    let profile = Uuid::now_v7();
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "INSERT INTO profile (id,tenant_id,name,updated_at) VALUES ($1,$2,'Command fixture',clock_timestamp())",
    )
    .bind(profile)
    .bind(s.tenant)
    .execute(&mut admin)
    .await
    .unwrap();
    // Kn-core spec p9/01 C2: only the root assignment's projection writes `profile_id`; this
    // fixture writes the projection itself.
    sqlx::query("SET kn.profile_projection = 'on'")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("UPDATE platform_user SET profile_id=$2,updated_at=clock_timestamp() WHERE id=$1")
        .bind(caller.user_id)
        .bind(profile)
        .execute(&mut admin)
        .await
        .unwrap();
    caller.profile_id = Some(profile);
    s.h.core.put_principal(caller.clone());
    s.h.core
        .enable_security_fixture(s.h.state.db.clone(), Duration::from_secs(30));
    caller
}
pub(crate) async fn command(s: &Stack, caller: Uuid, target: Uuid, kind: &str) -> Answer {
    let body =
        json!({"data":{"type":kind,"attributes":{"userId":crate::wire::wire(crate::wire::USER, target)}}}).to_string();
    s.send(
        "POST",
        &format!("/{SLUG}/{kind}"),
        Some(caller),
        &[],
        Some(("application/vnd.api+json", body)),
    )
    .await
}

#[sqlx::test(migrations = false)]
async fn invitation_command_commits_sealed_intent_and_resend_cancels_previous_capability(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use crate::delivery::crypto::Purpose;
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("command-invite@example.test").await;
    let first = command(&s, caller.user_id, user.user_id, "user-invitations").await;
    assert_eq!(first.status, 202, "command status");
    assert!(!first.body.contains("actionUrl") && !first.body.contains("token") && !first.body.contains("claim#"));
    let first: Uuid = first.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let second = command(&s, caller.user_id, user.user_id, "user-invitations").await;
    assert_eq!(second.status, 202, "resend status");
    let second: Uuid = second.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    assert_ne!(first, second);
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let old = delivery::intent(&mut tx, &lock, first, 65536).await.unwrap().unwrap();
    assert_eq!(old.state, delivery::State::Canceled);
    assert!(old.envelope.is_none());
    let current = delivery::intent(&mut tx, &lock, second, 65536).await.unwrap().unwrap();
    assert_eq!(current.identity.purpose(), Purpose::FirstPassword);
    assert_eq!(current.state, delivery::State::Pending);
    let request =
        s.h.state
            .delivery_key
            .open(current.identity, current.envelope.as_ref().unwrap(), 65536)
            .unwrap();
    let frozen: Value = serde_json::from_slice(request.bytes()).unwrap();
    assert!(
        frozen["input"]["variables"]["actionUrl"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{ISSUER_BASE}/{SLUG}/claim#"))
    );
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.outbox WHERE tenant_id=$1 AND kind=$2")
        .bind(s.tenant)
        .bind(format!("kn.identity.delivery-requested.{}", s.tenant))
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(queued, 2);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn reset_command_atomically_forces_change_ends_oidc_access_and_queues_purpose_intent(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use crate::delivery::crypto::Purpose;
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user_with_password("command-reset@example.test", PASSWORD).await;
    s.seed_grant(&user, CLIENT, None).await;
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let before = delivery::credential_epoch(&mut tx, &lock).await.unwrap();
    let now = sql::fresh_now(&mut tx).await.unwrap();
    for cookie in ["synthetic-one", "synthetic-two"] {
        let key = crate::session::session_key(s.tenant, user.user_id, cookie);
        let session = crate::session::Session::new(now, now, "INTERNAL".to_owned(), Duration::from_secs(3600));
        crate::session::create(&s.h.state.kv, &tx, &lock, &key, &session, Duration::from_secs(3600))
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    let accepted = command(&s, caller.user_id, user.user_id, "admin-password-resets").await;
    assert_eq!(accepted.status, 202, "reset status");
    assert_eq!(s.live_grants(user.user_id).await, 0);
    assert!(matches!(
        s.check("command-reset@example.test", PASSWORD).await,
        Check::MustChange
    ));
    let id: Uuid = accepted.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), before + 1);
    let current = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    assert_eq!(current.identity.purpose(), Purpose::AdminReset);
    assert_eq!(current.credential_epoch, before + 1);
    assert!(
        crate::session::list(&s.h.state.kv, s.tenant, user.user_id, now)
            .await
            .unwrap()
            .is_empty()
    );
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn reset_short_core_lease_cancels_aggregate_kv_purges_audits_and_rolls_back_pool_one(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let captured = Captured::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));
    let s = stack_with_pool_max(pool, connect, vec![], false, Some(1)).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user_with_password("reset-timeout@example.test", PASSWORD).await;
    s.seed_grant(&user, CLIENT, None).await;
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let before = delivery::credential_epoch(&mut tx, &lock).await.unwrap();
    let now = sql::fresh_now(&mut tx).await.unwrap();
    let mut keys = Vec::new();
    for cookie in [
        "synthetic-timeout-one",
        "synthetic-timeout-two",
        "synthetic-timeout-three",
    ] {
        let key = crate::session::session_key(s.tenant, user.user_id, cookie);
        let session = crate::session::Session::new(now, now, "INTERNAL".to_owned(), Duration::from_secs(3600));
        crate::session::create(&s.h.state.kv, &tx, &lock, &key, &session, Duration::from_secs(3600))
            .await
            .unwrap();
        keys.push(key);
    }
    tx.commit().await.unwrap();
    s.h.core
        .enable_security_fixture(s.h.state.db.clone(), Duration::from_secs(1));
    s.h.kv.pause_session_purges_after(1);
    let (answer, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            command(&s, caller.user_id, user.user_id, "admin-password-resets"),
            s.h.kv.wait_for_session_purge_pause()
        )
    })
    .await
    .unwrap();
    assert_eq!(answer.status, 503, "the whole reset stops at the shorter Core lease");
    assert_eq!(s.h.kv.session_purge_attempts(), 2);
    assert_eq!(
        s.h.kv.len(crate::store::kv::Bucket::Sessions),
        2,
        "only the first purge completed"
    );
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        s.h.kv.session_purge_attempts(),
        2,
        "canceled aggregate continued no later purges"
    );
    let mut tx = tokio::time::timeout(
        Duration::from_secs(2),
        s.h.state.db.begin_tenant(&scope, kn_db::NodeBinding::root("test")),
    )
    .await
    .unwrap()
    .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert_eq!(delivery::credential_epoch(&mut tx, &lock).await.unwrap(), before);
    assert!(
        !sql::credential_for_update(&mut tx, &lock)
            .await
            .unwrap()
            .unwrap()
            .force_change
    );
    let intents: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2")
            .bind(s.tenant)
            .bind(user.user_id)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert_eq!(intents, 0);
    tx.rollback().await.unwrap();
    assert_eq!(s.live_grants(user.user_id).await, 1, "grant revocation rolled back");
    let lines = captured.0.lock().unwrap().join("\n");
    assert!(lines.contains("action=identity.admin_reset.decision"));
    assert!(lines.contains("sessions_may_have_ended=true"));
    assert!(lines.contains("commit_outcome=NOT_COMMITTED"));
    assert!(!lines.contains("reset-timeout@example.test") && !lines.contains(PASSWORD));
    for key in keys {
        assert!(!lines.contains(&key));
    }
}

#[sqlx::test(migrations = false)]
async fn authorized_command_tenant_registry_lag_is_unavailable_never_false_not_found(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let mut caller = fixture_command_manager(&s).await;
    caller.platform_admin = true; // Explicit mock CoreA policy fact, not a real grant fixture.
    s.h.core.put_principal(caller.clone());
    let tenant = Uuid::now_v7();
    let user = Uuid::now_v7();
    let mut admin = s.tdb.admin().await;
    sqlx::query("INSERT INTO tenant (id,slug,name,edition,status,updated_at) VALUES ($1,'registry-lag','Registry lag','PROFESSIONAL','ACTIVE',clock_timestamp())")
        .bind(tenant).execute(&mut admin).await.unwrap();
    sqlx::query("INSERT INTO platform_user (id,tenant_id,email,user_type,status,updated_at) VALUES ($1,$2,'registry-lag@example.test','INTERNAL','ACTIVE',clock_timestamp())")
        .bind(user).bind(tenant).execute(&mut admin).await.unwrap();
    drop(admin);
    assert!(s.h.state.tenants.by_id(tenant).is_none());
    let body = json!({"data":{"type":"user-invitations","attributes":{"userId":crate::wire::wire(crate::wire::USER, user),"tenantId":crate::wire::wire(crate::wire::TENANT, tenant)}}}).to_string();
    let answer = s
        .send(
            "POST",
            "/acme/user-invitations",
            Some(caller.user_id),
            &[],
            Some(("application/vnd.api+json", body)),
        )
        .await;
    assert_eq!(answer.status, 503);
    assert_eq!(answer.json()["errors"][0]["code"], "SERVICE_UNAVAILABLE");
    let scope = crate::store::scope(kn_db::TenantId::from_uuid(tenant).unwrap());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.delivery_intent WHERE tenant_id=$1")
        .bind(tenant)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(count, 0);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn work_lookup_binds_exact_id_and_malformed_paths_use_no_id_collection_admission(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let id: Uuid = "11111111-1111-4111-8111-aaaaaaaaaaaa".parse().unwrap();
    for (path, kind) in [
        (format!("/acme/user-delivery-work/{id}"), "DELIVERY_WORK"),
        (
            "/acme/user-delivery-work/not-a-uuid".to_owned(),
            "DELIVERY_WORK_COLLECTION",
        ),
        (
            format!("/acme/user-delivery-work/{}", id.to_string().to_uppercase()),
            "DELIVERY_WORK_COLLECTION",
        ),
    ] {
        let response = s.send("GET", &path, Some(caller.user_id), &[], None).await;
        assert_eq!(response.status, 404, "authorized missing/malformed work");
        assert_eq!(response.headers["cache-control"], "no-store");
        let seen = s.h.core.security_requests();
        let request = seen.last().unwrap();
        assert_eq!(request["target"]["resource"]["kind"], kind);
        if kind == "DELIVERY_WORK" {
            assert_eq!(request["target"]["resource"]["workId"], json!(id));
        } else {
            assert!(request["target"]["resource"].get("workId").is_none());
        }
    }
    let before = s.h.core.security_requests().len();
    let anonymous = s.send("GET", "/acme/user-delivery-work/bad", None, &[], None).await;
    assert_eq!(anonymous.status, 401);
    assert_eq!(s.h.core.security_requests().len(), before);
    let bad = s
        .send(
            "GET",
            &format!("/acme/user-delivery-work/{id}?tenantId=bad"),
            Some(caller.user_id),
            &[],
            None,
        )
        .await;
    assert_eq!(bad.status, 400);
    assert_eq!(bad.json()["errors"][0]["code"], "INVALID_QUERY");
    assert_eq!(bad.json()["errors"][0]["source"]["parameter"], "tenantId");
}

/// A PAT's or a module principal's token (kn-dev spec p4/02 C18: `amr` `service`) issues no claim
/// link, invitation or password reset, and reads no delivery work: kn-identity admits `oidc` only.
#[sqlx::test(migrations = false)]
async fn signed_pat_or_service_origin_is_refused_before_core_or_target_on_every_issuance_and_work_route(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    s.h.core.track_principal_reads(0);
    for ((method, path, kind), amr) in [
        ("POST", "/acme/user-invitations", Some("user-invitations")),
        ("POST", "/acme/admin-password-resets", Some("admin-password-resets")),
        ("POST", "/acme/claim-links", Some("claim-links")),
        ("GET", "/acme/user-delivery-work/bad", None),
    ]
    .into_iter()
    .flat_map(|route| ["pat", "service"].map(|amr| (route, amr)))
    {
        let signed = s.h.assertion(s.tenant, Some(caller.user_id), method, path);
        let mut claims = claims_of(&signed);
        claims["amr"] = json!(amr);
        let signed = s.h.signer.sign_claims(&claims);
        let mut request = s
            .http
            .request(method.parse().unwrap(), format!("http://{}{path}", s.served.addr))
            .header("kn-assertion", signed);
        if let Some(kind) = kind {
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(json!({"data":{"type":kind,"attributes":{"userId":crate::wire::wire(crate::wire::USER, Uuid::now_v7())}}}).to_string());
        }
        assert_eq!(request.send().await.unwrap().status(), 403, "{amr} {method} {path}");
    }
    assert!(s.h.core.security_requests().is_empty());
    assert_eq!(s.h.core.peak_principal_reads(), 0);
}

/// kn-dev spec p4/02 C14: a `SERVICE` row has no email, so no invitation, reset or claim link
/// reaches one. Each command answers the ineligible-target error, and nothing is stored.
#[sqlx::test(migrations = false)]
async fn no_invitation_reset_or_claim_link_reaches_a_service_principal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let service = s.service_user().await;
    for kind in ["user-invitations", "admin-password-resets", "claim-links"] {
        let answer = command(&s, caller.user_id, service, kind).await;
        assert_eq!(answer.status, 400, "{kind}: {}", answer.body);
        assert!(
            answer.body.contains("INVALID_PAYLOAD") && answer.body.contains("/data/attributes/userId"),
            "{kind}: {}",
            answer.body
        );
    }
    let mut admin = s.tdb.admin().await;
    let stored: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM identity.delivery_intent WHERE user_id = $1) \
              + (SELECT count(*) FROM identity.claim_link WHERE user_id = $1)",
    )
    .bind(service)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(stored, 0, "nothing is stored for a service principal");
}

#[sqlx::test(migrations = false)]
async fn work_get_is_secret_free_historical_read_and_retention_keeps_dedup_row(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("work-progress@example.test").await;
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let _lock = crate::delivery::fence::lock(&mut tx, user.user_id, deadline)
        .await
        .unwrap();
    let projection = core_identity_data::security::target(&mut tx, user.user_id)
        .await
        .unwrap()
        .unwrap();
    let id = Uuid::now_v7();
    // Deliberate GET storage fixture, NOT automatic source/receipt-consumer evidence.
    sqlx::query("INSERT INTO identity.delivery_work (id,tenant_id,user_id,expected_generation,origin,credential_kind,actor_tenant_id,actor_user_id,protected_at_creation,updated_at) VALUES ($1,$2,$3,$4,'RUNTIME_USER','OIDC',$2,$5,false,clock_timestamp())")
        .bind(id).bind(s.tenant).bind(user.user_id).bind(&projection.subject_generation).bind(caller.user_id).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let path = format!("/acme/user-delivery-work/{id}");
    let answer = s.send("GET", &path, Some(caller.user_id), &[], None).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.headers["cache-control"], "no-store");
    let body = answer.json();
    let attributes = body["data"]["attributes"].as_object().unwrap();
    assert_eq!(
        attributes.len(),
        5,
        "pending projection contains only its five closed members"
    );
    assert_eq!(
        body["data"]["attributes"]["expectedGeneration"],
        projection.subject_generation
    );
    assert_eq!(body["data"]["attributes"]["decision"], "PENDING");
    // Spec p2/40 rule 4: the work's read URL, under the issuer path.
    assert_eq!(body["data"]["links"]["self"], json!(path));
    assert!(
        !answer.body.contains("work-progress@example.test")
            && !answer.body.contains("actor")
            && !answer.body.contains("sealed")
    );
    // A later real target metadata generation does not rewrite history or turn GET into a
    // consumer. Current protection is checked with its new generation separately.
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE platform_user SET email='work-progress-new@example.test',updated_at=clock_timestamp() WHERE id=$1",
    )
    .bind(user.user_id)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let later = s.send("GET", &path, Some(caller.user_id), &[], None).await;
    assert_eq!(later.status, 200);
    assert_eq!(
        later.json()["data"]["attributes"]["expectedGeneration"],
        body["data"]["attributes"]["expectedGeneration"]
    );
    assert_eq!(
        later.json()["data"]["attributes"]["revision"],
        body["data"]["attributes"]["revision"]
    );
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.delivery_work SET created_at=clock_timestamp()-interval '366 days' WHERE id=$1")
        .bind(id)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let expired = s.send("GET", &path, Some(caller.user_id), &[], None).await;
    assert_eq!(expired.status, 404);
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(
        delivery::work(&mut tx, id).await.unwrap().is_some(),
        "public retention did not delete canonical dedup evidence"
    );
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn retained_core_creation_receipt_materializes_missing_target_supersession_on_tombstone(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use crate::core_client::security::testing::{CreationEvidence, creation_fixture};
    use crate::delivery::trigger::Candidate;
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("missing-at-consume@example.test").await;
    let scope = crate::store::scope(s.tenant_id());
    let queue = kn_outbox::Outbox::new();
    queue.load(&s.h.state.db).await.unwrap();
    let emitter = core_outbox::Emitter::new(queue.clone(), || Some(1_048_576));
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let _lock = crate::delivery::fence::lock(&mut tx, user.user_id, deadline)
        .await
        .unwrap();
    let projection = core_identity_data::security::target(&mut tx, user.user_id)
        .await
        .unwrap()
        .unwrap();
    let work = core_events::invitations::WorkReference {
        id: Uuid::now_v7(),
        subject_generation: projection.subject_generation,
    };
    // Invoke the actual Core source producer: its immutable receipt and ID-only outbox event
    // commit together. This is source/storage proof, not a public Core authorization test.
    let pending = core_events::invitations::emit(
        &emitter,
        &mut tx,
        &kn_nats::EventContext::default(),
        user.user_id,
        &work,
        core_events::invitations::Origin::RuntimeUser,
        &core_events::invitations::Initiator::Oidc {
            tenant_id: s.tenant,
            user_id: caller.user_id,
        },
    )
    .await
    .unwrap();
    queue.commit(tx, vec![pending]).await.unwrap();
    // Controlled missing-target fault case; the public users API still forbids deletion.
    let mut admin = s.tdb.admin().await;
    sqlx::query("DELETE FROM platform_user WHERE tenant_id=$1 AND id=$2")
        .bind(s.tenant)
        .bind(user.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let evidence:String=sqlx::query_scalar("SELECT jsonb_build_object('subjectGeneration',subject_generation,'origin',origin,'initiator',initiator)::text FROM identity_creation_receipt WHERE tenant_id=$1 AND user_id=$2 AND id=$3")
        .bind(s.tenant).bind(user.user_id).bind(work.id).fetch_one(tx.conn()).await.unwrap();
    let event: Vec<u8> = sqlx::query_scalar(
        "SELECT payload FROM public.outbox WHERE tenant_id=$1 AND kind=$2 ORDER BY seq DESC LIMIT 1",
    )
    .bind(s.tenant)
    .bind(format!("kn.identity.invitation-requested.{}", s.tenant))
    .fetch_one(tx.conn())
    .await
    .unwrap();
    let now = sql::fresh_now(&mut tx).await.unwrap();
    tx.rollback().await.unwrap();
    let event: kn_nats::PlatformEvent<Value> = serde_json::from_slice(&event).unwrap();
    let receipt = creation_fixture(
        s.tenant,
        user.user_id,
        work.id,
        serde_json::from_str::<CreationEvidence>(&evidence).unwrap(),
        now,
        Duration::from_secs(30),
        deadline,
    )
    .unwrap();
    let trigger = Candidate::parse(
        &serde_json::to_vec(&event.payload).unwrap(),
        65536,
        &event.event_type,
        event.tenant_id.unwrap(),
        s.tenant,
        &format!("kn.identity.invitation-requested.{}", s.tenant),
    )
    .unwrap()
    .verify(receipt)
    .unwrap();
    // The production automatic operation observes facts outside B, recognizes against the
    // retained tombstone and commits a terminal result without requesting policy or minting.
    assert_eq!(
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &kn_nats::EventContext::default())
            .await
            .unwrap(),
        delivery::Decision::Superseded
    );
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let row = delivery::work(&mut tx, work.id).await.unwrap().unwrap();
    assert_eq!(row.decision, delivery::Decision::Superseded);
    assert!(row.decided.is_none());
    assert!(row.protected);
    let revision = row.revision;
    tx.rollback().await.unwrap();
    assert_eq!(
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &kn_nats::EventContext::default())
            .await
            .unwrap(),
        delivery::Decision::Superseded
    );
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert_eq!(
        delivery::work(&mut tx, work.id).await.unwrap().unwrap().revision,
        revision
    );
    let intents: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2")
            .bind(s.tenant)
            .bind(user.user_id)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert_eq!(
        intents, 0,
        "missing target and duplicate cannot mint or invent a P decision"
    );
    tx.rollback().await.unwrap();
    let other = Uuid::now_v7();
    let mut admin = s.tdb.admin().await;
    sqlx::query("INSERT INTO tenant (id,slug,name,edition,status,updated_at) VALUES ($1,'tombstone-other','Other','PROFESSIONAL','ACTIVE',clock_timestamp())")
        .bind(other).execute(&mut admin).await.unwrap();
    drop(admin);
    for (tenant, missing) in [(s.tenant, Uuid::now_v7()), (other, user.user_id)] {
        let scope = crate::store::scope(kn_db::TenantId::from_uuid(tenant).unwrap());
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let error=sqlx::query("INSERT INTO identity.delivery_work (id,tenant_id,user_id,expected_generation,origin,credential_kind,actor_tenant_id,actor_user_id,protected_at_creation,updated_at) VALUES ($1,$2,$3,$4,'RUNTIME_USER','OIDC',$2,$5,true,clock_timestamp())")
            .bind(Uuid::now_v7()).bind(tenant).bind(missing).bind(&work.subject_generation).bind(caller.user_id).execute(tx.conn()).await.unwrap_err();
        assert_eq!(
            error.as_database_error().and_then(|error| error.code()).as_deref(),
            Some("23503"),
            "missing/foreign composite tombstone must refuse insert"
        );
        tx.rollback().await.unwrap();
    }
}

#[sqlx::test(migrations = false)]
async fn missing_epoch_for_existing_unclaimed_capability_never_reinitializes_to_one(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use crate::core_client::security::Generation;
    use crate::delivery::crypto::{FrozenRequest, Identity, Key, Purpose};
    let s = stack(pool, connect).await;
    let user = s.user("unclaimed-missing-epoch@example.test").await;
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = crate::delivery::fence::lock(
        &mut tx,
        user.user_id,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    let projection = core_identity_data::security::target(&mut tx, user.user_id)
        .await
        .unwrap()
        .unwrap();
    let generation = Generation::parse(&projection.subject_generation, s.tenant, user.user_id).unwrap();
    let epoch = delivery::credential_epoch(&mut tx, &lock).await.unwrap();
    let expires_at = sql::fresh_now(&mut tx).await.unwrap() + Duration::from_secs(3600);
    let link = Uuid::now_v7();
    let intent = Uuid::now_v7();
    let token = crate::claim::new_token();
    delivery::insert_link(
        &mut tx,
        &lock,
        delivery::NewLink {
            id: link,
            row: sql::NewLink {
                user_id: user.user_id,
                token_hash: &token.hash,
                login: user.login(),
                expires_at,
                created_by_tenant_id: None,
                created_by_user_id: None,
                minted_by_platform_admin: false,
            },
            purpose: Purpose::FirstPassword,
            generation: &generation,
            credential_epoch: epoch,
            resume: None,
            headless: None,
            activates: false,
        },
    )
    .await
    .unwrap();
    let identity = Identity::new(s.tenant, intent, user.user_id, Some(link), Purpose::FirstPassword).unwrap();
    let action = crate::claim::url(&format!("{ISSUER_BASE}/{SLUG}"), &token.token);
    let expires = expires_at.to_string();
    let request = FrozenRequest::freeze(
        identity,
        user.login(),
        BTreeMap::from([("actionUrl", action.expose().as_str()), ("expiresAt", expires.as_str())]),
        None,
        65536,
    )
    .unwrap();
    let envelope = Key::derive(&Secret::new([9; 32]))
        .unwrap()
        .seal(identity, &request)
        .unwrap();
    delivery::insert_intent(
        &mut tx,
        &lock,
        delivery::NewIntent {
            identity,
            work: None,
            generation: &generation,
            credential_epoch: epoch,
            protected: false,
            envelope: &envelope,
            expires_at: Some(expires_at),
            org_node: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut admin = s.tdb.admin().await;
    sqlx::query("DELETE FROM identity.credential_security WHERE tenant_id=$1 AND user_id=$2")
        .bind(s.tenant)
        .bind(user.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert!(!sql::has_credential(&mut tx, user.user_id).await.unwrap());
    assert_eq!(
        delivery::credential_epoch(&mut tx, &lock).await.unwrap_err(),
        delivery::Error::Invalid
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity.credential_security WHERE tenant_id=$1 AND user_id=$2")
            .bind(s.tenant)
            .bind(user.user_id)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert_eq!(count, 0);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn delivery_attempt_retains_ambiguous_bytes_then_cancels_stale_credential_capability(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    // Command/SQL/private-HTTP lifecycle proof with strict test-double Core observations;
    // this is not Core authorization or deployed end-to-end delivery proof.
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("dispatch-retry@example.test").await;
    let response = command(&s, caller.user_id, user.user_id, "user-invitations").await;
    assert_eq!(response.status, 202);
    let id: Uuid = response.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let original = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    let envelope = original.envelope.unwrap();
    tx.rollback().await.unwrap();
    // The harness private Notify locator is deliberately unreachable, yielding a real
    // ambiguous HTTP failure AFTER the durable possible-dispatch marker has committed.
    assert!(
        crate::delivery::dispatch::attempt(
            &s.h.state,
            s.tenant_id(),
            id,
            tokio::time::Instant::now() + Duration::from_secs(10)
        )
        .await
        .is_err()
    );
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let retry = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    assert_eq!(retry.state, delivery::State::Retrying);
    assert!(retry.acceptance_unknown);
    assert!(retry.message.is_none());
    assert!(
        retry.envelope.as_ref().unwrap().bytes() == envelope.bytes(),
        "retry retains original ciphertext"
    );
    delivery::advance_credential(&mut tx, &lock).await.unwrap();
    tx.commit().await.unwrap();
    // Epoch change cancels the old link capability before any further HTTP handoff, even
    // though no password credential exists. The ambiguous-acceptance fact survives erasure.
    crate::delivery::dispatch::attempt(
        &s.h.state,
        s.tenant_id(),
        id,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let canceled = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    assert_eq!(canceled.state, delivery::State::Canceled);
    assert!(canceled.envelope.is_none());
    assert!(canceled.acceptance_unknown);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn runtime_delivery_consumer_quarantines_before_terminal_settlement(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use futures::StreamExt as _;
    let s = stack(pool, connect).await;
    let (_server, nats) = nats().await;
    let js = nats.jetstream();
    let controls = s.h.state.settings.platform().delivery();
    crate::delivery::queue::provision(js, controls.stream_max_bytes as u64)
        .await
        .unwrap();
    crate::delivery::quarantine::provision(js, controls.quarantine_max_bytes, controls.max_request_bytes)
        .await
        .unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = {
        let state = s.h.state.clone();
        let js = js.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move { crate::delivery::worker::run(&state, &js, cancel).await })
    };
    let marker = "synthetic-untrusted-body-must-not-be-retained";
    js.publish(format!("kn.identity.invitation-requested.{}", s.tenant), marker.into())
        .await
        .unwrap()
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let mut stream = js.get_stream(crate::delivery::queue::NAME).await.unwrap();
            if stream.info().await.unwrap().state.messages == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let quarantine = js.get_key_value(crate::delivery::quarantine::BUCKET).await.unwrap();
    let mut keys = quarantine.keys().await.unwrap();
    let key = keys.next().await.unwrap().unwrap();
    let value = quarantine.get(&key).await.unwrap().unwrap();
    let record: Value = serde_json::from_slice(&value).unwrap();
    assert_eq!(record["reason"], "BAD_CREATION_ENVELOPE");
    assert!(!String::from_utf8_lossy(&value).contains(marker));
    assert!(record.get("tenantId").is_none() && record.get("userId").is_none());
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[sqlx::test(migrations = false)]
async fn blocked_recovery_tenant_does_not_block_new_broker_work_for_other_tenant(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let mut caller = fixture_command_manager(&s).await;
    caller.platform_admin = true;
    s.h.core.put_principal(caller.clone());
    let user = s.user("recovery-blocked@example.test").await;
    assert_eq!(
        command(&s, caller.user_id, user.user_id, "user-invitations")
            .await
            .status,
        202
    );
    let other = s.h.tenant("recovery-ready").await;
    let ready = Uuid::now_v7();
    let mut admin = s.tdb.admin().await;
    sqlx::query("INSERT INTO tenant(id,slug,name,edition,status,updated_at) VALUES($1,'recovery-ready','Ready','PROFESSIONAL','ACTIVE',clock_timestamp())")
        .bind(other).execute(&mut admin).await.unwrap();
    sqlx::query("INSERT INTO platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,'recovery-ready@example.test','INTERNAL','ACTIVE',clock_timestamp())")
        .bind(ready).bind(other).execute(&mut admin).await.unwrap();
    drop(admin);
    s.h.core.put_user(other, ready, "recovery-ready@example.test");
    let body = json!({"data":{"type":"user-invitations","attributes":{"tenantId":crate::wire::wire(crate::wire::TENANT, other),"userId":crate::wire::wire(crate::wire::USER, ready)}}}).to_string();
    let answer = s
        .send(
            "POST",
            &format!("/{SLUG}/user-invitations"),
            Some(caller.user_id),
            &[],
            Some(("application/vnd.api+json", body)),
        )
        .await;
    assert_eq!(answer.status, 202);
    let id: Uuid = answer.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let other = kn_db::TenantId::from_uuid(other).unwrap();
    let scope = crate::store::scope(other);
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, ready).await.unwrap();
    delivery::advance_credential(&mut tx, &lock).await.unwrap();
    // Keep B out of recovery eligibility: only its NEW broker wake may cancel it below.
    sqlx::query("UPDATE identity.delivery_intent SET next_attempt_at=clock_timestamp()+interval '1 hour' WHERE tenant_id=$1 AND id=$2")
        .bind(other.as_uuid()).bind(id).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let (entered, _release) = s.h.core.pause_security_subject(user.user_id);
    let (_server, nats) = nats().await;
    let js = nats.jetstream();
    let controls = s.h.state.settings.platform().delivery();
    crate::delivery::queue::provision(js, controls.stream_max_bytes as u64)
        .await
        .unwrap();
    crate::delivery::quarantine::provision(js, controls.quarantine_max_bytes, controls.max_request_bytes)
        .await
        .unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = {
        let state = s.h.state.clone();
        let js = js.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move { crate::delivery::worker::run(&state, &js, cancel).await })
    };
    // Wait for the independently owned recovery future to enter a paused outside-B Core RPC.
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .unwrap();
    let event = kn_nats::PlatformEvent::new(
        "identity.delivery-requested",
        Some(other.as_uuid()),
        &kn_nats::EventContext::default(),
        crate::delivery::queue::Wake {
            schema_version: 1,
            tenant_id: other.as_uuid(),
            intent_id: id,
        },
    );
    let mut headers = async_nats::HeaderMap::new();
    headers.insert(kn_nats::headers::TENANT_ID, other.to_string().as_str());
    js.publish_with_headers(
        format!("kn.identity.delivery-requested.{other}"),
        headers,
        event.to_bytes().unwrap().into(),
    )
    .await
    .unwrap()
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let mut tx =
                s.h.state
                    .db
                    .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
            let lock = sql::lock_user(&mut tx, ready).await.unwrap();
            let value = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
            tx.rollback().await.unwrap();
            if value.state == delivery::State::Canceled {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[sqlx::test(migrations = false)]
async fn emailed_first_and_reset_purposes_redeem_once_with_current_policy_generation_and_epoch(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    // Strict production P/subject parsers over explicit test-double Core observations and
    // actual PostgreSQL/password hashing/public HTML. This is not Core authz/E2E proof.
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let caller = fixture_command_manager(&s).await;
    for reset in [false, true] {
        let user = if reset {
            s.user_with_password("purpose-reset@example.test", PASSWORD).await
        } else {
            s.user("purpose-first@example.test").await
        };
        let kind = if reset {
            "admin-password-resets"
        } else {
            "user-invitations"
        };
        let response = command(&s, caller.user_id, user.user_id, kind).await;
        assert_eq!(response.status, 202);
        let id: Uuid = response.json()["data"]["id"].as_str().unwrap().parse().unwrap();
        let scope = crate::store::scope(s.tenant_id());
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
        let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
        let request =
            s.h.state
                .delivery_key
                .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
                .unwrap();
        let body: Value = serde_json::from_slice(request.bytes()).unwrap();
        let url = body["input"]["variables"]["actionUrl"].as_str().unwrap();
        let token = url.split_once('#').unwrap().1.to_owned();
        let epoch = intent.credential_epoch;
        tx.rollback().await.unwrap();
        let claimed = s.claim(&token, NEW_PASSWORD).await;
        assert_eq!(claimed.status, 200, "purpose-bound redemption");
        assert!(
            claimed.headers.get("set-cookie").is_none(),
            "email redemption does not sign in"
        );
        assert!(matches!(s.check(user.login(), NEW_PASSWORD).await, Check::Ok));
        let replay = s.claim(&token, NEW_PASSWORD).await;
        assert_eq!(replay.status, 400);
        assert!(replay.body.contains(LINK_EXPIRED_TEXT.en()));
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
        assert!(delivery::credential_epoch(&mut tx, &lock).await.unwrap() > epoch);
        let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
        assert_eq!(intent.state, delivery::State::Canceled);
        assert!(intent.envelope.is_none());
        tx.rollback().await.unwrap();
    }
}

#[sqlx::test(migrations = false)]
async fn emailed_reset_rejects_actual_email_aba_without_replacing_existing_password(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user_with_password("reset-aba@example.test", PASSWORD).await;
    let response = command(&s, caller.user_id, user.user_id, "admin-password-resets").await;
    assert_eq!(response.status, 202);
    let id: Uuid = response.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    let request =
        s.h.state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
            .unwrap();
    let body: Value = serde_json::from_slice(request.bytes()).unwrap();
    let token = body["input"]["variables"]["actionUrl"]
        .as_str()
        .unwrap()
        .split_once('#')
        .unwrap()
        .1
        .to_owned();
    let before = sql::credential(&mut tx, user.user_id)
        .await
        .unwrap()
        .unwrap()
        .password_hash;
    tx.rollback().await.unwrap();
    let mut admin = s.tdb.admin().await;
    for email in ["temporary-aba@example.test", user.login()] {
        sqlx::query("UPDATE platform_user SET email=$3,updated_at=clock_timestamp() WHERE tenant_id=$1 AND id=$2")
            .bind(s.tenant)
            .bind(user.user_id)
            .bind(email)
            .execute(&mut admin)
            .await
            .unwrap();
    }
    drop(admin);
    let rejected = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(rejected.status, 400);
    assert!(rejected.body.contains(LINK_EXPIRED_TEXT.en()));
    let after = s.credential(user.user_id).await.unwrap();
    assert!(
        after.password_hash == before,
        "stale complete generation cannot replace credential"
    );
    assert!(after.force_change, "reset remains required after stale redemption");
}

#[sqlx::test(migrations = false)]
async fn linkless_notices_retry_without_expiry_and_newer_credential_transition_cancels_older_notice(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use crate::delivery::notices::{self, Transition};
    use crate::delivery::notify::testing::{answering, harness_broker, output};
    let message = Uuid::now_v7();
    // The broker stand-in verifies the token and each attempt's system call, as core does.
    let (notify, bodies, server) = harness_broker(answering(move |call| {
        if call % 2 == 1 {
            (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                json!({"errors":[{"code":"PORT_PROVIDER_UNAVAILABLE"}]}),
            )
        } else {
            output(message, false)
        }
    }))
    .await;
    let s = stack_with_notify(pool, connect, Vec::new(), false, Some(1), Some(notify)).await;
    let user = s.user_with_kind("linkless-portal-retry@example.test", "PORTAL").await;
    let values = s.h.state.settings.platform();
    let hash =
        s.h.state
            .hasher
            .hash(Secret::new(PASSWORD.to_owned()), values.argon2(), values.hash_queue())
            .await
            .unwrap()
            .unwrap();
    s.store_hash(user.user_id, &hash).await;
    let scope = crate::store::scope(s.tenant_id());
    let mut ids = Vec::new();
    for locked in [false, true, false] {
        let replacement = if !locked {
            let values = s.h.state.settings.platform();
            Some(
                s.h.state
                    .hasher
                    .hash(
                        Secret::new(format!("{NEW_PASSWORD} transition {}", ids.len())),
                        values.argon2(),
                        values.hash_queue(),
                    )
                    .await
                    .unwrap()
                    .unwrap(),
            )
        } else {
            None
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let observed =
            s.h.state
                .core
                .security_subject(s.tenant, user.user_id, deadline)
                .await
                .unwrap();
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = crate::delivery::fence::lock(&mut tx, user.user_id, deadline)
            .await
            .unwrap();
        let current = crate::delivery::fence::target(&mut tx, &lock, &observed, deadline)
            .await
            .unwrap()
            .unwrap();
        let transition = if locked {
            let credential = sql::credential_for_update(&mut tx, &lock).await.unwrap().unwrap();
            sql::count_failure(&mut tx, credential.id, 1, 60).await.unwrap();
            let credential = sql::credential_for_update(&mut tx, &lock).await.unwrap().unwrap();
            Transition::AccountLocked(credential.locked_until.unwrap())
        } else {
            let credential = sql::credential_for_update(&mut tx, &lock).await.unwrap().unwrap();
            assert!(
                sql::change_password(
                    &mut tx,
                    &lock,
                    credential.id,
                    &credential.password_hash,
                    replacement.as_ref().unwrap(),
                    3,
                    None
                )
                .await
                .unwrap()
            );
            Transition::PasswordChanged(sql::fresh_now(&mut tx).await.unwrap())
        };
        let wake = notices::enqueue(&s.h.state, &mut tx, &lock, &current, transition)
            .await
            .unwrap();
        let id:Uuid=sqlx::query_scalar("SELECT id FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2 ORDER BY created_at DESC,id DESC LIMIT 1")
            .bind(s.tenant).bind(user.user_id).fetch_one(tx.conn()).await.unwrap();
        s.h.state.outbox.commit(tx, vec![wake]).await.unwrap();
        ids.push(id);
        if ids.len() == 3 {
            break;
        }
        assert!(
            crate::delivery::dispatch::attempt(
                &s.h.state,
                s.tenant_id(),
                id,
                tokio::time::Instant::now() + Duration::from_secs(10)
            )
            .await
            .is_err()
        );
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
        let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
        assert!(intent.expires_at.is_none());
        assert_eq!(intent.state, delivery::State::Retrying);
        // A long elapsed evidence age and an elapsed account lock do not impose an invented
        // notice TTL or require a historical lock still to be active at eventual handoff.
        sqlx::query("UPDATE identity.delivery_intent SET created_at=clock_timestamp()-interval '10 years',next_attempt_at=clock_timestamp()-interval '1 second' WHERE tenant_id=$1 AND id=$2")
            .bind(s.tenant).bind(id).execute(tx.conn()).await.unwrap();
        if locked {
            sqlx::query("UPDATE identity.password_credential SET locked_until=clock_timestamp()-interval '1 second' WHERE tenant_id=$1 AND user_id=$2")
            .bind(s.tenant).bind(user.user_id).execute(tx.conn()).await.unwrap();
        }
        tx.commit().await.unwrap();
        crate::delivery::dispatch::attempt(
            &s.h.state,
            s.tenant_id(),
            id,
            tokio::time::Instant::now() + Duration::from_secs(10),
        )
        .await
        .unwrap();
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
        let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
        assert_eq!(intent.state, delivery::State::Accepted);
        assert_eq!(intent.message, Some(message));
        assert!(intent.expires_at.is_none());
        tx.rollback().await.unwrap();
    }
    {
        let captured = bodies.lock().unwrap();
        assert_eq!(captured.len(), 4);
        assert!(
            captured[0].body == captured[1].body && captured[2].body == captured[3].body,
            "retry sends immutable original notice bytes"
        );
        assert!(captured.iter().all(|call| call.tenant == s.tenant));
    }

    let id = ids[2];
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert!(sql::force_password_change(&mut tx, &lock).await.unwrap());
    let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    assert_eq!(intent.state, delivery::State::Canceled);
    assert!(intent.envelope.is_none());
    tx.commit().await.unwrap();
    crate::delivery::dispatch::attempt(
        &s.h.state,
        s.tenant_id(),
        id,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    assert_eq!(
        bodies.lock().unwrap().len(),
        4,
        "newer epoch cancels old linkless notice before HTTP"
    );
    server.abort();
}

pub(crate) async fn core_creation_trigger_fixture(
    s: &Stack,
    user: Uuid,
    origin: core_events::invitations::Origin,
    initiator: core_events::invitations::Initiator,
    deadline: tokio::time::Instant,
) -> crate::delivery::trigger::Trigger {
    use crate::core_client::security::testing::{CreationEvidence, creation_fixture};
    let scope = crate::store::scope(s.tenant_id());
    let queue = kn_outbox::Outbox::new();
    queue.load(&s.h.state.db).await.unwrap();
    let emitter = core_outbox::Emitter::new(queue.clone(), || Some(1_048_576));
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let _lock = crate::delivery::fence::lock(&mut tx, user, deadline).await.unwrap();
    let row = core_identity_data::security::target(&mut tx, user)
        .await
        .unwrap()
        .unwrap();
    let work = core_events::invitations::WorkReference {
        id: Uuid::now_v7(),
        subject_generation: row.subject_generation,
    };
    let pending = core_events::invitations::emit(
        &emitter,
        &mut tx,
        &kn_nats::EventContext::default(),
        user,
        &work,
        origin,
        &initiator,
    )
    .await
    .unwrap();
    queue.commit(tx, vec![pending]).await.unwrap();
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let evidence:String=sqlx::query_scalar("SELECT jsonb_build_object('subjectGeneration',subject_generation,'origin',origin,'initiator',initiator)::text FROM identity_creation_receipt WHERE tenant_id=$1 AND user_id=$2 AND id=$3")
        .bind(s.tenant).bind(user).bind(work.id).fetch_one(tx.conn()).await.unwrap();
    let event: Vec<u8> = sqlx::query_scalar(
        "SELECT payload FROM public.outbox WHERE tenant_id=$1 AND kind=$2 ORDER BY seq DESC LIMIT 1",
    )
    .bind(s.tenant)
    .bind(format!("kn.identity.invitation-requested.{}", s.tenant))
    .fetch_one(tx.conn())
    .await
    .unwrap();
    let now = sql::fresh_now(&mut tx).await.unwrap();
    tx.rollback().await.unwrap();
    let receipt = creation_fixture(
        s.tenant,
        user,
        work.id,
        serde_json::from_str::<CreationEvidence>(&evidence).unwrap(),
        now,
        Duration::from_secs(30),
        deadline,
    )
    .unwrap();
    let event: kn_nats::PlatformEvent<Value> = serde_json::from_slice(&event).unwrap();
    crate::delivery::trigger::Candidate::parse(
        &serde_json::to_vec(&event.payload).unwrap(),
        65536,
        &event.event_type,
        event.tenant_id.unwrap(),
        s.tenant,
        &format!("kn.identity.invitation-requested.{}", s.tenant),
    )
    .unwrap()
    .verify(receipt)
    .unwrap()
}

#[sqlx::test(migrations = false)]
async fn automatic_source_decisions_cover_pending_policy_recovery_false_first_admin_pat_and_replay(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use core_events::invitations::{Initiator, Origin};
    // Actual Core source emitter/receipt, PostgreSQL, immutable sealing and decision SQL;
    // private strict P/subject parser fixtures are NOT Core authorization or full E2E proof.
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let caller = fixture_command_manager(&s).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let context = kn_nats::EventContext::default();
    let user = s.user("automatic-policy-recover@example.test").await;
    let trigger = core_creation_trigger_fixture(
        &s,
        user.user_id,
        Origin::RuntimeUser,
        Initiator::Oidc {
            tenant_id: s.tenant,
            user_id: caller.user_id,
        },
        deadline,
    )
    .await;
    assert!(
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
            .await
            .is_err()
    );
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert_eq!(
        delivery::work(&mut tx, trigger.operation())
            .await
            .unwrap()
            .unwrap()
            .decision,
        delivery::Decision::Pending
    );
    tx.rollback().await.unwrap();
    s.h.core.automatic_policy_value(true);
    assert_eq!(
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
            .await
            .unwrap(),
        delivery::Decision::IntentCommitted
    );
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let committed = delivery::work(&mut tx, trigger.operation()).await.unwrap().unwrap();
    let revision = committed.revision;
    let canonical = committed.intent.unwrap();
    tx.rollback().await.unwrap();
    let resent = command(&s, caller.user_id, user.user_id, "user-invitations").await;
    assert_eq!(resent.status, 202);
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let after_resend = delivery::work(&mut tx, trigger.operation())
        .await
        .unwrap()
        .unwrap()
        .revision;
    assert!(
        after_resend > revision,
        "resend cancellation advances visible delivery revision"
    );
    tx.rollback().await.unwrap();
    let calls = s.h.core.automatic_policy_calls();
    assert_eq!(
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
            .await
            .unwrap(),
        delivery::Decision::IntentCommitted
    );
    assert_eq!(
        s.h.core.automatic_policy_calls(),
        calls,
        "terminal replay never re-resolves P or supersedes newer explicit link"
    );
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let replay = delivery::work(&mut tx, trigger.operation()).await.unwrap().unwrap();
    assert_eq!(replay.revision, after_resend);
    assert_eq!(replay.intent, Some(canonical));
    tx.rollback().await.unwrap();
    for (first_admin, pat) in [(false, false), (true, false), (false, true)] {
        let email = format!("automatic-{first_admin}-{pat}@example.test");
        let user = s.user(&email).await;
        let origin = if first_admin {
            Origin::RuntimeFirstAdmin
        } else {
            Origin::RuntimeUser
        };
        let initiator = if pat {
            Initiator::Pat {
                tenant_id: s.tenant,
                user_id: caller.user_id,
            }
        } else {
            Initiator::Oidc {
                tenant_id: s.tenant,
                user_id: caller.user_id,
            }
        };
        let trigger = core_creation_trigger_fixture(&s, user.user_id, origin, initiator, deadline).await;
        s.h.core.automatic_policy_value(false);
        let before = s.h.core.automatic_policy_calls();
        let decision = crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
            .await
            .unwrap();
        let expected = if first_admin {
            delivery::Decision::IntentCommitted
        } else if pat {
            delivery::Decision::SuppressedIneligible
        } else {
            delivery::Decision::SuppressedAutoDisabled
        };
        assert_eq!(decision, expected);
        if pat {
            assert_eq!(
                s.h.core.automatic_policy_calls(),
                before,
                "PAT suppression occurs before P"
            );
        }
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let work = delivery::work(&mut tx, trigger.operation()).await.unwrap().unwrap();
        assert_eq!(work.intent.is_some(), first_admin);
        if pat {
            assert_eq!(work.reason, Some(delivery::Reason::PatOrigin));
            assert!(work.policy.is_none());
        }
        if !first_admin && !pat {
            assert_eq!(work.policy.as_ref().unwrap()["value"], false);
        }
        tx.rollback().await.unwrap();
        s.h.core.automatic_policy_value(true);
        let calls = s.h.core.automatic_policy_calls();
        assert_eq!(
            crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
                .await
                .unwrap(),
            expected
        );
        assert_eq!(
            s.h.core.automatic_policy_calls(),
            calls,
            "true later cannot replay terminal suppression"
        );
    }
}

#[sqlx::test(migrations = false)]
async fn actual_lock_transition_enqueues_one_linkless_notice_and_locked_retries_enqueue_none(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack_with_pool_max(
        pool,
        connect,
        vec![(crate::settings::LOCKOUT_THRESHOLD, json!(3))],
        false,
        Some(1),
    )
    .await;
    let user = s.user_with_password("actual-lock-notice@example.test", PASSWORD).await;
    for _ in 0..3 {
        assert!(matches!(
            s.check(user.login(), "incorrect synthetic password").await,
            Check::Failed
        ));
    }
    for _ in 0..3 {
        assert!(matches!(
            s.check(user.login(), "incorrect synthetic password").await,
            Check::Failed
        ));
    }
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let credential = sql::credential_for_update(&mut tx, &lock).await.unwrap().unwrap();
    assert_eq!(credential.failed_attempts, 3);
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2 AND purpose='ACCOUNT_LOCKED'",
    )
    .bind(s.tenant)
    .bind(user.user_id)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    assert_eq!(ids.len(), 1, "one actual transition, not each later refused password");
    let intent = delivery::intent(&mut tx, &lock, ids[0], 65536).await.unwrap().unwrap();
    assert_eq!(intent.state, delivery::State::Pending);
    assert!(intent.identity.link().is_none() && intent.expires_at.is_none());
    let request =
        s.h.state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
            .unwrap();
    let body: Value = serde_json::from_slice(request.bytes()).unwrap();
    let unlock: jiff::Timestamp = body["input"]["variables"]["unlockAt"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(Some(unlock), credential.locked_until);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn failed_lock_notice_storage_rolls_back_actual_lock_transition_and_releases_pool_one(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack_with_pool_max(
        pool,
        connect,
        vec![(crate::settings::LOCKOUT_THRESHOLD, json!(3))],
        false,
        Some(1),
    )
    .await;
    let user = s
        .user_with_password("lock-notice-rollback@example.test", PASSWORD)
        .await;
    for _ in 0..2 {
        assert!(matches!(
            s.check(user.login(), "incorrect synthetic password").await,
            Check::Failed
        ));
    }
    let mut admin = s.tdb.admin().await;
    sqlx::query("CREATE FUNCTION identity.reject_lock_notice_fixture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'synthetic notice persistence failure'; END $$")
        .execute(&mut admin).await.unwrap();
    sqlx::query("CREATE TRIGGER reject_lock_notice_fixture BEFORE INSERT ON identity.delivery_intent FOR EACH ROW WHEN (NEW.purpose='ACCOUNT_LOCKED') EXECUTE FUNCTION identity.reject_lock_notice_fixture()")
        .execute(&mut admin).await.unwrap();
    drop(admin);
    assert!(matches!(
        s.check(user.login(), "incorrect synthetic password").await,
        Check::Unavailable
    ));
    let credential = s.credential(user.user_id).await.unwrap();
    assert_eq!(
        credential.failed_attempts, 2,
        "failed notice cannot commit its lock transition"
    );
    assert!(credential.locked_until.is_none());
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2")
            .bind(s.tenant)
            .bind(user.user_id)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert_eq!(count, 0);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn lost_local_acceptance_record_replays_original_notify_key_and_bytes_after_operation_loss(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    // Actual PostgreSQL/typed locks/private HTTP plus a deterministic broker stand-in.
    // Operation cancellation models loss after remote acceptance; real Notify idempotency and
    // deployed process-death evidence remain separate service/integration requirements.
    let arrived = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let message = Uuid::now_v7();
    let answer: crate::delivery::notify::testing::Answerer = {
        let arrived = arrived.clone();
        let release = release.clone();
        let first_body = Arc::new(Mutex::new(None::<Vec<u8>>));
        Arc::new(move |call, admitted| {
            let arrived = arrived.clone();
            let release = release.clone();
            let first_body = first_body.clone();
            Box::pin(async move {
                {
                    let mut original = first_body.lock().unwrap();
                    match original.as_ref() {
                        Some(original) => {
                            assert!(
                                original.as_slice() == admitted.body.as_slice(),
                                "retry body must be identical"
                            )
                        }
                        None => *original = Some(admitted.body.clone()),
                    }
                }
                if call == 1 {
                    arrived.notify_one();
                    release.notified().await;
                }
                crate::delivery::notify::testing::output(message, call > 1)
            })
        })
    };
    let (notify, bodies, server) = crate::delivery::notify::testing::harness_broker(answer).await;
    let s = stack_with_notify(pool, connect, Vec::new(), false, Some(1), Some(notify)).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("lost-acceptance@example.test").await;
    let response = command(&s, caller.user_id, user.user_id, "user-invitations").await;
    assert_eq!(response.status, 202);
    let id: Uuid = response.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let attempt = {
        let state = s.h.state.clone();
        let tenant = s.tenant_id();
        tokio::spawn(async move {
            crate::delivery::dispatch::attempt(
                &state,
                tenant,
                id,
                tokio::time::Instant::now() + Duration::from_secs(20),
            )
            .await
        })
    };
    tokio::time::timeout(Duration::from_secs(3), arrived.notified())
        .await
        .unwrap();
    // Dispatch has committed its possible-acceptance marker and released B before HTTP.
    // A separate app-role connection holds the user lock only for deterministic fault timing.
    let blocker = s.tdb.db();
    let scope = crate::store::scope(s.tenant_id());
    let mut blocked = blocker
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let _lock = crate::delivery::fence::lock(
        &mut blocked,
        user.user_id,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(3),async {
        let mut admin=s.tdb.admin().await;
        loop {
            let waiting:i64=sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND wait_event='advisory' AND pid<>pg_backend_pid()")
                .fetch_one(&mut admin).await.unwrap();
            if waiting>0 {break;}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    attempt.abort();
    assert!(attempt.await.unwrap_err().is_cancelled());
    blocked.rollback().await.unwrap();
    let mut tx = tokio::time::timeout(
        Duration::from_secs(3),
        s.h.state.db.begin_tenant(&scope, kn_db::NodeBinding::root("test")),
    )
    .await
    .unwrap()
    .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let unknown = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    assert!(unknown.acceptance_unknown && unknown.message.is_none() && unknown.envelope.is_some());
    let original = unknown.envelope.unwrap();
    // Model the durable retry lease becoming due without sleeping through its configured
    // wall-clock duration; production recovery selects this same retained row and operation.
    sqlx::query("UPDATE identity.delivery_intent SET next_attempt_at=clock_timestamp()-interval '1 second' WHERE tenant_id=$1 AND id=$2")
        .bind(s.tenant).bind(id).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    crate::delivery::dispatch::attempt(
        &s.h.state,
        s.tenant_id(),
        id,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let accepted = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    assert_eq!(accepted.state, delivery::State::Accepted);
    assert_eq!(accepted.message, Some(message));
    assert!(!accepted.acceptance_unknown);
    assert!(
        accepted.envelope.as_ref().unwrap().bytes() == original.bytes(),
        "acceptance persists before separate erasure"
    );
    tx.rollback().await.unwrap();
    crate::delivery::dispatch::attempt(
        &s.h.state,
        s.tenant_id(),
        id,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    assert_eq!(
        bodies.lock().unwrap().len(),
        2,
        "one logical remote message, original key and bytes on recovery"
    );
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let erased = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    assert!(erased.envelope.is_none());
    assert_eq!(erased.message, Some(message));
    tx.rollback().await.unwrap();
    server.abort();
}

/// Kn-dev spec p5/04 C10: an unlock that lifts a lock stages the linkless `ACCOUNT_UNLOCKED`
/// notice once, in the unlock's transaction; an unlock of a user who is not locked stages none.
#[sqlx::test(migrations = false)]
async fn an_unlock_stages_the_account_unlocked_notice_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![(crate::settings::LOCKOUT_THRESHOLD, json!(3))],
        false,
    )
    .await;
    let caller = fixture_command_manager(&s).await;
    let user = s.locked_user("unlock-notice@example.test").await;
    for was_locked in [true, false] {
        let answer = s.unlock(caller.user_id, user).await;
        assert_eq!(answer.status, 201, "{}", answer.body);
        assert_eq!(answer.json()["data"]["attributes"]["wasLocked"], was_locked);
    }
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user).await.unwrap();
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2 AND purpose='ACCOUNT_UNLOCKED'",
    )
    .bind(s.tenant)
    .bind(user)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    assert_eq!(ids.len(), 1, "one notice for the one lifted lock");
    let intent = delivery::intent(&mut tx, &lock, ids[0], 65536).await.unwrap().unwrap();
    assert_eq!(intent.state, delivery::State::Pending);
    assert!(
        intent.identity.link().is_none() && intent.expires_at.is_none(),
        "linkless"
    );
    let request =
        s.h.state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
            .unwrap();
    let body: Value = serde_json::from_slice(request.bytes()).unwrap();
    assert_eq!(body["input"]["templateKey"], "user.account_unlocked", "{body}");
    tx.rollback().await.unwrap();
}

/// Kn-dev spec p9/06 R36, R37: kn-identity's events name the caller's bound node (the assertion's
/// `nid`), in the envelope and on the outbox row the relay publishes as `X-Org-Node-Id`; the test
/// signer binds the root. A wake that names another node carries it on both.
#[sqlx::test(migrations = false)]
async fn events_name_the_actors_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("command-node@example.test").await;
    let answer = command(&s, caller.user_id, user.user_id, "user-invitations").await;
    assert_eq!(answer.status, 202, "command status");
    let intent: Uuid = answer.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let subject = format!("kn.identity.delivery-requested.{}", s.tenant);
    let newest = async |tx: &mut kn_db::TenantTx<'_>| -> (Uuid, Value) {
        let (node, payload): (Uuid, Vec<u8>) = sqlx::query_as(
            "SELECT org_node_id, payload FROM identity.outbox WHERE tenant_id=$1 AND kind=$2 ORDER BY seq DESC LIMIT 1",
        )
        .bind(s.tenant)
        .bind(&subject)
        .fetch_one(tx.conn())
        .await
        .unwrap();
        (node, serde_json::from_slice(&payload).unwrap())
    };
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let (row, envelope) = newest(&mut tx).await;
    assert_eq!(row, s.tenant, "the caller is bound at the root");
    assert_eq!(envelope["orgNodeId"], json!(s.tenant));

    let node = Uuid::now_v7();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let context = kn_nats::EventContext {
        org_node: Some(node),
        ..kn_nats::EventContext::default()
    };
    let pending = crate::delivery::queue::wake(&s.h.state.outbox, &mut tx, &lock, intent, &context)
        .await
        .unwrap();
    let (row, envelope) = newest(&mut tx).await;
    drop(pending);
    assert_eq!(row, node);
    assert_eq!(envelope["orgNodeId"], json!(node));
    tx.rollback().await.unwrap();
}
/// Kn-dev spec p9/08 R17: an assignment of `user` at a new node `name` under the root, in core's
/// tables (the root, its type and the `team` type made once) and in core's stand-in, `used` or
/// not. Answers the node.
pub(crate) async fn node_assignment(s: &Stack, user: Uuid, name: &str, used: bool) -> Uuid {
    let node = s.h.core.add_node(name, None);
    let t = s.tenant;
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "INSERT INTO org_node_type (id, tenant_id, name, display_name, allowed_parents) VALUES \
         (gen_random_uuid(), $1, 'root', 'Root', '[]'), (gen_random_uuid(), $1, 'team', 'Team', '[\"root\"]') \
         ON CONFLICT DO NOTHING",
    )
    .bind(t)
    .execute(&mut admin)
    .await
    .unwrap();
    for statement in [
        "INSERT INTO org_node (id, tenant_id, parent_id, name, node_type) VALUES ($1, $1, NULL, 'Root', 'root') \
         ON CONFLICT DO NOTHING",
        "INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) VALUES ($1, $1, $1, 0) \
         ON CONFLICT DO NOTHING",
    ] {
        sqlx::query(statement).bind(t).execute(&mut admin).await.unwrap();
    }
    sqlx::query("INSERT INTO org_node (id, tenant_id, parent_id, name, node_type) VALUES ($2, $1, $1, $3, 'team')")
        .bind(t)
        .bind(node)
        .bind(name)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) VALUES ($1, $2, $2, 0), ($1, $1, $2, 1)",
    )
    .bind(t)
    .bind(node)
    .execute(&mut admin)
    .await
    .unwrap();
    let profile = Uuid::now_v7();
    sqlx::query("INSERT INTO profile (id, tenant_id, name, updated_at) VALUES ($1, $2, $3, clock_timestamp())")
        .bind(profile)
        .bind(t)
        .bind(format!("{name} profile"))
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id, last_used_at) \
         VALUES ($1, $2, $3, $4, $5, CASE WHEN $6 THEN clock_timestamp() END)",
    )
    .bind(Uuid::now_v7())
    .bind(t)
    .bind(user)
    .bind(node)
    .bind(profile)
    .bind(used)
    .execute(&mut admin)
    .await
    .unwrap();
    node
}

/// The newest intent of `user`: its id, its `org_node_id` column and its sealed port-call body.
async fn newest_intent(s: &Stack, user: Uuid) -> (Uuid, Option<Uuid>, Value) {
    let mut admin = s.tdb.admin().await;
    let (id, node): (Uuid, Option<Uuid>) = sqlx::query_as(
        "SELECT id, org_node_id FROM identity.delivery_intent WHERE user_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(user)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user).await.unwrap();
    let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    let request =
        s.h.state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
            .unwrap();
    tx.rollback().await.unwrap();
    (id, node, serde_json::from_slice(request.bytes()).unwrap())
}

/// Kn-dev spec p9/08 R17: the mail carries the recipient's default node (02 R15: the live
/// assignment used last, else created first), in the intent's column and as `orgNode`; a user at
/// the root alone sends none.
#[sqlx::test(migrations = false)]
async fn mail_takes_the_recipients_default_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let rooted = s.user("rooted@example.test").await;
    let answer = command(&s, caller.user_id, rooted.user_id, "user-invitations").await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    let (_, node, body) = newest_intent(&s, rooted.user_id).await;
    assert_eq!(node, None);
    assert!(body["input"].get("orgNode").is_none(), "{body}");

    let placed = s.user("placed@example.test").await;
    node_assignment(&s, placed.user_id, "Sales", false).await;
    let ops = node_assignment(&s, placed.user_id, "Ops", true).await;
    let answer = command(&s, caller.user_id, placed.user_id, "user-invitations").await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    let (_, node, body) = newest_intent(&s, placed.user_id).await;
    assert_eq!(node, Some(ops), "the one used last");
    assert_eq!(body["input"]["orgNode"], json!(ops));

    let first = s.user("first@example.test").await;
    let sales = node_assignment(&s, first.user_id, "Sales East", false).await;
    node_assignment(&s, first.user_id, "Ops East", false).await;
    let answer = command(&s, caller.user_id, first.user_id, "user-invitations").await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    let (_, node, body) = newest_intent(&s, first.user_id).await;
    assert_eq!(node, Some(sales), "none used: the one created first");
    assert_eq!(body["input"]["orgNode"], json!(sales));
}

/// Kn-dev spec p9/08 R17: every mailed link that opens an identity page carries the node before
/// its fragment, and the page it opens is branded by it; the root's links carry nothing.
#[sqlx::test(migrations = false)]
async fn links_carry_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("linked@example.test").await;
    let node = node_assignment(&s, user.user_id, "Sales", false).await;
    s.h.core.set_brand(node, "Sales Brand");
    for (kind, path) in [("user-invitations", "claim"), ("email-verifications", "verify-email")] {
        let answer = command(&s, caller.user_id, user.user_id, kind).await;
        assert_eq!(answer.status, 202, "{kind}: {}", answer.body);
        let (_, _, body) = newest_intent(&s, user.user_id).await;
        let url = body["input"]["variables"]["actionUrl"].as_str().unwrap();
        let prefix = format!("{ISSUER_BASE}/{SLUG}/{path}?kn_org_node={node}#");
        assert!(url.starts_with(&prefix), "{kind}: {url}");
        let opened = url.split_once('#').unwrap().0.strip_prefix(ISSUER_BASE).unwrap();
        let page = s.send("GET", opened, None, &[], None).await;
        assert_eq!(page.status, 200, "{kind}: {}", page.body);
        assert!(
            page.body.contains("<title>Sales Brand</title>"),
            "{kind}: {}",
            page.body
        );
    }
    let rooted = s.user("rooted@example.test").await;
    let answer = command(&s, caller.user_id, rooted.user_id, "user-invitations").await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    let (_, _, body) = newest_intent(&s, rooted.user_id).await;
    let url = body["input"]["variables"]["actionUrl"].as_str().unwrap();
    assert!(url.starts_with(&format!("{ISSUER_BASE}/{SLUG}/claim#")), "{url}");
}

/// Kn-dev spec p9/08 C8: the page that asks for a mail never decides its node: a reset asked
/// from another node's forgot-password page goes out at the recipient's own node.
#[sqlx::test(migrations = false)]
async fn the_page_node_never_brands_mail(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let other_user = s.user("other@example.test").await;
    let other = node_assignment(&s, other_user.user_id, "Elsewhere", false).await;
    let rooted = s.user_with_password("rooted@example.test", PASSWORD).await;
    let placed = s.user_with_password("placed@example.test", PASSWORD).await;
    let own = node_assignment(&s, placed.user_id, "Sales", false).await;
    for (user, expected) in [(&rooted, None), (&placed, Some(own))] {
        let answer = s
            .form(
                &format!("/{SLUG}/forgot-password?kn_org_node={other}"),
                &Jar::default(),
                &[("email", user.login())],
            )
            .await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let (_, node, body) = newest_intent(&s, user.user_id).await;
        assert_eq!(node, expected, "{}", user.login());
        let url = body["input"]["variables"]["actionUrl"].as_str().unwrap();
        assert!(!url.contains(&other.to_string()), "{url}");
        match expected {
            Some(own) => assert_eq!(body["input"]["orgNode"], json!(own)),
            None => assert!(body["input"].get("orgNode").is_none(), "{body}"),
        }
    }
}

/// Kn-dev spec p9/08 R17: the node is frozen with the intent: no update changes the column, and
/// a later change of the recipient's assignments leaves the queued mail as it was.
#[sqlx::test(migrations = false)]
async fn the_intents_node_is_frozen(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("frozen@example.test").await;
    let sales = node_assignment(&s, user.user_id, "Sales", false).await;
    let answer = command(&s, caller.user_id, user.user_id, "user-invitations").await;
    assert_eq!(answer.status, 202, "{}", answer.body);
    let (id, node, sealed) = newest_intent(&s, user.user_id).await;
    assert_eq!(node, Some(sales));
    let mut admin = s.tdb.admin().await;
    for value in [None, Some(Uuid::now_v7()), Some(s.tenant)] {
        let error = sqlx::query("UPDATE identity.delivery_intent SET org_node_id = $2 WHERE id = $1")
            .bind(id)
            .bind(value)
            .execute(&mut admin)
            .await
            .unwrap_err();
        let code = error.as_database_error().and_then(|e| e.code()).map(|c| c.into_owned());
        assert_eq!(code.as_deref(), Some("23514"), "{value:?}: {error}");
    }
    drop(admin);
    node_assignment(&s, user.user_id, "Ops", true).await;
    let (same, node, again) = newest_intent(&s, user.user_id).await;
    assert_eq!((same, node), (id, Some(sales)));
    assert_eq!(again, sealed);
}

/// Kn-dev spec p9/07 R22: a `NODE_INVITATION` trigger for `user` at its current generation, its
/// receipt core's invitation read as `security::invitation` parses it.
pub(crate) async fn node_invitation_trigger(
    s: &Stack,
    user: Uuid,
    initiator: core_events::invitations::Initiator,
    deadline: tokio::time::Instant,
) -> crate::delivery::trigger::Trigger {
    node_invitation_trigger_at(s, user, initiator, deadline, Uuid::now_v7(), true).await
}

/// [`node_invitation_trigger`] of an invitation to `node` that found its user
/// (`existing_user`) or created it.
pub(crate) async fn node_invitation_trigger_at(
    s: &Stack,
    user: Uuid,
    initiator: core_events::invitations::Initiator,
    deadline: tokio::time::Instant,
    node: Uuid,
    existing_user: bool,
) -> crate::delivery::trigger::Trigger {
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let _lock = crate::delivery::fence::lock(&mut tx, user, deadline).await.unwrap();
    let generation = core_identity_data::security::target(&mut tx, user)
        .await
        .unwrap()
        .unwrap()
        .subject_generation;
    let now = sql::fresh_now(&mut tx).await.unwrap();
    tx.rollback().await.unwrap();
    let operation = Uuid::now_v7();
    let initiator = serde_json::to_value(&initiator).unwrap();
    let event = json!({
        "schemaVersion": 1, "operationId": operation, "tenantId": s.tenant, "userId": user,
        "subjectGeneration": generation, "origin": "NODE_INVITATION", "initiator": initiator,
    });
    let receipt = json!({
        "schemaVersion": 1, "id": operation, "tenantId": s.tenant, "userId": user,
        "orgNodeId": node, "orgNodeName": "North region", "userType": "INTERNAL", "existingUser": existing_user,
        "subjectGeneration": generation, "origin": "NODE_INVITATION", "initiator": initiator,
        "createdAt": now.to_string(), "observedAt": now.to_string(),
        "expiresAt": (now + Duration::from_secs(30)).to_string(),
    });
    let receipt =
        crate::core_client::security::invitation(&serde_json::to_vec(&receipt).unwrap(), s.tenant, operation, deadline)
            .unwrap();
    crate::delivery::trigger::Candidate::parse(
        &serde_json::to_vec(&event).unwrap(),
        65536,
        "identity.invitation-requested",
        s.tenant,
        s.tenant,
        &format!("kn.identity.invitation-requested.{}", s.tenant),
    )
    .unwrap()
    .verify(receipt)
    .unwrap()
}

/// The purpose of the intent a node invitation committed, or `None`.
async fn node_purpose(s: &Stack, trigger: &crate::delivery::trigger::Trigger) -> Option<(String, String)> {
    let mut admin = s.tdb.admin().await;
    sqlx::query_as(
        "SELECT i.purpose, i.template_key FROM identity.delivery_work w \
         JOIN identity.delivery_intent i ON i.tenant_id = w.tenant_id AND i.id = w.intent_id \
         WHERE w.tenant_id = $1 AND w.id = $2",
    )
    .bind(s.tenant)
    .bind(trigger.operation())
    .fetch_optional(&mut admin)
    .await
    .unwrap()
}

pub(crate) async fn set_status(s: &Stack, user: Uuid, status: &str) {
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE platform_user SET status=$3,status_changed_at=clock_timestamp(),updated_at=clock_timestamp() \
         WHERE tenant_id=$1 AND id=$2",
    )
    .bind(s.tenant)
    .bind(user)
    .bind(status)
    .execute(&mut admin)
    .await
    .unwrap();
}

/// A stack whose tenant offers the password to internal users and a magic link to portal users.
async fn node_stack(pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let mut data = crate::testing::seeded_sign_in();
    data["methods"][0]["userTypes"] = json!(["INTERNAL"]);
    data["methods"].as_array_mut().unwrap().push(json!({
        "name": "email-link", "kind": "magic-link", "label": null, "position": 200,
        "userTypes": ["PORTAL"], "provider": null, "mfa": {"required": "never"},
    }));
    s.h.core.set_sign_in(crate::testing::SignInStub::Data(data));
    s
}

/// Kn-dev spec p9/07 R22: what one invitation mails each target. A user the invitation found and
/// can sign in gets its link or the notice; a `PENDING_ACTIVATION` user it created (decided, Craig,
/// 2026-12-13) gets the link that activates it, and only that invitation's link activates; a user
/// that cannot sign in, a pending user it did not create and a self-signup user get nothing.
#[sqlx::test(migrations = false)]
async fn node_invitation_purposes(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_events::invitations::Initiator;
    let s = node_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let context = kn_nats::EventContext::default();
    let oidc = Initiator::Oidc {
        tenant_id: s.tenant,
        user_id: caller.user_id,
    };
    let fresh = s.user("node-fresh@example.test").await;
    let password = s
        .user_with_password("node-password@example.test", "a long enough password 1")
        .await;
    let portal = s.user_with_kind("node-portal@example.test", "PORTAL").await;
    let inactive = s.user("node-inactive@example.test").await;
    set_status(&s, inactive.user_id, "INACTIVE").await;
    let locked = s.user("node-locked@example.test").await;
    set_status(&s, locked.user_id, "LOCKED").await;
    let anonymized = s.user("node-anonymized@example.test").await;
    set_status(&s, anonymized.user_id, "ANONYMIZED").await;
    // Pending users: one the invitation found (another path left it pending), and one of each
    // type the invitation created.
    let pending = s.user("node-pending@example.test").await;
    set_status(&s, pending.user_id, "PENDING_ACTIVATION").await;
    let invitee = s.user("node-invitee@example.test").await;
    set_status(&s, invitee.user_id, "PENDING_ACTIVATION").await;
    let portal_invitee = s.user_with_kind("node-portal-invitee@example.test", "PORTAL").await;
    set_status(&s, portal_invitee.user_id, "PENDING_ACTIVATION").await;
    // A self-signup user is never an invitee, even on a receipt that says it was created.
    let signup = s.user_with_kind("node-signup@example.test", "PORTAL").await;
    set_status(&s, signup.user_id, "PENDING_ACTIVATION").await;
    {
        let mut admin = s.tdb.admin().await;
        sqlx::query(
            "UPDATE platform_user SET signup_pending_until = clock_timestamp() + interval '1 hour' \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(s.tenant)
        .bind(signup.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    // (user, created by this invitation, the mail, whether its link activates)
    let cases = [
        (fresh.user_id, false, Some(("FIRST_PASSWORD", "user.invite")), false),
        (
            password.user_id,
            false,
            Some(("ACCESS_GRANTED", "user.access_granted")),
            false,
        ),
        (
            portal.user_id,
            false,
            Some(("PORTAL_INVITE", "user.portal_invite")),
            false,
        ),
        (inactive.user_id, false, None, false),
        (locked.user_id, false, None, false),
        (pending.user_id, false, None, false),
        (invitee.user_id, true, Some(("FIRST_PASSWORD", "user.invite")), true),
        (
            portal_invitee.user_id,
            true,
            Some(("PORTAL_INVITE", "user.portal_invite")),
            true,
        ),
        (signup.user_id, true, None, false),
        // A created user someone suspended or deleted before the mail: nothing.
        (inactive.user_id, true, None, false),
        (locked.user_id, true, None, false),
        (anonymized.user_id, true, None, false),
    ];
    for (user, created, expected, activates) in cases {
        let trigger = node_invitation_trigger_at(&s, user, oidc.clone(), deadline, Uuid::now_v7(), !created).await;
        let decision = crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
            .await
            .unwrap();
        let expected_decision = if expected.is_some() {
            delivery::Decision::IntentCommitted
        } else {
            delivery::Decision::SuppressedIneligible
        };
        assert_eq!(decision, expected_decision, "{user}");
        assert_eq!(
            node_purpose(&s, &trigger).await,
            expected.map(|(p, t)| (p.to_owned(), t.to_owned())),
            "{user}"
        );
        if expected.is_some_and(|(p, _)| p != "ACCESS_GRANTED") {
            assert_eq!(activating_links(&s, user).await, vec![activates], "{user}");
        }
    }
    // A PAT never issues a link, an activating one included: the invitee stays pending, unmailed.
    let by_pat = s.user("node-invitee-pat@example.test").await;
    set_status(&s, by_pat.user_id, "PENDING_ACTIVATION").await;
    let pat = Initiator::Pat {
        tenant_id: s.tenant,
        user_id: caller.user_id,
    };
    let trigger = node_invitation_trigger_at(&s, by_pat.user_id, pat, deadline, Uuid::now_v7(), false).await;
    let decision = crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
        .await
        .unwrap();
    assert_eq!(decision, delivery::Decision::SuppressedIneligible);
    assert!(activating_links(&s, by_pat.user_id).await.is_empty());
}

/// `activates_user` of each claim link of `user`, oldest first.
pub(crate) async fn activating_links(s: &Stack, user: Uuid) -> Vec<bool> {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT activates_user FROM identity.claim_link WHERE tenant_id = $1 AND user_id = $2 ORDER BY id",
    )
    .bind(s.tenant)
    .bind(user)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// The status of `user` in the database.
pub(crate) async fn status_of(s: &Stack, user: Uuid) -> String {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar("SELECT status FROM platform_user WHERE tenant_id = $1 AND id = $2")
        .bind(s.tenant)
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Kn-dev spec p9/07 R22 (decided, Craig, 2026-12-13): an invitation's mail is branded at the
/// invited node, not the recipient's default node (p9/08 R17's one exception): the intent's node,
/// `orgNode` and the link's `kn_org_node` are the invited node; an invitation to the root sends
/// none.
#[sqlx::test(migrations = false)]
async fn invitation_mail_is_branded_at_the_invited_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_events::invitations::Initiator;
    let s = node_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let context = kn_nats::EventContext::default();
    let oidc = Initiator::Oidc {
        tenant_id: s.tenant,
        user_id: caller.user_id,
    };
    // Each recipient's own default node is Home; the invitation is to Invited.
    let invited = {
        let other = s.user("node-brand-other@example.test").await;
        node_assignment(&s, other.user_id, "Invited", false).await
    };
    for (email, password, purpose) in [
        ("node-brand-link@example.test", None, "FIRST_PASSWORD"),
        ("node-brand-notice@example.test", Some(PASSWORD), "ACCESS_GRANTED"),
    ] {
        let user = match password {
            Some(password) => s.user_with_password(email, password).await,
            None => s.user(email).await,
        };
        let home = node_assignment(&s, user.user_id, &format!("Home {email}"), true).await;
        assert_ne!(home, invited);
        let trigger = node_invitation_trigger_at(&s, user.user_id, oidc.clone(), deadline, invited, true).await;
        let decision = crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
            .await
            .unwrap();
        assert_eq!(decision, delivery::Decision::IntentCommitted, "{email}");
        let (_, node, body) = newest_intent(&s, user.user_id).await;
        assert_eq!(
            node,
            Some(invited),
            "{purpose}: the invited node, frozen with the intent"
        );
        assert_eq!(body["input"]["orgNode"], json!(invited), "{purpose}: {body}");
        if purpose == "FIRST_PASSWORD" {
            let url = body["input"]["variables"]["actionUrl"].as_str().unwrap();
            let prefix = format!("{ISSUER_BASE}/{SLUG}/claim?kn_org_node={invited}#");
            assert!(url.starts_with(&prefix), "{url}");
        }
    }
    // An invitation to the root brands nothing, whatever the recipient's own node.
    let rooted = s.user("node-brand-root@example.test").await;
    node_assignment(&s, rooted.user_id, "Home rooted", true).await;
    let trigger = node_invitation_trigger_at(&s, rooted.user_id, oidc, deadline, s.tenant, true).await;
    crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
        .await
        .unwrap();
    let (_, node, body) = newest_intent(&s, rooted.user_id).await;
    assert_eq!(node, None);
    assert!(body["input"].get("orgNode").is_none(), "{body}");
    let url = body["input"]["variables"]["actionUrl"].as_str().unwrap();
    assert!(url.starts_with(&format!("{ISSUER_BASE}/{SLUG}/claim#")), "{url}");
}

/// How many claim links of `user` are open (neither redeemed nor revoked).
async fn open_links(s: &Stack, user: Uuid) -> i64 {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT count(*) FROM identity.claim_link WHERE tenant_id = $1 AND user_id = $2 \
         AND redeemed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(s.tenant)
    .bind(user)
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

/// The claim token of the newest link mail of `user`.
async fn newest_claim_token(s: &Stack, user: Uuid) -> String {
    let (_, _, body) = newest_intent(s, user).await;
    body["input"]["variables"]["actionUrl"]
        .as_str()
        .unwrap()
        .split_once('#')
        .unwrap()
        .1
        .to_owned()
}

/// An `INTERNAL` user a node invitation created, `PENDING_ACTIVATION`, and its activating
/// first-password link: the user and the link's token.
async fn invited_internal(s: &Stack, caller: &Principal, email: &str) -> (Principal, String) {
    use core_events::invitations::Initiator;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let user = s.user(email).await;
    set_status(s, user.user_id, "PENDING_ACTIVATION").await;
    let oidc = Initiator::Oidc {
        tenant_id: s.tenant,
        user_id: caller.user_id,
    };
    let trigger = node_invitation_trigger_at(s, user.user_id, oidc, deadline, Uuid::now_v7(), false).await;
    let decision =
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &kn_nats::EventContext::default())
            .await
            .unwrap();
    assert_eq!(decision, delivery::Decision::IntentCommitted);
    assert_eq!(activating_links(s, user.user_id).await, vec![true]);
    let token = newest_claim_token(s, user.user_id).await;
    (user, token)
}

/// Kn-dev spec p9/07 R22 (decided, Craig, 2026-12-13): the invitee's first-password link is mailed
/// though the user is pending, and redeeming it sets the password and activates the user in one
/// transaction, audited `user.status-changed`; no password-changed notice follows. A replay of the
/// spent link activates nothing.
#[sqlx::test(migrations = false)]
async fn an_invitation_link_activates_its_internal_invitee(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::delivery::notify::testing::{answering, harness_broker, output};
    let message = Uuid::now_v7();
    let (notify, bodies, _server) = harness_broker(answering(move |_| output(message, false))).await;
    let s = stack_with_notify(pool, connect, Vec::new(), false, Some(1), Some(notify)).await;
    let caller = fixture_command_manager(&s).await;
    let (user, token) = invited_internal(&s, &caller, "invitee-internal@example.test").await;
    // The dispatcher mails the pending invitee its activating link.
    let (intent, _, _) = newest_intent(&s, user.user_id).await;
    crate::delivery::dispatch::attempt(
        &s.h.state,
        s.tenant_id(),
        intent,
        tokio::time::Instant::now() + Duration::from_secs(10),
    )
    .await
    .unwrap();
    assert_eq!(bodies.lock().unwrap().len(), 1, "the invitee's link is mailed");
    assert_eq!(status_of(&s, user.user_id).await, "PENDING_ACTIVATION");

    let answer = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(status_of(&s, user.user_id).await, "ACTIVE");
    assert!(s.credential(user.user_id).await.is_some(), "the password it set");
    let activated = crate::audit::it::named(&s, "user.status-changed").await;
    assert_eq!(activated.len(), 1, "{activated:?}");
    assert_eq!(activated[0]["payload"]["user"], json!(user.user_id));
    assert_eq!(activated[0]["payload"]["actor"]["userId"], json!(user.user_id));
    assert_eq!(
        activated[0]["payload"]["details"],
        json!({"from": "PENDING_ACTIVATION", "to": "ACTIVE"})
    );
    let mut admin = s.tdb.admin().await;
    let notices: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.delivery_intent WHERE tenant_id = $1 AND user_id = $2 AND purpose = 'PASSWORD_CHANGED'",
    )
    .bind(s.tenant)
    .bind(user.user_id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(notices, 0, "no password-changed notice for the first password");
    drop(admin);

    // Replayed after someone set the user pending again: the spent link activates nothing.
    set_status(&s, user.user_id, "PENDING_ACTIVATION").await;
    let replay = s.claim(&token, "another long password 2").await;
    assert_eq!(replay.status, 400, "{}", replay.body);
    assert!(replay.body.contains(LINK_EXPIRED_TEXT.en()));
    assert_eq!(status_of(&s, user.user_id).await, "PENDING_ACTIVATION");
}

/// Kn-dev spec p9/07 R22: an activating link never activates a user it cannot: expired, after the
/// user was suspended (`INACTIVE`, `LOCKED`) or deleted (`ANONYMIZED`), or for another user than
/// its own. Nothing is activated and no password is set.
#[sqlx::test(migrations = false)]
async fn an_invitation_link_activates_nobody_else(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = node_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    // Expired.
    let (expired, token) = invited_internal(&s, &caller, "invitee-expired@example.test").await;
    {
        let mut admin = s.tdb.admin().await;
        sqlx::query(
            "UPDATE identity.claim_link SET expires_at = clock_timestamp() - interval '1 second' \
             WHERE tenant_id = $1 AND user_id = $2",
        )
        .bind(s.tenant)
        .bind(expired.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let answer = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(answer.status, 400, "{}", answer.body);
    assert_eq!(status_of(&s, expired.user_id).await, "PENDING_ACTIVATION");
    assert!(s.credential(expired.user_id).await.is_none());
    // Suspended or deleted after the mint.
    for (email, status) in [
        ("invitee-inactive@example.test", "INACTIVE"),
        ("invitee-locked@example.test", "LOCKED"),
        ("invitee-anonymized@example.test", "ANONYMIZED"),
    ] {
        let (user, token) = invited_internal(&s, &caller, email).await;
        set_status(&s, user.user_id, status).await;
        let answer = s.claim(&token, NEW_PASSWORD).await;
        assert_eq!(answer.status, 400, "{status}: {}", answer.body);
        assert_eq!(status_of(&s, user.user_id).await, status, "{status}");
        assert!(s.credential(user.user_id).await.is_none(), "{status}");
    }
    // Two invitees: one's link activates that one alone.
    let (first, token) = invited_internal(&s, &caller, "invitee-first@example.test").await;
    let (second, _) = invited_internal(&s, &caller, "invitee-second@example.test").await;
    let answer = s.claim(&token, NEW_PASSWORD).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(status_of(&s, first.user_id).await, "ACTIVE");
    assert_eq!(status_of(&s, second.user_id).await, "PENDING_ACTIVATION");
    assert!(s.credential(second.user_id).await.is_none());
    assert!(
        crate::audit::it::named(&s, "user.status-changed")
            .await
            .iter()
            .all(|e| e["payload"]["user"] == json!(first.user_id))
    );
}

/// Kn-dev spec p9/07 R22: the claim-link sweep keeps a pending invitee's activating link while its
/// email is the link's, and revokes it once the user changed.
#[sqlx::test(migrations = false)]
async fn the_sweep_keeps_an_invitees_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = node_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let (user, _) = invited_internal(&s, &caller, "invitee-sweep@example.test").await;
    s.h.core
        .change_principal(s.tenant, user.user_id, |p| p.status = "PENDING_ACTIVATION".into());
    crate::claim::sweep(&s.h.state).await.unwrap();
    assert_eq!(
        open_links(&s, user.user_id).await,
        1,
        "the pending invitee keeps its link"
    );
    s.h.core
        .change_principal(s.tenant, user.user_id, |p| p.status = "INACTIVE".into());
    crate::claim::sweep(&s.h.state).await.unwrap();
    assert_eq!(
        open_links(&s, user.user_id).await,
        0,
        "a suspended user's link is revoked"
    );
}

#[sqlx::test(migrations = false)]
async fn node_invitation_ignores_auto_invite(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_events::invitations::Initiator;
    let s = node_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let context = kn_nats::EventContext::default();
    s.h.core.automatic_policy_value(false);
    let before = s.h.core.automatic_policy_calls();
    let user = s.user("node-auto@example.test").await;
    let trigger = node_invitation_trigger(
        &s,
        user.user_id,
        Initiator::Oidc {
            tenant_id: s.tenant,
            user_id: caller.user_id,
        },
        deadline,
    )
    .await;
    assert_eq!(
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
            .await
            .unwrap(),
        delivery::Decision::IntentCommitted
    );
    assert_eq!(s.h.core.automatic_policy_calls(), before, "no policy P is read");
    // A PAT never issues a link: the same user invited by a PAT is suppressed.
    let other = s.user("node-auto-pat@example.test").await;
    let trigger = node_invitation_trigger(
        &s,
        other.user_id,
        Initiator::Pat {
            tenant_id: s.tenant,
            user_id: caller.user_id,
        },
        deadline,
    )
    .await;
    assert_eq!(
        crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
            .await
            .unwrap(),
        delivery::Decision::SuppressedIneligible
    );
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let work = delivery::work(&mut tx, trigger.operation()).await.unwrap().unwrap();
    assert_eq!(work.reason, Some(delivery::Reason::PatOrigin));
    assert!(work.policy.is_none());
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn two_invitations_of_one_user_deliver_twice(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_events::invitations::Initiator;
    let s = node_stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let context = kn_nats::EventContext::default();
    let user = s
        .user_with_password("node-twice@example.test", "a long enough password 1")
        .await;
    let oidc = Initiator::Oidc {
        tenant_id: s.tenant,
        user_id: caller.user_id,
    };
    let first = node_invitation_trigger(&s, user.user_id, oidc.clone(), deadline).await;
    let second = node_invitation_trigger(&s, user.user_id, oidc, deadline).await;
    assert_eq!(
        first.generation(),
        second.generation(),
        "one generation, two invitations"
    );
    for trigger in [&first, &second] {
        assert_eq!(
            crate::delivery::automatic::decide(&s.h.state, trigger, deadline, &context)
                .await
                .unwrap(),
            delivery::Decision::IntentCommitted
        );
        assert_eq!(
            node_purpose(&s, trigger).await,
            Some(("ACCESS_GRANTED".to_owned(), "user.access_granted".to_owned()))
        );
    }
    let mut admin = s.tdb.admin().await;
    let intents: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2 AND purpose='ACCESS_GRANTED'",
    )
    .bind(s.tenant)
    .bind(user.user_id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(intents, 2);
}
