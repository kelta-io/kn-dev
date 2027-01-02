//! Kn-dev spec p9/08 (node settings and branding) on the core process as `serve` wires it: node
//! values through the settings API (R2, R3), the guards that keep what a node value holds (R3,
//! R4), the caller's node path (R10, C4), and the internal reads at a node: the sign-in data
//! (R14), the template brand (R18) and the effective values (R21). The internal reads are tests
//! of `crate::internal_it` under the spec's names; their bodies are here, beside the fixture.

use kn_service::assertion::Binding;

use super::*;

/// A key of the tenant and org-node scopes (default `null`).
const BRAND: &str = "ui.brand.name";
/// A key of the tenant, org-node and profile scopes that names a `ui-themes` row.
const THEME: &str = "ui.theme.active";
/// A key of the tenant, org-node and profile scopes that names a `ui-routes` row.
const HOME: &str = "ui.home.route";
/// A key of the tenant and org-node scopes (default `null`).
const SET: &str = "ui.messages.set";
/// A key without the org-node scope.
const PAGE: &str = "query.page-size.default";
/// A label row the sign-in data carries for the packaged password method.
const LABEL: &str = "label.auth-methods.password.label";

fn link(kind: &str, id: Uuid) -> Value {
    json!({"data": {"type": kind, "id": id}})
}

/// An admin API create of `key` at `node`.
fn at_node(key: &str, node: Uuid, value: Value) -> Value {
    json!({"data": {"type": "setting-values",
        "attributes": {"scope": "org-node", "key": key, "value": value},
        "relationships": {"orgNodeId": link("org-nodes", node)}}})
}

/// An admin API create of `key` at the tenant.
fn at_tenant(key: &str, value: Value) -> Value {
    json!({"data": {"type": "setting-values", "attributes": {"scope": "tenant", "key": key, "value": value}}})
}

/// An admin API create of `key` at `profile`.
fn at_profile(key: &str, profile: Uuid, value: Value) -> Value {
    json!({"data": {"type": "setting-values",
        "attributes": {"scope": "profile", "key": key, "value": value},
        "relationships": {"profileId": link("profiles", profile)}}})
}

fn id_in(body: &Value) -> Uuid {
    crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap()
}

fn pointer(body: &Value) -> &str {
    body["errors"][0]["source"]["pointer"].as_str().unwrap_or_default()
}

/// The tokens of the theme examples.
pub(super) fn tokens() -> Value {
    core_model::protocol::schema(core_metadata::theme::TOKENS_SCHEMA_ID)
        .unwrap()
        .document["examples"][0]
        .clone()
}

impl Harness {
    /// `POST /api/admin/setting-values` as `tenant`'s admin.
    async fn put_value(&self, tenant: &T, body: Value) -> (StatusCode, Value) {
        self.call(
            Method::POST,
            &admin_path(tenant, "setting-values"),
            tenant,
            Some(tenant.admin),
            Some(body),
        )
        .await
    }

    /// [`Self::put_value`], which creates: the value's id.
    async fn value(&self, tenant: &T, body: Value) -> Uuid {
        let (status, answer) = self.put_value(tenant, body).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        id_in(&answer)
    }

