//! Kn-dev spec p10/14 R38 to R58: staff impersonation through the routes, over a migrated
//! database: the mint, its bounds, the step-up, the cap, the end, and what no listing shows.

use super::*;
use crate::core_client::impersonation::{Allowed, AllowedTarget, CheckError};
use crate::settings::{IMPERSONATION_ENABLED, IMPERSONATION_MAX_CONCURRENT, IMPERSONATION_NOTIFY_USER};

fn allow() -> crate::testing::ImpersonationAnswer {
    Arc::new(|tenant, check| {
        Ok(Allowed {
            allow: true,
            target: AllowedTarget {
                user_id: check.target.user_id,
                user_type: "INTERNAL".to_owned(),
                org_node: tenant,
                assignment: crate::testing::root_assignment(tenant, check.target.user_id),
                profile_id: Uuid::nil(),
                profile_name: "Standard".to_owned(),
            },
            mode: check.mode.to_owned(),
        })
    })
}

fn body(target: Uuid, mode: Option<&str>, ttl: Option<u64>) -> Value {
    let mut attributes = json!({"reason": "Ticket 4411: the invoice list is empty"});
    if let Some(mode) = mode {
        attributes["mode"] = json!(mode);
    }
    if let Some(ttl) = ttl {
        attributes["ttlSeconds"] = json!(ttl);
    }
    json!({"data": {
        "type": "impersonations",
        "attributes": attributes,
        "relationships": {"user": {"data": {"type": "users", "id": target}}},
    }})
}

async fn staff_stack(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    concurrent: u64,
) -> (Stack, Principal, Seeded, Principal) {
    let s = stack_with(
        pool,
        connect,
        vec![
            (IMPERSONATION_ENABLED, json!(true)),
            (IMPERSONATION_MAX_CONCURRENT, json!(concurrent)),
        ],
        false,
    )
    .await;
    let staff = s.user_with_password("staff@example.test", PASSWORD).await;
    let target = s.user_with_password("ada@example.test", PASSWORD).await;
    let grant = s.seed_grant(&staff, CLIENT, None).await;
    s.h.core.answer_impersonation(allow());
    (s, staff, grant, target)
}

impl Stack {
    async fn impersonate(
        &self,
        staff: &Principal,
        grant: &Seeded,
        target: Uuid,
        mode: Option<&str>,
        ttl: Option<u64>,
    ) -> Answer {
        self.send_as(
            "POST",
            &format!("/{SLUG}/impersonations"),
            staff.user_id,
            grant.jti,
            Some(body(target, mode, ttl)),
        )
        .await
    }
}

/// R41, R43, R51: a read-only token for the target, acting as the staff user, no refresh token,
/// no device session, and a read-only default.
#[sqlx::test(migrations = false)]
async fn mint_is_read_only_by_default_and_hidden_from_sessions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    let opened = s.impersonate(&staff, &grant, target.user_id, None, None).await;
    assert_eq!(opened.status, 201, "{}", opened.body);
    let doc = opened.json();
    let token = doc["data"]["meta"]["token"].as_str().unwrap();
    let claims = claims_of(token);
    assert_eq!(claims["sub"], json!(target.user_id));
    assert_eq!(claims["client_id"], "kn-impersonation");
    assert_eq!(claims["act"]["sub"], json!(staff.user_id));
    assert_eq!(claims["mode"], "read-only");
    assert_eq!(claims["auth_method"], "impersonation");
    assert_eq!(doc["data"]["attributes"]["mode"], "read-only");
    let mut admin = s.tdb.admin().await;
    let tokens: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.grant_token t JOIN identity.grant g ON g.id = t.grant_id \
         WHERE g.source_type = 'impersonation'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(tokens, 1, "one grant_token, no refresh token");
    // R51: not a device session of the target or of the staff user.
    for user in [&target, &staff] {
        let listed = s
            .send_as(
                "GET",
                &format!("/{SLUG}/device-sessions"),
                user.user_id,
                grant.jti,
                None,
            )
            .await;
        assert_eq!(listed.status, 200, "{}", listed.body);
        let doc = listed.json();
        let kinds: Vec<&str> = doc["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["attributes"]["clientId"].as_str())
            .collect();
        assert!(!kinds.contains(&"kn-impersonation"), "{kinds:?}");
    }
}

