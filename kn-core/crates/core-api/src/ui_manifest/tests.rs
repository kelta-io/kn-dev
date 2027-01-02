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
        &[],
        None,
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
        row(
            json!({"name": "deals", "displayName": "Deals", "active": true, "systemCollection": false, "icon": "briefcase"}),
        ),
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
        &[],
        None,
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

/// Kn-dev spec p8/14 R10: a link with no icon of its own takes its route's, then its collection's;
/// a `collections` source's link takes its collection's.
#[test]
fn a_link_takes_its_route_icon_then_its_collection_icon() {
    let link = |collection: &str| json!({"key": collection, "route": "core.app.records", "params": {"collection": collection}});
    let items = served(json!([
        {"key": "home", "route": "core.app.home"},
        {"key": "starred", "route": "core.app.home", "icon": "star"},
        link("deals"),
        link("accounts"),
        {"key": "all", "source": "collections"},
    ]));
    let icons: Vec<(&str, Option<&str>)> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["key"].as_str().unwrap(), i.get("icon").and_then(Value::as_str)))
        .collect();
    assert_eq!(
        icons,
        [
            ("home", Some("home")),
            ("starred", Some("star")),
            ("deals", Some("briefcase")),
            ("accounts", None),
            ("all.accounts", None),
            ("all.deals", Some("briefcase")),
        ]
    );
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
        &[],
        None,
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
    let body = document("acme", user, &[], &[], &menus, &[], &[], Some(&row), |_| false).unwrap();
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

    let none = document("acme", user, &[], &[], &menus, &[], &[], None, |_| false).unwrap();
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
        &RowSchema::new(config_schema(UI_ROUTES)),
    );
    let names: Vec<&str> = kept.iter().map(|row| text(row, "name")).collect();
    assert_eq!(names, ["core.app.home"]);

    let categories = conforming(
        UI_SETUP_CATEGORIES,
        vec![
            category(1, "dataModel", 10),
            row(json!({"id": "x", "name": "broken", "displayName": 5, "group": "core"})),
        ],
        &RowSchema::new(config_schema(UI_SETUP_CATEGORIES)),
    );
    assert_eq!(categories.len(), 1);

    let menus = conforming(
        UI_MENUS,
        vec![
            row(json!({"id": "a", "name": "app", "displayName": "App", "region": "app", "items": [], "ownerId": null})),
            row(json!({"id": "b", "name": "bad", "displayName": "Bad", "region": "app", "items": "nope"})),
        ],
        &RowSchema::new(config_schema(UI_MENUS)),
    );
    let names: Vec<&str> = menus.iter().map(|row| text(row, "name")).collect();
    assert_eq!(names, ["app"]);
}

/// Kn-dev spec p4/16 C12, C17: the manifest has no `moduleBundles` or `isolatedModules` member and
/// includes nothing of `ui-module-bundles` or `ui-isolated-modules`.
#[test]
fn manifest_has_no_module_ui_members() {
    let menus = MenuRows {
        shared: &[],
        favorites: None,
        collections: &[],
        components: &[],
        readable: &|_| false,
    };
    let body = document(
        "acme",
        Uuid::parse_str(USER).unwrap(),
        &[],
        &[],
        &menus,
        &[],
        &[],
        None,
        |_| false,
    )
    .unwrap();
    let relationships = body["data"]["relationships"].as_object().unwrap();
    assert!(!relationships.contains_key("moduleBundles"));
    assert!(!relationships.contains_key("isolatedModules"));
    let included = body["included"].as_array().map(Vec::as_slice).unwrap_or_default();
    assert!(
        included
            .iter()
            .all(|r| r["type"] != "ui-module-bundles" && r["type"] != "ui-isolated-modules")
    );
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
    assert_eq!(home(&rows, None, "INTERNAL", none), json!(APP_HOME));
    assert_eq!(home(&rows, None, "PORTAL", none), json!(PORTAL_HOME));
    assert_eq!(home(&rows, None, "SERVICE", none), Value::Null);
    assert_eq!(
        home(std::slice::from_ref(&app), None, "PORTAL", none),
        Value::Null,
        "missing"
    );
    let mut off = portal.clone();
    off.insert("enabled".into(), json!(false));
    assert_eq!(home(&[off], None, "PORTAL", none), Value::Null, "disabled");
    let closed = route(2, PORTAL_HOME, &["VIEW_SETUP"], json!({"area": "portal"}));
    assert_eq!(
        home(std::slice::from_ref(&closed), None, "PORTAL", none),
        Value::Null,
        "closed"
    );
    assert_eq!(
        home(&[closed], None, "PORTAL", |name| name == "VIEW_SETUP"),
        json!(PORTAL_HOME)
    );
}

