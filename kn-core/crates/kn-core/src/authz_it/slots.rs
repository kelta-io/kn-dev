//! Slot assignments against a real Postgres and the core process (spec p2/34 → test map).

use super::*;

const SLOTS: &str = "ui-slot-assignments";

fn node(id: &str, kind: &str, props: Value, slots: Value) -> Value {
    json!({"kind": "component", "id": id, "type": kind, "componentVersion": "1.0.0",
           "props": props, "slots": slots, "events": {}})
}

fn definition(root: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [root]})
}

/// A record page of `collection` titled by its one section.
fn record_page(collection: &str, title: &str) -> Value {
    definition(node(
        "page",
        "kn.record-detail",
        json!({"collection": collection, "id": {"$route": "id"}}),
        json!({"body": [node("main", "kn.record-section", json!({"title": title}), json!({}))]}),
    ))
}

fn view_target(name: &str) -> Value {
    json!({"kind": "view", "ref": name})
}

fn action(label: &str) -> Value {
    json!({"kind": "component", "ref": "kn.action-button", "params": {"label": label, "route": "core.app"}})
}

impl Harness {
    /// A published view; the caller checks the reply.
    async fn slot_view(&self, tenant: &T, name: &str, definition: Value, extra: Value) -> Uuid {
        let mut attributes = json!({"name": name, "displayName": "Page", "published": true, "definition": definition});
        for (key, value) in extra.as_object().unwrap() {
            attributes[key] = value.clone();
        }
        let (status, body) = self.post(tenant, tenant.admin, "ui-views", attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap()
    }

    async fn slot(&self, tenant: &T, attributes: Value) -> (StatusCode, Value) {
        self.post(tenant, tenant.admin, SLOTS, attributes).await
    }

    async fn slots_of(&self, tenant: &T, user: Uuid) -> Vec<Value> {
        let path = format!("/{}/api/ui/manifest", tenant.slug);
        let (status, body) = self.get(&path, tenant, user).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let included = body["included"].as_array().unwrap();
        included
            .iter()
            .filter(|item| item["type"] == json!(SLOTS))
            .map(|item| item["attributes"].clone())
            .collect()
    }
}

fn names(rows: &[Value]) -> Vec<&str> {
    rows.iter().map(|row| row["name"].as_str().unwrap()).collect()
}

fn refused(reply: &(StatusCode, Value), code: &str, attribute: &str) {
    assert_eq!(reply.0, StatusCode::BAD_REQUEST, "{}", reply.1);
    let errors = reply.1["errors"].as_array().unwrap();
    let error = errors.iter().find(|error| error["code"] == json!(code));
    let error = error.unwrap_or_else(|| panic!("no {code} in {}", reply.1));
    assert_eq!(
        error["source"]["pointer"],
        json!(format!("/data/attributes/{attribute}"))
    );
}

#[sqlx::test(migrations = false)]
async fn assignments_are_admin_config(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let view = h
        .slot_view(&h.a, "tenant.page", record_page("users", "Page"), json!({}))
        .await;
    let row = json!({"name": "tenant.row", "slot": "detail.page", "collection": "users", "target": view_target("tenant.page")});
    let (status, body) = h.slot(&h.a, row).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();

    let path = format!("/{}/api/{SLOTS}", h.a.slug);
    assert_eq!(
        h.get(&path, &h.a, member).await.0,
        StatusCode::FORBIDDEN,
        "reads need VIEW_SETUP"
    );
    let write = json!({"name": "tenant.other", "slot": "shell.overlay", "target": view_target("tenant.page")});
    let (status, _) = h.post(&h.a, member, SLOTS, write).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "writes need CUSTOMIZE_APPLICATION");

    let foreign = format!("/{}/api/{SLOTS}/{id}", h.b.slug);
    assert_eq!(h.get(&foreign, &h.b, h.b.admin).await.0, StatusCode::NOT_FOUND);

