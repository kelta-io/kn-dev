use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::*;

fn record(value: Value) -> Record {
    let Value::Object(map) = value else { unreachable!() };
    map
}

fn route(name: &str, path: &str, target: Value) -> Record {
    record(json!({"name": name, "path": path, "area": "app", "chrome": "app", "target": target, "enabled": true}))
}

fn view_route(name: &str, path: &str) -> Record {
    route(name, path, json!({"kind": "view", "ref": "tenant.view"}))
}

fn target_of(row: &Record) -> Target {
    serde_json::from_value(row["target"].clone()).unwrap()
}

fn page() -> Record {
    record(json!({"key": "kn.page", "placements": ["route"], "propsSchema": {
        "type": "object", "additionalProperties": false,
        "properties": {"collection": {"type": "string"}, "size": {"type": "integer"}}
    }}))
}

fn view() -> Record {
    record(json!({"name": "tenant.view", "area": "app", "active": true, "published": true}))
}

/// The codes of a create, with `others` and a published app view and `kn.page` to name.
fn codes(after: &Record, others: &[Record]) -> Vec<String> {
    let (component, view) = (page(), view());
    let setup_keys: BTreeSet<&str> = ["core.setup-hub"].into();
    let permissions: BTreeSet<&str> = ["VIEW_SETUP", "API_ACCESS", "MANAGE_LISTVIEWS", "MANAGE_TENANTS"].into();
    let facts = Facts {
        recorded: false,
        others,
        component: (after["target"]["ref"] == "kn.page").then_some(&component),
        view: (after["target"]["ref"] == "tenant.view").then_some(&view),
        setup_keys: &setup_keys,
        permissions: &permissions,
    };
    row_errors(None, after, &target_of(after), &facts)
        .iter()
        .map(|e| e.code().to_owned())
        .collect()
}

#[test]
fn a_good_row_passes() {
    assert!(codes(&view_route("tenant.a", "/a"), &[]).is_empty());
}

#[test]
fn a_package_name_is_refused() {
    assert_eq!(codes(&view_route("core.mine", "/a"), &[]), [NAME_RESERVED]);
}

#[test]
fn every_reserved_segment_is_refused() {
    for path in [
        "/api/x",
        "/auth",
        "/login",
        "/ui/x",
        "/ws",
        "/internal",
        "/actuator/health",
    ] {
        assert_eq!(codes(&view_route("tenant.a", path), &[]), [PATH_RESERVED], "{path}");
    }
}

#[test]
fn enabled_rows_may_not_match_the_same_urls() {
    let other = view_route("tenant.b", "/a/:x");
    assert_eq!(
        codes(&view_route("tenant.a", "/a/:y"), std::slice::from_ref(&other)),
        [PATH_COLLISION]
    );
    assert!(codes(&view_route("tenant.a", "/a/new"), std::slice::from_ref(&other)).is_empty());
    let mut disabled = view_route("tenant.a", "/a/:y");
    disabled.insert("enabled".into(), json!(false));
    assert!(codes(&disabled, std::slice::from_ref(&other)).is_empty());
}

#[test]
fn a_redirect_opens_and_fills_its_parameters() {
    let target = |r: &str| json!({"kind": "redirect", "ref": r});
    let record = view_route("core.record", "/o/:id");
    let mut off = view_route("tenant.off", "/off");
    off.insert("enabled".into(), json!(false));
    let others = [record, off];
    let at = |path: &str, r: &str| codes(&route("tenant.a", path, target(r)), &others);
    assert_eq!(at("/a", "core.record"), [PARAM_UNBOUND]);
    assert!(at("/a/:id", "core.record").is_empty());
    assert_eq!(at("/a", "tenant.off"), [TARGET_UNAVAILABLE]);
    assert_eq!(at("/a", "tenant.none"), [TARGET_UNAVAILABLE]);
    assert_eq!(at("/a", "tenant.a"), [TARGET_UNAVAILABLE]);
}

