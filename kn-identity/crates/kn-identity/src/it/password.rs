//! Spec p1/09b → Password change (C15, C16, C17, R13, R14; findings 1, 2, 9, 13, 14), over a
//! migrated database. The self-service rows `identity_password::change::tests::*` that need a
//! database live here, beside `identity_password::change::it::*`; the forced rows
//! `identity_password::forced::tests::*` too.

use super::*;
use crate::core_client::CoreApi as _;
use crate::pages::{CURRENT_PASSWORD_INCORRECT, PASSWORD_CHANGED_MEANWHILE, PASSWORD_REUSED};
use crate::password::change::INVALID_TOKEN;

pub(crate) const CHANGE: &str = "/acme/auth/password/change";
const THIRD_PASSWORD: &str = "harbor violet copper summit 19";

pub(crate) fn change_body(current: &str, new: &str) -> String {
    json!({"data": {"type": "password-changes", "attributes": {"currentPassword": current, "newPassword": new}}})
        .to_string()
}

pub(crate) fn access_of(tokens: &Value) -> String {
    tokens["access_token"].as_str().unwrap().to_owned()
}

/// The `jti` of a JWT (its payload read without a check).
fn jti_of(token: &str) -> Uuid {
    let payload = token.split('.').nth(1).unwrap();
    let claims: Value = serde_json::from_slice(&crate::util::b64url_decode(payload).unwrap()).unwrap();
    Uuid::parse_str(claims["jti"].as_str().unwrap()).unwrap()
}

/// The value of the hidden field `name` in a rendered form.
pub(crate) fn hidden(html: &str, name: &str) -> String {
    let marker = format!(r#"name="{name}" value=""#);
    let start = html.find(&marker).unwrap_or_else(|| panic!("no {name} in {html}")) + marker.len();
    let end = html[start..].find('"').unwrap();
    html[start..start + end].to_owned()
}

impl Stack {
    /// `POST I/auth/password/change` with `bearer` and `X-Request-Id: req-1`.
    pub(crate) async fn change(&self, bearer: Option<&str>, current: &str, new: &str) -> Answer {
        let mut headers = vec![("x-request-id", "req-1".to_owned())];
        if let Some(bearer) = bearer {
            headers.push(("authorization", format!("Bearer {bearer}")));
        }
        self.send(
            "POST",
            CHANGE,
            None,
            &headers,
            Some(("application/vnd.api+json", change_body(current, new))),
        )
        .await
    }

    /// A user whose credential `kn bootstrap` flagged (`force_change`).
    pub(crate) async fn flagged_user(&self, email: &str, password: &str) -> Principal {
        let user = self.user_with_password(email, password).await;
        self.flag(user.user_id).await;
        user
    }

    pub(crate) async fn flag(&self, user: Uuid) {
        let mut admin = self.tdb.admin().await;
        sqlx::query("UPDATE identity.password_credential SET force_change = true WHERE user_id = $1")
            .bind(user)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    pub(crate) async fn failed_attempts(&self, user: Uuid) -> i32 {
        self.credential(user).await.unwrap().failed_attempts
    }

    /// Posts the change form with `ticket` from `jar`.
    pub(crate) async fn change_form(
        &self,
        jar: &mut Jar,
        ticket: &str,
        current: &str,
        new: &str,
        confirm: &str,
    ) -> Answer {
        let answer = self
            .form(
                &format!("/{SLUG}/change-password"),
                jar,
                &[
                    ("change_request", ticket),
                    ("authorize_url", &Self::authorize_path(&[])),
                    ("currentPassword", current),
                    ("newPassword", new),
                    ("confirmPassword", confirm),
                ],
            )
            .await;
        jar.take(&answer);
        answer
    }

    /// Signs a flagged user in: the change form's ticket.
    pub(crate) async fn ticket(&self, jar: &mut Jar, email: &str) -> String {
        let form = self.sign_in(jar, email, PASSWORD).await;
        assert_eq!(form.status, 200, "{}", form.body);
        assert!(form.body.contains("You must change your password before continuing."));
        hidden(&form.body, "change_request")
    }

    /// Whether `password` signs `email` in now (a fresh browser).
    pub(crate) async fn signs_in(&self, email: &str, password: &str) -> bool {
        self.sign_in(&mut Jar::default(), email, password).await.status == 303
    }

    pub(crate) async fn direct(&self, email: &str, password: &str) -> Answer {
        self.send(
            "POST",
            &format!("/{SLUG}/auth/direct-login"),
            None,
            &[],
            Some((
                "application/json",
                json!({ "username": email, "password": password }).to_string(),
            )),
        )
        .await
    }
}

/// Spec p2/40 A22 (C16): `201` with the `password-changes` resource, a UUIDv7 id and
/// `changedAt`, no `Location` and no `links`.
fn assert_password_change(answer: &Answer) {
    assert_eq!(answer.headers["content-type"], "application/vnd.api+json");
    assert_eq!(answer.headers["cache-control"], "no-store");
    assert!(answer.headers.get("location").is_none());
    let document = answer.json();
    let data = &document["data"];
    assert_eq!(document["jsonapi"], json!({"version": "1.1"}));
    assert_eq!(data["type"], "password-changes");
    let id = crate::wire::stored(crate::wire::PASSWORD_CHANGE, data["id"].as_str().unwrap()).unwrap();
    assert_eq!(id.get_version_num(), 7);
    let changed_at = data["attributes"]["changedAt"].as_str().unwrap();
    assert!(changed_at.parse::<jiff::Timestamp>().is_ok(), "{changed_at}");
    let mut members: Vec<&String> = data.as_object().unwrap().keys().collect();
    members.sort_unstable();
    assert_eq!(members, ["attributes", "id", "type"], "no links: no read URL");
    let mut top: Vec<&String> = document.as_object().unwrap().keys().collect();
    top.sort_unstable();
    assert_eq!(top, ["data", "jsonapi"]);
}

fn assert_unauthorized(answer: &Answer, case: &str) {
    assert_eq!(answer.status, 401, "{case}: {}", answer.body);
    assert_eq!(
        answer.headers["www-authenticate"], r#"Bearer error="invalid_token""#,
        "{case}"
    );
    assert_eq!(answer.json()["errors"][0]["code"], "UNAUTHORIZED", "{case}");
    assert_eq!(answer.json()["errors"][0]["detail"], INVALID_TOKEN, "{case}");
}

/// C15: the change accepts exactly the bearer tokens userinfo accepts. No token, an ID token, a
/// forged or foreign-issuer token, a revoked grant and an expired token are `401` at both; a
/// live access token passes both (the change then checks the body).
#[sqlx::test(migrations = false)]
async fn bearer_checks_match_userinfo(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);
    assert_eq!(s.userinfo(&access).await.status, 200);
    let passed = s.change(Some(&access), "wrong password here", NEW_PASSWORD).await;
    assert_eq!(passed.status, 400, "{}", passed.body);
    assert_eq!(passed.json()["errors"][0]["code"], "CURRENT_PASSWORD_INVALID");
    assert_eq!(s.failed_attempts(ada.user_id).await, 1);

    let foreign = {
        let principal = s.h.core.principal(s.tenant, ada.user_id).await.unwrap();
        let client = s.h.state.settings.platform().client(CLIENT).unwrap();
        let subject = crate::oidc::claims::Subject {
            user_id: ada.user_id,
            email: principal.email.clone(),
            profile_id: None,
            profile_name: None,
            user_type: "INTERNAL".to_owned(),
            display_name: principal.name().to_owned(),
            email_verified: false,
            binding: Some(crate::testing::root_pick(s.tenant, ada.user_id)),
        };
        let scope = vec!["openid".to_owned(), "email".to_owned()];
        crate::oidc::claims::issue(
            &s.h.state.keys,
            &crate::oidc::claims::Issue {
                issuer: &format!("{ISSUER_BASE}/beta"),
                tenant_id: s.tenant,
                client: &client,
                scope: &scope,
                subject: &subject,
                auth_time: Timestamp::now(),
                nonce: None,
                sid: None,
                acr: None,
                amr: &[],
                issued_at: Timestamp::now(),
            },
        )
        .access_token
    };
    let id_token = tokens["id_token"].as_str().unwrap().to_owned();
    let forged = format!("{}.", access.rsplit_once('.').unwrap().0);
    for (case, token) in [
        ("an ID token", Some(id_token.as_str())),
        ("a forged signature", Some(forged.as_str())),
        ("another issuer", Some(foreign.as_str())),
        ("garbage", Some("not-a-token")),
    ] {
        assert_eq!(s.userinfo(token.unwrap()).await.status, 401, "{case}");
        assert_unauthorized(&s.change(token, PASSWORD, NEW_PASSWORD).await, case);
    }
    assert_unauthorized(&s.change(None, PASSWORD, NEW_PASSWORD).await, "no token");
    assert_eq!(
        s.failed_attempts(ada.user_id).await,
        1,
        "a refused bearer checks no password"
    );

    // A revoked grant.
    let (revoked, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let revoked = access_of(&revoked);
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.grant SET revoked_at = now(), revoke_reason = 'client-revoke' \
         WHERE id = (SELECT grant_id FROM identity.grant_token WHERE access_jti = $1)",
    )
    .bind(jti_of(&revoked))
    .execute(&mut admin)
    .await
    .unwrap();
    assert_eq!(s.userinfo(&revoked).await.status, 401, "revoked");
    assert_unauthorized(&s.change(Some(&revoked), PASSWORD, NEW_PASSWORD).await, "revoked");

    // Expired: the clock passes `exp`.
    s.h.clock.advance(Duration::from_secs(24 * 3600));
    assert_eq!(s.userinfo(&access).await.status, 401, "expired");
    assert_unauthorized(&s.change(Some(&access), PASSWORD, NEW_PASSWORD).await, "expired");
}

/// C15: a wrong password, a locked account and a user without a credential answer the same
/// `400` `CURRENT_PASSWORD_INVALID`; only the wrong password is counted.
#[sqlx::test(migrations = false)]
async fn locked_and_missing_look_like_wrong(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);

    let wrong = s.change(Some(&access), "wrong password here", NEW_PASSWORD).await;
    assert_eq!(wrong.status, 400);
    assert_eq!(
        wrong.json(),
        json!({"jsonapi": {"version": "1.1"}, "errors": [{
            "status": "400", "code": "CURRENT_PASSWORD_INVALID", "title": "Bad Request",
            "detail": CURRENT_PASSWORD_INCORRECT.en(),
            "source": {"pointer": "/data/attributes/currentPassword"},
            "meta": {"requestId": "req-1"},
        }]})
    );
    assert_eq!(s.failed_attempts(ada.user_id).await, 1, "a wrong password counts");

    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.password_credential SET locked_until = now() + interval '1 day', failed_attempts = 3 \
         WHERE user_id = $1",
    )
    .bind(ada.user_id)
    .execute(&mut admin)
    .await
    .unwrap();
    let locked = s.change(Some(&access), PASSWORD, NEW_PASSWORD).await;
    assert_eq!((locked.status, locked.body.as_str()), (400, wrong.body.as_str()));
    assert_eq!(
        s.failed_attempts(ada.user_id).await,
        3,
        "a locked account is not counted"
    );

    let mut tx =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(sql::delete_credential(&mut tx, ada.user_id).await.unwrap());
    tx.commit().await.unwrap();
    let missing = s.change(Some(&access), PASSWORD, NEW_PASSWORD).await;
    assert_eq!((missing.status, missing.body.as_str()), (400, wrong.body.as_str()));
}

