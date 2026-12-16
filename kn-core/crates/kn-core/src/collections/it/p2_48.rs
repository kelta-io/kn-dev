//! Integration tests of slice p2/48 (spec p2/48 §6): range keys are `rk_` exclusion constraints
//! built in the definition's DDL session and kept by reconcile.

use kn_db::ddl::names;

use super::*;

/// The constraint name of a node-scoped DATE key `(key, from, to)`.
fn range_constraint(table: &str, key: &[&str], from: &str, to: &str) -> String {
    let key: Vec<String> = key.iter().map(|c| (*c).to_owned()).collect();
    names::range_key(table, &key, from, to, kn_db::RangeKind::Date, kn_db::UniqueScope::Node)
}

/// R10, R11, R12: a range key is its `rk_` exclusion constraint; existing overlaps refuse it,
/// a field it names cannot be deleted, reconcile creates a missing constraint and reports an
/// orphan, and removing the item drops the constraint.
#[sqlx::test(migrations = false)]
async fn range_keys_reconcile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let rates = f.collection("rates").await;
    f.field(rates, "plan", "STRING").await.unwrap();
    let starts = id_of(&f.field(rates, "starts_on", "DATE").await.unwrap());
    f.update(FIELDS, starts, json!({"required": true})).await.unwrap();
    f.field(rates, "ends_on", "DATE").await.unwrap();

    let both = [
        ("plan", "text", "a"),
        ("starts_on", "date", "2026-01-01"),
        ("ends_on", "date", "2026-12-31"),
    ];
    f.insert("rates", &both).await;
    f.insert(
        "rates",
        &[
            ("plan", "text", "a"),
            ("starts_on", "date", "2026-06-01"),
            ("ends_on", "date", "2027-06-01"),
        ],
    )
    .await;
    let key = json!({"rangeKeys": [{"key": ["plan"], "from": "starts_on", "to": "ends_on"}]});
    let error = f.update(COLLECTIONS, rates, key.clone()).await.unwrap_err();
    assert_eq!(fields(&error), [("rangeKeys/0".to_owned(), "rangeOverlap".to_owned())]);
    let name = range_constraint("rates", &["plan"], "starts_on", "ends_on");
    assert!(
        f.exclusions("rates").await.is_empty(),
        "the refused key left nothing behind"
    );

    f.by_hand(&format!(
        "DELETE FROM \"{}\".rates WHERE starts_on = '2026-06-01'",
        f.schema()
    ))
    .await;
    f.update(COLLECTIONS, rates, key).await.unwrap();
    assert_eq!(f.exclusions("rates").await, std::slice::from_ref(&name));
    match f.delete(FIELDS, starts, true).await.unwrap_err() {
        WriteError::Conflict { code, .. } => assert_eq!(code, core_metadata::guards::references::IN_USE),
        other => panic!("{other:?}"),
    }

    let schema = f.schema();
    f.by_hand(&format!(
        "ALTER TABLE \"{schema}\".rates DROP CONSTRAINT \"{name}\"; \
         ALTER TABLE \"{schema}\".rates ADD CONSTRAINT rk_rates_stale EXCLUDE USING gist \
         (tenant_id WITH =, plan WITH =, daterange(starts_on, ends_on, '[]') WITH &&)"
    ))
    .await;
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed, "{lines:#?}");
    let found = items(&lines);
    assert!(
        found.contains(&("CREATE".into(), format!("constraint {name}"))),
        "{found:?}"
    );
    assert!(
        found.contains(&("ORPHANED".into(), "constraint rk_rates_stale".into())),
        "{found:?}"
    );
    assert!(
        f.exclusions("rates").await.contains(&"rk_rates_stale".to_owned()),
        "kept"
    );

    f.update(COLLECTIONS, rates, json!({"rangeKeys": []})).await.unwrap();
    assert!(!f.exclusions("rates").await.contains(&name));
}
