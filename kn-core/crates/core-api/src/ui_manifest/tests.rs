//! Spec p2/09a C2: what the manifest holds for a caller, in what order, and its JSON:API shape.

#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::*;

/// A row as the store reads it.
type Row = Map<String, Value>;

const USER: &str = "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0001";

fn row(value: Value) -> Row {
    value.as_object().unwrap().clone()
}

fn route(id: u8, name: &str, permissions: &[&str], extra: Value) -> Row {
    let mut route = row(json!({
        "id": format!("019a3d6e-0000-7000-8000-0000000000{id:02}"),
        "name": name,
        "path": format!("/{}", name.replace('.', "-")),
        "area": "app",
        "chrome": "app",
        "target": {"kind": "component", "ref": "shell.app-home"},
        "title": null,
        "description": null,
        "icon": null,
        "permissions": permissions,
        "setupCategory": null,
        "enabled": true,
        "sortOrder": 0,
        "createdAt": "2026-11-02T00:00:00Z",
    }));
    route.extend(row(extra));
    route
}

fn category(id: u8, name: &str, order: i64) -> Row {
    row(json!({
        "id": format!("019a3d6e-0000-7000-9000-0000000000{id:02}"),
        "name": name,
        "displayName": name,
        "description": null,
        "icon": null,
        "group": "core",
        "sortOrder": order,
        "createdAt": "2026-11-02T00:00:00Z",
    }))
}

fn rows() -> (Vec<Row>, Vec<Row>) {
    let routes = vec![
        route(1, "core.app.home", &[], json!({"sortOrder": 5})),
        route(2, "core.setup", &["VIEW_SETUP"], json!({"area": "setup"})),
        route(
            3,
            "core.users",
            &["MANAGE_USERS", "VIEW_ALL_DATA"],
            json!({"setupCategory": "administration"}),
        ),
        route(
            4,
            "core.collections",
            &["CUSTOMIZE_APPLICATION"],
            json!({"setupCategory": "dataModel"}),
        ),
        route(5, "core.app.off", &[], json!({"enabled": false})),
        route(6, "core.app.b", &[], json!({})),
        route(7, "core.app.a", &[], json!({})),
    ];
    let categories = vec![
        category(1, "dataModel", 0),
        category(2, "administration", 1),
        category(3, "unused", 2),
    ];
    (routes, categories)
}

fn manifest(held: &[&str]) -> Value {
    let (routes, categories) = rows();
    let menus = MenuRows {
        shared: &[],
        favorites: None,
        collections: &[],
        components: &[],
        readable: &|_| false,
    };
    document(
        "acme",
        Uuid::parse_str(USER).unwrap(),
        &routes,
        &categories,
        &menus,
        &[],
        None,
        &[],
        |name| held.contains(&name),
    )
    .unwrap()
}

