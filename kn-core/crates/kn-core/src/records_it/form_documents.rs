//! Kn-dev spec p6/17 R31: what a person answers and signs is sealed wherever it is stored.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::authz_it::form_documents::{Fixture, NUMBER, template};
use axum::http::StatusCode;
use serde_json::json;

/// No table and no event holds a protected value, a draft's answer or a signed PDF in the clear,
/// whatever its schema: as text, or as the bytes of a `bytea`.
#[sqlx::test(migrations = false)]
async fn tables_and_outbox_hold_no_plaintext(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.template(template(json!({}))).await;
    f.signed().await;
    let draft = f.started().await;
    let (status, body) = f
        .answer(&draft, json!({"status": "zebra-answer", "taxNumber": "900-11-2233"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f.review_as(f.signer, &draft).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let challenge = body["data"]["attributes"]["challenge"].as_str().unwrap().to_owned();

    // The fake renderer's PDF is the items' text, so a clear PDF holds the answers too.
    let secrets = [NUMBER, "900-11-2233", "zebra-answer", "Ada Example", challenge.as_str()];
    let mut admin = f.h.tdb.admin().await;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', n.nspname, c.relname) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r', 'p') AND NOT c.relispartition AND n.nspname NOT LIKE 'pg\\_%' \
           AND n.nspname <> 'information_schema' ORDER BY 1",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    for own in [
        "form_document",
        "form_review",
        "form_evidence",
        "document",
        "document_content",
    ] {
        assert!(
            tables.iter().any(|t| t.ends_with(&format!(".{own}"))),
            "{own}: {tables:?}"
        );
    }
    assert!(tables.iter().any(|t| t.contains("outbox")), "{tables:?}");
    let mut found = Vec::new();
    for table in &tables {
        for secret in secrets {
            let hex: String = secret.bytes().map(|b| format!("{b:02x}")).collect();
            let rows: i64 = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT count(*) FROM {table} t WHERE strpos(t::text, "
            ))
            .push_bind(secret)
            .push(") > 0 OR strpos(t::text, ")
            .push_bind(hex)
            .push(") > 0")
            .build_query_scalar()
            .fetch_one(&mut admin)
            .await
            .unwrap();
            if rows > 0 {
                found.push(format!("{table}: {secret}"));
            }
        }
    }
    assert!(found.is_empty(), "stored in the clear: {found:?}");
}
