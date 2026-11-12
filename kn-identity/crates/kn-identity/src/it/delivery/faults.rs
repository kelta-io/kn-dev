//! P2/17 fault map (kn-dev specs/p2/17-security-review-contract.md): barriers on actual
//! PostgreSQL, password hashing and public HTTP. Core stays the strict test double, so these
//! prove Identity's side of F04, F09, F11, F12, F13, F16 and F17, not deployed delivery.
use std::sync::atomic::{AtomicUsize, Ordering};

use core_events::invitations::{Initiator, Origin};

use super::*;

const LINK_PASSWORD: &str = "a-link-chosen-synthetic-passphrase";

/// The command's intent id and the token sealed in its Notify request.
async fn commanded(s: &Stack, caller: Uuid, user: Uuid, kind: &str) -> (Uuid, String) {
    let response = command(s, caller, user, kind).await;
    assert_eq!(response.status, 202);
    let id: Uuid = response.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let scope = crate::store::scope(s.tenant_id());
    let mut tx = s.h.state.db.begin_tenant(&scope).await.unwrap();
    let lock = sql::lock_user(&mut tx, user).await.unwrap();
    let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    let request =
        s.h.state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
            .unwrap();
    tx.rollback().await.unwrap();
    let body: Value = serde_json::from_slice(request.bytes()).unwrap();
    let token = body["variables"]["actionUrl"]
        .as_str()
        .unwrap()
        .split_once('#')
        .unwrap()
        .1;
    (id, token.to_owned())
}

