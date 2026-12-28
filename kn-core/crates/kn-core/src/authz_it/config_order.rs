//! Spec p2/31 R17: one apply creates a whole tree on a tenant that holds none of it. Each item is
//! written after what its save reads: what it references, and the types its collection's
//! `applyAfter` names. Every case plans, applies and plans again, through the real Core router and
//! a real PostgreSQL.
use super::config_plan::{Tree, item_path};
use super::*;

fn tree(items: &[(&str, &str, Value)]) -> Tree {
    let mut tree = Tree(Vec::new());
    for (kind, key, content) in items {
        tree.add(&item_path(kind, key), content.clone());
    }
    tree
}

fn collection(name: &str) -> Value {
    json!({"name": name, "displayName": name})
}

fn field(collection: &str, name: &str, kind: &str) -> Value {
    json!({"collectionId": collection, "name": name, "fieldType": kind})
}

fn with(mut item: Value, extra: Value) -> Value {
    item.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    item
}

fn flow(name: &str, definition: Value) -> Value {
    json!({"name": name, "displayName": name, "trigger": {"type": "manual"}, "definition": definition})
}

fn done() -> Value {
    json!({"startAt": "Done", "states": {"Done": {"type": "succeed"}}})
}

/// Plans and applies `tree` as a merge once, then plans no step.
async fn applies_once(h: &Harness, tenant: &T, tree: &Tree) {
    let merge = json!({"mode": "merge"});
    let (status, plan) = h.plan(tenant, tenant.admin, tree, merge.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let (status, applied) = h
        .apply(
            tenant,
            tenant.admin,
            tree,
            &plan,
            json!({"mode": "merge", "allowDestructive": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let (status, again) = h.plan(tenant, tenant.admin, tree, merge).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["data"]["attributes"]["steps"], json!([]), "{again}");
}

fn nightly() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        ("flows", "visit-digest", flow("visit-digest", done())),
        (
            "scheduled-jobs",
            "a-nightly-digest",
            json!({"name": "a-nightly-digest", "jobType": "flow.run", "cron": "0 3 * * *",
                "parameters": {"flow": "visit-digest"}, "runAs": "admin@tenant-a.example.com"}),
        ),
    ]
}

fn portal() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        ("profiles", "Visitor", json!({"name": "Visitor"})),
        (
            "connected-apps",
            "portal",
            json!({"name": "portal", "clientType": "public", "grantTypes": ["authorization_code"],
                "scopes": ["openid"], "redirectUris": ["https://portal.example.com/cb"],
                "signInLinks": true, "selfSignup": true, "signupProfile": "Visitor"}),
        ),
    ]
}

fn machine() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        ("collections", "visits", collection("visits")),
        ("fields", "visits.title", field("visits", "title", "STRING")),
        (
            "connected-apps",
            "sync-bot",
            json!({"name": "sync-bot", "clientType": "confidential", "grantTypes": ["client_credentials"],
                "scopes": ["api"], "permissions": {"system": ["VIEW_ALL_DATA"],
                    "objects": [{"collection": "visits", "actions": ["read", "create"]}],
                    "fields": [{"collection": "visits", "field": "title", "visibility": "READ_ONLY"}]}}),
        ),
    ]
}

#[sqlx::test(migrations = false)]
async fn a_schedule_follows_its_flow(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    applies_once(&h, &h.a, &tree(&nightly())).await;
}

#[sqlx::test(migrations = false)]
async fn a_portal_app_follows_its_signup_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    applies_once(&h, &h.a, &tree(&portal())).await;
}

#[sqlx::test(migrations = false)]
async fn a_machine_app_applies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    applies_once(&h, &h.a, &tree(&machine())).await;
}

/// The whole tree in one apply.
#[sqlx::test(migrations = false)]
async fn one_apply_creates_a_whole_tree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let items = [nightly(), portal(), machine()].concat();
    applies_once(&h, &h.a, &tree(&items)).await;
}

#[sqlx::test(migrations = false)]
async fn a_process_follows_its_lifecycle_and_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let stage = json!({"picklist": {"values": [
        {"value": "draft", "label": "Draft"}, {"value": "accepted", "label": "Accepted"}]}});
    let items = [
        ("collections", "quotes", collection("quotes")),
        ("fields", "quotes.note", field("quotes", "note", "STRING")),
        (
            "fields",
            "quotes.stage",
            with(field("quotes", "stage", "PICKLIST"), stage),
        ),
        (
            "lifecycles",
            "quote-flow",
            json!({"name": "quote-flow", "displayName": "Quote flow", "collection": "quotes", "field": "stage",
                "initialState": "draft", "createStates": ["draft"],
                "states": [{"name": "draft"}, {"name": "accepted", "final": true}],
                "transitions": [{"name": "approve", "from": ["draft"], "to": "accepted", "approvalOnly": true}]}),
        ),
        (
            "approval-processes",
            "review",
            json!({"name": "review", "displayName": "Review", "collection": "quotes",
                "steps": [{"name": "review", "condition": "note = \"check\"", "approvers": [{"submitterManager": true}]}],
                "outcomeTransitions": {"approve": {"lifecycle": "quote-flow", "transition": "approve"}}}),
        ),
    ];
    applies_once(&h, &h.a, &tree(&items)).await;
}

