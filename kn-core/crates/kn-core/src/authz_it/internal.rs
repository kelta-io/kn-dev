//! Kn-dev spec p5/03 C9 on the core process as `serve` wires it: `POST
//! /internal/users/{userId}/email-verifications`, kn-identity's stamp of a user's
//! `emailVerifiedAt`. The caller is a `Kn-System-Call` with `sub` `kn-identity`, verified with
//! kn-identity's JWKS (the stand-in of `system_calls`), never the internal token alone. Also the
//! user lookup's `anyStatus` (kn-dev spec p5/03, forgot-password).

use super::system_calls::{identity, system_call};
use super::*;

fn path(user: Uuid) -> String {
    format!("/internal/users/{user}/email-verifications")
}

async fn harness(pool: PgPoolOptions, connect: PgConnectOptions) -> Harness {
    let (identity, _) = identity().await;
    Harness::with_identity(
        pool,
        connect,
        &[],
        identity,
        core_modules::native::NativeAddresses::none(),
    )
    .await
}

/// One call: `token`, then `call` (`(module, tenant)` signs a fresh system call for this body)
/// or `raw` (a given header), and the exact body.
async fn post(
    h: &Harness,
    user: Uuid,
    token: Option<&str>,
    call: Option<(&str, Uuid)>,
    raw: Option<&str>,
    body: &Value,
) -> (StatusCode, Value) {
    let bytes = body.to_string().into_bytes();
    let mut request = h
        .http
        .post(h.running.url(&path(user)))
        .header("content-type", "application/json")
        .body(bytes.clone());
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some((module, tenant)) = call {
        request = request.header("kn-system-call", system_call(module, tenant, &bytes, Uuid::new_v4()));
    }
    if let Some(raw) = raw {
        request = request.header("kn-system-call", raw);
    }
    read(request.send().await.unwrap()).await
}

/// kn-identity's call for `tenant`.
async fn stamp(h: &Harness, tenant: &T, user: Uuid, email: &str) -> (StatusCode, Value) {
    let body = json!({"tenantId": tenant.uuid(), "email": email});
    post(h, user, Some(TOKEN), Some(("kn-identity", tenant.uuid())), None, &body).await
}

/// `(email_verified_at, updated_at)` as text, and the user's history rows.
async fn stored(h: &Harness, tenant: &T, user: Uuid) -> (Option<String>, String, i64) {
    let mut admin = h.tdb.admin().await;
    let (verified, updated): (Option<String>, String) = sqlx::query_as(
        "SELECT email_verified_at::text, updated_at::text FROM platform_user WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant.uuid())
    .bind(user)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    let versions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM data_record_version WHERE tenant_id = $1 AND record_id = $2")
            .bind(tenant.uuid())
            .bind(user)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    (verified, updated, versions)
}

/// C9: one row is `204` (the email compared trimmed and lower-cased) and sets the time once; a
/// second stamp keeps it. No history row and `updatedAt` unchanged. The principal answers
/// `emailVerified` and `GET /api/me` `emailVerifiedAt`. Another email is `409 EMAIL_CHANGED`; a
/// missing, inactive or `SERVICE` user `404`; a tenant that is not `ACTIVE` `404
/// TENANT_NOT_FOUND`.
#[sqlx::test(migrations = false)]
async fn email_verification_stamps_only_the_current_email(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect).await;
    let a = &h.a;
    let user = h.user(a, "ivy@tenant-a.example.com", "Standard User").await;
    let principal = format!("/internal/principals/{}/{user}", a.uuid());
    let (status, body) = h.internal(Method::GET, &principal, Some(TOKEN), None).await;
    assert_eq!((status, body["emailVerified"].clone()), (StatusCode::OK, json!(false)));
    let lookup = json!({"tenantId": a.uuid(), "login": "ivy@tenant-a.example.com"});
    let (status, body) = h
        .internal(
            Method::POST,
            "/internal/users/lookup",
            Some(TOKEN),
            Some(lookup.clone()),
        )
        .await;
    assert_eq!(
        (status, body["emailVerified"].clone()),
        (StatusCode::OK, json!(false)),
        "{body}"
    );
    let before = stored(&h, a, user).await;
    assert_eq!(before.0, None);

    let (status, body) = stamp(&h, a, user, " IVY@tenant-a.example.com ").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let first = stored(&h, a, user).await;
    assert!(first.0.is_some());
    assert_eq!((&first.1, first.2), (&before.1, before.2), "no history, updatedAt kept");
    let (status, body) = h.internal(Method::GET, &principal, Some(TOKEN), None).await;
    assert_eq!((status, body["emailVerified"].clone()), (StatusCode::OK, json!(true)));
    let (status, body) = h
        .internal(Method::POST, "/internal/users/lookup", Some(TOKEN), Some(lookup))
        .await;
    assert_eq!(
        (status, body["emailVerified"].clone()),
        (StatusCode::OK, json!(true)),
        "{body}"
    );
    let (status, me) = h.get(&format!("/{}/api/me", a.slug), a, user).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert!(me["data"]["attributes"]["emailVerifiedAt"].is_string(), "{me}");

    // Already set: `204`, the time kept.
    let (status, _) = stamp(&h, a, user, "ivy@tenant-a.example.com").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(stored(&h, a, user).await.0, first.0);

    // Another address (the email changed after the link was mailed): `409`, nothing written.
    h.execute(
        "UPDATE platform_user SET email = 'ivy.new@tenant-a.example.com' WHERE tenant_id = $1 AND id = $2",
        a.uuid(),
        user,
    )
    .await;
    let (status, body) = stamp(&h, a, user, "ivy@tenant-a.example.com").await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "EMAIL_CHANGED"), "{body}");
    assert_eq!(stored(&h, a, user).await.0, None);

    // A missing user, an inactive one, a user of another tenant: `404`.
    let (status, _) = stamp(&h, a, Uuid::now_v7(), "ivy.new@tenant-a.example.com").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = stamp(&h, a, h.b.admin, "admin@tenant-b.example.com").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    h.execute(
        "UPDATE platform_user SET status = 'INACTIVE' WHERE tenant_id = $1 AND id = $2",
        a.uuid(),
        user,
    )
    .await;
    let (status, body) = stamp(&h, a, user, "ivy.new@tenant-a.example.com").await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");
    assert_eq!(stored(&h, a, user).await.0, None);

    // A tenant the call names that does not exist.
    let ghost = Uuid::now_v7();
    let body = json!({"tenantId": ghost, "email": "admin@tenant-a.example.com"});
    let (status, body) = post(&h, a.admin, Some(TOKEN), Some(("kn-identity", ghost)), None, &body).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::NOT_FOUND, "TENANT_NOT_FOUND"),
        "{body}"
    );
}