/// C15, finding 8: every current-password check runs one argon2id and one bcrypt computation,
/// and every failure answers no sooner than `identity.sign-in.min-failure-ms`.
#[sqlx::test(migrations = false)]
async fn equal_work(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![("identity.sign-in.min-failure-ms", json!(300))],
        false,
    )
    .await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);
    let counts = s.h.state.hasher.counts();
    let mut admin = s.tdb.admin().await;
    for case in ["wrong", "locked", "missing", "reused"] {
        match case {
            "locked" => {
                sqlx::query(
                    "UPDATE identity.password_credential SET locked_until = now() + interval '1 day' WHERE user_id = $1",
                )
                .bind(ada.user_id)
                .execute(&mut admin)
                .await
                .unwrap();
            }
            "missing" => {
                sqlx::query("DELETE FROM identity.password_credential WHERE user_id = $1")
                    .bind(ada.user_id)
                    .execute(&mut admin)
                    .await
                    .unwrap();
            }
            "reused" => {
                let values = s.h.state.settings.platform();
                let hash =
                    s.h.state
                        .hasher
                        .hash(Secret::new(PASSWORD.to_owned()), values.argon2(), values.hash_queue())
                        .await
                        .unwrap()
                        .unwrap();
                s.store_hash(ada.user_id, &hash).await;
            }
            _ => {}
        }
        let current = if case == "wrong" {
            "wrong password here"
        } else {
            PASSWORD
        };
        let new = if case == "reused" { PASSWORD } else { NEW_PASSWORD };
        let (argon2, bcrypt) = (counts.argon2(), counts.bcrypt());
        let started = Instant::now();
        let answer = s.change(Some(&access), current, new).await;
        let elapsed = started.elapsed();
        assert_eq!(answer.status, 400, "{case}: {}", answer.body);
        assert_eq!(
            (counts.argon2() - argon2, counts.bcrypt() - bcrypt),
            (1, 1),
            "{case}: one argon2id and one bcrypt"
        );
        if case == "reused" {
            assert_eq!(answer.json()["errors"][0]["detail"], PASSWORD_REUSED.en());
            assert_eq!(answer.json()["errors"][0]["code"], "VALIDATION_FAILED");
        } else {
            assert!(elapsed >= Duration::from_millis(300), "{case}: {elapsed:?}");
        }
    }
}

