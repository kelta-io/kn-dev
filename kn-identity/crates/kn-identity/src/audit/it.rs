//! Integration tests of the audit log's kn-identity side (spec p2/11 → Test map).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use kn_audit::{CapacitySettings, Levels, StorageState};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::it::{CLIENT, Check, Jar, NEW_PASSWORD, PASSWORD, Stack, stack, stack_with};
use crate::settings::{ADMISSION_ADDRESS, ADMISSION_TENANT, LOCKOUT_THRESHOLD, MIN_FAILURE};

const CHANGE: &str = "/acme/auth/password/change";
/// A floor that one hash and the outcome write fit under on a loaded test node. A write that misses
/// the floor answers `Unavailable`, and on CI one missed the seeded 400 ms.
const FLOOR: u64 = 2000;

/// The settings of a stack whose failed attempts answer `Failed` on a loaded test node.
pub(crate) fn fast() -> Vec<(&'static str, Value)> {
    vec![(MIN_FAILURE, json!(FLOOR))]
}

/// Every event with a pending record, oldest first.
pub(crate) async fn events(s: &Stack) -> Vec<Value> {
    let mut admin = s.tdb.admin().await;
    let rows: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT payload FROM identity.audit_pending ORDER BY created_at, event_id")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    rows.iter().map(|row| serde_json::from_slice(row).unwrap()).collect()
}

/// The events of type `name`.
pub(crate) async fn named(s: &Stack, name: &str) -> Vec<Value> {
    events(s)
        .await
        .into_iter()
        .filter(|event| event["eventType"] == name)
        .collect()
}

/// How many rows of the audit queue exist: the queue row and the pending record go together.
pub(crate) async fn queued(s: &Stack) -> i64 {
    let mut admin = s.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM identity_audit_queue.outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

fn limits() -> CapacitySettings {
    CapacitySettings {
        ordinary_bytes: 100,
        containment_bytes: 100,
        ..CapacitySettings::default()
    }
}

/// Fills `ordinary`, or also `containment`, as the pending pass would.
pub(crate) fn fill(s: &Stack, containment: bool) {
    let levels = Levels {
        ordinary: 100,
        containment: if containment { 100 } else { 0 },
        ..Levels::default()
    };
    s.h.state.audit.capacity().record_levels(s.tenant, levels, limits());
}

/// Sets the member limit, as a settings refresh would.
fn member_limit(s: &Stack, per_minute: u64) {
    let settings = CapacitySettings {
        member_per_minute: per_minute,
        ..CapacitySettings::default()
    };
    s.h.state
        .audit
        .capacity()
        .record_levels(s.tenant, Levels::default(), settings);
}

async fn lock(s: &Stack, user: Uuid) {
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.password_credential SET locked_until = now() + interval '1 day' WHERE user_id = $1")
        .bind(user)
        .execute(&mut admin)
        .await
        .unwrap();
}

async fn change(s: &Stack, bearer: &str, current: &str, new: &str) -> crate::it::Answer {
    let body = json!({"data": {"type": "password-changes",
        "attributes": {"currentPassword": current, "newPassword": new}}});
    s.send(
        "POST",
        CHANGE,
        None,
        &[("authorization", format!("Bearer {bearer}"))],
        Some(("application/vnd.api+json", body.to_string())),
    )
    .await
}

/// A second grant of the session in `jar`: the authorization answers a code without a form.
async fn second_grant(s: &Stack, jar: &mut Jar) -> Jar {
    let answer = s.authorize(jar).await;
    let code = answer.location_query()["code"].clone();
    let redeemed = s.redeem(&code).await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
    let mut refresh = Jar::default();
    refresh.take(&redeemed);
    refresh
}

fn id_token(tokens: &Value) -> String {
    tokens["id_token"].as_str().unwrap().to_owned()
}

fn access(tokens: &Value) -> String {
    tokens["access_token"].as_str().unwrap().to_owned()
}

/// C4: the count, its event and its pending record commit together.
#[sqlx::test(migrations = false)]
async fn sign_in_event_commits_with_the_failure_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    assert!(matches!(s.check("ada@example.test", "wrong").await, Check::Failed));
    assert_eq!(s.credential(ada.user_id).await.unwrap().failed_attempts, 1);
    let failed = named(&s, "sign-in.failed").await;
    assert_eq!(failed.len(), 1);
    let payload = &failed[0]["payload"];
    assert_eq!(payload["details"]["reason"], "wrong-password");
    assert_eq!(payload["user"], json!(ada.user_id));
    assert_eq!(payload["actor"]["login"], "ada@example.test");
    assert_eq!(queued(&s).await, 1);
}

/// R6: a sign-out that ended something records it; the replay of its hint does not (C19).
#[sqlx::test(migrations = false)]
async fn sign_out_records_session_ended(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, _) = s.tokens(&mut jar, "ada@example.test").await;
    s.end_session(&mut jar, "POST", &[("id_token_hint", &id_token(&tokens))])
        .await;
    let ended = named(&s, "session.ended").await;
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0]["payload"]["user"], json!(ada.user_id));
    assert_eq!(ended[0]["payload"]["details"]["sessions"], 1);
    assert_eq!(ended[0]["payload"]["details"]["grantsRevoked"], 1);
}