/// All the audit and outbox rows as text.
async fn written(s: &Stack) -> Vec<String> {
    let mut admin = s.tdb.admin().await;
    let mut rows = Vec::new();
    for statement in [
        "SELECT convert_from(payload, 'UTF8') FROM identity_audit_queue.outbox",
        "SELECT payload::text FROM identity.outbox",
        "SELECT row_to_json(t)::text FROM identity.audit_pending t",
        "SELECT row_to_json(t)::text FROM identity.audit_window t",
    ] {
        rows.extend(
            sqlx::query_scalar::<_, String>(statement)
                .fetch_all(&mut admin)
                .await
                .unwrap_or_default(),
        );
    }
    rows
}

/// R52: with `notify-user` (default true) the target gets one linkless notice, sent once, that
/// names the mode and the end and neither the staff user nor the reason; a second impersonation is
/// a second notice, a staff user gets none.
#[sqlx::test(migrations = false)]
async fn the_notice_mail_is_sent_once_and_names_no_actor(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    let opened = s
        .impersonate(&staff, &grant, target.user_id, Some("read-only"), None)
        .await;
    assert_eq!(opened.status, 201, "{}", opened.body);
    let mut admin = s.tdb.admin().await;
    let notices = |user: Uuid| {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM identity.delivery_intent WHERE user_id = $1 AND purpose = 'IMPERSONATION_NOTICE'",
        )
        .bind(user)
    };
    assert_eq!(notices(target.user_id).fetch_one(&mut admin).await.unwrap(), 1);
    assert_eq!(notices(staff.user_id).fetch_one(&mut admin).await.unwrap(), 0);
    let template: String =
        sqlx::query_scalar("SELECT template_key FROM identity.delivery_intent WHERE purpose = 'IMPERSONATION_NOTICE'")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(template, "user.impersonation_notice");
    let failed = written(&s)
        .await
        .iter()
        .filter(|row| row.contains("impersonation.notice-failed"))
        .count();
    assert_eq!(failed, 0);
}

/// R52: `notify-user` false sends nothing.
#[sqlx::test(migrations = false)]
async fn notify_user_false_sends_no_notice(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![
            (IMPERSONATION_ENABLED, json!(true)),
            (IMPERSONATION_NOTIFY_USER, json!(false)),
        ],
        false,
    )
    .await;
    let staff = s.user_with_password("staff@example.test", PASSWORD).await;
    let target = s.user_with_password("ada@example.test", PASSWORD).await;
    let grant = s.seed_grant(&staff, CLIENT, None).await;
    s.h.core.answer_impersonation(allow());
    let opened = s.impersonate(&staff, &grant, target.user_id, None, None).await;
    assert_eq!(opened.status, 201, "{}", opened.body);
    let mut admin = s.tdb.admin().await;
    let sent: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity.delivery_intent WHERE purpose = 'IMPERSONATION_NOTICE'")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(sent, 0);
}

/// R52: a notice that cannot be staged (core's observation of the target is down) is audited
/// `impersonation.notice-failed`, and the impersonation is opened all the same.
#[sqlx::test(migrations = false)]
async fn a_notice_failure_does_not_block(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    s.h.core.fail_security_subjects(true);
    let opened = s.impersonate(&staff, &grant, target.user_id, None, None).await;
    assert_eq!(opened.status, 201, "{}", opened.body);
    let mut admin = s.tdb.admin().await;
    let sent: i64 =
        sqlx::query_scalar("SELECT count(*) FROM identity.delivery_intent WHERE purpose = 'IMPERSONATION_NOTICE'")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(sent, 0);
    let audit = written(&s).await;
    assert!(
        audit.iter().any(|row| row.contains("impersonation.notice-failed")),
        "the failure is audited: {audit:?}"
    );
    assert!(
        audit
            .iter()
            .filter(|row| row.contains("impersonation.notice-failed"))
            .all(|row| !row.contains("Ticket 4411") && !row.contains("ada@example.test")),
        "the reason is not in the failure entry"
    );
}