/// C9 (review finding 14): the internal token alone (kn-edge, kn-notify) is `403`; so is a system
/// call from another module, one for another tenant than the body's, a replayed or tampered one.
/// Without the token: `401`. A malformed body after a good call: `400`.
#[sqlx::test(migrations = false)]
async fn email_verification_needs_kn_identitys_system_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect).await;
    let (a, admin) = (&h.a, h.a.admin);
    let body = json!({"tenantId": a.uuid(), "email": "admin@tenant-a.example.com"});
    let unverified = || async { stored(&h, a, admin).await.0.is_none() };

    let (status, _) = post(&h, admin, None, Some(("kn-identity", a.uuid())), None, &body).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = post(
        &h,
        admin,
        Some("wrong-token-0123456789abcdef0123456789"),
        Some(("kn-identity", a.uuid())),
        None,
        &body,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = post(&h, admin, Some(TOKEN), None, None, &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the token names no caller");
    let (status, _) = post(&h, admin, Some(TOKEN), Some(("kn-notify", a.uuid())), None, &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another module");
    let (status, _) = post(&h, admin, Some(TOKEN), Some(("kn-identity", h.b.uuid())), None, &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the call's tenant is not the body's");
    let (status, _) = post(&h, admin, Some(TOKEN), None, Some("not.a.jws"), &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a malformed call");
    // A call signed for another body.
    let other = json!({"tenantId": a.uuid(), "email": "other@tenant-a.example.com"});
    let foreign = system_call("kn-identity", a.uuid(), other.to_string().as_bytes(), Uuid::new_v4());
    let (status, _) = post(&h, admin, Some(TOKEN), None, Some(&foreign), &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another body's digest");
    assert!(unverified().await);

    // kn-identity's call: `204`; the same call again is a replay.
    let bytes = body.to_string();
    let call = system_call("kn-identity", a.uuid(), bytes.as_bytes(), Uuid::new_v4());
    let (status, _) = post(&h, admin, Some(TOKEN), None, Some(&call), &body).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!unverified().await);
    let (status, _) = post(&h, admin, Some(TOKEN), None, Some(&call), &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a replayed jti");

    // A body that is not `{tenantId, email}`, under a valid call.
    let extra = json!({"tenantId": a.uuid(), "email": "admin@tenant-a.example.com", "userId": admin});
    let (status, body) = post(&h, admin, Some(TOKEN), Some(("kn-identity", a.uuid())), None, &extra).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"),
        "{body}"
    );
}

/// Kn-dev spec p5/03 (forgot-password): `anyStatus: true` matches the normalized email in any
/// status, never a username or a `SERVICE` row, and answers `status` (and, like every lookup,
/// `emailVerified`); without it the lookup is
/// the sign-in's, unchanged.
#[sqlx::test(migrations = false)]
async fn lookup_any_status_answers_the_status(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let a = &h.a;
    let user = h.user(a, "lena@tenant-a.example.com", "Standard User").await;
    h.execute(
        "UPDATE platform_user SET status = 'INACTIVE', username = 'lena' WHERE tenant_id = $1 AND id = $2",
        a.uuid(),
        user,
    )
    .await;
    let lookup = |login: &str, any: Option<bool>| {
        let mut body = json!({"tenantId": a.uuid(), "login": login});
        if let Some(any) = any {
            body["anyStatus"] = json!(any);
        }
        body
    };
    let call = |body: Value| h.internal(Method::POST, "/internal/users/lookup", Some(TOKEN), Some(body));

    // The sign-in lookup: ACTIVE only, no `status`.
    for any in [None, Some(false)] {
        let (status, _) = call(lookup("lena@tenant-a.example.com", any)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let (status, body) = call(lookup("admin@tenant-a.example.com", None)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.get("status").is_none(), "{body}");
    assert_eq!(body["emailVerified"], json!(false), "{body}");

    // `anyStatus`: the email in any status, with it.
    let (status, body) = call(lookup(" LENA@tenant-a.example.com ", Some(true))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (body["userId"].clone(), body["status"].clone()),
        (json!(user), json!("INACTIVE"))
    );
    assert_eq!(body["emailVerified"], json!(false), "{body}");
    let (status, body) = call(lookup("admin@tenant-a.example.com", Some(true))).await;
    assert_eq!((status, body["status"].clone()), (StatusCode::OK, json!("ACTIVE")));
    // Never a username, an unknown email or another tenant's user.
    for login in ["lena", "nobody@tenant-a.example.com", "admin@tenant-b.example.com"] {
        let (status, _) = call(lookup(login, Some(true))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{login}");
    }
}
