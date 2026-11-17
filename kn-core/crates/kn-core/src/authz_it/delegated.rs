//! Kn-dev spec p5/01 on the core process as `serve` wires it, against a real Postgres: a request
//! with `amr` `delegated` is decided two-sided (C11), a delegated token cannot do what no token
//! but a session may (C12), and a delegated write names the module beside the caller (C17).

use super::module_installs::{Fixture, Version};
use super::*;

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
    async fn acting_install(&self, version: &Version<'_>) -> (Uuid, Uuid) {
        let stored = self.stored(version).await;
        let (install, _) = self.install(&stored).await;
        let row = self.settled(install).await;
        assert_eq!(row.status, "active", "{row:?}");
        (install, row.principal)
    }

    /// `path` called for `user` of tenant b with a delegated assertion acting through `via`.
    async fn delegated(
        &self,
        user: Uuid,
        via: Uuid,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let now = jiff::Timestamp::now().as_second();
        let assertion = self.h.running.signer.sign_claims(&json!({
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
    .bind(Uuid::parse_str(&id).unwrap())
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
            .bind(Uuid::parse_str(&run).unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(actor, (Some(admin), Some(via)));
    let written: Vec<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT changed_by, changed_via FROM data_record_version WHERE tenant_id = $1 AND flow_run = $2",
    )
    .bind(f.h.b.uuid())
    .bind(Uuid::parse_str(&run).unwrap())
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
