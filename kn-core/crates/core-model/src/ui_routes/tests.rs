//! The package checks over the shell's routes (spec p1/11 finding 23): core's package passes
//! each one, and each one catches the row it exists for.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::*;
use crate::package::core;
use crate::registry::{DEFAULT_REGEX_BACKTRACK_LIMIT, SystemCollectionRegistry};

fn core_routes() -> Vec<RouteRow> {
    routes(&core().unwrap()).unwrap()
}

fn core_categories() -> Vec<CategoryRow> {
    categories(&core().unwrap()).unwrap()
}

fn row(value: Value) -> RouteRow {
    serde_json::from_value(value).unwrap()
}

/// A setup hub entry that passes every check; tests change one thing.
fn setup_row(name: &str, path: &str) -> Value {
    json!({
        "name": name,
        "path": path,
        "area": "setup",
        "chrome": "setup",
        "target": {"kind": "component", "ref": "kn.record-list"},
        "permissions": ["VIEW_SETUP"],
        "setupCategory": "dataModel",
    })
}

fn with(mut value: Value, key: &str, new: Value) -> Value {
    value[key] = new;
    value
}

#[test]
fn core_package_passes_every_check() {
    assert_eq!(check(&core().unwrap()), Vec::<String>::new());
}

#[test]
fn rows_pass_the_schema() {
    assert!(super::rows_pass_the_schema(&core_routes(), &core_categories()).is_empty());

    // Unknown keys and wrong enum values are refused by the shape.
    assert!(serde_json::from_value::<RouteRow>(with(setup_row("x.y", "/y"), "colour", json!("red"))).is_err());
    assert!(serde_json::from_value::<RouteRow>(with(setup_row("x.y", "/y"), "area", json!("admin"))).is_err());
    assert!(serde_json::from_value::<RouteRow>(with(setup_row("x.y", "/y"), "chrome", json!(null))).is_err());
    let bad_target = json!({"kind": "component", "ref": "a", "extra": 1});
    assert!(serde_json::from_value::<RouteRow>(with(setup_row("x.y", "/y"), "target", bad_target)).is_err());

    // Defaults.
    let defaulted = row(setup_row("x.y", "/y"));
    assert!(defaulted.enabled);
    assert_eq!(defaulted.sort_order, 0);

    let bad = [
        row(setup_row("nodot", "/a")),
        row(setup_row("Core.upper", "/b")),
        row(with(setup_row("x.long-title", "/c"), "title", json!("t".repeat(101)))),
        row(with(
            setup_row("x.no-ref", "/d"),
            "target",
            json!({"kind": "component", "ref": ""}),
        )),
        row(with(
            setup_row("x.category", "/e"),
            "setupCategory",
            json!("data-model"),
        )),
        row(with(
            setup_row("x.twice", "/f"),
            "permissions",
            json!(["VIEW_SETUP", "VIEW_SETUP"]),
        )),
        row(with(
            setup_row("x.many", "/g"),
            "permissions",
            json!((0..11).map(|i| format!("P{i}")).collect::<Vec<_>>()),
        )),
        row(with(
            setup_row("x.binding", "/h/:id"),
            "target",
            json!({"kind": "component", "ref": "a", "params": {"id": {"$route": "id", "other": 1}}}),
        )),
    ];
    let problems = super::rows_pass_the_schema(&bad, &[]);
    for name in [
        "nodot",
        "Core.upper",
        "x.long-title",
        "x.no-ref",
        "x.category",
        "x.twice",
        "x.many",
        "x.binding",
    ] {
        assert!(
            problems.iter().any(|p| p.starts_with(&format!("route {name}:"))),
            "{name} is not caught: {problems:?}"
        );
    }

    let category: CategoryRow =
        serde_json::from_value(json!({"name": "a-b", "displayName": "", "group": "core"})).unwrap();
    assert_eq!(super::rows_pass_the_schema(&[], &[category]).len(), 2);
}

#[test]
fn names_unique() {
    assert!(super::names_unique(&core_routes(), &core_categories()).is_empty());

    let twice = [row(setup_row("x.a", "/a")), row(setup_row("x.a", "/b"))];
    let category: CategoryRow =
        serde_json::from_value(json!({"name": "dataModel", "displayName": "D", "group": "core"})).unwrap();
    let problems = super::names_unique(&twice, &[category.clone(), category]);
    assert_eq!(
        problems,
        [
            "route x.a: the name is used twice",
            "setup category dataModel: the name is used twice"
        ]
    );
}