/// C15, spec 06 finding 1: a grant holder (a platform admin) changes their own password.
#[sqlx::test(migrations = false)]
async fn grant_holder_changes_own(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let mut root = s.user_with_password("root@example.test", PASSWORD).await;
    root.platform_admin = true;
    s.h.core.put_principal(root.clone());
    let (tokens, _) = s.tokens(&mut Jar::default(), "root@example.test").await;
    let answer = s.change(Some(&access_of(&tokens)), PASSWORD, NEW_PASSWORD).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    assert_password_change(&answer);
    assert!(!s.signs_in("root@example.test", PASSWORD).await);
    assert!(s.signs_in("root@example.test", NEW_PASSWORD).await);
    let credential = s.credential(root.user_id).await.unwrap();
    assert!(credential.password_hash.expose().starts_with("{argon2}$argon2id$"));
    assert_eq!(credential.failed_attempts, 0);
}

/// C15, finding 13: the caller's grant survives (its access and refresh tokens keep working);
/// every other grant is revoked (`password-change`) and every session ends, the caller's too.
#[sqlx::test(migrations = false)]
async fn caller_grant_survives_every_session_ends(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut here = Jar::default();
    let (mine, mut my_refresh) = s.tokens(&mut here, "ada@example.test").await;
    let mut there = Jar::default();
    let (other, mut other_refresh) = s.tokens(&mut there, "ada@example.test").await;
    let keys = [
        s.session_key_of(ada.user_id, &here),
        s.session_key_of(ada.user_id, &there),
    ];

    let answer = s.change(Some(&access_of(&mine)), PASSWORD, NEW_PASSWORD).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    assert_eq!(answer.headers["cache-control"], "no-store");

    assert_eq!(s.userinfo(&access_of(&mine)).await.status, 200, "the caller's grant");
    assert_eq!(s.refresh(&mut my_refresh).await.status, 200, "the caller's refresh");
    assert_eq!(s.userinfo(&access_of(&other)).await.status, 401);
    assert_eq!(s.refresh(&mut other_refresh).await.status, 400);
    assert_eq!(s.revoke_reasons(ada.user_id).await, vec!["password-change"]);
    assert_eq!(s.live_grants(ada.user_id).await, 1);
    for key in &keys {
        assert!(!s.has_session(key).await, "every session ends");
    }
    // The next authorization request in this browser asks for the new password.
    let again = s.authorize(&mut here).await;
    assert_eq!(again.status, 302);
    assert!(
        again.location().contains("/login?auth_request="),
        "{}",
        again.location()
    );
}

/// Finding 2: a grant created before the user's or the tenant's last status change is `401`.
#[sqlx::test(migrations = false)]
async fn grant_older_than_status_change_is_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let stored = s.credential(ada.user_id).await.unwrap().password_hash;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    s.h.core
        .change_principal(s.tenant, ada.user_id, |p| p.status = "ACTIVE".to_owned());
    assert_unauthorized(
        &s.change(Some(&access_of(&tokens)), PASSWORD, NEW_PASSWORD).await,
        "user",
    );

    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);
    assert_eq!(
        s.change(Some(&access), "wrong password here", NEW_PASSWORD)
            .await
            .status,
        400
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    s.h.core.set_status(s.tenant, "ACTIVE");
    s.h.state
        .tenants
        .apply(&kn_nats::testing::reloaded_delivery())
        .await
        .unwrap();
    assert_unauthorized(&s.change(Some(&access), PASSWORD, NEW_PASSWORD).await, "tenant");

    // A user that is not `ACTIVE`, or gone from core.
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);
    s.h.core.put_principal(Principal {
        status: "INACTIVE".to_owned(),
        ..s.h.core.principal(s.tenant, ada.user_id).await.unwrap()
    });
    assert_unauthorized(&s.change(Some(&access), PASSWORD, NEW_PASSWORD).await, "inactive");
    s.h.core.remove_principal(s.tenant, ada.user_id);
    assert_unauthorized(&s.change(Some(&access), PASSWORD, NEW_PASSWORD).await, "gone");
    let now = s.credential(ada.user_id).await.unwrap().password_hash;
    assert_eq!(now.expose(), stored.expose(), "nothing changed");
}

/// Review finding 2: the change re-reads the caller's grant under the user lock. A revoke that
/// commits after authentication, while the change waits on the lock, answers `401`, and the
/// password stays.
#[sqlx::test(migrations = false)]
async fn grant_revoked_while_waiting_on_the_lock_is_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let stored = s.credential(ada.user_id).await.unwrap().password_hash;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);
    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, ada.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let revoke = async {
        // The change authenticated and now waits on the lock: revoke its grant meanwhile.
        s.wait_for_lock_waiters(1).await;
        sqlx::query("UPDATE identity.grant SET revoked_at = now(), revoke_reason = 'sign-out' WHERE user_id = $1")
            .bind(ada.user_id)
            .execute(&mut holder)
            .await
            .unwrap();
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let (answer, ()) = tokio::join!(s.change(Some(&access), PASSWORD, NEW_PASSWORD), revoke);
    assert_unauthorized(&answer, "revoked while waiting");
    let now = s.credential(ada.user_id).await.unwrap().password_hash;
    assert_eq!(now.expose(), stored.expose(), "nothing changed");
    assert!(s.signs_in("ada@example.test", PASSWORD).await);
}

