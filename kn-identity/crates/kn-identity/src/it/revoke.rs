//! Spec p1/09b → Revocation endpoint and The revoke procedure (C9, C10, C18, C19), over a
//! migrated database: `identity_revoke::tests::*`, the revocation cases of the Kelta Next suite,
//! and `identity_revocation::it::*`.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::*;
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::testing::{BODY_CLIENT, CONFIDENTIAL_CLIENT, OTHER_CLIENT, test_clients};

const SECRET: &str = "a confidential client secret 0123456789";

async fn stack_with_clients(pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    stack_with(pool, connect, vec![(crate::settings::CLIENTS, test_clients())], false).await
}

impl Stack {
    /// Stores [`CONFIDENTIAL_CLIENT`]'s secret, as `kn identity-client-secret` does.
    async fn store_client_secret(&self) {
        let mut tx = self.h.state.db.begin_platform("test: client secret").await.unwrap();
        let hash = crate::oidc::token::secret_hash(&self.h.state.hash_key, SECRET);
        sql::set_client_secret_hash(&mut tx, CONFIDENTIAL_CLIENT, &hash)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
}

fn basic(id: &str, secret: &str) -> (&'static str, String) {
    (
        "authorization",
        format!("Basic {}", STANDARD.encode(format!("{id}:{secret}"))),
    )
}

/// RFC 7009 §2.2: `200`, an empty body, `Cache-Control: no-store`.
fn assert_ok_empty(answer: &Answer, case: &str) {
    assert_eq!(answer.status, 200, "{case}: {}", answer.body);
    assert!(answer.body.is_empty(), "{case}: {}", answer.body);
    assert_eq!(answer.headers["cache-control"], "no-store", "{case}");
}

/// C9: revoking a refresh token ends its whole grant: the refresh token, the access token
/// (userinfo, and a marker for the edge), with reason `client-revoke`.
#[sqlx::test(migrations = false)]
async fn revoking_a_refresh_token_ends_its_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let token = seeded.refresh.clone().unwrap();
    let answer = s
        .revoke_with(&[("client_id", BODY_CLIENT), ("token", &token)], &[])
        .await;
    assert_ok_empty(&answer, "refresh token");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["client-revoke"]);
    assert_eq!(s.userinfo(&seeded.access).await.status, 401);
    assert_eq!(
        s.refresh_body(BODY_CLIENT, &token, None).await.json()["error"],
        "invalid_grant"
    );
    assert_eq!(s.marker_subjects().await, [marker_subject(seeded.jti)]);
    let again = s
        .revoke_with(&[("client_id", BODY_CLIENT), ("token", &token)], &[])
        .await;
    assert_ok_empty(&again, "already revoked");
    assert_eq!(s.queued().await.len(), 1, "no second marker");
}

/// C9: revoking an access token (`token_type_hint` ignored) ends its whole grant, the
/// refresh token included.
#[sqlx::test(migrations = false)]
async fn revoking_an_access_token_ends_its_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let answer = s
        .revoke_with(
            &[
                ("client_id", BODY_CLIENT),
                ("token", &seeded.access),
                ("token_type_hint", "refresh_token"),
            ],
            &[],
        )
        .await;
    assert_ok_empty(&answer, "access token");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["client-revoke"]);
    assert_eq!(s.userinfo(&seeded.access).await.status, 401);
    let refused = s
        .refresh_body(BODY_CLIENT, seeded.refresh.as_deref().unwrap(), None)
        .await;
    assert_eq!(refused.json()["error"], "invalid_grant");
    assert_eq!(s.marker_subjects().await, [marker_subject(seeded.jti)]);
}

/// C9, RFC 7009 §2.2: an unknown or malformed token, an ID token, an access token of another
/// issuer's keys or another tenant: `200`, empty, and nothing revoked.
#[sqlx::test(migrations = false)]
async fn unknown_or_malformed_token_answers_200(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let mut other_issuer = claims_of(&seeded.access);
    other_issuer["iss"] = json!(format!("{ISSUER_BASE}/other"));
    let foreign_iss = s.h.state.keys.sign(crate::keys::Typ::AccessToken, &other_issuer);
    for token in [
        "no-such-refresh-token",
        "a.b.c",
        "eyJhbGciOiJub25lIn0.e30.",
        seeded.id_token.as_str(),
        foreign_iss.as_str(),
    ] {
        let answer = s
            .revoke_with(&[("client_id", BODY_CLIENT), ("token", token)], &[])
            .await;
        assert_ok_empty(&answer, token);
    }
    assert!(s.revoke_reasons(ada.user_id).await.is_empty());
    assert_eq!(s.userinfo(&seeded.access).await.status, 200);
    assert!(s.queued().await.is_empty());
}

