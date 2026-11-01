//! The core schema: `migrations/` embedded in the binary, applied by `kn-core migrate` with
//! history in `_kn_migrations_core` (spec p1/02; contract in `docs/schema.md`).

use kn_db::migrate::Migrations;

/// The `kn-core` binary's migrate command; its `serve` names it while the schema is behind.
pub const MIGRATE_COMMAND: &str = "kn-core migrate";

/// The core migrations, history table `_kn_migrations_core`.
pub fn migrations() -> Migrations {
    Migrations::new("core", sqlx::migrate!("./migrations"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_db::DbOptions;
    use kn_db::testing::{TestDatabase, check_catalog, history_exceptions};
    use kn_db::{SchemaName, TenantId, TenantScope};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::testing::{migrated, sqlstate};

    #[sqlx::test(migrations = false)]
    async fn catalog_follows_conventions(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let mut tx = db.begin_platform("test: catalog").await.unwrap();
        if let Err(violations) = check_catalog(&mut tx, &history_exceptions(&[super::migrations()])).await {
            panic!("the core schema breaks the conventions:\n{violations}");
        }
        tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrations = false)]
    async fn core_tables_are_exactly(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') ORDER BY 1",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap();
        insta::assert_snapshot!(tables.join("\n"));
    }

    /// Migration SQL is not templated (R18): `${…}` reaches the database as written.
    #[sqlx::test(migrations = false)]
    async fn dollar_brace_survives_migration(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let dir = std::env::temp_dir().join(format!("kn-core-r18-{}", uuid::Uuid::now_v7().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("0001_placeholders.sql"),
            "CREATE TABLE r18_probe (id uuid PRIMARY KEY, created_at timestamptz NOT NULL DEFAULT now());\n\
             COMMENT ON TABLE r18_probe IS 'kept as written: ${tenant} ${flyway:user}';",
        )
        .unwrap();
        let migrator = sqlx::migrate::Migrator::new(dir.as_path()).await.unwrap();
        let sets = [
            crate::schema::migrations(),
            kn_db::migrate::Migrations::new("r18", migrator),
        ];
        let result = kn_db::migrate::run(&tdb.database(), &sets, &[], &DbOptions::default()).await;
        std::fs::remove_dir_all(&dir).unwrap();
        result.unwrap();

        let mut admin = tdb.admin().await;
        let comment: String = sqlx::query_scalar("SELECT obj_description('r18_probe'::regclass, 'pg_class')")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(comment, "kept as written: ${tenant} ${flyway:user}");
    }

    #[sqlx::test(migrations = false)]
    async fn no_admin_bypass_policy(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let policies: Vec<(String, String)> = sqlx::query_as(
            "SELECT c.relname::text, p.polname::text FROM pg_policy p JOIN pg_class c ON c.oid = p.polrelid \
             ORDER BY 1, 2",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap();
        assert_eq!(policies, [("tenant".to_owned(), "tenant_isolation".to_owned())]);
    }

    /// Outside a platform transaction the app role has DML only (C17): it cannot alter a table,
    /// drop a policy, turn RLS off or create a table.
    #[sqlx::test(migrations = false)]
    async fn app_role_has_dml_only(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut conn = tdb.app_connection().await;
        for statement in [
            "ALTER TABLE tenant ADD COLUMN extra text",
            "DROP POLICY tenant_isolation ON tenant",
            "ALTER TABLE tenant DISABLE ROW LEVEL SECURITY",
            "ALTER TABLE ONLY tenant NO FORCE ROW LEVEL SECURITY",
            "DROP TABLE tenant_db_role",
            "CREATE TABLE public.extra (id uuid PRIMARY KEY)",
            "DROP FUNCTION kn_pinned_tenant()",
            "SELECT count(*) FROM tenant_db_role",
            "INSERT INTO tenant_db_role (id, role_name, pinned_tenant_id) VALUES (gen_random_uuid(), 'x', gen_random_uuid())",
        ] {
            let error = sqlx::query(statement).execute(&mut conn).await.unwrap_err();
            assert_eq!(sqlstate(&error), "42501", "{statement}: {error}");
        }
        let grants: Vec<(String, String)> = sqlx::query_as(
            "SELECT table_name::text, privilege_type::text FROM information_schema.role_table_grants \
             WHERE grantee = current_user ORDER BY 1, 2",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        let dml = ["DELETE", "INSERT", "SELECT", "UPDATE"];
        let expected: Vec<(String, String)> = dml.iter().map(|p| ("tenant".to_owned(), (*p).to_owned())).collect();
        assert_eq!(grants, expected, "DML on tenant only: tenant_db_role is kn_platform's");
    }

    /// R10 on core's own `kn_pinned_tenant()`: it reads `tenant_db_role`, which the app role
    /// cannot, and a pinned login sees only its tenant whatever its binding says.
    #[sqlx::test(migrations = false)]
    async fn pinned_login_sees_only_its_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO tenant (id, slug, data_schema, updated_at) VALUES \
             ('00000000-0000-7000-8000-00000000000a', 'a', 'tenant_a', now()), \
             ('00000000-0000-7000-8000-00000000000b', 'b', 'tenant_b', now())",
        )
        .execute(&mut admin)
        .await
        .unwrap();
        let mut conn = tdb.app_connection().await;
        let unpinned: Option<uuid::Uuid> = sqlx::query_scalar("SELECT kn_pinned_tenant()")
            .fetch_one(&mut conn)
            .await
            .unwrap();
        assert_eq!(unpinned, None, "the app role is not pinned");

        sqlx::query(
            "INSERT INTO tenant_db_role (id, role_name, pinned_tenant_id) \
             VALUES ('00000000-0000-7000-8000-0000000000aa', $1, '00000000-0000-7000-8000-00000000000a')",
        )
        .bind(tdb.app_role())
        .execute(&mut admin)
        .await
        .unwrap();
        let unbound: Vec<String> = sqlx::query_scalar("SELECT slug FROM tenant")
            .fetch_all(&mut conn)
            .await
            .unwrap();
        assert_eq!(unbound, ["a"], "no binding");

        let b = TenantScope::new(
            TenantId::parse("00000000-0000-7000-8000-00000000000b").unwrap(),
            SchemaName::parse("tenant_b").unwrap(),
        );
        let db = tdb.db();
        let mut tx = db.begin_tenant(&b).await.unwrap();
        let bound: Vec<String> = sqlx::query_scalar("SELECT slug FROM tenant")
            .fetch_all(tx.conn())
            .await
            .unwrap();
        assert_eq!(bound, ["a"], "bound to b, the pin wins");
        tx.rollback().await.unwrap();
    }

    /// Slice 02 seeds nothing (C14): every table but the history is empty after migrate.
    #[sqlx::test(migrations = false)]
    async fn fresh_install_has_no_seed_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT c.relname::text, \
                    (xpath('/row/n/text()', query_to_xml(format('SELECT count(*) AS n FROM %I', c.relname), \
                                                         false, true, '')))[1]::text::bigint \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND c.relname NOT LIKE '\\_kn\\_migrations\\_%' \
             ORDER BY 1",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap();
        assert!(!rows.is_empty());
        let seeded: Vec<&(String, i64)> = rows.iter().filter(|(_, n)| *n > 0).collect();
        assert!(seeded.is_empty(), "seed rows: {seeded:?}");
    }
}