async fn await_advisory_waiter(s: &Stack) {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut admin = s.tdb.admin().await;
        loop {
            let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND wait_event='advisory' AND pid<>pg_backend_pid()")
                .fetch_one(&mut admin).await.unwrap();
            if waiting > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

async fn set_status(s: &Stack, user: Uuid, status: &str) {
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE platform_user SET status=$3,status_changed_at=clock_timestamp(),updated_at=clock_timestamp() WHERE tenant_id=$1 AND id=$2")
        .bind(s.tenant).bind(user).bind(status).execute(&mut admin).await.unwrap();
}

async fn count(s: &Stack, sql: &'static str, user: Uuid) -> i64 {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar(sql)
        .bind(s.tenant)
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// A redemption held past the failure-time floor may answer 503 when its audit write loses that
/// race (`audit::outcome::at_floor`). It is refused either way; a retry reads the settled link.
async fn assert_late_refusal(s: &Stack, answer: &Answer, token: &str) {
    assert!([400, 503].contains(&answer.status), "refused, not {}", answer.status);
    let retried = s.claim(token, NEW_PASSWORD).await;
    assert_eq!(retried.status, 400);
    assert!(retried.body.contains(LINK_EXPIRED_TEXT));
}

const OPEN_LINKS: &str = "SELECT count(*) FROM identity.claim_link WHERE tenant_id=$1 AND user_id=$2 AND redeemed_at IS NULL AND revoked_at IS NULL";
const INTENTS: &str = "SELECT count(*) FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2";

/// F12: the preflight saw an open link; expiry passes while redemption waits on the user lock.
#[sqlx::test(migrations = false)]
async fn a_link_expiring_during_the_lock_wait_is_refused_on_the_fresh_clock(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("lock-wait-expiry@example.test").await;
    let (_, token) = commanded(&s, caller.user_id, user.user_id, "user-invitations").await;
    let (entered, release) = s.h.state.hasher.pause_next_hash();
    let claiming = s.claim(&token, NEW_PASSWORD);
    let barrier = async {
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let blocker = s.tdb.db();
        let scope = crate::store::scope(s.tenant_id());
        let mut holder = blocker.begin_tenant(&scope).await.unwrap();
        sql::lock_user(&mut holder, user.user_id).await.unwrap();
        let mut admin = s.tdb.admin().await;
        sqlx::query("UPDATE identity.claim_link SET expires_at=clock_timestamp()+interval '2 seconds' WHERE tenant_id=$1 AND user_id=$2")
            .bind(s.tenant).bind(user.user_id).execute(&mut admin).await.unwrap();
        release.notify_one();
        await_advisory_waiter(&s).await;
        let open = "SELECT count(*) FROM identity.claim_link WHERE tenant_id=$1 AND user_id=$2 AND expires_at>clock_timestamp()";
        assert_eq!(count(&s, open, user.user_id).await, 1, "the wait began before expiry");
        while count(&s, open, user.user_id).await > 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        holder.rollback().await.unwrap();
    };
    let (answer, ()) = tokio::join!(claiming, barrier);
    assert_late_refusal(&s, &answer, &token).await;
    assert!(
        s.credential(user.user_id).await.is_none(),
        "no credential from an expired link"
    );
}

/// F12: an emailed reset and the forced-change form race at the final fence, either order.
/// One password wins, and the loser cannot overwrite it.
#[sqlx::test(migrations = false)]
async fn a_paused_forced_ticket_loses_to_the_reset_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user_with_password("race-ticket@example.test", PASSWORD).await;
    let (_, token) = commanded(&s, caller.user_id, user.user_id, "admin-password-resets").await;
    let mut jar = Jar::default();
    let ticket = s.ticket(&mut jar, user.login()).await;
    let (entered, release) = s.h.state.hasher.pause_next_hash();
    let forced = s.change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD);
    let link = async {
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let answer = s.claim(&token, LINK_PASSWORD).await;
        release.notify_one();
        answer
    };
    let (forced, link) = tokio::join!(forced, link);
    assert_eq!(link.status, 200, "the link commits first");
    assert_ne!(forced.status, 303, "the stale ticket issues no authorization redirect");
    assert!(matches!(s.check(user.login(), LINK_PASSWORD).await, Check::Ok));
    assert!(!matches!(s.check(user.login(), NEW_PASSWORD).await, Check::Ok));
    assert!(!s.credential(user.user_id).await.unwrap().force_change);
}

#[sqlx::test(migrations = false)]
async fn a_paused_reset_link_loses_to_the_forced_change(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user_with_password("race-link@example.test", PASSWORD).await;
    let (_, token) = commanded(&s, caller.user_id, user.user_id, "admin-password-resets").await;
    let mut jar = Jar::default();
    let ticket = s.ticket(&mut jar, user.login()).await;
    let (entered, release) = s.h.state.hasher.pause_next_hash();
    let link = s.claim(&token, LINK_PASSWORD);
    let forced = async {
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let answer = s
            .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
            .await;
        release.notify_one();
        answer
    };
    let (link, forced) = tokio::join!(link, forced);
    assert_eq!(forced.status, 303, "the forced change commits first");
    assert_late_refusal(&s, &link, &token).await;
    assert!(matches!(s.check(user.login(), NEW_PASSWORD).await, Check::Ok));
    assert!(!matches!(s.check(user.login(), LINK_PASSWORD).await, Check::Ok));
}

/// F11: mail already sent cannot redeem after a real resend or a real status change, and
/// away-and-back does not restore the capability.
#[sqlx::test(migrations = false)]
async fn a_superseded_or_revoked_link_never_redeems(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("revoked-before-redeem@example.test").await;
    let (_, first) = commanded(&s, caller.user_id, user.user_id, "user-invitations").await;
    let (_, second) = commanded(&s, caller.user_id, user.user_id, "user-invitations").await;
    assert_ne!(first, second);
    let superseded = s.claim(&first, NEW_PASSWORD).await;
    assert_eq!(superseded.status, 400);
    assert!(superseded.body.contains(LINK_EXPIRED_TEXT));
    assert_eq!(
        count(&s, OPEN_LINKS, user.user_id).await,
        1,
        "only the newest link stays open"
    );
    set_status(&s, user.user_id, "INACTIVE").await;
    assert_eq!(s.claim(&second, NEW_PASSWORD).await.status, 400);
    set_status(&s, user.user_id, "ACTIVE").await;
    assert_eq!(
        s.claim(&second, NEW_PASSWORD).await.status,
        400,
        "away and back stays refused"
    );
    assert!(s.credential(user.user_id).await.is_none());
}

/// F09: a tampered or substituted envelope reaches no Notify call, mints nothing and keeps its
/// sealed evidence for an operator.
#[sqlx::test(migrations = false)]
async fn a_tampered_stored_envelope_never_reaches_notify(pool: PgPoolOptions, connect: PgConnectOptions) {
    let calls = Arc::new(AtomicUsize::new(0));
    let route = {
        let calls = calls.clone();
        axum::Router::new().route(
            "/internal/notify/send",
            axum::routing::post(move || {
                let calls = calls.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    axum::http::StatusCode::SERVICE_UNAVAILABLE
                }
            }),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move { axum::serve(listener, route).await.unwrap() });
    let notify = crate::delivery::notify::Client::new(base, Secret::new("synthetic-internal-token".into())).unwrap();
    let s = stack_with_notify(pool, connect, Vec::new(), false, Some(1), Some(notify)).await;
    let caller = fixture_command_manager(&s).await;
    let flipped = s.user("tampered@example.test").await;
    let swapped = s.user("substituted@example.test").await;
    let (flipped_id, _) = commanded(&s, caller.user_id, flipped.user_id, "user-invitations").await;
    let (swapped_id, _) = commanded(&s, caller.user_id, swapped.user_id, "user-invitations").await;
    let mut admin = s.tdb.admin().await;
    // The table refuses this rewrite (immutable sealed bytes); only a superuser fixture gets past.
    sqlx::query("SET session_replication_role=replica")
        .execute(&mut admin)
        .await
        .unwrap();
    // Another row's genuine ciphertext first, then a one-bit flip of this row's tag.
    sqlx::query("UPDATE identity.delivery_intent AS target SET sealed_request=source.sealed_request FROM identity.delivery_intent AS source WHERE target.id=$2 AND source.id=$1")
        .bind(flipped_id).bind(swapped_id).execute(&mut admin).await.unwrap();
    sqlx::query("UPDATE identity.delivery_intent SET sealed_request=set_byte(sealed_request,octet_length(sealed_request)-1,get_byte(sealed_request,octet_length(sealed_request)-1)#1) WHERE id=$1")
        .bind(flipped_id).execute(&mut admin).await.unwrap();
    drop(admin);
    for (id, user) in [(flipped_id, flipped.user_id), (swapped_id, swapped.user_id)] {
        let before: Vec<u8> = {
            let mut admin = s.tdb.admin().await;
            sqlx::query_scalar("SELECT sealed_request FROM identity.delivery_intent WHERE id=$1")
                .bind(id)
                .fetch_one(&mut admin)
                .await
                .unwrap()
        };
        let attempt = crate::delivery::dispatch::attempt(
            &s.h.state,
            s.tenant_id(),
            id,
            tokio::time::Instant::now() + Duration::from_secs(10),
        )
        .await;
        assert!(attempt.is_err(), "an unopenable envelope is a retained fault");
        let mut admin = s.tdb.admin().await;
        let (state, kept): (String, Vec<u8>) =
            sqlx::query_as("SELECT state,sealed_request FROM identity.delivery_intent WHERE id=$1")
                .bind(id)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        drop(admin);
        assert_eq!(state, "RETRYING");
        assert!(kept == before, "sealed evidence stays byte for byte");
        assert_eq!(count(&s, OPEN_LINKS, user).await, 1, "no replacement link is minted");
        assert_eq!(count(&s, INTENTS, user).await, 1, "no replacement intent is written");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0, "Notify never saw either request");
}

/// F13: a failed session purge stops the reset. SQL rolls back, so the old password still works
/// and no link exists; the reset then succeeds once the store recovers.
#[sqlx::test(migrations = false)]
async fn a_reset_whose_session_purge_fails_leaves_the_old_credential(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user_with_password("purge-failure@example.test", PASSWORD).await;
    s.tokens(&mut Jar::default(), user.login()).await;
    s.h.kv.set_failing_session_purges(true);
    let failed = command(&s, caller.user_id, user.user_id, "admin-password-resets").await;
    s.h.kv.set_failing_session_purges(false);
    assert_eq!(failed.status, 503);
    assert!(!failed.body.contains("claim"), "no credential detail in the error");
    assert!(!s.credential(user.user_id).await.unwrap().force_change);
    assert!(matches!(s.check(user.login(), PASSWORD).await, Check::Ok));
    assert_eq!(count(&s, OPEN_LINKS, user.user_id).await, 0);
    assert_eq!(count(&s, INTENTS, user.user_id).await, 0);
    assert_eq!(
        command(&s, caller.user_id, user.user_id, "admin-password-resets")
            .await
            .status,
        202
    );
}

/// F04: a SQL fault at each insert of a resend rolls every effect back together: the earlier
/// link stays the one usable link, and no new intent or outbox row survives.
#[sqlx::test(migrations = false)]
async fn a_sql_fault_after_any_command_insert_rolls_the_whole_command_back(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("command-rollback@example.test").await;
    let (first, token) = commanded(&s, caller.user_id, user.user_id, "user-invitations").await;
    let mut admin = s.tdb.admin().await;
    sqlx::query("CREATE FUNCTION identity.reject_command_fixture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'synthetic command persistence failure'; END $$")
        .execute(&mut admin).await.unwrap();
    drop(admin);
    for (table, create, remove) in [
        (
            "claim_link",
            "CREATE TRIGGER reject_command_fixture AFTER INSERT ON identity.claim_link FOR EACH ROW EXECUTE FUNCTION identity.reject_command_fixture()",
            "DROP TRIGGER reject_command_fixture ON identity.claim_link",
        ),
        (
            "delivery_intent",
            "CREATE TRIGGER reject_command_fixture AFTER INSERT ON identity.delivery_intent FOR EACH ROW EXECUTE FUNCTION identity.reject_command_fixture()",
            "DROP TRIGGER reject_command_fixture ON identity.delivery_intent",
        ),
        (
            "outbox",
            "CREATE TRIGGER reject_command_fixture AFTER INSERT ON identity.outbox FOR EACH ROW EXECUTE FUNCTION identity.reject_command_fixture()",
            "DROP TRIGGER reject_command_fixture ON identity.outbox",
        ),
    ] {
        let mut admin = s.tdb.admin().await;
        sqlx::query(create).execute(&mut admin).await.unwrap();
        drop(admin);
        let failed = command(&s, caller.user_id, user.user_id, "user-invitations").await;
        assert_eq!(failed.status, 503, "{table}");
        let mut admin = s.tdb.admin().await;
        sqlx::query(remove).execute(&mut admin).await.unwrap();
        let state: String = sqlx::query_scalar("SELECT state FROM identity.delivery_intent WHERE id=$1")
            .bind(first)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        drop(admin);
        assert_eq!(state, "PENDING", "{table}: the earlier intent is not superseded");
        assert_eq!(count(&s, OPEN_LINKS, user.user_id).await, 1, "{table}");
        assert_eq!(count(&s, INTENTS, user.user_id).await, 1, "{table}");
    }
    assert_eq!(
        s.claim(&token, NEW_PASSWORD).await.status,
        200,
        "the earlier link still redeems"
    );
}

/// F16: only this creation's own decision is progress. Polling, or another user's terminal
/// decision, does not materialize it; replay after the decision changes nothing.
#[sqlx::test(migrations = false)]
async fn only_the_exact_creation_decision_satisfies_a_work_poll(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let caller = fixture_command_manager(&s).await;
    s.h.core.automatic_policy_value(true);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let context = kn_nats::EventContext::default();
    let initiator = Initiator::Oidc {
        tenant_id: s.tenant,
        user_id: caller.user_id,
    };
    let user = s.user("paused-consumer@example.test").await;
    let unrelated = s.user("unrelated-marker@example.test").await;
    let trigger =
        core_creation_trigger_fixture(&s, user.user_id, Origin::RuntimeUser, initiator.clone(), deadline).await;
    let marker = core_creation_trigger_fixture(&s, unrelated.user_id, Origin::RuntimeUser, initiator, deadline).await;
    let path = format!("/{SLUG}/user-delivery-work/{}", trigger.operation());
    let work = "SELECT count(*) FROM identity.delivery_work WHERE tenant_id=$1 AND user_id=$2";
    for _ in 0..3 {
        assert_eq!(s.send("GET", &path, Some(caller.user_id), &[], None).await.status, 404);
    }
    assert_eq!(count(&s, work, user.user_id).await, 0, "GET materializes nothing");
    assert_eq!(
        crate::delivery::automatic::decide(&s.h.state, &marker, deadline, &context)
            .await
            .unwrap(),
        delivery::Decision::IntentCommitted
    );
    assert_eq!(
        s.send("GET", &path, Some(caller.user_id), &[], None).await.status,
        404,
        "another user's decision is not this work's progress"
    );
    for _ in 0..2 {
        assert_eq!(
            crate::delivery::automatic::decide(&s.h.state, &trigger, deadline, &context)
                .await
                .unwrap(),
            delivery::Decision::IntentCommitted
        );
    }
    assert_eq!(count(&s, work, user.user_id).await, 1);
    assert_eq!(count(&s, INTENTS, user.user_id).await, 1, "replay mints nothing");
    let answer = s.send("GET", &path, Some(caller.user_id), &[], None).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.json()["data"]["attributes"]["decision"], "INTENT_COMMITTED");
}