    let (status, body) = h.delete(&h.a, h.a.admin, "ui-views", &view.to_string()).await;
    assert_eq!(status, StatusCode::CONFLICT, "the ref is a restrict edge: {body}");
    assert_eq!(body["errors"][0]["code"], json!("IN_USE"));
}

#[sqlx::test(migrations = false)]
async fn a_bad_row_is_refused_at_its_attribute(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.slot_view(&h.a, "tenant.page", record_page("users", "Page"), json!({}))
        .await;
    h.slot_view(
        &h.a,
        "tenant.setup",
        record_page("users", "Setup"),
        json!({"area": "setup"}),
    )
    .await;
    h.slot_view(
        &h.a,
        "tenant.draft",
        record_page("users", "Draft"),
        json!({"published": false}),
    )
    .await;
    let row = |extra: Value| {
        let mut row = json!({"name": "tenant.row"});
        for (key, value) in extra.as_object().unwrap() {
            row[key] = value.clone();
        }
        row
    };
    let page = |target: &str| json!({"slot": "detail.page", "collection": "users", "target": view_target(target)});

    let wrong = json!({"slot": "detail.page", "collection": "profiles", "target": view_target("tenant.page")});
    refused(&h.slot(&h.a, row(wrong)).await, "slotViewMismatch", "target");
    let shell = json!({"slot": "shell.header", "collection": "users", "target": action("Go")});
    refused(&h.slot(&h.a, row(shell)).await, "slotScope", "collection");
    let tab = json!({"slot": "detail.tab", "title": "Tab", "target": view_target("tenant.page")});
    refused(&h.slot(&h.a, row(tab)).await, "slotScope", "collection");
    let unplaced = json!({"slot": "list.toolbar", "collection": "users",
        "target": {"kind": "component", "ref": "kn.record-detail"}});
    refused(&h.slot(&h.a, row(unplaced)).await, "slotScope", "target");
    refused(
        &h.slot(&h.a, row(page("tenant.setup"))).await,
        "slotSetupCode",
        "target",
    );
    refused(
        &h.slot(&h.a, row(page("tenant.draft"))).await,
        "slotTargetInactive",
        "target",
    );

    assert_eq!(h.slot(&h.a, row(page("tenant.page"))).await.0, StatusCode::CREATED);
    let mut second = row(page("tenant.page"));
    second["name"] = json!("tenant.second");
    refused(&h.slot(&h.a, second).await, "slotDuplicate", "slot");
}

#[sqlx::test(migrations = false)]
async fn an_assigned_view_stays_usable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let view = h
        .slot_view(&h.a, "tenant.page", record_page("users", "Page"), json!({}))
        .await
        .to_string();
    let row = json!({"name": "tenant.row", "slot": "detail.page", "collection": "users", "target": view_target("tenant.page")});
    assert_eq!(h.slot(&h.a, row).await.0, StatusCode::CREATED);

    let reply = h
        .patch(&h.a, h.a.admin, "ui-views", &view, json!({"published": false}))
        .await;
    refused(&reply, "slotTargetInactive", "published");
    let reply = h
        .patch(&h.a, h.a.admin, "ui-views", &view, json!({"active": false}))
        .await;
    refused(&reply, "slotTargetInactive", "active");
    let other = json!({"definition": record_page("profiles", "Page")});
    refused(
        &h.patch(&h.a, h.a.admin, "ui-views", &view, other).await,
        "slotViewMismatch",
        "definition",
    );
}

