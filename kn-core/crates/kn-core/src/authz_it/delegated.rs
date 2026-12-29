//! Kn-dev spec p5/01 on the core process as `serve` wires it, against a real Postgres: a request
//! with `amr` `delegated` is decided two-sided (C11), a delegated token cannot do what no token
//! but a session may (C12), and a delegated write names the module beside the caller (C17).

use super::module_installs::{Fixture, Version};
use super::*;
use futures::StreamExt as _;

const WIDGETS: &str = "widgets";

/// A module that may use `delegated` for a caller and holds nothing of its own.
fn acting(delegated: Value) -> Version<'static> {
    Version {
        id: "dl-acting",
        version: "1.0.0",
        files: vec![],
        permissions: json!({ "system": [], "objects": [], "delegated": delegated }),
    }
}

/// `widgets` in tenant b, with `label` and history.
async fn widgets(h: &Harness) {
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "collections",
            json!({"name": WIDGETS, "displayName": "Widgets", "trackHistory": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let collection = resource_id(&body);
    let field = json!({"data": {"type": "fields", "attributes": {"name": "label", "fieldType": "STRING"},
        "relationships": {"collectionId": {"data": {"type": "collections", "id": collection}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "fields"),
            &h.b,
            Some(h.b.admin),
            Some(field),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

impl Fixture {
    /// Installs `version` until it is `active`; the install and its principal.
    pub(super) async fn acting_install(&self, version: &Version<'_>) -> (Uuid, Uuid) {
        let stored = self.stored(version).await;
        let (install, _) = self.install(&stored).await;
        let row = self.settled(install).await;
        assert_eq!(row.status, "active", "{row:?}");
        (install, row.principal)
    }

    /// `path` called for `user` of tenant b with a delegated assertion acting through `via`.
    pub(super) async fn delegated(
        &self,
        user: Uuid,
        via: Uuid,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let path = &crate::testing::wire_path(self.h.registry.prefixes(), path);
        let body = body.map(|body| crate::testing::wire_body(self.h.registry.prefixes(), &body));
        let now = jiff::Timestamp::now().as_second();
        let assertion = self.h.running.sign_bound(&json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": self.h.b.uuid(), "sub": user, "amr": "delegated", "act": via,
            "htm": method.as_str(), "htu": path,
        }));
        let mut request = self
            .h
            .http
            .request(method, self.h.running.url(path))
            .header(kn_service::assertion::HEADER, assertion);
        if let Some(body) = body {
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string());
        }
        read(request.send().await.unwrap()).await
    }
}

fn widget(label: &str) -> Value {
    create_body(WIDGETS, json!({"label": label}))
}

/// C11: a record route admits a delegated request only where both the caller and the delegation
/// profile grant the action: the admin may delete, the module may not, so the delete is `403`;
/// both read and create, so those pass. `/api/me/permissions` reports the intersection.
#[sqlx::test(migrations = false)]
async fn both_sides_decide_a_record_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    widgets(&f.h).await;
    let (_, via) = f
        .acting_install(&acting(json!({
            "system": ["VIEW_SETUP"],
            "objects": [{ "collection": WIDGETS, "actions": ["read", "create", "edit"] }]
        })))
        .await;
    let admin = f.h.b.admin;
    let list = api_path(&f.h.b, WIDGETS);

    let (status, body) = f.delegated(admin, via, Method::POST, &list, Some(widget("one"))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let (status, body) = f.delegated(admin, via, Method::GET, &list, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1, "{body}");
    let one = format!("{list}/{id}");
    let (status, body) = f.delegated(admin, via, Method::DELETE, &one, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the module may not delete: {body}");
    let (status, body) = f.h.call(Method::DELETE, &one, &f.h.b, Some(admin), None).await;
    assert!(status.is_success(), "the admin alone may: {status} {body}");

    let me = format!("/{}/api/me/permissions", f.h.b.slug);
    let (status, body) = f.delegated(admin, via, Method::GET, &me, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let held = &body["data"]["attributes"]["systemPermissions"];
    assert_eq!(held["VIEW_SETUP"], json!(true), "both sides hold it: {body}");
    assert_eq!(held["MANAGE_USERS"], json!(false), "the caller's alone: {body}");
    let (_, own) = f.h.get(&me, &f.h.b, admin).await;
    assert_eq!(
        own["data"]["attributes"]["systemPermissions"]["MANAGE_USERS"],
        json!(true),
        "{own}"
    );
}

/// Kn-dev spec p8/40 C6, R46: a delegated caller gets a formula over a related record only where
/// both sides read the target: the admin reads `widgets`, a module that reads only `orders` does
/// not, so the formula is absent, without an error.
#[sqlx::test(migrations = false)]
async fn a_delegated_formula_needs_the_target_on_both_sides(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    widgets(&f.h).await;
    let admin = f.h.b.admin;
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "widget", "type": "LOOKUP", "reference": {"collection": WIDGETS}},
        {"name": "part", "type": "FORMULA", "formula": {"expression": "widget.label", "returnType": "TEXT"}},
    ]);
    let (status, body) =
        f.h.call(
            Method::POST,
            &definitions_path(&f.h.b, None),
            &f.h.b,
            Some(admin),
            Some(definition("orders", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, via) = f
        .acting_install(&acting(json!({
            "system": [],
            "objects": [{ "collection": "orders", "actions": ["read"] }]
        })))
        .await;
    let (status, body) = f.h.post(&f.h.b, admin, WIDGETS, json!({"label": "Bolt"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut order = create_body("orders", json!({"title": "one"}));
    order["data"]["relationships"] = json!({"widget": {"data": {"type": WIDGETS, "id": resource_id(&body)}}});
    let list = api_path(&f.h.b, "orders");
    let (status, body) = f.h.call(Method::POST, &list, &f.h.b, Some(admin), Some(order)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, own) = f.h.get(&list, &f.h.b, admin).await;
    assert_eq!(own["data"][0]["attributes"]["part"], "Bolt", "{own}");
    let (status, body) = f.delegated(admin, via, Method::GET, &list, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["attributes"]["title"], "one", "{body}");
    assert!(body["data"][0]["attributes"].get("part").is_none(), "{body}");
    assert!(!body.to_string().contains("formulaErrors"), "{body}");
    assert!(!body.to_string().contains("Bolt"), "{body}");
}

/// C11: an `act` that names no enabled install's principal fails closed with `403`, and so does
/// every delegated request once the install is disabled.
#[sqlx::test(migrations = false)]
async fn a_missing_or_disabled_install_fails_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    widgets(&f.h).await;
    let (install, via) = f
        .acting_install(&acting(json!({
            "objects": [{ "collection": WIDGETS, "actions": ["read"] }]
        })))
        .await;
    let admin = f.h.b.admin;
    let list = api_path(&f.h.b, WIDGETS);
    let (status, body) = f.delegated(admin, via, Method::GET, &list, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = f.delegated(admin, Uuid::now_v7(), Method::GET, &list, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "an unknown principal: {body}");
    // A user who is not a service principal is not an install.
    let member = f.h.user(&f.h.b, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = f.delegated(admin, member, Method::GET, &list, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a person as act: {body}");

    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f.delegated(admin, via, Method::GET, &list, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a disabled install: {body}");
}

/// C12: a module route is `403` in core for a delegated caller, so a module never makes another
/// act for the user.
#[sqlx::test(migrations = false)]
async fn a_module_route_refuses_a_delegated_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&acting(json!({ "system": ["VIEW_SETUP"] }))).await;
    let path = format!("/{}/modules/dl-acting/anything", f.h.b.slug);
    let (status, body) = f.delegated(f.h.b.admin, via, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// C12 (Q3): a flow a delegated request saves is saved inactive, whatever the body says; an edit
/// that activates it stays inactive; a session activates it.
#[sqlx::test(migrations = false)]
async fn a_delegated_flow_is_saved_inactive(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f
        // The run-as hook reads `users`: a delegation side that cannot read them closes the create
        // (spec p2/24 N8, the stricter of both sides).
        .acting_install(&acting(json!({
            "system": ["VIEW_SETUP", "MANAGE_WORKFLOWS"],
            "objects": [{ "collection": "users", "actions": ["read"] }]
        })))
        .await;
    let admin = f.h.b.admin;
    let flows = api_path(&f.h.b, "flows");
    let flow = json!({"data": {"type": "flows", "attributes": {
        "name": "acted", "displayName": "Acted", "active": true,
        "trigger": {"type": "manual", "config": {}},
        "definition": {"startAt": "Done", "states": {"Done": {"type": "succeed"}}},
    }}});
    let (status, body) = f.delegated(admin, via, Method::POST, &flows, Some(flow)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["active"], json!(false), "{body}");
    let id = resource_id(&body);
    let one = format!("{flows}/{id}");
    let activate = json!({"data": {"type": "flows", "id": id, "attributes": {"active": true}}});
    let (status, body) = f
        .delegated(admin, via, Method::PATCH, &one, Some(activate.clone()))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["active"], json!(false), "{body}");
    let (status, body) = f.h.call(Method::PATCH, &one, &f.h.b, Some(admin), Some(activate)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["active"], json!(true), "{body}");
}

/// C17: a delegated write's version names the caller as `changed_by` and the install's principal
/// as `changed_via`; the history serves `changedVia` beside `changedBy`; a session's write has
/// none.
#[sqlx::test(migrations = false)]
async fn a_delegated_write_records_changed_via(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    widgets(&f.h).await;
    let (_, via) = f
        .acting_install(&acting(json!({
            "objects": [{ "collection": WIDGETS, "actions": ["read", "create", "edit"] }]
        })))
        .await;
    let admin = f.h.b.admin;
    let list = api_path(&f.h.b, WIDGETS);
    let (status, body) = f.delegated(admin, via, Method::POST, &list, Some(widget("one"))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let one = format!("{list}/{id}");
    let edit = json!({"data": {"type": WIDGETS, "id": id, "attributes": {"label": "two"}}});
    let (status, body) = f.h.call(Method::PATCH, &one, &f.h.b, Some(admin), Some(edit)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut db = f.h.tdb.admin().await;
    let versions: Vec<(i32, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT version_number, changed_by, changed_via FROM data_record_version \
         WHERE tenant_id = $1 AND record_id = $2 ORDER BY version_number",
    )
    .bind(f.h.b.uuid())
    .bind(crate::testing::parse_any(&id).unwrap())
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(versions, vec![(1, Some(admin), Some(via)), (2, Some(admin), None)]);

    let (status, body) = f.h.get(&format!("{one}/_history"), &f.h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let by_number = |n: i64| {
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["attributes"]["versionNumber"] == json!(n))
            .cloned()
            .unwrap()
    };
    let first = by_number(1);
    assert_eq!(
        first["relationships"]["changedBy"]["data"]["id"],
        json!(admin),
        "{first}"
    );
    assert_eq!(
        first["relationships"]["changedVia"]["data"]["id"],
        json!(via),
        "{first}"
    );
    assert_eq!(
        first["relationships"]["changedVia"]["data"]["type"],
        json!("users"),
        "{first}"
    );
    assert!(by_number(2)["relationships"].get("changedVia").is_none(), "{body}");
}

/// Run `id` of tenant b once it ended: its status and document.
async fn ended(h: &Harness, id: &str) -> (String, Value) {
    let path = format!("{}/{id}", api_path(&h.b, "flow-runs"));
    for _ in 0..150 {
        let (_, body) = h.get(&path, &h.b, h.b.admin).await;
        let status = body["data"]["attributes"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if ["SUCCEEDED", "FAILED", "TIMED_OUT", "CANCELLED"].contains(&status.as_str()) {
            return (status, body);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("the run {id} did not end");
}

/// Kn-dev spec p5/01 C21: a run a delegated request launches records `actorVia`, and each of its
/// steps is decided two-sided: what the delegation side may not do fails the step, though the
/// caller alone may. A disabled install's delegated launch is `403`.
#[sqlx::test(migrations = false)]
async fn a_delegated_run_records_actor_via_and_decides_each_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    widgets(&f.h).await;
    let (install, via) = f
        .acting_install(&acting(json!({
            "system": ["VIEW_SETUP", "MANAGE_WORKFLOWS"],
            "objects": [
                { "collection": "users", "actions": ["read"] },
                { "collection": WIDGETS, "actions": ["read", "create"] }
            ]
        })))
        .await;
    let admin = f.h.b.admin;
    let create = json!({"type": "task", "tool": "record.create", "parameters": {"collection": WIDGETS,
        "attributes": {"label": "by a run"}}, "resultPath": "$.created"});
    let mut first = create.clone();
    first["next"] = json!("Update");
    let both = json!({"startAt": "Create", "states": {
        "Create": first,
        "Update": {"type": "task", "tool": "record.update", "parameters": {"collection": WIDGETS,
            "id.$": "$.created.id", "attributes": {"label": "edited"}}, "end": true}}});
    let mut only = create;
    only["end"] = json!(true);
    let creates = json!({"startAt": "Create", "states": {"Create": only}});
    let flow = |name: &str, definition: &Value| {
        json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
            "definition": definition, "active": true})
    };
    let mut ids = Vec::new();
    for (name, definition) in [("creates", &creates), ("edits", &both)] {
        let (status, body) = f.h.post(&f.h.b, admin, "flows", flow(name, definition)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        ids.push(resource_id(&body));
    }
    let runs = api_path(&f.h.b, "flow-runs");
    let launch = |flow: &str| {
        json!({"data": {"type": "flow-runs", "attributes": {"input": {}},
            "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}})
    };
    // Both sides may create: the run succeeds, names the module, and so does its write.
    let (status, body) = f
        .delegated(admin, via, Method::POST, &runs, Some(launch(&ids[0])))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = resource_id(&body);
    let (status, body) = ended(&f.h, &run).await;
    assert_eq!(status, "SUCCEEDED", "{body}");
    let mut db = f.h.tdb.admin().await;
    let actor: (Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT actor_id, actor_via FROM flow_run WHERE tenant_id = $1 AND id = $2")
            .bind(f.h.b.uuid())
            .bind(crate::testing::parse_any(&run).unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(actor, (Some(admin), Some(via)));
    let written: Vec<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT changed_by, changed_via FROM data_record_version WHERE tenant_id = $1 AND flow_run = $2",
    )
    .bind(f.h.b.uuid())
    .bind(crate::testing::parse_any(&run).unwrap())
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(written, vec![(Some(admin), Some(via))]);

    // The module may not edit: the step fails, though the admin alone may edit.
    let (status, body) = f
        .delegated(admin, via, Method::POST, &runs, Some(launch(&ids[1])))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = ended(&f.h, &resource_id(&body)).await;
    assert_eq!(status, "FAILED", "{body}");
    let (status, body) =
        f.h.call(Method::POST, &runs, &f.h.b, Some(admin), Some(launch(&ids[1])))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = ended(&f.h, &resource_id(&body)).await;
    assert_eq!(status, "SUCCEEDED", "the caller alone: {body}");

    // A disabled install acts for nobody.
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f
        .delegated(admin, via, Method::POST, &runs, Some(launch(&ids[0])))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

// Kn-dev spec p5/15 C7–C11: the config engine decides a delegated caller on the meet.

/// kn-mcp's delegated grants (kn-dev spec p5/15 C1): the three setup grants and the reads its
/// hooks need.
pub(super) fn config_agent() -> Version<'static> {
    acting(json!({
        "system": ["VIEW_SETUP", "CUSTOMIZE_APPLICATION", "MANAGE_WORKFLOWS"],
        "objects": [
            { "collection": "collections", "actions": ["read"] },
            { "collection": "fields", "actions": ["read"] },
            { "collection": "users", "actions": ["read"] }
        ]
    }))
}

fn config_document(kind: &str, attributes: Value) -> Value {
    json!({"data": {"type": kind, "attributes": attributes}})
}

/// `attributes` bound to `plan`'s digest.
fn bound(mut attributes: Value, plan: &Value) -> Value {
    attributes["planDigest"] = plan["data"]["attributes"]["digest"].clone();
    attributes["touchesAdministrators"] = plan["data"]["attributes"]["touchesAdministrators"].clone();
    attributes
}

pub(super) fn picklist(name: &str) -> Value {
    json!({"configType": "global-picklists", "content": {"name": name, "values": [{"value": "low"}]}})
}

pub(super) fn config_flow(name: &str, active: bool) -> Value {
    json!({"configType": "flows", "content": {
        "name": name, "displayName": name, "active": active,
        "trigger": {"type": "manual", "config": {}},
        "definition": {"startAt": "Done", "states": {"Done": {"type": "succeed"}}},
    }})
}

fn setting(key: &str, value: Value) -> Value {
    json!({"configType": "setting-values", "content": {"scope": "tenant", "key": key, "value": value}})
}

fn unwritable(plan: &Value) -> Value {
    plan["data"]["attributes"]["unwritable"].clone()
}

fn first_code(body: &Value) -> &str {
    body["errors"][0]["code"].as_str().unwrap_or_default()
}

/// The delete of picklist `levels`, which the admin applied first: one destructive step.
fn delete_levels() -> Value {
    json!({"deletes": [{"type": "global-picklists", "key": "levels"}], "allowDestructive": true})
}

impl Fixture {
    pub(super) fn config_path(&self, what: &str) -> String {
        format!("/{}/api/admin/config/{what}", self.h.b.slug)
    }

    /// A plan of `attributes` (the items form) by the agent acting for tenant b's admin.
    pub(super) async fn agent_plan(&self, via: Uuid, attributes: Value) -> (StatusCode, Value) {
        let path = self.config_path("plans");
        let body = config_document("config-plans", attributes);
        self.delegated(self.h.b.admin, via, Method::POST, &path, Some(body))
            .await
    }

    async fn agent_apply(&self, via: Uuid, attributes: Value, plan: &Value) -> (StatusCode, Value) {
        let path = self.config_path("applies");
        let body = config_document("config-applies", bound(attributes, plan));
        self.delegated(self.h.b.admin, via, Method::POST, &path, Some(body))
            .await
    }

    /// `attributes` planned and applied by `user`'s own session.
    pub(super) async fn session_applied(&self, user: Uuid, attributes: Value) -> Value {
        let path = self.config_path("plans");
        let body = config_document("config-plans", attributes.clone());
        let (status, plan) = self
            .h
            .call(Method::POST, &path, &self.h.b, Some(user), Some(body))
            .await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        let path = self.config_path("applies");
        let body = config_document("config-applies", bound(attributes, &plan));
        let (status, applied) = self
            .h
            .call(Method::POST, &path, &self.h.b, Some(user), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{applied}");
        applied
    }

    /// `user`'s session approval of `plan`.
    async fn approve_items(&self, user: Uuid, attributes: &Value, plan: &Value) -> (StatusCode, Value) {
        let mut request = bound(attributes.clone(), plan);
        if let Some(fields) = request.as_object_mut() {
            fields.remove("allowDestructive");
        }
        let path = self.config_path("approvals");
        let body = config_document("config-approvals", request);
        self.h
            .call(Method::POST, &path, &self.h.b, Some(user), Some(body))
            .await
    }

    /// The agent's plan of the delete of `levels`, after the admin created it.
    async fn agent_delete_plan(&self, via: Uuid) -> Value {
        self.session_applied(self.h.b.admin, json!({"items": [picklist("levels")]}))
            .await;
        let (status, plan) = self.agent_plan(via, delete_levels()).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        assert_eq!(plan["data"]["attributes"]["destructive"], json!(true), "{plan}");
        plan
    }

    async fn flow_active(&self, name: &str) -> Option<bool> {
        let mut db = self.h.tdb.admin().await;
        sqlx::query_scalar("SELECT active FROM flow WHERE tenant_id = $1 AND name = $2")
            .bind(self.h.b.uuid())
            .bind(name)
            .fetch_optional(&mut db)
            .await
            .unwrap()
    }
}

/// Kn-dev spec p5/15 C7 (a): a delegated plan reports a tenant setting `unwritable` with reason
/// `delegated`, and its apply is `422 ITEM_NOT_WRITABLE`; the admin's own plan of it is writable.
#[sqlx::test(migrations = false)]
async fn a_delegated_setting_step_is_unwritable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let request = json!({"items": [setting("query.page-size.default", json!(5))]});
    let (status, plan) = f.agent_plan(via, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(
        unwritable(&plan),
        json!([{"type": "setting-values", "key": "tenant:query.page-size.default", "reason": "delegated"}]),
        "{plan}"
    );
    let (status, refused) = f.agent_apply(via, request.clone(), &plan).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(first_code(&refused), "ITEM_NOT_WRITABLE", "{refused}");
    f.session_applied(f.h.b.admin, request).await;
}

/// Kn-dev spec p5/15 C7 (b): a delegated config apply writes a view, its checks decided on the
/// meet pinned at admission.
#[sqlx::test(migrations = false)]
async fn a_delegated_apply_writes_a_view_on_the_meet(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let view = json!({"configType": "ui-views", "content": {"name": "tenant.agent-queue", "displayName": "Queue",
        "published": true, "definition": view_definition("kn.page-header", json!({"title": "Queue"}))}});
    let request = json!({"items": [view]});
    let (status, plan) = f.agent_plan(via, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(unwritable(&plan), json!([]), "{plan}");
    let (status, applied) = f.agent_apply(via, request, &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let (status, body) =
        f.h.get(
            &format!("{}?filter[name]=tenant.agent-queue", api_path(&f.h.b, "ui-views")),
            &f.h.b,
            f.h.b.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1, "{body}");
}

fn view_definition(component: &str, props: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [{
        "kind": "component", "id": "only", "type": component, "componentVersion": "1.0.0",
        "props": props, "slots": {}, "events": {},
    }]})
}

/// Kn-dev spec p8/17 K4, R13: a delegated plan runs the view checks as the apply would for the
/// meet: an invalid prop refuses the plan `422 VIEW_INVALID` at the item's pointer, and the valid
/// view plans with nothing unwritable.
#[sqlx::test(migrations = false)]
async fn a_delegated_plan_checks_views_on_the_meet(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let bad = json!({"configType": "ui-views", "content": {"name": "tenant.agent-bad", "displayName": "Bad",
        "published": true, "definition": view_definition("kn.page-header", json!({"title": 5}))}});
    let (status, refused) = f.agent_plan(via, json!({"items": [bad]})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(first_code(&refused), "VIEW_INVALID", "{refused}");
    assert_eq!(
        refused["errors"][0]["meta"]["diagnostic"], "VIEW_PROP_INVALID",
        "{refused}"
    );
    assert_eq!(
        refused["errors"][0]["source"]["pointer"], "/data/attributes/items/0/content/definition/nodes/0/props/title",
        "{refused}"
    );
    let good = json!({"configType": "ui-views", "content": {"name": "tenant.agent-good", "displayName": "Good",
        "published": true, "definition": view_definition("kn.page-header", json!({"title": "Good"}))}});
    let (status, plan) = f.agent_plan(via, json!({"items": [good]})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(unwritable(&plan), json!([]), "{plan}");
}

/// Kn-dev spec p5/15 C7 (b): an author limit the caller passes and the meet does not
/// (`kn.grant-matrix` needs `MANAGE_USERS`) refuses the delegated apply; the admin's own apply of
/// the same view passes.
#[sqlx::test(migrations = false)]
async fn a_delegated_view_check_never_passes_one_sided(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let view = json!({"configType": "ui-views", "content": {"name": "tenant.agent-grants", "displayName": "Grants", "area": "setup",
        "published": true, "definition": view_definition("kn.grant-matrix", json!({}))}});
    let request = json!({"items": [view]});
    let (status, plan) = f.agent_plan(via, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let (status, refused) = f.agent_apply(via, request.clone(), &plan).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(first_code(&refused), "VIEW_AUTHOR_NOT_PERMITTED", "{refused}");
    f.session_applied(f.h.b.admin, request).await;
}

/// Kn-dev spec p5/15 C9 (a): a delegated plan that leaves a flow active is unwritable with
/// `activation-needs-session`.
#[sqlx::test(migrations = false)]
async fn a_delegated_plan_of_an_active_flow_is_unwritable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let request = json!({"items": [config_flow("acted", true)]});
    let (status, plan) = f.agent_plan(via, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(
        unwritable(&plan),
        json!([{"type": "flows", "key": "acted", "reason": "activation-needs-session"}]),
        "{plan}"
    );
    let (status, refused) = f.agent_apply(via, request, &plan).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(f.flow_active("acted").await, None);
}

/// Kn-dev spec p5/15 C9 (a): a delegated plan of an inactive flow applies, and the flow is saved
/// inactive.
#[sqlx::test(migrations = false)]
async fn a_delegated_inactive_flow_applies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let request = json!({"items": [config_flow("acted", false)]});
    let (status, plan) = f.agent_plan(via, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(unwritable(&plan), json!([]), "{plan}");
    let (status, applied) = f.agent_apply(via, request, &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    assert_eq!(f.flow_active("acted").await, Some(false));
}

/// Kn-dev spec p5/15 C9 (b): a delegated step that switches an active flow off is destructive and
/// needs consent.
#[sqlx::test(migrations = false)]
async fn a_delegated_deactivation_is_destructive(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    f.session_applied(f.h.b.admin, json!({"items": [config_flow("running", true)]}))
        .await;
    assert_eq!(f.flow_active("running").await, Some(true));
    let request = json!({"items": [config_flow("running", false)]});
    let (status, plan) = f.agent_plan(via, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let attributes = &plan["data"]["attributes"];
    assert_eq!(attributes["destructive"], json!(true), "{plan}");
    let step = attributes["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "running")
        .unwrap();
    assert_eq!(step["destructive"], json!(true), "{plan}");
    let (status, refused) = f.agent_apply(via, request, &plan).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(first_code(&refused), "DESTRUCTIVE_NOT_ALLOWED", "{refused}");
    assert!(refused.to_string().contains("running"), "{refused}");
    assert_eq!(f.flow_active("running").await, Some(true));
}

/// Kn-dev spec p5/15 C9 (c): a delegated apply names the install's principal as `actorVia`
/// beside the caller; a session's apply has none.
#[sqlx::test(migrations = false)]
async fn a_delegated_apply_records_via(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let request = json!({"items": [picklist("levels")]});
    let (status, plan) = f.agent_plan(via, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let (status, applied) = f.agent_apply(via, request, &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let id = resource_id(&applied);
    assert_eq!(
        applied["data"]["relationships"]["actorVia"]["data"],
        json!({"type": "users", "id": via}),
        "{applied}"
    );
    let mut db = f.h.tdb.admin().await;
    let row: (Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT actor_id, actor_via_id FROM config_apply WHERE tenant_id = $1 AND id = $2")
            .bind(f.h.b.uuid())
            .bind(crate::testing::parse_any(&id).unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(row, (Some(f.h.b.admin), Some(via)));
    let own = f
        .session_applied(f.h.b.admin, json!({"items": [picklist("other")]}))
        .await;
    assert_eq!(own["data"]["relationships"]["actorVia"]["data"], Value::Null, "{own}");
    let (status, read) =
        f.h.get(&format!("{}/{id}", f.config_path("applies")), &f.h.b, f.h.b.admin)
            .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(
        read["data"]["relationships"]["actorVia"]["data"]["id"],
        json!(via),
        "{read}"
    );
}

/// Kn-dev spec p5/15 C10: a delegated destructive apply needs a live approval its own user made
/// in a session; with one, it applies.
#[sqlx::test(migrations = false)]
async fn a_delegated_destructive_apply_needs_an_approval(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let plan = f.agent_delete_plan(via).await;
    let (status, refused) = f.agent_apply(via, delete_levels(), &plan).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(first_code(&refused), "DESTRUCTIVE_NEEDS_SESSION", "{refused}");
    let (status, approved) = f.approve_items(f.h.b.admin, &delete_levels(), &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{approved}");
    let (status, applied) = f.agent_apply(via, delete_levels(), &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
}

/// Kn-dev spec p5/15 C10: the tenant's `config.apply.destructive-by-pat` never covers a delegated
/// caller.
#[sqlx::test(migrations = false)]
async fn destructive_by_pat_never_covers_delegated(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let route = api_path(&f.h.b, "setting-values");
    let opt_in = json!({"data": {"type": "setting-values", "attributes": {
        "scope": "tenant", "key": "config.apply.destructive-by-pat", "value": true}}});
    let (status, body) =
        f.h.call(Method::POST, &route, &f.h.b, Some(f.h.b.admin), Some(opt_in))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let plan = f.agent_delete_plan(via).await;
    let (status, refused) = f.agent_apply(via, delete_levels(), &plan).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(first_code(&refused), "DESTRUCTIVE_NEEDS_SESSION", "{refused}");
}

/// Kn-dev spec p5/15 C10: an approval another admin made does not serve an agent acting for this
/// admin.
#[sqlx::test(migrations = false)]
async fn an_approval_serves_only_its_approvers_agent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let other =
        f.h.user(&f.h.b, "approver@tenant-b.example.com", "System Administrator")
            .await;
    let plan = f.agent_delete_plan(via).await;
    let (status, approved) = f.approve_items(other, &delete_levels(), &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{approved}");
    let (status, refused) = f.agent_apply(via, delete_levels(), &plan).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(first_code(&refused), "DESTRUCTIVE_NEEDS_SESSION", "{refused}");
}

/// Kn-dev spec p5/15 C10: a PAT apply still uses any admitted approver's approval (spec p2/31
/// R50), unchanged.
#[sqlx::test(migrations = false)]
async fn a_pat_apply_keeps_any_approval(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let other =
        f.h.user(&f.h.b, "approver@tenant-b.example.com", "System Administrator")
            .await;
    let plan = f.agent_delete_plan(via).await;
    let (status, approved) = f.approve_items(other, &delete_levels(), &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{approved}");
    let body = config_document("config-applies", bound(delete_levels(), &plan));
    let (status, applied) = super::apply_prereqs::pat(
        &f.h,
        Method::POST,
        &f.config_path("applies"),
        &f.h.b,
        f.h.b.admin,
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
}

/// Kn-dev spec p5/15 C11: a delegated merge plan compares the types it names, so the in-tree
/// grant rows its meet cannot read do not refuse it; naming one does.
#[sqlx::test(migrations = false)]
async fn a_delegated_merge_plan_ignores_unreadable_unnamed_types(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let (status, plan) = f.agent_plan(via, json!({"items": [picklist("levels")]})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    // A grant row of the tenant's own: a delete the engine allows, which the meet cannot read.
    f.h.on_profile(&f.h.b, "Agents", &["VIEW_SETUP"]).await;
    let named = json!({"deletes": [{"type": "profile-system-permissions", "key": "Agents:VIEW_SETUP"}]});
    let (status, refused) = f.agent_plan(via, named).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
}

/// A module that may use `delegated` for a caller, as module `id`.
fn acting_as(id: &'static str, delegated: Value) -> Version<'static> {
    Version {
        id,
        ..acting(delegated)
    }
}

/// The flow-run launch of `flow`, with `attributes`.
fn launch_of(flow: &str, attributes: Value) -> Value {
    json!({"data": {"type": "flow-runs", "attributes": attributes,
        "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}})
}

/// An active manual flow of tenant b whose run waits `seconds`, then succeeds: its id.
async fn waiting_flow(h: &Harness, name: &str, seconds: u64) -> String {
    let definition = json!({"startAt": "Wait", "states": {
        "Wait": {"type": "wait", "seconds": seconds, "next": "Done"},
        "Done": {"type": "succeed"}}});
    let flow = json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
        "definition": definition, "active": true});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", flow).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// The delegated grant a launch needs (kn-dev spec p5/16 C8): `MANAGE_WORKFLOWS`, and `users`
/// read for the run's identity.
fn launches() -> Value {
    json!({"system": ["MANAGE_WORKFLOWS"], "objects": [{ "collection": "users", "actions": ["read"] }]})
}

/// Kn-dev spec p5/16 C8 (spec p3/11 C13): `approval-requests` declares no permission list, so a
/// delegated submit needs no grant on it: only the record's `edit`, which a submit needs on both
/// sides (spec p3/11 C3 (1)).
#[sqlx::test(migrations = false)]
async fn a_delegated_submit_needs_no_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    widgets(&f.h).await;
    let (_, via) = f
        .acting_install(&acting(json!({
            "objects": [
                { "collection": "users", "actions": ["read"] },
                { "collection": WIDGETS, "actions": ["read", "edit"] }
            ]
        })))
        .await;
    let h = &f.h;
    let admin = h.b.admin;
    h.user(&h.b, "approver@tenant-b.example.com", "System Administrator")
        .await;
    let process = json!({"name": "review", "displayName": "Review", "collection": WIDGETS,
        "steps": [{"name": "review", "approvers": [{"user": "approver@tenant-b.example.com"}]}]});
    let (status, body) = h.post(&h.b, admin, "approval-processes", process).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.post(&h.b, admin, WIDGETS, json!({"label": "one"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let record = resource_id(&body);
    let submit = json!({"data": {"type": "approval-requests", "attributes": {},
        "relationships": {"record": {"data": {"type": WIDGETS, "id": record}}}}});
    let path = api_path(&h.b, "approval-requests");
    let (status, body) = f.delegated(admin, via, Method::POST, &path, Some(submit)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let (status, body) = f
        .delegated(admin, via, Method::GET, &format!("{path}/{id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "the caller reads its request: {body}");
}

/// Kn-dev spec p5/16 C8: a delegated launch needs `MANAGE_WORKFLOWS` on both sides: the
/// delegation side without it is `403`, and so is a caller without it whose delegation side
/// holds it; both holding it launch.
#[sqlx::test(migrations = false)]
async fn a_delegated_launch_needs_manage_workflows_on_both_sides(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, without) = f
        .acting_install(&acting_as(
            "dl-reading",
            json!({"objects": [{ "collection": "users", "actions": ["read"] }]}),
        ))
        .await;
    let (_, with) = f.acting_install(&acting_as("dl-launching", launches())).await;
    let h = &f.h;
    let admin = h.b.admin;
    let flow = waiting_flow(h, "launched", 1).await;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let runs = api_path(&h.b, "flow-runs");
    let (status, body) = f
        .delegated(
            admin,
            without,
            Method::POST,
            &runs,
            Some(launch_of(&flow, json!({"input": {}}))),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the delegation side lacks it: {body}");
    let (status, body) = f
        .delegated(
            member,
            with,
            Method::POST,
            &runs,
            Some(launch_of(&flow, json!({"input": {}}))),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the caller lacks it: {body}");
    let (status, body) = f
        .delegated(
            admin,
            with,
            Method::POST,
            &runs,
            Some(launch_of(&flow, json!({"input": {}}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// Kn-dev spec p5/16 C8: a delegated test run is `403 FORBIDDEN` `meta.reason`
/// `delegatedTestRun` whatever both sides hold; a session's test run starts.
#[sqlx::test(migrations = false)]
async fn a_delegated_test_run_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&acting(launches())).await;
    let h = &f.h;
    let admin = h.b.admin;
    let flow = waiting_flow(h, "tested", 1).await;
    let runs = api_path(&h.b, "flow-runs");
    let test = launch_of(&flow, json!({"input": {}, "test": true}));
    let (status, body) = f.delegated(admin, via, Method::POST, &runs, Some(test.clone())).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], json!("delegatedTestRun"), "{body}");
    let (status, body) = h.call(Method::POST, &runs, &h.b, Some(admin), Some(test)).await;
    assert_eq!(status, StatusCode::CREATED, "a session's test run: {body}");
}

/// Kn-dev spec p5/16 C8: a delegated retry is `403 FORBIDDEN` `meta.reason` `delegatedRetry`
/// whatever both sides hold; a session's retry starts.
#[sqlx::test(migrations = false)]
async fn a_delegated_retry_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&acting(launches())).await;
    let h = &f.h;
    let admin = h.b.admin;
    let failing = json!({"name": "failing", "displayName": "failing", "trigger": {"type": "manual", "config": {}},
        "definition": {"startAt": "Stop", "states": {"Stop": {"type": "fail", "error": "Acme.Failed"}}},
        "active": true});
    let (status, body) = h.post(&h.b, admin, "flows", failing).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let flow = resource_id(&body);
    let runs = api_path(&h.b, "flow-runs");
    let (status, body) = h
        .call(
            Method::POST,
            &runs,
            &h.b,
            Some(admin),
            Some(launch_of(&flow, json!({"input": {}}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = resource_id(&body);
    let (ended_as, body) = ended(h, &run).await;
    assert_eq!(ended_as, "FAILED", "{body}");
    let retry = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
        "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": run}}}}});
    let (status, body) = f.delegated(admin, via, Method::POST, &runs, Some(retry.clone())).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], json!("delegatedRetry"), "{body}");
    let (status, body) = h.call(Method::POST, &runs, &h.b, Some(admin), Some(retry)).await;
    assert_eq!(status, StatusCode::CREATED, "a session's retry: {body}");
}

/// Kn-dev spec p5/16 C8: a delegated cancel stays allowed: it only stops work.
#[sqlx::test(migrations = false)]
async fn a_delegated_cancel_is_allowed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&acting(launches())).await;
    let h = &f.h;
    let admin = h.b.admin;
    let flow = waiting_flow(h, "cancelled", 60).await;
    let runs = api_path(&h.b, "flow-runs");
    let (status, body) = f
        .delegated(
            admin,
            via,
            Method::POST,
            &runs,
            Some(launch_of(&flow, json!({"input": {}}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = resource_id(&body);
    let cancel = json!({"data": {"type": "flow-runs", "id": run, "attributes": {"status": "CANCELLED"}}});
    let (status, body) = f
        .delegated(admin, via, Method::PATCH, &format!("{runs}/{run}"), Some(cancel))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (ended_as, body) = ended(h, &run).await;
    assert_eq!(ended_as, "CANCELLED", "{body}");
}

fn queue_view(name: &str) -> Value {
    json!({"data": {"type": "ui-views", "attributes": {
        "name": name, "displayName": "Queue", "area": "app", "published": true,
        "definition": view_definition("kn.page-header", json!({"title": "Queue"})),
    }}})
}

/// Kn-dev spec p5/01 C11, p8/05 C11: the view admission proves the caller's own profile, so a
/// delegated render is the admission's `404 VIEW_NOT_FOUND` whatever both sides hold; the same
/// caller's session renders it.
#[sqlx::test(migrations = false)]
async fn a_delegated_view_render_is_denied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let h = &f.h;
    let admin = h.b.admin;
    let views = api_path(&h.b, "ui-views");
    let (status, body) = h
        .call(
            Method::POST,
            &views,
            &h.b,
            Some(admin),
            Some(queue_view("acc.agent-queue")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let path = format!("/{}/api/ui-views/acc.agent-queue/render", h.b.slug);
    let (status, body) = f.delegated(admin, via, Method::GET, &path, None).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::NOT_FOUND, "VIEW_NOT_FOUND"),
        "{body}"
    );
    let (status, body) = h.call(Method::GET, &path, &h.b, Some(admin), None).await;
    assert_eq!(status, StatusCode::OK, "a session's render: {body}");
}

/// Kn-dev spec p5/01 C11, p8/05 C11: a delegated view validation is `403 FORBIDDEN` whatever both
/// sides hold; the same caller's session validates.
#[sqlx::test(migrations = false)]
async fn a_delegated_view_validation_is_denied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&config_agent()).await;
    let h = &f.h;
    let admin = h.b.admin;
    let path = format!("/{}/api/ui-view-validations", h.b.slug);
    let body = json!({"data": {"type": "view-validations", "attributes": {
        "definition": view_definition("kn.page-header", json!({"title": "Queue"})),
    }}});
    let (status, refused) = f.delegated(admin, via, Method::POST, &path, Some(body.clone())).await;
    assert_eq!(
        (status, code(&refused)),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{refused}"
    );
    let (status, report) = h.call(Method::POST, &path, &h.b, Some(admin), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "a session's validation: {report}");
}

/// Kn-dev spec p8/06 R8's module: `VIEW_SETUP` in full, `MANAGE_SANDBOXES` and
/// `MANAGE_CONNECTED_APPS` read-only, so only the plan tier stands between it and a write.
fn planner() -> Version<'static> {
    acting(json!({
        "system": ["VIEW_SETUP"],
        "objects": [],
        "readOnlySystem": ["MANAGE_SANDBOXES", "MANAGE_CONNECTED_APPS"],
    }))
}

/// Kn-dev spec p8/06 R8: a delegated request to a plan-tier route is `403
/// OPERATION_NEEDS_APPROVAL` before the handler, `meta.operation` naming it.
#[sqlx::test(migrations = false)]
async fn a_plan_tier_route_is_operation_needs_approval(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&planner()).await;
    let path = format!("/{}/api/admin/sandboxes/{}/archives", f.h.b.slug, Uuid::now_v7());
    let body = json!({"data": {"type": "sandbox-archives"}});
    let (status, answer) = f.delegated(f.h.b.admin, via, Method::POST, &path, Some(body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(
        code(&answer),
        core_authz::agent_tier::OPERATION_NEEDS_APPROVAL,
        "{answer}"
    );
    assert_eq!(answer["errors"][0]["meta"]["operation"], "archiveSandbox", "{answer}");
    let reindex = format!("/{}/api/admin/search-reindexes", f.h.b.slug);
    let (status, answer) = f
        .delegated(
            f.h.b.admin,
            via,
            Method::POST,
            &reindex,
            Some(json!({"data": {"type": "search-reindexes"}})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(
        answer["errors"][0]["meta"]["operation"], "startSearchReindex",
        "{answer}"
    );
}

/// Kn-dev spec p8/06 R8: a delegated write of a collection tagged `agent.write: plan` gets the
/// same refusal with `meta.collection`.
#[sqlx::test(migrations = false)]
async fn a_plan_collection_write_is_operation_needs_approval(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&planner()).await;
    let apps = api_path(&f.h.b, "connected-apps");
    let app = json!({"data": {"type": "connected-apps", "attributes": {"name": "planned-app"}}});
    let (status, answer) = f.delegated(f.h.b.admin, via, Method::POST, &apps, Some(app)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(
        code(&answer),
        core_authz::agent_tier::OPERATION_NEEDS_APPROVAL,
        "{answer}"
    );
    assert_eq!(answer["errors"][0]["meta"]["collection"], "connected-apps", "{answer}");
}

/// Kn-dev spec p8/06 R8's exception: the `expose: config` routes keep p5/15's rules: a delegated
/// config apply or collection definition is decided by the config engine, never refused as plan
/// tier.
#[sqlx::test(migrations = false)]
async fn config_routes_keep_p5_15(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, via) = f.acting_install(&planner()).await;
    let applies = format!("/{}/api/admin/config/applies", f.h.b.slug);
    let apply = json!({"data": {"type": "config-applies", "attributes": {
        "planDigest": "0".repeat(64), "items": []
    }}});
    let definitions = api_path(&f.h.b, "collection-definitions");
    let definition = json!({"data": {"type": "collection-definitions", "attributes": {"name": "planned"}}});
    for (path, body) in [(applies, apply), (definitions, definition)] {
        let (_, answer) = f.delegated(f.h.b.admin, via, Method::POST, &path, Some(body)).await;
        assert_ne!(
            answer["errors"][0]["code"],
            core_authz::agent_tier::OPERATION_NEEDS_APPROVAL,
            "{path}: {answer}"
        );
    }
}

/// Kn-dev spec p8/19 R8: a member's delegated launch needs both sides: R7 for the member's own
/// profile, and `MANAGE_WORKFLOWS` on the delegation side; launchable flows follow the same rule.
#[sqlx::test(migrations = false)]
async fn a_delegated_member_launch_needs_both_sides(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let objects = json!([{ "collection": "users", "actions": ["read"] },
        { "collection": super::flow_launch::QUOTES, "actions": ["read", "edit"] }]);
    let (rep, quote, flow) = super::flow_launch::rep_and_flow(&f.h).await;
    let (_, without) = f
        .acting_install(&acting_as("dl-member-reading", json!({"objects": objects})))
        .await;
    let (_, with) = f
        .acting_install(&acting_as(
            "dl-member-launching",
            json!({"system": ["MANAGE_WORKFLOWS"], "objects": objects}),
        ))
        .await;
    let runs = api_path(&f.h.b, "flow-runs");
    let body = super::flow_launch::World::body(&flow, Some((super::flow_launch::QUOTES, &quote)), json!({"input": {}}));
    let (status, answer) = f.delegated(rep, without, Method::POST, &runs, Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the delegation side lacks it: {answer}");
    let listed = api_path(&f.h.b, "launchable-flows");
    let (status, answer) = f.delegated(rep, without, Method::GET, &listed, None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["data"], json!([]), "{answer}");
    let (status, answer) = f.delegated(rep, with, Method::GET, &listed, None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["data"][0]["id"], json!(flow), "{answer}");
    let (status, answer) = f.delegated(rep, with, Method::POST, &runs, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let run = resource_id(&answer);
    let (status, answer) = f
        .delegated(rep, with, Method::GET, &format!("{runs}/{run}"), None)
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the launcher reads their run through the module: {answer}"
    );
    let (status, answer) = f
        .delegated(rep, without, Method::GET, &format!("{runs}/{run}"), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
}

/// Kn-dev spec p8/19 R8, R13: a member's delegated run records `actorVia` and acts as the member.
#[sqlx::test(migrations = false)]
async fn a_delegated_member_run_records_actor_via(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (rep, quote, flow) = super::flow_launch::rep_and_flow(&f.h).await;
    let objects = json!([{ "collection": "users", "actions": ["read"] },
        { "collection": super::flow_launch::QUOTES, "actions": ["read", "edit"] }]);
    let (_, via) = f
        .acting_install(&acting_as(
            "dl-member-via",
            json!({"system": ["MANAGE_WORKFLOWS"], "objects": objects}),
        ))
        .await;
    let runs = api_path(&f.h.b, "flow-runs");
    let body = super::flow_launch::World::body(&flow, Some((super::flow_launch::QUOTES, &quote)), json!({"input": {}}));
    let (status, answer) = f.delegated(rep, via, Method::POST, &runs, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let run = resource_id(&answer);
    let mut db = f.h.tdb.admin().await;
    let actor: (Option<Uuid>, Option<Uuid>, String) =
        sqlx::query_as("SELECT actor_id, actor_via, actor_source FROM flow_run WHERE tenant_id = $1 AND id = $2")
            .bind(f.h.b.uuid())
            .bind(crate::testing::parse_any(&run).unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(actor, (Some(rep), Some(via), "CALLER".to_owned()));
}

/// The subjects a change of `f`'s tenant b publishes, one subscription for the whole test.
struct Heard(async_nats::Subscriber);

impl Heard {
    /// Waits for the events of earlier changes to end.
    async fn quiet(&mut self) {
        while tokio::time::timeout(std::time::Duration::from_millis(700), self.0.next())
            .await
            .is_ok()
        {}
    }

    /// Fails unless one of `subjects` comes within 15 s.
    async fn hears(&mut self, what: &str, subjects: &[String]) {
        let mut seen = Vec::new();
        let found = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                let subject = self.0.next().await.unwrap().subject.to_string();
                if subjects.contains(&subject) {
                    return;
                }
                seen.push(subject);
            }
        })
        .await;
        assert!(found.is_ok(), "{what}: none of {subjects:?} in {seen:?}");
        self.quiet().await;
    }
}

/// Kn-dev spec p8/37 R11: kn-mcp keeps a caller's catalog, so every change of what the two-sided
/// meet or the served definitions rest on publishes an event kn-mcp drops it on: a grant, a
/// field's visibility, a profile, a collection, a field, the install's own grants and state, an
/// org assignment and a node's status.
#[sqlx::test(migrations = false)]
async fn every_input_of_the_meet_broadcasts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (h, t) = (&f.h, &f.h.b);
    let tenant = t.uuid();
    widgets(h).await;
    let (install, _) = f.acting_install(&acting(json!({"system": ["VIEW_SETUP"]}))).await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let standard = h.profile(t, "Standard User").await;
    // A built-in profile's system permissions never change.
    let (status, body) = h.post(t, t.admin, "profiles", json!({"name": "Field staff"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let staff = resource_id(&body);
    let north = h.region_node(t, "North").await;
    let mut heard = Heard(h.nats.client().subscribe("kn.>").await.unwrap());
    heard.quiet().await;
    let authz = [format!("kn.config.authz-generations.changed.{tenant}")];
    let installs = [format!("kn.config.tenant-modules.changed.{tenant}")];
    let user = [format!("kn.inval.principal.{member}")];

    let collection = h.collection_id(t, WIDGETS).await;
    let (status, body) = h
        .patch(
            t,
            t.admin,
            "collections",
            &collection.to_string(),
            json!({"displayName": "Parts"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    heard.hears("collection", &authz).await;

    let field = json!({"data": {"type": "fields", "attributes": {"name": "size", "fieldType": "STRING"},
        "relationships": {"collectionId": {"data": {"type": "collections", "id": collection}}}}});
    let (status, body) = h
        .call(Method::POST, &api_path(t, "fields"), t, Some(t.admin), Some(field))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let field = resource_id(&body);
    heard.hears("field", &authz).await;

    for (kind, attributes) in [
        (
            "profile-object-permissions",
            json!({"profileId": standard, "collectionId": collection, "canRead": true}),
        ),
        (
            "profile-field-permissions",
            json!({"profileId": standard, "fieldId": field, "visibility": "HIDDEN"}),
        ),
        (
            "profile-system-permissions",
            json!({"profileId": staff, "permissionName": "VIEW_SETUP"}),
        ),
    ] {
        let (status, body) = h.post(t, t.admin, kind, attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{kind}: {body}");
        heard.hears(kind, &authz).await;
        let (status, body) = h.delete(t, t.admin, kind, &resource_id(&body)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{kind}: {body}");
        heard.hears(kind, &authz).await;
    }

    // Another profile for the user, by the user row and by an org assignment.
    let read_only = h.profile(t, "Read Only").await;
    let (status, body) = h
        .patch(
            t,
            t.admin,
            "users",
            &member.to_string(),
            json!({"profileId": read_only}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    heard.hears("the user's profile", &user).await;
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    heard.hears("org assignment", &user).await;

    let node = json!({"data": {"type": "org-nodes", "id": north, "attributes": {"status": "SUSPENDED"}}});
    let path = api_path(t, &format!("org-nodes/{north}"));
    let (status, body) = h.call(Method::PATCH, &path, t, Some(t.admin), Some(node)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    heard
        .hears("node status", &[format!("kn.inval.org-node.{north}")])
        .await;

    // The install's delegated grants (an upgrade) and its switch.
    let wider = Version {
        version: "1.1.0",
        ..acting(json!({"system": ["VIEW_SETUP", "MANAGE_WORKFLOWS"]}))
    };
    let wider = f.stored(&wider).await;
    f.applied(&super::module_installs::upgrade_of(install, &wider), false)
        .await;
    heard.hears("install grants", &installs).await;
    f.settled(install).await;
    heard.quiet().await;
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    heard.hears("install disabled", &installs).await;
}
