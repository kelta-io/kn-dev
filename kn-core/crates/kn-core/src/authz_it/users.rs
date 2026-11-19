//! Kn-dev spec p5/03 C9: `users.emailVerifiedAt` is system-maintained, and a trigger clears it in
//! any write that changes `email`, whatever the write path.

use super::*;

const VERIFIED: &str = "UPDATE platform_user SET email_verified_at = now() WHERE tenant_id = $1 AND id = $2";

async fn verified(h: &Harness, tenant: &T, user: Uuid) -> bool {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT email_verified_at IS NOT NULL FROM platform_user WHERE tenant_id = $1 AND id = $2")
        .bind(tenant.uuid())
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// C9: the record API, a platform writer's pipeline write and plain SQL each clear the
/// verification when they change `email`, and keep it when they change anything else; an API value
/// of the field is refused at its pointer.
#[sqlx::test(migrations = false)]
async fn email_change_clears_verification_in_every_write_path(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (a, admin) = (&h.a, h.a.admin);
    let user = h.user(a, "vera@tenant-a.example.com", "Standard User").await;
    let id = user.to_string();

    // The API never writes it, null or not.
    for value in [json!("2026-11-18T00:00:00Z"), Value::Null] {
        let (status, body) = h.patch(a, admin, "users", &id, json!({"emailVerifiedAt": value})).await;
        assert_eq!(
            (status, code(&body), body["errors"][0]["source"]["pointer"].clone()),
            (
                StatusCode::BAD_REQUEST,
                "systemMaintained",
                json!("/data/attributes/emailVerifiedAt")
            ),
            "{body}"
        );
    }

    // The record API: another field keeps it, the email clears it.
    h.execute(VERIFIED, a.uuid(), user).await;
    let (status, body) = h.patch(a, admin, "users", &id, json!({"firstName": "Vera"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["attributes"]["emailVerifiedAt"].is_string(), "{body}");
    let (status, body) = h
        .patch(
            a,
            admin,
            "users",
            &id,
            json!({"email": "vera.new@tenant-a.example.com"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["attributes"]["emailVerifiedAt"].is_null(), "{body}");
    assert!(!verified(&h, a, user).await);

    // A platform writer's pipeline write.
    h.execute(VERIFIED, a.uuid(), user).await;
    h.write_user(a, &PLATFORM, Some(user), json!({"lastName": "Kept"}))
        .await
        .unwrap();
    assert!(verified(&h, a, user).await);
    h.write_user(
        a,
        &PLATFORM,
        Some(user),
        json!({"email": "vera.two@tenant-a.example.com"}),
    )
    .await
    .unwrap();
    assert!(!verified(&h, a, user).await);

    // Plain SQL: the trigger, not the pipeline.
    h.execute(VERIFIED, a.uuid(), user).await;
    h.execute(
        "UPDATE platform_user SET email = 'vera.three@tenant-a.example.com' WHERE tenant_id = $1 AND id = $2",
        a.uuid(),
        user,
    )
    .await;
    assert!(!verified(&h, a, user).await);

    // An unchanged email written again keeps it.
    h.execute(VERIFIED, a.uuid(), user).await;
    h.execute(
        "UPDATE platform_user SET email = email WHERE tenant_id = $1 AND id = $2",
        a.uuid(),
        user,
    )
    .await;
    assert!(verified(&h, a, user).await);
}