#[test]
fn paths_follow_grammar() {
    assert!(super::paths_follow_grammar(&core_routes()).is_empty());

    for path in ["/", "/a", "/a/:id", "/app/o/:collection/:id/edit", "/v1.2/x_y-z"] {
        assert!(check_path(path).is_ok(), "{path}");
    }
    for path in [
        "",
        "a",
        "/a/",
        "//a",
        "/A",
        "/a/*",
        "/**",
        "/a/:Id",
        "/a/:id/:id",
        "/api",
        "/api/x",
        "/auth/callback",
        "/login",
        "/ui/shell",
        "/ws",
        "/-a",
        "/a b",
    ] {
        assert!(check_path(path).is_err(), "{path} passes");
    }
    assert!(check_path(&format!("/{}", "a".repeat(200))).is_err());
    // A reserved word is fine past the first segment.
    assert!(check_path("/setup/api").is_ok());

    let problems = super::paths_follow_grammar(&[row(setup_row("x.api", "/api/things"))]);
    assert_eq!(problems.len(), 1);
    assert!(problems[0].starts_with("route x.api: path /api/things:"));
}

/// Spec p3/14 C6: `hooks` is the webhook receiver's segment after a slug, so no route row takes
/// it, and none of the packaged rows does.
#[test]
fn hooks_is_a_reserved_segment() {
    assert!(RESERVED_FIRST_SEGMENTS.contains(&"hooks"));
    for path in ["/hooks", "/hooks/orders", "/hooks/:flow"] {
        assert_eq!(check_path(path), Err(PathProblem::Reserved), "{path}");
    }
    assert!(check_path("/webhooks").is_ok());
    assert!(check_path("/setup/hooks").is_ok());
    for route in core_routes() {
        assert!(
            route.path != "/hooks" && !route.path.starts_with("/hooks/"),
            "{}",
            route.path
        );
    }
}

/// Kn-dev spec p4/14 C3: `module-ui` is the isolated module UI route's segment after a slug, so no
/// route row takes it, and none of the packaged rows does.
#[test]
fn module_ui_is_a_reserved_segment() {
    assert!(RESERVED_FIRST_SEGMENTS.contains(&"module-ui"));
    for path in ["/module-ui", "/module-ui/acme"] {
        assert_eq!(check_path(path), Err(PathProblem::Reserved), "{path}");
    }
    assert!(check_path("/module-uis").is_ok());
    for route in core_routes() {
        assert!(
            route.path != "/module-ui" && !route.path.starts_with("/module-ui/"),
            "{}",
            route.path
        );
    }
}

#[test]
fn bindings_name_path_parameters() {
    assert!(super::bindings_name_path_parameters(&core_routes()).is_empty());

    let nested = json!({"kind": "component", "ref": "a", "params": {"f": {"filter": [{"id": {"$route": "id"}}]}}});
    let problems = super::bindings_name_path_parameters(&[row(with(setup_row("x.a", "/a/:key"), "target", nested))]);
    assert_eq!(problems, ["route x.a: params bind :id, which its path lacks"]);
}

#[test]
fn no_two_enabled_rows_share_a_pattern() {
    assert!(super::no_two_enabled_rows_share_a_pattern(&core_routes()).is_empty());

    let clash = [
        row(setup_row("x.a", "/things/:id")),
        row(setup_row("x.b", "/things/:key")),
    ];
    assert_eq!(
        super::no_two_enabled_rows_share_a_pattern(&clash),
        ["route x.b: its path matches the same URLs as route x.a"]
    );
    // A literal next to a parameter is not a clash (the literal wins), nor is a disabled row.
    let literal = [
        row(setup_row("x.a", "/things/:id")),
        row(setup_row("x.b", "/things/new")),
    ];
    assert!(super::no_two_enabled_rows_share_a_pattern(&literal).is_empty());
    let disabled = [
        row(setup_row("x.a", "/a")),
        row(with(setup_row("x.b", "/a"), "enabled", json!(false))),
    ];
    assert!(super::no_two_enabled_rows_share_a_pattern(&disabled).is_empty());
}

#[test]
fn redirect_and_category_targets_exist() {
    assert!(super::redirect_and_category_targets_exist(&core_routes(), &core_categories()).is_empty());

    let redirect = with(
        setup_row("x.a", "/a"),
        "target",
        json!({"kind": "redirect", "ref": "x.gone"}),
    );
    let category = with(setup_row("x.b", "/b"), "setupCategory", json!("nowhere"));
    let problems = super::redirect_and_category_targets_exist(&[row(redirect), row(category)], &core_categories());
    assert_eq!(
        problems,
        [
            "route x.a: redirects to x.gone, which is not a route",
            "route x.b: setupCategory nowhere is not a setup category"
        ]
    );
}

