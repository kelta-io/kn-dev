//! Integration tests of slice p2/05 (spec p2/05 §6): companion columns, unique constraints and
//! tenant field types on a migrated database. The spec names them `core_storage::it::…`,
//! `core_metadata::it::…` and `core_model::it::…`; they live here with the fixture of slice p1/07.

use core_metadata::guards::references::IN_USE;
use kn_db::ddl::names;

use super::*;

/// The `uc_` index of `columns` on `table`.
/// A key's index; a key is per node unless it says `tenant` (kn-dev spec p9/03 R31).
fn key_index(table: &str, columns: &[&str]) -> String {
    let columns: Vec<String> = columns.iter().map(|c| (*c).to_owned()).collect();
    names::unique_key_scoped(table, &columns, kn_db::UniqueScope::Node)
}

/// How many outbox rows of the fixture's tenant name `id`.
async fn events_naming(f: &Fixture, id: Uuid) -> i64 {
    let mut admin = f.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 AND convert_from(payload, 'UTF8') LIKE '%' || $2 || '%'",
    )
    .bind(f.scope.id().as_uuid())
    .bind(id.to_string())
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

/// C8 (p10/03 R3: a MONEY field's second column is `<name>_currency`): a companion column is added and dropped with its field, counts for the delete's
/// confirmation, and is reconciled (`CREATE` when missing, `FAILED` on another type).
#[sqlx::test(migrations = false)]
async fn companion_columns_follow_their_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let orders = f.collection("orders").await;
    let price = id_of(&f.field(orders, "price", "MONEY").await.unwrap());
    let columns = f.columns_in(&f.scope, "orders").await;
    assert!(columns.contains(&("price".into(), "bigint".into())), "{columns:?}");
    assert!(
        columns.contains(&("price_currency".into(), "character".into())),
        "{columns:?}"
    );

    // The companion alone holds a value: the delete still needs confirmation.
    f.insert("orders", &[("price_currency", "text", "EUR")]).await;
    match f.delete(FIELDS, price, false).await.unwrap_err() {
        WriteError::ConfirmationRequired { meta, .. } => assert_eq!(meta["records"], json!(1)),
        other => panic!("{other:?}"),
    }

    let schema = f.schema();
    f.by_hand(&format!("ALTER TABLE \"{schema}\".orders DROP COLUMN price_currency"))
        .await;
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed, "{lines:#?}");
    assert!(items(&lines).contains(&("CREATE".into(), "column price_currency".into())));
    assert!(f.columns("orders").await.contains(&"price_currency".to_owned()));

    f.by_hand(&format!(
        "ALTER TABLE \"{schema}\".orders ALTER COLUMN price TYPE numeric(10,2)"
    ))
    .await;
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(failed, "a different precision fails the step");
    assert!(
        items(&lines).contains(&("FAILED".into(), "column price".into())),
        "{lines:#?}"
    );

    f.delete(FIELDS, price, true).await.unwrap();
    let left = f.columns("orders").await;
    assert!(!left.contains(&"price".to_owned()) && !left.contains(&"price_currency".to_owned()));
}

/// C13, D6, R12: a unique constraint is its `uc_` index; existing duplicates refuse it, a field
/// it names cannot be deleted, and reconcile creates a missing index and reports an orphan.
#[sqlx::test(migrations = false)]
async fn unique_constraints_reconcile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let stock = f.collection("stock").await;
    f.field(stock, "qty", "INTEGER").await.unwrap();
    let region = id_of(&f.field(stock, "region", "STRING").await.unwrap());
    f.insert("stock", &[("qty", "integer", "1"), ("region", "text", "eu")])
        .await;
    f.insert("stock", &[("qty", "integer", "1"), ("region", "text", "eu")])
        .await;
    let keys = json!({"uniqueConstraints": [{"fields": ["region", "qty"]}]});
    let error = f.update(COLLECTIONS, stock, keys.clone()).await.unwrap_err();
    assert_eq!(
        fields(&error),
        [("uniqueConstraints/0".to_owned(), "unique".to_owned())]
    );
    assert_eq!(
        message(&error),
        "Fields 'region', 'qty' have duplicate values; remove them before making them unique"
    );
    let index = key_index("stock", &["region", "qty"]);
    assert!(!f.indexes("stock").await.contains(&index));

    f.by_hand(&format!("DELETE FROM \"{}\".stock WHERE qty = 1", f.schema()))
        .await;
    f.update(COLLECTIONS, stock, keys).await.unwrap();
    assert!(f.indexes("stock").await.contains(&index));
    match f.delete(FIELDS, region, true).await.unwrap_err() {
        // Spec p2/08 G2: `uniqueConstraints` names its fields (`unique-constraints.v1`).
        WriteError::Conflict { code, detail, meta } => {
            assert_eq!(code, IN_USE);
            assert_eq!(
                detail,
                "fields 'stock.region' is used by collections 'stock'; change or delete them first"
            );
            assert_eq!(meta["dependantCount"], 1);
        }
        other => panic!("{other:?}"),
    }

    let schema = f.schema();
    f.by_hand(&format!(
        "DROP INDEX \"{schema}\".\"{index}\"; CREATE UNIQUE INDEX uc_stock_stale ON \"{schema}\".stock (tenant_id, qty)"
    ))
    .await;
    let (lines, failed) = f.reconcile(std::slice::from_ref(&f.scope)).await;
    assert!(!failed, "{lines:#?}");
    let found = items(&lines);
    assert!(
        found.contains(&("CREATE".into(), format!("index {index}"))),
        "{found:?}"
    );
    assert!(
        found.contains(&("ORPHANED".into(), "index uc_stock_stale".into())),
        "{found:?}"
    );
    assert!(f.indexes("stock").await.contains(&"uc_stock_stale".to_owned()), "kept");

    f.update(COLLECTIONS, stock, json!({"uniqueConstraints": []}))
        .await
        .unwrap();
    assert!(!f.indexes("stock").await.contains(&index));
}

