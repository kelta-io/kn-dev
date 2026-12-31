//! A config plan runs the save checks of `ui-views`, `fields` and `validation-rules` against its end state (kn-dev spec
//! p8/17 R9-R13), through the real Core router and a real PostgreSQL.
use core_model::canonical::to_canonical_pretty;

use super::*;

fn plans(tenant: &T) -> String {
    format!("/{}/api/admin/config/plans", tenant.slug)
}

fn items(entries: Vec<Value>) -> Value {
    json!({"data": {"type": "config-plans", "attributes": {"items": entries}}})
}

fn collection() -> Value {
    json!({"configType": "collections", "content": {"name": "orders", "displayName": "Orders", "idPrefix": crate::testing::test_prefix("orders")}})
}

fn field(name: &str, kind: &str, extra: Value) -> Value {
    let mut content = json!({"collectionId": "orders", "name": name, "fieldType": kind});
    content
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    json!({"configType": "fields", "content": content})
}

/// A page over `orders` that lists `select`, its title bound to the first row's last field.
fn view(name: &str, select: &[&str]) -> Value {
    let shown = select.last().copied().unwrap_or("title");
    json!({"configType": "ui-views", "content": {
        "name": name, "displayName": "Orders", "area": "app", "published": true,
        "definition": {"schemaVersion": 1, "state": {}, "actions": {},
            "sources": {"rows": {"kind": "query", "collection": "orders", "select": select, "pageSize": 10}},
            "nodes": [{"kind": "component", "id": "title", "type": "kn.page-header", "componentVersion": "1.0.0",
                "props": {"title": {"$source": "rows", "path": ["data", 0, "attributes", shown]}},
                "slots": {}, "events": {}}]}}})
}

impl Harness {
    async fn plan_of(&self, body: Value) -> (StatusCode, Value) {
        self.call(Method::POST, &plans(&self.a), &self.a, Some(self.a.admin), Some(body))
            .await
    }
}