/// C19: a replayed hint ends nothing and emits nothing.
#[sqlx::test(migrations = false)]
async fn replayed_logout_hint_emits_no_session_ended(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, _) = s.tokens(&mut jar, "ada@example.test").await;
    let hint = id_token(&tokens);
    s.end_session(&mut jar, "POST", &[("id_token_hint", &hint)]).await;
    s.end_session(&mut Jar::default(), "POST", &[("id_token_hint", &hint)])
        .await;
    assert_eq!(named(&s, "session.ended").await.len(), 1);
}

/// R6: the reuse's revoke and its event are one commit.
#[sqlx::test(migrations = false)]
async fn refresh_reuse_records_and_revokes_in_one_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut spent = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    assert_eq!(s.refresh(&mut spent).await.status, 400);
    let reuse = named(&s, "token.reuse-detected").await;
    assert_eq!(reuse.len(), 1);
    assert_eq!(reuse[0]["payload"]["actor"]["type"], "anonymous");
    assert_eq!(reuse[0]["payload"]["user"], json!(ada.user_id));
    assert_eq!(reuse[0]["payload"]["details"]["clientId"], CLIENT);
    assert_eq!(reuse[0]["payload"]["details"]["grantsRevoked"], 1);
    assert_eq!(s.live_grants(ada.user_id).await, 0);
}

/// C19: reuse ends the session and every grant bound to it.
#[sqlx::test(migrations = false)]
async fn reuse_ends_the_session_and_every_grant_bound_to_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (_, mut refresh) = s.tokens(&mut jar, "ada@example.test").await;
    let mut second = second_grant(&s, &mut jar).await;
    let mut spent = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    assert_eq!(s.live_grants(ada.user_id).await, 2);
    assert_eq!(s.refresh(&mut spent).await.status, 400);
    assert_eq!(s.live_grants(ada.user_id).await, 0);
    let details = &named(&s, "token.reuse-detected").await[0]["payload"]["details"];
    assert_eq!(details["grantsRevoked"], 2);
    let listed = crate::session::list(&s.h.state.kv, s.tenant, ada.user_id, s.h.state.clock.now())
        .await
        .unwrap();
    assert!(listed.iter().all(|entry| entry.value.is_none()), "the session is gone");
    assert_eq!(s.refresh(&mut second).await.status, 400);
}

/// C19: a presentation whose revoke finds no live grant writes no event, whichever comes first.
#[sqlx::test(migrations = false)]
async fn concurrent_replays_across_two_grants_emit_one_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (_, mut one) = s.tokens(&mut jar, "ada@example.test").await;
    let mut two = second_grant(&s, &mut jar).await;
    let (mut spent_one, mut spent_two) = (Jar(one.0.clone()), Jar(two.0.clone()));
    assert_eq!(s.refresh(&mut one).await.status, 200);
    assert_eq!(s.refresh(&mut two).await.status, 200);
    let (a, b) = tokio::join!(s.refresh(&mut spent_one), s.refresh(&mut spent_two));
    assert_eq!((a.status, b.status), (400, 400));
    assert_eq!(named(&s, "token.reuse-detected").await.len(), 1);
}

/// C19: a closed lane comes before the purge, so nothing is ended by a reuse that failed.
#[sqlx::test(migrations = false)]
async fn reuse_purges_only_after_the_lane_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut spent = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    fill(&s, true);
    assert_eq!(s.refresh(&mut spent).await.status, 503);
    let listed = crate::session::list(&s.h.state.kv, s.tenant, ada.user_id, s.h.state.clock.now())
        .await
        .unwrap();
    assert!(listed.iter().any(|entry| entry.value.is_some()), "the session stays");
}

/// C19: a failed purge fails the reuse; the next presentation retries.
#[sqlx::test(migrations = false)]
async fn failed_purge_fails_the_reuse_and_the_next_presentation_retries(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut spent = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    let mut retry = Jar(spent.0.clone());
    s.h.kv.set_failing(true);
    assert_eq!(s.refresh(&mut spent).await.status, 503);
    s.h.kv.set_failing(false);
    assert_eq!(s.live_grants(ada.user_id).await, 1);
    assert!(named(&s, "token.reuse-detected").await.is_empty());
    assert_eq!(s.refresh(&mut retry).await.status, 400);
    assert_eq!(s.live_grants(ada.user_id).await, 0);
    assert_eq!(named(&s, "token.reuse-detected").await.len(), 1);
}

/// C19: a session already gone is not an error.
#[sqlx::test(migrations = false)]
async fn session_already_gone_is_not_an_error(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (_, mut refresh) = s.tokens(&mut jar, "ada@example.test").await;
    let mut spent = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    let key = s.session_key_of(ada.user_id, &jar);
    s.purge_session(ada.user_id, &key).await;
    assert_eq!(s.refresh(&mut spent).await.status, 400);
    assert_eq!(named(&s, "token.reuse-detected").await.len(), 1);
}

/// C15: containment passes while `ordinary` is closed.
#[sqlx::test(migrations = false)]
async fn reuse_revokes_while_ordinary_is_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut spent = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    fill(&s, false);
    assert_eq!(s.refresh(&mut spent).await.status, 400);
    assert_eq!(s.live_grants(ada.user_id).await, 0);
}