#[test]
fn a_component_is_routable_and_its_params_fit() {
    let target = |params: Value| json!({"kind": "component", "ref": "kn.page", "params": params});
    let at = |path: &str, params: Value| codes(&route("tenant.a", path, target(params)), &[]);
    assert!(at("/a", json!({"collection": "users"})).is_empty());
    assert!(at("/a/:c", json!({"collection": {"$route": "c"}})).is_empty());
    assert_eq!(at("/a", json!({"collection": {"$route": "c"}})), [PARAM_UNBOUND]);
    assert_eq!(at("/a", json!({"size": "big"})), [TARGET_INVALID]);
    assert_eq!(at("/a", json!({"other": 1})), [TARGET_INVALID]);
    let missing = route("tenant.a", "/a", json!({"kind": "component", "ref": "kn.none"}));
    assert_eq!(codes(&missing, &[]), [TARGET_UNAVAILABLE]);
}

#[test]
fn a_view_is_usable_when_the_row_is_enabled() {
    let missing = route("tenant.a", "/a", json!({"kind": "view", "ref": "tenant.none"}));
    assert_eq!(codes(&missing, &[]), [TARGET_UNAVAILABLE]);
    let shadowed = route(
        "tenant.a",
        "/a/:id",
        json!({"kind": "view", "ref": "tenant.view", "params": {"id": "x"}}),
    );
    assert_eq!(codes(&shadowed, &[]), [TARGET_INVALID]);
}

#[test]
fn an_external_target_is_a_safe_absolute_url() {
    let at = |url: &str| codes(&route("tenant.a", "/a", json!({"kind": "external", "url": url})), &[]);
    for url in [
        "https://example.com/",
        "http://example.com",
        "mailto:a@example.com",
        "tel:+15550100",
    ] {
        assert!(at(url).is_empty(), "{url}");
    }
    let long = format!("https://example.com/{}", "a".repeat(2048));
    for url in [
        "javascript:alert(1)",
        "data:text/html,x",
        "//example.com/x",
        "/relative",
        "https://user:secret@example.com/",
        "https:example.com",
        "https://exa mple.com/",
        long.as_str(),
    ] {
        assert_eq!(at(url), [EXTERNAL_INVALID], "{url}");
    }
    let bound = route(
        "tenant.a",
        "/a/:id",
        json!({"kind": "external", "url": "https://example.com/"}),
    );
    assert_eq!(codes(&bound, &[]), [EXTERNAL_INVALID]);
    let mut setup = route(
        "tenant.a",
        "/a",
        json!({"kind": "external", "url": "https://example.com/"}),
    );
    setup.insert("area".into(), json!("setup"));
    setup.insert("permissions".into(), json!(["VIEW_SETUP"]));
    assert_eq!(codes(&setup, &[]), [EXTERNAL_INVALID]);
}

#[test]
fn a_member_route_names_no_setup_code() {
    let hub = route("tenant.a", "/a", json!({"kind": "component", "ref": "core.setup-hub"}));
    assert_eq!(codes(&hub, &[]), [SETUP_CODE]);
    let params = route(
        "tenant.a",
        "/a",
        json!({"kind": "component", "ref": "kn.page", "params": {"collection": "core.setup-hub"}}),
    );
    assert_eq!(codes(&params, &[]), [SETUP_CODE]);
    let mut chrome = view_route("tenant.a", "/a");
    chrome.insert("chrome".into(), json!("setup"));
    assert_eq!(codes(&chrome, &[]), [SETUP_CODE]);
}

#[test]
fn a_setup_row_keeps_a_known_permission() {
    let mut row = view_route("tenant.a", "/a");
    row.insert("area".into(), json!("setup"));
    row.insert("chrome".into(), json!("setup"));
    assert_eq!(codes(&row, &[]), [SETUP_PERMISSION]);
    row.insert("permissions".into(), json!(["NOT_A_PERMISSION"]));
    assert_eq!(codes(&row, &[]), [PERMISSION_UNKNOWN]);
    row.insert("permissions".into(), json!(["VIEW_SETUP"]));
    assert!(codes(&row, &[]).is_empty());
}