/// One retained work row for `user`, marked protected or not.
async fn work_row(s: &Stack, caller: Uuid, user: Uuid, protected: bool) -> Uuid {
    let scope = crate::store::scope(s.tenant_id());
    let mut tx = s.h.state.db.begin_tenant(&scope).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let _lock = crate::delivery::fence::lock(&mut tx, user, deadline).await.unwrap();
    let projection = core_identity_data::security::target(&mut tx, user)
        .await
        .unwrap()
        .unwrap();
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO identity.delivery_work (id,tenant_id,user_id,expected_generation,origin,credential_kind,actor_tenant_id,actor_user_id,protected_at_creation,updated_at) VALUES ($1,$2,$3,$4,'RUNTIME_USER','OIDC',$2,$5,$6,clock_timestamp())")
        .bind(id).bind(s.tenant).bind(user).bind(&projection.subject_generation).bind(caller).bind(protected).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    id
}

/// F17: authorization precedes disclosure on work reads, and missing facts fail closed.
#[sqlx::test(migrations = false)]
async fn work_reads_refuse_protected_and_unavailable_targets_and_never_change_scope(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let open = s.user("work-open@example.test").await;
    let held = s.user("work-protected@example.test").await;
    let visible = work_row(&s, caller.user_id, open.user_id, false).await;
    let protected = work_row(&s, caller.user_id, held.user_id, true).await;
    let read = |id: Uuid, query: String| {
        let path = format!("/{SLUG}/user-delivery-work/{id}{query}");
        let caller = caller.user_id;
        let s = &s;
        async move { s.send("GET", &path, Some(caller), &[], None).await }
    };
    assert_eq!(read(visible, String::new()).await.status, 200);
    let denied = read(protected, String::new()).await;
    assert_eq!(denied.status, 403, "the immutable classification is a floor");
    assert!(denied.json().get("data").is_none());
    assert!(!denied.body.contains(&held.user_id.to_string()), "no target disclosure");
    // A real id and a random id answer alike from a tenant the caller cannot select.
    let other = s.h.core.add_tenant("foreign-work");
    let foreign = format!("?tenantId={other}");
    let real = read(visible, foreign.clone()).await;
    let random = read(Uuid::now_v7(), foreign).await;
    assert_eq!(real.status, 403);
    assert_eq!(random.status, real.status, "possession of an id changes nothing");
    // The authorized lookup answered; an unavailable target fact is 503, never a default.
    s.h.core.fail_security_subjects(true);
    let unavailable = read(visible, String::new()).await;
    s.h.core.fail_security_subjects(false);
    assert_eq!(unavailable.status, 503);
    assert!(unavailable.json().get("data").is_none());
}