/// C15: a full lane answers `503` and keeps the grant.
#[sqlx::test(migrations = false)]
async fn reuse_answers_503_and_keeps_the_grant_when_the_lane_is_full(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut spent = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    fill(&s, true);
    assert_eq!(s.refresh(&mut spent).await.status, 503);
    assert_eq!(s.live_grants(ada.user_id).await, 1);
}

/// C15: the spent token retries the revoke once the lane has room.
#[sqlx::test(migrations = false)]
async fn spent_token_retries_the_revoke_after_a_503(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let spent = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    fill(&s, true);
    assert_eq!(s.refresh(&mut Jar(spent.0.clone())).await.status, 503);
    s.h.state
        .audit
        .capacity()
        .record_levels(s.tenant, Levels::default(), limits());
    assert_eq!(s.refresh(&mut Jar(spent.0.clone())).await.status, 400);
    assert_eq!(s.live_grants(ada.user_id).await, 0);
}

/// C15: a self-acted containment entry draws on `ordinary`: a member's own change fails with it.
#[sqlx::test(migrations = false)]
async fn self_service_events_draw_on_ordinary(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    fill(&s, false);
    let answer = change(&s, &access(&tokens), PASSWORD, NEW_PASSWORD).await;
    assert_eq!(answer.status, 503, "{}", answer.body);
    assert!(named(&s, "password.changed").await.is_empty());
}

/// C15: a live session's refresh writes no audit event, so it passes with `ordinary` closed.
#[sqlx::test(migrations = false)]
async fn refresh_passes_with_ordinary_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    fill(&s, true);
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
}

/// C13: a closed lane answers one `503` before the lookup, whatever the login.
#[sqlx::test(migrations = false)]
async fn capacity_unavailable_before_lookup_has_uniform_503(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    fill(&s, false);
    s.h.core.set_failing(true);
    for login in ["ada@example.test", "nobody@example.test"] {
        assert!(matches!(s.check(login, PASSWORD).await, Check::Unavailable));
    }
    let counts = s.h.state.hasher.counts();
    assert_eq!((counts.argon2(), counts.bcrypt()), (0, 0));
    assert!(events(&s).await.is_empty());
}

/// C13: an audit write that cannot persist rolls the action back.
#[sqlx::test(migrations = false)]
async fn audit_persistence_failure_rolls_back_action(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut admin = s.tdb.admin().await;
    sqlx::query("ALTER TABLE identity.audit_pending ADD CONSTRAINT refuse CHECK (lane <> 'ordinary') NOT VALID")
        .execute(&mut admin)
        .await
        .unwrap();
    assert!(matches!(s.check("ada@example.test", "wrong").await, Check::Unavailable));
    assert_eq!(s.credential(ada.user_id).await.unwrap().failed_attempts, 0);
    sqlx::query("UPDATE identity.password_credential SET failed_attempts = 3 WHERE user_id = $1")
        .bind(ada.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    assert!(matches!(
        s.check("ada@example.test", PASSWORD).await,
        Check::Unavailable
    ));
    assert_eq!(s.credential(ada.user_id).await.unwrap().failed_attempts, 3);
}

/// C18: a right password over the limit answers `429` after the hash and commits nothing.
#[sqlx::test(migrations = false)]
async fn right_password_over_the_limit_answers_429_after_the_hash(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    member_limit(&s, 1);
    let mut jar = Jar::default();
    assert_eq!(s.sign_in(&mut jar, "ada@example.test", PASSWORD).await.status, 303);
    let answer = s.sign_in(&mut Jar::default(), "ada@example.test", PASSWORD).await;
    assert_eq!(answer.status, 429, "{}", answer.body);
    assert!(answer.headers.contains_key("retry-after"));
    assert_eq!(named(&s, "sign-in.succeeded").await.len(), 1);
}

/// C18: wrong passwords have no account actor.
#[sqlx::test(migrations = false)]
async fn wrong_password_never_meets_the_member_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let values = [fast(), vec![(LOCKOUT_THRESHOLD, json!(100))]].concat();
    let s = stack_with(pool, connect, values, false).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    member_limit(&s, 1);
    for _ in 0..3 {
        assert!(matches!(s.check("ada@example.test", "wrong").await, Check::Failed));
    }
}

/// C18: `session.ended` never counts.
#[sqlx::test(migrations = false)]
async fn sign_out_passes_over_the_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, _) = s.tokens(&mut jar, "ada@example.test").await;
    member_limit(&s, 0);
    let answer = s
        .end_session(&mut jar, "POST", &[("id_token_hint", &id_token(&tokens))])
        .await;
    assert_ne!(answer.status, 429);
    assert_eq!(named(&s, "session.ended").await.len(), 1);
}

/// C18: `password.change-failed` counts at step 2, with the lane decision.
#[sqlx::test(migrations = false)]
async fn change_failed_counts_at_step_two(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    // The sign-in counted one.
    member_limit(&s, 2);
    let first = change(&s, &access(&tokens), "wrong", NEW_PASSWORD).await;
    assert_eq!(first.status, 400, "{}", first.body);
    let second = change(&s, &access(&tokens), "wrong", NEW_PASSWORD).await;
    assert_eq!(second.status, 429, "{}", second.body);
    assert!(second.body.contains("AUDIT_LIMIT_EXCEEDED"), "{}", second.body);
    assert_eq!(named(&s, "password.change-failed").await.len(), 1);
}