    /// `DELETE /api/admin/setting-values/{id}` as `tenant`'s admin.
    async fn drop_value(&self, tenant: &T, id: Uuid) {
        let path = admin_path(tenant, &format!("setting-values/{id}"));
        let (status, body) = self.call(Method::DELETE, &path, tenant, Some(tenant.admin), None).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    /// A `site` node named `name` under the region `parent` (the type made on first use).
    async fn site_node(&self, tenant: &T, parent: Uuid, name: &str) -> Uuid {
        let (status, body) = self
            .get(
                &api_path(tenant, "org-node-types?filter[name]=site"),
                tenant,
                tenant.admin,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["data"].as_array().is_none_or(Vec::is_empty) {
            let kind = json!({"name": "site", "displayName": "Site", "allowedParents": ["region"]});
            let (status, body) = self.post(tenant, tenant.admin, "org-node-types", kind).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let node = json!({"data": {"type": "org-nodes",
            "attributes": {"name": name, "nodeType": "site"},
            "relationships": {"parent": link("org-nodes", parent)}}});
        let (status, body) = self
            .call(
                Method::POST,
                &api_path(tenant, "org-nodes"),
                tenant,
                Some(tenant.admin),
                Some(node),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        id_in(&body)
    }

    /// A Standard User of `tenant` assigned at `node`, and the binding to that assignment.
    async fn member_at(&self, tenant: &T, email: &str, node: Uuid) -> (Uuid, Binding) {
        let member = self.user(tenant, email, "Standard User").await;
        let standard = self.profile(tenant, "Standard User").await;
        let (status, body) = self.assign(tenant, tenant.admin, member, node, standard).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let binding = Binding {
            node,
            assignment: id_in(&body),
        };
        (member, binding)
    }

    /// A `ui-themes` row named `name` with `logo`: its id.
    async fn theme(&self, tenant: &T, name: &str, logo: Value) -> String {
        let row = json!({"name": name, "displayName": name, "tokens": tokens(), "logo": logo});
        let (status, body) = self.post(tenant, tenant.admin, "ui-themes", row).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    }

    /// `GET /api/me/settings/{key}` as `user`, bound to `binding` (the default, root binding when
    /// `None`): the resource's attributes, and the whole answer.
    async fn my_setting(&self, tenant: &T, user: Uuid, binding: Option<Binding>, key: &str) -> (Value, Value) {
        let path = me(tenant, &format!("settings/{key}"));
        let (status, body) = match binding {
            Some(binding) => self.call_bound(binding, Method::GET, &path, tenant, user, None).await,
            None => self.get(&path, tenant, user).await,
        };
        assert_eq!(status, StatusCode::OK, "{body}");
        (body["data"]["attributes"].clone(), body)
    }

    /// `GET /api/admin/settings/{key}?orgNodeId=` as `tenant`'s admin: the resource's attributes.
    async fn preview(&self, tenant: &T, key: &str, node: Uuid) -> Value {
        let path = admin_path(tenant, &format!("settings/{key}?orgNodeId={node}"));
        let (status, body) = self.get(&path, tenant, tenant.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"].clone()
    }

    /// The `org_node_id` of the stored value `id`, read as the superuser.
    async fn node_of_value(&self, id: Uuid) -> Option<Uuid> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT org_node_id FROM setting_value WHERE id = $1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

// --- Writes (R2, R3, R22) ---

/// R2, R3, R22: a node value names one node of the caller's tenant below the root, through the
/// admin API and the generic records route; the relationship is required for the scope and
/// refused for any other; a key without the scope is refused. Nothing is written.
#[sqlx::test(migrations = false)]
async fn a_node_value_names_one_node_below_the_root(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let foreign = h.region_node(&h.b, "Elsewhere").await;
    const NODE: &str = "/data/relationships/orgNodeId";

    let (status, body) = h.put_value(t, at_node(BRAND, t.uuid(), json!("Root"))).await;
    assert_eq!(
        (status, code(&body), pointer(&body)),
        (StatusCode::BAD_REQUEST, "orgNodeIsRoot", NODE),
        "R2: {body}"
    );
    for node in [Uuid::now_v7(), foreign] {
        let (status, body) = h.put_value(t, at_node(BRAND, node, json!("Elsewhere"))).await;
        assert_eq!(
            (status, code(&body), pointer(&body)),
            (StatusCode::BAD_REQUEST, "enum", NODE),
            "R3, R22: {body}"
        );
    }
    let bare = json!({"data": {"type": "setting-values",
        "attributes": {"scope": "org-node", "key": BRAND, "value": "North"}}});
    let (status, body) = h.put_value(t, bare).await;
    assert_eq!(
        (status, code(&body), pointer(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", NODE),
        "{body}"
    );
    let mut named = at_tenant(BRAND, json!("Acme"));
    named["data"]["relationships"] = json!({"orgNodeId": link("org-nodes", north)});
    let (status, body) = h.put_value(t, named).await;
    assert_eq!(
        (status, code(&body), pointer(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", NODE),
        "{body}"
    );
    let (status, body) = h.put_value(t, at_node(PAGE, north, json!(30))).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "SCOPE_NOT_ALLOWED"),
        "{body}"
    );
    // The records route runs the same checks in the `setting-values` validator.
    let generic = api_path(t, "setting-values");
    for node in [t.uuid(), foreign] {
        let (status, body) = h
            .call(
                Method::POST,
                &generic,
                t,
                Some(t.admin),
                Some(at_node(BRAND, node, json!("Elsewhere"))),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (status, body) = h
        .call(
            Method::POST,
            &generic,
            t,
            Some(t.admin),
            Some(at_node(BRAND, t.uuid(), json!("Root"))),
        )
        .await;
    assert!(body["errors"].to_string().contains("orgNodeIsRoot"), "{status} {body}");
    assert_eq!(
        h.count(
            "SELECT count(*) FROM setting_value WHERE tenant_id = $1 AND org_node_id IS NOT NULL",
            t
        )
        .await,
        0
    );

    let (status, body) = h.put_value(t, at_node(BRAND, north, json!("North Acme"))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["scope"], json!("org-node"), "{body}");
    assert_eq!(
        body["data"]["relationships"]["orgNodeId"]["data"],
        json!({"type": "org-nodes", "id": north.to_string()}),
        "{body}"
    );
}

/// R3: one value per `(key, node)`: a second at the node is today's `409 CONFLICT` with
/// `meta.id`; another node and the tenant hold their own, through either write route.
#[sqlx::test(migrations = false)]
async fn a_second_value_at_the_node_conflicts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let south = h.region_node(t, "South").await;
    let first = h.value(t, at_node(BRAND, north, json!("North Acme"))).await;
    let (status, body) = h.put_value(t, at_node(BRAND, north, json!("Again"))).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "CONFLICT"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["id"], json!(first.to_string()), "{body}");

    let south_value = h.value(t, at_node(BRAND, south, json!("South Acme"))).await;
    let tenant_value = h.value(t, at_tenant(BRAND, json!("Acme"))).await;
    assert_eq!(h.node_of_value(first).await, Some(north));
    assert_eq!(h.node_of_value(south_value).await, Some(south));
    assert_eq!(h.node_of_value(tenant_value).await, None);

    // The records route: a second value at North is refused; a third node takes its own.
    let generic = api_path(t, "setting-values");
    let (status, body) = h
        .call(
            Method::POST,
            &generic,
            t,
            Some(t.admin),
            Some(at_node(BRAND, north, json!("Again"))),
        )
        .await;
    // The records route answers a duplicate at any scope (the tenant's too) `500`, not `409`: a
    // gap of the generic route, not of the node scope. The row is still refused.
    assert!(!status.is_success(), "{body}");
    let east = h.region_node(t, "East").await;
    let (status, body) = h
        .call(
            Method::POST,
            &generic,
            t,
            Some(t.admin),
            Some(at_node(BRAND, east, json!("East Acme"))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        h.count(
            "SELECT count(*) FROM setting_value WHERE tenant_id = $1 AND key = 'ui.brand.name'",
            t
        )
        .await,
        4
    );
}

/// R3: `orgNodeId` is immutable: the records route refuses a change; the admin API changes only
/// the value, and the row keeps its node.
#[sqlx::test(migrations = false)]
async fn org_node_id_is_immutable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let south = h.region_node(t, "South").await;
    let id = h.value(t, at_node(BRAND, north, json!("North Acme"))).await;

    let moved = json!({"data": {"type": "setting-values", "id": id,
        "relationships": {"orgNodeId": link("org-nodes", south)}}});
    let path = api_path(t, &format!("setting-values/{id}"));
    let (status, body) = h.call(Method::PATCH, &path, t, Some(t.admin), Some(moved)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["errors"].to_string().contains("immutable"), "{body}");
    assert_eq!(h.node_of_value(id).await, Some(north));

    let renamed = json!({"data": {"type": "setting-values", "id": id,
        "attributes": {"value": "North Acme Renamed"},
        "relationships": {"orgNodeId": link("org-nodes", south)}}});
    let admin = admin_path(t, &format!("setting-values/{id}"));
    let (status, body) = h.call(Method::PATCH, &admin, t, Some(t.admin), Some(renamed)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["relationships"]["orgNodeId"]["data"]["id"],
        json!(north.to_string()),
        "{body}"
    );
    assert_eq!(body["data"]["attributes"]["value"], json!("North Acme Renamed"));
    assert_eq!(h.node_of_value(id).await, Some(north));
}

/// R3: a `ui-routes` row a node value names (`ui.home.route`, `x-kn-ref` `restrict`) is checked on
/// write and is not deleted while the value names it: `409 IN_USE` with the value at `/value`.
#[sqlx::test(migrations = false)]
async fn a_route_a_node_value_names_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let route = json!({"name": "tenant.home", "path": "/home-2", "area": "app", "chrome": "app",
                       "target": {"kind": "component", "ref": "shell.app-home"}});
    let (status, body) = h.post(t, t.admin, "ui-routes", route).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let route = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.put_value(t, at_node(HOME, north, json!("tenant.nowhere"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a route that does not exist: {body}");
    let value = h.value(t, at_node(HOME, north, json!("tenant.home"))).await;

    let (status, body) = h.delete(t, t.admin, "ui-routes", &route).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["dependantCount"], json!(1), "{body}");
    assert_eq!(
        body["errors"][0]["meta"]["dependants"],
        json!([{"type": "setting-values", "key": value.to_string(), "path": "/value"}]),
        "{body}"
    );
    // Tenant B's delete guard reads its own values only.
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "ui-routes",
            json!({"name": "tenant.home", "path": "/home-2",
        "area": "app", "chrome": "app", "target": {"kind": "component", "ref": "shell.app-home"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let other = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.delete(&h.b, h.b.admin, "ui-routes", &other).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    h.drop_value(t, value).await;
    let (status, body) = h.delete(t, t.admin, "ui-routes", &route).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// R3: a `ui-themes` row a node value names (`ui.theme.active`) is not deleted while the value
/// names it.
#[sqlx::test(migrations = false)]
async fn a_theme_a_node_value_names_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let theme = h.theme(t, "north-look", Value::Null).await;
    let (status, body) = h.put_value(t, at_node(THEME, north, json!("no-such-look"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a theme that does not exist: {body}");
    let value = h.value(t, at_node(THEME, north, json!("north-look"))).await;

    let (status, body) = h.delete(t, t.admin, "ui-themes", &theme).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    assert_eq!(
        body["errors"][0]["meta"]["dependants"],
        json!([{"type": "setting-values", "key": value.to_string(), "path": "/value"}]),
        "{body}"
    );
    h.drop_value(t, value).await;
    let (status, body) = h.delete(t, t.admin, "ui-themes", &theme).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// R4: a node that has values is not deleted (`409 IN_USE`, each value at `/orgNodeId`); once its
/// values are gone, it is.
#[sqlx::test(migrations = false)]
async fn a_node_with_values_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let brand = h.value(t, at_node(BRAND, north, json!("North Acme"))).await;
    let set = h.value(t, at_node(SET, north, json!("north"))).await;

    let (status, body) = h.delete(t, t.admin, "org-nodes", &north.to_string()).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["dependantCount"], json!(2), "{body}");
    let mut dependants = body["errors"][0]["meta"]["dependants"].as_array().unwrap().clone();
    dependants.sort_by_key(|d| d["key"].as_str().unwrap().to_owned());
    let mut expected: Vec<Value> = [brand, set]
        .iter()
        .map(|id| json!({"type": "setting-values", "key": id.to_string(), "path": "/orgNodeId"}))
        .collect();
    expected.sort_by_key(|d| d["key"].as_str().unwrap().to_owned());
    assert_eq!(dependants, expected, "{body}");
    assert_eq!(
        h.count(
            "SELECT count(*) FROM org_node WHERE tenant_id = $1 AND name = 'North'",
            t
        )
        .await,
        1
    );

    h.drop_value(t, brand).await;
    h.drop_value(t, set).await;
    let (status, body) = h.delete(t, t.admin, "org-nodes", &north.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

// --- The caller's node path (R10, C4) ---

/// R10, C4: a root binding resolves no node value: the tenant's value applies, as today, for a
/// user who also holds an assignment at a node with values.
#[sqlx::test(migrations = false)]
async fn a_root_binding_reads_no_path(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    h.value(t, at_tenant(BRAND, json!("Acme"))).await;
    h.value(t, at_node(BRAND, north, json!("North Acme"))).await;
    let (member, at_north) = h.member_at(t, "member@tenant-a.example.com", north).await;

    for user in [member, t.admin] {
        let (attributes, _) = h.my_setting(t, user, None, BRAND).await;
        assert_eq!(attributes["value"], json!("Acme"), "{attributes}");
        assert_eq!(
            attributes["source"],
            json!({"scope": "tenant", "scopeId": t.uuid().to_string()}),
            "{attributes}"
        );
    }
    let (attributes, _) = h.my_setting(t, member, Some(at_north), BRAND).await;
    assert_eq!(attributes["value"], json!("North Acme"), "{attributes}");
}

/// R1, R10, C4: the path is the bound node and its ancestors below the root, nearest first: a
/// node inherits its parent's value until it holds its own. The read itself
/// (`core_settings::nodes::path_in`) answers nearest first without the root, empty for the root,
/// and nothing for a node of no tenant's or another tenant's.
#[sqlx::test(migrations = false)]
async fn the_path_is_nearest_first_without_the_root(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let north_east = h.site_node(t, north, "North-East").await;
    let foreign = h.region_node(&h.b, "Elsewhere").await;
    h.value(t, at_tenant(BRAND, json!("Acme"))).await;
    h.value(t, at_node(BRAND, north, json!("North Acme"))).await;
    let (member, at_ne) = h.member_at(t, "member@tenant-a.example.com", north_east).await;

    let (attributes, _) = h.my_setting(t, member, Some(at_ne), BRAND).await;
    assert_eq!(attributes["value"], json!("North Acme"), "inherited: {attributes}");
    h.value(t, at_node(BRAND, north_east, json!("North-East Acme"))).await;
    let (attributes, _) = h.my_setting(t, member, Some(at_ne), BRAND).await;
    assert_eq!(
        attributes["value"],
        json!("North-East Acme"),
        "the nearest wins: {attributes}"
    );

    let scope = h.scope(t).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    for (node, expected) in [
        (north_east, Some(vec![north_east, north])),
        (north, Some(vec![north])),
        (t.uuid(), Some(Vec::new())),
        (foreign, None),
        (Uuid::now_v7(), None),
    ] {
        assert_eq!(
            core_settings::nodes::path_in(&mut tx, node).await.unwrap(),
            expected,
            "{node}"
        );
    }
    tx.rollback().await.unwrap();
}

/// R10: on `/api/me/**` a value from a node reports `{scope: "org-node"}` without `scopeId`, in
/// the list and in one key's read, so a caller never learns an ancestor's id; the admin preview
/// names the node.
#[sqlx::test(migrations = false)]
async fn me_hides_the_node_scope_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let north_east = h.site_node(t, north, "North-East").await;
    h.value(t, at_node(BRAND, north, json!("North Acme"))).await;
    let (member, at_ne) = h.member_at(t, "member@tenant-a.example.com", north_east).await;

    let (attributes, body) = h.my_setting(t, member, Some(at_ne), BRAND).await;
    assert_eq!(attributes["value"], json!("North Acme"), "{body}");
    assert_eq!(attributes["source"], json!({"scope": "org-node"}), "{body}");
    assert!(!body.to_string().contains(&north.to_string()), "{body}");

    let (status, list) = h
        .call_bound(at_ne, Method::GET, &me(t, "settings"), t, member, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let item = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == BRAND)
        .unwrap_or_else(|| panic!("{list}"));
    assert_eq!(item["attributes"]["source"], json!({"scope": "org-node"}), "{item}");
    assert!(!list.to_string().contains(&north.to_string()), "{list}");
}

/// R5: `GET /api/admin/settings/{key}?orgNodeId=` answers the effective value at the node, its
/// source naming the node, and a `chain` with one `org-node` entry per node of the path, nearest
/// first, between profile and tenant; the root shows none; a node of no tenant's or another
/// tenant's is `400 INVALID_QUERY` at `orgNodeId`.
#[sqlx::test(migrations = false)]
async fn the_preview_lists_the_node_chain(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let north_east = h.site_node(t, north, "North-East").await;
    let foreign = h.region_node(&h.b, "Elsewhere").await;
    h.value(t, at_tenant(BRAND, json!("Acme"))).await;
    h.value(t, at_node(BRAND, north, json!("North Acme"))).await;
    h.value(t, at_node(BRAND, north_east, json!("North-East Acme"))).await;

    let preview = h.preview(t, BRAND, north).await;
    assert_eq!(preview["value"], json!("North Acme"), "{preview}");
    assert_eq!(
        preview["source"],
        json!({"scope": "org-node", "scopeId": north.to_string()}),
        "{preview}"
    );
    let preview = h.preview(t, BRAND, north_east).await;
    let chain: Vec<(String, Option<String>)> = preview["chain"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["scope"] == "org-node" || e["scope"] == "tenant")
        .map(|e| {
            (
                e["scope"].as_str().unwrap().to_owned(),
                e["scopeId"].as_str().map(str::to_owned),
            )
        })
        .collect();
    assert_eq!(
        chain,
        [
            ("org-node".to_owned(), Some(north_east.to_string())),
            ("org-node".to_owned(), Some(north.to_string())),
            ("tenant".to_owned(), Some(t.uuid().to_string())),
        ],
        "{preview}"
    );
    let at_root = h.preview(t, BRAND, t.uuid()).await;
    assert!(
        at_root["chain"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["scope"] != "org-node"),
        "{at_root}"
    );

    for node in [Uuid::now_v7(), foreign] {
        let path = admin_path(t, &format!("settings/{BRAND}?orgNodeId={node}"));
        let (status, body) = h.get(&path, t, t.admin).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
            "{body}"
        );
        assert_eq!(body["errors"][0]["source"]["parameter"], json!("orgNodeId"), "{body}");
    }
}

// --- Internal reads at a node (R14, R18, R21): bodies of `crate::internal_it`'s tests ---

/// Tenant `a` branded at the tenant (`tenant-look`, "Acme"), on the System Administrator profile
/// (`profile-look`) and at North (`north-look`, "North Acme", the message set `north`), with a
/// base and a `north` row of [`LABEL`] in `en`; North-East below North holds no values. Images
/// are allowed from `https://cdn.example.com`: (north, north-east).
pub(super) async fn branded(h: &Harness) -> (Uuid, Uuid) {
    let t = &h.a;
    for name in ["tenant", "north", "profile"] {
        let logo = json!({"light": format!("https://cdn.example.com/{name}.svg")});
        h.theme(t, &format!("{name}-look"), logo).await;
    }
    let north = h.region_node(t, "North").await;
    let north_east = h.site_node(t, north, "North-East").await;
    let profile = h.profile(t, "System Administrator").await;
    for body in [
        at_tenant(THEME, json!("tenant-look")),
        at_tenant(BRAND, json!("Acme")),
        at_profile(THEME, profile, json!("profile-look")),
        at_node(THEME, north, json!("north-look")),
        at_node(BRAND, north, json!("North Acme")),
        at_node(SET, north, json!("north")),
    ] {
        h.value(t, body).await;
    }
    for row in [
        json!({"key": LABEL, "locale": "en", "area": "app", "text": "Password"}),
        json!({"key": LABEL, "locale": "en", "area": "app", "text": "North password", "messageSet": "north"}),
    ] {
        let (status, body) = h.post(t, t.admin, "ui-messages", row).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    (north, north_east)
}

pub(super) const IMAGES: &[(&str, &str)] = &[("edge.image-origins", "[\"https://cdn.example.com\"]")];

fn sign_in_path(tenant: Uuid, query: &str) -> String {
    format!("/internal/identity/sign-in/{tenant}?locales=en{query}")
}

/// R14, C11: the sign-in data at a node: the theme, the brand name and the copy of the node's
/// path and the tenant, never a profile's; the methods are the tenant's; the answer names the node.
pub(crate) async fn sign_in_at_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, IMAGES).await;
    let (_, north_east) = branded(&h).await;
    let tenant = h.a.uuid();

    let (status, root) = h
        .internal(Method::GET, &sign_in_path(tenant, ""), Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{root}");
    assert_eq!(root["orgNodeId"], Value::Null, "{root}");
    assert_eq!(root["brandName"], json!("Acme"), "{root}");
    assert_eq!(root["theme"]["name"], json!("tenant-look"), "{root}");
    assert_eq!(root["messages"][LABEL], json!("Password"), "{root}");

    let response = h
        .http
        .get(h.running.url(&sign_in_path(tenant, &format!("&orgNode={north_east}"))))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let (status, node) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{node}");
    assert_eq!(node["orgNodeId"], json!(north_east), "{node}");
    assert_eq!(node["brandName"], json!("North Acme"), "{node}");
    assert_eq!(node["theme"]["name"], json!("north-look"), "not the profile's: {node}");
    assert_eq!(
        node["theme"]["logo"],
        json!({"light": "https://cdn.example.com/north.svg"}),
        "{node}"
    );
    assert_eq!(node["messages"][LABEL], json!("North password"), "{node}");
    assert_eq!(node["methods"], root["methods"], "the tenant's methods at any node");
    assert_eq!(node["tenantId"], root["tenantId"]);
}

/// R14, R22, C11: an `orgNode` that names no node of the tenant (none, another tenant's) or the
/// root answers the root's data, never an error; a malformed one is `400`.
pub(crate) async fn sign_in_at_an_unknown_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, IMAGES).await;
    branded(&h).await;
    let tenant = h.a.uuid();
    let foreign = h.region_node(&h.b, "Elsewhere").await;
    let (_, root) = h
        .internal(Method::GET, &sign_in_path(tenant, ""), Some(TOKEN), None)
        .await;
    for node in [Uuid::now_v7(), foreign, tenant] {
        let (status, data) = h
            .internal(
                Method::GET,
                &sign_in_path(tenant, &format!("&orgNode={node}")),
                Some(TOKEN),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{node}: {data}");
        assert_eq!(data, root, "{node}");
    }
    assert_eq!(root["orgNodeId"], Value::Null);
    assert_eq!(root["brandName"], json!("Acme"));
    for query in ["&orgNode=north", &format!("&orgNode={tenant}&orgNode={tenant}")] {
        let (status, _) = h
            .internal(Method::GET, &sign_in_path(tenant, query), Some(TOKEN), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
    }
}

/// R18, C11: the template variants' `brand` at a node: the logo and colour of the node's
/// effective theme and its brand name; the root and an unknown node answer the tenant's.
pub(crate) async fn template_brand_at_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, IMAGES).await;
    let (_, north_east) = branded(&h).await;
    let path = |query: &str| {
        format!(
            "/internal/message-templates/{}/user.invite?locales=en{query}",
            h.a.uuid()
        )
    };

    let (status, root) = h.internal(Method::GET, &path(""), Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{root}");
    assert_eq!(
        root["brand"]["logoUrl"],
        json!("https://cdn.example.com/tenant.svg"),
        "{root}"
    );
    assert_eq!(root["brand"]["name"], json!("Acme"), "{root}");

    let (status, node) = h
        .internal(Method::GET, &path(&format!("&orgNode={north_east}")), Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{node}");
    assert_eq!(
        node["brand"]["logoUrl"],
        json!("https://cdn.example.com/north.svg"),
        "{node}"
    );
    assert_eq!(node["brand"]["name"], json!("North Acme"), "{node}");
    assert_eq!(node["brand"]["primaryColor"], root["brand"]["primaryColor"], "{node}");
    assert_eq!(
        node["variants"], root["variants"],
        "the template text is the tenant's (C13)"
    );

    let (status, unknown) = h
        .internal(
            Method::GET,
            &path(&format!("&orgNode={}", Uuid::now_v7())),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{unknown}");
    assert_eq!(unknown["brand"], root["brand"], "{unknown}");
    let (status, _) = h
        .internal(Method::GET, &path("&orgNode=north"), Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

fn effective_path(tenant: Uuid, node: Option<Uuid>, keys: &[&str]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    if let Some(node) = node {
        query.append_pair("orgNode", &node.to_string());
    }
    for key in keys {
        query.append_pair("key", key);
    }
    format!("/internal/settings/effective/{tenant}?{}", query.finish())
}

/// R21: each key's effective value and source at the tenant and the node's path, never a
/// profile's; the answer names the node, is `no-store`, and needs the internal token.
pub(crate) async fn effective_at_a_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let north_east = h.site_node(t, north, "North-East").await;
    h.theme(t, "profile-look", Value::Null).await;
    let profile = h.profile(t, "System Administrator").await;
    for body in [
        at_tenant(BRAND, json!("Acme")),
        at_node(BRAND, north, json!("North Acme")),
        at_node(SET, north_east, json!("north-east")),
        at_profile(THEME, profile, json!("profile-look")),
    ] {
        h.value(t, body).await;
    }
    let path = effective_path(t.uuid(), Some(north_east), &[BRAND, SET, THEME, HOME]);
    let response = h
        .http
        .get(h.running.url(&path))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"tenantId": t.uuid(), "orgNodeId": north_east, "settings": {
            BRAND: {"value": "North Acme", "source": {"scope": "org-node", "scopeId": north.to_string()}},
            SET: {"value": "north-east", "source": {"scope": "org-node", "scopeId": north_east.to_string()}},
            THEME: {"value": null, "source": {"scope": "default"}},
            HOME: {"value": null, "source": {"scope": "default"}},
        }})
    );
    for token in [None, Some("wrong")] {
        let (status, _) = h.internal(Method::GET, &path, token, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}

/// R21, R22, C11: a node of no tenant's, another tenant's, the root's id or no node answer the
/// root (`orgNodeId: null`); an unknown tenant is `404`, a malformed node `400`.
pub(crate) async fn effective_at_an_unknown_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let foreign = h.region_node(&h.b, "Elsewhere").await;
    h.value(t, at_tenant(BRAND, json!("Acme"))).await;
    h.value(t, at_node(BRAND, north, json!("North Acme"))).await;
    let root = json!({"tenantId": t.uuid(), "orgNodeId": null, "settings": {
        BRAND: {"value": "Acme", "source": {"scope": "tenant", "scopeId": t.uuid().to_string()}}}});
    for node in [Some(Uuid::now_v7()), Some(foreign), Some(t.uuid()), None] {
        let (status, body) = h
            .internal(
                Method::GET,
                &effective_path(t.uuid(), node, &[BRAND]),
                Some(TOKEN),
                None,
            )
            .await;
        assert_eq!((status, &body), (StatusCode::OK, &root), "{node:?}");
    }
    // Tenant B never reads A's node values through A's node.
    let (status, body) = h
        .internal(
            Method::GET,
            &effective_path(h.b.uuid(), Some(north), &[BRAND]),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["orgNodeId"], Value::Null, "{body}");
    assert_eq!(
        body["settings"][BRAND],
        json!({"value": null, "source": {"scope": "default"}})
    );
    let (status, _) = h
        .internal(
            Method::GET,
            &effective_path(Uuid::now_v7(), Some(north), &[BRAND]),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let malformed = format!("/internal/settings/effective/{}?orgNode=north&key={BRAND}", t.uuid());
    let (status, _) = h.internal(Method::GET, &malformed, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// R21: one read names 1 to 20 keys.
pub(crate) async fn effective_refuses_more_than_twenty_keys(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = h.a.uuid();
    let many: Vec<String> = (0..21).map(|i| format!("ui.brand.name{i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    for keys in [&many[..], &[]] {
        let (status, _) = h
            .internal(Method::GET, &effective_path(tenant, None, keys), Some(TOKEN), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{} keys", keys.len());
    }
    // A key named twice counts once.
    let twice: Vec<&str> = std::iter::repeat_n(BRAND, 21).collect();
    let (status, body) = h
        .internal(Method::GET, &effective_path(tenant, None, &twice), Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["settings"].as_object().unwrap().len(), 1, "{body}");
}

/// R21: a key that is unknown or whose `allowedScopes` lacks `org-node` is `400`, alone or beside
/// a key that takes it.
pub(crate) async fn effective_refuses_a_key_without_the_org_node_scope(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tenant = h.a.uuid();
    let north = h.region_node(&h.a, "North").await;
    for keys in [&[PAGE][..], &["ui.theme.mode"], &["ui.no-such-key"], &[BRAND, PAGE]] {
        let (status, _) = h
            .internal(
                Method::GET,
                &effective_path(tenant, Some(north), keys),
                Some(TOKEN),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{keys:?}");
    }
    let (status, body) = h
        .internal(
            Method::GET,
            &effective_path(tenant, Some(north), &[BRAND, THEME, HOME, SET]),
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R21 (spec p1/04 §9): the read is the database's, not core's snapshot: a node value changed
/// past every event is answered at once, while the snapshot core resolves a bound caller's
/// `/api/me/settings` from still holds the old value.
pub(crate) async fn effective_reads_the_database_not_the_snapshot(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let south = h.region_node(t, "South").await;
    let id = h.value(t, at_node(BRAND, north, json!("North Acme"))).await;
    // Core reads its snapshot for a caller bound at a node (`/api/me/settings`, R10).
    let (member, at_north) = h.member_at(t, "member@tenant-a.example.com", north).await;
    let at_south = {
        let standard = h.profile(t, "Standard User").await;
        let (status, body) = h.assign(t, t.admin, member, south, standard).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Binding {
            node: south,
            assignment: id_in(&body),
        }
    };
    let mine = async |binding| h.my_setting(t, member, Some(binding), BRAND).await.0["value"].clone();
    assert_eq!(mine(at_north).await, json!("North Acme"));
    assert_eq!(mine(at_south).await, Value::Null);

    // Past the outbox: no `ConfigChanged`, so core's snapshot never hears of either write.
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE setting_value SET value = '\"North Renamed\"' WHERE id = $1")
        .bind(id)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO setting_value (id, tenant_id, scope, org_node_id, key, value, updated_at) \
         VALUES (gen_random_uuid(), $1, 'org-node', $2, $3, '\"South Acme\"', now())",
    )
    .bind(t.uuid())
    .bind(south)
    .bind(BRAND)
    .execute(&mut admin)
    .await
    .unwrap();
    assert_eq!(mine(at_north).await, json!("North Acme"), "core's snapshot is behind");
    assert_eq!(mine(at_south).await, Value::Null, "core's snapshot is behind");

    for (node, expected) in [(north, "North Renamed"), (south, "South Acme")] {
        let (status, body) = h
            .internal(
                Method::GET,
                &effective_path(t.uuid(), Some(node), &[BRAND]),
                Some(TOKEN),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["settings"][BRAND]["value"], json!(expected), "{body}");
    }
}

/// Kn-dev spec p9/09 R24, C15: a definition with `combine` folds the tenant's value and every
/// node value on the path, in the effective-settings route and in the admin preview alike: a
/// child's looser value never wins. `identity.password.min-length` takes the largest
/// (`max`), `identity.mfa.required` is true when any node says so (`any`).
pub(crate) async fn effective_and_preview_combine(pool: PgPoolOptions, connect: PgConnectOptions) {
    const MIN: &str = "identity.password.min-length";
    const MFA: &str = "identity.mfa.required";
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let north_east = h.site_node(t, north, "North-East").await;
    for body in [
        at_tenant(MIN, json!(14)),
        at_node(MIN, north, json!(16)),
        at_node(MIN, north_east, json!(13)),
        at_node(MFA, north, json!(true)),
        at_node(MFA, north_east, json!(false)),
    ] {
        h.value(t, body).await;
    }

    let path = effective_path(t.uuid(), Some(north_east), &[MIN, MFA]);
    let response = h
        .http
        .get(h.running.url(&path))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["settings"][MIN]["value"], json!(16), "{body}");
    assert_eq!(body["settings"][MFA]["value"], json!(true), "{body}");
    assert_eq!(body["settings"][MIN]["source"]["scope"], json!("org-node"), "{body}");

    let preview = h.preview(t, MIN, north_east).await;
    assert_eq!(preview["value"], json!(16), "{preview}");
    let preview = h.preview(t, MFA, north_east).await;
    assert_eq!(preview["value"], json!(true), "{preview}");

    // The root and a node with no value on its path take the tenant's value as it is.
    let east = h.region_node(t, "East").await;
    let preview = h.preview(t, MIN, east).await;
    assert_eq!(preview["value"], json!(14), "{preview}");
    let preview = h.preview(t, MFA, east).await;
    assert_eq!(preview["value"], json!(false), "{preview}");
}