/// F01: A is bounded. A caller revoked while the command waits at its target observation still
/// commits that one admitted action; the next command needs fresh admission and is refused.
#[sqlx::test(migrations = false)]
async fn a_caller_revoked_after_admission_finishes_that_command_and_no_other(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("revoked-caller-target@example.test").await;
    let (entered, release) = s.h.core.pause_security_subject(user.user_id);
    let committing = command(&s, caller.user_id, user.user_id, "user-invitations");
    let revoking = async {
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        set_status(&s, caller.user_id, "INACTIVE").await;
        release.notify_one();
    };
    let (admitted, ()) = tokio::join!(committing, revoking);
    assert_eq!(
        admitted.status, 202,
        "the admitted action stays bounded to its own command"
    );
    let refused = command(&s, caller.user_id, user.user_id, "user-invitations").await;
    assert_eq!(refused.status, 401);
    assert_eq!(count(&s, INTENTS, user.user_id).await, 1, "no second intent");
}

/// F02: a target edit between the observation and B replans; the sealed request names the
/// current recipient, never the observed one.
#[sqlx::test(migrations = false)]
async fn a_target_edit_after_the_observation_replans_to_the_current_recipient(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("edited-before-fence@example.test").await;
    let (entered, release) = s.h.core.pause_security_subject(user.user_id);
    let committing = command(&s, caller.user_id, user.user_id, "user-invitations");
    let editing = async {
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let mut admin = s.tdb.admin().await;
        sqlx::query("UPDATE platform_user SET email='edited-after@example.test',updated_at=clock_timestamp() WHERE tenant_id=$1 AND id=$2")
            .bind(s.tenant).bind(user.user_id).execute(&mut admin).await.unwrap();
        drop(admin);
        release.notify_one();
    };
    let (answer, ()) = tokio::join!(committing, editing);
    assert_eq!(answer.status, 202);
    let id: Uuid = answer.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let scope = crate::store::scope(s.tenant_id());
    let mut tx = s.h.state.db.begin_tenant(&scope).await.unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    let request =
        s.h.state
            .delivery_key
            .open(intent.identity, intent.envelope.as_ref().unwrap(), 65536)
            .unwrap();
    tx.rollback().await.unwrap();
    let body: Value = serde_json::from_slice(request.bytes()).unwrap();
    assert_eq!(body["to"], "edited-after@example.test");
}