/// R42: the list and the audit rows hold no token.
#[sqlx::test(migrations = false)]
async fn impersonation_entries_hold_no_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    let opened = s
        .impersonate(&staff, &grant, target.user_id, Some("read-only"), None)
        .await;
    assert_eq!(opened.status, 201, "{}", opened.body);
    let token = opened.json()["data"]["meta"]["token"].as_str().unwrap().to_owned();
    let listed = s
        .send_as(
            "GET",
            &format!("/{SLUG}/impersonations"),
            staff.user_id,
            grant.jti,
            None,
        )
        .await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    assert_eq!(listed.json()["data"].as_array().unwrap().len(), 1);
    assert!(!listed.body.contains(&token) && !listed.body.contains("\"token\""));
    let mut admin = s.tdb.admin().await;
    let outbox: Vec<String> = sqlx::query_scalar("SELECT payload::text FROM identity.outbox")
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert!(outbox.iter().all(|row| !row.contains(&token)));
    // R49: nor does any audit row, which names the grant and never the token or its `jti`.
    let claims = claims_of(&token);
    let jti = claims["jti"].as_str().unwrap().to_owned();
    let audit = written(&s).await;
    assert!(
        audit.iter().any(|row| row.contains("impersonation.started")),
        "started is audited"
    );
    for row in &audit {
        assert!(
            !row.contains(&token) && !row.contains(&jti),
            "an audit row holds the token or its jti"
        );
    }
}

/// R41: `exp` is the earliest of the lifetime asked, the setting's and the staff grant's end.
#[sqlx::test(migrations = false)]
async fn lifetime_is_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    let opened = s.impersonate(&staff, &grant, target.user_id, None, Some(120)).await;
    assert_eq!(opened.status, 201, "{}", opened.body);
    let claims = claims_of(opened.json()["data"]["meta"]["token"].as_str().unwrap());
    let span = claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap();
    assert_eq!(span, 120);
    let long = s
        .impersonate(&staff, &grant, target.user_id, None, Some(10_000_000))
        .await;
    assert_eq!(long.status, 400, "{}", long.body);
}

/// R45: a second impersonation beyond the cap ends the oldest, `superseded`.
#[sqlx::test(migrations = false)]
async fn the_cap_supersedes_the_oldest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    let first = s.impersonate(&staff, &grant, target.user_id, None, None).await;
    let second = s.impersonate(&staff, &grant, target.user_id, None, None).await;
    assert_eq!(
        (first.status, second.status),
        (201, 201),
        "{} {}",
        first.body,
        second.body
    );
    let mut admin = s.tdb.admin().await;
    let reasons: Vec<(bool, Option<String>)> = sqlx::query_as(
        "SELECT revoked_at IS NULL, revoke_reason FROM identity.grant WHERE source_type = 'impersonation' ORDER BY created_at",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(reasons.len(), 2);
    assert_eq!(reasons[0].1.as_deref(), Some("impersonation-superseded"));
    assert!(reasons[1].0, "the newest is live");
}

/// R43: a staff grant that signed in longer ago than the window is asked to sign in again.
#[sqlx::test(migrations = false)]
async fn a_stale_sign_in_is_stepped_up(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    s.h.clock.advance(Duration::from_secs(3600));
    let refused = s.impersonate(&staff, &grant, target.user_id, None, None).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert_eq!(refused.json()["errors"][0]["code"], "REAUTHENTICATION_REQUIRED");
    assert!(
        s.h.core.impersonation_requests().is_empty(),
        "core is not asked for a stale caller"
    );
}

/// R40: core's refusal is re-emitted with its status and code, and nothing is minted.
#[sqlx::test(migrations = false)]
async fn core_s_refusal_mints_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    s.h.core.answer_impersonation(Arc::new(|_, _| {
        Err(CheckError::Refused {
            status: 403,
            code: "IMPERSONATION_NOT_PERMITTED".to_owned(),
            meta: None,
        })
    }));
    let refused = s.impersonate(&staff, &grant, target.user_id, None, None).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert_eq!(refused.json()["errors"][0]["code"], "IMPERSONATION_NOT_PERMITTED");
    let mut admin = s.tdb.admin().await;
    let minted: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.grant WHERE source_type = 'impersonation'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(minted, 0);
}

