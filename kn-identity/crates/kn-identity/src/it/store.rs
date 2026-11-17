//! Spec p1/09b → Storage, rule 4 and the user lock, over a migrated database:
//! `identity_store::it::*`.

use super::*;
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::testing::{BODY_CLIENT, NO_REFRESH_CLIENT, test_clients};

/// Rule 4 (finding 9): a grant of tenant A is invisible, unspendable and unrevocable in tenant
/// B's `TenantTx`, and B cannot write a row for A.
#[sqlx::test(migrations = false)]
async fn grant_rows_are_tenant_isolated(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(crate::settings::CLIENTS, test_clients())], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let seeded = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let other = Uuid::now_v7();
    let mut admin = s.tdb.admin().await;
    sqlx::query(
        "INSERT INTO tenant (id, slug, name, edition, status, updated_at) \
         VALUES ($1, 'beta', 'Beta', 'PROFESSIONAL', 'ACTIVE', now())",
    )
    .bind(other)
    .execute(&mut admin)
    .await
    .unwrap();
    let state = &s.h.state;
    let scope_b = crate::store::scope(TenantId::from_uuid(other).unwrap());
    let hash = crate::oidc::refresh::hash_of(&Secret::new(seeded.refresh.clone().unwrap()));

    let mut tx = state.db.begin_tenant(&scope_b).await.unwrap();
    assert!(sql::refresh_token(&mut tx, &hash).await.unwrap().is_none());
    assert!(sql::grant_of_jti(&mut tx, seeded.jti).await.unwrap().is_none());
    assert!(sql::live_grant_of_jti(&mut tx, seeded.jti).await.unwrap().is_none());
    for sql in [
        "SELECT count(*) FROM identity.grant",
        "SELECT count(*) FROM identity.grant_token",
    ] {
        let rows: i64 = sqlx::query_scalar(sql).fetch_one(tx.conn()).await.unwrap();
        assert_eq!(rows, 0, "{sql} in tenant B");
    }
    let lock = sql::lock_user(&mut tx, ada.user_id).await.unwrap();
    let mut revocations = Revocations::new();
    let revoked = revocations
        .revoke(&state.outbox, &mut tx, &lock, Selector::User, Reason::SignOut)
        .await
        .unwrap();
    assert_eq!(revoked, 0, "B revokes nothing of A");
    revocations.commit(&state.outbox, tx).await.unwrap();

    let mut tx = state.db.begin_tenant(&scope_b).await.unwrap();
    let written = sqlx::query("UPDATE identity.grant_token SET rotated_at = now() WHERE grant_id = $1")
        .bind(seeded.grant)
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(written.rows_affected(), 0);
    let refused = sqlx::query(
        "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, scope, auth_time, expires_at, updated_at, \
         grant_type) VALUES ($1, $2, $3, 'x', '{}', now(), now(), now(), 'password')",
    )
    .bind(Uuid::now_v7())
    .bind(s.tenant)
    .bind(ada.user_id)
    .execute(tx.conn())
    .await
    .unwrap_err();
    assert_eq!(
        refused.as_database_error().and_then(|e| e.code()).as_deref(),
        Some("42501"),
        "row-level security refuses A's row in B: {refused}"
    );
    drop(tx);

    assert_eq!(s.live_grants(ada.user_id).await, 1);
    assert!(s.token_rows(seeded.grant).await.iter().all(|r| !r.rotated));
    assert_eq!(
        s.refresh_body(BODY_CLIENT, seeded.refresh.as_deref().unwrap(), None)
            .await
            .status,
        200
    );
}

/// Finding 20: a grant's `expires_at` is the later of its newest access token's expiry and its
/// newest refresh token's expiry, so no token of the grant outlives it; each rotation raises
/// it. A grant without refresh tokens ends with its access token.
#[sqlx::test(migrations = false)]
async fn expires_at_covers_the_refresh_family(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack_with(pool, connect, vec![(crate::settings::CLIENTS, test_clients())], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let grant = s.grant_of(ada.user_id).await;
    let covers = |expires: i64, rows: &[TokenRow]| {
        let newest = rows.last().unwrap();
        let latest = newest.access_expires_us.max(newest.refresh_expires_us.unwrap());
        assert!((expires - latest).abs() <= 1, "{expires} / {latest}");
        for row in rows {
            assert!(expires >= row.access_expires_us - 1);
            assert!(expires >= row.refresh_expires_us.unwrap() - 1);
        }
    };
    let (first, family) = s.grant_times(grant).await;
    covers(first, &s.token_rows(grant).await);
    assert!(family.unwrap() >= first, "the family's end bounds every token");
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    let (raised, same_family) = s.grant_times(grant).await;
    covers(raised, &s.token_rows(grant).await);
    assert!(raised > first, "a rotation raises it");
    assert_eq!(same_family, family);

    // A client without refresh tokens (the seeded `kelta-cli` has them since spec p5/19 C11).
    let cli = s.seed_grant(&ada, NO_REFRESH_CLIENT, None).await;
    let (expires, family) = s.grant_times(cli.grant).await;
    let rows = s.token_rows(cli.grant).await;
    assert_eq!(family, None);
    assert_eq!(rows[0].refresh_expires_us, None);
    assert!((expires - rows[0].access_expires_us).abs() <= 1);
}

/// The user lock (finding 1): a lock taken in one transaction is refused by the grant writes of
/// another, at run time as well as by type.
#[sqlx::test(migrations = false)]
async fn lock_of_another_transaction_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.tokens(&mut Jar::default(), "ada@example.test").await;
    let state = &s.h.state;
    let scope = crate::store::scope(s.tenant_id());
    let mut first = state.db.begin_tenant(&scope).await.unwrap();
    let lock = sql::lock_user(&mut first, ada.user_id).await.unwrap();
    first.commit().await.unwrap();
    let mut second = state.db.begin_tenant(&scope).await.unwrap();
    let refused = Revocations::new()
        .revoke(&state.outbox, &mut second, &lock, Selector::User, Reason::SignOut)
        .await;
    assert!(refused.is_err(), "{refused:?}");
    drop(second);
    assert_eq!(s.live_grants(ada.user_id).await, 1);
}