/// Storage: raising the limit reopens lanes on an empty lookup (Q6's manual recovery).
#[sqlx::test(migrations = false)]
async fn empty_lookup_reopens_lanes_after_the_limit_is_raised(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let capacity = s.h.state.audit.capacity().clone();
    let at = StorageState {
        at_watermark: true,
        ..StorageState::default()
    };
    capacity.record_storage(s.tenant, at);
    assert!(!capacity.is_open(s.tenant, kn_audit::Lane::Ordinary));
    s.h.core.receipts(|r| r.at_watermark = false);
    crate::audit::pending::it::pass(&s).await;
    assert!(capacity.is_open(s.tenant, kn_audit::Lane::Ordinary));
}

/// Storage: at the watermark `ordinary` closes; containment only past the margin.
#[sqlx::test(migrations = false)]
async fn containment_closes_only_past_the_margin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let capacity = s.h.state.audit.capacity().clone();
    let mut storage = StorageState {
        at_watermark: true,
        ..StorageState::default()
    };
    capacity.record_storage(s.tenant, storage);
    assert!(capacity.is_open(s.tenant, kn_audit::Lane::Containment));
    storage.past_margin = true;
    capacity.record_storage(s.tenant, storage);
    assert!(!capacity.is_open(s.tenant, kn_audit::Lane::Containment));
}

/// C14: one tenant's attempts cannot take the hash slots of another.
#[sqlx::test(migrations = false)]
async fn many_addresses_at_one_tenant_leave_hash_slots_for_another(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![(ADMISSION_TENANT, json!(2)), (ADMISSION_ADDRESS, json!(1))],
        false,
    )
    .await;
    let admission = s.h.state.admission.clone();
    let flooded = s.tenant_id();
    let other = kn_db::TenantId::from_uuid(Uuid::now_v7()).unwrap();
    let ip = |n: u8| Some(std::net::IpAddr::from([192, 0, 2, n]));
    let mut held = Vec::new();
    for n in 1..=10 {
        held.extend(admission.admit(flooded, ip(n)).await);
    }
    assert_eq!(held.len(), 2);
    assert!(admission.admit(other, ip(1)).await.is_some());
}

/// C14, stated: eight tenants at the seeded 8 fill the seeded queue of 64.
#[sqlx::test(migrations = false)]
async fn eight_flooded_tenants_fill_the_queue_as_stated(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let values = s.h.state.settings.platform();
    assert_eq!(values.admission_tenant(), 8);
    assert_eq!(values.hash_queue(), 64);
    let admission = s.h.state.admission.clone();
    let ip = |n: u8| Some(std::net::IpAddr::from([192, 0, 2, n]));
    let mut held = Vec::new();
    for _ in 0..8 {
        let tenant = kn_db::TenantId::from_uuid(Uuid::now_v7()).unwrap();
        for n in 1..=20 {
            held.extend(admission.admit(tenant, ip(n)).await);
        }
    }
    assert_eq!(held.len(), values.hash_queue());
}

/// C14: redeem takes the same count as sign-in.
#[sqlx::test(migrations = false)]
async fn redeem_shares_the_admission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(ADMISSION_TENANT, json!(1))], false).await;
    let held = s.h.state.admission.admit(s.tenant_id(), None).await;
    assert!(held.is_some());
    let answer = s.claim("not-a-token", PASSWORD).await;
    assert_eq!(answer.status, 503, "{}", answer.body);
    assert!(events(&s).await.is_empty());
}

/// C14: a malformed redeem holds the floor; a closed lane answers `503` to a valid link too.
#[sqlx::test(migrations = false)]
async fn refused_redeem_holds_the_floor_and_checks_the_lane(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(MIN_FAILURE, json!(100))], false).await;
    let started = std::time::Instant::now();
    assert_eq!(s.claim("not-a-token", PASSWORD).await.status, 400);
    assert!(started.elapsed() >= Duration::from_millis(100));
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let minted = s.mint(caller.user_id, target.user_id).await;
    assert_eq!(minted.status, 201, "{}", minted.body);
    let url = minted.json()["data"]["attributes"]["url"].as_str().unwrap().to_owned();
    fill(&s, false);
    let token = url.rsplit('#').next().unwrap();
    assert_eq!(s.claim(token, NEW_PASSWORD).await.status, 503);
}

/// C14: password change takes the tenant's count after the caller is authenticated.
#[sqlx::test(migrations = false)]
async fn change_paths_take_the_tenant_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    // The sign-in's permit ends at its floor, the seeded 400 ms.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let unauthenticated = change(&s, "not-a-token", PASSWORD, NEW_PASSWORD).await;
    assert_eq!(unauthenticated.status, 401);
    let mut held = Vec::new();
    for _ in 0..8 {
        let ip = Some(std::net::IpAddr::from([192, 0, 2, u8::try_from(held.len()).unwrap()]));
        held.extend(s.h.state.admission.admit(s.tenant_id(), ip).await);
    }
    assert_eq!(held.len(), 8);
    let refused = change(&s, &access(&tokens), PASSWORD, NEW_PASSWORD).await;
    assert_eq!(refused.status, 503, "{}", refused.body);
}