/// One refused revocation: the form, the headers, the status and the error.
type RefusedCase<'a> = (Vec<(&'a str, &'a str)>, Vec<(&'a str, String)>, u16, &'a str);

/// C9: a refused revocation (no or unknown client, a wrong secret, no or a repeated `token`)
/// ends nothing.
#[sqlx::test(migrations = false)]
async fn a_refused_revocation_ends_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect).await;
    s.store_client_secret().await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let public = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let confidential = s.seed_grant(&ada, CONFIDENTIAL_CLIENT, None).await;
    let token = public.refresh.clone().unwrap();
    let cases: Vec<RefusedCase<'_>> = vec![
        (vec![("token", &token)], vec![], 401, "invalid_client"),
        (
            vec![("client_id", "nobody"), ("token", &token)],
            vec![],
            401,
            "invalid_client",
        ),
        (
            vec![("token", &confidential.access)],
            vec![basic(CONFIDENTIAL_CLIENT, "wrong")],
            401,
            "invalid_client",
        ),
        (
            vec![("client_id", CONFIDENTIAL_CLIENT), ("token", &confidential.access)],
            vec![],
            401,
            "invalid_client",
        ),
        (vec![("client_id", BODY_CLIENT)], vec![], 400, "invalid_request"),
        (
            vec![("client_id", BODY_CLIENT), ("token", "")],
            vec![],
            400,
            "invalid_request",
        ),
        (
            vec![("client_id", BODY_CLIENT), ("token", &token), ("token", &token)],
            vec![],
            400,
            "invalid_request",
        ),
    ];
    for (pairs, headers, status, error) in &cases {
        let answer = s.revoke_with(pairs, headers).await;
        assert_eq!(answer.status, *status, "{pairs:?}: {}", answer.body);
        assert_eq!(answer.json()["error"], *error, "{pairs:?}");
        if *status == 401 {
            assert_eq!(answer.headers["www-authenticate"], "Basic");
        }
    }
    assert_eq!(s.live_grants(ada.user_id).await, 2);
    assert!(s.queued().await.is_empty());
    assert_eq!(s.refresh_body(BODY_CLIENT, &token, None).await.status, 200);
}

/// C9 (finding 9): revoking a rotated refresh token ends the live family: its newest refresh
/// token and every live access token.
#[sqlx::test(migrations = false)]
async fn revoking_a_rotated_refresh_token_ends_the_live_family(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let spent = seeded.refresh.clone().unwrap();
    let rotated = s.refresh_body(BODY_CLIENT, &spent, None).await;
    assert_eq!(rotated.status, 200);
    let live = rotated.json()["refresh_token"].as_str().unwrap().to_owned();
    let live_access = access_of(&rotated.json());
    let answer = s
        .revoke_with(&[("client_id", BODY_CLIENT), ("token", &spent)], &[])
        .await;
    assert_ok_empty(&answer, "rotated token");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["client-revoke"]);
    assert_eq!(
        s.refresh_body(BODY_CLIENT, &live, None).await.json()["error"],
        "invalid_grant"
    );
    for access in [&seeded.access, &live_access] {
        assert_eq!(s.userinfo(access).await.status, 401);
    }
    let live_jti = Uuid::parse_str(claims_of(&live_access)["jti"].as_str().unwrap()).unwrap();
    let mut expected = vec![marker_subject(seeded.jti), marker_subject(live_jti)];
    expected.sort();
    assert_eq!(s.marker_subjects().await, expected);
}

/// C9 (finding 11): a public caller gets the same `200` for another client's token as for an
/// unknown one, and revokes nothing.
#[sqlx::test(migrations = false)]
async fn public_caller_learns_nothing_about_foreign_tokens(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let unknown = s
        .revoke_with(&[("client_id", OTHER_CLIENT), ("token", "no-such-token")], &[])
        .await;
    for token in [seeded.refresh.as_deref().unwrap(), seeded.access.as_str()] {
        let answer = s
            .revoke_with(&[("client_id", OTHER_CLIENT), ("token", token)], &[])
            .await;
        assert_ok_empty(&answer, "foreign token");
        assert_eq!(answer.body, unknown.body);
        assert_eq!(answer.status, unknown.status);
    }
    assert!(s.revoke_reasons(ada.user_id).await.is_empty());
    assert_eq!(s.userinfo(&seeded.access).await.status, 200);
    assert!(s.queued().await.is_empty());
}

