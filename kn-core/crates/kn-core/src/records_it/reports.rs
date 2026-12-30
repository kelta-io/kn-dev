//! The report engine over a migrated database (kn-dev spec p11/01).

use super::defined_fields::{field_id, publish, workers};
use super::*;

/// R44: `_aggregate` groups by a declared key of a `DEFINED_VALUES` field, not by the whole stored
/// object: two records that share the key and differ elsewhere are one group.
#[sqlx::test(migrations = false)]
async fn group_by_a_defined_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    workers(
        &h,
        json!({"filterKeys": [{"key": "age", "type": "INTEGER"}, {"key": "taxId", "type": "STRING"}]}),
    )
    .await;
    let field = field_id(&h, "workers", "details").await;
    publish(
        &h,
        field,
        json!({}),
        "2020-01-01",
        &[("taxId", "STRING", false), ("age", "INTEGER", false)],
    )
    .await;
    for (name, tax, age) in [("a", "X", 20), ("b", "X", 41), ("c", "Y", 35)] {
        h.create(
            "workers",
            json!({"name": name, "country": "DE", "details": {"values": {"taxId": tax, "age": age}}}),
        )
        .await;
    }
    let (status, body) = h
        .call(
            Method::GET,
            "workers/_aggregate?groupBy=details.taxId&sumOf=details.age",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let groups = body["data"]["attributes"]["groups"].as_array().unwrap();
    let found: Vec<(Value, Value, Value)> = groups
        .iter()
        .map(|g| {
            (
                g["key"]["details.taxId"].clone(),
                g["count"].clone(),
                g["sum"]["details.age"].clone(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [(json!("X"), json!(2), json!(61)), (json!("Y"), json!(1), json!(35))],
        "{body}"
    );
    h.stop().await;
}