#[test]
fn permissions_are_known() {
    let package = core().unwrap();
    let known = known_permissions(&package);
    assert!(super::permissions_are_known(&core_routes(), &known).is_empty());

    let unknown = with(
        setup_row("x.a", "/a"),
        "permissions",
        json!(["VIEW_SETUP", "MAKE_COFFEE"]),
    );
    assert_eq!(
        super::permissions_are_known(&[row(unknown)], &known),
        ["route x.a: MAKE_COFFEE is not a known system permission"]
    );
    assert!(super::permissions_are_known(&[row(setup_row("x.a", "/a"))], &BTreeSet::new()).len() == 1);
}

#[test]
fn setup_routes_carry_a_permission() {
    assert!(super::setup_routes_carry_a_permission(&core_routes()).is_empty());

    let none = with(setup_row("x.a", "/a"), "permissions", json!(null));
    let empty = with(setup_row("x.b", "/b"), "permissions", json!([]));
    let app = with(
        with(setup_row("x.c", "/c"), "area", json!("app")),
        "permissions",
        json!(null),
    );
    assert_eq!(
        super::setup_routes_carry_a_permission(&[row(none), row(empty), row(app)]),
        [
            "route x.a: a setup route needs at least one permission",
            "route x.b: a setup route needs at least one permission"
        ]
    );
}

/// Spec p2/41 R6: a setup row of a package lists setup-grade permissions only.
#[test]
fn setup_routes_list_only_setup_grade() {
    let core = core().unwrap();
    let grade = crate::registry::setup_grade_permissions(&core);
    assert!(super::setup_routes_list_only_setup_grade(&core_routes(), &grade).is_empty());
    let member = with(
        setup_row("x.a", "/a"),
        "permissions",
        json!(["VIEW_SETUP", "API_ACCESS"]),
    );
    let app = with(
        with(setup_row("x.b", "/b"), "area", json!("app")),
        "permissions",
        json!(["MANAGE_LISTVIEWS"]),
    );
    assert_eq!(
        super::setup_routes_list_only_setup_grade(&[row(member), row(app)], &grade),
        ["route x.a: API_ACCESS is not setup-grade, so a setup route may not list it"]
    );
}

/// Spec p2/41 C6: a row is a hub entry exactly when it has a `setupCategory`. The golden file
/// lists the seeded entries, so a setup page that loses its category (the reference's finding) or
/// a new one fails here until the file is updated on purpose.
#[test]
fn seeded_hub_entries_match_the_golden() {
    let golden: Vec<&str> = include_str!("hub-entries.golden")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert_eq!(
        hub_entries(&core_routes()),
        golden,
        "update crates/core-model/src/ui_routes/hub-entries.golden on purpose"
    );
}

#[test]
fn setup_rows_target_views() {
    let package = core().unwrap();
    assert!(super::setup_rows_target_views(&core_routes(), &super::setup_views(&package)).is_empty());

    let views = BTreeSet::from(["x.view".to_owned()]);
    let view = with(
        setup_row("x.a", "/a"),
        "target",
        json!({"kind": "view", "ref": "x.view"}),
    );
    let missing = with(
        setup_row("x.b", "/b"),
        "target",
        json!({"kind": "view", "ref": "x.gone"}),
    );
    let component = with(
        setup_row("x.c", "/c"),
        "target",
        json!({"kind": "component", "ref": "kn.record-list"}),
    );
    let app = with(
        with(setup_row("x.d", "/d"), "area", json!("app")),
        "target",
        json!({"kind": "component", "ref": "kn.record-list"}),
    );
    assert_eq!(
        super::setup_rows_target_views(&[row(view), row(missing), row(component), row(app)], &views),
        [
            "route x.b: view x.gone is not a published, active setup view of the package",
            "route x.c: a setup route targets a view (spec p2/41)"
        ]
    );
}

/// The registry refuses a package whose routes fail a check.
#[test]
fn registry_build_runs_the_checks() {
    let mut package = crate::package::core_without_platform();
    let file = package.records.iter_mut().find(|f| f.collection == UI_ROUTES).unwrap();
    file.records
        .push(setup_row("x.bad", "/api/x").as_object().unwrap().clone());
    let problems =
        SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap_err();
    assert!(
        problems.iter().any(|p| p.starts_with("route x.bad: path /api/x:")),
        "{problems:?}"
    );
}

/// Spec p2/09 replaces the exposed-key fixture with the actual generated catalog.
#[test]
fn component_refs_are_known_keys() {
    let problems = crate::components::check(&core().unwrap(), &[]);
    assert!(problems.is_empty(), "{problems:?}");
    let setup = core_routes().into_iter().find(|row| row.name == "core.setup").unwrap();
    assert_eq!(setup.target.reference, "core.setup");
}