/// C9 (finding 11): a confidential client that authenticated with its secret gets `400`
/// `invalid_request` for another client's token, and revokes nothing.
#[sqlx::test(migrations = false)]
async fn confidential_caller_gets_400_for_a_foreign_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect).await;
    s.store_client_secret().await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let own = s.seed_grant(&ada, CONFIDENTIAL_CLIENT, None).await;
    for token in [seeded.refresh.as_deref().unwrap(), seeded.access.as_str()] {
        let answer = s
            .revoke_with(&[("token", token)], &[basic(CONFIDENTIAL_CLIENT, SECRET)])
            .await;
        assert_eq!(answer.status, 400, "{}", answer.body);
        assert_eq!(
            answer.json(),
            json!({ "error": "invalid_request", "error_description": "The token was issued to another client." })
        );
    }
    assert!(s.revoke_reasons(ada.user_id).await.is_empty());
    let answer = s
        .revoke_with(
            &[
                ("client_id", CONFIDENTIAL_CLIENT),
                ("client_secret", SECRET),
                ("token", own.refresh.as_deref().unwrap()),
            ],
            &[],
        )
        .await;
    assert_ok_empty(&answer, "its own token, client_secret_post");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["client-revoke"]);
    assert_eq!(s.userinfo(&seeded.access).await.status, 200, "the other grant lives");
}

/// C19: a cookie client's revocation without `token` revokes the cookie's grant and clears the
/// cookie, whatever it finds; a `token` that is an access token works without the cookie; any
/// other `token`, or an unlisted `Origin`, is refused before anything is read.
#[sqlx::test(migrations = false)]
async fn revocation_reads_the_cookie_and_clears_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let cookie = refresh.header();
    let value = refresh.0["__Secure-kn_rt"].clone();
    let refused = s
        .revoke_with(
            &[("client_id", CLIENT), ("token", &value)],
            &[("cookie", cookie.clone())],
        )
        .await;
    assert_eq!(refused.status, 400);
    assert_eq!(refused.json()["error"], "invalid_request");
    let unlisted = s
        .send(
            "POST",
            &format!("/{SLUG}/oauth2/revoke"),
            None,
            &[
                ("cookie", cookie.clone()),
                ("origin", "https://evil.example.test".to_owned()),
            ],
            Some(("application/x-www-form-urlencoded", format!("client_id={CLIENT}"))),
        )
        .await;
    assert_eq!(unlisted.status, 400);
    assert_eq!(unlisted.json()["error"], "invalid_request");
    assert!(unlisted.headers.get(SET_COOKIE).is_none());
    assert_eq!(s.live_grants(ada.user_id).await, 1, "nothing read or revoked");

    let answer = s
        .revoke_with(&[("client_id", CLIENT)], &[("cookie", cookie.clone())])
        .await;
    assert_ok_empty(&answer, "the cookie");
    let cleared = answer.headers[SET_COOKIE].to_str().unwrap();
    assert_eq!(
        cleared,
        "__Secure-kn_rt=; Path=/acme/oauth2/; Max-Age=0; HttpOnly; SameSite=Strict; Secure"
    );
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["client-revoke"]);
    assert_eq!(s.userinfo(&access_of(&tokens)).await.status, 401);
    let again = s.revoke_with(&[("client_id", CLIENT)], &[("cookie", cookie)]).await;
    assert_ok_empty(&again, "a dead cookie");
    assert!(again.headers.get(SET_COOKIE).is_some(), "cleared whatever it finds");
    let none = s.revoke_with(&[("client_id", CLIENT)], &[]).await;
    assert_ok_empty(&none, "no cookie");

    let (other, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let by_access = s
        .revoke_with(&[("client_id", CLIENT), ("token", &access_of(&other))], &[])
        .await;
    assert_ok_empty(&by_access, "an access token");
    assert!(by_access.headers.get(SET_COOKIE).is_none(), "the cookie was not read");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["client-revoke", "client-revoke"]);
}