fn codes(body: &Value) -> Vec<String> {
    body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["code"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// R10: a view over a collection and field the same plan creates passes, and a formula over a
/// field the same plan adds compiles.
#[sqlx::test(migrations = false)]
async fn a_view_over_a_collection_the_same_plan_creates_passes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let body = items(vec![
        collection(),
        field("title", "STRING", json!({})),
        field("amount", "DOUBLE", json!({})),
        field(
            "total",
            "FORMULA",
            json!({"formula": {"expression": "amount * 2", "returnType": "NUMBER"}}),
        ),
        view("orders.board", &["total", "title"]),
    ]);
    let (status, plan) = h.plan_of(body).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
}

/// R9, R12: an invalid view and an invalid field refuse the plan with the apply's codes, each at
/// its item's pointer and naming the item, all at once.
#[sqlx::test(migrations = false)]
async fn invalid_items_refuse_the_plan_with_the_apply_codes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut bad = view("orders.board", &["title"]);
    bad["content"]["definition"]["nodes"][0]["props"]["title"] = json!(5);
    let body = items(vec![
        collection(),
        field("title", "STRING", json!({})),
        field(
            "total",
            "FORMULA",
            json!({"formula": {"expression": "(title", "returnType": "NUMBER"}}),
        ),
        bad,
    ]);
    let (status, refused) = h.plan_of(body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let errors = refused["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2, "{refused}");
    let view_error = errors
        .iter()
        .find(|error| error["meta"]["item"] == json!({"type": "ui-views", "key": "orders.board"}))
        .unwrap_or_else(|| panic!("no view problem: {refused}"));
    assert_eq!(view_error["code"], "VIEW_INVALID", "{refused}");
    assert_eq!(view_error["meta"]["diagnostic"], "VIEW_PROP_INVALID", "{refused}");
    assert_eq!(
        view_error["source"]["pointer"], "/data/attributes/items/3/content/definition/nodes/0/props/title",
        "{refused}"
    );
    let field_error = errors
        .iter()
        .find(|error| error["meta"]["item"] == json!({"type": "fields", "key": "orders.total"}))
        .unwrap_or_else(|| panic!("no field problem: {refused}"));
    assert!(
        field_error["source"]["pointer"]
            .as_str()
            .unwrap()
            .starts_with("/data/attributes/items/2/content/"),
        "{refused}"
    );
    assert!(errors.iter().all(|error| error["status"] == "422"), "{refused}");
}

/// R10: a view that reads a field the same plan deletes is refused.
#[sqlx::test(migrations = false)]
async fn a_view_over_a_field_the_same_plan_deletes_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let setup = items(vec![
        collection(),
        field("title", "STRING", json!({})),
        field("note", "STRING", json!({})),
    ]);
    let (status, plan) = h.plan_of(setup.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let mut apply = setup;
    apply["data"]["type"] = json!("config-applies");
    apply["data"]["attributes"]["planDigest"] = plan["data"]["attributes"]["digest"].clone();
    apply["data"]["attributes"]["touchesAdministrators"] = plan["data"]["attributes"]["touchesAdministrators"].clone();
    let path = format!("/{}/api/admin/config/applies", h.a.slug);
    let (status, applied) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(apply)).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");

    let mut body = items(vec![view("orders.board", &["title", "note"])]);
    body["data"]["attributes"]["deletes"] = json!([{"type": "fields", "key": "orders.note"}]);
    let (status, refused) = h.plan_of(body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(codes(&refused).iter().any(|code| code == "VIEW_INVALID"), "{refused}");
    let (status, plan) = h.plan_of(items(vec![view("orders.board", &["title", "note"])])).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
}

/// A metric that sums `measured` of `orders` over its `placedOn`.
fn metric(measured: &str) -> Value {
    json!({"configType": "metrics", "content": {
        "name": "order-value", "displayName": "Order value", "collection": "orders",
        "measure": {"kind": "sum", "field": measured}, "timeField": "placedOn",
        "dimensions": [{"field": "stage"}]}})
}

impl Harness {
    /// Plans `body` (`config-plans`), then applies it as planned.
    async fn plan_and_apply(&self, body: Value) {
        let (status, plan) = self.plan_of(body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        let mut apply = body;
        apply["data"]["type"] = json!("config-applies");
        let attributes = &plan["data"]["attributes"];
        apply["data"]["attributes"]["planDigest"] = attributes["digest"].clone();
        apply["data"]["attributes"]["touchesAdministrators"] = attributes["touchesAdministrators"].clone();
        let path = format!("/{}/api/admin/config/applies", self.a.slug);
        let (status, applied) = self
            .call(Method::POST, &path, &self.a, Some(self.a.admin), Some(apply))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{applied}");
    }

    /// The code of each error a plan of `body` is refused with, and its pointer.
    async fn refusals(&self, body: Value) -> Vec<(String, String)> {
        let (status, refused) = self.plan_of(body).await;
        assert!(status.is_client_error(), "{refused}");
        let pointer = |error: &Value| error["source"]["pointer"].as_str().unwrap_or_default().to_owned();
        let errors = refused["errors"].as_array().unwrap();
        codes(&refused).into_iter().zip(errors.iter().map(pointer)).collect()
    }
}

/// R10, spec p8/09 R5: a metric over a collection and fields the same plan creates plans and
/// applies in one go, whatever the items' order; so does one over a field a later plan adds.
#[sqlx::test(migrations = false)]
async fn a_metric_over_what_the_same_plan_creates_plans_and_applies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let new = vec![
        metric("amount"),
        field("amount", "DOUBLE", json!({})),
        field("stage", "STRING", json!({})),
        field("placedOn", "DATE", json!({})),
        collection(),
    ];
    h.plan_and_apply(items(new)).await;
    h.plan_and_apply(items(vec![metric("net"), field("net", "DOUBLE", json!({}))]))
        .await;
}

/// R10, spec p8/09 R5: the end state is what a metric is judged by: a field the plan adds with a
/// type the measure cannot take is `METRIC_INVALID`, and one it does not add, or removes, is the
/// plan's own unresolved reference.
#[sqlx::test(migrations = false)]
async fn a_metric_is_refused_by_the_plans_end_state(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let with = |more: Vec<Value>| {
        let base = vec![
            collection(),
            field("stage", "STRING", json!({})),
            field("placedOn", "DATE", json!({})),
        ];
        items(base.into_iter().chain(more).collect())
    };
    let invalid = |pointer: &str| vec![("METRIC_INVALID".to_owned(), pointer.to_owned())];
    let unresolved = vec![("REFERENCE_UNRESOLVED".to_owned(), String::new())];
    assert_eq!(
        h.refusals(with(vec![metric("amount"), field("amount", "STRING", json!({}))]))
            .await,
        invalid("/data/attributes/items/3/content/measure/field")
    );
    assert_eq!(h.refusals(with(vec![metric("amount")])).await, unresolved);

    h.plan_and_apply(with(vec![field("amount", "DOUBLE", json!({}))])).await;
    let (status, plan) = h.plan_of(items(vec![metric("amount")])).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let mut removes = items(vec![metric("amount")]);
    removes["data"]["attributes"]["deletes"] = json!([{"type": "fields", "key": "orders.amount"}]);
    assert_eq!(h.refusals(removes).await, unresolved);
}

/// Spec p8/09 R5: a direct write of a metric answers the same `422 METRIC_INVALID`, one error object
/// per problem at its member, each with the answer's status.
#[sqlx::test(migrations = false)]
async fn a_direct_metric_write_is_refused_with_422(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.plan_and_apply(items(vec![
        collection(),
        field("stage", "STRING", json!({})),
        field("placedOn", "DATE", json!({})),
    ]))
    .await;
    let mut attributes = metric("stage")["content"].clone();
    attributes["defaultRange"] = json!("fortnight");
    let body = json!({"data": {"type": "metrics", "attributes": attributes}});
    let path = format!("/{}/api/metrics", h.a.slug);
    let (status, refused) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let found: Vec<_> = refused["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| (&error["status"], &error["code"], &error["source"]["pointer"]))
        .collect();
    let (status, code) = (json!("422"), json!("METRIC_INVALID"));
    let (measure, range) = (
        json!("/data/attributes/measure/field"),
        json!("/data/attributes/defaultRange"),
    );
    assert_eq!(
        found,
        [(&status, &code, &measure), (&status, &code, &range)],
        "{refused}"
    );
}

/// R12: in the files form a problem points at `files` and names its item.
#[sqlx::test(migrations = false)]
async fn files_form_points_at_files_and_names_the_item(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut bad = view("orders.board", &["title"]);
    bad["content"]["definition"]["nodes"][0]["props"]["title"] = json!(5);
    let files: Vec<Value> = [
        (collection(), "orders"),
        (field("title", "STRING", json!({})), "orders.title"),
        (bad, "orders.board"),
    ]
    .iter()
    .map(|(entry, key)| {
        let kind = entry["configType"].as_str().unwrap();
        json!({"path": core_config_tree::path::item(kind, key).unwrap(),
               "content": to_canonical_pretty(&entry["content"])})
    })
    .collect();
    let body = json!({"data": {"type": "config-plans", "attributes": {"files": files, "mode": "merge"}}});
    let (status, refused) = h.plan_of(body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let error = &refused["errors"][0];
    assert_eq!(error["code"], "VIEW_INVALID", "{refused}");
    assert_eq!(error["source"]["pointer"], "/data/attributes/files", "{refused}");
    assert!(
        error["detail"]
            .as_str()
            .unwrap()
            .starts_with("ui-views 'orders.board' /definition/nodes/0/props/title: "),
        "{refused}"
    );
}

/// Kn-dev spec p2/42 C4 at plan: a new collection and its hierarchical self lookup in one plan
/// pass the plan and the apply. The plan judges the row as the apply derives it: a new field's
/// `relationshipType` comes from its type, not from the item.
#[sqlx::test(migrations = false)]
async fn a_hierarchical_self_lookup_on_a_new_collection_plans_and_applies(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let body = items(vec![
        collection(),
        field("title", "STRING", json!({})),
        field(
            "parentOrder",
            "LOOKUP",
            json!({"referenceCollectionId": "orders", "hierarchical": true, "inverseName": "childOrders"}),
        ),
    ]);
    let (status, plan) = h.plan_of(body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let mut apply = body;
    apply["data"]["type"] = json!("config-applies");
    apply["data"]["attributes"]["planDigest"] = plan["data"]["attributes"]["digest"].clone();
    apply["data"]["attributes"]["touchesAdministrators"] = plan["data"]["attributes"]["touchesAdministrators"].clone();
    let path = format!("/{}/api/admin/config/applies", h.a.slug);
    let (status, applied) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(apply)).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
}

/// Kn-dev spec p2/42 C4 at plan: `hierarchical` on a LOOKUP of another collection, or on a
/// MASTER_DETAIL of its own, is refused in the same plan that creates them.
#[sqlx::test(migrations = false)]
async fn hierarchical_off_a_self_lookup_is_refused_at_plan(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let other = json!({"configType": "collections", "content": {"name": "regions", "displayName": "Regions"}});
    for (kind, target) in [("LOOKUP", "regions"), ("MASTER_DETAIL", "orders")] {
        let body = items(vec![
            collection(),
            other.clone(),
            field(
                "up",
                kind,
                json!({"referenceCollectionId": target, "hierarchical": true}),
            ),
        ]);
        let (status, refused) = h.plan_of(body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{kind}: {refused}");
        assert!(
            refused["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|error| error["source"]["pointer"]
                    .as_str()
                    .is_some_and(|pointer| pointer.ends_with("/content/hierarchical"))),
            "{kind}: {refused}"
        );
    }
}

/// K1, R15: the checks read in the plan's read-only snapshot and take no row lock: a plan of a
/// changed view and field answers while another transaction holds the stored rows for update, as
/// a concurrent apply would.
#[sqlx::test(migrations = false)]
async fn plan_checks_hold_no_write_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let setup = items(vec![
        collection(),
        field("title", "STRING", json!({})),
        view("orders.board", &["title"]),
    ]);
    let (status, plan) = h.plan_of(setup.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let mut apply = setup;
    apply["data"]["type"] = json!("config-applies");
    apply["data"]["attributes"]["planDigest"] = plan["data"]["attributes"]["digest"].clone();
    apply["data"]["attributes"]["touchesAdministrators"] = plan["data"]["attributes"]["touchesAdministrators"].clone();
    let path = format!("/{}/api/admin/config/applies", h.a.slug);
    let (status, applied) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(apply)).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");

    let mut holder =
        h.db.begin_tenant(&h.scope(&h.a).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    for lock in [
        "SELECT id FROM ui_view WHERE tenant_id = $1 FOR UPDATE",
        "SELECT id FROM field WHERE tenant_id = $1 FOR UPDATE",
    ] {
        sqlx::query(lock)
            .bind(h.a.uuid())
            .fetch_all(holder.conn())
            .await
            .unwrap();
    }
    let changed = items(vec![
        field("title", "STRING", json!({"displayName": "Headline"})),
        view("orders.board", &["id", "title"]),
    ]);
    let answered = tokio::time::timeout(Duration::from_secs(20), h.plan_of(changed)).await;
    let (status, plan) = answered.expect("the plan waited on a row lock");
    assert_eq!(status, StatusCode::OK, "{plan}");
    holder.rollback().await.unwrap();
}

/// R1: `ui-views.definition` names `view.v1`, but the field's schema is descriptive: a record
/// write is judged by the `ui-views` hook alone, so a valid view saves and an invalid one keeps
/// the hook's verdict (`VIEW_INVALID` with the core-views diagnostic), not a schema error.
#[sqlx::test(migrations = false)]
async fn a_stored_view_keeps_its_verdict(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let page = |name: &str, title: Value| {
        json!({"name": name, "displayName": "Board", "area": "app", "published": true,
            "definition": {"schemaVersion": 1, "state": {}, "sources": {}, "actions": {},
                "nodes": [{"kind": "component", "id": "title", "type": "kn.page-header", "componentVersion": "1.0.0",
                    "props": {"title": title}, "slots": {}, "events": {}}]}})
    };
    let (status, created) = h
        .post(&h.a, h.a.admin, "ui-views", page("tenant.board", json!("Board")))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, refused) = h.post(&h.a, h.a.admin, "ui-views", page("tenant.bad", json!(5))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "VIEW_INVALID", "{refused}");
    assert_eq!(
        refused["errors"][0]["meta"]["diagnostic"], "VIEW_PROP_INVALID",
        "{refused}"
    );
}

fn decision_table(test_level: i64) -> Value {
    json!({"configType": "decision-tables", "content": {
        "name": "levels",
        "inputs": [{"name": "amount", "type": "NUMBER", "required": true}],
        "outputs": [{"name": "level", "type": "NUMBER"}],
        "rows": [
            {"name": "big", "when": "amount > 100", "then": {"level": 2}},
            {"name": "any", "when": "true", "then": {"level": 1}}
        ],
        "tests": [{"name": "big", "inputs": {"amount": 500}, "expect": {"matched": true, "outputs": {"level": test_level}}}]
    }})
}

/// Kn-dev spec p10/05 R34: a plan runs a decision table's embedded tests, so a change that breaks a
/// test fails the plan before it merges; the same table with a passing test plans.
#[sqlx::test(migrations = false)]
async fn a_plan_runs_a_decision_tables_tests(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, plan) = h.plan_of(items(vec![decision_table(2)])).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let (status, plan) = h.plan_of(items(vec![decision_table(9)])).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{plan}");
    assert!(codes(&plan).iter().any(|c| c == "DECISION_TEST_FAILED"), "{plan}");
}

fn rule(name: &str, formula: &str, extra: Value) -> Value {
    let mut content = json!({"collectionId": "orders", "name": name, "errorConditionFormula": formula,
        "errorMessage": "Not allowed"});
    content
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    json!({"configType": "validation-rules", "content": content})
}

/// R9, R10: a rule's formula is compiled at plan, over the fields the same plan adds; each problem
/// is the apply's, at the rule's attribute.
#[sqlx::test(migrations = false)]
async fn a_bad_validation_rule_refuses_the_plan(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let with = |rules: Vec<Value>| {
        let mut entries = vec![
            collection(),
            field("title", "STRING", json!({})),
            field("amount", "DOUBLE", json!({})),
        ];
        entries.extend(rules);
        items(entries)
    };
    let good = rule("small", "amount > 1000", json!({"errorField": "amount"}));
    let (status, plan) = h.plan_of(with(vec![good.clone()])).await;
    assert_eq!(status, StatusCode::OK, "{plan}");

    // A field no one has is the plan's graph's to refuse (`REFERENCE_UNRESOLVED`), before this check.
    for formula in ["NOPE(", "ISBLANK(title) > 1", "amount"] {
        let (status, refused) = h
            .plan_of(with(vec![good.clone(), rule("bad", formula, json!({}))]))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{formula}: {refused}");
        assert_eq!(codes(&refused), ["FORMULA_INVALID"], "{formula}: {refused}");
        let error = &refused["errors"][0];
        assert_eq!(error["meta"]["item"]["type"], "validation-rules", "{refused}");
        assert_eq!(
            error["source"]["pointer"], "/data/attributes/items/4/content/errorConditionFormula",
            "{formula}: {refused}"
        );
    }

    // The same rule once stored: the plan reads the stored fields, and one the plan deletes is gone.
    let setup = with(vec![good]);
    let mut apply = setup.clone();
    apply["data"]["type"] = json!("config-applies");
    apply["data"]["attributes"]["planDigest"] = plan["data"]["attributes"]["digest"].clone();
    apply["data"]["attributes"]["touchesAdministrators"] = plan["data"]["attributes"]["touchesAdministrators"].clone();
    let path = format!("/{}/api/admin/config/applies", h.a.slug);
    let (status, applied) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(apply)).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let titled = rule("titled", "ISBLANK(title)", json!({}));
    let (status, plan) = h.plan_of(items(vec![titled.clone()])).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let mut body = items(vec![titled]);
    body["data"]["attributes"]["deletes"] = json!([{"type": "fields", "key": "orders.title"}]);
    let (status, refused) = h.plan_of(body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
}