fn included_names(document: &Value, kind: &str) -> Vec<String> {
    document["included"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|resource| resource["type"] == kind)
        .map(|resource| resource["attributes"]["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_member_gets_open_rows_only_and_no_setup_category() {
    let document = manifest(&["API_ACCESS"]);
    // Empty permissions are open; disabled and unsatisfied rows are absent.
    assert_eq!(
        included_names(&document, UI_ROUTES),
        ["core.app.a", "core.app.b", "core.app.home"]
    );
    assert_eq!(included_names(&document, UI_SETUP_CATEGORIES), Vec::<String>::new());
    assert_eq!(
        document["data"]["relationships"]["setupCategories"],
        json!({"data": []})
    );
}

#[test]
fn any_of_satisfied_opens_a_row_and_its_category() {
    let document = manifest(&["VIEW_ALL_DATA"]);
    assert_eq!(
        included_names(&document, UI_ROUTES),
        ["core.app.a", "core.app.b", "core.users", "core.app.home"]
    );
    assert_eq!(included_names(&document, UI_SETUP_CATEGORIES), ["administration"]);
}

#[test]
fn categories_follow_their_order_and_only_referenced_ones_appear() {
    let document = manifest(&["VIEW_SETUP", "MANAGE_USERS", "CUSTOMIZE_APPLICATION"]);
    assert_eq!(
        included_names(&document, UI_SETUP_CATEGORIES),
        ["dataModel", "administration"]
    );
    let order: Vec<&str> = document["data"]["relationships"]["routes"]["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|identifier| identifier["id"].as_str().unwrap())
        .collect();
    let included: Vec<&str> = document["included"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|resource| resource["type"] == UI_ROUTES)
        .map(|resource| resource["id"].as_str().unwrap())
        .collect();
    assert_eq!(order, included, "included follows the relationship's order");
}

#[test]
fn the_document_is_json_api_with_the_schema_attributes_only() {
    let document = manifest(&["MANAGE_USERS"]);
    assert_eq!(kn_jsonapi::check::document(&document), Vec::new());
    assert_eq!(document["jsonapi"], json!({"version": "1.1"}));
    assert_eq!(document["data"]["type"], UI_MANIFESTS);
    assert_eq!(document["data"]["id"], USER);
    assert_eq!(document["data"]["links"]["self"], "/acme/api/ui/manifest");
    let users = document["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["attributes"]["name"] == "core.users")
        .unwrap();
    let keys: Vec<&str> = users["attributes"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut expected = ROUTE_ATTRIBUTES.to_vec();
    expected.sort_unstable();
    let mut keys = keys;
    keys.sort_unstable();
    assert_eq!(keys, expected, "no id, enabled or audit field");
    assert_eq!(
        users["links"]["self"],
        "/acme/api/ui-routes/019a3d6e-0000-7000-8000-000000000003"
    );
    let category = document["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["type"] == UI_SETUP_CATEGORIES)
        .unwrap();
    assert_eq!(
        category["attributes"].as_object().unwrap().len(),
        CATEGORY_ATTRIBUTES.len()
    );
}

#[test]
fn may_open_is_any_of() {
    let open = row(json!({"permissions": []}));
    let missing = row(json!({}));
    let two = row(json!({"permissions": ["A", "B"]}));
    assert!(may_open(&open, |_| false));
    assert!(may_open(&missing, |_| false));
    assert!(may_open(&two, |name| name == "B"));
    assert!(!may_open(&two, |name| name == "C"));
}

fn records_route() -> Row {
    route(
        9,
        "core.app.records",
        &[],
        json!({
            "path": "/app/o/:collection",
            "title": "Records",
            "target": {"kind": "component", "ref": "kn.record-list", "params": {"collection": {"$route": "collection"}}},
        }),
    )
}

fn list_block() -> Row {
    row(json!({
        "key": "kn.record-list",
        "propsSchema": {"properties": {"collection": {"x-kn-ref": {"type": "collections"}}, "title": {}}},
    }))
}

fn collection(name: &str, display: &str, system: bool) -> Row {
    row(json!({"name": name, "displayName": display, "active": true, "systemCollection": system}))
}

fn menu(items: Value) -> Row {
    row(json!({
        "id": "019a3d6e-0000-7000-a000-000000000001",
        "name": "sales",
        "displayName": "Sales",
        "description": null,
        "icon": null,
        "region": "app",
        "sortOrder": 0,
        "enabled": true,
        "items": items,
    }))
}

/// The served items of `items`, for a caller who may read `accounts` and `users` only.
fn served(items: Value) -> Value {
    let routes = vec![
        route(1, "core.app.home", &[], json!({"title": "Home", "icon": "home"})),
        records_route(),
        route(
            3,
            "core.users",
            &[],
            json!({"title": "Users", "setupCategory": "administration"}),
        ),
        route(
            4,
            "core.users.detail",
            &[],
            json!({"path": "/users/:id", "setupCategory": "administration"}),
        ),
    ];
    let categories = vec![category(1, "administration", 1)];
    let shared = vec![menu(items)];
    let collections = vec![
        collection("deals", "Deals", false),
        collection("accounts", "Accounts", false),
        collection("users", "Users", true),
        collection("secret", "Secret", false),
    ];
    let components = vec![list_block()];
    let menus = MenuRows {
        shared: &shared,
        favorites: None,
        collections: &collections,
        components: &components,
        readable: &|name| matches!(name, "accounts" | "deals" | "users"),
    };
    let body = document(
        "acme",
        Uuid::parse_str(USER).unwrap(),
        &routes,
        &categories,
        &menus,
        &[],
        None,
        &[],
        |_| true,
    )
    .unwrap();
    body["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["type"] == "ui-menus")
        .map_or(Value::Null, |menu| menu["attributes"]["items"].clone())
}

/// Spec p2/22 → Manifest 1: a parameter bound to a collection prop must name a readable one, and
/// rule 4 labels a link from it.
#[test]
fn a_link_needs_its_collection_and_takes_its_name() {
    let link = |collection: &str| json!({"key": collection, "route": "core.app.records", "params": {"collection": collection}});
    let items = served(json!([link("accounts"), link("secret"), link("gone")]));
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    assert_eq!(items[0]["label"], json!("Accounts"));
}

/// Rule 2: a source expands for the caller, under its own key; system collections stay out of a
/// `collections` source, as they stayed out of the Phase 1 nav.
#[test]
fn sources_expand_for_the_caller() {
    let items =
        served(json!([{"key": "all", "source": "collections"}, {"key": "admin", "source": "setup-categories"}]));
    let keys: Vec<&str> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["all.accounts", "all.deals", "admin.administration"]);
    assert_eq!(items[0]["params"], json!({"collection": "accounts"}));
    let children = items[2]["children"].as_array().unwrap();
    assert_eq!(children.len(), 1, "a route with a parameter is no entry: {children:?}");
    assert_eq!(children[0]["key"], json!("admin.core.users"));
    assert_eq!(children[0]["label"], json!("Users"));
}

/// Rules 3 and 4, and an action stays.
#[test]
fn a_group_needs_a_child_and_an_action_stays() {
    let group = json!({"key": "g", "label": "G", "children": [{"key": "x", "route": "core.gone"}]});
    let out = json!({"key": "out", "action": "shell.sign-out"});
    assert_eq!(served(json!([group, out.clone()])), json!([out]));
    assert_eq!(
        served(json!([{"key": "x", "route": "core.gone"}])),
        Value::Null,
        "a menu needs an item"
    );
    let home = served(json!([{"key": "home", "route": "core.app.home", "areas": ["app"]}]));
    assert_eq!(home[0]["label"], json!("Home"));
    assert_eq!(home[0]["areas"], json!(["app"]), "the manifest does not know the area");
}

fn slot(name: &str, slot: &str, profile: Option<&str>, order: i64) -> Row {
    row(json!({
        "id": "019a3d6e-0000-7000-8000-0000000000aa", "name": name, "slot": slot, "area": "app",
        "collection": "tickets", "profile": profile, "target": {"kind": "view", "ref": "tenant.v"},
        "title": null, "sortOrder": order, "active": true,
    }))
}

fn names(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|row| row["name"].as_str().unwrap()).collect()
}

#[test]
fn slot_resolution_precedence() {
    let rows = vec![
        slot("tenant.general", "detail.page", None, 0),
        slot("tenant.mine", "detail.page", Some("Member"), 9),
        slot("tenant.form", "form.page", None, 0),
    ];
    let found = resolve(applicable(rows.clone(), Some("Member"), false));
    assert_eq!(
        names(&found),
        ["tenant.form", "tenant.mine"],
        "the profile's page beats the general one"
    );
    let found = resolve(applicable(rows, Some("Other"), false));
    assert_eq!(
        names(&found),
        ["tenant.form", "tenant.general"],
        "no row of its own: the general one"
    );
}

#[test]
fn a_lost_view_leaves_the_next_candidate() {
    let general = slot("tenant.general", "detail.page", None, 0);
    assert_eq!(names(&resolve(vec![general])), ["tenant.general"]);
}

#[test]
fn multiple_slots_keep_every_row_by_order_then_name() {
    let rows = vec![
        slot("tenant.b", "detail.tab", None, 1),
        slot("tenant.a", "detail.tab", None, 1),
        slot("tenant.first", "detail.tab", Some("Member"), 0),
    ];
    let found = resolve(applicable(rows, Some("Member"), false));
    assert_eq!(names(&found), ["tenant.first", "tenant.a", "tenant.b"]);
}

#[test]
fn manifest_filters_other_profiles_rows() {
    let rows = vec![
        slot("tenant.mine", "detail.tab", Some("Member"), 0),
        slot("tenant.theirs", "detail.tab", Some("Other"), 0),
    ];
    assert_eq!(names(&applicable(rows.clone(), Some("Member"), false)), ["tenant.mine"]);
    assert!(
        applicable(rows, None, false).is_empty(),
        "no profile: only rows for everyone"
    );
}

#[test]
fn an_inactive_row_and_a_setup_row_stay_out() {
    let mut off = slot("tenant.off", "detail.tab", None, 0);
    off.insert("active".to_owned(), json!(false));
    let mut setup = slot("tenant.setup", "detail.tab", None, 0);
    setup.insert("area".to_owned(), json!("setup"));
    let rows = vec![off, setup];
    assert!(applicable(rows.clone(), None, false).is_empty());
    assert_eq!(names(&applicable(rows, None, true)), ["tenant.setup"]);
}

#[test]
fn a_stored_area_off_the_enum_reads_as_setup() {
    let mut odd = slot("tenant.odd", "detail.tab", None, 0);
    odd.insert("area".to_owned(), json!("APP"));
    assert!(applicable(vec![odd], None, false).is_empty());
}

#[test]
fn each_area_of_a_single_slot_has_its_own_winner() {
    let mut setup = slot("tenant.setup", "detail.page", None, 0);
    setup.insert("area".to_owned(), json!("setup"));
    let rows = vec![slot("tenant.app", "detail.page", None, 0), setup];
    assert_eq!(names(&resolve(rows)), ["tenant.app", "tenant.setup"]);
}

#[test]
fn a_served_slot_row_holds_neither_profile_nor_active() {
    let rows = vec![slot("tenant.mine", "detail.tab", Some("Member"), 0)];
    let menus = MenuRows {
        shared: &[],
        favorites: None,
        collections: &[],
        components: &[],
        readable: &|_| false,
    };
    let document = document(
        "acme",
        Uuid::parse_str(USER).unwrap(),
        &[],
        &[],
        &menus,
        &rows,
        None,
        &[],
        |_| false,
    )
    .unwrap();
    assert_eq!(kn_jsonapi::check::document(&document), Vec::new());
    let attributes = document["included"][0]["attributes"].as_object().unwrap();
    assert_eq!(attributes.len(), SLOT_ATTRIBUTES.len());
    assert!(!attributes.contains_key("profile") && !attributes.contains_key("active"));
    assert_eq!(
        document["data"]["relationships"]["slotAssignments"]["data"][0]["type"],
        "ui-slot-assignments"
    );
}

/// Spec p2/23 → Manifest: the theme is a to-one relationship, always included, and served with
/// its presentation attributes only; no theme is `null`.
#[test]
fn the_theme_is_a_to_one_relationship_with_its_presentation_only() {
    let menus = MenuRows {
        shared: &[],
        favorites: None,
        collections: &[],
        components: &[],
        readable: &|_| false,
    };
    let row: Map<String, Value> = serde_json::from_value(json!({
        "id": "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0901",
        "name": "brand",
        "displayName": "Brand",
        "description": "Our colors",
        "tokens": { "light": { "fg": "#000000" }, "dark": { "fg": "#ffffff" } },
        "logo": { "light": "https://cdn.example.com/logo.svg" },
        "density": "normal",
        "defaultMode": "dark",
        "createdAt": "2026-11-07T00:00:00Z"
    }))
    .unwrap();
    let user = Uuid::parse_str(USER).unwrap();
    let body = document("acme", user, &[], &[], &menus, &[], Some(&row), &[], |_| false).unwrap();
    assert_eq!(kn_jsonapi::check::document(&body), Vec::new());
    assert_eq!(
        body["data"]["relationships"]["theme"]["data"],
        json!({ "type": UI_THEMES, "id": "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0901" })
    );
    let included = body["included"].as_array().unwrap();
    assert_eq!(included.len(), 1);
    let attributes = included[0]["attributes"].as_object().unwrap();
    let mut names: Vec<&str> = attributes.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut expected = THEME_ATTRIBUTES.to_vec();
    expected.sort_unstable();
    assert_eq!(names, expected);
    assert_eq!(attributes["defaultMode"], json!("dark"));

    let none = document("acme", user, &[], &[], &menus, &[], None, &[], |_| false).unwrap();
    assert_eq!(none["data"]["relationships"]["theme"], json!({ "data": null }));
}

/// Spec p2/33 R25: a hex SHA-256 of the document without `links`: equal documents, equal stamps.
#[test]
fn the_stamp_ignores_links_and_follows_the_rows() {
    let document = manifest(&["VIEW_SETUP"]);
    let version = document["data"]["attributes"]["version"].as_str().unwrap().to_owned();
    assert_eq!(version.len(), 64);
    assert!(version.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));

    let mut relinked = document.clone();
    relinked["data"].as_object_mut().unwrap().remove("attributes");
    assert_eq!(stamp(&relinked), version);
    relinked["links"]["self"] = json!("/other/api/ui/manifest");
    relinked["data"]["links"] = json!({"self": "/other"});
    assert_eq!(stamp(&relinked), version);

    assert_ne!(
        manifest(&[]).pointer("/data/attributes/version").unwrap(),
        &json!(version)
    );
}

fn route_of(area: &str, chrome: &str, target: Value) -> Row {
    route(
        90,
        "x.row",
        &[],
        json!({"area": area, "chrome": chrome, "target": target}),
    )
}

/// Spec p2/33 R20: setup code reaches only setup routes, by each way a row can name it.
#[test]
fn setup_code_is_found_at_each_attribute() {
    let components = [
        row(json!({"key": "core.setup-hub", "bundle": "setup"})),
        row(json!({"key": "shell.app-home"})),
    ];
    let keys = setup_keys(&components);
    let views: BTreeSet<&str> = ["core.views"].into();
    let at = |row: &Row| setup_code_at(row, &keys, &views);
    let home = json!({"kind": "component", "ref": "shell.app-home"});
    assert_eq!(at(&route_of("app", "app", home.clone())), None);
    assert_eq!(at(&route_of("app", "setup", home.clone())), Some("chrome"));
    let hub = json!({"kind": "component", "ref": "core.setup-hub"});
    assert_eq!(at(&route_of("app", "app", hub.clone())), Some("target"));
    let params = json!({"kind": "component", "ref": "shell.app-home", "params": {"deep": ["core.setup-hub"]}});
    assert_eq!(at(&route_of("portal", "app", params)), Some("target"));
    assert_eq!(
        at(&route_of("app", "app", json!({"kind": "view", "ref": "core.views"}))),
        Some("target")
    );
    assert_eq!(at(&route_of("setup", "setup", hub)), None);
}

/// Spec p2/33 R19: `INTERNAL` gets setup and app, `PORTAL` portal only, `SERVICE` nothing.
#[test]
fn each_user_type_gets_its_areas() {
    let home = json!({"kind": "component", "ref": "shell.app-home"});
    let rows = || {
        ["setup", "app", "portal"]
            .map(|area| {
                let mut row = route_of(area, "app", home.clone());
                row.insert("permissions".into(), json!(["VIEW_SETUP"]));
                row
            })
            .to_vec()
    };
    let areas = |user_type: &str| -> Vec<String> {
        let (keys, views) = (BTreeSet::new(), BTreeSet::new());
        visible_routes(rows(), user_type, &keys, &views, |_| true)
            .iter()
            .map(|row| text(row, "area").to_owned())
            .collect()
    };
    assert_eq!(areas("INTERNAL"), ["setup", "app"]);
    assert_eq!(areas("PORTAL"), ["portal"]);
    assert!(areas("SERVICE").is_empty());
}

/// Spec p2/41 → Liveness: `messagesVersion` is served and the stamp moves with it alone.
#[test]
fn the_stamp_moves_with_the_messages_version() {
    let mut one = manifest(&[]);
    let plain = one["data"]["attributes"]["version"].clone();
    assert_eq!(plain, json!(stamp(&one)), "the stamp leaves its own attribute out");
    with_messages_version(&mut one, &"a".repeat(64));
    let mut two = manifest(&[]);
    with_messages_version(&mut two, &"b".repeat(64));
    assert_eq!(one["data"]["attributes"]["messagesVersion"], json!("a".repeat(64)));
    assert_ne!(one["data"]["attributes"]["version"], plain);
    assert_ne!(
        one["data"]["attributes"]["version"],
        two["data"]["attributes"]["version"]
    );
    assert_eq!(one["data"]["attributes"]["version"], json!(stamp(&one)));
    assert_eq!(kn_jsonapi::check::document(&one), Vec::new());
}

/// Spec p2/41 → In rows (design call 9): a `label.<type>.<natural key>.<field>` message replaces
/// a route's title and description, a category's display name and description, and a menu item's
/// label at any depth; a key for another row or field changes nothing.
#[test]
fn label_messages_overlay_the_served_rows() {
    let (mut routes, mut categories) = rows();
    let mut menus = vec![menu(json!([
        {"key": "home", "route": "core.app.home"},
        {"key": "reports", "label": "Reports", "children": [{"key": "pipeline", "label": "Pipeline", "route": "core.app.home"}]},
    ]))];
    let messages = row(json!({
        "label.ui-routes.core.users.title": "People",
        "label.ui-routes.core.users.description": {"one": "x", "other": "Everyone"},
        "label.ui-routes.core.users.path": "/hacked",
        "label.ui-setup-categories.dataModel.displayName": "Schema",
        "label.ui-menus.sales.home.label": "Start",
        "label.ui-menus.sales.pipeline.label": "Funnel",
        "label.ui-menus.other.reports.label": "Nope",
    }));
    overlay_labels(&mut routes, &mut categories, &mut menus, &messages);
    let users = routes.iter().find(|r| r["name"] == "core.users").unwrap();
    assert_eq!(users["title"], json!("People"));
    assert_eq!(users["description"], json!("Everyone"));
    assert_eq!(users["path"], json!("/core-users"));
    assert_eq!(categories[0]["displayName"], json!("Schema"));
    assert_eq!(categories[1]["displayName"], json!("administration"));
    let items = &menus[0]["items"];
    assert_eq!(items[0]["label"], json!("Start"));
    assert_eq!(items[1]["label"], json!("Reports"));
    assert_eq!(items[1]["children"][0]["label"], json!("Funnel"));
}

/// Spec p2/41 R6: a setup row keeps only its setup-grade permissions, so a member's permission
/// on it never opens it, and a setup row left with none is dropped. An app row keeps its list.
#[test]
fn a_setup_route_opened_to_a_member_by_sql_stays_closed() {
    let home = json!({"kind": "component", "ref": "shell.app-home"});
    let with = |area: &str, permissions: Value| {
        let mut row = route_of(area, area, home.clone());
        row.insert("permissions".into(), permissions);
        row
    };
    let grade = |name: &str| !matches!(name, "API_ACCESS" | "MANAGE_LISTVIEWS");
    let (keys, views) = (BTreeSet::new(), BTreeSet::new());
    let kept = visible_routes(
        vec![
            with("setup", json!(["API_ACCESS"])),
            with("setup", json!(["MANAGE_LISTVIEWS", "MANAGE_USERS"])),
            with("setup", json!("API_ACCESS")),
            with("app", json!(["API_ACCESS"])),
        ],
        "INTERNAL",
        &keys,
        &views,
        grade,
    );
    let lists: Vec<&Value> = kept.iter().map(|row| &row["permissions"]).collect();
    assert_eq!(lists, [&json!(["MANAGE_USERS"]), &json!(["API_ACCESS"])]);
    let member = |name: &str| name == "API_ACCESS" || name == "MANAGE_LISTVIEWS";
    assert!(!opens_setup(&kept, member), "a member opens no setup row");
}

fn config_schema(name: &str) -> Value {
    use core_model::package::{CORE_FILES, CORE_VERSION};
    use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
    let files: Vec<(&str, &str)> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    let package = core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    let registry =
        core_model::SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap();
    core_metadata::schema::config_type_schema(registry.get(name).unwrap(), "core")
}

/// Spec p2/41 R12: a stored row that fails its schema, a wrong-typed `permissions` included, is
/// dropped from routes, categories and menus; the rest of the manifest stands.
#[test]
fn a_malformed_route_row_does_not_stop_the_manifest() {
    let good = route(1, "core.app.home", &[], json!({}));
    let wrong_permissions = route(2, "tenant.open", &[], json!({"permissions": "VIEW_SETUP"}));
    let bad_target = route(3, "tenant.target", &[], json!({"target": {"kind": "teleport"}}));
    let bad_area = route(4, "tenant.area", &[], json!({"area": 7}));
    let kept = conforming(
        UI_ROUTES,
        vec![good, wrong_permissions, bad_target, bad_area],
        &config_schema(UI_ROUTES),
    );
    let names: Vec<&str> = kept.iter().map(|row| text(row, "name")).collect();
    assert_eq!(names, ["core.app.home"]);

    let categories = conforming(
        UI_SETUP_CATEGORIES,
        vec![
            category(1, "dataModel", 10),
            row(json!({"id": "x", "name": "broken", "displayName": 5, "group": "core"})),
        ],
        &config_schema(UI_SETUP_CATEGORIES),
    );
    assert_eq!(categories.len(), 1);

    let menus = conforming(
        UI_MENUS,
        vec![
            row(json!({"id": "a", "name": "app", "displayName": "App", "region": "app", "items": [], "ownerId": null})),
            row(json!({"id": "b", "name": "bad", "displayName": "Bad", "region": "app", "items": "nope"})),
        ],
        &config_schema(UI_MENUS),
    );
    let names: Vec<&str> = menus.iter().map(|row| text(row, "name")).collect();
    assert_eq!(names, ["app"]);
}

// ---- kn-dev spec p4/08 C7: moduleBundles ----

const UI_SHA: &str = "f0ec4fdf8c993f4013f2c11d49f58fb6b5527906f5acbd61ddfdcdd192386b9a";

fn component(key: &str) -> Row {
    row(json!({
        "id": "019a3d6e-0000-7000-a000-000000000001",
        "key": key,
        "displayName": "Plan card",
        "version": "1.0.0",
        "placements": ["view", "slot"],
        "bundle": null,
        "codeExport": null,
        "propsSchema": {"type": "object", "additionalProperties": false,
            "properties": {"plan": {"type": "string", "maxLength": 80, "title": "Plan"}}},
        "slots": [],
        "events": [],
    }))
}

fn installed(id: u8, module: &str, status: &str, registered: bool, ui: bool) -> InstalledBundle {
    InstalledBundle {
        install_id: Uuid::parse_str(&format!("0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a{id:02}")).unwrap(),
        module_id: module.to_owned(),
        version: "1.1.0".to_owned(),
        status: status.to_owned(),
        registered,
        ui: ui.then(|| BundleUi {
            ui_sha256: UI_SHA.to_owned(),
            exposes: BTreeMap::from([
                (format!("{module}.plan-card"), ExposeKind::Block),
                (format!("{module}.resend"), ExposeKind::Action),
            ]),
        }),
    }
}

fn with_modules(modules: &[ModuleBundle]) -> Value {
    let menus = MenuRows {
        shared: &[],
        favorites: None,
        collections: &[],
        components: &[],
        readable: &|_| false,
    };
    document(
        "acme",
        Uuid::parse_str(USER).unwrap(),
        &[],
        &[],
        &menus,
        &[],
        None,
        modules,
        |_| false,
    )
    .unwrap()
}

/// C1 (b), C7, R3, R10: only an install of a registered version with a `ui`, `active` or
/// `pending`; a tenant version, a failed or disabled install and a version without a UI are absent.
#[test]
fn module_bundles_lists_registered_active_and_pending_installs() {
    let rows = [
        component("acc-a.plan-card"),
        component("acc-b.plan-card"),
        component("acc-c.plan-card"),
    ];
    let installs = [
        installed(1, "acc-a", "active", true, true),
        installed(2, "acc-b", "pending", true, true),
        installed(3, "acc-c", "active", false, true),
        installed(4, "acc-d", "failed", true, true),
        installed(5, "acc-e", "disabled", true, true),
        installed(6, "acc-f", "active", true, false),
    ];
    let bundles = module_bundles(&installs, &rows);
    let modules: Vec<&Value> = bundles.iter().map(|b| &b.attributes["moduleId"]).collect();
    assert_eq!(modules, [&json!("acc-a"), &json!("acc-b")]);
    // A block whose catalog row is gone leaves the whole bundle out (the shell's L5).
    assert!(module_bundles(&[installed(7, "acc-z", "active", true, true)], &rows).is_empty());
}

/// C7, Annex C: ordered by module id, the install's id, the file route's manifest path, the SRI
/// integrity and each expose with its kind.
#[test]
fn module_bundles_order_and_shape() {
    let rows = [component("acc-b.plan-card"), component("acc-a.plan-card")];
    let bundles = module_bundles(
        &[
            installed(2, "acc-b", "active", true, true),
            installed(1, "acc-a", "active", true, true),
        ],
        &rows,
    );
    let body = with_modules(&bundles);
    // A module bundle is a view of its install, not an addressable record: the schema forbids its
    // `links`, so kn-jsonapi's own `links.self` rule (R6, stricter than JSON:API 1.1) is the one
    // violation, and only at those resources.
    let violations: Vec<_> = kn_jsonapi::check::document(&body)
        .into_iter()
        .filter(|v| {
            let bundle =
                v.at.strip_prefix("/included/")
                    .and_then(|rest| rest.strip_suffix("/links"))
                    .and_then(|i| body["included"][i.parse::<usize>().ok()?]["type"].as_str())
                    == Some(UI_MODULE_BUNDLES);
            !(v.rule == "R6" && bundle)
        })
        .collect();
    assert_eq!(violations, Vec::new());
    let ids: Vec<&str> = body["data"]["relationships"]["moduleBundles"]["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|identifier| {
            assert_eq!(identifier["type"], UI_MODULE_BUNDLES);
            identifier["id"].as_str().unwrap()
        })
        .collect();
    assert_eq!(
        ids,
        [
            "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a01",
            "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a02"
        ]
    );
    let first = body["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["type"] == UI_MODULE_BUNDLES)
        .unwrap();
    assert!(
        first.get("links").is_none(),
        "a view of the install, not an addressable record"
    );
    assert_eq!(
        first["attributes"],
        json!({
            "moduleId": "acc-a",
            "version": "1.1.0",
            "manifest": format!("/ui/modules/acc-a/{UI_SHA}/ui-manifest.json"),
            "integrity": "sha256-8OxP34yZP0AT8sEdSfWPtrVSeQb1rL1h3f3N0ZI4a5o=",
            "exposes": {
                "acc-a.plan-card": {"kind": "block", "contract": {
                    "version": "1.0.0",
                    "props": {"type": "object", "additionalProperties": false,
                        "properties": {"plan": {"type": "string", "maxLength": 80}}},
                    "slots": [], "events": []}},
                "acc-a.resend": {"kind": "action", "contract": null},
            },
        })
    );
    // kn-protocol's `ui-manifest.v1` accepts each bundle (`#/$defs/moduleBundle`; the handler adds
    // the document's other attributes).
    let mut schema: Value =
        serde_json::from_str(include_str!("../../../../schemas/ui/ui-manifest.v1.schema.json")).unwrap();
    let defs = schema["$defs"].take();
    let schema = json!({"$id": schema["$id"], "$defs": defs, "$ref": "#/$defs/moduleBundle"});
    let validator = jsonschema::draft202012::options()
        .with_retriever(UiSchemas)
        .build(&schema)
        .unwrap();
    let included = body["included"].as_array().unwrap();
    let bundles: Vec<&Value> = included.iter().filter(|r| r["type"] == UI_MODULE_BUNDLES).collect();
    assert_eq!(bundles.len(), 2);
    for bundle in bundles {
        let errors: Vec<String> = validator.iter_errors(bundle).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?}");
    }
}

/// The vendored `schemas/ui/` files `ui-manifest.v1` refers to. kn-protocol's `generated/` row
/// schemas are not vendored here, so they read as `{}`: this test is about the bundles.
struct UiSchemas;

impl jsonschema::Retrieve for UiSchemas {
    fn retrieve(&self, uri: &jsonschema::Uri<String>) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let path = uri.path().as_str();
        let text = if path.contains("/generated/") {
            "{}"
        } else if path.ends_with("/ui-menu-items.v1.schema.json") {
            include_str!("../../../../schemas/ui/ui-menu-items.v1.schema.json")
        } else if path.ends_with("/ui-slot-target.v1.schema.json") {
            include_str!("../../../../schemas/ui/ui-slot-target.v1.schema.json")
        } else if path.ends_with("/ui-theme-logo.v1.schema.json") {
            include_str!("../../../../schemas/ui/ui-theme-logo.v1.schema.json")
        } else if path.ends_with("/ui-theme-tokens.v1.schema.json") {
            include_str!("../../../../schemas/ui/ui-theme-tokens.v1.schema.json")
        } else {
            return Err(format!("unknown schema {uri}").into());
        };
        Ok(serde_json::from_str(text)?)
    }
}

/// C7: kn-protocol's `component-contract-vectors.json`, which kn-shell's `blockContracts` passes too.
#[test]
fn contracts_match_the_vectors() {
    let vectors: Value =
        serde_json::from_str(include_str!("../../../../schemas/ui/component-contract-vectors.json")).unwrap();
    let vectors = vectors["vectors"].as_array().unwrap();
    assert!(!vectors.is_empty());
    for vector in vectors {
        let descriptor = vector["descriptor"].as_object().unwrap();
        assert_eq!(contract(descriptor), vector["contract"], "{}", vector["name"]);
    }
}

/// C7: an action has `contract: null`, whatever its catalog row says.
#[test]
fn actions_have_no_contract() {
    let mut bundle = installed(1, "acc-a", "active", true, true);
    if let Some(ui) = bundle.ui.as_mut() {
        ui.exposes = BTreeMap::from([("acc-a.resend".to_owned(), ExposeKind::Action)]);
    }
    let bundles = module_bundles(&[bundle], &[]);
    assert_eq!(
        bundles[0].attributes["exposes"]["acc-a.resend"],
        json!({"kind": "action", "contract": null})
    );
}

/// C7, spec p2/33 R25: the stamp covers the member, so an install change moves it.
#[test]
fn module_bundles_are_in_the_stamp() {
    let rows = [component("acc-a.plan-card")];
    let none = with_modules(&[]);
    let one = with_modules(&module_bundles(&[installed(1, "acc-a", "active", true, true)], &rows));
    let mut upgraded = installed(1, "acc-a", "active", true, true);
    upgraded.version = "1.2.0".to_owned();
    let two = with_modules(&module_bundles(&[upgraded], &rows));
    let stamps = [&none, &one, &two].map(|body| body["data"]["attributes"]["version"].clone());
    assert_ne!(stamps[0], stamps[1]);
    assert_ne!(stamps[1], stamps[2]);
    assert_eq!(one["data"]["attributes"]["version"], json!(stamp(&one)));
    assert_eq!(none["data"]["relationships"]["moduleBundles"], json!({"data": []}));
}

// ---- kn-dev spec p4/14 C9: isolatedModules ----

const ISOLATED_ORIGIN: &str = "https://kelta-modules.example";

fn isolated(id: u8, module: &str, status: &str) -> IsolatedInstall {
    IsolatedInstall {
        install_id: Uuid::parse_str(&format!("0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9b{id:02}")).unwrap(),
        module_id: module.to_owned(),
        version: "2.0.0".to_owned(),
        name: format!("{module} screens"),
        status: status.to_owned(),
        frames: format!("{ISOLATED_ORIGIN}/acme/module-ui/{module}/{UI_SHA}/frames/"),
        blocks: BTreeSet::from([format!("{module}.plan-card")]),
    }
}

/// C9: only an install the port returned (a tenant version with a `ui`, read while isolated UI is
/// on) that is `active` or `pending`; a `failed` or `disabled` install is absent, and with the
/// port answering nothing (origin unset, a registered version, no `ui`) so is the member.
#[test]
fn isolated_modules_lists_tenant_versions_active_and_pending() {
    let rows = [
        component("acc-a.plan-card"),
        component("acc-b.plan-card"),
        component("acc-c.plan-card"),
        component("acc-d.plan-card"),
    ];
    let installs = [
        isolated(1, "acc-a", "active"),
        isolated(2, "acc-b", "pending"),
        isolated(3, "acc-c", "failed"),
        isolated(4, "acc-d", "disabled"),
    ];
    let modules = isolated_modules(&installs, &rows);
    let ids: Vec<&Value> = modules.iter().map(|m| &m.attributes["moduleId"]).collect();
    assert_eq!(ids, [&json!("acc-a"), &json!("acc-b")]);
    assert!(modules.iter().all(|m| m.kind == UI_ISOLATED_MODULES));
    assert!(isolated_modules(&[], &rows).is_empty());
    // A block whose catalog row is gone leaves the whole install out.
    assert!(isolated_modules(&[isolated(7, "acc-z", "active")], &rows).is_empty());
    // A registered install's bundle and an isolated install never share a member.
    let bundles = module_bundles(
        &[installed(5, "acc-r", "active", true, true)],
        &[component("acc-r.plan-card")],
    );
    let body = with_modules(&[bundles, modules].concat());
    let member = |name: &str| -> Vec<String> {
        body["data"]["relationships"][name]["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["type"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(member("moduleBundles"), [UI_MODULE_BUNDLES]);
    assert_eq!(member("isolatedModules"), [UI_ISOLATED_MODULES, UI_ISOLATED_MODULES]);
}

/// C9, Annex C: ordered by module id; the install's id, the module's name and version, the frames
/// URL on the isolated origin and each block with its contract; kn-protocol's
/// `#/$defs/isolatedModule` accepts each.
#[test]
fn isolated_modules_shape_and_order() {
    let rows = [component("acc-b.plan-card"), component("acc-a.plan-card")];
    let modules = isolated_modules(&[isolated(2, "acc-b", "active"), isolated(1, "acc-a", "active")], &rows);
    let body = with_modules(&modules);
    let ids: Vec<&str> = body["data"]["relationships"]["isolatedModules"]["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|identifier| identifier["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9b01",
            "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9b02"
        ]
    );
    let included: Vec<&Value> = body["included"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["type"] == UI_ISOLATED_MODULES)
        .collect();
    assert_eq!(included.len(), 2);
    assert!(included[0].get("links").is_none(), "a view of the install");
    assert_eq!(
        included[0]["attributes"],
        json!({
            "moduleId": "acc-a",
            "version": "2.0.0",
            "name": "acc-a screens",
            "frames": format!("{ISOLATED_ORIGIN}/acme/module-ui/acc-a/{UI_SHA}/frames/"),
            "exposes": {
                "acc-a.plan-card": {"kind": "block", "contract": {
                    "version": "1.0.0",
                    "props": {"type": "object", "additionalProperties": false,
                        "properties": {"plan": {"type": "string", "maxLength": 80}}},
                    "slots": [], "events": []}},
            },
        })
    );
    let mut schema: Value =
        serde_json::from_str(include_str!("../../../../schemas/ui/ui-manifest.v1.schema.json")).unwrap();
    let defs = schema["$defs"].take();
    let schema = json!({"$id": schema["$id"], "$defs": defs, "$ref": "#/$defs/isolatedModule"});
    let validator = jsonschema::draft202012::options()
        .with_retriever(UiSchemas)
        .build(&schema)
        .unwrap();
    for module in included {
        let errors: Vec<String> = validator.iter_errors(module).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?}");
    }
}

/// C9, I3: an isolated block's contract has no slots, whatever its catalog row says.
#[test]
fn isolated_contracts_have_no_slots() {
    let mut row = component("acc-a.plan-card");
    row.insert("slots".into(), json!([{"name": "body", "title": "Body"}]));
    let modules = isolated_modules(&[isolated(1, "acc-a", "active")], &[row]);
    assert_eq!(
        modules[0].attributes["exposes"]["acc-a.plan-card"]["contract"]["slots"],
        json!([])
    );
}

/// C9, spec p2/33 R25: the stamp covers the member, so an install change moves it.
#[test]
fn isolated_modules_are_in_the_stamp() {
    let rows = [component("acc-a.plan-card")];
    let none = with_modules(&[]);
    let one = with_modules(&isolated_modules(&[isolated(1, "acc-a", "active")], &rows));
    let mut moved = isolated(1, "acc-a", "active");
    moved.frames = format!("https://other-modules.example/acme/module-ui/acc-a/{UI_SHA}/frames/");
    let two = with_modules(&isolated_modules(&[moved], &rows));
    let stamps = [&none, &one, &two].map(|body| body["data"]["attributes"]["version"].clone());
    assert_ne!(stamps[0], stamps[1]);
    assert_ne!(stamps[1], stamps[2], "an origin change moves the stamp");
    assert_eq!(one["data"]["attributes"]["version"], json!(stamp(&one)));
}

/// C9: safe mode passes no modules, so the member is empty and nothing of it is included.
#[test]
fn safe_manifest_has_no_isolated_modules() {
    let body = with_modules(&[]);
    assert_eq!(body["data"]["relationships"]["isolatedModules"], json!({"data": []}));
    let included = body["included"].as_array().map(Vec::as_slice).unwrap_or_default();
    assert!(included.iter().all(|r| r["type"] != UI_ISOLATED_MODULES));
    // The safe manifest passes `&[]` for both members.
    let safe = include_str!("../../../core-authz/src/safe_mode.rs");
    assert!(safe.contains("safe mode runs no module code, isolated or not.\n        &[],"));
}

/// Kn-dev spec p4/12 C34: `moduleRoutes` holds the `required` routes of `active` installs whose
/// permission the caller holds, by module then key, each with its path below the module prefix
/// and its declared answer. No public route and no route of a disabled install is listed.
#[test]
fn module_routes_by_permission() {
    let row = |module: &str, status: &str, key: &str, path: &str, auth: &str, permission: Option<&str>| {
        let mut definition = json!({
            "id": format!("module.{module}.{key}"), "owner": format!("module:{module}"),
            "path": format!("/modules/{module}{path}"), "methods": ["POST"], "auth": auth,
        });
        if let Some(permission) = permission {
            definition["permission"] = json!(permission);
        }
        ModuleRouteRow {
            module: module.into(),
            status: status.into(),
            key: key.into(),
            definition,
            answer: None,
        }
    };
    let redirect = json!({"kind": "redirect", "hosts": ["checkout.example.com"]});
    let mut checkout = row(
        "pay",
        "active",
        "checkout",
        "/checkout",
        "required",
        Some("PAY__MEMBER"),
    );
    checkout.answer = Some(redirect.clone());
    let rows = vec![
        row("pay", "active", "webhook", "/webhooks/in", "public", None),
        row("pay", "active", "portal", "/portal", "required", Some("PAY__MANAGE")),
        checkout,
        row("pay", "active", "root", "", "required", Some("API_ACCESS")),
        row("off", "disabled", "run", "/run", "required", Some("API_ACCESS")),
        row("late", "pending", "run", "/run", "required", Some("API_ACCESS")),
        row("apps", "active", "run", "/run", "required", None),
    ];
    let listed = module_routes(&rows, |name| matches!(name, "API_ACCESS" | "PAY__MEMBER"));
    assert_eq!(
        listed,
        vec![
            json!({"module": "apps", "key": "run", "path": "/run", "methods": ["POST"]}),
            json!({"module": "pay", "key": "checkout", "path": "/checkout", "methods": ["POST"], "answer": redirect}),
            json!({"module": "pay", "key": "root", "path": "/", "methods": ["POST"]}),
        ]
    );
    // A caller who holds nothing sees none, and no caller ever sees the public or the disabled.
    assert!(module_routes(&rows, |_| false).is_empty());
    let all = module_routes(&rows, |_| true);
    assert!(
        all.iter()
            .all(|route| route["key"] != "webhook" && route["module"] != "off" && route["module"] != "late")
    );
    assert_eq!(all.len(), 4);
}

/// Kn-dev spec p5/10 C15: the home follows the caller's type, and is null when that row is not
/// among the caller's routes (disabled, missing, or closed to the caller).
#[test]
fn the_home_follows_the_caller_type() {
    let app = route(1, APP_HOME, &[], json!({}));
    let portal = route(2, PORTAL_HOME, &[], json!({"area": "portal"}));
    let rows = vec![app.clone(), portal.clone()];
    let none = |_: &str| false;
    assert_eq!(home(&rows, "INTERNAL", none), json!(APP_HOME));
    assert_eq!(home(&rows, "PORTAL", none), json!(PORTAL_HOME));
    assert_eq!(home(&rows, "SERVICE", none), Value::Null);
    assert_eq!(home(std::slice::from_ref(&app), "PORTAL", none), Value::Null, "missing");
    let mut off = portal.clone();
    off.insert("enabled".into(), json!(false));
    assert_eq!(home(&[off], "PORTAL", none), Value::Null, "disabled");
    let closed = route(2, PORTAL_HOME, &["VIEW_SETUP"], json!({"area": "portal"}));
    assert_eq!(
        home(std::slice::from_ref(&closed), "PORTAL", none),
        Value::Null,
        "closed"
    );
    assert_eq!(
        home(&[closed], "PORTAL", |name| name == "VIEW_SETUP"),
        json!(PORTAL_HOME)
    );
}