/// Kn-dev spec p9/08 R12: a home route the caller cannot open falls back to the type's home.
#[test]
fn a_home_the_caller_cannot_open_falls_back() {
    let app = route(1, APP_HOME, &[], json!({}));
    let mut chosen = route(3, "acme.start", &["VIEW_SETUP"], json!({}));
    chosen.insert("path".into(), json!("/start"));
    let rows = vec![app, chosen];
    let none = |_: &str| false;
    assert_eq!(home(&rows, Some("acme.start"), "INTERNAL", none), json!(APP_HOME));
    assert_eq!(
        home(&rows, Some("acme.start"), "INTERNAL", |n| n == "VIEW_SETUP"),
        json!("acme.start")
    );
    assert_eq!(home(&rows, Some("acme.missing"), "INTERNAL", none), json!(APP_HOME));
    // The node's route serves every user type that may open it.
    let mut open = route(4, "acme.portal-start", &[], json!({"area": "portal"}));
    open.insert("path".into(), json!("/portal/start"));
    assert_eq!(
        home(&[open], Some("acme.portal-start"), "PORTAL", none),
        json!("acme.portal-start")
    );
}

/// Kn-dev spec p9/08 R12: a home route with path parameters falls back to the type's home.
#[test]
fn a_home_with_path_parameters_falls_back() {
    let app = route(1, APP_HOME, &[], json!({}));
    let mut record = route(3, "acme.record", &[], json!({}));
    record.insert("path".into(), json!("/app/o/:collection"));
    let rows = vec![app, record];
    assert_eq!(home(&rows, Some("acme.record"), "INTERNAL", |_| false), json!(APP_HOME));
}

/// Kn-dev spec p8/02 W3: the watch's home lists published, active watch views of area `app`, by
/// name, with their display name as the title.
#[test]
fn watch_views_are_published_active_app_watch_rows_by_name() {
    let view = |name: &str, extra: Value| {
        let mut base = row(json!({
            "name": name,
            "displayName": format!("{name} title"),
            "area": "app",
            "formFactor": "watch",
            "published": true,
            "active": true,
        }));
        base.extend(row(extra));
        base
    };
    let rows = vec![
        view("t.zeta", json!({})),
        view("t.alpha", json!({})),
        view("t.standard", json!({"formFactor": "standard"})),
        view("t.default", json!({"formFactor": null})),
        view("t.draft", json!({"published": false})),
        view("t.hidden", json!({"active": false})),
        view("t.setup", json!({"area": "setup"})),
        view("t.portal", json!({"area": "portal"})),
        view("t.untitled", json!({"displayName": ""})),
    ];
    let candidates = watch_view_candidates(rows);
    let names: Vec<&str> = candidates.iter().map(|row| text(row, "name")).collect();
    assert_eq!(names, ["t.alpha", "t.untitled", "t.zeta"]);
    assert_eq!(
        watch_views(&candidates),
        vec![
            json!({"name": "t.alpha", "title": "t.alpha title"}),
            json!({"name": "t.untitled", "title": "t.untitled"}),
            json!({"name": "t.zeta", "title": "t.zeta title"}),
        ]
    );
}

/// Spec ops/request-latency Part H: the stamp is written from the document itself, never from a
/// copy, and equals [`stamp`]: links, the version and an attributes member it empties are skipped.
#[test]
fn the_stamp_in_place_equals_the_copied_stamp() {
    let body = json!({
        "links": {"self": "/a/api/ui/manifest"},
        "data": {
            "type": "ui-manifests",
            "id": "x",
            "links": {"self": "/b"},
            "attributes": {"z": 1, "a": [1.5, "\u{1}é"], "version": "old"},
            "relationships": {"theme": {"data": null}}
        },
        "included": [{"type": "t", "id": "1", "links": {"self": "/c"}, "attributes": {"b": true}}, 3]
    });
    assert_eq!(stamp_in_place(&body), stamp(&body));
    let only_version = json!({"data": {"type": "t", "id": "1", "attributes": {"version": "v"}}});
    assert_eq!(stamp_in_place(&only_version), stamp(&only_version));
    let document = manifest(&["VIEW_SETUP"]);
    assert_eq!(stamp_in_place(&document), stamp(&document));
}

