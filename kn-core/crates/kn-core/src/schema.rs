//! The core schema: `migrations/` embedded in the binary, applied by `kn-core migrate` with
//! history in `_kn_migrations_core` (spec p1/02; contract in `docs/schema.md`).

use kn_db::migrate::Migrations;

/// The `kn-core` binary's migrate command; its `serve` names it while the schema is behind.
pub const MIGRATE_COMMAND: &str = "kn-core migrate";

/// The core migrations, history table `_kn_migrations_core`.
pub fn migrations() -> Migrations {
    Migrations::new("core", sqlx::migrate!("./migrations"))
}

/// The packaged `node` tables a migration makes (kn-dev spec p9/06 R9, R26, R30, R32, p10/17).
#[cfg(test)]
const NODE_SYSTEM_TABLES: [&str; 25] = [
    // Kn-dev spec p10/17: a declaration's applied contract, change log and hash key sit at the root.
    "analytics_key",
    "analytics_schema_applied",
    "analytics_schema_change",
    "approval_assignment",
    "approval_request",
    "bulk_job",
    "bulk_job_result",
    "bulk_job_row",
    "calculation_run",
    "calculation_subject",
    "calculation_subject_input",
    "data_snapshot",
    "data_snapshot_item",
    "defined_value_revalidation_job",
    "defined_value_revalidation_result",
    "document",
    "field_definition",
    "field_definition_set",
    "flow_run",
    "flow_run_step",
    "flow_signal",
    "form_document",
    "llm_call",
    "record_entry",
    "record_transition",
];

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_db::DbOptions;
    use kn_db::testing::{Convention, Exception, TestDatabase, check_catalog, history_exceptions};
    use kn_db::{SchemaName, TenantId, TenantScope};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::testing::{migrated, sqlstate};

    #[sqlx::test(migrations = false)]
    async fn catalog_follows_conventions(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let mut tx = db.begin_platform("test: catalog").await.unwrap();
        let mut exceptions = history_exceptions(&[super::migrations()]);
        // The outbox's queue tables are keyed by (partition, seq), not a uuid (spec p1/05 Q29).
        exceptions.extend(kn_outbox::testing::catalog_exceptions());
        exceptions.extend(crate::testing::module_store_exceptions());
        exceptions.extend(crate::testing::federation_exceptions());
        // The export fence is a lock target with no column and no row (spec p2/20).
        exceptions.extend(
            [Convention::Ids, Convention::Types, Convention::Names]
                .map(|c| Exception::new("kn_export_catalog_guard", c, "a lock target")),
        );
        // Core's audit queue (spec p2/11) is an outbox of its own schema.
        exceptions.extend(kn_outbox::testing::catalog_exceptions_in(crate::audit::outbox_schema()));
        // A number series' counter is keyed by (tenant, field, scope key), not by an id (spec p10/04 R24).
        exceptions.push(Exception::new(
            "auto_number_counter",
            Convention::Ids,
            "keyed by the series scope, a text key",
        ));
        // Kn-dev spec ops/tenant-provisioning A1: what the packages ship, readable by every tenant.
        exceptions.push(Exception::new(
            "ui_message_packaged",
            Convention::OnePolicyForm,
            "one SELECT policy: every tenant reads the packages' copy, and none writes it",
        ));
        exceptions.extend(crate::testing::org_tree_exceptions());
        exceptions.extend(crate::testing::tree_scope_exceptions());
        exceptions.extend(crate::testing::certificate_exceptions());
        exceptions.extend(crate::testing::data_key_exceptions());
        exceptions.extend(crate::testing::custom_host_exceptions());
        exceptions.push(Exception::new(
            "kn_data.search_document",
            Convention::TreeScoped,
            "a search document: refused to a non-root binding until slice 05 places it (R36)",
        ));
        // Kn-dev spec p9/01 C6: every schema core owns a `tenant_isolation` policy in.
        if let Err(violations) = check_catalog(&mut tx, &["public", "kn_data", "audit_queue"], &exceptions).await {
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

    /// Spec p3/01: core's copy of kn-jobs's queue tables is exactly kn-jobs's shape.
    #[sqlx::test(migrations = false)]
    async fn job_queue_tables_match_kn_jobs(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let mut tx = db.begin_platform("test: job queue").await.unwrap();
        if let Err(mismatch) = kn_jobs::testing::check_queue_tables(&mut tx, &kn_jobs::JobQueue::core()).await {
            panic!("migration 0050's queue tables differ from kn-jobs's:\n{mismatch}");
        }
        tx.rollback().await.unwrap();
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

    /// Kn-dev spec p9/07 R14: migration 0133 renders `org_assignment`'s policies exactly as kn-db's
    /// `bound_user_tree_policies` does, and `org_node_invitation`'s as `tree_policies` does;
    /// kn-dev spec p9/06 R3: migration 0137 replaces `org_node_reach` (the bound assignment's
    /// branch), so each policy's text is the last migration's that creates it.
    #[test]
    fn org_assignment_policies_are_rendered() {
        use kn_db::policy::{TreeScope, bound_user_tree_policies, tree_policies};
        let migration = include_str!("../migrations/0133_delegated_node_admin.sql");
        let replaced = include_str!("../migrations/0137_p9_06_work_context.sql");
        for policy in bound_user_tree_policies() {
            let text = policy.create("public.org_assignment");
            let head = format!("CREATE POLICY {} ON public.org_assignment ", policy.name);
            let last = if replaced.contains(&head) { replaced } else { migration };
            assert!(
                last.contains(&text),
                "the last migration creating {} lacks {text}",
                policy.name
            );
        }
        // Kn-dev spec p10/10 R14: migration 0302 rewrites the node tables' reach policies (and
        // adds the update and delete ones); the root checks stay as 0133 made them.
        let reach = include_str!("../migrations/0302_relationship_reach.sql");
        // Kn-dev spec p9/03 R7: migration 0431 swaps 0302's own-subtree probe for a point probe in
        // the read and update policies' USING; the write checks and the delete policy stay.
        let point = include_str!("../migrations/0431_org_tree_point_reach.sql");
        let probe = |name: &str| {
            let (_, rest) = point.split_once(&format!("{name} constant text := $q$")).unwrap();
            rest.split_once("$q$;").unwrap().0
        };
        let (old_down, point_down) = (probe("old_down"), probe("point_down"));
        for policy in tree_policies(TreeScope::Node { up: false }) {
            if policy.to == kn_db::policy::PolicyRole::Root {
                let text = policy.create("public.org_node_invitation");
                assert!(migration.contains(&text), "0133 lacks {text}");
                continue;
            }
            let swapped = matches!(policy.name, "org_node_reach" | "org_node_reach_update");
            if let Some(using) = &policy.using {
                assert_eq!(using.contains(point_down), swapped, "{} USING {using}", policy.name);
                let before = using.replace(point_down, old_down);
                assert!(reach.contains(&before), "0302 lacks the {} USING {before}", policy.name);
            }
            if let Some(check) = &policy.check {
                assert!(
                    reach.contains(check.as_str()),
                    "0302 lacks the {} CHECK {check}",
                    policy.name
                );
            }
        }
        for policy in kn_db::policy::assignment_node_tree_policies() {
            let text = policy.create("public.org_assignment_node");
            assert!(reach.contains(&text), "0302 lacks {text}");
        }
    }

    /// A tenant with one profile and one user without a profile, inserted as the superuser:
    /// (tenant, profile, user).
    async fn bare_user(admin: &mut sqlx::PgConnection, slug: &str) -> (uuid::Uuid, uuid::Uuid, uuid::Uuid) {
        let (tenant, profile, user) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
        sqlx::query(
            "INSERT INTO tenant (id, slug, name, edition, status, updated_at) \
             VALUES ($1, $2, $2, 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant)
        .bind(slug)
        .execute(&mut *admin)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO profile (id, tenant_id, name, is_system, updated_at) VALUES ($1, $2, 'P', false, now())",
        )
        .bind(profile)
        .bind(tenant)
        .execute(&mut *admin)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO platform_user (id, tenant_id, email, user_type, status, updated_at) \
             VALUES ($1, $2, 'u@example.com', 'INTERNAL', 'ACTIVE', now())",
        )
        .bind(user)
        .bind(tenant)
        .execute(&mut *admin)
        .await
        .unwrap();
        (tenant, profile, user)
    }

    /// Kn-dev spec p9/02 R3, C2: nothing but the projection writes `platform_user.profile_id`. A
    /// direct `UPDATE` or `INSERT` of a profile is refused, the superuser's too; a write that
    /// leaves the column alone passes.
    #[sqlx::test(migrations = false)]
    async fn profile_id_has_one_writer(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let (tenant, profile, user) = bare_user(&mut admin, "one-writer").await;
        let refused = sqlx::query("UPDATE platform_user SET profile_id = $3 WHERE tenant_id = $1 AND id = $2")
            .bind(tenant)
            .bind(user)
            .bind(profile)
            .execute(&mut admin)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("root assignment's profile"), "{refused}");
        let refused = sqlx::query(
            "INSERT INTO platform_user (id, tenant_id, email, user_type, status, profile_id, updated_at) \
             VALUES ($1, $2, 'v@example.com', 'INTERNAL', 'ACTIVE', $3, now())",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(tenant)
        .bind(profile)
        .execute(&mut admin)
        .await
        .unwrap_err();
        assert!(refused.to_string().contains("root assignment's profile"), "{refused}");
        sqlx::query("UPDATE platform_user SET first_name = 'Ada' WHERE tenant_id = $1 AND id = $2")
            .bind(tenant)
            .bind(user)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    /// Kn-dev spec p9/02 C2: another trigger's write of `profile_id` is refused too (the flag,
    /// not a trigger depth, opens the column).
    #[sqlx::test(migrations = false)]
    async fn another_trigger_cannot_write_profile_id(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let (tenant, profile, user) = bare_user(&mut admin, "other-trigger").await;
        for statement in [
            "CREATE TABLE kn_test.poke (tenant_id uuid, user_id uuid, profile_id uuid)",
            "CREATE FUNCTION kn_test.poke() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
               UPDATE platform_user SET profile_id = NEW.profile_id WHERE tenant_id = NEW.tenant_id AND id = NEW.user_id; \
               RETURN NULL; END $$",
            "CREATE TRIGGER poke AFTER INSERT ON kn_test.poke FOR EACH ROW EXECUTE FUNCTION kn_test.poke()",
        ] {
            sqlx::query(statement).execute(&mut admin).await.unwrap();
        }
        let refused = sqlx::query("INSERT INTO kn_test.poke VALUES ($1, $2, $3)")
            .bind(tenant)
            .bind(user)
            .bind(profile)
            .execute(&mut admin)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("root assignment's profile"), "{refused}");
        let profile_id: Option<uuid::Uuid> =
            sqlx::query_scalar("SELECT profile_id FROM platform_user WHERE tenant_id = $1 AND id = $2")
                .bind(tenant)
                .bind(user)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        assert_eq!(profile_id, None);
    }

    /// Kn-dev spec p9/01 R3, R6, C2: the database refuses what the hooks refuse first: a node of
    /// an unknown type (the foreign key), a second root and a parentless node (the two `CHECK`s).
    #[sqlx::test(migrations = false)]
    async fn org_node_checks_hold(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let tenant = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO tenant (id, slug, name, edition, status, updated_at) \
             VALUES ($1, 'tree-checks', 'Tree checks', 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant)
        .execute(&mut admin)
        .await
        .unwrap();
        for name in ["root", "region"] {
            sqlx::query(
                "INSERT INTO org_node_type (id, tenant_id, name, display_name, allowed_parents) \
                 VALUES ($1, $2, $3, $3, '[]')",
            )
            .bind(uuid::Uuid::now_v7())
            .bind(tenant)
            .bind(name)
            .execute(&mut admin)
            .await
            .unwrap();
        }
        let insert = "INSERT INTO org_node (id, tenant_id, parent_id, name, node_type) VALUES ($1, $2, $3, 'n', $4)";
        sqlx::query(insert)
            .bind(tenant)
            .bind(tenant)
            .bind(None::<uuid::Uuid>)
            .bind("root")
            .execute(&mut admin)
            .await
            .unwrap();
        let refused = |parent: Option<uuid::Uuid>, node_type: &'static str| {
            sqlx::query(insert)
                .bind(uuid::Uuid::now_v7())
                .bind(tenant)
                .bind(parent)
                .bind(node_type)
        };
        let constraint = |e: sqlx::Error| {
            let db = e.as_database_error().map(|d| {
                (
                    d.code().unwrap_or_default().into_owned(),
                    d.constraint().map(str::to_owned),
                )
            });
            db.unwrap_or_default()
        };
        // R3: an unknown type.
        let e = refused(Some(tenant), "nowhere").execute(&mut admin).await.unwrap_err();
        assert_eq!(sqlstate(&e), "23503");
        // R6: a second root, under the root or without a parent.
        let e = refused(Some(tenant), "root").execute(&mut admin).await.unwrap_err();
        assert_eq!(
            constraint(e),
            ("23514".into(), Some("org_node_only_root_is_root".into()))
        );
        // C2: a node without a parent that is not the root.
        let e = refused(None, "region").execute(&mut admin).await.unwrap_err();
        assert_eq!(
            constraint(e),
            ("23514".into(), Some("org_node_root_has_no_parent".into()))
        );
        refused(Some(tenant), "region").execute(&mut admin).await.unwrap();
    }

    /// A tenant with its root and one `region` node below it, inserted as the superuser:
    /// (tenant, node).
    async fn tree(admin: &mut sqlx::PgConnection, slug: &str) -> (uuid::Uuid, uuid::Uuid) {
        let (tenant, node) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
        sqlx::query(
            "INSERT INTO tenant (id, slug, name, edition, status, updated_at) \
             VALUES ($1, $2, $2, 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant)
        .bind(slug)
        .execute(&mut *admin)
        .await
        .unwrap();
        for name in ["root", "region"] {
            sqlx::query(
                "INSERT INTO org_node_type (id, tenant_id, name, display_name, allowed_parents) \
                 VALUES ($1, $2, $3, $3, '[]')",
            )
            .bind(uuid::Uuid::now_v7())
            .bind(tenant)
            .bind(name)
            .execute(&mut *admin)
            .await
            .unwrap();
        }
        let insert = "INSERT INTO org_node (id, tenant_id, parent_id, name, node_type) VALUES ($1, $2, $3, $4, $5)";
        sqlx::query(insert)
            .bind(tenant)
            .bind(tenant)
            .bind(None::<uuid::Uuid>)
            .bind("root")
            .bind("root")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(insert)
            .bind(node)
            .bind(tenant)
            .bind(Some(tenant))
            .bind("North")
            .bind("region")
            .execute(&mut *admin)
            .await
            .unwrap();
        (tenant, node)
    }

    /// `(sqlstate, constraint)` of a refused statement.
    fn refusal(e: &sqlx::Error) -> (String, Option<String>) {
        let db = e
            .as_database_error()
            .unwrap_or_else(|| panic!("not a database error: {e}"));
        (
            db.code().unwrap_or_default().into_owned(),
            db.constraint().map(str::to_owned),
        )
    }

    const SETTING_VALUE: &str = "INSERT INTO setting_value (id, tenant_id, scope, org_node_id, key, value, updated_at) \
         VALUES ($1, $2, $3, $4, 'ui.brand.name', '\"North\"', now())";

    /// Kn-dev spec p9/08 R2, R3: the database refuses a node value at the root (whose id is the
    /// tenant's), an `org-node` value without a node and a node on any other scope; one value per
    /// `(key, node)`.
    #[sqlx::test(migrations = false)]
    async fn setting_value_refuses_the_root_node(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let (tenant, node) = tree(&mut admin, "node-values").await;
        let insert = |scope: &'static str, node: Option<uuid::Uuid>| {
            sqlx::query(SETTING_VALUE)
                .bind(uuid::Uuid::now_v7())
                .bind(tenant)
                .bind(scope)
                .bind(node)
        };
        let check = ("23514".to_owned(), Some("setting_value_org_node_scope".to_owned()));
        for (scope, at) in [("org-node", Some(tenant)), ("org-node", None), ("tenant", Some(node))] {
            let e = insert(scope, at).execute(&mut admin).await.unwrap_err();
            assert_eq!(refusal(&e), check, "{scope} at {at:?}");
        }
        insert("org-node", Some(node)).execute(&mut admin).await.unwrap();
        insert("tenant", None).execute(&mut admin).await.unwrap();
        let e = insert("org-node", Some(node)).execute(&mut admin).await.unwrap_err();
        assert_eq!(
            refusal(&e),
            ("23505".into(), Some("setting_value_one_per_scope".into()))
        );
    }

    /// Kn-dev spec p9/08 R4, R22: the foreign key keeps a node that has values (`RESTRICT`), and
    /// a value names only a node of its own tenant.
    #[sqlx::test(migrations = false)]
    async fn a_node_with_values_is_not_deleted_by_sql(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let (tenant, node) = tree(&mut admin, "node-kept").await;
        let (other, foreign) = tree(&mut admin, "node-other").await;
        let fkey = ("23503".to_owned(), Some("setting_value_org_node_fkey".to_owned()));
        let e = sqlx::query(SETTING_VALUE)
            .bind(uuid::Uuid::now_v7())
            .bind(tenant)
            .bind("org-node")
            .bind(foreign)
            .execute(&mut admin)
            .await
            .unwrap_err();
        assert_eq!(refusal(&e), fkey, "another tenant's node");
        let value = uuid::Uuid::now_v7();
        sqlx::query(SETTING_VALUE)
            .bind(value)
            .bind(tenant)
            .bind("org-node")
            .bind(node)
            .execute(&mut admin)
            .await
            .unwrap();
        let delete = "DELETE FROM org_node WHERE tenant_id = $1 AND id = $2";
        let e = sqlx::query(delete)
            .bind(tenant)
            .bind(node)
            .execute(&mut admin)
            .await
            .unwrap_err();
        assert_eq!(refusal(&e), fkey);
        sqlx::query("DELETE FROM setting_value WHERE id = $1")
            .bind(value)
            .execute(&mut admin)
            .await
            .unwrap();
        sqlx::query(delete)
            .bind(tenant)
            .bind(node)
            .execute(&mut admin)
            .await
            .unwrap();
        // The other tenant's node, which holds nothing, goes too.
        sqlx::query(delete)
            .bind(other)
            .bind(foreign)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    /// Kn-dev spec p9/10 R7, C1: the foreign key keeps a node a domain names (`RESTRICT`), and a
    /// domain names only a node of its own tenant.
    #[sqlx::test(migrations = false)]
    async fn a_node_with_a_domain_is_not_deleted_by_sql(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let (tenant, node) = tree(&mut admin, "domain-kept").await;
        let (_, foreign) = tree(&mut admin, "domain-other").await;
        let fkey = (
            "23503".to_owned(),
            Some("org_node_domain_tenant_id_org_node_id_fkey".to_owned()),
        );
        let insert = "INSERT INTO org_node_domain (id, tenant_id, host, org_node_id, status, token, record_name) \
             VALUES ($1, $2, 'shop.example.com', $3, 'PENDING', repeat('a', 43), '_kn-challenge.shop.example.com')";
        let e = sqlx::query(insert)
            .bind(uuid::Uuid::now_v7())
            .bind(tenant)
            .bind(foreign)
            .execute(&mut admin)
            .await
            .unwrap_err();
        assert_eq!(refusal(&e), fkey, "another tenant's node");
        let domain = uuid::Uuid::now_v7();
        sqlx::query(insert)
            .bind(domain)
            .bind(tenant)
            .bind(node)
            .execute(&mut admin)
            .await
            .unwrap();
        let delete = "DELETE FROM org_node WHERE tenant_id = $1 AND id = $2";
        let e = sqlx::query(delete)
            .bind(tenant)
            .bind(node)
            .execute(&mut admin)
            .await
            .unwrap_err();
        assert_eq!(refusal(&e), fkey);
        sqlx::query("DELETE FROM org_node_domain WHERE id = $1")
            .bind(domain)
            .execute(&mut admin)
            .await
            .unwrap();
        sqlx::query(delete)
            .bind(tenant)
            .bind(node)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    /// Kn-dev spec p9/08 R11: the message index's name is the one core-query computes from the
    /// natural key, so a duplicate row answers `409` at a field, never `500`.
    #[test]
    fn the_message_index_maps_to_a_field() {
        let registry = crate::wiring::registry().unwrap();
        let collection = registry.get("ui-messages").unwrap();
        assert_eq!(
            core_query::constraint::unique_field(collection, "ui_message_tenant_id_key_locale_message_set_key"),
            Some("messageSet")
        );
    }

    /// Kn-dev spec p9/08 R11: `ui_message_tenant_id_key_locale_message_set_key` keeps a key's locales unique
    /// ignoring case within each set (the base catalog is one set), and a set may repeat a base
    /// row's key and locale.
    #[sqlx::test(migrations = false)]
    async fn ui_message_set_unique_ignores_locale_case(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let (tenant, _) = tree(&mut admin, "message-sets").await;
        let insert = |locale: &'static str, set: Option<&'static str>| {
            sqlx::query(
                "INSERT INTO ui_message (id, tenant_id, key, locale, area, text, message_set, updated_at) \
                 VALUES ($1, $2, 'tenant.greeting', $3, 'app', '\"Hello\"', $4, now())",
            )
            .bind(uuid::Uuid::now_v7())
            .bind(tenant)
            .bind(locale)
            .bind(set)
        };
        let unique = (
            "23505".to_owned(),
            Some("ui_message_tenant_id_key_locale_message_set_key".to_owned()),
        );
        insert("en-US", None).execute(&mut admin).await.unwrap();
        let e = insert("en-us", None).execute(&mut admin).await.unwrap_err();
        assert_eq!(refusal(&e), unique, "the base catalog");
        insert("en-us", Some("north")).execute(&mut admin).await.unwrap();
        let e = insert("en-US", Some("north")).execute(&mut admin).await.unwrap_err();
        assert_eq!(refusal(&e), unique, "one set");
        insert("en-US", Some("south")).execute(&mut admin).await.unwrap();
        let e = insert("en", Some("North")).execute(&mut admin).await.unwrap_err();
        assert_eq!(
            refusal(&e),
            ("23514".into(), Some("ui_message_message_set_check".into())),
            "a set name is lower case"
        );
    }

    #[sqlx::test(migrations = false)]
    async fn no_admin_bypass_policy(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        let policies: Vec<(String, String)> = sqlx::query_as(
            "SELECT c.relname::text, p.polname::text FROM pg_policy p JOIN pg_class c ON c.oid = p.polrelid \
             WHERE c.relnamespace = 'public'::regnamespace ORDER BY 1, 2",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap();
        // Spec p1/03's tenant tables get the same one policy; its platform tables none.
        let expected: Vec<(String, String)> = [
            "activity_source",
            "analytics_key",
            "analytics_schema",
            "analytics_schema_applied",
            "analytics_schema_change",
            "api",
            "api_call_budget",
            "approval_assignment",
            "approval_process",
            "approval_request",
            "audit_block",
            "audit_chain_anchor",
            "audit_custom_type",
            "audit_event",
            "audit_export",
            "audit_export_part",
            "audit_intake_key",
            "audit_pending",
            "audit_receipt",
            "audit_storage_usage",
            "audit_touch_window",
            "audit_verification",
            "auth_method",
            "authz_revision",
            "auto_number_counter",
            "bulk_job",
            "bulk_job_result",
            "bulk_job_row",
            "channel_provider",
            "collection",
            "component",
            "config_apply",
            "config_git_push",
            "config_git_save_branch",
            "config_plan_approval",
            "connected_app",
            "connector",
            "connector_call_budget",
            "connector_event",
            "connector_inbound_audit",
            "connector_request",
            "connector_token",
            "connector_usage",
            "credential",
            "credential_read_window",
            "credential_secret",
            "credential_state",
            "credential_test",
            "credential_test_budget",
            "credential_type",
            "currency",
            "data_key",
            "data_key_action",
            "data_record_version",
            "document",
            "document_asset",
            "document_attempt",
            "document_content",
            "document_field",
            "document_page",
            "document_record",
            "document_template",
            "document_usage",
            "document_view",
            "egress_host",
            "email_suppression",
            "erasure_reason",
            "erasure_request",
            "erasure_request_item",
            "erasure_rule",
            "event_dead_letter",
            "event_type",
            "federated_user_receipt",
            "field",
            "defined_value_revalidation_job",
            "defined_value_revalidation_page_record",
            "defined_value_revalidation_result",
            "field_definition",
            "field_definition_set",
            "field_type",
            "flow",
            "flow_run",
            "flow_run_step",
            "flow_signal",
            "fx_rate",
            "flow_tool",
            "form_document",
            "form_evidence",
            "form_review",
            "form_template",
            "form_template_drawing",
            "form_template_revision",
            "global_picklist",
            "idempotency_key",
            "identity_creation_receipt",
            "identity_profile_security",
            "identity_tenant_security",
            "identity_user_security",
            "job_queue",
            "job_queue_dead",
            "job_run",
            "job_type",
            "legal_hold",
            "legacy_migration_identity",
            "legacy_migration_run",
            "lifecycle",
            "list_view",
            "calendar",
            "calendar_day",
            "calendar_rule",
            "cutoff_rule",
            "decision_table",
            "period_schedule",
            "data_snapshot",
            "data_snapshot_item",
            "record_tombstone",
            "snapshot_spec",
            "llm_call",
            "llm_call_budget",
            "llm_model",
            "llm_prompt",
            "llm_protocol",
            "llm_recording",
            "calculation_kind",
            "calculation_run",
            "calculation_subject",
            "calculation_subject_input",
            "member_quota",
            "member_quota_usage",
            "message_template",
            "metric",
            "module_fetch_budget",
            "module_task",
            "module_wasm_binding",
            "node_entitlement",
            "node_quota",
            "notification",
            "notification_category",
            "notification_channel",
            "notification_destination",
            "notification_preference",
            "oidc_provider",
            "oidc_provider_state",
            "operation_plan",
            "org_assignment",
            "org_assignment_node",
            "org_node",
            "org_node_closure",
            "org_node_domain",
            "org_node_domain_check",
            "org_node_email_domain",
            "org_node_email_domain_check",
            "org_node_export_part",
            "org_node_invitation",
            "org_node_offboarding",
            "org_node_period_usage",
            "org_node_purged_record",
            "org_node_template",
            "org_node_tombstone",
            "org_node_type",
            "org_node_usage",
            "outbox",
            "outbox_dead",
            "package_install",
            "package_resource",
            "permission",
            "personal_access_token",
            "platform_user",
            "profile",
            "profile_field_permission",
            "profile_object_permission",
            "profile_system_permission",
            "public_media_policy_head",
            "public_media_receipt",
            "quota_usage",
            "rate_tenant_head",
            "rate_tenant_realm",
            "rate_tenant_receipt",
            "reach_relation",
            "record_entry",
            "record_transition",
            "record_version",
            "report",
            "report_condition_state",
            "report_delivery",
            "report_delivery_part",
            "report_delivery_stop",
            "report_draft",
            "report_file",
            "report_flow_sender",
            "report_folder",
            "report_result_epoch",
            "report_run",
            "report_run_result",
            "report_schedule",
            "report_schedule_gone",
            "report_schedule_recipient",
            "report_schedule_run",
            "report_share",
            "report_summary",
            "report_version",
            "retention_policy",
            "sandbox",
            "sandbox_initial_invitation",
            "scheduled_job",
            "search_coverage",
            "search_reindex",
            "search_retry",
            "seal_rule",
            "setting_value",
            "tenant",
            "tenant_module",
            "tenant_module_apply",
            "tenant_module_blob",
            "tenant_module_budget",
            "tenant_module_caller_budget",
            "tenant_module_health",
            "tenant_module_notice",
            "tenant_module_route",
            "tenant_module_subscription",
            "tenant_module_version",
            "tenant_module_version_file",
            "trigger_type",
            "ui_hierarchy",
            "ui_input_tenant_head",
            "ui_menu",
            "ui_message",
            "ui_record_action",
            "ui_route",
            "ui_setup_category",
            "ui_slot_assignment",
            "ui_theme",
            "ui_view",
            "ui_view_template",
            "user_entitlement",
            "validation_rule",
        ]
        .iter()
        .flat_map(|table| {
            // Kn-dev spec p9/06 R9, R26, R30, R32: the packaged `node` tables a migration makes
            // carry kn-db's three tree policies beside it, none of them a bypass.
            let tree: &[&str] = if super::NODE_SYSTEM_TABLES.contains(table) {
                &[
                    "org_node_reach",
                    "org_node_reach_delete",
                    "org_node_reach_update",
                    "org_node_root_insert",
                    "org_node_root_update",
                ]
            } else {
                &[]
            };
            std::iter::once("tenant_isolation")
                .chain(tree.iter().copied())
                .map(|policy| ((*table).to_owned(), policy.to_owned()))
                .collect::<Vec<_>>()
        })
        // Kn-dev spec p9/07 R14, R20: the two tree-scoped `public` tables add the reach set,
        // each policy restrictive (`schema::tests::org_assignment_policies_are_rendered`).
        .chain(
            kn_db::policy::bound_user_tree_policies()
                .into_iter()
                .map(|p| ("org_assignment".to_owned(), p.name.to_owned())),
        )
        .chain(
            kn_db::policy::tree_policies(kn_db::policy::TreeScope::Node { up: false })
                .into_iter()
                .map(|p| ("org_node_invitation".to_owned(), p.name.to_owned())),
        )
        // Kn-dev spec p10/10 R14: the extra-nodes table's own set, with no branch on itself.
        .chain(
            kn_db::policy::assignment_node_tree_policies()
                .into_iter()
                .map(|p| ("org_assignment_node".to_owned(), p.name.to_owned())),
        )
        // Kn-dev spec p9/05 R26, p9/13 R3: the `root-write` tables' three restrictive write
        // policies.
        .chain(
            [
                "list_view",
                "ui_hierarchy",
                "calendar",
                "calendar_day",
                "calendar_rule",
                "cutoff_rule",
                "period_schedule",
                "currency",
                "fx_rate",
                "notification",
                "notification_destination",
                "notification_preference",
                "llm_model",
                "llm_prompt",
                "report",
                "report_folder",
                "report_run",
                "report_share",
                "report_version",
                // P6/15: the policy head and receipt deny every direct application-role write.
                "public_media_policy_head",
                "public_media_receipt",
                // P7.01: only the scoped converter root transaction writes these journals.
                "legacy_migration_identity",
                "legacy_migration_run",
            ]
            .into_iter()
            .flat_map(|table| {
                kn_db::policy::ROOT_WRITE_POLICY_NAMES
                    .iter()
                    .map(move |name| (table.to_owned(), (*name).to_owned()))
            }),
        )
        .collect();
        let mut expected: Vec<(String, String)> = expected;
        // Kn-dev spec ops/tenant-provisioning A1: `FOR SELECT` only, on what the packages ship.
        expected.push(("ui_message_packaged".to_owned(), "packaged_read".to_owned()));
        expected.sort();
        assert_eq!(
            policies, expected,
            "tenant_isolation, the reach set of a tree-scoped table (the node tables' and the two public ones), and the root-write set"
        );
    }

    /// Spec p1/05: `0002_outbox.sql` made the tables the linked kn-outbox expects (columns,
    /// keys, reloptions, policies, grants).
    #[sqlx::test(migrations = false)]
    async fn outbox_tables_match_kn_outbox(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let mut tx = db.begin_platform("test: queue tables").await.unwrap();
        if let Err(mismatch) = kn_outbox::testing::check_queue_tables(&mut tx).await {
            panic!("{mismatch}");
        }
        tx.rollback().await.unwrap();
        let outbox = kn_outbox::Outbox::connect(&db).await.unwrap();
        assert_eq!(outbox.partitions(), Some(16));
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
             WHERE grantee = current_user AND table_schema = 'public' ORDER BY 1, 2",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        let dml = ["DELETE", "INSERT", "SELECT", "UPDATE"];
        // The outbox tables get DML through kn_platform's default privileges (spec p1/05); RLS
        // still keeps a TenantTx to its own tenant's rows and out of the platform queue.
        // Spec p1/03's tables likewise: RLS scopes its tenant tables, and its platform tables
        // (`package_state`, `package_platform_resource`) have no policy, so a TenantTx reads none.
        // Spec p1/04's: `setting_value` is a tenant table; `tier`, `setting_definition` and
        // `setting_platform_value` are platform tables. Spec p1/10's `edge_route`,
        // `edge_route_version` and `edge_route_policy` are platform tables. Spec p1/11's
        // `ui_route` and `ui_setup_category` are tenant tables. Spec p2/06's `quota_usage` is a
        // tenant table. Spec p2/09's `component` is a tenant table too, and so are spec p3/01's
        // `job_*` tables and `scheduled_job` (a worker's claim reads the queue in a `PlatformTx`).
        // Kn-dev spec p3/11's `approval_*` tables are tenant tables. Kn-dev spec p4/02's
        // `module_signing_key` and `module_signing_key_rotation` are platform tables. Kn-dev spec
        // p9/10's `org_node_domain` and `org_node_domain_check` are tenant tables; `custom_host*`,
        // `acme_account` and `acme_order_start` are platform tables (RLS forced, no policy).
        // Kn-dev spec p9/09's `org_node_email_domain` and `org_node_email_domain_check` are tenant
        // tables (no platform table, R10).
        // Kn-dev spec p9/12's `org_node_template`, `org_node_offboarding`, `org_node_export_part`,
        // `org_node_purged_record` and `org_node_tombstone` are tenant tables.
        let tables = [
            "acme_account",
            "acme_order_start",
            "activity_source",
            "analytics_grant",
            // Spec p10/17 R10: no role but kn_platform holds a privilege on the hash keys.
            "analytics_schema",
            "analytics_schema_applied",
            "analytics_schema_change",
            "api",
            "api_call_budget",
            "approval_assignment",
            "approval_process",
            "approval_request",
            "audit_custom_type",
            "audit_export",
            "audit_export_part",
            "audit_intake_key",
            "audit_pending",
            "audit_receipt",
            "audit_storage_usage",
            "audit_touch_window",
            "audit_verification",
            "auth_method",
            "authz_revision",
            "auto_number_counter",
            "bulk_job",
            "bulk_job_result",
            "bulk_job_row",
            "channel_provider",
            "collection",
            "component",
            "config_apply",
            "config_git_push",
            "config_git_save_branch",
            "config_plan_approval",
            "connected_app",
            "connector",
            "connector_call_budget",
            "connector_event",
            "connector_inbound_audit",
            "connector_request",
            "connector_token",
            "connector_usage",
            "credential",
            "credential_read_window",
            "credential_secret",
            "credential_state",
            "credential_test",
            "credential_test_budget",
            "credential_type",
            "currency",
            "data_key",
            "custom_host",
            "custom_host_certificate",
            "custom_host_key",
            "custom_host_revocation",
            "data_record_version",
            "document",
            "document_asset",
            "document_attempt",
            "document_content",
            "document_field",
            "document_page",
            "document_record",
            "document_template",
            "document_usage",
            "document_view",
            "edge_route",
            "edge_route_policy",
            "edge_route_version",
            "egress_host",
            "email_suppression",
            "erasure_reason",
            "erasure_request",
            "erasure_request_item",
            "erasure_rule",
            "event_dead_letter",
            "event_type",
            "federated_user_receipt",
            "field",
            "defined_value_revalidation_job",
            "defined_value_revalidation_page_record",
            "defined_value_revalidation_result",
            "field_definition",
            "field_definition_set",
            "field_type",
            "flow",
            "flow_run",
            "flow_run_step",
            "flow_signal",
            "fx_rate",
            "flow_tool",
            "form_document",
            "form_evidence",
            "form_review",
            "form_template",
            "form_template_drawing",
            "form_template_revision",
            "global_picklist",
            "idempotency_key",
            "identity_creation_receipt",
            "identity_profile_security",
            "identity_tenant_security",
            "identity_user_security",
            "job_queue",
            "job_queue_dead",
            "job_run",
            "job_type",
            "kn_export_catalog_guard",
            "legal_hold",
            "legacy_migration_identity",
            "legacy_migration_run",
            "lifecycle",
            "list_view",
            "calendar",
            "calendar_day",
            "calendar_rule",
            "cutoff_rule",
            "decision_table",
            "period_schedule",
            "data_snapshot",
            "data_snapshot_item",
            "record_tombstone",
            "snapshot_spec",
            "llm_call",
            "llm_call_budget",
            "llm_model",
            "llm_prompt",
            "llm_protocol",
            "llm_recording",
            "calculation_kind",
            "calculation_run",
            "calculation_subject",
            "calculation_subject_input",
            "member_quota",
            "member_quota_usage",
            "message_template",
            "metric",
            "migrate_once_step",
            "module_blob",
            "module_fetch_budget",
            "module_signing_key",
            "module_signing_key_rotation",
            "module_task",
            "module_version",
            "module_version_file",
            "module_wasm_binding",
            "node_entitlement",
            "node_quota",
            "notification",
            "notification_category",
            "notification_channel",
            "notification_destination",
            "notification_preference",
            "oidc_provider",
            "oidc_provider_state",
            "operation_plan",
            "org_assignment",
            "org_assignment_node",
            "org_node",
            "org_node_closure",
            "org_node_domain",
            "org_node_domain_check",
            "org_node_email_domain",
            "org_node_email_domain_check",
            "org_node_export_part",
            "org_node_invitation",
            "org_node_offboarding",
            "org_node_period_usage",
            "org_node_purged_record",
            "org_node_template",
            "org_node_tombstone",
            "org_node_type",
            "org_node_usage",
            "outbox",
            "outbox_dead",
            "outbox_partition",
            "package_install",
            "package_platform_resource",
            "package_resource",
            "package_state",
            "permission",
            "personal_access_token",
            "platform_admin",
            "platform_audit_pending",
            "platform_audit_receipt",
            "platform_credential",
            "platform_credential_read_window",
            "platform_credential_secret",
            "platform_credential_state",
            "platform_credential_test",
            "platform_credential_test_budget",
            "platform_data_key",
            "platform_event_dead_letter",
            "platform_outbox",
            "platform_outbox_dead",
            "platform_user",
            "profile",
            "profile_field_permission",
            "profile_object_permission",
            "profile_system_permission",
            "public_media_policy_head",
            "public_media_receipt",
            "quota_usage",
            "rate_authority",
            "rate_capacity",
            "rate_context",
            "rate_credential_generation",
            "rate_install_marker",
            "rate_ip_head",
            "rate_ip_realm",
            "rate_ip_receipt",
            "rate_tenant_head",
            "rate_tenant_realm",
            "rate_tenant_receipt",
            "reach_relation",
            "record_entry",
            "record_transition",
            "record_version",
            "report",
            "report_condition_state",
            "report_delivery",
            "report_delivery_part",
            "report_delivery_stop",
            "report_draft",
            "report_file",
            "report_flow_sender",
            "report_folder",
            "report_result_epoch",
            "report_run",
            "report_run_result",
            "report_schedule",
            "report_schedule_gone",
            "report_schedule_recipient",
            "report_schedule_run",
            "report_share",
            "report_summary",
            "report_version",
            "retention_policy",
            "sandbox",
            "sandbox_initial_invitation",
            "scheduled_job",
            "search_coverage",
            "search_reindex",
            "search_retry",
            "seal_rule",
            "setting_definition",
            "setting_platform_value",
            "setting_value",
            "tenant",
            "tenant_module",
            "tenant_module_apply",
            "tenant_module_blob",
            "tenant_module_budget",
            "tenant_module_caller_budget",
            "tenant_module_health",
            "tenant_module_notice",
            "tenant_module_route",
            "tenant_module_subscription",
            "tenant_module_version",
            "tenant_module_version_file",
            "tier",
            "trigger_type",
            "ui_input_head",
            "ui_input_tenant_head",
            "ui_hierarchy",
            "ui_menu",
            "ui_message",
            "ui_record_action",
            "ui_route",
            "ui_setup_category",
            "ui_slot_assignment",
            "ui_theme",
            "ui_view",
            "ui_view_template",
            "user_entitlement",
            "validation_rule",
        ];
        let mut expected: Vec<(String, String)> = tables
            .iter()
            .flat_map(|t| dml.iter().map(|p| ((*t).to_owned(), (*p).to_owned())))
            // Kn-dev spec p4/05 C17: the module dead-letter view is read-only.
            .chain([("tenant_module_dead_letter".to_owned(), "SELECT".to_owned())])
            // Kn-dev spec p10/17 R43: the applied analytics column catalog is read-only.
            .chain([("analytics_column_catalog".to_owned(), "SELECT".to_owned())])
            // Kn-dev spec ops/tenant-provisioning A1, A2: only `migrate` writes the shared messages.
            .chain(
                [
                    "package_resource_live",
                    "ui_message_live",
                    "ui_message_packaged",
                    "ui_message_untouched",
                ]
                .into_iter()
                .map(|t| (t.to_owned(), "SELECT".to_owned())),
            )
            // Kn-dev spec p10/19 R28: the audit tables are append-only by privilege; the two sealing
            // columns' `UPDATE` is a column privilege, which this table-level list does not show.
            .chain(
                [
                    "audit_event",
                    "platform_audit_event",
                    "audit_block",
                    "platform_audit_block",
                ]
                .into_iter()
                .flat_map(|t| ["INSERT", "SELECT"].map(|p| (t.to_owned(), p.to_owned()))),
            )
            // Spec p10/18 R28: the key actions log is append-only by privilege.
            .chain(["INSERT", "SELECT"].map(|p| ("data_key_action".to_owned(), p.to_owned())))
            .chain(
                ["audit_chain_anchor", "platform_audit_chain_anchor"]
                    .into_iter()
                    .map(|t| (t.to_owned(), "SELECT".to_owned())),
            )
            .collect();
        expected.sort();
        assert_eq!(grants, expected, "DML only, and none on tenant_db_role (kn_platform's)");
    }

    /// R10 on core's own `kn_pinned_tenant()`: it reads `tenant_db_role`, which the app role
    /// cannot, and a pinned login sees only its tenant whatever its binding says.
    #[sqlx::test(migrations = false)]
    async fn pinned_login_sees_only_its_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) VALUES \
             ('00000000-0000-7000-8000-00000000000a', 'tenant-a', 'tenant_a', 'A', 'PROFESSIONAL', 'ACTIVE', now()), \
             ('00000000-0000-7000-8000-00000000000b', 'tenant-b', 'tenant_b', 'B', 'PROFESSIONAL', 'ACTIVE', now())",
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
        assert_eq!(unbound, ["tenant-a"], "no binding");

        let b = TenantScope::new(
            TenantId::parse("00000000-0000-7000-8000-00000000000b").unwrap(),
            SchemaName::parse("tenant_b").unwrap(),
        );
        let db = tdb.db();
        let mut tx = db.begin_tenant(&b, kn_db::NodeBinding::root("test")).await.unwrap();
        let bound: Vec<String> = sqlx::query_scalar("SELECT slug FROM tenant")
            .fetch_all(tx.conn())
            .await
            .unwrap();
        assert_eq!(bound, ["tenant-a"], "bound to b, the pin wins");
        tx.rollback().await.unwrap();
    }

    /// Slice 02 seeds nothing (C14), nor does slice 03: with no tenant, migrate writes only the
    /// `package_state` row of the core package (spec p1/03 C30), which `serve` readiness reads,
    /// and the package's platform content (spec p1/04: the tiers and the setting definitions),
    /// each with its provenance row and one platform event. Slice p1/10 adds the system modules'
    /// platform content (kn-edge's setting definitions, spec p1/04 Q5) the same way, and the
    /// route table and policies with their versions and one platform event each. Slice p2/06 adds
    /// core's seeded tier values of the quotas (spec p2/06 → Seed content).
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
        // `outbox_partition`'s rows are structure, not data: their count is the partition count
        // (spec p1/05 Q3).
        let package = core_model::package::core().unwrap();
        let count = |resource: &str| {
            package
                .platform
                .iter()
                .filter(|f| f.resource == resource)
                .map(|f| f.records.len() as i64)
                .sum::<i64>()
        };
        let (core_definitions, tiers) = (count("setting-definitions"), count("tiers"));
        let tier_values = count("setting-platform-values");
        let module_definitions: i64 = core_modules::seed::packages(&crate::wiring::registry().unwrap())
            .unwrap()
            .iter()
            .map(|p| core_settings::definitions::of_package(p).len() as i64)
            .sum();
        assert!(module_definitions > 0, "kn-edge's definitions");
        let definitions = core_definitions + module_definitions;
        let routes = crate::edge::declared_routes().unwrap().len() as i64;
        // Spec p4/01 C22: one registry row per seeded module, with its files and their blobs.
        let seed = core_modules::seed::modules().unwrap();
        let module_versions = seed.len() as i64;
        let module_files = seed.iter().map(|m| m.files.len() as i64).sum::<i64>();
        let module_blobs = seed
            .iter()
            .flat_map(|m| m.files.iter().map(|f| f.sha256.clone()))
            .collect::<std::collections::BTreeSet<_>>()
            .len() as i64;
        let packaged_messages: i64 = crate::wiring::registry()
            .unwrap()
            .content_packages()
            .iter()
            .filter_map(|p| p.records_of("ui-messages"))
            .map(|file| file.records.len() as i64)
            .sum();
        let platform_content = [
            ("edge_route".to_owned(), routes),
            ("edge_route_policy".to_owned(), 1),
            ("edge_route_version".to_owned(), 1),
            ("migrate_once_step".to_owned(), 1),
            ("module_blob".to_owned(), module_blobs),
            ("module_version".to_owned(), module_versions),
            ("module_version_file".to_owned(), module_files),
            (
                "package_platform_resource".to_owned(),
                definitions + tiers + tier_values,
            ),
            (
                "platform_outbox".to_owned(),
                definitions + tiers + tier_values + 2 + module_versions,
            ),
            // 0125: 16 stripes of each ledger capacity, `heads` and `receipt-slots`.
            ("rate_capacity".to_owned(), 32),
            ("setting_definition".to_owned(), definitions),
            ("setting_platform_value".to_owned(), tier_values),
            ("tier".to_owned(), tiers),
            ("ui_input_head".to_owned(), 1),
            // Kn-dev spec ops/tenant-provisioning A1.
            ("ui_message_packaged".to_owned(), packaged_messages),
        ];
        let seeded: Vec<(String, i64)> = rows
            .iter()
            .filter(|(table, n)| *n > 0 && table != "outbox_partition" && table != "package_state")
            .cloned()
            .collect();
        assert_eq!(seeded, platform_content, "seed rows");
        let state: Vec<(String, String)> = sqlx::query_as("SELECT package_key, package_hash FROM package_state")
            .fetch_all(&mut admin)
            .await
            .unwrap();
        assert_eq!(state, [("core".to_owned(), crate::testing::core_hash())]);
    }

    /// Spec p2/06 → Seed content: a deployment migrated in Phase 1 holds core's tiers as
    /// `CURRENT` content; migration 0014 makes them `SEEDED`, and the next `migrate` leaves an
    /// operator's change to them as it is.
    #[sqlx::test(migrations = false)]
    async fn phase1_tiers_become_seeded(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let dir = std::env::temp_dir().join(format!("kn-core-p1-{}", uuid::Uuid::now_v7().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        for entry in std::fs::read_dir(&source).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            if name.as_str() < "0014" {
                std::fs::copy(&path, dir.join(&name)).unwrap();
            }
        }
        let migrator = sqlx::migrate::Migrator::new(dir.as_path()).await.unwrap();
        let phase1 = [kn_db::migrate::Migrations::new("core", migrator)];
        let result = kn_db::migrate::run(&tdb.database(), &phase1, &[], &DbOptions::default()).await;
        std::fs::remove_dir_all(&dir).unwrap();
        result.unwrap();

        let mut admin = tdb.admin().await;
        let tier = uuid::Uuid::now_v7();
        sqlx::query("INSERT INTO tier (id, code, label, updated_at) VALUES ($1, 'FREE', 'Starter', now())")
            .bind(tier)
            .execute(&mut admin)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO package_platform_resource (id, package_key, resource_type, natural_key, resource_id, \
             content_hash, package_version, state, updated_at) \
             VALUES ($1, 'core', 'tiers', 'FREE', $2, 'phase-1', '0.0.0', 'CURRENT', now())",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(tier)
        .execute(&mut admin)
        .await
        .unwrap();

        crate::testing::migrate(&tdb).await;
        let label: String = sqlx::query_scalar("SELECT label FROM tier WHERE code = 'FREE'")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(label, "Starter", "seed content is never updated");
        let states: Vec<(String, String)> = sqlx::query_as(
            "SELECT natural_key, state FROM package_platform_resource \
             WHERE package_key = 'core' AND resource_type = 'tiers' ORDER BY 1",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap();
        assert_eq!(
            states,
            ["ENTERPRISE", "FREE", "PROFESSIONAL", "UNLIMITED"].map(|code| (code.to_owned(), "SEEDED".to_owned()))
        );
    }

    /// Kn-dev spec p9/06 R37: migration 0139 gives every queued and dead event of core's outbox and
    /// audit queue its tenant's root as its node.
    #[sqlx::test(migrations = false)]
    async fn outbox_backfills_root(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = TestDatabase::provision(pool, connect).await;
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let dir = std::env::temp_dir().join(format!("kn-core-p9-06-{}", uuid::Uuid::now_v7().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        for entry in std::fs::read_dir(&source).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            if name.as_str() < "0139" {
                std::fs::copy(&path, dir.join(&name)).unwrap();
            }
        }
        let migrator = sqlx::migrate::Migrator::new(dir.as_path()).await.unwrap();
        let before = [kn_db::migrate::Migrations::new("core", migrator)];
        let result = kn_db::migrate::run(&tdb.database(), &before, &[], &DbOptions::default()).await;
        std::fs::remove_dir_all(&dir).unwrap();
        result.unwrap();

        let mut admin = tdb.admin().await;
        let tenant = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO tenant (id, slug, name, edition, status, updated_at) \
             VALUES ($1, 'queued', 'queued', 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant)
        .execute(&mut admin)
        .await
        .unwrap();
        for insert in [
            "INSERT INTO public.outbox (partition, id, tenant_id, kind, headers, payload) \
             VALUES (0, $1, $2, 'kn.test', '{}', '\\x00')",
            "INSERT INTO audit_queue.outbox (partition, id, tenant_id, kind, headers, payload) \
             VALUES (0, $1, $2, 'kn.test', '{}', '\\x00')",
            "INSERT INTO public.outbox_dead (partition, seq, id, tenant_id, kind, headers, payload, reason) \
             VALUES (0, 1, $1, $2, 'kn.test', '{}', '\\x00', 'test')",
            "INSERT INTO audit_queue.outbox_dead (partition, seq, id, tenant_id, kind, headers, payload, reason) \
             VALUES (0, 1, $1, $2, 'kn.test', '{}', '\\x00', 'test')",
        ] {
            sqlx::query(insert)
                .bind(uuid::Uuid::now_v7())
                .bind(tenant)
                .execute(&mut admin)
                .await
                .unwrap();
        }

        crate::testing::migrate(&tdb).await;
        for select in [
            "SELECT org_node_id FROM public.outbox WHERE kind = 'kn.test'",
            "SELECT org_node_id FROM public.outbox_dead WHERE kind = 'kn.test'",
            "SELECT org_node_id FROM audit_queue.outbox WHERE kind = 'kn.test'",
            "SELECT org_node_id FROM audit_queue.outbox_dead WHERE kind = 'kn.test'",
        ] {
            let nodes: Vec<uuid::Uuid> = sqlx::query_scalar(select).fetch_all(&mut admin).await.unwrap();
            assert_eq!(nodes, [tenant], "{select}");
        }
    }
}
