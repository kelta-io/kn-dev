//! Kn-dev spec p8/10 R4, R5, R8 on the core process as `serve` wires it, against a real Postgres:
//! the agent views admit on the render's proof plus `offeredToAgents`, a delegated request is
//! never a platform admin and never has the setup bit, a view's `requiredPermission` is the
//! caller's own, and a person sees the list their agent sees.

use super::module_installs::{Fixture, Version};
use std::collections::BTreeSet;

use super::*;

const ORDERS: &str = "orders";

/// A module that may act for a caller and read `orders`; it holds no system permission.
fn acting() -> Version<'static> {
    Version {
        id: "av-acting",
        version: "1.0.0",
        files: vec![],
        permissions: json!({ "system": [], "objects": [], "delegated": {
            "objects": [{ "collection": ORDERS, "actions": ["read"] }],
        }}),
    }
}

fn definition(title: &str) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [{
        "kind": "component", "id": "title", "type": "kn.page-header", "componentVersion": "1.0.0",
        "props": {"title": title}, "slots": {}, "events": {},
    }]})
}

impl Harness {
    /// A published `ui-views` row of `tenant`, written by its admin.
    async fn agent_view(&self, tenant: &T, name: &str, extra: Value) -> (StatusCode, Value) {
        let mut attributes = json!({
            "name": name,
            "displayName": format!("View {name}"),
            "published": true,
            "offeredToAgents": true,
            "definition": definition(name),
        });
        for (key, value) in extra.as_object().unwrap() {
            if value.is_null() {
                attributes.as_object_mut().unwrap().remove(key);
            } else {
                attributes[key] = value.clone();
            }
        }
        let body = json!({"data": {"type": "ui-views", "attributes": attributes}});
        let path = format!("/{}/api/ui-views", tenant.slug);
        self.call(Method::POST, &path, tenant, Some(tenant.admin), Some(body))
            .await
    }