/// Kn-dev spec p8/10 R8: an agent's record page is the manifest's `detail.page` winner for the
/// same caller, every time: the same rows, the same lost views, the same winner.
#[test]
fn record_page_and_manifest_share_resolution() {
    let mut other = slot("tenant.orders", "detail.page", Some("Member"), 0);
    other.insert("collection".into(), json!("orders"));
    let mut off = slot("tenant.off", "detail.page", Some("Member"), 0);
    off.insert("active".into(), json!(false));
    let rows = vec![
        slot("tenant.general", "detail.page", None, 0),
        slot("tenant.mine", "detail.page", Some("Member"), 9),
        slot("tenant.theirs", "detail.page", Some("Other"), 0),
        slot("tenant.tab", "detail.tab", None, 0),
        other,
        off,
    ];
    for profile in [Some("Member"), Some("Other"), Some("Nobody"), None] {
        for lost in [None, Some("tenant.mine")] {
            let admitted = |rows: Vec<Row>| -> Vec<Row> {
                rows.into_iter()
                    .filter(|row| Some(row["name"].as_str().unwrap()) != lost)
                    .collect()
            };
            let manifest = resolve(admitted(applicable(rows.clone(), profile, false)));
            let expected = manifest
                .iter()
                .find(|row| row["slot"] == "detail.page" && row["collection"] == "tickets")
                .map(|row| row["name"].clone());
            let page = record_page_winner(admitted(record_page_candidates(rows.clone(), profile, "tickets")));
            assert_eq!(page.map(|row| row["name"].clone()), expected, "{profile:?} {lost:?}");
        }
    }
}

/// Kn-dev spec p8/14 R29: the user's locale, else the tenant's default, as BCP 47.
#[test]
fn principal_locale_falls_back_to_tenant_default() {
    assert_eq!(
        super::principal_locale(Some("de_DE"), Some("en_US")).as_deref(),
        Some("de-DE")
    );
    assert_eq!(super::principal_locale(None, Some("en_US")).as_deref(), Some("en-US"));
    assert_eq!(super::principal_locale(Some(" "), Some("fr")).as_deref(), Some("fr"));
    assert_eq!(super::principal_locale(None, None), None);
}

/// Kn-dev spec p9/07 R35: below the root a `setup` route is listed only when it sets `nodeAdmin`;
/// `app` routes are unchanged, and the root sees every row.
#[test]
fn non_root_sees_only_node_admin_setup_routes() {
    let setup = json!({"area": "setup", "chrome": "setup"});
    let rows = vec![
        route(1, "core.users", &["MANAGE_USERS"], setup.clone()),
        route(
            2,
            "core.org.people",
            &["MANAGE_USERS"],
            json!({"area": "setup", "chrome": "setup", "nodeAdmin": true}),
        ),
        route(
            3,
            "core.org.off",
            &["MANAGE_USERS"],
            json!({"area": "setup", "chrome": "setup", "nodeAdmin": false}),
        ),
        route(4, "app.home", &[], json!({})),
    ];
    let names = |rows: &[Row]| rows.iter().map(|r| text(r, "name").to_owned()).collect::<Vec<_>>();
    assert_eq!(names(&at_binding(rows.clone(), false)), ["core.org.people", "app.home"]);
    assert_eq!(names(&at_binding(rows.clone(), true)), names(&rows));
}