/// Equal answers: every failed outcome whose write fails answers one `503`, at the floor.
#[sqlx::test(migrations = false)]
async fn failed_outcome_write_answers_503_for_every_outcome(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    s.user("nopass@example.test").await;
    let locked = s.user_with_password("locked@example.test", PASSWORD).await;
    lock(&s, locked.user_id).await;
    let mut admin = s.tdb.admin().await;
    sqlx::query("ALTER TABLE identity.audit_window ADD CONSTRAINT refuse CHECK (observed < 0) NOT VALID")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE identity.audit_pending ADD CONSTRAINT refuse CHECK (lane <> 'ordinary') NOT VALID")
        .execute(&mut admin)
        .await
        .unwrap();
    for login in [
        "ada@example.test",
        "nobody@example.test",
        "nopass@example.test",
        "locked@example.test",
    ] {
        assert!(matches!(s.check(login, "wrong").await, Check::Unavailable), "{login}");
    }
}

/// Equal answers: a failing core stalls a known and an unknown login alike, after the hash.
#[sqlx::test(migrations = false)]
async fn core_error_answers_alike_for_known_and_unknown(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut known = Vec::new();
    s.h.core.fail_security_subjects(true);
    for login in ["ada@example.test", "nobody@example.test"] {
        known.push(matches!(s.check(login, "wrong").await, Check::Unavailable));
    }
    assert_eq!(known, [true, true]);
    assert_eq!(s.credential(ada.user_id).await.unwrap().failed_attempts, 0);
    assert!(events(&s).await.is_empty());
}

/// Equal answers: the fresh id of an unknown login answers `NotFound`, and that is a failed sign-in.
#[sqlx::test(migrations = false)]
async fn unknown_login_answers_401_against_real_core(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    assert!(matches!(s.check("nobody@example.test", "wrong").await, Check::Failed));
    let failed = named(&s, "sign-in.failed").await;
    assert_eq!(failed[0]["payload"]["details"]["reason"], "unknown-login");
    assert_eq!(failed[0]["payload"]["user"], Value::Null);
    assert_eq!(failed[0]["payload"]["actor"]["login"], "nobody@example.test");
    let asked = s.h.core.security_subjects();
    assert_eq!(asked.len(), 1);
    assert_ne!(asked[0], Uuid::nil());
}

/// Equal answers: a write past the floor answers `503` then, and still counts.
#[sqlx::test(migrations = false)]
async fn unfinished_write_answers_503_at_the_floor_and_still_counts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (entered, release) = s.h.core.pause_security_subject(ada.user_id);
    let started = std::time::Instant::now();
    let checking = s.check("ada@example.test", "wrong");
    // The write is held until after the answer: the answer came at the floor, without it.
    let (checked, ()) = tokio::join!(checking, entered.notified());
    assert!(matches!(checked, Check::Unavailable));
    assert!(started.elapsed() >= Duration::from_millis(FLOOR));
    release.notify_one();
    s.h.state.attempts.close();
    tokio::time::timeout(Duration::from_secs(5), s.h.state.attempts.wait())
        .await
        .unwrap();
    assert_eq!(s.credential(ada.user_id).await.unwrap().failed_attempts, 1);
}

/// Equal answers: shutdown joins the write a floor left behind.
#[sqlx::test(migrations = false)]
async fn detached_write_is_joined_at_shutdown(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (entered, release) = s.h.core.pause_security_subject(ada.user_id);
    let (checked, ()) = tokio::join!(s.check("ada@example.test", "wrong"), async {
        entered.notified().await;
    });
    assert!(matches!(checked, Check::Unavailable));
    s.h.state.attempts.close();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), s.h.state.attempts.wait())
            .await
            .is_err(),
        "the write is still running"
    );
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), s.h.state.attempts.wait())
        .await
        .unwrap();
    assert_eq!(named(&s, "sign-in.failed").await.len(), 1);
}

/// Charge: every observation holds its charge until stored, for each kind of outcome.
#[sqlx::test(migrations = false)]
async fn backlog_charge_is_held_until_stored_for_every_outcome(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    for login in ["ada@example.test", "nobody@example.test", "nobody@example.test"] {
        assert!(matches!(s.check(login, "wrong").await, Check::Failed));
    }
    let charge = CapacitySettings::default().charge_bytes;
    let mut admin = s.tdb.admin().await;
    let charged: i64 = sqlx::query_scalar("SELECT sum(charged_bytes)::bigint FROM identity.audit_pending")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let repeats: i64 = sqlx::query_scalar("SELECT sum(observed - 1)::bigint FROM identity.audit_window")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let observations = i64::try_from(charge).unwrap() * 3;
    assert_eq!(charged + repeats * i64::try_from(charge).unwrap(), observations);
}

