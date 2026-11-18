//! The items form of `POST /api/admin/config/plans` and `…/applies` (kn-dev spec p5/20 C1–C4)
//! through the real Core router and a real PostgreSQL.
use core_model::canonical::to_canonical_pretty;

use super::*;

fn plans(tenant: &T) -> String {
    format!("/{}/api/admin/config/plans", tenant.slug)
}

fn applies(tenant: &T) -> String {
    format!("/{}/api/admin/config/applies", tenant.slug)
}

fn document(kind: &str, attributes: Value) -> Value {
    json!({"data": {"type": kind, "attributes": attributes}})
}

fn orders() -> Vec<Value> {
    vec![
        json!({"configType": "collections", "content": {"name": "orders", "displayName": "Orders"}}),
        json!({"configType": "fields", "content": {"collectionId": "orders", "name": "title", "fieldType": "STRING"}}),
    ]
}

impl Harness {
    async fn plan_items(&self, tenant: &T, attributes: Value) -> (StatusCode, Value) {
        self.call(
            Method::POST,
            &plans(tenant),
            tenant,
            Some(tenant.admin),
            Some(document("config-plans", attributes)),
        )
        .await
    }

    async fn apply_items(&self, tenant: &T, mut attributes: Value, plan: &Value) -> (StatusCode, Value) {
        let plan = &plan["data"]["attributes"];
        attributes["planDigest"] = plan["digest"].clone();
        attributes["touchesAdministrators"] = plan["touchesAdministrators"].clone();
        self.call(
            Method::POST,
            &applies(tenant),
            tenant,
            Some(tenant.admin),
            Some(document("config-applies", attributes)),
        )
        .await
    }

    async fn items_applied(&self, tenant: &T, attributes: Value) -> Value {
        let (status, plan) = self.plan_items(tenant, attributes.clone()).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        let (status, applied) = self.apply_items(tenant, attributes, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{applied}");
        plan
    }
}

fn steps(plan: &Value) -> Vec<Value> {
    plan["data"]["attributes"]["steps"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// C2: one tree sent as items and as the same authored files plans one digest.
#[sqlx::test(migrations = false)]
async fn items_tree_digest_equals_files_tree_digest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, by_items) = h.plan_items(&h.a, json!({"items": orders()})).await;
    assert_eq!(status, StatusCode::OK, "{by_items}");
    let files: Vec<Value> = orders()
        .iter()
        .map(|entry| {
            let content = &entry["content"];
            let kind = entry["configType"].as_str().unwrap();
            let key = if kind == "fields" { "orders.title" } else { "orders" };
            json!({"path": core_config_tree::path::item(kind, key).unwrap(), "content": to_canonical_pretty(content)})
        })
        .collect();
    let (status, by_files) = h.plan_items(&h.a, json!({"files": files, "mode": "merge"})).await;
    assert_eq!(status, StatusCode::OK, "{by_files}");
    let attributes = |plan: &Value| plan["data"]["attributes"].clone();
    assert_eq!(attributes(&by_items)["treeDigest"], attributes(&by_files)["treeDigest"]);
    assert_eq!(attributes(&by_items)["digest"], attributes(&by_files)["digest"]);
    assert_eq!(steps(&by_items).len(), 2, "{by_items}");
}

/// C2, C4: an items apply creates, is logged as a merge, and the same request then plans nothing.
#[sqlx::test(migrations = false)]
async fn an_items_apply_creates_then_plans_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let plan = h.items_applied(&h.a, json!({"items": orders()})).await;
    let (status, again) = h.plan_items(&h.a, json!({"items": orders()})).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert!(steps(&again).is_empty(), "{again}");
    let (status, log) = h.get(&applies(&h.a), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{log}");
    let first = &log["data"][0]["attributes"];
    assert_eq!(first["mode"], "merge", "{log}");
    assert_eq!(first["planDigest"], plan["data"]["attributes"]["digest"], "{log}");
}

/// C3: a merge delete lists its cascade, is destructive and needs `allowDestructive`.
#[sqlx::test(migrations = false)]
async fn merge_delete_lists_cascade(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.items_applied(&h.a, json!({"items": orders()})).await;
    let request = json!({"deletes": [{"type": "collections", "key": "orders"}]});
    let (status, plan) = h.plan_items(&h.a, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let step = steps(&plan)
        .into_iter()
        .find(|s| s["key"] == "orders")
        .unwrap_or_else(|| panic!("{plan}"));
    assert_eq!(step["action"], "delete", "{plan}");
    assert_eq!(step["destructive"], true, "{plan}");
    assert!(step["cascade"].to_string().contains("orders.title"), "{plan}");
    let (status, refused) = h.apply_items(&h.a, request.clone(), &plan).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let mut consented = request.clone();
    consented["allowDestructive"] = json!(true);
    let (status, applied) = h.apply_items(&h.a, consented, &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
}

/// C3: a delete the request's other items still restrict is `409 IN_USE`.
#[sqlx::test(migrations = false)]
async fn delete_restricted_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut items = orders();
    items.insert(
        0,
        json!({"configType": "global-picklists", "content": {"name": "levels", "values": [{"value": "low"}]}}),
    );
    items.push(
        json!({"configType": "fields", "content": {"collectionId": "orders", "name": "level",
        "fieldType": "PICKLIST", "picklist": {"global": "levels"}}}),
    );
    h.items_applied(&h.a, json!({"items": items})).await;
    let (status, refused) = h
        .plan_items(
            &h.a,
            json!({"deletes": [{"type": "global-picklists", "key": "levels"}]}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "IN_USE", "{refused}");
    assert!(refused.to_string().contains("orders.level"), "{refused}");
}

/// C3: a package row is reset, not deleted.
#[sqlx::test(migrations = false)]
async fn delete_package_row_not_writable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = format!(
        "/{}/api/admin/config/types/profiles/items?filter[provenance]=core&page[size]=1",
        h.a.slug
    );
    let (status, rows) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    let key = rows["data"][0]["attributes"]["key"].clone();
    assert!(key.is_string(), "{rows}");
    let (status, refused) = h
        .plan_items(&h.a, json!({"deletes": [{"type": "profiles", "key": key}]}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "ITEM_NOT_WRITABLE", "{refused}");
    assert_eq!(
        refused["errors"][0]["source"]["pointer"], "/data/attributes/deletes/0",
        "{refused}"
    );
}

/// C3: the deletes are in the digest: an apply whose deletes differ from its plan's is stale.
#[sqlx::test(migrations = false)]
async fn deletes_are_in_the_digest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let lists = json!([
        {"configType": "global-picklists", "content": {"name": "one", "values": [{"value": "a"}]}},
        {"configType": "global-picklists", "content": {"name": "two", "values": [{"value": "a"}]}},
    ]);
    h.items_applied(&h.a, json!({"items": lists})).await;
    let one = json!({"deletes": [{"type": "global-picklists", "key": "one"}], "allowDestructive": true});
    let (status, plan) = h.plan_items(&h.a, json!({"deletes": one["deletes"]})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let both = json!({"deletes": [{"type": "global-picklists", "key": "one"}, {"type": "global-picklists", "key": "two"}],
        "allowDestructive": true});
    let (status, stale) = h.apply_items(&h.a, both, &plan).await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["errors"][0]["code"], "PLAN_STALE", "{stale}");
}