/// Step 6 (spec 11 review): a revocation that read the refresh cookie clears it whatever it
/// answers, a `503` included. Here the revoke fails on the user lock; nothing is revoked.
#[sqlx::test(migrations = false)]
async fn cookie_is_cleared_on_a_503_too(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, ada.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let headers = [("cookie", refresh.header())];
    let (answer, ()) = tokio::join!(
        s.revoke_with(&[("client_id", CLIENT)], &headers),
        s.cancel_lock_waiters(1)
    );
    sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    assert_eq!(answer.status, 503, "{}", answer.body);
    assert_eq!(answer.json()["error"], "temporarily_unavailable");
    assert_eq!(
        answer.headers[SET_COOKIE].to_str().unwrap(),
        "__Secure-kn_rt=; Path=/acme/oauth2/; Max-Age=0; HttpOnly; SameSite=Strict; Secure"
    );
    assert_eq!(s.live_grants(ada.user_id).await, 1, "nothing revoked");
    assert!(s.revoke_reasons(ada.user_id).await.is_empty());
}

/// C10: the revoke procedure marks every access token of the grant that may still pass a
/// check (unexpired, or expired less than 120 s ago), and no other. Each marker is spec 10's
/// value with its `Nats-TTL`.
#[sqlx::test(migrations = false)]
async fn markers_cover_every_live_access_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let mut token = seeded.refresh.clone().unwrap();
    for _ in 0..3 {
        let answer = s.refresh_body(BODY_CLIENT, &token, None).await;
        assert_eq!(answer.status, 200);
        token = answer.json()["refresh_token"].as_str().unwrap().to_owned();
    }
    // One generation is outside the shared bucket margin, another is inside it.
    let margin = kn_nats::buckets::REVOCATION_MARGIN;
    let margin_ms = i64::try_from(margin.as_millis()).unwrap();
    let mut admin = s.tdb.admin().await;
    for (generation, ago) in [(0, margin.as_secs_f64() + 1.0), (1, margin.as_secs_f64() / 2.0)] {
        sqlx::query(
            "UPDATE identity.grant_token SET access_expires_at = now() - make_interval(secs => $3) \
             WHERE grant_id = $1 AND generation = $2",
        )
        .bind(seeded.grant)
        .bind(generation)
        .bind(ago)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let rows = s.token_rows(seeded.grant).await;
    let answer = s
        .revoke_with(&[("client_id", BODY_CLIENT), ("token", &token)], &[])
        .await;
    assert_ok_empty(&answer, "revoke");
    let queued = s.queued().await;
    let mut subjects: Vec<String> = queued.iter().map(|q| q.subject.clone()).collect();
    subjects.sort();
    let mut expected: Vec<String> = rows[1..].iter().map(|r| marker_subject(r.jti)).collect();
    expected.sort();
    assert_eq!(subjects, expected, "generations 1–3, not 0");
    for q in &queued {
        let row = rows.iter().find(|r| marker_subject(r.jti) == q.subject).unwrap();
        // The token's `exp` in milliseconds (the database rounds the microseconds).
        let exp_ms = q.payload["expiresAtMs"].as_i64().unwrap() - margin_ms;
        assert!((exp_ms - row.access_expires_us / 1000).abs() <= 1, "{q:?}: {row:?}");
        let revoked_at = q.payload["revokedAtMs"].as_i64().unwrap();
        assert!((Timestamp::now().as_millisecond() - revoked_at).abs() < 60_000, "{q:?}");
        let ttl = q.headers.to_string();
        let expected_ttl = (exp_ms + margin_ms - revoked_at + 999).div_euclid(1000).max(1);
        assert!(ttl.contains(&format!("\"{expected_ttl}s\"")), "{ttl} / {expected_ttl}");
        assert!(ttl.contains("Nats-TTL"), "{ttl}");
        assert!(
            (1..=3600 + margin_ms.div_euclid(1000)).contains(&expected_ttl),
            "{expected_ttl}"
        );
    }
}