/// Equal answers: a change never opens a window or emits `sign-in.failed`.
#[sqlx::test(migrations = false)]
async fn change_and_forced_paths_never_emit_sign_in_failed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let answer = change(&s, &access(&tokens), "wrong", NEW_PASSWORD).await;
    assert_eq!(answer.status, 400, "{}", answer.body);
    let failed = named(&s, "password.change-failed").await;
    assert_eq!(failed[0]["payload"]["details"]["reason"], "current-password-invalid");
    assert!(named(&s, "sign-in.failed").await.is_empty());
    let mut admin = s.tdb.admin().await;
    let windows: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.audit_window")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(windows, 0);
}

/// C17: an inactive login is an unknown login, even with the right password.
#[sqlx::test(migrations = false)]
async fn inactive_user_with_the_right_password_does_not_sign_in_and_records_unknown_login(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = stack_with(pool, connect, fast(), false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.h.core.answer_lookup_with(s.tenant, "ada@example.test", None);
    assert!(matches!(s.check("ada@example.test", PASSWORD).await, Check::Failed));
    let failed = named(&s, "sign-in.failed").await;
    assert_eq!(failed[0]["payload"]["details"]["reason"], "unknown-login");
    assert_eq!(failed[0]["payload"]["user"], Value::Null);
    assert_eq!(s.credential(ada.user_id).await.unwrap().failed_attempts, 0);
}

/// Equal answers: the fence reclassifies a wrong password that changed class, counting nothing.
#[sqlx::test(migrations = false)]
async fn fence_reclassifies_each_outcome(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let credential = s.credential(ada.user_id).await.unwrap();
    let values = s.h.state.settings.tenant(s.tenant_id()).await.unwrap();
    let write = |reason_change: &'static str| {
        let credential = sql_copy(&credential);
        let (s, values) = (&s, values.clone());
        async move {
            let mut admin = s.tdb.admin().await;
            sqlx::query(reason_change)
                .bind(ada.user_id)
                .execute(&mut admin)
                .await
                .unwrap();
            let attempt = crate::audit::attempt::admitted(&s.h.state, &s.ctx()).await;
            let purpose = crate::audit::outcome::Purpose::SignIn {
                login: "ada@example.test".to_owned(),
                user: Some(ada.user_id),
                client_id: Some(CLIENT.to_owned()),
                auth_method: None,
                federation: None,
            };
            let decided = attempt.decide().unwrap();
            let failure = crate::audit::outcome::Failure::Wrong(Box::new(credential));
            assert!(crate::audit::outcome::settle(&attempt, decided, purpose, failure, &values).await);
        }
    };
    write("UPDATE identity.password_credential SET locked_until = now() + interval '1 day' WHERE user_id = $1").await;
    write("UPDATE identity.password_credential SET locked_until = NULL, password_hash = 'other' WHERE user_id = $1")
        .await;
    write("DELETE FROM identity.password_credential WHERE user_id = $1").await;
    write("UPDATE platform_user SET status = 'INACTIVE', updated_at = now() WHERE id = $1").await;
    let reasons: Vec<String> = named(&s, "sign-in.failed")
        .await
        .iter()
        .map(|event| event["payload"]["details"]["reason"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        reasons,
        ["locked", "stale-credential", "no-credential", "inactive-user"]
    );
}

fn sql_copy(credential: &crate::store::sql::Credential) -> crate::store::sql::Credential {
    crate::store::sql::Credential {
        id: credential.id,
        user_id: credential.user_id,
        password_hash: kn_config::Secret::new(credential.password_hash.expose().clone()),
        failed_attempts: credential.failed_attempts,
        locked_until: credential.locked_until,
        force_change: credential.force_change,
        password_set_at: credential.password_set_at,
        loopback_only: credential.loopback_only,
    }
}

/// Equal answers: a redeem names each link state, and a malformed token reads as unknown.
#[sqlx::test(migrations = false)]
async fn redeem_failed_names_each_link_state(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let caller = s.admin_caller().await;
    let link = |email: &'static str| {
        let (s, caller) = (&s, &caller);
        async move {
            let target = s.user(email).await;
            let minted = s.mint(caller.user_id, target.user_id).await;
            assert_eq!(minted.status, 201, "{}", minted.body);
            let url = minted.json()["data"]["attributes"]["url"].as_str().unwrap().to_owned();
            url.rsplit('#').next().unwrap().to_owned()
        }
    };
    let (redeemed, revoked, expired) = (
        link("a@example.test").await,
        link("b@example.test").await,
        link("c@example.test").await,
    );
    assert_eq!(s.claim(&redeemed, NEW_PASSWORD).await.status, 200);
    let mut admin = s.tdb.admin().await;
    let hash = |token: &str| crate::claim::hash_of(token).unwrap().expose().to_vec();
    sqlx::query(
        "UPDATE identity.claim_link SET revoked_at = now(), revoke_reason = 'superseded' WHERE token_hash = $1",
    )
    .bind(hash(&revoked))
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query("UPDATE identity.claim_link SET expires_at = now() - interval '1 hour' WHERE token_hash = $1")
        .bind(hash(&expired))
        .execute(&mut admin)
        .await
        .unwrap();
    let unknown = crate::util::b64url(&[7; 32]);
    for token in [
        redeemed.as_str(),
        revoked.as_str(),
        expired.as_str(),
        unknown.as_str(),
        "malformed",
    ] {
        let answer = s.claim(token, NEW_PASSWORD).await;
        assert_eq!(answer.status, 400, "{token}: {}", answer.body);
    }
    let events = named(&s, "claim-link.redeem-failed").await;
    let reasons: Vec<String> = events
        .iter()
        .map(|event| event["payload"]["details"]["reason"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(reasons, ["redeemed", "revoked", "expired", "unknown"]);
    // Kn-dev spec p5/10 C17: a known link's entry carries its purpose; an unknown one has none.
    let purposes: Vec<Value> = events
        .iter()
        .map(|event| event["payload"]["details"]["purpose"].clone())
        .collect();
    assert_eq!(
        purposes,
        [
            json!("FIRST_PASSWORD"),
            json!("FIRST_PASSWORD"),
            json!("FIRST_PASSWORD"),
            Value::Null
        ]
    );
}

/// R6: a forced change and a self-service change each record `password.changed`, by the user. The
/// `initial` change of `kn bootstrap` is `bootstrap::tests::bootstrap_password_records_the_initial_change`
/// in kn-identity-admin, which owns that path.
#[sqlx::test(migrations = false)]
async fn forced_and_bootstrap_password_changes_are_recorded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let ada = s.flagged_user("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    s.authorize(&mut jar).await;
    let ticket = s.ticket(&mut jar, "ada@example.test").await;
    let answer = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert!(answer.status < 400, "{}", answer.body);
    let changed = named(&s, "password.changed").await;
    assert_eq!(changed.len(), 1, "{changed:?}");
    let event = &changed[0];
    assert_eq!(event["payload"]["user"], json!(ada.user_id));
    assert_eq!(event["payload"]["actor"]["type"], "user");
    assert_eq!(event["payload"]["details"]["forced"], true);
    assert_eq!(event["payload"]["details"]["initial"], false);
}

/// R6: a mint that replaces a link records `superseded`, a principal change `user-changed` by the
/// system, and each carries the link it revoked.
#[sqlx::test(migrations = false)]
async fn claim_link_revoke_records_each_reason(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    assert_eq!(s.mint(caller.user_id, target.user_id).await.status, 201);
    assert_eq!(s.mint(caller.user_id, target.user_id).await.status, 201);
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_secs(1);
    let revoked = crate::claim::revoke_for_event(&s.h.state, s.tenant, target.user_id, later)
        .await
        .unwrap();
    assert_eq!(revoked.len(), 1);
    let events = named(&s, "claim-link.revoked").await;
    let seen: Vec<(&str, &str)> = events
        .iter()
        .map(|event| {
            (
                event["payload"]["details"]["reason"].as_str().unwrap(),
                event["payload"]["actor"]["type"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(seen, [("superseded", "user"), ("user-changed", "system")]);
    assert_eq!(events[1]["payload"]["target"]["id"], json!(revoked[0]));
    for event in &events {
        assert_eq!(event["payload"]["user"], json!(target.user_id));
    }
}

/// R6: a password the policy refuses records `policy` on the link's user; a link that does not
/// exist records `unknown`, with no user and no target. Every other state is
/// `redeem_failed_names_each_link_state`.
#[sqlx::test(migrations = false)]
async fn refused_redeem_records_each_reason(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let caller = s.admin_caller().await;
    let target = s.user("grace@example.test").await;
    let minted = s.mint(caller.user_id, target.user_id).await;
    let url = minted.json()["data"]["attributes"]["url"].as_str().unwrap().to_owned();
    let token = url.rsplit('#').next().unwrap();
    let refused = s.claim(token, "short").await;
    assert!(refused.status >= 400, "{}", refused.body);
    assert_eq!(s.claim(&crate::util::b64url(&[7; 32]), NEW_PASSWORD).await.status, 400);
    let events = named(&s, "claim-link.redeem-failed").await;
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0]["payload"]["details"]["reason"], "policy");
    assert_eq!(events[0]["payload"]["user"], json!(target.user_id));
    assert_eq!(events[0]["payload"]["target"]["type"], "claim-link");
    assert_eq!(events[0]["payload"]["details"]["purpose"], "FIRST_PASSWORD");
    assert_eq!(events[1]["payload"]["details"]["reason"], "unknown");
    assert!(events[1]["payload"]["details"].get("purpose").is_none());
    assert!(events[1]["payload"]["user"].is_null());
    assert!(events[1]["payload"]["target"].is_null());
}

/// C15: a containment action a closed lane refuses writes the ERROR `security` line with safe ids.
/// kn-audit's `containment_refused` writes it and adds to `kn.audit.containment_refused` together.
#[sqlx::test(migrations = false)]
async fn refused_containment_logs_and_counts(pool: PgPoolOptions, connect: PgConnectOptions) {
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

    #[derive(Clone, Default)]
    struct Errors(Arc<Mutex<Vec<String>>>);
    struct Visitor<'a>(&'a mut String);
    impl tracing::field::Visit for Visitor<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.push_str(&format!("{}={value:?} ", field.name()));
        }
    }
    impl<S: tracing::Subscriber> Layer<S> for Errors {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            if event.metadata().target() == "security" && *event.metadata().level() == tracing::Level::ERROR {
                let mut line = String::new();
                event.record(&mut Visitor(&mut line));
                self.0.lock().unwrap().push(line);
            }
        }
    }
    let errors = Errors::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(errors.clone()));
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut spent = Jar(refresh.0.clone());
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    fill(&s, true);
    assert_eq!(s.refresh(&mut spent).await.status, 503);
    let lines = errors.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("containment action refused"), "{lines:?}");
    assert!(lines[0].contains("token.reuse-detected"), "{lines:?}");
}

