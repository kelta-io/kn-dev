//! Kn-dev spec p9/01 C6: after `kn migrate` (every service's migrations and post-migrate steps),
//! every `tenant_isolation` policy in the database, in every schema, is kn-db's one init-plan
//! form: `policy_expression(<column>)` for `USING` and `WITH CHECK`, permissive, `FOR ALL`, `TO
//! public`. That covers core's `public`, `kn_data` and `audit_queue`, kn-identity's `identity`
//! and `identity_audit_queue`, kn-notify's `notify`, kn-files' `files`, the tables kn-sdk-rust's
//! outbox, jobs and audit crates create in each, a tenant's data schema written by the DDL
//! session, and a tenant table still in the old form, which the post-migrate step
//! `rewrite-tenant-isolation` brings to the new one.

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use common::{database_url, free_port, migrate};
use core_settings::TenantScopes as _;
use core_tenancy::TenantRegistry;
use kn_db::testing::TestDatabase;
use kn_db::{DdlOp, TenantId};
use kn_nats::testing::NatsServer;
use sqlx::Row as _;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

#[sqlx::test(migrations = false)]
async fn every_tenant_isolation_policy_is_the_init_plan_form(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let url = database_url(&tdb);
    let nats = NatsServer::start();
    let migrated = migrate(&url, &nats);
    assert!(
        migrated.status.success(),
        "{}",
        String::from_utf8_lossy(&migrated.stderr)
    );
    common::bootstrap_with_claim_link(&url, free_port());

    let db = tdb.db();
    let mut admin = tdb.admin().await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM tenant WHERE slug = $1")
        .bind(common::SLUG)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let scope = TenantRegistry::new(db.clone())
        .scope(TenantId::from_uuid(id).unwrap())
        .await
        .unwrap()
        .expect("the bootstrapped tenant");
    let schema = scope.data_schema().as_str().to_owned();

    // A user table, as the DDL session writes one.
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    let mut session = tx.ddl(Duration::from_secs(5)).await.unwrap();
    session.apply(&DdlOp::CreateSchema).await.unwrap();
    for op in [
        DdlOp::CreateTable { table: "probe".into() },
        DdlOp::EnableRls { table: "probe".into() },
        DdlOp::CreatePolicy { table: "probe".into() },
    ] {
        session.apply(&op).await.unwrap();
    }
    session.finish().await.unwrap();
    tx.commit().await.unwrap();

    // A tenant table still in the form before C6, as a tenant provisioned earlier has.
    let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
    let mut session = tx.ddl(Duration::from_secs(5)).await.unwrap();
    for op in [
        DdlOp::CreateTable { table: "legacy".into() },
        DdlOp::EnableRls { table: "legacy".into() },
        DdlOp::CreatePolicy { table: "legacy".into() },
    ] {
        session.apply(&op).await.unwrap();
    }
    session.finish().await.unwrap();
    tx.commit().await.unwrap();
    kn_db::testing::write_legacy_policy(&mut admin, &schema, "legacy")
        .await
        .unwrap();

    // The post-migrate step rewrites it; a second run finds nothing to do.
    for _ in 0..2 {
        let again = migrate(&url, &nats);
        assert!(again.status.success(), "{}", String::from_utf8_lossy(&again.stderr));
    }

    // The contract form, as this server deparses it.
    let mut expected = BTreeMap::new();
    for column in ["tenant_id", "id"] {
        let form = kn_db::testing::deparsed_policy(&mut admin, column).await.unwrap();
        expected.insert(column, form.expect("kn_pinned_tenant() exists"));
    }

    let rows = sqlx::query(
        "SELECT p.schemaname::text AS schema, p.tablename::text AS table_name, p.permissive, p.cmd, \
                p.roles::text[] AS roles, p.qual, p.with_check, \
                EXISTS (SELECT 1 FROM pg_attribute a \
                        WHERE a.attrelid = format('%I.%I', p.schemaname, p.tablename)::regclass \
                          AND a.attname = 'tenant_id' AND NOT a.attisdropped) AS has_tenant_id \
         FROM pg_policies p \
         WHERE p.policyname = 'tenant_isolation' AND p.schemaname NOT LIKE 'pg_temp%' \
         ORDER BY 1, 2",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let mut schemas = std::collections::BTreeSet::new();
    let mut wrong = Vec::new();
    for row in &rows {
        let schema: String = row.get("schema");
        let table: String = row.get("table_name");
        let column = if row.get::<bool, _>("has_tenant_id") {
            "tenant_id"
        } else {
            "id"
        };
        let form = &expected[column];
        let ok = row.get::<String, _>("permissive") == "PERMISSIVE"
            && row.get::<String, _>("cmd") == "ALL"
            && row.get::<Vec<String>, _>("roles") == ["public"]
            && row.get::<Option<String>, _>("qual").as_ref() == Some(form)
            && row.get::<Option<String>, _>("with_check").as_ref() == Some(form);
        if !ok {
            wrong.push(format!("{schema}.{table}: {:?}", row.get::<Option<String>, _>("qual")));
        }
        schemas.insert(if schema == scope.data_schema().as_str() {
            "<tenant>".to_owned()
        } else {
            schema
        });
    }
    assert!(wrong.is_empty(), "not the init-plan form:\n{}", wrong.join("\n"));
    for owned in [
        "public",
        "kn_data",
        "audit_queue",
        "identity",
        "identity_audit_queue",
        "notify",
        "files",
        "<tenant>",
    ] {
        assert!(
            schemas.contains(owned),
            "no tenant_isolation policy in {owned}: {schemas:?}"
        );
    }
    let tenant_tables: Vec<&str> = rows
        .iter()
        .filter(|r| r.get::<String, _>("schema") == schema)
        .map(|r| r.get::<&str, _>("table_name"))
        .collect();
    assert!(
        tenant_tables.contains(&"probe") && tenant_tables.contains(&"legacy"),
        "{tenant_tables:?}"
    );
}