/// Review finding 7: sign-in re-checks the hash under the user lock. A password change that
/// commits after the sign-in verified the old password, while the sign-in waits on the lock,
/// fails the sign-in like a wrong password: no session, no code, nothing counted.
#[sqlx::test(migrations = false)]
async fn sign_in_racing_a_password_change_fails_like_a_wrong_password(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let values = s.h.state.settings.platform();
    let changed =
        s.h.state
            .hasher
            .hash(
                Secret::new(NEW_PASSWORD.to_owned()),
                values.argon2(),
                values.hash_queue(),
            )
            .await
            .unwrap()
            .unwrap();
    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, ada.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let change = async {
        // The sign-in verified the password and now waits on the lock: change it meanwhile.
        s.wait_for_lock_waiters(1).await;
        sqlx::query("UPDATE identity.password_credential SET password_hash = $2 WHERE user_id = $1")
            .bind(ada.user_id)
            .bind(changed.expose())
            .execute(&mut holder)
            .await
            .unwrap();
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let mut jar = Jar::default();
    let (posted, ()) = tokio::join!(s.sign_in(&mut jar, "ada@example.test", PASSWORD), change);
    assert_eq!(posted.status, 200, "{}", posted.body);
    assert!(posted.body.contains("Invalid email or password."), "{}", posted.body);
    assert!(jar.session().is_none(), "no session cookie");
    assert_eq!(s.h.kv.len(crate::store::kv::Bucket::Sessions), 0, "no session");
    assert_eq!(s.failed_attempts(ada.user_id).await, 0, "nothing counted");
    assert!(s.signs_in("ada@example.test", NEW_PASSWORD).await);
}

/// Findings 9 and 14: two changes meet at the user lock; one wins, the other answers `409`
/// `CONFLICT` and counts nothing.
#[sqlx::test(migrations = false)]
async fn concurrent_changes_one_wins(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);

    let mut barrier =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sql::lock_user(&mut barrier, ada.user_id).await.unwrap();
    let (first, second, ()) = tokio::join!(
        s.change(Some(&access), PASSWORD, NEW_PASSWORD),
        s.change(Some(&access), PASSWORD, THIRD_PASSWORD),
        async {
            s.wait_for_lock_waiters(2).await;
            barrier.commit().await.unwrap();
        }
    );
    let mut statuses = [first.status, second.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 409], "{} / {}", first.body, second.body);
    let (loser, winner_password) = if first.status == 409 {
        (&first, THIRD_PASSWORD)
    } else {
        (&second, NEW_PASSWORD)
    };
    assert_eq!(
        loser.json(),
        json!({"jsonapi": {"version": "1.1"}, "errors": [{
            "status": "409", "code": "CONFLICT", "title": "Conflict",
            "detail": PASSWORD_CHANGED_MEANWHILE.en(),
            "meta": {"requestId": "req-1", "path": CHANGE},
        }]})
    );
    assert_eq!(s.failed_attempts(ada.user_id).await, 0, "the loser counts nothing");
    assert!(s.signs_in("ada@example.test", winner_password).await);
}

/// Spec p2/11: a wait on the user lock past the floor still answers the race's loser `409`.
#[sqlx::test(migrations = false)]
async fn conflict_past_the_floor_answers_409(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);
    let mut barrier =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sql::lock_user(&mut barrier, ada.user_id).await.unwrap();
    let (first, second, ()) = tokio::join!(
        s.change(Some(&access), PASSWORD, NEW_PASSWORD),
        s.change(Some(&access), PASSWORD, THIRD_PASSWORD),
        async {
            s.wait_for_lock_waiters(2).await;
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            barrier.commit().await.unwrap();
        }
    );
    let mut statuses = [first.status, second.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 409], "{} / {}", first.body, second.body);
}

/// C17, Q18: a direct login records its grant, so a password change revokes it.
#[sqlx::test(migrations = false)]
async fn direct_login_grant_is_revoked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![("identity.direct-login.enabled", json!(true))],
        true,
    )
    .await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let direct = s.direct("ada@example.test", PASSWORD).await;
    assert_eq!(direct.status, 200, "{}", direct.body);
    let direct_access = access_of(&direct.json());
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let answer = s.change(Some(&access_of(&tokens)), PASSWORD, NEW_PASSWORD).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    assert_eq!(s.userinfo(&direct_access).await.status, 401);
    assert_eq!(s.revoke_reasons(ada.user_id).await, vec!["password-change"]);
}

/// C17: the correct password of a flagged credential gets `403` `credentials_expired` at
/// direct login, no token, and is not counted; a wrong one is still `401` and counted.
#[sqlx::test(migrations = false)]
async fn direct_login_flagged_is_credentials_expired(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(
        pool,
        connect,
        vec![("identity.direct-login.enabled", json!(true))],
        true,
    )
    .await;
    let root = s.flagged_user("root@example.test", PASSWORD).await;
    let answer = s.direct("root@example.test", PASSWORD).await;
    assert_eq!(answer.status, 403, "{}", answer.body);
    assert_eq!(
        answer.json(),
        json!({
            "error": "credentials_expired",
            "error_description": "Password must be changed before this account can authenticate",
        })
    );
    assert_eq!(s.failed_attempts(root.user_id).await, 0);
    assert_eq!(s.live_grants(root.user_id).await, 0);
    let wrong = s.direct("root@example.test", "wrong password here").await;
    assert_eq!(wrong.status, 401);
    assert_eq!(s.failed_attempts(root.user_id).await, 1);
}

