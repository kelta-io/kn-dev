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

    let mut tx = state
        .db
        .begin_tenant(&scope_b, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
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

    let mut tx = state
        .db
        .begin_tenant(&scope_b, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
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
    let mut first = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let lock = sql::lock_user(&mut first, ada.user_id).await.unwrap();
    first.commit().await.unwrap();
    let mut second = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let refused = Revocations::new()
        .revoke(&state.outbox, &mut second, &lock, Selector::User, Reason::SignOut)
        .await;
    assert!(refused.is_err(), "{refused:?}");
    drop(second);
    assert_eq!(s.live_grants(ada.user_id).await, 1);
}

/// Kn-dev spec p8/03 R12: code redemption records the request's `User-Agent` on the grant, its
/// control characters replaced and cut to 256 bytes at a character boundary.
#[sqlx::test(migrations = false)]
async fn grant_records_user_agent_cut_and_cleaned(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let code = s.code(&mut jar, "ada@example.test").await;
    let agent = format!("Kelta\t/1.0 {}", "é".repeat(200));
    let body = form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT),
            ("client_id", CLIENT),
            ("code_verifier", VERIFIER),
        ])
        .finish();
    let redeemed = s
        .send(
            "POST",
            &format!("/{SLUG}/oauth2/token"),
            None,
            &[("origin", ISSUER_BASE.to_owned()), ("user-agent", agent)],
            Some(("application/x-www-form-urlencoded", body)),
        )
        .await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
    let (stored, _, jkt) = s.grant_device(s.grant_of(ada.user_id).await).await;
    let stored = stored.unwrap();
    assert!(stored.len() <= sql::MAX_USER_AGENT_BYTES, "{}", stored.len());
    assert!(
        stored.len() > sql::MAX_USER_AGENT_BYTES - 2,
        "cut at the last whole character"
    );
    assert!(stored.starts_with("Kelta\u{FFFD}/1.0 é"), "{stored}");
    assert!(!stored.chars().any(char::is_control));
    assert!(jkt.is_none(), "a browser grant is not bound");
}

/// Kn-dev spec p8/03 R12: `last_used_at` is the redemption's time, then each rotation's, on the
/// database clock.
#[sqlx::test(migrations = false)]
async fn last_used_at_moves_at_rotation(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::oidc::dpop::testing::DeviceKey;
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let key = DeviceKey::new();
    let seeded = s.seed_native(&ada, &key, Some("Kelta/1.0")).await;
    let (_, before, _) = s.grant_device(seeded.grant).await;
    let created = s.token_rows(seeded.grant).await[0].created_us;
    assert!((before - created).abs() < 1_000_000, "{before} vs {created}");
    tokio::time::sleep(Duration::from_millis(20)).await;
    let rotated = s
        .refresh_proved(NATIVE, seeded.refresh.as_deref().unwrap(), Some(&s.proof(&key)))
        .await;
    assert_eq!(rotated.status, 200, "{}", rotated.body);
    let (agent, after, _) = s.grant_device(seeded.grant).await;
    assert!(after > before, "{after} > {before}");
    assert_eq!(
        agent.as_deref(),
        Some("Kelta/1.0"),
        "a rotation keeps the redemption's agent"
    );
}

/// Kn-dev spec p8/03 R12: migration 0016's backfill sets an existing grant's `last_used_at` to
/// its newest generation's `created_at`, or the grant's own `created_at` when it has no token.
/// Run on a grant table without the column.
#[sqlx::test(migrations = false)]
async fn migrate_0016_backfills_last_used_at(pool: PgPoolOptions, connect: PgConnectOptions) {
    const MIGRATION: &str = include_str!("../../migrations/0016_native_auth.sql");
    let start = MIGRATION.find("-- R12: existing grants").unwrap();
    let end = MIGRATION
        .find("ALTER TABLE identity.grant DROP CONSTRAINT grant_grant_type_check")
        .unwrap();
    let backfill = &MIGRATION[start..end];

    let s = stack_with(pool, connect, vec![(crate::settings::CLIENTS, test_clients())], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let with_tokens = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let without = s.seed_grant(&ada, BODY_CLIENT, None).await;
    let mut db = s.tdb.admin().await;
    sqlx::query(
        "UPDATE identity.grant_token SET created_at = timestamptz '2026-01-02 03:04:05+00' WHERE grant_id = $1",
    )
    .bind(with_tokens.grant)
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO identity.grant_token (id, tenant_id, grant_id, generation, access_jti, access_expires_at, created_at) \
         SELECT $2, tenant_id, grant_id, 1, $3, access_expires_at, timestamptz '2026-03-04 05:06:07+00' \
         FROM identity.grant_token WHERE grant_id = $1",
    )
    .bind(with_tokens.grant)
    .bind(Uuid::now_v7())
    .bind(Uuid::now_v7())
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query("DELETE FROM identity.grant_token WHERE grant_id = $1")
        .bind(without.grant)
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("UPDATE identity.grant SET created_at = timestamptz '2025-12-31 00:00:00+00' WHERE id = $1")
        .bind(without.grant)
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::raw_sql(
        "ALTER TABLE identity.grant DROP COLUMN last_used_at; \
         ALTER TABLE identity.grant ADD COLUMN last_used_at timestamptz;",
    )
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::raw_sql(backfill).execute(&mut db).await.unwrap();
    for (grant, expected) in [
        (with_tokens.grant, "2026-03-04 05:06:07+00"),
        (without.grant, "2025-12-31 00:00:00+00"),
    ] {
        let at: String = sqlx::query_scalar(
            "SELECT to_char(last_used_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS') || '+00' FROM identity.grant WHERE id = $1",
        )
        .bind(grant)
        .fetch_one(&mut db)
        .await
        .unwrap();
        assert_eq!(at, expected, "{grant}");
    }
}