/// F03: a new incarnation (a restore) ends every outstanding link, with no credential written.
#[sqlx::test(migrations = false)]
async fn a_new_incarnation_invalidates_an_outstanding_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("restored-backup@example.test").await;
    let (_, token) = commanded(&s, caller.user_id, user.user_id, "user-invitations").await;
    let mut admin = s.tdb.admin().await;
    sqlx::query("SET session_replication_role=replica")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("UPDATE identity_tenant_security SET incarnation=gen_random_uuid() WHERE tenant_id=$1")
        .bind(s.tenant)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    assert_eq!(s.claim(&token, NEW_PASSWORD).await.status, 400);
    assert!(s.credential(user.user_id).await.is_none());
}

/// F10: two workers on one intent make the same logical request. Only the first passes the
/// durable dispatch marker, and a later retry repeats the identical bytes and key.
#[sqlx::test(migrations = false)]
async fn concurrent_workers_send_one_identical_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let bodies = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let message = Uuid::now_v7();
    let route = {
        let bodies = bodies.clone();
        axum::Router::new().route(
            "/internal/notify/send",
            axum::routing::post(move |body: axum::body::Bytes| {
                let bodies = bodies.clone();
                async move {
                    let replayed = {
                        let mut values = bodies.lock().unwrap();
                        values.push(body.to_vec());
                        values.len() > 1
                    };
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    (
                        axum::http::StatusCode::CREATED,
                        axum::Json(json!({"id":message,"status":"QUEUED","locale":"en","replayed":replayed})),
                    )
                }
            }),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move { axum::serve(listener, route).await.unwrap() });
    let notify = crate::delivery::notify::Client::new(base, Secret::new("synthetic-internal-token".into())).unwrap();
    let s = stack_with_notify(pool, connect, Vec::new(), false, None, Some(notify)).await;
    let caller = fixture_command_manager(&s).await;
    let user = s.user("two-workers@example.test").await;
    let (id, _) = commanded(&s, caller.user_id, user.user_id, "user-invitations").await;
    let attempt = || {
        crate::delivery::dispatch::attempt(
            &s.h.state,
            s.tenant_id(),
            id,
            tokio::time::Instant::now() + Duration::from_secs(10),
        )
    };
    let (first, second) = tokio::join!(attempt(), attempt());
    assert!(first.is_ok() && second.is_ok());
    let values = bodies.lock().unwrap().clone();
    assert!(!values.is_empty());
    assert!(values.iter().all(|body| *body == values[0]), "one logical request");
    let scope = crate::store::scope(s.tenant_id());
    let mut tx = s.h.state.db.begin_tenant(&scope).await.unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(intent.state, delivery::State::Accepted);
    assert_eq!(intent.message, Some(message));
    // Acceptance is recorded before erasure; the next pass over the intent erases.
    attempt().await.unwrap();
    let mut tx = s.h.state.db.begin_tenant(&scope).await.unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    let intent = delivery::intent(&mut tx, &lock, id, 65536).await.unwrap().unwrap();
    tx.rollback().await.unwrap();
    assert!(
        intent.envelope.is_none(),
        "confirmed acceptance erases the sealed bytes"
    );
}