#[sqlx::test(migrations = false)]
async fn a_document_template_follows_its_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let items = [
        ("collections", "invoices", collection("invoices")),
        ("fields", "invoices.number", field("invoices", "number", "STRING")),
        (
            "document-templates",
            "invoice",
            json!({"key": "invoice", "label": "Invoice", "collection": "invoices",
                "body": [{"type": "paragraph", "content": [{"type": "field", "path": "number"}]}]}),
        ),
    ];
    applies_once(&h, &h.a, &tree(&items)).await;
}

#[sqlx::test(migrations = false)]
async fn a_flow_follows_its_prompt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let ask = json!({"startAt": "Ask", "states": {"Ask": {"type": "task", "tool": "llm.complete",
        "parameters": {"prompt": {"name": "greet"}, "variables": {}}, "resultPath": "$.result", "end": true}}});
    let items = [
        ("flows", "ask", flow("ask", ask)),
        (
            "llm-prompts",
            "greet:1",
            json!({"name": "greet", "version": 1, "status": "PUBLISHED", "user": "Say hello",
                "outputSchema": {"type": "object", "properties": {"a": {"type": "string"}}},
                "variables": {"type": "object", "properties": {}}}),
        ),
    ];
    applies_once(&h, &h.a, &tree(&items)).await;
}

#[sqlx::test(migrations = false)]
async fn an_erasure_rule_follows_its_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let owner = json!({"referenceCollectionId": "people"});
    let items = [
        ("collections", "people", collection("people")),
        ("fields", "people.title", field("people", "title", "STRING")),
        ("collections", "visits", collection("visits")),
        (
            "fields",
            "visits.person",
            with(field("visits", "person", "LOOKUP"), owner),
        ),
        (
            "erasure-rules",
            "visits:person",
            json!({"collectionId": "visits", "referenceField": "person", "action": "include"}),
        ),
    ];
    applies_once(&h, &h.a, &tree(&items)).await;
}

#[sqlx::test(migrations = false)]
async fn an_analytics_schema_follows_its_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("analytics.enabled", "true")]).await;
    let items = [
        ("collections", "gadgets", collection("gadgets")),
        ("fields", "gadgets.size", field("gadgets", "size", "INTEGER")),
        (
            "analytics-schemas",
            "shop:1",
            json!({"name": "shop", "version": 1, "status": "active", "policy": {},
                "views": [{"name": "gadgets", "collection": "gadgets", "description": "Gadgets.",
                    "columns": [{"field": "size", "description": "Its size."}], "changeTracking": true}]}),
        ),
    ];
    applies_once(&h, &h.a, &tree(&items)).await;
}

/// Spec p8/16: a derivation reads a field of another collection, which sorts after it.
#[sqlx::test(migrations = false)]
async fn a_derived_field_follows_what_it_looks_up(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let to = json!({"referenceCollectionId": "products"});
    let derive = json!({"derive": {"expression": "listed",
        "lookups": {"listed": {"reference": "product", "field": "listPrice"}}}});
    let items = [
        ("collections", "lines", collection("lines")),
        ("fields", "lines.product", with(field("lines", "product", "LOOKUP"), to)),
        ("fields", "lines.price", with(field("lines", "price", "DOUBLE"), derive)),
        ("collections", "products", collection("products")),
        ("fields", "products.listPrice", field("products", "listPrice", "DOUBLE")),
    ];
    applies_once(&h, &h.a, &tree(&items)).await;
}

/// Spec p3/03 C17: the flow a schedule names cannot be deleted, and a schedule cannot name a flow
/// that does not exist, with the guards' answers.
#[sqlx::test(migrations = false)]
async fn a_scheduled_flow_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (t, admin) = (&h.a, h.a.admin);
    let [(_, _, digest), (_, _, job)]: [_; 2] = nightly().try_into().unwrap();
    let (status, body) = h.post(t, admin, "scheduled-jobs", job.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["errors"][0]["code"], "reference", "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/parameters/flow",
        "{body}"
    );
    let (status, body) = h.post(t, admin, "flows", digest).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let flow = resource_id(&body);
    let (status, body) = h.post(t, admin, "scheduled-jobs", job).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let job = resource_id(&body);
    let (status, body) = h.delete(t, admin, "flows", &flow).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    let (status, body) = h.delete(t, admin, "scheduled-jobs", &job).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = h.delete(t, admin, "flows", &flow).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}
