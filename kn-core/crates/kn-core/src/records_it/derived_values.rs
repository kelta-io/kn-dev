//! Derived values over the real hooks (kn-dev spec p8/16): the tests that need the definition
//! version, the `ConfigChanged` handler, the lookup reads or a flow's write.

use super::*;
use axum::body::Bytes;
use core_api::records::{ToolCall, ToolOperation, tool_call, tool_ready};
use core_query::Fresh;

/// `products` and `order-lines`: a line's `unitPrice` is its product's `listPrice`, its `title`
/// the product's `name` (both through `product`), `net` the price times the quantity.
async fn catalog(h: &Harness, echo: bool) {
    h.define(
        "products",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true, "unique": true},
            {"name": "listPrice", "type": "DOUBLE"},
        ]),
        true,
    )
    .await;
    h.define(
        "order-lines",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true, "unique": true},
            {"name": "product", "type": "LOOKUP", "reference": {"collection": "products"}},
            {"name": "quantity", "type": "INTEGER"},
            {"name": "unitPrice", "type": "DOUBLE", "derive": {
                "expression": "price", "lookups": {"price": {"reference": "product", "field": "listPrice"}}}},
            {"name": "title", "type": "STRING", "derive": {
                "expression": "productName", "lookups": {"productName": {"reference": "product", "field": "name"}}}},
            {"name": "net", "type": "DOUBLE", "derive": {"expression": "unitPrice * quantity"}},
        ]),
        echo,
    )
    .await;
}

/// The id of `field`'s row of `collection`, read from the database.
async fn field_id(h: &Harness, collection: &str, field: &str) -> Uuid {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h
        .engine
        .resolve(&mut tx, collection, Fresh::Database { lock: false })
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    resolved.collection.field(field).unwrap().id.unwrap()
}

/// `field`'s derivation as `fresh` reads it.
async fn derivation(h: &Harness, collection: &str, field: &str, fresh: Fresh) -> Option<String> {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h.engine.resolve(&mut tx, collection, fresh).await.unwrap();
    tx.rollback().await.unwrap();
    resolved
        .collection
        .field(field)
        .unwrap()
        .derive
        .as_ref()
        .map(|derive| derive.expression.clone())
}

fn line(name: &str, product: &str, quantity: i64) -> Value {
    linked(
        json!({"name": name, "quantity": quantity}),
        &[("product", "products", Some(product))],
    )
}

/// R7: a derivation is part of its collection's definition. A committed change reaches the
/// registry only through its `ConfigChanged` handler: without the echo this process still serves
/// the old definition, the database already holds the new one, and the echo's handler applies it.
#[sqlx::test(migrations = false)]
async fn derive_change_reloads_in_handler_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    catalog(&h, true).await;
    let net = field_id(&h, "order-lines", "net").await;
    h.system_update(FIELDS, net, json!({"derive": {"expression": "quantity * 2"}}), false)
        .await;
    assert_eq!(
        derivation(&h, "order-lines", "net", Fresh::Registry).await.as_deref(),
        Some("unitPrice * quantity")
    );
    assert_eq!(
        derivation(&h, "order-lines", "net", Fresh::Database { lock: false })
            .await
            .as_deref(),
        Some("quantity * 2")
    );
    h.system_update(FIELDS, net, json!({"derive": {"expression": "quantity * 3"}}), true)
        .await;
    assert_eq!(
        derivation(&h, "order-lines", "net", Fresh::Registry).await.as_deref(),
        Some("quantity * 3")
    );
    h.stop().await;
}

/// R12: lookups read their target with the writer's read decision, once per (reference, id),
/// whatever the number of lookups through it; R8, R9: the values, in dependency order.
#[sqlx::test(migrations = false)]
async fn one_read_per_reference(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    catalog(&h, true).await;
    let product = h.create("products", json!({"name": "Pen", "listPrice": 2.5})).await;
    let product = id(&product);
    h.steps();
    let created = h.create_document("order-lines", line("a", &product, 4)).await;
    let reads = h
        .steps()
        .into_iter()
        .filter(|step| step == "access products read")
        .count();
    // One for the fields the writer may read of `products`, one for the row.
    assert_eq!(reads, 2, "two lookups through one reference read it once");
    assert_eq!(created["attributes"]["unitPrice"], json!(2.5));
    assert_eq!(created["attributes"]["title"], json!("Pen"));
    assert_eq!(created["attributes"]["net"], json!(10.0));

    // R14: a writer who may not read the target cannot derive from it.
    h.rules.lock().unwrap().deny_read.insert("products".to_owned());
    let (status, body) = h.call(Method::POST, "order-lines", Some(line("b", &product, 1))).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], "derivedSourceHidden", "{body}");
    assert_eq!(h.count("order-lines").await, 1);
    h.stop().await;
}