/// Kn-dev spec p4/08 C13: `/m/<moduleId>` is the modules' path space, so no route the
/// distribution seeds is there, and a module's route never collides with a core one.
#[test]
fn no_seeded_route_path_starts_m() {
    let seeded: Vec<String> = core_routes()
        .into_iter()
        .map(|route| route.path)
        .filter(|path| path == "/m" || path.starts_with("/m/"))
        .collect();
    assert!(seeded.is_empty(), "{seeded:?}");
}

/// Kn-dev spec p9/07 R34, R35: the node-admin area is the `core.org.*` setup rows, each
/// `nodeAdmin`, listing `MANAGE_USERS` or `MANAGE_ORG_TREE`; no other seeded row sets it, and a
/// row without the member reads `false`.
#[test]
fn org_routes_are_node_admin() {
    let routes = core_routes();
    let org: Vec<&RouteRow> = routes.iter().filter(|r| r.name.starts_with("core.org.")).collect();
    let names: BTreeSet<&str> = org.iter().map(|r| r.name.as_str()).collect();
    for name in [
        "core.org.people",
        "core.org.people.detail",
        "core.org.people.invite",
        "core.org.people.assignments.new",
        "core.org.nodes",
        "core.org.nodes.detail",
        "core.org.nodes.edit",
        "core.org.assignments.new",
        "core.org.assignments.edit",
    ] {
        assert!(names.contains(name), "{name} is seeded");
    }
    for row in &org {
        assert!(row.node_admin, "{} is node-admin", row.name);
        assert_eq!(row.area, Area::Setup);
        assert!(
            row.permissions()
                .iter()
                .all(|p| p == "MANAGE_USERS" || p == "MANAGE_ORG_TREE"),
            "{}",
            row.name
        );
    }
    assert!(
        routes
            .iter()
            .filter(|r| r.node_admin)
            .all(|r| r.name.starts_with("core.org.")),
        "only the node-admin area"
    );
    assert!(!row(setup_row("x.y", "/x")).node_admin);
}

/// Kn-dev spec p9/13 R1, R9, R15: the console's routes are setup routes a node admin is offered
/// (`nodeAdmin`), each behind the one permission its page needs, its parameter in its path and its
/// target the view of its own name; the hub `core.setup` is never offered below the root.
#[test]
fn console_routes_are_node_admin() {
    let routes = core_routes();
    for (name, permission, parameters) in [
        ("core.org.nodes", "MANAGE_ORG_TREE", vec![]),
        ("core.org.nodes.detail", "MANAGE_ORG_TREE", vec!["id"]),
        ("core.org.nodes.edit", "MANAGE_ORG_TREE", vec!["id"]),
        ("core.org.assignments.new", "MANAGE_USERS", vec!["orgNode"]),
        ("core.org.assignments.edit", "MANAGE_USERS", vec!["id"]),
    ] {
        let route = routes
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("{name} is seeded"));
        assert!(route.node_admin, "{name} is node-admin");
        assert_eq!(route.area, Area::Setup, "{name}");
        assert_eq!(route.permissions(), [permission.to_owned()], "{name}");
        assert_eq!(route.parameters(), parameters, "{name}");
        assert_eq!(route.target.kind, TargetKind::View, "{name}");
        assert_eq!(route.target.reference, name, "{name}");
        assert!(route.enabled, "{name}");
    }
    let hub = routes.iter().find(|r| r.name == "core.setup").unwrap();
    assert!(!hub.node_admin, "the hub reads root collections");
}

/// Kn-dev spec p9/07 R34: the People pages invite (`core.org.people.invite`, its own view) and
/// add an assignment from a person's page (`core.org.people.assignments.new`, the assignment form
/// of p9/13 R15 with `user` from the path), each `nodeAdmin` behind `MANAGE_USERS`.
#[test]
fn people_routes_invite_and_assign() {
    let routes = core_routes();
    for (name, path, target, parameters) in [
        (
            "core.org.people.invite",
            "/org/people/invite",
            "core.org.people.invite",
            vec![],
        ),
        (
            "core.org.people.assignments.new",
            "/org/people/:user/assignments/new",
            "core.org.assignments.new",
            vec!["user"],
        ),
    ] {
        let route = routes
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("{name} is seeded"));
        assert!(route.node_admin, "{name} is node-admin");
        assert_eq!(route.area, Area::Setup, "{name}");
        assert_eq!(route.path, path, "{name}");
        assert_eq!(route.permissions(), ["MANAGE_USERS".to_owned()], "{name}");
        assert_eq!(route.parameters(), parameters, "{name}");
        assert_eq!(route.target.kind, TargetKind::View, "{name}");
        assert_eq!(route.target.reference, target, "{name}");
        assert!(route.enabled, "{name}");
    }
}
