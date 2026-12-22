#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn routes() -> BTreeMap<String, Vec<String>> {
    BTreeMap::from([
        ("core.app.home".to_owned(), vec![]),
        ("core.app.records".to_owned(), vec!["collection".to_owned()]),
    ])
}

fn pointers(items: &Value, personal: bool) -> Vec<String> {
    check_items(
        items,
        &Tree {
            routes: &routes(),
            personal,
        },
    )
    .iter()
    .map(|e| e.field.clone().unwrap())
    .collect()
}

/// The spec's sample menu is a good tree.
#[test]
fn every_kind_of_item_passes() {
    let items = json!([
        { "key": "home", "route": "core.app.home", "areas": ["app"] },
        { "key": "accounts", "label": "Accounts", "route": "core.app.records",
          "params": { "collection": "accounts" }, "query": { "view": "my-open" } },
        { "key": "reports", "label": "Reports", "children": [
            { "key": "pipeline", "route": "core.app.records", "params": { "collection": "deals" } },
            { "key": "more", "source": "collections" },
        ] },
        { "key": "admin", "source": "setup-categories" },
        { "key": "out", "action": "shell.sign-out", "label": "Leave" },
    ]);
    assert_eq!(pointers(&items, false), Vec::<String>::new());
}

/// R5, R9: every bad position is reported at once.
#[test]
fn a_bad_tree_reports_each_position() {
    let items = json!([
        { "key": "params", "route": "core.app.records" },
        { "key": "deep", "label": "Deep", "children": [
            { "key": "inner", "label": "Inner", "children": [{ "key": "x", "route": "core.app.home" }] },
        ] },
        { "key": "both", "route": "core.app.home", "children": [{ "key": "c", "route": "core.app.home" }] },
        { "key": "params", "route": "core.app.home" },
        { "key": "bad key", "route": "core.app.home" },
        { "key": "no-label", "children": [{ "key": "d", "route": "core.app.home" }] },
        { "key": "empty", "label": "Empty", "children": [] },
        { "key": "sub", "label": "S", "children": [{ "key": "e", "source": "setup-categories" }] },
        { "key": "act", "action": "shell.nope" },
        { "key": "src", "source": "collections", "label": "No" },
        { "key": "q", "route": "core.app.home", "query": { "Bad": "x" } },
        { "key": "extra", "route": "core.app.home", "params": { "no": "x" } },
    ]);
    assert_eq!(
        pointers(&items, false),
        [
            "items/0/params",
            "items/1/children/0",
            "items/2",
            "items/3/key",
            "items/4/key",
            "items/5/label",
            "items/6/children",
            "items/7/children/0/source",
            "items/8/action",
            "items/9/label",
            "items/10/query",
            "items/11/params",
        ]
    );
}

/// An unknown route is G1's error, not a parameter error.
#[test]
fn an_unknown_route_is_left_to_the_reference_guard() {
    assert_eq!(
        pointers(&json!([{ "key": "a", "route": "core.gone" }]), false),
        Vec::<String>::new()
    );
}

/// Personal menus hold links only.
#[test]
fn a_personal_menu_holds_links_only() {
    let items = json!([
        { "key": "a", "route": "core.app.home" },
        { "key": "g", "label": "G", "children": [{ "key": "b", "route": "core.app.home" }] },
        { "key": "c", "action": "shell.sign-out" },
    ]);
    assert_eq!(pointers(&items, true), ["items/1", "items/2"]);
}

/// The lockout guard names the region's way out.
#[test]
fn the_region_rows_keep_their_way_out() {
    let home = json!([{ "key": "home", "route": "core.app.home" }]);
    assert!(lockout(Some("user"), &home).is_some());
    assert!(lockout(Some("setup"), &home).is_some());
    assert!(lockout(Some("app"), &home).is_none());
    assert!(lockout(None, &home).is_none());
    assert!(lockout(Some("user"), &json!([{ "key": "o", "action": "shell.sign-out" }])).is_none());
    assert!(lockout(Some("setup"), &json!([{ "key": "s", "route": "core.setup" }])).is_none());
    assert!(lockout(Some("setup"), &json!([{ "key": "s", "source": "setup-categories" }])).is_none());
}

/// Links and groups count, children included; sources and actions do not.
#[test]
fn links_and_groups_count_toward_the_limit() {
    let items = json!([
        { "key": "a", "route": "core.app.home" },
        { "key": "g", "label": "G", "children": [{ "key": "b", "route": "core.app.home" }] },
        { "key": "s", "source": "collections" },
        { "key": "o", "action": "shell.sign-out" },
    ]);
    assert_eq!(counted(items.as_array().unwrap()), 3);
}

