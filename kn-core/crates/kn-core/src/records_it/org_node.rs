//! Kn-dev spec p9/03 R15: every user table's node column and index.

use super::*;

/// R15: each user table has `org_node_id uuid NOT NULL` with no default, and `no_<t>` on
/// `(tenant_id, org_node_id, created_at, id)`.
#[sqlx::test(migrations = false)]
async fn column_and_index_on_every_user_table(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.define("widgets", None, json!([{"name": "title", "type": "STRING"}]), true)
        .await;
    let mut admin = h.tdb.admin().await;
    let tables: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_schema::text, table_name::text FROM information_schema.tables \
         WHERE table_schema LIKE 't\\_%' AND table_type = 'BASE TABLE' \
         AND table_name IN (SELECT name FROM public.collection WHERE system_collection IS NOT TRUE) \
         ORDER BY 1, 2",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert!(tables.len() >= 2, "{tables:?}");
    for (schema, table) in tables {
        let column: (String, String, Option<String>) = sqlx::query_as(
            "SELECT data_type::text, is_nullable::text, column_default::text \
             FROM information_schema.columns \
             WHERE table_schema = $1 AND table_name = $2 AND column_name = 'org_node_id'",
        )
        .bind(&schema)
        .bind(&table)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert_eq!(column, ("uuid".to_owned(), "NO".to_owned(), None), "{schema}.{table}");
        let index: String = sqlx::query_scalar(
            "SELECT indexdef FROM pg_indexes WHERE schemaname = $1 AND tablename = $2 AND indexname = $3",
        )
        .bind(&schema)
        .bind(&table)
        .bind(format!("no_{table}"))
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert!(
            index.ends_with("(tenant_id, org_node_id, created_at, id)"),
            "{schema}.{table}: {index}"
        );
    }
    drop(admin);
    h.stop().await;
}
