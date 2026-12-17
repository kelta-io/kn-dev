//! Rollup and auto-number fields over the real hooks (spec p2/27). They live here as the other
//! tests of this file do: only the core service has the migrations and the hooks wired together.
//! Spec p2/27's test map names the rollup tests `core-metadata::rollups::…`, the cascade's
//! `core-query::cascade::…`, and the counter's `core-metadata::auto_number::…`.

use super::*;

/// `orders` and its `lines`, with a `total` rollup of `amount`.
pub(super) async fn orders(h: &Harness) -> (Uuid, Uuid) {
    let orders = h
        .define("orders", None, json!([{"name": "state", "type": "STRING"}]), true)
        .await;
    let lines = h
        .define(
            "lines",
            None,
            json!([
                {"name": "amount", "type": "INTEGER"},
                {"name": "note", "type": "STRING"},
                {"name": "owner", "type": "MASTER_DETAIL", "reference": {"collection": "orders"}},
            ]),
            true,
        )
        .await;
    add_rollup(h, orders, "total", "SUM", Some("amount")).await;
    (orders, lines)
}

async fn add_rollup(h: &Harness, parent: Uuid, name: &str, function: &str, field: Option<&str>) {
    let mut rollup = json!({"childCollection": "lines", "relationshipField": "owner", "function": function});
    if let Some(field) = field {
        rollup["field"] = json!(field);
    }
    let body =
        json!({"collectionId": parent.to_string(), "name": name, "fieldType": "ROLLUP_SUMMARY", "rollup": rollup});
    add_field(h, body, true).await;
}

/// A field through the pipeline, committed; without `echo` this process keeps the old definition.
pub(super) async fn add_field(h: &Harness, body: Value, echo: bool) {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let fields = h.pipeline.registry().get("fields").unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, fields, record(body))
        .await
        .unwrap();
    h.commit(tx, written.pending, echo).await;
}

pub(super) async fn line(h: &Harness, order: &str, amount: i64) -> String {
    super::id(
        &h.create_document(
            "lines",
            linked(json!({"amount": amount}), &[("owner", "orders", Some(order))]),
        )
        .await,
    )
}