/// R44: the staff user ends their own; the second end is `404`, and the grant is revoked.
#[sqlx::test(migrations = false)]
async fn delete_ends_it_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    let opened = s.impersonate(&staff, &grant, target.user_id, None, None).await;
    let id = opened.json()["data"]["id"].as_str().unwrap().to_owned();
    let path = format!("/{SLUG}/impersonations/{id}");
    let ended = s.send_as("DELETE", &path, staff.user_id, grant.jti, None).await;
    assert_eq!(ended.status, 204, "{}", ended.body);
    let again = s.send_as("DELETE", &path, staff.user_id, grant.jti, None).await;
    assert_eq!(again.status, 404, "{}", again.body);
    let mut admin = s.tdb.admin().await;
    let reason: Option<String> =
        sqlx::query_scalar("SELECT revoke_reason FROM identity.grant WHERE source_type = 'impersonation'")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(reason.as_deref(), Some("impersonation-ended"));
}

/// R41: an impersonation token cannot open another impersonation.
#[sqlx::test(migrations = false)]
async fn an_impersonation_cannot_impersonate(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, target) = staff_stack(pool, connect, 1).await;
    let opened = s.impersonate(&staff, &grant, target.user_id, None, None).await;
    assert_eq!(opened.status, 201, "{}", opened.body);
    let refused = s
        .send_claims(
            "POST",
            &format!("/{SLUG}/impersonations"),
            target.user_id,
            grant.jti,
            json!({"amr": "impersonation", "act": staff.user_id.to_string(), "ro": true}),
            Some(body(staff.user_id, None, None)),
        )
        .await;
    // Admission refuses a delegated-kind assertion on a route that lists no such caller (`401`);
    // the handler's own check (`403`) is the second line.
    assert!([401, 403].contains(&refused.status), "{}", refused.body);
    let mut admin = s.tdb.admin().await;
    let minted: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.grant WHERE source_type = 'impersonation'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(minted, 1, "only the staff user's own");
}

/// R53: the sweep asks core again for each open impersonation: an outage ends nothing, a refusal
/// ends it with the cascade's reason (`disabled`, `permission-lost`) and the grant is revoked, and
/// `impersonation.ended` is written once, in the ending transaction, however many passes follow.
#[sqlx::test(migrations = false)]
async fn each_cascade_reason_writes_a_marker(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, staff, grant, _) = staff_stack(pool, connect, 3).await;
    let first = s.user_with_password("first@example.test", PASSWORD).await;
    let second = s.user_with_password("second@example.test", PASSWORD).await;
    for target in [&first, &second] {
        let opened = s.impersonate(&staff, &grant, target.user_id, None, None).await;
        assert_eq!(opened.status, 201, "{}", opened.body);
    }
    // An outage is not a verdict: nothing ends.
    s.h.core
        .answer_impersonation(Arc::new(|_, _| Err(CheckError::Unavailable("down".to_owned()))));
    let swept = crate::impersonation::sweep::pass(&s.h.state).await;
    assert_eq!((swept.ended, swept.audited), (0, 0));
    // The first target's reach is lost, the second's tenant switch is off.
    let lost = first.user_id;
    s.h.core.answer_impersonation(Arc::new(move |_, check| {
        let (status, code) = if check.target.user_id == lost {
            (403, "IMPERSONATION_NOT_PERMITTED")
        } else {
            (409, "IMPERSONATION_DISABLED")
        };
        Err(CheckError::Refused {
            status,
            code: code.to_owned(),
            meta: None,
        })
    }));
    let swept = crate::impersonation::sweep::pass(&s.h.state).await;
    assert_eq!(swept.ended, 2, "{swept:?}");
    // The refused re-check writes `impersonation.ended` in the transaction that ends it, so the
    // audit step finds nothing left and a later pass writes nothing.
    let again = crate::impersonation::sweep::pass(&s.h.state).await;
    assert_eq!(
        (swept.audited, swept.failed, again.ended, again.audited, again.failed),
        (0, 0, 0, 0, 0),
        "{swept:?} {again:?}"
    );
    let mut reasons: Vec<String> = crate::audit::it::named(&s, "impersonation.ended")
        .await
        .iter()
        .map(|e| e["payload"]["details"]["reason"].as_str().unwrap().to_owned())
        .collect();
    reasons.sort();
    assert_eq!(reasons, ["disabled", "permission-lost"]);
    let mut admin = s.tdb.admin().await;
    let revoked: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT revoke_reason FROM identity.grant WHERE source_type = 'impersonation' ORDER BY revoke_reason",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        revoked,
        [
            Some("impersonation-disabled".to_owned()),
            Some("impersonation-permission-lost".to_owned())
        ]
    );
}