/// Spec p2/41 R6 (X13): a setup row lists setup-grade permissions only, and at least one: a
/// member's permission is refused alone and beside a setup-grade one. An app row may list any.
#[test]
fn a_setup_route_cannot_open_to_a_member_permission() {
    let mut row = view_route("tenant.a", "/a");
    row.insert("area".into(), json!("setup"));
    row.insert("chrome".into(), json!("setup"));
    for list in [
        json!(["API_ACCESS"]),
        json!(["MANAGE_LISTVIEWS"]),
        json!(["VIEW_SETUP", "API_ACCESS"]),
    ] {
        row.insert("permissions".into(), list.clone());
        assert_eq!(codes(&row, &[]), [SETUP_PERMISSION], "{list}");
    }
    row.insert("permissions".into(), json!(["MANAGE_TENANTS"]));
    assert!(codes(&row, &[]).is_empty(), "MANAGE_TENANTS is setup-grade");
    let mut app = view_route("tenant.b", "/b");
    app.insert("permissions".into(), json!(["API_ACCESS", "MANAGE_LISTVIEWS"]));
    assert!(codes(&app, &[]).is_empty());
}

#[test]
fn a_disabled_row_refuses_while_an_enabled_redirect_names_it() {
    let before = view_route("tenant.a", "/a");
    let mut after = before.clone();
    after.insert("enabled".into(), json!(false));
    let redirect = route("tenant.b", "/b", json!({"kind": "redirect", "ref": "tenant.a"}));
    let refusal = disable_refusal(Some(&before), &after, std::slice::from_ref(&redirect));
    let Some(WriteError::Conflict { code, meta, .. }) = refusal else {
        panic!("not refused");
    };
    assert_eq!(code, IN_USE);
    assert_eq!(meta["dependants"][0]["key"], "tenant.b");
    assert!(disable_refusal(Some(&before), &after, &[]).is_none());
    assert!(disable_refusal(Some(&after), &after, std::slice::from_ref(&redirect)).is_none());
}

#[test]
fn a_new_path_keeps_its_redirects_filled() {
    let before = view_route("tenant.a", "/a");
    let after = view_route("tenant.a", "/a/:id");
    let redirect = route("tenant.b", "/b", json!({"kind": "redirect", "ref": "tenant.a"}));
    let setup_keys = BTreeSet::new();
    let permissions = BTreeSet::new();
    let others = [redirect];
    let facts = Facts {
        recorded: false,
        others: &others,
        component: None,
        view: None,
        setup_keys: &setup_keys,
        permissions: &permissions,
    };
    let errors = dependant_errors(Some(&before), &after, &facts);
    assert_eq!(errors[0].code(), PARAM_UNBOUND);
}

#[test]
fn an_unchanged_target_does_not_check_stored_params() {
    let (component, setup_keys, permissions) = (page(), BTreeSet::new(), BTreeSet::new());
    let stored = route(
        "tenant.a",
        "/a",
        json!({"kind": "component", "ref": "kn.page", "params": {"legacy": true}}),
    );
    let facts = Facts {
        recorded: false,
        others: &[],
        component: Some(&component),
        view: None,
        setup_keys: &setup_keys,
        permissions: &permissions,
    };
    assert!(row_errors(Some(&stored), &stored, &target_of(&stored), &facts).is_empty());
}

/// Spec p2/41 C8: a category's label and group are not blank.
#[test]
fn a_category_keeps_a_label_and_a_group() {
    let good = record(json!({"name": "mine", "displayName": "Mine", "group": "core"}));
    assert!(category_errors(&good).is_empty());
    let blank = record(json!({"name": "mine", "displayName": "  ", "group": ""}));
    let codes: Vec<String> = category_errors(&blank).iter().map(|e| e.pointer()).collect();
    assert_eq!(codes, ["/data/attributes/displayName", "/data/attributes/group"]);
}