/// R12, R16: a flow's record write derives, and its lookups read as the run identity: the record
/// entry's caller, refused where that caller may not read.
#[sqlx::test(migrations = false)]
async fn flow_write_reads_as_its_run_identity(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    catalog(&h, true).await;
    let product = h.create("products", json!({"name": "Ink", "listPrice": 3.0})).await;
    let product = id(&product);
    let settings = crate::settings::over(&h.db, &h.tenants);
    settings.load().await.unwrap();
    let gate = TestGate {
        tenants: vec![(SLUG, h.scope.clone())],
        user: h.admin,
        rules: h.rules.clone(),
    };
    let state = RecordsState::new(gate, h.engine.clone(), h.db.clone(), settings, h.dispatcher.clone());
    let literal = BTreeSet::new();
    let write = async |name: &str| {
        let ready = tool_ready(&state, &h.scope).await?;
        let call = ToolCall {
            slug: SLUG,
            collection: "order-lines",
            operation: ToolOperation::Create(Bytes::from(
                json!({"data": {"type": "order-lines", "attributes": {"name": name, "quantity": 2},
                    "relationships": {"product": {"data": {"type": "products", "id": h.wire("products", &product)}}}}})
                .to_string(),
            )),
            run: Uuid::now_v7(),
            correlation_id: Uuid::now_v7(),
            literal: &literal,
            module_read: false,
        };
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let answer = tool_call(&state, &h.scope, &ready, &mut tx, &call).await;
        tx.rollback().await.unwrap();
        answer.map(|answer| answer.document.unwrap())
    };
    h.steps();
    let document = write("a").await.unwrap();
    assert_eq!(document["data"]["attributes"]["net"], json!(6.0), "{document}");
    assert!(
        h.steps().iter().any(|step| step == "access products read"),
        "the run identity's read decision"
    );
    h.rules.lock().unwrap().deny_read.insert("products".to_owned());
    let refused = write("b").await.unwrap_err();
    assert_eq!((refused.status(), refused.code()), (StatusCode::FORBIDDEN, "FORBIDDEN"));
    h.stop().await;
}

/// R6: a lookup's target field cannot be deleted while a derivation reads it; the reference and
/// a field the expression reads neither. A derived field nothing reads can go.
#[sqlx::test(migrations = false)]
async fn a_lookup_restricts_the_delete_of_its_target_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    catalog(&h, true).await;
    let delete = async |collection: &str, field: &str| {
        let id = field_id(&h, collection, field).await;
        let actor = h.actor();
        let request = Request::testing(&actor, None, None);
        let fields = h.pipeline.registry().get(FIELDS).unwrap();
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let result = h
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, fields, id, true)
            .await;
        tx.rollback().await.unwrap();
        result.map(|_| ())
    };
    for (collection, field) in [
        ("products", "listPrice"),
        ("order-lines", "product"),
        ("order-lines", "quantity"),
    ] {
        let refused = delete(collection, field).await.unwrap_err();
        assert_eq!(
            (refused.status(), refused.code()),
            (409, "IN_USE"),
            "{collection}.{field}: {refused:?}"
        );
    }
    delete("order-lines", "title").await.unwrap();
    h.stop().await;
}

/// Kn-dev spec p8/40 R49: a path in a derivation behaves as a named lookup: read with the writer's
/// decision, stored, and refused where the writer may not read.
#[sqlx::test(migrations = false)]
async fn a_path_is_a_lookup(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    catalog(&h, true).await;
    h.define(
        "quotes",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "product", "type": "LOOKUP", "reference": {"collection": "products"}},
            {"name": "quantity", "type": "INTEGER"},
            {"name": "net", "type": "DOUBLE", "derive": {"expression": "product.listPrice * quantity"}},
        ]),
        true,
    )
    .await;
    let product = id(&h.create("products", json!({"name": "Pen", "listPrice": 2.5})).await);
    let created = h.create_document("quotes", line("a", &product, 4)).await;
    assert_eq!(created["attributes"]["net"], json!(10.0));
    // Supplying the reference supplies a source; a change of the target changes nothing stored.
    let mut change = json!({"data": {"type": "products", "id": product, "attributes": {"listPrice": 3.0}}});
    let (status, body) = h
        .call(Method::PATCH, &format!("products/{product}"), Some(change.clone()))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path = format!("quotes/{}", id(&created));
    let (_, body) = h.call(Method::GET, &path, None).await;
    assert_eq!(body["data"]["attributes"]["net"], json!(10.0));
    change = line("a", &product, 4);
    change["data"]["id"] = json!(id(&created));
    let (status, body) = h.call(Method::PATCH, &path, Some(change)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["net"], json!(12.0), "{body}");
    h.rules.lock().unwrap().deny_read.insert("products".to_owned());
    let (status, body) = h.call(Method::POST, "quotes", Some(line("b", &product, 1))).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], "derivedSourceHidden", "{body}");
    h.stop().await;
}