/// C18, spec 05 C1: markers are written in the revoking transaction, on kn-identity's outbox. A
/// rollback leaves no row and revokes nothing; a commit leaves one row per live access token.
#[sqlx::test(migrations = false)]
async fn markers_are_enqueued_in_the_revoking_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with_clients(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let rotated = s
        .refresh_body(BODY_CLIENT, seeded.refresh.as_deref().unwrap(), None)
        .await;
    assert_eq!(rotated.status, 200);
    let rows = s.token_rows(seeded.grant).await;
    let state = &s.h.state;
    let scope = crate::store::scope(s.tenant_id());

    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let lock = sql::lock_user(&mut tx, ada.user_id).await.unwrap();
    let mut revocations = Revocations::new();
    let count = revocations
        .revoke(
            &state.outbox,
            &mut tx,
            &lock,
            Selector::Grant(seeded.grant),
            Reason::ClientRevoke,
        )
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(revocations.grants()[0].markers, 2);
    tx.rollback().await.unwrap();
    assert!(s.queued().await.is_empty(), "a rollback leaves no marker");
    assert_eq!(s.live_grants(ada.user_id).await, 1, "and revokes nothing");

    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let lock = sql::lock_user(&mut tx, ada.user_id).await.unwrap();
    let mut revocations = Revocations::new();
    revocations
        .revoke(
            &state.outbox,
            &mut tx,
            &lock,
            Selector::Grant(seeded.grant),
            Reason::ClientRevoke,
        )
        .await
        .unwrap();
    let revoked = revocations.commit(&state.outbox, tx).await.unwrap();
    assert_eq!(revoked.len(), 1);
    assert_eq!(revoked[0].id, seeded.grant);
    let mut expected: Vec<String> = rows.iter().map(|r| marker_subject(r.jti)).collect();
    expected.sort();
    assert_eq!(s.marker_subjects().await, expected);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["client-revoke"]);

    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let lock = sql::lock_user(&mut tx, ada.user_id).await.unwrap();
    let again = Revocations::new()
        .revoke(&state.outbox, &mut tx, &lock, Selector::User, Reason::SignOut)
        .await
        .unwrap();
    assert_eq!(again, 0, "a revoked grant is not revoked twice");
    tx.rollback().await.unwrap();
    assert_eq!(s.queued().await.len(), 2);
}

/// Kn-dev spec p9/02 R29, R30, R34: `Selector::Assignment` revokes a user's grants bound to the
/// assignment, all without a cutoff, else those bound at or before it (whole seconds);
/// `Selector::Nodes` those bound at one of the nodes at or before its cutoff. Each writes a marker
/// per live access token.
#[sqlx::test(migrations = false)]
async fn assignment_and_node_selectors(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let first = s.seed_grant(&ada, CLIENT, None).await;
    let root = crate::testing::root_assignment(s.tenant, ada.user_id);
    let revoke = |selector: Selector<'static>, reason: Reason| {
        let s = &s;
        async move {
            let mut tx =
                s.h.state
                    .db
                    .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
            let lock = sql::lock_user(&mut tx, ada.user_id).await.unwrap();
            let mut revocations = Revocations::new();
            let n = revocations
                .revoke(&s.h.state.outbox, &mut tx, &lock, selector, reason)
                .await
                .unwrap();
            revocations.commit(&s.h.state.outbox, tx).await.unwrap();
            n
        }
    };
    let past = Timestamp::now() - jiff::SignedDuration::from_hours(1);
    // A cutoff before the binding ends nothing; another assignment ends nothing.
    let before = Selector::Assignment {
        id: root,
        cutoff: Some(past),
    };
    assert_eq!(revoke(before, Reason::AssignmentSuspended).await, 0);
    let other = Selector::Assignment {
        id: Uuid::now_v7(),
        cutoff: None,
    };
    assert_eq!(revoke(other, Reason::AssignmentRemoved).await, 0);
    // A cutoff at the binding's second ends it.
    let at = Selector::Assignment {
        id: root,
        cutoff: Some(Timestamp::now()),
    };
    assert_eq!(revoke(at, Reason::AssignmentSuspended).await, 1);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["assignment-suspended"]);
    assert!(
        s.marker_subjects()
            .await
            .iter()
            .any(|m| m.ends_with(&first.jti.to_string()))
    );

    let second = s.seed_grant(&ada, CLIENT, None).await;
    let nodes: &'static [(Uuid, Timestamp)] = Box::leak(Box::new([(s.tenant, past)]));
    assert_eq!(revoke(Selector::Nodes(nodes), Reason::NodeSuspended).await, 0);
    let nodes: &'static [(Uuid, Timestamp)] = Box::leak(Box::new([
        (Uuid::now_v7(), Timestamp::now()),
        (s.tenant, Timestamp::now()),
    ]));
    assert_eq!(revoke(Selector::Nodes(nodes), Reason::NodeSuspended).await, 1);
    assert!(
        s.marker_subjects()
            .await
            .iter()
            .any(|m| m.ends_with(&second.jti.to_string()))
    );
}