#[sqlx::test(migrations = false)]
async fn a_profile_gets_its_page_and_only_its_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    for name in ["tenant.general", "tenant.mine", "tenant.theirs"] {
        h.slot_view(&h.a, name, record_page("users", name), json!({})).await;
    }
    let row = |name: &str, profile: Value, view: &str| json!({"name": name, "slot": "detail.page", "collection": "users", "profile": profile, "target": view_target(view)});
    for reply in [
        h.slot(&h.a, row("tenant.row-general", Value::Null, "tenant.general"))
            .await,
        h.slot(&h.a, row("tenant.row-mine", json!("Standard User"), "tenant.mine"))
            .await,
        h.slot(&h.a, row("tenant.row-theirs", json!("Read Only"), "tenant.theirs"))
            .await,
    ] {
        assert_eq!(reply.0, StatusCode::CREATED, "{}", reply.1);
    }
    let rows = h.slots_of(&h.a, member).await;
    assert_eq!(names(&rows), ["tenant.row-mine"]);
    assert_eq!(rows[0].get("profile"), None, "a row is served without its profile");
    let path = format!("/{}/api/ui/manifest", h.a.slug);
    let served = h.get(&path, &h.a, member).await.1.to_string();
    assert!(!served.contains("tenant.row-theirs") && !served.contains("tenant.theirs"));
    assert_eq!(names(&h.slots_of(&h.a, h.a.admin).await), ["tenant.row-general"]);
}

#[sqlx::test(migrations = false)]
async fn a_view_the_caller_lost_falls_to_the_next_candidate(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    h.slot_view(&h.a, "tenant.general", record_page("users", "General"), json!({}))
        .await;
    let gated = json!({"requiredPermission": "MANAGE_USERS"});
    h.slot_view(&h.a, "tenant.gated", record_page("users", "Gated"), gated)
        .await;
    let row = |name: &str, profile: Value, view: &str| json!({"name": name, "slot": "detail.page", "collection": "users", "profile": profile, "target": view_target(view)});
    assert_eq!(
        h.slot(&h.a, row("tenant.a", Value::Null, "tenant.general")).await.0,
        StatusCode::CREATED
    );
    let own = row("tenant.b", json!("Standard User"), "tenant.gated");
    assert_eq!(h.slot(&h.a, own).await.0, StatusCode::CREATED);
    assert_eq!(names(&h.slots_of(&h.a, member).await), ["tenant.a"]);
}

#[sqlx::test(migrations = false)]
async fn setup_rows_reach_only_a_caller_with_a_setup_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    h.slot_view(
        &h.a,
        "tenant.setup",
        record_page("users", "Setup"),
        json!({"area": "setup"}),
    )
    .await;
    let row = json!({"name": "tenant.row", "slot": "detail.page", "area": "setup", "collection": "users",
        "target": view_target("tenant.setup")});
    assert_eq!(h.slot(&h.a, row).await.0, StatusCode::CREATED);
    assert!(h.slots_of(&h.a, member).await.is_empty());
    assert_eq!(names(&h.slots_of(&h.a, h.a.admin).await), ["tenant.row"]);
}

#[sqlx::test(migrations = false)]
async fn a_form_and_a_placed_field_are_checked_on_a_user_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let define = json!({"data": {"type": "collection-definitions", "attributes": {
        "idPrefix": crate::testing::test_prefix("tickets"), "name": "tickets", "displayName": "Tickets",
        "fields": [{"name": "subject", "type": "STRING", "required": true}, {"name": "notes", "type": "STRING"}],
    }}});
    let path = format!("/{}/api/collection-definitions", h.a.slug);
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(define)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let form = |fields: &[&str]| {
        let controls: Vec<Value> = fields
            .iter()
            .map(|name| {
                node(
                    &format!("f-{name}"),
                    "kn.record-control",
                    json!({"field": name}),
                    json!({}),
                )
            })
            .collect();
        definition(node(
            "form",
            "kn.record-form",
            json!({"collection": "tickets", "id": {"$route": "id"}}),
            json!({"sections": [node("s", "kn.record-section", json!({}), json!({"children": controls}))]}),
        ))
    };
    let attributes = |name: &str, definition: Value| json!({"name": name, "displayName": "Form", "published": true, "definition": definition});
    let (status, body) = h
        .post(&h.a, h.a.admin, "ui-views", attributes("tenant.none", form(&["notes"])))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("VIEW_INVALID"));
    assert_eq!(
        body["errors"][0]["meta"]["diagnostic"],
        json!("VIEW_FORM_REQUIRED_FIELD_MISSING")
    );
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "ui-views",
            attributes("tenant.good", form(&["subject"])),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let twice = definition(node(
        "page",
        "kn.record-detail",
        json!({"collection": "tickets", "id": {"$route": "id"}}),
        json!({"body": [
            node("a", "kn.record-field", json!({"field": "subject"}), json!({})),
            node("b", "kn.record-field", json!({"field": "subject"}), json!({})),
        ]}),
    ));
    let (status, body) = h
        .post(&h.a, h.a.admin, "ui-views", attributes("tenant.twice", twice))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["meta"]["diagnostic"], json!("VIEW_FIELD_DUPLICATE"));
}