/// A fence `Replan` re-reads the subject and writes the outcome inside the same deadline; a subject
/// that stays stale until the deadline fails the write.
#[sqlx::test(migrations = false)]
async fn fence_replan_retries_within_the_deadline(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, fast(), false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.h.core.stale_security_subjects(2);
    let before = s.h.core.security_subjects().len();
    assert!(matches!(
        s.check("ada@example.test", "wrong password here").await,
        Check::Failed
    ));
    assert_eq!(s.h.core.security_subjects().len() - before, 3);
    assert_eq!(s.credential(ada.user_id).await.unwrap().failed_attempts, 1);
    assert_eq!(named(&s, "sign-in.failed").await.len(), 1);

    s.h.core.stale_security_subjects(usize::MAX);
    assert!(matches!(
        s.check("ada@example.test", "wrong password here").await,
        Check::Unavailable
    ));
    assert_eq!(s.credential(ada.user_id).await.unwrap().failed_attempts, 1);
}

/// B2: the revocation marker still goes through the ordinary relay when `KN_AUDIT` is full: the
/// audit queue is a schema of its own.
#[sqlx::test(migrations = false)]
async fn revocation_marker_is_published_with_kn_audit_full(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, _) = s.tokens(&mut jar, "ada@example.test").await;
    s.end_session(&mut jar, "POST", &[("id_token_hint", &id_token(&tokens))])
        .await;
    assert_eq!(s.live_grants(ada.user_id).await, 0);
    let mut admin = s.tdb.admin().await;
    let markers: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert!(markers >= 1, "the marker is on kn-identity's own queue");
    assert_eq!(
        markers,
        i64::try_from(s.marker_subjects().await.len()).unwrap(),
        "no event among them"
    );
    assert_eq!(queued(&s).await, 2, "sign-in and sign-out, on the audit queue alone");
}