fn coded(items: &Value) -> Vec<(String, String)> {
    check_items(
        items,
        &Tree {
            routes: &routes(),
            personal: false,
        },
    )
    .into_iter()
    .map(|e| (e.field.unwrap(), e.code.unwrap()))
    .collect()
}

/// Kn-dev spec p9/13 R5: a menu keeps `{"$user": "id"}` only; `{"$user": "orgNode"}` is
/// `invalidToken` at the value, whatever field it stands on.
#[test]
fn org_node_token_refused() {
    let count = |field: &str, value: Value| json!([{ "key": "a", "route": "core.app.home", "count": { "collection": "org-nodes", "filters": [{ "field": field, "op": "eq", "value": value }] } }]);
    let at = "items/0/count/filters/0/value".to_owned();
    for field in ["id", "parent", "name"] {
        assert_eq!(
            coded(&count(field, json!({ "$user": "orgNode" }))),
            vec![(at.clone(), "invalidToken".to_owned())],
            "{field}"
        );
    }
    assert_eq!(coded(&count("owner", json!({ "$user": "id" }))), vec![]);
}

/// Kn-dev spec p3/12 C10: a link's count, its operator (`enum`) and its value token
/// (`invalidToken`), each at its pointer; the collection and fields are the reference guard's and
/// the author's read scope's (`kn-core` `authz_it::menus`).
#[test]
fn count_checks() {
    let count = |filters: Value| json!([{ "key": "a", "route": "core.app.home", "count": { "collection": "tasks", "filters": filters } }]);
    let user = json!({ "$user": "id" });
    let good = count(
        json!([{ "field": "owner", "op": "eq", "value": user }, { "field": "open", "op": "eq", "value": true }, { "field": "n", "op": "eq", "value": 3 }]),
    );
    assert_eq!(coded(&good), vec![]);
    let at = "items/0/count";
    assert_eq!(
        coded(&count(json!([{ "field": "owner", "op": "gt", "value": "x" }]))),
        vec![(format!("{at}/filters/0/op"), "enum".to_owned())]
    );
    for token in [
        json!({ "$route": "id" }),
        json!({ "$user": "email" }),
        json!({ "$user": "id", "x": 1 }),
    ] {
        assert_eq!(
            coded(&count(json!([{ "field": "owner", "op": "eq", "value": token }]))),
            vec![(format!("{at}/filters/0/value"), "invalidToken".to_owned())]
        );
    }
    assert_eq!(
        coded(&count(json!([]))),
        vec![(format!("{at}/filters"), "menuItem".to_owned())]
    );
    let four = Value::Array(vec![json!({ "field": "a", "op": "eq", "value": 1 }); 4]);
    assert_eq!(
        coded(&count(four)),
        vec![(format!("{at}/filters"), "menuItem".to_owned())]
    );
    let group =
        json!([{ "key": "g", "label": "G", "children": [{ "key": "c", "route": "core.app.home" }], "count": {} }]);
    assert_eq!(coded(&group), vec![("items/0/count".to_owned(), "menuItem".to_owned())]);
}

/// C10, C14: every link that carries a count is counted, children included.
#[test]
fn counts_are_counted_per_menu() {
    let count = json!({ "collection": "tasks", "filters": [{ "field": "a", "op": "eq", "value": 1 }] });
    let items = json!([
        { "key": "a", "route": "core.app.home", "count": count },
        { "key": "g", "label": "G", "children": [{ "key": "b", "route": "core.app.home", "count": count }, { "key": "c", "route": "core.app.home" }] },
        { "key": "s", "source": "collections" },
    ]);
    assert_eq!(counts(&items), 2);
}

/// Kn-dev spec p8/27 R14: the `bar` region's bell counts the unread rows with `isnull`, which
/// takes a boolean; `shell.profile` is an action; `eq` keeps its tokens.
#[test]
fn bar_region_and_isnull_count() {
    let count = |filter: Value| json!([{ "key": "bell", "route": "core.app.home", "count": { "collection": "notifications", "filters": [filter] } }]);
    let at = "items/0/count/filters/0/value";
    assert_eq!(
        coded(&count(json!({ "field": "readAt", "op": "isnull", "value": true }))),
        vec![]
    );
    assert_eq!(
        coded(&count(json!({ "field": "readAt", "op": "isnull", "value": false }))),
        vec![]
    );
    assert_eq!(
        coded(&count(json!({ "field": "readAt", "op": "isnull", "value": "yes" }))),
        vec![(at.to_owned(), "menuItem".to_owned())]
    );
    assert_eq!(
        coded(&count(json!({ "field": "readAt", "op": "isnull" }))),
        vec![(at.to_owned(), "menuItem".to_owned())]
    );
    let profile = json!([{ "key": "profile", "action": "shell.profile" }]);
    assert_eq!(pointers(&profile, false), Vec::<String>::new());
    assert!(ACTIONS.contains(&"shell.profile"));
}