#[sqlx::test(migrations = false)]
async fn the_definition_lists_the_related_lists_the_parent_names_and_the_caller_may_read(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let path = format!("/{}/api/collection-definitions", h.a.slug);
    let define = |name: &str, fields: Value| json!({"data": {"type": "collection-definitions", "attributes": {"idPrefix": crate::testing::test_prefix(name), "name": name, "displayName": name, "fields": fields}}});
    let parent = define("tickets", json!([{"name": "subject", "type": "STRING"}]));
    assert_eq!(
        h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(parent)).await.0,
        StatusCode::CREATED
    );
    let child = define(
        "replies",
        json!([{"name": "ticket", "type": "LOOKUP", "reference": {"collection": "tickets"}}]),
    );
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(child)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let one = format!("{path}/tickets");
    let (status, body) = h.get(&one, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["attributes"]["relatedLists"],
        json!([]),
        "a reverse reference is no related list until the parent names it (p8/23 R1)"
    );
    let id = body["data"]["relationships"]["collection"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, saved) = h
        .call(
            Method::PATCH,
            &format!("/{}/api/collections/{id}", h.a.slug),
            &h.a,
            Some(h.a.admin),
            Some(
                json!({"data": {"type": "collections", "id": id, "attributes": {"relatedLists": [
                {"collection": "replies", "field": "ticket"}]}}}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, body) = h.get(&one, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["attributes"]["relatedLists"],
        json!([{"collection": "replies", "displayName": "replies", "field": "ticket"}])
    );
    let (_, users) = h.get(&format!("{path}/users"), &h.a, h.a.admin).await;
    assert_eq!(
        users["data"]["attributes"]["relatedLists"],
        json!([]),
        "the audit fields are no related list"
    );
    let (status, body) = h.get(&one, &h.a, member).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["attributes"]["relatedLists"].is_array());
}

#[sqlx::test(migrations = false)]
async fn the_same_write_twice_changes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.slot_view(&h.a, "tenant.page", record_page("users", "Page"), json!({}))
        .await;
    let row = json!({"name": "tenant.row", "slot": "detail.page", "collection": "users", "target": view_target("tenant.page")});
    let (_, body) = h.slot(&h.a, row).await;
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let path = format!("/{}/api/{SLOTS}/{id}", h.a.slug);
    let settled = async || {
        let mut attributes = h.get(&path, &h.a, h.a.admin).await.1["data"]["attributes"].take();
        attributes.as_object_mut().unwrap().remove("updatedAt");
        attributes
    };
    let before = settled().await;
    let (status, _) = h.patch(&h.a, h.a.admin, SLOTS, &id, json!({"sortOrder": 0})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settled().await, before);
}

/// A slot write and a view writer cannot cross: the write waits at the tenant fence and judges the
/// committed view.
#[sqlx::test(migrations = false)]
async fn slot_writes_take_the_tenant_fence(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.slot_view(&h.a, "tenant.page", record_page("users", "Page"), json!({}))
        .await;
    let scope = h.scope(&h.a).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.ui_input_shared().await.unwrap();
    writer.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("UPDATE ui_view SET published = false WHERE name = 'tenant.page'")
        .execute(writer.conn())
        .await
        .unwrap();
    let row = json!({"name": "tenant.row", "slot": "detail.page", "collection": "users", "target": view_target("tenant.page")});
    let slot = h.slot(&h.a, row);
    let commit = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        writer.commit().await.unwrap();
    };
    let (reply, ()) = tokio::join!(slot, commit);
    refused(&reply, "slotTargetInactive", "target");
}