    async fn offered(&self, tenant: &T, name: &str, extra: Value) {
        let (status, body) = self.agent_view(tenant, name, extra).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    async fn orders(&self, tenant: &T) {
        let (status, body) = self
            .post(
                tenant,
                tenant.admin,
                "collections",
                json!({"name": ORDERS, "displayName": "Orders"}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

impl Fixture {
    /// Tenant b's admin granted platform admin, as `provision_both` grants tenant a's.
    async fn grant_b_admin(&self) {
        let db = self.h.tdb.db();
        let (_, emitter, _, _, _) = Parts::on(&db).await;
        let mut tx = db.begin_platform("test-grant").await.unwrap();
        let granted = grant_platform_admin(&emitter, &mut tx, self.h.b.id, self.h.b.admin)
            .await
            .unwrap();
        emitter.outbox().commit_platform(tx, granted.pending).await.unwrap();
    }
}

fn path(tenant: &T, rest: &str) -> String {
    format!("/{}/api/{rest}", tenant.slug)
}

fn ids(body: &Value) -> Vec<String> {
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_owned())
        .collect()
}

/// R4: an offered view is admitted exactly when the render admits it; a draft, an inactive, a
/// gated, a foreign view and a setup or watch row offered by SQL all answer the one `404`.
#[sqlx::test(migrations = false)]
async fn admission_is_the_render_proof_plus_offered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    h.offered(&h.a, "agv.open", json!({})).await;
    h.offered(&h.a, "agv.draft", json!({"published": false})).await;
    h.offered(&h.a, "agv.off", json!({"active": false})).await;
    h.offered(&h.a, "agv.gated", json!({"requiredPermission": "MANAGE_USERS"}))
        .await;
    h.offered(&h.b, "agv.foreign", json!({})).await;
    h.offered(&h.a, "agv.setup", json!({"offeredToAgents": false, "area": "setup"}))
        .await;
    h.offered(&h.a, "agv.watch", json!({"offeredToAgents": false})).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE ui_view SET offered_to_agents = true, form_factor = CASE WHEN name = 'agv.watch' THEN 'watch' ELSE form_factor END \
         WHERE tenant_id = $1 AND name IN ('agv.setup', 'agv.watch')",
    )
    .bind(h.a.uuid())
    .execute(&mut admin)
    .await
    .unwrap();

    let (status, open) = h.get(&path(&h.a, "agent-views/agv.open"), &h.a, member).await;
    assert_eq!(status, StatusCode::OK, "{open}");
    assert_eq!(open["data"]["type"], "agent-views");
    let attributes = &open["data"]["attributes"];
    assert_eq!(attributes["definition"], definition("agv.open"));
    assert_eq!(attributes["displayName"], "View agv.open");
    assert_eq!(attributes["area"], "app");
    assert_eq!(attributes["params"], json!([]));
    let (_, rendered) = h.get(&path(&h.a, "ui-views/agv.open/render"), &h.a, member).await;
    assert_eq!(attributes["contentHash"], rendered["data"]["attributes"]["contentHash"]);
    let routes = attributes["routes"].as_array().unwrap();
    assert!(
        routes.iter().any(|route| route["name"] == "core.app.record"),
        "{routes:?}"
    );
    assert!(
        routes.iter().all(|route| route.as_object().unwrap().len() == 2),
        "name and path only: {routes:?}"
    );

    let (status, missing) = h.get(&path(&h.a, "agent-views/agv.missing"), &h.a, member).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["errors"][0]["code"], "VIEW_NOT_FOUND");
    for name in [
        "agv.draft",
        "agv.off",
        "agv.gated",
        "agv.foreign",
        "agv.setup",
        "agv.watch",
    ] {
        let (status, body) = h.get(&path(&h.a, &format!("agent-views/{name}")), &h.a, member).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{name}: {body}");
        assert_eq!(body["errors"][0]["code"], "VIEW_NOT_FOUND", "{name}");
    }
    let (status, list) = h.get(&path(&h.a, "agent-views"), &h.a, member).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(ids(&list), ["agv.open"]);
    assert!(list["data"][0]["attributes"].get("definition").is_none(), "{list}");
    let response = h
        .send(
            Method::GET,
            &path(&h.a, "agent-views/agv.gated"),
            &h.a,
            Some(member),
            None,
        )
        .await;
    assert_eq!(response.headers()["cache-control"], "private, no-store");
}

/// R4: a published view that is not offered renders in the shell and is not an agent view.
#[sqlx::test(migrations = false)]
async fn an_unoffered_view_is_not_found(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.offered(&h.a, "agv.plain", json!({"offeredToAgents": false})).await;
    let (status, _) = h.get(&path(&h.a, "ui-views/agv.plain/render"), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = h.get(&path(&h.a, "agent-views/agv.plain"), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (_, list) = h.get(&path(&h.a, "agent-views"), &h.a, h.a.admin).await;
    assert!(ids(&list).is_empty(), "{list}");
}

/// R4: a portal view opens to a `PORTAL` caller only, never to an `INTERNAL` one (the builder's
/// preview with `VIEW_SETUP` is the shell's, not an agent's).
#[sqlx::test(migrations = false)]
async fn a_portal_view_opens_only_to_a_portal_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.offered(&h.a, "agv.portal", json!({"area": "portal"})).await;
    let portal = h.user(&h.a, "portal@tenant-a.example.com", "Standard User").await;
    h.execute(
        "UPDATE platform_user SET user_type = 'PORTAL' WHERE tenant_id = $1 AND id = $2",
        h.a.uuid(),
        portal,
    )
    .await;
    let one = path(&h.a, "agent-views/agv.portal");
    let (status, body) = h.get(&one, &h.a, portal).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["area"], "portal");
    let (status, _) = h.get(&one, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an INTERNAL admin with VIEW_SETUP");
}

/// R5: `MANAGE_TENANTS` opens a view to a person with the grant, never to their agent.
#[sqlx::test(migrations = false)]
async fn delegated_is_never_platform_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.h.orders(&f.h.b).await;
    let (_, via) = f.acting_install(&acting()).await;
    f.grant_b_admin().await;
    f.h.offered(&f.h.b, "agv.platform", json!({"requiredPermission": "MANAGE_TENANTS"}))
        .await;
    let one = path(&f.h.b, "agent-views/agv.platform");
    let (status, body) = f.h.get(&one, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "the person holds the grant: {body}");
    let (status, body) = f.delegated(f.h.b.admin, via, Method::GET, &one, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["errors"][0]["code"], "VIEW_NOT_FOUND");
}

/// R5: the setup bit is never set for an agent read: a setup view offered by SQL stays unseen, and
/// a view's links hold no setup route, for the admin and for their agent.
#[sqlx::test(migrations = false)]
async fn delegated_setup_bit_is_false(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.h.orders(&f.h.b).await;
    let (_, via) = f.acting_install(&acting()).await;
    f.h.offered(&f.h.b, "agv.home", json!({})).await;
    f.h.offered(&f.h.b, "agv.admin", json!({"offeredToAgents": false, "area": "setup"}))
        .await;
    let mut admin = f.h.tdb.admin().await;
    sqlx::query("UPDATE ui_view SET offered_to_agents = true WHERE tenant_id = $1 AND name = 'agv.admin'")
        .bind(f.h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    let setup = path(&f.h.b, "agent-views/agv.admin");
    assert_eq!(f.h.get(&setup, &f.h.b, f.h.b.admin).await.0, StatusCode::NOT_FOUND);
    let (status, _) = f.delegated(f.h.b.admin, via, Method::GET, &setup, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let home = path(&f.h.b, "agent-views/agv.home");
    let (status, body) = f.delegated(f.h.b.admin, via, Method::GET, &home, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let routes = body["data"]["attributes"]["routes"].as_array().unwrap().clone();
    assert!(!routes.is_empty(), "{body}");
    let (_, manifest) = f.h.get(&path(&f.h.b, "ui/manifest"), &f.h.b, f.h.b.admin).await;
    let setup_routes: BTreeSet<String> = manifest["included"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["type"] == "ui-routes" && item["attributes"]["area"] == "setup")
        .map(|item| item["attributes"]["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(!setup_routes.is_empty(), "the admin's manifest lists setup routes");
    for route in &routes {
        assert!(!setup_routes.contains(route["name"].as_str().unwrap()), "{route}");
    }
}

/// R5: a view's `requiredPermission` is held by the caller's own profile, not the delegation's:
/// the admin's agent opens a `MANAGE_USERS` view the module's profile does not hold, and a
/// member's agent does not.
#[sqlx::test(migrations = false)]
async fn required_permission_is_the_callers_own(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.h.orders(&f.h.b).await;
    let (_, via) = f.acting_install(&acting()).await;
    let member = f.h.user(&f.h.b, "member@tenant-b.example.com", "Standard User").await;
    f.h.offered(&f.h.b, "agv.users", json!({"requiredPermission": "MANAGE_USERS"}))
        .await;
    let one = path(&f.h.b, "agent-views/agv.users");
    let (status, body) = f.delegated(f.h.b.admin, via, Method::GET, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f.delegated(member, via, Method::GET, &one, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// R5: a person and their agent list the same offered views.
#[sqlx::test(migrations = false)]
async fn a_person_sees_the_list_their_agent_sees(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.h.orders(&f.h.b).await;
    let (_, via) = f.acting_install(&acting()).await;
    f.h.offered(&f.h.b, "agv.alpha", json!({"displayName": "Beta board"}))
        .await;
    f.h.offered(&f.h.b, "agv.beta", json!({"displayName": "Alpha board"}))
        .await;
    f.h.offered(&f.h.b, "agv.users", json!({"requiredPermission": "MANAGE_USERS"}))
        .await;
    f.h.offered(&f.h.b, "agv.platform", json!({"requiredPermission": "MANAGE_TENANTS"}))
        .await;
    f.h.offered(&f.h.b, "agv.plain", json!({"offeredToAgents": false}))
        .await;
    let list = path(&f.h.b, "agent-views");
    let (status, own) = f.h.get(&list, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{own}");
    let (status, agent) = f.delegated(f.h.b.admin, via, Method::GET, &list, None).await;
    assert_eq!(status, StatusCode::OK, "{agent}");
    assert_eq!(ids(&own), ids(&agent));
    assert_eq!(
        ids(&own),
        ["agv.beta", "agv.alpha", "agv.users"],
        "sorted by displayName"
    );
    let page = format!("{list}?page[size]=1");
    let (_, first) = f.delegated(f.h.b.admin, via, Method::GET, &page, None).await;
    assert_eq!(ids(&first), ["agv.beta"]);
    let next = first["links"]["next"].as_str().unwrap();
    assert!(next.ends_with("page[after]=agv.beta"), "{next}");
}

/// R8: no assignment answers the default page from `core.app.record`'s params; an assignment of
/// the caller's profile wins over the general one, whether or not its view is offered.
#[sqlx::test(migrations = false)]
async fn record_page_is_the_manifests(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.orders(&h.a).await;
    let page = path(&h.a, "agent-record-pages/orders");
    let (status, body) = h.get(&page, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["page"], "default");
    assert_eq!(attributes["view"], Value::Null);
    assert_eq!(attributes["params"], json!(["id"]));
    let detail = &attributes["definition"]["nodes"][0]["slots"]["children"][0];
    assert_eq!(detail["type"], "kn.record-detail");
    assert_eq!(detail["props"]["collection"], "orders");
    assert_eq!(detail["props"]["id"], json!({"$route": "id"}));
    assert_eq!(detail["props"]["routes"]["detail"], "core.app.record");

    let record = core_authz::agent_views::default_definition("orders", &json!({}), "1.1.0", "1.5.0");
    h.offered(
        &h.a,
        "agv.general",
        json!({"offeredToAgents": false, "definition": record}),
    )
    .await;
    h.offered(
        &h.a,
        "agv.admins",
        json!({"offeredToAgents": false, "definition": record}),
    )
    .await;
    for (name, view, profile) in [
        ("tenant.general", "agv.general", Value::Null),
        ("tenant.admins", "agv.admins", json!("System Administrator")),
    ] {
        let mut row = json!({"name": name, "slot": "detail.page", "collection": "orders",
            "target": {"kind": "view", "ref": view}});
        if !profile.is_null() {
            row["profile"] = profile;
        }
        let (status, body) = h.post(&h.a, h.a.admin, "ui-slot-assignments", row).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (_, body) = h.get(&page, &h.a, h.a.admin).await;
    assert_eq!(body["data"]["attributes"]["page"], "assigned", "{body}");
    assert_eq!(body["data"]["attributes"]["view"], "agv.admins", "{body}");
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let profile = h.profile(&h.a, "Standard User").await;
    let collection = h.collection_id(&h.a, ORDERS).await;
    let object = json!({"profileId": profile, "collectionId": collection, "canRead": true});
    let (status, body) = h.post(&h.a, h.a.admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, body) = h.get(&page, &h.a, member).await;
    assert_eq!(body["data"]["attributes"]["view"], "agv.general", "{body}");

    let (status, body) = h.get(&path(&h.a, "agent-record-pages/users"), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["errors"][0]["code"], "COLLECTION_NOT_FOUND");
    let (status, _) = h.get(&format!("{page}?include=x"), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// R8: a delegated caller's record page follows the record gate's read on the meet: the admin
/// reads `orders` through a held permission (`VIEW_ALL_DATA`, no object grant) and the module
/// grants the read, so their agent gets the page; a collection the module does not grant, or a
/// person who cannot read it, is `404 COLLECTION_NOT_FOUND`.
#[sqlx::test(migrations = false)]
async fn delegated_record_page_reads_on_the_meet(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.h.orders(&f.h.b).await;
    let (status, body) =
        f.h.post(
            &f.h.b,
            f.h.b.admin,
            "collections",
            json!({"name": "invoices", "displayName": "Invoices"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, via) = f.acting_install(&acting()).await;
    let page = path(&f.h.b, "agent-record-pages/orders");
    let (status, body) = f.delegated(f.h.b.admin, via, Method::GET, &page, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["page"], "default", "{body}");

    let other = path(&f.h.b, "agent-record-pages/invoices");
    let (status, body) = f.h.get(&other, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "the person reads it: {body}");
    let (status, body) = f.delegated(f.h.b.admin, via, Method::GET, &other, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the module does not grant it: {body}");
    assert_eq!(body["errors"][0]["code"], "COLLECTION_NOT_FOUND");

    let member = f.h.user(&f.h.b, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = f.delegated(member, via, Method::GET, &page, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the person cannot read it: {body}");
    assert_eq!(body["errors"][0]["code"], "COLLECTION_NOT_FOUND");
}

/// R8 with kn-dev spec p8/10 R17: the record page's related lists are the definition's, served on
/// the meet: the admin reads `lines` and `notes` through a held permission and the module grants
/// `orders` and `lines`, so their agent's `orders` definition lists `lines` and not `notes`.
#[sqlx::test(migrations = false)]
async fn delegated_related_lists_read_on_the_meet(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.h.orders(&f.h.b).await;
    for name in ["lines", "notes"] {
        let fields = json!([{"name": "title", "type": "STRING"},
            {"name": "order", "type": "LOOKUP", "reference": {"collection": ORDERS}}]);
        let (status, body) =
            f.h.call(
                Method::POST,
                &definitions_path(&f.h.b, None),
                &f.h.b,
                Some(f.h.b.admin),
                Some(super::definition(name, fields)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let lines = Version {
        id: "av-acting-lines",
        version: "1.0.0",
        files: vec![],
        permissions: json!({ "system": [], "objects": [], "delegated": {
            "objects": [{ "collection": ORDERS, "actions": ["read"] },
                { "collection": "lines", "actions": ["read"] }],
        }}),
    };
    let (_, via) = f.acting_install(&lines).await;
    let related = |body: &Value| -> Vec<String> {
        body["data"]["attributes"]["relatedLists"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["collection"].as_str().map(str::to_owned))
            .collect()
    };
    let orders = definitions_path(&f.h.b, Some(ORDERS));
    // Kn-dev spec p8/23 R1: a reverse reference is a related list only once the parent names it.
    let (status, body) = f.h.get(&orders, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(related(&body), Vec::<String>::new(), "{body}");
    let id = body["data"]["relationships"]["collection"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, saved) =
        f.h.call(
            Method::PATCH,
            &format!("/{}/api/collections/{id}", f.h.b.slug),
            &f.h.b,
            Some(f.h.b.admin),
            Some(
                json!({"data": {"type": "collections", "id": id, "attributes": {"relatedLists": [
                {"collection": "lines", "field": "order"}, {"collection": "notes", "field": "order"}]}}}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, body) = f.h.get(&orders, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(related(&body), ["lines", "notes"], "{body}");
    let (status, body) = f.delegated(f.h.b.admin, via, Method::GET, &orders, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(related(&body), ["lines"], "{body}");
}

/// R2: a setup or watch view offered is `422 VIEW_NOT_OFFERABLE` at the flag.
#[sqlx::test(migrations = false)]
async fn only_standard_app_or_portal_views_are_offerable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for (name, extra) in [
        ("agv.setup", json!({"area": "setup"})),
        ("agv.watch", json!({"formFactor": "watch"})),
    ] {
        let (status, body) = h.agent_view(&h.a, name, extra).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}: {body}");
        assert_eq!(body["errors"][0]["code"], "VIEW_NOT_OFFERABLE", "{body}");
        assert_eq!(
            body["errors"][0]["source"]["pointer"], "/data/attributes/offeredToAgents",
            "{body}"
        );
    }
}

/// R1: the flag defaults to `false`, and turning it on is a config change like any of the row's:
/// a new version and the row's `ConfigChanged` through the outbox (rule 3).
#[sqlx::test(migrations = false)]
async fn offered_change_publishes_config_changed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.agent_view(&h.a, "agv.flag", json!({"offeredToAgents": null})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["offeredToAgents"], json!(false), "{body}");
    let id = resource_id(&body);
    let mut admin = h.tdb.admin().await;
    let count = "SELECT count(*) FROM outbox WHERE tenant_id = $1 AND kind LIKE 'kn.config.%' \
         AND convert_from(payload, 'UTF8') LIKE '%ui-views%'";
    let before: i64 = sqlx::query_scalar(count)
        .bind(h.a.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let (status, body) = h
        .patch(&h.a, h.a.admin, "ui-views", &id, json!({"offeredToAgents": true}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after: i64 = sqlx::query_scalar(count)
        .bind(h.a.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(after, before + 1, "one ConfigChanged for the row");
    let (status, _) = h.get(&path(&h.a, "agent-views/agv.flag"), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK);
}
