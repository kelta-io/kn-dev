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
        json!({"configType": "collections", "content": {"name": "orders", "displayName": "Orders", "idPrefix": crate::testing::test_prefix("orders")}}),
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

    pub(super) async fn items_applied(&self, tenant: &T, attributes: Value) -> Value {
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

/// Kn-dev spec p9/03 R14 through an apply: `treeReads` is filled, so an apply that leaves it out
/// converges, and one that makes the collection `tenant` clears it and then plans nothing.
#[sqlx::test(migrations = false)]
async fn tree_settings_apply_and_converge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.items_applied(&h.a, json!({"items": orders()})).await;
    let tenant = || {
        let mut items = orders();
        items[0]["content"]["treeScope"] = json!("tenant");
        json!({"items": items})
    };
    h.items_applied(&h.a, tenant()).await;
    let (status, again) = h.plan_items(&h.a, tenant()).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert!(steps(&again).is_empty(), "{again}");
    let (status, read) = h
        .get(
            &format!("/{}/api/collection-definitions/orders", h.a.slug),
            &h.a,
            h.a.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["data"]["attributes"]["treeScope"], "tenant", "{read}");
    assert_eq!(read["data"]["attributes"]["treeReads"], Value::Null, "{read}");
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

/// What a user with setup grants but not `MANAGE_USERS` holds (kn-dev spec p5/15 C8): it reads
/// `auth-methods` (`VIEW_SETUP`) and may not write them.
const NO_USERS: [&str; 3] = ["API_ACCESS", "VIEW_SETUP", "CUSTOMIZE_APPLICATION"];

impl Harness {
    pub(super) async fn plan_as(&self, tenant: &T, user: Uuid, attributes: Value) -> (StatusCode, Value) {
        let body = document("config-plans", attributes);
        self.call(Method::POST, &plans(tenant), tenant, Some(user), Some(body))
            .await
    }

    pub(super) async fn apply_as(
        &self,
        tenant: &T,
        user: Uuid,
        mut attributes: Value,
        plan: &Value,
    ) -> (StatusCode, Value) {
        attributes["planDigest"] = plan["data"]["attributes"]["digest"].clone();
        attributes["touchesAdministrators"] = plan["data"]["attributes"]["touchesAdministrators"].clone();
        let body = document("config-applies", attributes);
        self.call(Method::POST, &applies(tenant), tenant, Some(user), Some(body))
            .await
    }

    /// The `password` sign-in method's item form with a new label.
    async fn relabelled_password(&self, tenant: &T) -> Value {
        let path = format!(
            "/{}/api/admin/config/types/auth-methods/items?filter[key]=password",
            tenant.slug
        );
        let (status, rows) = self.get(&path, tenant, tenant.admin).await;
        assert_eq!(status, StatusCode::OK, "{rows}");
        let mut content = rows["data"][0]["attributes"]["content"].clone();
        assert!(content.is_object(), "{rows}");
        content["label"] = json!("Password (relabelled)");
        json!({"configType": "auth-methods", "content": content})
    }
}

/// Kn-dev spec p5/15 C8: a step the caller's grants do not write is `unwritable` with reason
/// `permission`, and the apply's `ITEM_NOT_WRITABLE` lists it with the same reason.
#[sqlx::test(migrations = false)]
async fn item_not_writable_meta_has_reasons(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let lesser = h.on_profile(&h.a, "No users", &NO_USERS).await;
    let request = json!({"items": [orders()[0].clone(), h.relabelled_password(&h.a).await]});
    let (status, plan) = h.plan_as(&h.a, lesser, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let expected = json!([{"type": "auth-methods", "key": "password", "reason": "permission"}]);
    assert_eq!(plan["data"]["attributes"]["unwritable"], expected, "{plan}");
    let (status, refused) = h.apply_as(&h.a, lesser, request, &plan).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "ITEM_NOT_WRITABLE", "{refused}");
    assert_eq!(refused["errors"][0]["meta"]["items"], expected, "{refused}");
}

/// Kn-dev spec p5/15 C8: writability is checked before destructive consent: a destructive plan
/// with an unwritable step is `422 ITEM_NOT_WRITABLE`, not `409 DESTRUCTIVE_NOT_ALLOWED`.
#[sqlx::test(migrations = false)]
async fn writability_before_consent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let lists = json!([{"configType": "global-picklists", "content": {"name": "levels", "values": [{"value": "a"}]}}]);
    h.items_applied(&h.a, json!({"items": lists})).await;
    let lesser = h.on_profile(&h.a, "No users", &NO_USERS).await;
    let request = json!({"items": [h.relabelled_password(&h.a).await],
        "deletes": [{"type": "global-picklists", "key": "levels"}]});
    let (status, plan) = h.plan_as(&h.a, lesser, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["destructive"], json!(true), "{plan}");
    let (status, refused) = h.apply_as(&h.a, lesser, request, &plan).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "ITEM_NOT_WRITABLE", "{refused}");
}