/// R14, C16: a flagged credential's sign-in shows the change form (no session, no code); the
/// change finishes the sign-in at the client; the ticket works once.
#[sqlx::test(migrations = false)]
async fn ticket_is_single_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let root = s.flagged_user("root@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let form = s.sign_in(&mut jar, "root@example.test", PASSWORD).await;
    assert_eq!(form.status, 200, "{}", form.body);
    assert!(jar.session().is_none(), "no session");
    assert!(s.h.core.logins().is_empty(), "no login recorded yet");
    let csp = form.headers["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("form-action 'self' http://localhost:5173"), "{csp}");
    let ticket = hidden(&form.body, "change_request");
    assert_eq!(s.h.kv.len(crate::store::kv::Bucket::Tickets), 1);

    let done = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(done.status, 303, "{}", done.body);
    assert!(done.location().starts_with(REDIRECT), "{}", done.location());
    assert_eq!(done.location_query()["state"], "s1");
    assert!(jar.session().is_some(), "the sign-in finished");
    assert_eq!(s.h.core.logins(), vec![(s.tenant, root.user_id)]);
    let redeemed = s.redeem(&done.location_query()["code"]).await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
    let credential = s.credential(root.user_id).await.unwrap();
    assert!(!credential.force_change);
    assert!(s.signs_in("root@example.test", NEW_PASSWORD).await);

    let again = s
        .change_form(
            &mut Jar(jar.0.clone()),
            &ticket,
            NEW_PASSWORD,
            THIRD_PASSWORD,
            THIRD_PASSWORD,
        )
        .await;
    assert_eq!(again.status, 303);
    assert!(
        again
            .location()
            .starts_with(&format!("{ISSUER_BASE}/{SLUG}/oauth2/authorize?")),
        "a used ticket restarts the request: {}",
        again.location()
    );
    assert!(s.signs_in("root@example.test", NEW_PASSWORD).await, "nothing changed");
}

/// C16 (C5): only the browser the ticket is bound to may post it; another gets "Sign-in error"
/// and nothing is checked or counted.
#[sqlx::test(migrations = false)]
async fn ticket_is_bound_to_the_browser(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let root = s.flagged_user("root@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let ticket = s.ticket(&mut jar, "root@example.test").await;
    let mut stranger = Jar::default();
    s.authorize(&mut stranger).await;
    let refused = s
        .change_form(
            &mut stranger,
            &ticket,
            "wrong password here",
            NEW_PASSWORD,
            NEW_PASSWORD,
        )
        .await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    assert!(refused.body.contains("<title>Tenant acme</title>"));
    assert_eq!(s.failed_attempts(root.user_id).await, 0, "nothing checked");
    let done = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(done.status, 303, "{}", done.body);
}

/// C16 (R9): an expired ticket restarts the request; an `authorize_url` that fails the check
/// shows "Sign-in error".
#[sqlx::test(migrations = false)]
async fn expired_ticket_restarts_the_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.flagged_user("root@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let ticket = s.ticket(&mut jar, "root@example.test").await;
    s.h.clock.advance(Duration::from_secs(1801));
    let expired = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(expired.status, 303, "{}", expired.body);
    assert!(
        expired
            .location()
            .starts_with(&format!("{ISSUER_BASE}/{SLUG}/oauth2/authorize?")),
        "{}",
        expired.location()
    );
    assert!(
        expired
            .headers
            .get_all(SET_COOKIE)
            .iter()
            .any(|c| c.to_str().unwrap().contains("-notice=expired")),
        "the notice cookie"
    );
    let bad = s
        .form(
            &format!("/{SLUG}/change-password"),
            &jar,
            &[
                ("change_request", ticket.as_str()),
                ("authorize_url", "https://evil.test/acme/oauth2/authorize?a=1"),
                ("currentPassword", PASSWORD),
                ("newPassword", NEW_PASSWORD),
                ("confirmPassword", NEW_PASSWORD),
            ],
        )
        .await;
    assert_eq!(bad.status, 400);
    assert!(bad.body.contains("<title>Tenant acme</title>"));
}

/// C16: every refusal re-renders the form with the same ticket; finding 14: a rehash-guard miss
/// re-renders "Your password changed meanwhile. Try again." and counts nothing; the ticket still
/// works.
#[sqlx::test(migrations = false)]
async fn guard_miss_rerenders_and_counts_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let root = s.flagged_user("root@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let ticket = s.ticket(&mut jar, "root@example.test").await;
    for (current, new, confirm, text) in [
        (
            PASSWORD,
            NEW_PASSWORD,
            THIRD_PASSWORD,
            crate::pages::PASSWORDS_DIFFER.en(),
        ),
        (
            "wrong password here",
            NEW_PASSWORD,
            NEW_PASSWORD,
            CURRENT_PASSWORD_INCORRECT.en(),
        ),
        (PASSWORD, PASSWORD, PASSWORD, PASSWORD_REUSED.en()),
        (PASSWORD, "short", "short", "Password must be at least 15 characters"),
    ] {
        let answer = s.change_form(&mut jar, &ticket, current, new, confirm).await;
        assert_eq!(answer.status, 200, "{text}: {}", answer.body);
        assert!(answer.body.contains(text), "{text}: {}", answer.body);
        assert_eq!(hidden(&answer.body, "change_request"), ticket);
    }
    assert_eq!(s.failed_attempts(root.user_id).await, 1, "only the wrong password");

    // A concurrent rehash between the check and the write.
    let mut barrier =
        s.h.state
            .db
            .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sql::lock_user(&mut barrier, root.user_id).await.unwrap();
    let values = s.h.state.settings.platform();
    let rehashed =
        s.h.state
            .hasher
            .hash(Secret::new(PASSWORD.to_owned()), values.argon2(), values.hash_queue())
            .await
            .unwrap()
            .unwrap();
    let mut posting = Jar(jar.0.clone());
    let (missed, ()) = tokio::join!(
        s.change_form(&mut posting, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD),
        async {
            s.wait_for_lock_waiters(1).await;
            let mut admin = s.tdb.admin().await;
            sqlx::query("UPDATE identity.password_credential SET password_hash = $2 WHERE user_id = $1")
                .bind(root.user_id)
                .bind(rehashed.expose())
                .execute(&mut admin)
                .await
                .unwrap();
            barrier.commit().await.unwrap();
        }
    );
    assert_eq!(missed.status, 200, "{}", missed.body);
    assert!(missed.body.contains(PASSWORD_CHANGED_MEANWHILE.en()), "{}", missed.body);
    assert_eq!(s.failed_attempts(root.user_id).await, 1, "the miss counts nothing");
    assert!(s.credential(root.user_id).await.unwrap().force_change);

    let done = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(done.status, 303, "the ticket survived the miss: {}", done.body);
}

/// Spec p2/40 rule 2 (G2), D3: negotiation answers before the tenant, the bearer or the body is
/// read. A body that is not `application/vnd.api+json` (or has a foreign parameter) is `415`; an
/// `Accept` whose JSON:API instances all carry a foreign parameter is `406`; a query parameter is
/// `400`. Then, after authentication, rule 6: a wrong `data.type` is `409`, a `data.id` `403`.
#[sqlx::test(migrations = false)]
async fn negotiation_and_document_checks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let bearer = ("authorization", format!("Bearer {}", access_of(&tokens)));
    let body = change_body(PASSWORD, NEW_PASSWORD);
    let send = |path: String, headers: Vec<(&'static str, String)>, content_type: &'static str, body: String| {
        let s = &s;
        async move { s.send("POST", &path, None, &headers, Some((content_type, body))).await }
    };
    for content_type in [
        "application/json",
        "application/x-www-form-urlencoded",
        "application/vnd.api+json; charset=utf-8",
    ] {
        for path in [CHANGE.to_owned(), format!("/{SLUG}/claim-links")] {
            // No bearer: negotiation answers before authentication.
            let answer = send(path.clone(), vec![], content_type, body.clone()).await;
            assert_eq!(answer.status, 415, "{path} {content_type}: {}", answer.body);
            assert_eq!(answer.headers["content-type"], "application/vnd.api+json");
            assert_eq!(answer.json()["errors"][0]["code"], "UNSUPPORTED_MEDIA_TYPE");
            assert_eq!(answer.json()["errors"][0]["source"], json!({"header": "Content-Type"}));
        }
    }
    let accept = ("accept", "application/vnd.api+json; charset=utf-8".to_owned());
    let answer = send(
        CHANGE.to_owned(),
        vec![accept],
        "application/vnd.api+json",
        body.clone(),
    )
    .await;
    assert_eq!(answer.status, 406, "{}", answer.body);
    assert_eq!(answer.json()["errors"][0]["code"], "NOT_ACCEPTABLE");
    let answer = send(
        format!("{CHANGE}?include=x"),
        vec![],
        "application/vnd.api+json",
        body.clone(),
    )
    .await;
    assert_eq!(answer.status, 400, "{}", answer.body);
    assert_eq!(answer.json()["errors"][0]["source"], json!({"parameter": "include"}));

    let wrong_type = json!({"data": {"type": "users", "attributes": {}}}).to_string();
    let answer = send(
        CHANGE.to_owned(),
        vec![bearer.clone()],
        "application/vnd.api+json",
        wrong_type,
    )
    .await;
    assert_eq!(answer.status, 409, "{}", answer.body);
    assert_eq!(answer.json()["errors"][0]["code"], "TYPE_CONFLICT");
    assert_eq!(answer.json()["errors"][0]["source"], json!({"pointer": "/data/type"}));
    let with_id = json!({"data": {"type": "password-changes", "id": "x",
        "attributes": {"currentPassword": PASSWORD, "newPassword": NEW_PASSWORD}}})
    .to_string();
    let answer = send(CHANGE.to_owned(), vec![bearer], "application/vnd.api+json", with_id).await;
    assert_eq!(answer.status, 403, "{}", answer.body);
    assert_eq!(answer.json()["errors"][0]["code"], "CLIENT_ID_UNSUPPORTED");
    assert_eq!(answer.json()["errors"][0]["source"], json!({"pointer": "/data/id"}));
    assert!(s.signs_in("ada@example.test", PASSWORD).await, "nothing changed");
}

/// A new administrative reset invalidates an outstanding forced-change ticket even when
/// the password hash and force-change flag have not changed. The monotone epoch is authority.
#[sqlx::test(migrations = false)]
async fn later_admin_reset_invalidates_earlier_forced_change_ticket(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let root = s.flagged_user("reset-epoch@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let ticket = s.ticket(&mut jar, "reset-epoch@example.test").await;
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, root.user_id).await.unwrap();
    assert!(sql::force_password_change(&mut tx, &lock).await.unwrap());
    tx.commit().await.unwrap();
    let refused = s
        .change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(refused.status, 200);
    assert!(refused.body.contains(PASSWORD_CHANGED_MEANWHILE.en()));
    assert!(s.credential(root.user_id).await.unwrap().force_change);
    assert_eq!(s.failed_attempts(root.user_id).await, 0);
    // A new real password check captures the new epoch; it is not permanently denied.
    let current = s.ticket(&mut jar, "reset-epoch@example.test").await;
    let changed = s
        .change_form(&mut jar, &current, PASSWORD, NEW_PASSWORD, NEW_PASSWORD)
        .await;
    assert_eq!(changed.status, 303);
}

async fn stale_self_change_after_committed_lifecycle_aba(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    tenant_lifecycle: bool,
) {
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let user = s.user_with_password("lifecycle-aba@example.test", PASSWORD).await;
    let before = s.credential(user.user_id).await.unwrap().password_hash;
    let (tokens, _) = s.tokens(&mut Jar::default(), user.login()).await;
    let access = access_of(&tokens);
    let (entered, release) = s.h.state.hasher.pause_next_hash();
    let changing = s.change(Some(&access), PASSWORD, NEW_PASSWORD);
    let lifecycle = async {
        // The actual public request has already authenticated its grant and is now paused
        // before new hashing, outside B. A separate PostgreSQL connection commits both
        // lifecycle transitions; this harness intentionally runs no asynchronous sweep.
        tokio::time::timeout(Duration::from_secs(3), entered.notified())
            .await
            .unwrap();
        let mut admin = s.tdb.admin().await;
        if tenant_lifecycle {
            for status in ["SUSPENDED", "ACTIVE"] {
                sqlx::query("UPDATE tenant SET status=$2,status_changed_at=clock_timestamp(),updated_at=clock_timestamp() WHERE id=$1")
                    .bind(s.tenant).bind(status).execute(&mut admin).await.unwrap();
            }
        } else {
            for status in ["INACTIVE", "ACTIVE"] {
                sqlx::query("UPDATE platform_user SET status=$3,status_changed_at=clock_timestamp(),updated_at=clock_timestamp() WHERE tenant_id=$1 AND id=$2")
                    .bind(s.tenant).bind(user.user_id).bind(status).execute(&mut admin).await.unwrap();
            }
        }
        let live: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM identity.grant WHERE tenant_id=$1 AND user_id=$2 AND revoked_at IS NULL)",
        )
        .bind(s.tenant)
        .bind(user.user_id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert!(
            live,
            "delayed sweep has not materialized revocation; final B must enforce lifecycle"
        );
        release.notify_one();
    };
    let (answer, ()) = tokio::join!(changing, lifecycle);
    let unchanged = s.credential(user.user_id).await.unwrap().password_hash == before;
    assert!(
        answer.status == 401 && unchanged,
        "stale lifecycle grant: status={}, password_unchanged={unchanged}",
        answer.status
    );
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
    assert_eq!(count, 0, "refused lifecycle grant creates no password-change notice");
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn self_change_rejects_user_status_aba_after_authentication_before_hash(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    stale_self_change_after_committed_lifecycle_aba(pool, connect, false).await;
}
#[sqlx::test(migrations = false)]
async fn self_change_rejects_tenant_status_aba_after_authentication_before_hash(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    stale_self_change_after_committed_lifecycle_aba(pool, connect, true).await;
}

async fn stale_forced_ticket_after_committed_metadata_aba(pool: PgPoolOptions, connect: PgConnectOptions, kind: &str) {
    let s = stack_with_pool_max(pool, connect, Vec::new(), false, Some(1)).await;
    let user = s.flagged_user("forced-metadata-aba@example.test", PASSWORD).await;
    let before = s.credential(user.user_id).await.unwrap().password_hash;
    let mut jar = Jar::default();
    let ticket = s.ticket(&mut jar, user.login()).await;
    let (entered, release) = s.h.state.hasher.pause_next_hash();
    let changing = s.change_form(&mut jar, &ticket, PASSWORD, NEW_PASSWORD, NEW_PASSWORD);
    let metadata = async {
        tokio::time::timeout(Duration::from_secs(3), entered.notified())
            .await
            .unwrap();
        let mut admin = s.tdb.admin().await;
        match kind {
            "tenant" => {
                for status in ["SUSPENDED", "ACTIVE"] {
                    sqlx::query("UPDATE tenant SET status=$2,status_changed_at=clock_timestamp(),updated_at=clock_timestamp() WHERE id=$1")
                    .bind(s.tenant).bind(status).execute(&mut admin).await.unwrap();
                }
            }
            "user" => {
                for status in ["INACTIVE", "ACTIVE"] {
                    sqlx::query("UPDATE platform_user SET status=$3,status_changed_at=clock_timestamp(),updated_at=clock_timestamp() WHERE tenant_id=$1 AND id=$2")
                    .bind(s.tenant).bind(user.user_id).bind(status).execute(&mut admin).await.unwrap();
                }
            }
            "email" => {
                for email in ["temporary-forced-aba@example.test", user.login()] {
                    sqlx::query(
                        "UPDATE platform_user SET email=$3,updated_at=clock_timestamp() WHERE tenant_id=$1 AND id=$2",
                    )
                    .bind(s.tenant)
                    .bind(user.user_id)
                    .bind(email)
                    .execute(&mut admin)
                    .await
                    .unwrap();
                }
            }
            _ => panic!("closed metadata fault fixture"),
        }
        release.notify_one();
    };
    let (answer, ()) = tokio::join!(changing, metadata);
    let credential = s.credential(user.user_id).await.unwrap();
    let unchanged = credential.password_hash == before;
    assert!(
        answer.status != 303 && unchanged && credential.force_change,
        "stale forced ticket after {kind} ABA: status={}, password_unchanged={unchanged}, force_change={}",
        answer.status,
        credential.force_change
    );
    assert_eq!(
        s.h.kv.len(crate::store::kv::Bucket::Sessions),
        0,
        "stale ticket creates no authenticated session"
    );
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
    assert_eq!(count, 0, "stale forced ticket creates no password-change notice");
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn forced_ticket_rejects_user_status_aba_after_lookup_before_hash(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    stale_forced_ticket_after_committed_metadata_aba(pool, connect, "user").await;
}
#[sqlx::test(migrations = false)]
async fn forced_ticket_rejects_tenant_status_aba_after_lookup_before_hash(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    stale_forced_ticket_after_committed_metadata_aba(pool, connect, "tenant").await;
}
#[sqlx::test(migrations = false)]
async fn forced_ticket_rejects_email_aba_after_lookup_before_hash(pool: PgPoolOptions, connect: PgConnectOptions) {
    stale_forced_ticket_after_committed_metadata_aba(pool, connect, "email").await;
}

/// The last sign-in is the fifth password attempt from one address, and every attempt holds its
/// admission permit until the failure floor, a successful one too (spec p2/11 C14). The seeded
/// address limit of 4 refuses the fifth with a `503` when the first four end within the floor, so
/// this test raises it.
#[sqlx::test(migrations = false)]
async fn portal_existing_password_user_keeps_own_self_and_forced_change_flows(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let values = vec![(crate::settings::ADMISSION_ADDRESS, json!(8))];
    let s = stack_with_pool_max(pool, connect, values, false, Some(1)).await;
    let user = s.user_with_kind("portal-own-password@example.test", "PORTAL").await;
    let values = s.h.state.settings.platform();
    let hash =
        s.h.state
            .hasher
            .hash(Secret::new(PASSWORD.to_owned()), values.argon2(), values.hash_queue())
            .await
            .unwrap()
            .unwrap();
    s.store_hash(user.user_id, &hash).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), user.login()).await;
    let access = access_of(&tokens);
    let changed = s.change(Some(&access), PASSWORD, NEW_PASSWORD).await;
    assert_eq!(changed.status, 201, "existing PORTAL self-service password mutation");
    let scope = crate::store::scope(s.tenant_id());
    let mut tx =
        s.h.state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = sql::lock_user(&mut tx, user.user_id).await.unwrap();
    assert!(sql::force_password_change(&mut tx, &lock).await.unwrap());
    tx.commit().await.unwrap();
    let mut jar = Jar::default();
    let form = s.sign_in(&mut jar, user.login(), NEW_PASSWORD).await;
    assert_eq!(form.status, 200, "existing PORTAL forced-change ticket");
    let ticket = hidden(&form.body, "change_request");
    let changed = s
        .change_form(&mut jar, &ticket, NEW_PASSWORD, THIRD_PASSWORD, THIRD_PASSWORD)
        .await;
    assert_eq!(changed.status, 303, "existing PORTAL forced password mutation");
    let signed_in = s.sign_in(&mut Jar::default(), user.login(), THIRD_PASSWORD).await;
    assert_eq!(signed_in.status, 303, "the new password signs in: {}", signed_in.body);
    assert!(!s.credential(user.user_id).await.unwrap().force_change);
}

/// Kn-dev spec p9/09 R29: at sign-in a password expires at the shortest non-zero maximum age of
/// the tenant's and of every live assignment's node (core combines each along its path): a
/// node's 30 days beside the tenant's 90 expire a 31-day-old password; a node's `0` loosens
/// nothing; with the node assignment gone the tenant's 90 apply again.
#[sqlx::test(migrations = false)]
async fn expiry_takes_the_shortest_node_age(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::core_client::{NodePasswordPolicy, SignInPolicy};
    let s = stack_with(pool, connect, vec![(crate::settings::MAX_AGE_DAYS, json!(90))], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let strict = s.h.core.add_node("Strict", None);
    let open = s.h.core.add_node("Open", None);
    let node_age = |days: u32| SignInPolicy {
        password: Some(NodePasswordPolicy {
            min_length: 8,
            max_age_days: days,
            ..NodePasswordPolicy::default()
        }),
        ..SignInPolicy::default()
    };
    s.h.core.set_node_policy(strict, node_age(30));
    s.h.core.set_node_policy(open, node_age(0));
    let at_open = s.h.core.add_assignment(s.tenant, ada.user_id, open, "Open", &[]);
    s.age_password(ada.user_id, 31).await;
    assert!(
        s.signs_in("ada@example.test", PASSWORD).await,
        "0 loosens nothing, 90 holds"
    );
    let at_strict = s.h.core.add_assignment(s.tenant, ada.user_id, strict, "Strict", &[]);
    let form = s.sign_in(&mut Jar::default(), "ada@example.test", PASSWORD).await;
    assert_eq!(form.status, 200, "the change form: {}", form.body);
    assert!(
        form.body.contains(crate::pages::PASSWORD_EXPIRED_NOTICE.en()),
        "{}",
        form.body
    );
    s.h.core.remove_assignment(at_strict);
    s.h.core.remove_assignment(at_open);
    assert!(s.signs_in("ada@example.test", PASSWORD).await, "the tenant's 90 again");
}

/// The issuer base of a local stack, and the host its edge forwards.
const LOCAL_ISSUER: &str = "http://localhost:8080/auth";
const LOCAL_HOST: &str = "localhost:8080";

/// A served stack under `issuer` whose edge forwards `host`, with direct login on.
async fn stack_behind(issuer: &str, host: &str, pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    let values = vec![("identity.direct-login.enabled", json!(true))];
    let mut s = stack_at(issuer, pool, connect, values, true, None, None).await;
    s.host = Some(host.to_owned());
    s
}

impl Stack {
    /// Marks `user`'s credential as `kn bootstrap` stores a local stack's password (kn-dev spec
    /// ops/dev-quickstart C1), or unmarks it, with no failure counted yet.
    async fn mark_loopback_only(&self, user: Uuid, marked: bool) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "UPDATE identity.password_credential SET loopback_only = $2, failed_attempts = 0, locked_until = NULL \
             WHERE user_id = $1",
        )
        .bind(user)
        .bind(marked)
        .execute(&mut admin)
        .await
        .unwrap();
    }

    /// The right password at the sign-in form, direct login and the password change: each answers
    /// exactly as it does for a wrong one, and counts the failure. `access` is a live token.
    async fn refused_everywhere(&self, email: &str, user: Uuid, access: &str, case: &str) {
        // The form's page carries this attempt's own request id and nonces: compare without them.
        let text = |answer: &Answer| {
            let request = hidden(&answer.body, "auth_request");
            let mut body = answer.body.replace(&request, "");
            while let Some(start) = body.find("nonce=\"") {
                let end = start + 7 + body[start + 7..].find('"').unwrap();
                body.replace_range(start..=end, "");
            }
            body
        };
        let form = self.sign_in(&mut Jar::default(), email, PASSWORD).await;
        let wrong = self.sign_in(&mut Jar::default(), email, "wrong password here").await;
        assert_eq!(form.status, wrong.status, "{case}: {}", form.body);
        assert_ne!(form.status, 303, "{case}");
        assert_eq!(text(&form), text(&wrong), "{case}");

        let direct = self.direct(email, PASSWORD).await;
        assert_eq!(direct.status, 401, "{case}: {}", direct.body);
        assert_eq!(direct.json()["error"], "invalid_credentials", "{case}");

        let change = self.change(Some(access), PASSWORD, NEW_PASSWORD).await;
        assert_eq!(change.status, 400, "{case}: {}", change.body);
        assert_eq!(change.json()["errors"][0]["code"], "CURRENT_PASSWORD_INVALID", "{case}");

        assert_eq!(self.failed_attempts(user).await, 4, "{case}: every attempt counts");
        self.mark_loopback_only(user, true).await;
    }
}