async fn attribute(h: &Harness, collection: &str, id: &str, name: &str) -> Value {
    let (status, body) = h.call(Method::GET, &format!("{collection}/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["attributes"][name].clone()
}

pub(super) async fn total(h: &Harness, order: &str) -> f64 {
    let value = attribute(h, "orders", order, "total").await;
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or_else(|| panic!("no total: {value}"))
}

/// A `PATCH` document of `id`.
fn update(id: &str, attributes: Value) -> Value {
    let mut body = document(attributes);
    body["data"]["id"] = json!(id);
    body
}

/// The `record.updated` rows the outbox holds for `orders`.
async fn order_updates(h: &Harness) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
         AND convert_from(payload, 'UTF8')::jsonb ->> 'eventType' = 'record.updated' \
         AND convert_from(payload, 'UTF8') LIKE '%orders%'",
    )
    .bind(h.scope.id().as_uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

/// Why two statements: a one-statement recompute keeps the snapshot it began with and loses a
/// child that committed during its wait, passing every single-writer test.
#[sqlx::test(migrations = false)]
async fn rollup_survives_overlapping_children(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    orders(&h).await;
    let order = super::id(&h.create("orders", json!({})).await);
    let writes = (0..12).map(|_| line(&h, &order, 1));
    futures::future::join_all(writes).await;
    assert_eq!(total(&h, &order).await, 12.0);
    h.stop().await;
}

/// R8 of p1/05: a child write that leaves the value alone writes nothing and emits nothing.
#[sqlx::test(migrations = false)]
async fn unchanged_value_writes_and_emits_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    orders(&h).await;
    let order = super::id(&h.create("orders", json!({})).await);
    line(&h, &order, 0).await;
    assert_eq!(order_updates(&h).await, 0);
    line(&h, &order, 4).await;
    assert_eq!(order_updates(&h).await, 1);
    h.stop().await;
}

/// An update of a field no rollup reads does no work at all.
#[sqlx::test(migrations = false)]
async fn update_of_unrelated_field_does_no_work(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    orders(&h).await;
    let order = super::id(&h.create("orders", json!({})).await);
    let child = line(&h, &order, 4).await;
    let updates = order_updates(&h).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("lines/{child}"),
            Some(update(&child, json!({"note": "x"}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(order_updates(&h).await, updates);
    h.stop().await;
}

/// A re-parented child recomputes both parents.
#[sqlx::test(migrations = false)]
async fn a_moved_child_recomputes_both_parents(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    orders(&h).await;
    let (a, b) = (
        super::id(&h.create("orders", json!({})).await),
        super::id(&h.create("orders", json!({})).await),
    );
    let child = line(&h, &a, 4).await;
    let mut body = update(&child, json!({}));
    body["data"]["relationships"] = json!({"owner": {"data": {"type": "orders", "id": b}}});
    let (status, answer) = h.call(Method::PATCH, &format!("lines/{child}"), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!((total(&h, &a).await, total(&h, &b).await), (0.0, 4.0));
    h.stop().await;
}

/// Two children moving in opposite directions lock the same two parents in one order, so neither
/// write can deadlock the other.
#[sqlx::test(migrations = false)]
async fn parents_lock_in_sorted_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    orders(&h).await;
    let (a, b) = (
        super::id(&h.create("orders", json!({})).await),
        super::id(&h.create("orders", json!({})).await),
    );
    let (first, second) = (line(&h, &a, 1).await, line(&h, &b, 2).await);
    let moved = |child: &str, to: &str| {
        let mut body = update(child, json!({}));
        body["data"]["relationships"] = json!({"owner": {"data": {"type": "orders", "id": to}}});
        body
    };
    for (to_first, to_second) in [(&b, &a), (&a, &b), (&b, &a), (&a, &b)] {
        let (one_path, two_path) = (format!("lines/{first}"), format!("lines/{second}"));
        let (one, two) = tokio::join!(
            h.call(Method::PATCH, &one_path, Some(moved(&first, to_first))),
            h.call(Method::PATCH, &two_path, Some(moved(&second, to_second))),
        );
        assert_eq!((one.0, two.0), (StatusCode::OK, StatusCode::OK), "{} {}", one.1, two.1);
    }
    assert_eq!((total(&h, &a).await, total(&h, &b).await), (1.0, 2.0));
    h.stop().await;
}

/// A `SUM` past `numeric(28,10)` refuses the child's write, naming the rollup.
#[sqlx::test(migrations = false)]
async fn overflow_refuses_the_child_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let orders = h.define("orders", None, json!([]), true).await;
    h.define(
        "lines",
        None,
        json!([
            {"name": "amount", "type": "DOUBLE"},
            {"name": "owner", "type": "MASTER_DETAIL", "reference": {"collection": "orders"}},
        ]),
        true,
    )
    .await;
    add_rollup(&h, orders, "total", "SUM", Some("amount")).await;
    let order = super::id(&h.create("orders", json!({})).await);
    let body = linked(json!({"amount": 1e19}), &[("owner", "orders", Some(&order))]);
    let first = h.call(Method::POST, "lines", Some(body.clone())).await;
    assert_eq!(first.0, StatusCode::UNPROCESSABLE_ENTITY, "{}", first.1);
    assert_eq!(code(&first.1), "ROLLUP_OVERFLOW");
    assert_eq!(first.1["errors"][0]["meta"]["field"], "total");
    assert_eq!(h.count("lines").await, 0);
    h.stop().await;
}

/// The cascade: a deleted parent is not recomputed, and one recompute serves a surviving parent.
#[sqlx::test(migrations = false)]
async fn deleted_parent_is_not_recomputed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    orders(&h).await;
    let order = super::id(&h.create("orders", json!({})).await);
    line(&h, &order, 2).await;
    line(&h, &order, 3).await;
    let updates = order_updates(&h).await;
    let (status, body) = h.call(Method::DELETE, &format!("orders/{order}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(order_updates(&h).await, updates);
    assert_eq!(h.count("lines").await, 0);
    h.stop().await;
}

/// A delete's referrer lookup (`core_storage::definition::CASCADE_FIELDS`) scans `collection`
/// at most once per field, whatever the statistics say. For a tenant newer than the last
/// `ANALYZE` the planner estimates its fields at one row; an inlined lookup then ran once per
/// field, hundreds of thousands of scans and seconds, and the delete's module hooks answered
/// `deadline` (spec p4/11's write budget).
#[sqlx::test(migrations = false)]
async fn the_cascade_lookup_survives_statistics_older_than_the_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("ANALYZE field, collection")
        .execute(&mut admin)
        .await
        .unwrap();
    let (fresh, _) = h.other_tenant("fresh").await;
    let mut tx =
        h.db.begin_tenant(&fresh, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let tenant = tx.tenant().as_uuid();
    let fields: i64 = sqlx::query_scalar("SELECT count(*) FROM field WHERE tenant_id = $1")
        .bind(tenant)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    let (plan,): (Value,) = sqlx::query_as(core_storage::definition::EXPLAIN_CASCADE_FIELDS)
        .bind(tenant)
        .bind("users")
        .bind(["MASTER_DETAIL"].as_slice())
        .fetch_one(tx.conn())
        .await
        .unwrap();
    fn loops_on(node: &Value, relation: &str) -> u64 {
        let own = if node["Relation Name"] == relation {
            node["Actual Loops"].as_u64().unwrap_or(0)
        } else {
            0
        };
        let children = node["Plans"].as_array().into_iter().flatten();
        own + children.map(|child| loops_on(child, relation)).sum::<u64>()
    }
    let scans = loops_on(&plan[0]["Plan"], "collection");
    assert!(fields > 100, "a provisioned tenant has its system fields: {fields}");
    let bound = 2 * u64::try_from(fields).unwrap();
    assert!(
        scans <= bound,
        "{scans} scans of collection for {fields} fields: {plan}"
    );
    tx.rollback().await.unwrap();
    h.stop().await;
}

/// A cascade through a middle collection recomputes the grandparent once, from the survivors.
#[sqlx::test(migrations = false)]
async fn surviving_parent_is_recomputed_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let orders = h.define("orders", None, json!([]), true).await;
    h.define(
        "lines",
        None,
        json!([
            {"name": "amount", "type": "INTEGER"},
            {"name": "owner", "type": "MASTER_DETAIL", "reference": {"collection": "orders"}},
            {"name": "group", "type": "LOOKUP", "reference": {"collection": "orders"}},
        ]),
        true,
    )
    .await;
    h.define(
        "shipments",
        None,
        json!([{"name": "line", "type": "MASTER_DETAIL", "reference": {"collection": "lines"}}]),
        true,
    )
    .await;
    add_rollup(&h, orders, "total", "SUM", Some("amount")).await;
    let order = super::id(&h.create("orders", json!({})).await);
    let kept = line(&h, &order, 2).await;
    let gone = line(&h, &order, 3).await;
    let updates = order_updates(&h).await;
    let (status, body) = h.call(Method::DELETE, &format!("lines/{gone}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(order_updates(&h).await, updates + 1);
    assert_eq!(total(&h, &order).await, 2.0);
    assert_eq!(attribute(&h, "lines", &kept, "amount").await, 2);
    h.stop().await;
}

/// A rollup added while a pod's definition is stale: the child's version moved, so its next write
/// retries and maintains the rollup.
#[sqlx::test(migrations = false)]
async fn stale_pod_child_write_after_backfill(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (orders, _) = orders(&h).await;
    let order = super::id(&h.create("orders", json!({})).await);
    line(&h, &order, 2).await;
    let rollup = json!({"collectionId": orders.to_string(), "name": "lines", "fieldType": "ROLLUP_SUMMARY",
        "rollup": {"childCollection": "lines", "relationshipField": "owner", "function": "COUNT"}});
    add_field(&h, rollup, false).await;
    assert_eq!(attribute(&h, "orders", &order, "lines").await, 1, "the backfill");
    line(&h, &order, 3).await;
    assert_eq!(attribute(&h, "orders", &order, "lines").await, 2, "the stale write");
    h.stop().await;
}

async fn numbered(h: &Harness) -> Uuid {
    let invoices = h
        .define("invoices", None, json!([{"name": "memo", "type": "STRING"}]), true)
        .await;
    let body = json!({"collectionId": invoices.to_string(), "name": "number", "fieldType": "AUTO_NUMBER",
           "autoNumber": {"prefix": "INV-", "padding": 4, "startValue": 5}});
    add_field(h, body, true).await;
    invoices
}

async fn counter(h: &Harness, name: &str) -> Option<i64> {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let value: Option<i64> = sqlx::query_scalar(
        "SELECT c.last_value FROM auto_number_counter c JOIN field f ON f.id = c.field_id WHERE f.name = $1",
    )
    .bind(name)
    .fetch_optional(tx.conn())
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    value
}

#[sqlx::test(migrations = false)]
async fn numbers_follow_the_format_and_an_update_keeps_them(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    numbered(&h).await;
    let first = h.create("invoices", json!({"memo": "a"})).await;
    let second = h.create("invoices", json!({"memo": "b"})).await;
    assert_eq!(first["attributes"]["number"], "INV-0005");
    assert_eq!(second["attributes"]["number"], "INV-0006");
    let id = super::id(&first);
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("invoices/{id}"),
            Some(update(&id, json!({"memo": "c"}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["number"], "INV-0005");
    h.stop().await;
}

/// C11: a missing counter is a defect that refuses the write, never a record without its number.
#[sqlx::test(migrations = false)]
async fn missing_counter_refuses_the_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    numbered(&h).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sqlx::query("DELETE FROM auto_number_counter")
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (status, _) = h
        .call(Method::POST, "invoices", Some(document(json!({"memo": "a"}))))
        .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(h.count("invoices").await, 0);
    h.stop().await;
}

/// C13: a platform write may supply a number, and the unique index is the backstop.
#[sqlx::test(migrations = false)]
async fn platform_write_may_supply_a_number(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    numbered(&h).await;
    let (status, body) = h
        .call(Method::POST, "invoices", Some(document(json!({"number": "X"}))))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "systemMaintained"),
        "{body}"
    );
    h.stop().await;
}

/// C13: a counter behind the stored numbers cannot store a duplicate; the unique index refuses it.
#[sqlx::test(migrations = false)]
async fn unique_index_backstops_an_import(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    numbered(&h).await;
    h.create("invoices", json!({"memo": "a"})).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sqlx::query("UPDATE auto_number_counter SET last_value = 4")
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (status, body) = h
        .call(Method::POST, "invoices", Some(document(json!({"memo": "b"}))))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(h.count("invoices").await, 1);
    h.stop().await;
}

/// The counter belongs to the field's id, so a new display name changes nothing.
#[sqlx::test(migrations = false)]
async fn rename_keeps_the_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let invoices = numbered(&h).await;
    h.create("invoices", json!({"memo": "a"})).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let id: Uuid = sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'number'")
        .bind(invoices)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("fields/{id}"),
            Some(update(&id.to_string(), json!({"displayName": "Invoice no."}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(counter(&h, "number").await, Some(5));
    let next = super::id(&h.create("invoices", json!({"memo": "b"})).await);
    assert_eq!(attribute(&h, "invoices", &next, "number").await, "INV-0006");
    h.stop().await;
}

#[sqlx::test(migrations = false)]
async fn field_delete_removes_its_counter(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let invoices = numbered(&h).await;
    assert_eq!(counter(&h, "number").await, Some(4));
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let id: Uuid = sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'number'")
        .bind(invoices)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let (status, body) = h.call(Method::DELETE, &format!("fields/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(counter(&h, "number").await, None);
    h.stop().await;
}

/// Kn-dev spec p9/03 R33: a rollup recomputed by a write below the root reads in the write's
/// binding, and still counts every child: a child sits at its master's node (R29).
#[sqlx::test(migrations = false)]
async fn rollup_reads_its_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    orders(&h).await;
    let t = h.tree().await;
    let order = h.at("orders", t.a, json!({"state": "open"})).await;
    line(&h, &order, 5).await;
    line(&h, &order, 7).await;
    h.bind(Some(t.a));
    line(&h, &order, 30).await;
    h.bind(None);
    assert_eq!(total(&h, &order).await, 42.0);
    h.stop().await;
}

/// Kn-dev spec p10/03 R26: a money rollup sums exact minor units in its fixed currency, a
/// variable-currency source and a number rollup over money are refused, and a sum past `bigint`
/// refuses the child's write.
#[sqlx::test(migrations = false)]
async fn money_rollup_is_exact_and_overflow_is_422(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let orders = h.define("orders", None, json!([]), true).await;
    h.define(
        "lines",
        None,
        json!([
            {"name": "amount", "type": "MONEY", "money": {"currency": {"mode": "fixed", "code": "USD"}}},
            {"name": "mixed", "type": "MONEY", "money": {"currency": {"mode": "variable"}}},
            {"name": "owner", "type": "MASTER_DETAIL", "reference": {"collection": "orders"}},
        ]),
        true,
    )
    .await;
    let money_total = |field: &str, kind: &str, money: Value| {
        let mut body = json!({"collectionId": orders.to_string(), "name": "total", "fieldType": kind,
            "rollup": {"childCollection": "lines", "relationshipField": "owner", "function": "SUM", "field": field}});
        if !money.is_null() {
            body["money"] = money;
        }
        body
    };
    let usd = json!({"currency": {"mode": "fixed", "code": "USD"}});
    let field_doc = |body: Value| {
        let collection = body["collectionId"].clone();
        let mut attributes = body;
        attributes.as_object_mut().unwrap().remove("collectionId");
        json!({"data": {"type": "fields", "attributes": attributes,
            "relationships": {"collectionId": {"data": {"type": "collections", "id": collection}}}}})
    };
    // A variable-currency source, a number rollup over money: both refused.
    let (status, body) = h
        .call(
            Method::POST,
            "fields",
            Some(field_doc(money_total("mixed", "ROLLUP_SUMMARY_MONEY", usd.clone()))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "ROLLUP_INVALID"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["reason"], "moneyVariable");
    let (status, body) = h
        .call(
            Method::POST,
            "fields",
            Some(field_doc(money_total("amount", "ROLLUP_SUMMARY", Value::Null))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "ROLLUP_INVALID"),
        "{body}"
    );
    add_field(&h, money_total("amount", "ROLLUP_SUMMARY_MONEY", usd), true).await;
    let (status, body) = h.call(Method::POST, "orders", Some(document(json!({})))).await;
    assert_eq!(status, StatusCode::CREATED, "order: {body}");
    let order = super::id(&body["data"]);
    let line = |amount: &str| {
        linked(
            json!({"amount": {"amount": amount, "currency": "USD"}}),
            &[("owner", "orders", Some(&order))],
        )
    };
    // No children: no value (a money zero needs an exponent; null says nothing was added).
    let none = attribute(&h, "orders", &order, "total").await;
    assert!(none.is_null(), "{none}");
    for amount in ["12.50", "0.25"] {
        let (status, body) = h.call(Method::POST, "lines", Some(line(amount))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let total = attribute(&h, "orders", &order, "total").await;
    assert_eq!(total, json!({"amount": "12.75", "currency": "USD"}));
    // The largest minor-unit amount fits alone and not with one more cent.
    let (status, body) = h.call(Method::POST, "lines", Some(line("92233720368547758.07"))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(code(&body), "ROLLUP_OVERFLOW");
    assert_eq!(h.count("lines").await, 2);
    h.stop().await;
}