/// R16, C10: a change of `uniqueConstraints` is a definition write: a new version, a
/// `ConfigChanged`, and the registry's resolved collection carries the key after its delivery.
#[sqlx::test(migrations = false)]
async fn unique_constraints_are_versioned_and_broadcast(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let stock = f.collection("stock").await;
    f.field(stock, "sku", "STRING").await.unwrap();
    let mut admin = f.tdb.admin().await;
    let stored: Value = sqlx::query_scalar("SELECT unique_constraints FROM collection WHERE id = $1")
        .bind(stock)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    assert_eq!(stored, json!([]), "[] by default");
    let (version, events) = (f.version(stock).await, events_naming(&f, stock).await);
    let stored = f
        .update(COLLECTIONS, stock, json!({"uniqueConstraints": [{"fields": ["sku"]}]}))
        .await
        .unwrap();
    assert_eq!(stored["uniqueConstraints"], json!([{"fields": ["sku"]}]));
    assert_eq!(f.version(stock).await, version + 1);
    assert!(events_naming(&f, stock).await > events, "a ConfigChanged");

    let tenants = TenantRegistry::new(f.db.clone());
    tenants.load().await.unwrap();
    let registry = UserCollections::new(f.db.clone(), Arc::new(Scopes(tenants)));
    registry.load().await.unwrap();
    let acme = f.scope.id();
    let keys = |r: &UserCollections| {
        r.get(acme, "stock")
            .unwrap()
            .resolve(&f.registry)
            .unwrap()
            .unique_keys
            .iter()
            .map(|k| k.fields.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&registry), [vec!["sku".to_owned()]]);
    f.update(COLLECTIONS, stock, json!({"uniqueConstraints": []}))
        .await
        .unwrap();
    assert_eq!(
        keys(&registry),
        [vec!["sku".to_owned()]],
        "nothing changes before the delivery"
    );
    registry
        .apply(&config_delivery(COLLECTIONS, Some(acme), stock, ConfigChange::Updated))
        .await
        .unwrap();
    assert!(keys(&registry).is_empty());
}

/// C9, rule 3: a tenant field type's change reaches every registry only through its
/// `ConfigChanged`: each pod's collections are rebuilt over the new entry after its delivery.
#[sqlx::test(migrations = false)]
async fn field_types_change_rebuilds_dependent_collections(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let rating = id_of(
        &f.create(
            core_model::kernel::FIELD_TYPES,
            json!({"key": "CUSTOM_RATING", "displayName": "Rating", "storageType": "integer",
                   "validation": {"minValue": 1, "maxValue": 5}, "active": true}),
        )
        .await
        .unwrap(),
    );
    let reviews = f.collection("reviews").await;
    f.field(reviews, "stars", "CUSTOM_RATING").await.unwrap();

    let acme = f.scope.id();
    let mut pods = Vec::new();
    for _ in 0..2 {
        let tenants = TenantRegistry::new(f.db.clone());
        tenants.load().await.unwrap();
        let registry = UserCollections::new(f.db.clone(), Arc::new(Scopes(tenants)));
        registry.load().await.unwrap();
        pods.push(registry);
    }
    let max = |r: &UserCollections| {
        r.get(acme, "reviews")
            .unwrap()
            .resolve(&f.registry)
            .unwrap()
            .field("stars")
            .unwrap()
            .type_rules
            .max_value
    };
    for pod in &pods {
        assert_eq!(max(pod), Some(5.0));
    }
    f.update(
        core_model::kernel::FIELD_TYPES,
        rating,
        json!({"validation": {"minValue": 1, "maxValue": 10}}),
    )
    .await
    .unwrap();
    let delivery = config_delivery(
        core_model::kernel::FIELD_TYPES,
        Some(acme),
        rating,
        ConfigChange::Updated,
    );
    pods[0].apply(&delivery).await.unwrap();
    assert_eq!(max(&pods[0]), Some(10.0));
    assert_eq!(max(&pods[1]), Some(5.0), "the other pod waits for its delivery");
    pods[1].apply(&delivery).await.unwrap();
    assert_eq!(max(&pods[1]), Some(10.0));
}