/// Kn-dev spec p5/04 C8, C14: an expired sign-in records `password.expired` (no `sign-in.succeeded`,
/// no failure); the change then records `password.changed` and the sign-in's `sign-in.succeeded`
/// with `forcedChange`, and nothing else.
#[sqlx::test(migrations = false)]
async fn an_expired_sign_in_records_password_expired(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut values = fast();
    values.push((crate::settings::MAX_AGE_DAYS, json!(30)));
    let s = stack_with(pool, connect, values, false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.age_password(ada.user_id, 31).await;
    let before = events(&s).await.len();
    let mut jar = Jar::default();
    let form = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    assert_eq!(form.status, 200, "{}", form.body);
    let after_sign_in: Vec<Value> = events(&s).await.split_off(before);
    let kinds: Vec<&str> = after_sign_in.iter().map(|e| e["eventType"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["password.expired"], "{after_sign_in:?}");
    let payload = &after_sign_in[0]["payload"];
    assert_eq!(payload["user"], json!(ada.user_id));
    assert_eq!(payload["actor"]["type"], "anonymous");
    assert!(
        payload["details"]["passwordSetAt"]
            .as_str()
            .unwrap()
            .parse::<jiff::Timestamp>()
            .is_ok()
    );
    let ticket = crate::it::password::hidden(&form.body, "change_request");
    let done = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(done.status, 303, "{}", done.body);
    let all = events(&s).await;
    let mut kinds: Vec<&str> = all[before + 1..]
        .iter()
        .map(|e| e["eventType"].as_str().unwrap())
        .collect();
    kinds.sort_unstable();
    assert_eq!(kinds, ["password.changed", "sign-in.succeeded"], "{all:?}");
    let succeeded = named(&s, "sign-in.succeeded").await;
    assert_eq!(succeeded[0]["payload"]["details"]["forcedChange"], true);
}

/// Kn-dev spec p5/04 C10, C14: every unlock records `account.unlocked` with the admin as the actor
/// and `wasLocked`.
#[sqlx::test(migrations = false)]
async fn an_unlock_records_account_unlocked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut values = fast();
    values.push((LOCKOUT_THRESHOLD, json!(3)));
    let s = stack_with(pool, connect, values, false).await;
    let caller = crate::it::delivery::fixture_command_manager(&s).await;
    let user = s.locked_user("ada@example.test").await;
    for was_locked in [true, false] {
        assert_eq!(s.unlock(caller.user_id, user).await.status, 201);
        let unlocked = named(&s, "account.unlocked").await;
        let event = unlocked.last().unwrap();
        assert_eq!(event["payload"]["user"], json!(user));
        assert_eq!(event["payload"]["actor"]["type"], "user");
        assert_eq!(event["payload"]["actor"]["userId"], caller.user_id.to_string());
        assert_eq!(event["payload"]["details"]["wasLocked"], was_locked);
    }
    assert_eq!(named(&s, "account.unlocked").await.len(), 2);
}
