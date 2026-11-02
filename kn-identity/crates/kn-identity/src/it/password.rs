//! Spec p1/09b → Password change (C15, C16, C17, R13, R14; findings 1, 2, 9, 13, 14), over a
//! migrated database. The self-service rows `identity_password::change::tests::*` that need a
//! database live here, beside `identity_password::change::it::*`; the forced rows
//! `identity_password::forced::tests::*` too.

use super::*;
use crate::core_client::CoreApi as _;
use crate::pages::{CURRENT_PASSWORD_INCORRECT, PASSWORD_CHANGED_MEANWHILE, PASSWORD_REUSED};
use crate::password::change::INVALID_TOKEN;

const CHANGE: &str = "/acme/auth/password/change";
const THIRD_PASSWORD: &str = "harbor violet copper summit 19";

fn change_body(current: &str, new: &str) -> String {
    json!({"data": {"type": "password-changes", "attributes": {"currentPassword": current, "newPassword": new}}})
        .to_string()
}

fn access_of(tokens: &Value) -> String {
    tokens["access_token"].as_str().unwrap().to_owned()
}

/// The `jti` of a JWT (its payload read without a check).
fn jti_of(token: &str) -> Uuid {
    let payload = token.split('.').nth(1).unwrap();
    let claims: Value = serde_json::from_slice(&crate::util::b64url_decode(payload).unwrap()).unwrap();
    Uuid::parse_str(claims["jti"].as_str().unwrap()).unwrap()
}

/// The value of the hidden field `name` in a rendered form.
fn hidden(html: &str, name: &str) -> String {
    let marker = format!(r#"name="{name}" value=""#);
    let start = html.find(&marker).unwrap_or_else(|| panic!("no {name} in {html}")) + marker.len();
    let end = html[start..].find('"').unwrap();
    html[start..start + end].to_owned()
}

impl Stack {
    /// `POST I/auth/password/change` with `bearer` and `X-Request-Id: req-1`.
    async fn change(&self, bearer: Option<&str>, current: &str, new: &str) -> Answer {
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
    async fn flagged_user(&self, email: &str, password: &str) -> Principal {
        let user = self.user_with_password(email, password).await;
        self.flag(user.user_id).await;
        user
    }

    async fn flag(&self, user: Uuid) {
        let mut admin = self.tdb.admin().await;
        sqlx::query("UPDATE identity.password_credential SET force_change = true WHERE user_id = $1")
            .bind(user)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    async fn failed_attempts(&self, user: Uuid) -> i32 {
        self.credential(user).await.unwrap().failed_attempts
    }

    /// Posts the change form with `ticket` from `jar`.
    async fn change_form(&self, jar: &mut Jar, ticket: &str, current: &str, new: &str, confirm: &str) -> Answer {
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
    async fn ticket(&self, jar: &mut Jar, email: &str) -> String {
        let form = self.sign_in(jar, email, PASSWORD).await;
        assert_eq!(form.status, 200, "{}", form.body);
        assert!(form.body.contains("You must change your password before continuing."));
        hidden(&form.body, "change_request")
    }

    /// Whether `password` signs `email` in now (a fresh browser).
    async fn signs_in(&self, email: &str, password: &str) -> bool {
        self.sign_in(&mut Jar::default(), email, password).await.status == 303
    }

    async fn direct(&self, email: &str, password: &str) -> Answer {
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
    let id = Uuid::parse_str(data["id"].as_str().unwrap()).unwrap();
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
            "detail": CURRENT_PASSWORD_INCORRECT,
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
            .begin_tenant(&crate::store::scope(s.tenant_id()))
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
            assert_eq!(answer.json()["errors"][0]["detail"], PASSWORD_REUSED);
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
            .begin_tenant(&crate::store::scope(s.tenant_id()))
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
            "detail": PASSWORD_CHANGED_MEANWHILE,
            "meta": {"requestId": "req-1", "path": CHANGE},
        }]})
    );
    assert_eq!(s.failed_attempts(ada.user_id).await, 0, "the loser counts nothing");
    assert!(s.signs_in("ada@example.test", winner_password).await);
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
    assert!(refused.body.contains("<title>Sign-in error</title>"));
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
    assert!(bad.body.contains("<title>Sign-in error</title>"));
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
        (PASSWORD, NEW_PASSWORD, THIRD_PASSWORD, crate::pages::PASSWORDS_DIFFER),
        (
            "wrong password here",
            NEW_PASSWORD,
            NEW_PASSWORD,
            CURRENT_PASSWORD_INCORRECT,
        ),
        (PASSWORD, PASSWORD, PASSWORD, PASSWORD_REUSED),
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
            .begin_tenant(&crate::store::scope(s.tenant_id()))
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
    assert!(missed.body.contains(PASSWORD_CHANGED_MEANWHILE), "{}", missed.body);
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