/// Kn-dev spec p8/23 R17: a caller's record actions are the active rows of a readable collection
/// with no profile or the caller's, by `sortOrder`, then `name`, in an always-present relationship.
#[test]
fn record_actions_are_the_callers_rows_in_order() {
    let row = |name: &str, collection: &str, profile: Option<&str>, active: bool, order: i64| {
        let mut row = Map::new();
        row.insert("id".into(), json!(Uuid::now_v7().to_string()));
        row.insert("name".into(), json!(name));
        row.insert("collection".into(), json!(collection));
        row.insert("profile".into(), profile.map_or(Value::Null, |p| json!(p)));
        row.insert("active".into(), json!(active));
        row.insert("sortOrder".into(), json!(order));
        row.insert("label".into(), json!(name));
        row.insert("kind".into(), json!("update"));
        row.insert("config".into(), json!({"set": {"status": "done"}}));
        row.insert("placement".into(), json!("menu"));
        row
    };
    let kept = record_actions_for(
        vec![
            row("tenant.b", "shifts", None, true, 1),
            row("tenant.a", "shifts", None, true, 1),
            row("tenant.first", "shifts", Some("staff"), true, 0),
            row("tenant.other-profile", "shifts", Some("admin"), true, 0),
            row("tenant.off", "shifts", None, false, 0),
            row("tenant.unreadable", "secrets", None, true, 0),
        ],
        Some("staff"),
        |name| name == "shifts",
        false,
    );
    let names: Vec<&str> = kept.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["tenant.first", "tenant.a", "tenant.b"]);
    assert!(kept.iter().all(|r| r["scope"] == "record"));
    // Kn-dev spec p8/26 R9: a selection action comes only with RUN_BULK_ACTIONS.
    let selection = |bulk| {
        let mut bar = row("tenant.bar", "shifts", None, true, 0);
        bar.insert("scope".into(), json!("selection"));
        record_actions_for(vec![bar], None, |name| name == "shifts", bulk)
    };
    assert!(selection(false).is_empty());
    assert_eq!(selection(true)[0]["scope"], "selection");
    let menus = MenuRows {
        shared: &[],
        favorites: None,
        collections: &[],
        components: &[],
        readable: &|_| false,
    };
    let body = document(
        "acme",
        Uuid::parse_str(USER).unwrap(),
        &[],
        &[],
        &menus,
        &[],
        &kept,
        None,
        |_| false,
    )
    .unwrap();
    assert_eq!(kn_jsonapi::check::document(&body), Vec::new());
    assert_eq!(
        body["data"]["relationships"]["recordActions"]["data"]
            .as_array()
            .map(Vec::len),
        Some(3)
    );
    assert_eq!(
        included_names(&body, "ui-record-actions"),
        ["tenant.first", "tenant.a", "tenant.b"]
    );
    let none = document(
        "acme",
        Uuid::parse_str(USER).unwrap(),
        &[],
        &[],
        &menus,
        &[],
        &[],
        None,
        |_| false,
    )
    .unwrap();
    assert_eq!(none["data"]["relationships"]["recordActions"]["data"], json!([]));
    // A change to a row changes the stamp (R17).
    assert_ne!(
        body["data"]["attributes"]["version"],
        none["data"]["attributes"]["version"]
    );
}

/// Kn-dev spec p10/09 R14, R33: the rows, their links and the linkages carry wire ids; a type with
/// no prefix keeps what it had, and the document stays a valid compound document.
#[test]
fn the_served_rows_and_linkages_carry_wire_ids() {
    let mut document = manifest(&["VIEW_SETUP", "MANAGE_USERS"]);
    let prefixes = core_model::Prefixes::of([(UI_ROUTES, "uro"), (UI_SETUP_CATEGORIES, "usc")]);
    wire_ids(&mut document, &prefixes);
    let included = document["included"].as_array().unwrap();
    assert!(!included.is_empty());
    for row in included {
        let id = row["id"].as_str().unwrap();
        let prefix = if row["type"] == UI_ROUTES { "uro_" } else { "usc_" };
        assert!(id.starts_with(prefix), "{row}");
        assert!(
            row["links"]["self"].as_str().is_none_or(|link| link.ends_with(id)),
            "{row}"
        );
    }
    let linked = document["data"]["relationships"]["routes"]["data"].as_array().unwrap();
    assert!(!linked.is_empty());
    assert!(
        linked
            .iter()
            .all(|each| each["id"].as_str().unwrap().starts_with("uro_"))
    );
    assert_eq!(kn_jsonapi::check::document(&document), Vec::new());
}

/// Kn-dev spec p11/07 R10: the view Home opens, through its redirects.
#[test]
fn the_home_view_is_where_home_lands() {
    let to =
        |id: u8, name: &str, kind: &str, to: &str| route(id, name, &[], json!({"target": {"kind": kind, "ref": to}}));
    let rows = [
        to(1, APP_HOME, "redirect", "core.app.home"),
        to(2, "core.app.home", "view", "core.home"),
        to(3, "acme.start", "view", "acme.welcome"),
        to(4, "acme.round", "redirect", "acme.and-round"),
        to(5, "acme.and-round", "redirect", "acme.round"),
        to(6, "acme.list", "component", "kn.record-list"),
    ];
    assert_eq!(home_view(&rows, None, "INTERNAL"), Some("core.home"));
    assert_eq!(home_view(&rows, Some("acme.start"), "INTERNAL"), Some("acme.welcome"));
    assert_eq!(home_view(&rows, Some("acme.round"), "INTERNAL"), None, "a loop");
    assert_eq!(home_view(&rows, Some("acme.list"), "INTERNAL"), None, "no view");
    assert_eq!(home_view(&rows, None, "PORTAL"), None);
    assert_eq!(
        home_view(&rows[..1], None, "INTERNAL"),
        None,
        "a target that is not there"
    );
}