/// Kn-dev spec p9/09 R34: migration 0023's backfill records each live grant's method by its name
/// (every method is tenant-wide before it: the node is the tenant's), a grant with no recorded
/// name the tenant's first `INTERNAL` password method, and leaves a grant whose method is gone
/// and every revoked grant without one. Run on grants whose columns were emptied.
#[sqlx::test(migrations = false)]
async fn migration_records_existing_methods(pool: PgPoolOptions, connect: PgConnectOptions) {
    const MIGRATION: &str = include_str!("../../migrations/0023_sign_in_by_node.sql");
    let start = MIGRATION.find("UPDATE identity.grant g").unwrap();
    let end = MIGRATION.find("CREATE INDEX grant_method_open").unwrap();
    let backfill = &MIGRATION[start..end];

    let s = stack_with(pool, connect, vec![(crate::settings::CLIENTS, test_clients())], false).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut db = s.tdb.admin().await;
    let tenant = s.tenant;
    let (password, corp) = (Uuid::now_v7(), Uuid::now_v7());
    for (id, name, kind, position) in [(password, "pw", "password", 5), (corp, "corp", "oidc", 10)] {
        sqlx::query(
            "INSERT INTO public.auth_method (id, tenant_id, name, kind, position, updated_at) \
             VALUES ($1, $2, $3, $4, $5, now())",
        )
        .bind(id)
        .bind(tenant)
        .bind(name)
        .bind(kind)
        .bind(position)
        .execute(&mut db)
        .await
        .unwrap();
    }
    // The first `INTERNAL` password row by position, then name.
    let first_password: Uuid = sqlx::query_scalar(
        "SELECT id FROM public.auth_method WHERE tenant_id = $1 AND kind = 'password' \
         AND user_types ? 'INTERNAL' ORDER BY position, name LIMIT 1",
    )
    .bind(tenant)
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(first_password, password);
    let mut grants = Vec::new();
    for name in [Some("corp"), None, Some("gone"), Some("corp")] {
        let grant = s.seed_grant(&ada, BODY_CLIENT, None).await.grant;
        sqlx::query("UPDATE identity.grant SET sign_in_method = $2 WHERE id = $1")
            .bind(grant)
            .bind(name)
            .execute(&mut db)
            .await
            .unwrap();
        grants.push(grant);
    }
    let revoked = grants[3];
    sqlx::query("UPDATE identity.grant SET revoked_at = now(), revoke_reason = 'sign-out' WHERE id = $1")
        .bind(revoked)
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::raw_sql("UPDATE identity.grant SET sign_in_method_id = NULL, sign_in_method_node = NULL")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::raw_sql(backfill).execute(&mut db).await.unwrap();
    let recorded = async |db: &mut sqlx::PgConnection, grant: Uuid| -> (Option<Uuid>, Option<Uuid>) {
        sqlx::query_as("SELECT sign_in_method_id, sign_in_method_node FROM identity.grant WHERE id = $1")
            .bind(grant)
            .fetch_one(db)
            .await
            .unwrap()
    };
    assert_eq!(
        recorded(&mut db, grants[0]).await,
        (Some(corp), Some(tenant)),
        "by name"
    );
    assert_eq!(
        recorded(&mut db, grants[1]).await,
        (Some(password), Some(tenant)),
        "no name"
    );
    assert_eq!(
        recorded(&mut db, grants[2]).await,
        (None, None),
        "a method that is gone"
    );
    assert_eq!(recorded(&mut db, revoked).await, (None, None), "revoked");
}