/// Kn-dev spec ops/dev-quickstart C2: under an issuer that is not this computer's own, the
/// password of a local stack is a wrong password at every check, also at the issuer's own host and
/// with a forwarded loopback one.
#[sqlx::test(migrations = false)]
async fn a_loopback_only_credential_is_a_wrong_password_under_a_public_issuer(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let mut s = stack_behind(ISSUER_BASE, "auth.example.test", pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);
    s.mark_loopback_only(ada.user_id, true).await;
    for host in [Some("auth.example.test"), Some("localhost:8080"), None] {
        s.host = host.map(str::to_owned);
        s.refused_everywhere("ada@example.test", ada.user_id, &access, &format!("{host:?}"))
            .await;
    }
    // The mark alone decided it.
    s.mark_loopback_only(ada.user_id, false).await;
    assert!(s.signs_in("ada@example.test", PASSWORD).await);
}

/// Kn-dev spec ops/dev-quickstart C2: on a local stack the password counts at the issuer's own
/// host and port alone, so a page that points its own name at `127.0.0.1` cannot use it.
#[sqlx::test(migrations = false)]
async fn a_loopback_only_credential_is_a_wrong_password_from_another_host(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(
        captured
            .clone()
            .with_filter(tracing_subscriber::filter::LevelFilter::WARN),
    );
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _guard = tracing::subscriber::set_default(subscriber);
    let mut s = stack_behind(LOCAL_ISSUER, LOCAL_HOST, pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.mark_loopback_only(ada.user_id, true).await;

    // At the stack's own address it signs in, by the form and by direct login, with no change.
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let access = access_of(&tokens);
    let direct = s.direct("ada@example.test", PASSWORD).await;
    assert_eq!(direct.status, 200, "{}", direct.body);
    let refused = || {
        let lines = captured.0.lock().unwrap();
        lines
            .iter()
            .filter(|line| line.contains("credential.loopback-only-refused"))
            .count()
    };
    assert_eq!(refused(), 0);

    let hosts = [
        Some("rebound.example.test:8080"),
        Some("localhost:9090"),
        Some("localhost"),
        Some("127.0.0.1:8080"),
        Some("localhost:8080@rebound.example.test"),
        Some("localhost:8080/"),
        Some(""),
        None,
    ];
    for (done, host) in hosts.into_iter().enumerate() {
        s.host = host.map(str::to_owned);
        s.refused_everywhere("ada@example.test", ada.user_id, &access, &format!("{host:?}"))
            .await;
        assert!(refused() >= (done + 1) * 3, "{host:?}: a security line per refusal");
    }
    assert!(!captured.0.lock().unwrap().iter().any(|line| line.contains(PASSWORD)));

    s.host = Some(LOCAL_HOST.to_owned());
    assert!(s.signs_in("ada@example.test", PASSWORD).await);
}

/// Kn-dev spec ops/dev-quickstart C2: a password its user sets is an ordinary one, wherever the
/// stack answers.
#[sqlx::test(migrations = false)]
async fn setting_a_password_clears_the_mark(pool: PgPoolOptions, connect: PgConnectOptions) {
    let mut s = stack_behind(LOCAL_ISSUER, LOCAL_HOST, pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.mark_loopback_only(ada.user_id, true).await;
    let (tokens, _) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    assert!(
        s.credential(ada.user_id).await.unwrap().loopback_only,
        "a sign-in keeps it"
    );
    let changed = s.change(Some(&access_of(&tokens)), PASSWORD, NEW_PASSWORD).await;
    assert_eq!(changed.status, 201, "{}", changed.body);
    assert!(!s.credential(ada.user_id).await.unwrap().loopback_only);
    s.host = Some("other.example.test".to_owned());
    assert!(s.signs_in("ada@example.test", NEW_PASSWORD).await);
}