/// Kn-dev spec p8/13 Q2: a plan that sets a field's condition counts the stored records that
/// break it, and a plan with no condition change says nothing; nothing is changed or backfilled.
#[sqlx::test(migrations = false)]
async fn plan_reports_condition_violations(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let field = |name: &str, kind: &str, extra: Value| {
        let mut content = json!({"collectionId": "orders", "name": name, "fieldType": kind});
        content
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"configType": "fields", "content": content})
    };
    let mut items = orders();
    items.push(field("size", "DOUBLE", json!({})));
    items.push(field("note", "STRING", json!({})));
    h.items_applied(&h.a, json!({"items": items})).await;
    for (title, size, note) in [("a", 1, Some("kept")), ("b", 5, None), ("c", 1, None)] {
        let mut attributes = json!({"title": title, "size": size});
        if let Some(note) = note {
            attributes["note"] = json!(note);
        }
        let (status, body) = h.post(&h.a, h.a.admin, "orders", attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let violations = |plan: &Value| plan["meta"]["conditionViolations"].clone();

    // `a` holds a note where it does not apply.
    let conditional = json!({"items": [field("note", "STRING", json!({"applicableWhen": "size > 2"}))]});
    let (status, plan) = h.plan_items(&h.a, conditional).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(
        violations(&plan),
        json!([{"type": "fields", "key": "orders.note", "count": 1, "complete": true}]),
        "{plan}"
    );

    // Required as well: `b` applies and is blank.
    let required = json!({"items": [field("note", "STRING", json!({"applicableWhen": "size > 2", "required": true}))]});
    let (status, plan) = h.plan_items(&h.a, required).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(violations(&plan)[0]["count"], 2, "{plan}");

    // A plan that changes no condition carries no count.
    let (status, plan) = h
        .plan_items(
            &h.a,
            json!({"items": [field("note", "STRING", json!({"displayName": "Note"}))]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert!(plan["meta"]["conditionViolations"].is_null(), "{plan}");
}

/// Kn-dev spec p2/27 §3 and p2/08: a rollup's child collection, relationship field and aggregated
/// field are graph edges. A plan creates them before the rollup, though `orders.total` sorts
/// before `rows.*`, so one apply creates them all; deleting any of them is then `409 IN_USE`
/// naming the rollup at the member that holds the reference, both in a plan and through the
/// record route (guard G2, the first delete guard of each type).
#[sqlx::test(migrations = false)]
async fn a_rollup_follows_its_sources_and_holds_them(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut items = orders();
    items.push(
        json!({"configType": "fields", "content": {"collectionId": "orders", "name": "total",
        "fieldType": "ROLLUP_SUMMARY", "rollup": {"childCollection": "rows", "relationshipField": "order",
        "function": "SUM", "field": "lineAmount"}}}),
    );
    items.push(json!({"configType": "collections", "content": {"name": "rows", "displayName": "Rows"}}));
    items.push(
        json!({"configType": "fields", "content": {"collectionId": "rows", "name": "order",
        "fieldType": "MASTER_DETAIL", "referenceCollectionId": "orders"}}),
    );
    items.push(json!({"configType": "fields", "content": {"collectionId": "rows", "name": "lineAmount", "fieldType": "INTEGER"}}));
    let plan = h.items_applied(&h.a, json!({"items": items})).await;
    let order: Vec<String> = steps(&plan)
        .iter()
        .map(|s| format!("{} {}", s["type"].as_str().unwrap(), s["key"].as_str().unwrap()))
        .collect();
    let at = |name: &str| {
        order
            .iter()
            .position(|o| o == name)
            .unwrap_or_else(|| panic!("{name}: {order:?}"))
    };
    for source in ["collections rows", "fields rows.order", "fields rows.lineAmount"] {
        assert!(at(source) < at("fields orders.total"), "{source} first: {order:?}");
    }

    // The plan's refusal names the item and its dependants; the route's (G2) adds each path.
    let dependant = |refused: &Value, expected: Value| {
        assert_eq!(refused["errors"][0]["code"], "IN_USE", "{refused}");
        let dependants = refused["errors"][0]["meta"]["dependants"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(dependants.contains(&expected), "{refused}");
    };
    for (kind, key) in [
        ("collections", "rows"),
        ("fields", "rows.order"),
        ("fields", "rows.lineAmount"),
    ] {
        let (status, refused) = h
            .plan_items(&h.a, json!({"deletes": [{"type": kind, "key": key}]}))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{kind} {key}: {refused}");
        assert_eq!(
            refused["errors"][0]["meta"]["item"],
            json!({"type": kind, "key": key}),
            "{refused}"
        );
        dependant(&refused, json!({"type": "fields", "key": "orders.total"}));
    }

    let (status, fields) = h
        .get(
            &format!("/{}/api/fields?filter[name][eq]=lineAmount", h.a.slug),
            &h.a,
            h.a.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{fields}");
    let amount = fields["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, refused) = h
        .call(
            Method::DELETE,
            &format!("/{}/api/fields/{amount}", h.a.slug),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    dependant(
        &refused,
        json!({"type": "fields", "key": "orders.total", "path": "/rollup/field"}),
    );
}
