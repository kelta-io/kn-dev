//! The shell's route rows and setup categories as package data (spec p1/11 → `ui-routes` and
//! `ui-setup-categories`), and the package checks over them.
//!
//! A row's shape is kn-protocol's `schemas/ui/ui-route.v1.schema.json` (with
//! `ui-route-target.v1`): [`RouteRow`] mirrors it with unknown keys refused, and kn-protocol
//! validates the same seeded rows as that schema's `examples`. [`check`] runs every package check
//! over a package's `records/ui-routes.json`; each check is its own function and its own named
//! test. A row is a setup hub entry exactly when it has a `setupCategory` (spec p2/41 C6), and a
//! golden file of the seeded entries keeps the reference's "8 setup routes have no hub entry"
//! finding caught.
//! A tenant's route write runs the same rules as core-authz's `routes` hook (spec p2/33), through
//! the functions here that take one row.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

use crate::package::Package;
use crate::registry::known_permissions;

/// The route collection.
pub const UI_ROUTES: &str = "ui-routes";
/// The setup hub's category collection.
pub const UI_SETUP_CATEGORIES: &str = "ui-setup-categories";

/// First path segments a route may not use: the edge and the shell own them under the slug.
/// `module-ui` is the isolated module UI route's (kn-dev spec p4/14 C3).
pub const RESERVED_FIRST_SEGMENTS: [&str; 11] = [
    "api",
    "auth",
    "hooks",
    "connector-events",
    "login",
    "modules",
    "module-ui",
    "ui",
    "ws",
    "internal",
    "actuator",
];

/// At most this many permissions on a route.
pub const MAX_PERMISSIONS: usize = 10;

/// Who a route is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Area {
    /// The setup area.
    Setup,
    /// The end-user app.
    App,
    /// The portal: `PORTAL` callers get these rows and no others (spec p2/33 R19).
    Portal,
}

/// The frame around a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Chrome {
    /// Setup header and breadcrumb.
    Setup,
    /// End-user header and navigation.
    App,
    /// No frame.
    None,
}

/// What a target renders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    /// A page component of the shell's registry.
    Component,
    /// Another route, by name.
    Redirect,
    /// A declarative view, by name (spec p2/29): the shell's `shell.view` with `name` set.
    View,
    /// An absolute URL outside the app (spec p2/33 R13).
    External,
}

/// `ui-route-target.v1`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// `component`, `redirect`, `view` or `external`.
    pub kind: TargetKind,
    /// A page-component key, a route name or a view name; empty for `external`.
    #[serde(rename = "ref", default)]
    pub reference: String,
    /// The component's props; `{"$route": "<parameter>"}` binds a path parameter.
    #[serde(default)]
    pub params: Option<Map<String, Value>>,
    /// `external`: the absolute URL.
    #[serde(default)]
    pub url: Option<String>,
    /// `external`: open in a new tab.
    #[serde(default, rename = "newTab")]
    pub new_tab: Option<bool>,
}

/// One `ui-routes` record (`ui-route.v1`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RouteRow {
    /// The natural key.
    pub name: String,
    /// Relative to `/{slug}`.
    pub path: String,
    /// `setup` or `app`.
    pub area: Area,
    /// `setup`, `app` or `none`.
    pub chrome: Chrome,
    /// What it renders.
    pub target: Target,
    /// The page title.
    #[serde(default)]
    pub title: Option<String>,
    /// Shown on the setup hub.
    #[serde(default)]
    pub description: Option<String>,
    /// An icon name.
    #[serde(default)]
    pub icon: Option<String>,
    /// Any of these opens the route.
    #[serde(default)]
    pub permissions: Option<Vec<String>>,
    /// A `ui-setup-categories` name: a setup hub entry.
    #[serde(default)]
    pub setup_category: Option<String>,
    /// A disabled row is not routed.
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    /// Order on the hub and in collisions.
    #[serde(default)]
    pub sort_order: i64,
    /// A setup route a binding below the root sees (kn-dev spec p9/07 R35).
    #[serde(default)]
    pub node_admin: bool,
}

fn enabled_default() -> bool {
    true
}

impl RouteRow {
    /// The route's permissions, empty when none.
    pub fn permissions(&self) -> &[String] {
        self.permissions.as_deref().unwrap_or_default()
    }

    /// The path's `:parameter` names, in order.
    pub fn parameters(&self) -> Vec<&str> {
        self.path
            .split('/')
            .filter_map(|segment| segment.strip_prefix(':'))
            .collect()
    }
}

/// One `ui-setup-categories` record (`ui-setup-category.v1`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CategoryRow {
    /// The natural key.
    pub name: String,
    /// Label.
    pub display_name: String,
    /// What the category holds.
    #[serde(default)]
    pub description: Option<String>,
    /// An icon name.
    #[serde(default)]
    pub icon: Option<String>,
    /// The hub's filter tab.
    pub group: String,
    /// Order on the hub.
    #[serde(default)]
    pub sort_order: Option<i64>,
}

fn rows_of<T: for<'de> Deserialize<'de>>(
    package: &Package,
    collection: &str,
    label: impl Fn(&Map<String, Value>) -> String,
) -> Result<Vec<T>, Vec<String>> {
    let mut rows = Vec::new();
    let mut problems = Vec::new();
    for record in package
        .records_of(collection)
        .into_iter()
        .flat_map(|file| file.records.iter())
    {
        match serde_json::from_value::<T>(Value::Object(record.clone())) {
            Ok(row) => rows.push(row),
            Err(e) => problems.push(format!("{collection} {}: {e}", label(record))),
        }
    }
    if problems.is_empty() { Ok(rows) } else { Err(problems) }
}

fn name_of(record: &Map<String, Value>) -> String {
    record
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("<no name>")
        .to_owned()
}

/// The package's route rows, or every row that does not match `ui-route.v1`'s shape.
pub fn routes(package: &Package) -> Result<Vec<RouteRow>, Vec<String>> {
    rows_of(package, UI_ROUTES, name_of)
}

/// The package's setup categories, or every row that does not match `ui-setup-category.v1`.
pub fn categories(package: &Package) -> Result<Vec<CategoryRow>, Vec<String>> {
    rows_of(package, UI_SETUP_CATEGORIES, name_of)
}

/// Every package check over `package`'s routes and categories; empty when they pass.
pub fn check(package: &Package) -> Vec<String> {
    let routes = routes(package);
    let categories = categories(package);
    let (routes, categories) = match (routes, categories) {
        (Ok(routes), Ok(categories)) => (routes, categories),
        (routes, categories) => {
            return routes.err().into_iter().chain(categories.err()).flatten().collect();
        }
    };
    let mut problems = Vec::new();
    problems.extend(rows_pass_the_schema(&routes, &categories));
    problems.extend(names_unique(&routes, &categories));
    problems.extend(paths_follow_grammar(&routes));
    problems.extend(bindings_name_path_parameters(&routes));
    problems.extend(view_targets_are_literal(&routes));
    problems.extend(no_two_enabled_rows_share_a_pattern(&routes));
    problems.extend(redirect_and_category_targets_exist(&routes, &categories));
    problems.extend(permissions_are_known(&routes, &known_permissions(package)));
    problems.extend(setup_routes_carry_a_permission(&routes));
    problems.extend(setup_routes_list_only_setup_grade(
        &routes,
        &crate::registry::setup_grade_permissions(package),
    ));
    problems.extend(setup_rows_target_views(&routes, &setup_views(package)));
    problems
}

/// The names of the package's published, active `ui-views` rows of area `setup`.
fn setup_views(package: &Package) -> BTreeSet<String> {
    package
        .records_of("ui-views")
        .into_iter()
        .flat_map(|file| file.records.iter())
        .filter(|view| {
            view.get("area").and_then(Value::as_str) == Some("setup")
                && view.get("published").and_then(Value::as_bool) == Some(true)
                && view.get("active").and_then(Value::as_bool) != Some(false)
        })
        .filter_map(|view| view.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

/// Every `area: setup` row of a package targets a published, active setup view (spec p2/41 R2), or
/// redirects: admin screens are views, so the builder opens each one. A tenant's own row may still
/// target a component; this checks packages only.
pub fn setup_rows_target_views(routes: &[RouteRow], views: &BTreeSet<String>) -> Vec<String> {
    routes
        .iter()
        .filter(|row| row.area == Area::Setup)
        .filter_map(|row| match row.target.kind {
            TargetKind::View if views.contains(&row.target.reference) => None,
            TargetKind::View => Some(format!(
                "route {}: view {} is not a published, active setup view of the package",
                row.name, row.target.reference
            )),
            TargetKind::Redirect => None,
            TargetKind::Component | TargetKind::External => {
                Some(format!("route {}: a setup route targets a view (spec p2/41)", row.name))
            }
        })
        .collect()
}

/// A `view` target names one view, so a bound name is the generic `shell.view` route's job
/// (spec p2/29 → Routes): a static target's params hold literals only.
pub fn view_targets_are_literal(routes: &[RouteRow]) -> Vec<String> {
    routes
        .iter()
        .filter(|row| row.target.kind == TargetKind::View)
        .filter(|row| {
            let mut bound = Vec::new();
            if let Some(params) = &row.target.params {
                params.values().for_each(|value| bindings_in(value, &mut bound));
            }
            !bound.is_empty()
        })
        .map(|row| format!("ui-routes {}: a view target's params are literals", row.name))
        .collect()
}

fn too_long(value: Option<&str>, max: usize) -> bool {
    value.is_some_and(|v| v.chars().count() > max)
}

fn is_route_name(name: &str) -> bool {
    let mut segments = name.split('.');
    let first = segments.next().unwrap_or_default();
    let segment_ok = |s: &str| {
        let mut chars = s.chars();
        matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    let rest: Vec<&str> = segments.collect();
    segment_ok(first) && !rest.is_empty() && rest.iter().all(|s| segment_ok(s))
}

fn is_parameter_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase()) && chars.all(|c| c.is_ascii_alphanumeric())
}

fn is_category_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric())
}

/// The lengths, name patterns and binding shapes of `ui-route.v1` and `ui-setup-category.v1`
/// that serde's shape does not check: names, `ref`, the text fields, the permission list and
/// every `{"$route": …}` binding (an object with `$route` holds nothing else).
pub fn rows_pass_the_schema(routes: &[RouteRow], categories: &[CategoryRow]) -> Vec<String> {
    let mut problems = Vec::new();
    for row in routes {
        let at = format!("route {}", row.name);
        if row.name.len() > 100 || !is_route_name(&row.name) {
            problems.push(format!(
                "{at}: name must match ^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9-]*)+$ (at most 100)"
            ));
        }
        let reference = &row.target.reference;
        let external = row.target.kind == TargetKind::External;
        if !external && (reference.is_empty() || reference.chars().count() > 100) {
            problems.push(format!("{at}: target.ref must be 1 to 100 characters"));
        }
        if external && check_external(&row.target, &row.path, row.area).is_err() {
            problems.push(format!("{at}: not a safe external target"));
        }
        for (field, value, max) in [
            ("title", row.title.as_deref(), 100),
            ("description", row.description.as_deref(), 500),
            ("icon", row.icon.as_deref(), 50),
            ("setupCategory", row.setup_category.as_deref(), 100),
        ] {
            if too_long(value, max) {
                problems.push(format!("{at}: {field} is longer than {max}"));
            }
        }
        if row.setup_category.as_deref().is_some_and(|c| !is_category_name(c)) {
            problems.push(format!("{at}: setupCategory must match ^[a-zA-Z][a-zA-Z0-9]*$"));
        }
        let permissions = row.permissions();
        if permissions.len() > MAX_PERMISSIONS {
            problems.push(format!("{at}: more than {MAX_PERMISSIONS} permissions"));
        }
        if permissions.iter().collect::<BTreeSet<_>>().len() != permissions.len() {
            problems.push(format!("{at}: a permission is listed twice"));
        }
        if let Some(params) = &row.target.params {
            for value in params.values() {
                check_bindings(value, &at, &mut problems);
            }
        }
    }
    for row in categories {
        let at = format!("setup category {}", row.name);
        if row.name.len() > 100 || !is_category_name(&row.name) {
            problems.push(format!("{at}: name must match ^[a-zA-Z][a-zA-Z0-9]*$ (at most 100)"));
        }
        if row.display_name.is_empty() || row.display_name.chars().count() > 100 {
            problems.push(format!("{at}: displayName must be 1 to 100 characters"));
        }
        if row.group.is_empty() || row.group.chars().count() > 50 {
            problems.push(format!("{at}: group must be 1 to 50 characters"));
        }
        if too_long(row.description.as_deref(), 500) || too_long(row.icon.as_deref(), 50) {
            problems.push(format!("{at}: description or icon is too long"));
        }
    }
    problems
}

fn check_bindings(value: &Value, at: &str, problems: &mut Vec<String>) {
    match value {
        Value::Object(object) if object.contains_key("$route") => {
            let ok = object.len() == 1 && object["$route"].as_str().is_some_and(is_parameter_name);
            if !ok {
                problems.push(format!(
                    "{at}: a $route binding is {{\"$route\": \"<parameter>\"}} and nothing else"
                ));
            }
        }
        Value::Object(object) => object.values().for_each(|v| check_bindings(v, at, problems)),
        Value::Array(items) => items.iter().for_each(|v| check_bindings(v, at, problems)),
        _ => {}
    }
}

fn bindings_in<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::Object(object) => match object.get("$route").and_then(Value::as_str) {
            Some(parameter) => out.push(parameter),
            None => object.values().for_each(|v| bindings_in(v, out)),
        },
        Value::Array(items) => items.iter().for_each(|v| bindings_in(v, out)),
        _ => {}
    }
}

/// Route names and category names are unique.
pub fn names_unique(routes: &[RouteRow], categories: &[CategoryRow]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for row in routes {
        if !seen.insert(row.name.as_str()) {
            problems.push(format!("route {}: the name is used twice", row.name));
        }
    }
    let mut seen = BTreeSet::new();
    for row in categories {
        if !seen.insert(row.name.as_str()) {
            problems.push(format!("setup category {}: the name is used twice", row.name));
        }
    }
    problems
}

/// Every path follows the route grammar: `/`, or `/` + segments that are each a literal
/// `[a-z0-9][a-z0-9._-]*` or a parameter `:[a-z][a-zA-Z0-9]*`, at most 200 characters, no
/// trailing slash, no `*`, no parameter twice, and a first segment that is not reserved.
pub fn paths_follow_grammar(routes: &[RouteRow]) -> Vec<String> {
    let mut problems = Vec::new();
    for row in routes {
        if let Err(why) = check_path(&row.path) {
            problems.push(format!("route {}: path {}: {why}", row.name, row.path));
        }
    }
    problems
}

/// Why a path fails the grammar or takes a reserved first segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathProblem {
    /// The grammar.
    Grammar(&'static str),
    /// The first segment belongs to the edge or the shell.
    Reserved,
}

impl std::fmt::Display for PathProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Grammar(why) => f.write_str(why),
            Self::Reserved => write!(
                f,
                "the first segment is reserved ({})",
                RESERVED_FIRST_SEGMENTS.join(", ")
            ),
        }
    }
}

/// Checks one path: the route grammar and the reserved first segments.
pub fn check_path(path: &str) -> Result<(), PathProblem> {
    let grammar = PathProblem::Grammar;
    if path.len() > 200 {
        return Err(grammar("longer than 200"));
    }
    if path == "/" {
        return Ok(());
    }
    let Some(rest) = path.strip_prefix('/') else {
        return Err(grammar("does not start with /"));
    };
    let segments: Vec<&str> = rest.split('/').collect();
    let mut parameters = BTreeSet::new();
    for segment in &segments {
        if let Some(parameter) = segment.strip_prefix(':') {
            if !is_parameter_name(parameter) {
                return Err(grammar("a parameter must match :[a-z][a-zA-Z0-9]*"));
            }
            if !parameters.insert(parameter) {
                return Err(grammar("a parameter appears twice"));
            }
        } else {
            let mut chars = segment.chars();
            let first = matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit());
            let others = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'));
            if !(first && others) {
                return Err(grammar(
                    "a segment must be a literal [a-z0-9][a-z0-9._-]* or a :parameter (no empty segment, no *)",
                ));
            }
        }
    }
    if segments
        .first()
        .is_some_and(|first| RESERVED_FIRST_SEGMENTS.contains(first))
    {
        return Err(PathProblem::Reserved);
    }
    Ok(())
}

/// The most characters of an `external` target's URL (spec p2/33 R13).
pub const MAX_EXTERNAL_URL: usize = 2048;

/// The schemes an `external` target may use (spec p2/33 R4).
pub const EXTERNAL_SCHEMES: [&str; 4] = ["http", "https", "mailto", "tel"];

/// Spec p2/33 R13: why an `external` target is not safe, or `Ok` for a safe one. Parsing follows
/// the WHATWG URL standard, as a browser does, so `//host` and a relative path have no scheme.
pub fn check_external(target: &Target, path: &str, area: Area) -> Result<(), &'static str> {
    if area == Area::Setup {
        return Err("an external target is for area app or portal");
    }
    if path.split('/').any(|segment| segment.starts_with(':')) {
        return Err("an external route's path has no parameters");
    }
    let url = target.url.as_deref().unwrap_or_default();
    if url.chars().count() > MAX_EXTERNAL_URL {
        return Err("a URL has at most 2048 characters");
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("a URL has no spaces or control characters");
    }
    let parsed = Url::parse(url).map_err(|_| "the URL is not absolute")?;
    if !EXTERNAL_SCHEMES.contains(&parsed.scheme()) {
        return Err("the scheme is not http, https, mailto or tel");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("a URL has no userinfo");
    }
    // A scheme that names a host must be followed by `//`: `https:example.com` reads as relative
    // in some clients.
    if matches!(parsed.scheme(), "http" | "https") && !url[parsed.scheme().len()..].starts_with("://") {
        return Err("the URL is not absolute");
    }
    Ok(())
}

/// The pattern of a path: its literals, with parameters in the same places, whatever their names.
pub fn pattern_of(path: &str) -> String {
    path.split('/')
        .map(|segment| if segment.starts_with(':') { ":" } else { segment })
        .collect::<Vec<_>>()
        .join("/")
}

/// The `{"$route": p}` bindings of a target's params, at any depth.
pub fn bound_parameters(params: &Map<String, Value>) -> Vec<&str> {
    let mut bound = Vec::new();
    params.values().for_each(|value| bindings_in(value, &mut bound));
    bound
}

/// Every string at any depth of `value`, a binding's parameter included: a `params` string may be
/// a bundle key the router loads (spec p2/33 R20).
pub fn strings_in<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| strings_in(item, out)),
        Value::Object(object) => object.values().for_each(|item| strings_in(item, out)),
        _ => {}
    }
}

/// Every `{"$route": p}` binding in a target's params names a parameter of the row's path.
pub fn bindings_name_path_parameters(routes: &[RouteRow]) -> Vec<String> {
    let mut problems = Vec::new();
    for row in routes {
        let parameters = row.parameters();
        let mut bound = Vec::new();
        for value in row.target.params.iter().flat_map(|params| params.values()) {
            bindings_in(value, &mut bound);
        }
        for parameter in bound {
            if !parameters.contains(&parameter) {
                problems.push(format!(
                    "route {}: params bind :{parameter}, which its path lacks",
                    row.name
                ));
            }
        }
    }
    problems
}

/// No two enabled rows share a pattern: the same literals with parameters in the same places,
/// whatever the parameters are called.
pub fn no_two_enabled_rows_share_a_pattern(routes: &[RouteRow]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for row in routes.iter().filter(|row| row.enabled) {
        if let Some(other) = seen.insert(pattern_of(&row.path), &row.name) {
            problems.push(format!(
                "route {}: its path matches the same URLs as route {other}",
                row.name
            ));
        }
    }
    problems
}

/// A redirect names an existing route, and a `setupCategory` an existing category.
pub fn redirect_and_category_targets_exist(routes: &[RouteRow], categories: &[CategoryRow]) -> Vec<String> {
    let names: BTreeSet<&str> = routes.iter().map(|row| row.name.as_str()).collect();
    let category_names: BTreeSet<&str> = categories.iter().map(|row| row.name.as_str()).collect();
    let mut problems = Vec::new();
    for row in routes {
        if row.target.kind == TargetKind::Redirect && !names.contains(row.target.reference.as_str()) {
            problems.push(format!(
                "route {}: redirects to {}, which is not a route",
                row.name, row.target.reference
            ));
        }
        if let Some(category) = &row.setup_category
            && !category_names.contains(category.as_str())
        {
            problems.push(format!(
                "route {}: setupCategory {category} is not a setup category",
                row.name
            ));
        }
    }
    problems
}

/// Every name in `permissions` is a system permission the package knows.
pub fn permissions_are_known(routes: &[RouteRow], known: &BTreeSet<String>) -> Vec<String> {
    let mut problems = Vec::new();
    for row in routes {
        for permission in row.permissions() {
            if !known.contains(permission) {
                problems.push(format!(
                    "route {}: {permission} is not a known system permission",
                    row.name
                ));
            }
        }
    }
    problems
}

/// Every `area: setup` row has a non-empty `permissions` (spec p1/11 C24: the setup area is
/// one area, and every page of it needs a permission).
pub fn setup_routes_carry_a_permission(routes: &[RouteRow]) -> Vec<String> {
    routes
        .iter()
        .filter(|row| row.area == Area::Setup && row.permissions().is_empty())
        .map(|row| format!("route {}: a setup route needs at least one permission", row.name))
        .collect()
}

/// Spec p2/41 R6: every `area: setup` row lists only setup-grade permissions (`grade`, the
/// catalog's `setupGrade` entries), so no package can open setup code to a member's permission.
pub fn setup_routes_list_only_setup_grade(routes: &[RouteRow], grade: &BTreeSet<String>) -> Vec<String> {
    let mut problems = Vec::new();
    for row in routes.iter().filter(|row| row.area == Area::Setup) {
        for permission in row.permissions().iter().filter(|name| !grade.contains(*name)) {
            problems.push(format!(
                "route {}: {permission} is not setup-grade, so a setup route may not list it",
                row.name
            ));
        }
    }
    problems
}

/// The setup hub's entries (spec p2/41 C6): a row is one exactly when it has a `setupCategory`.
/// Each as `<name> <category>`, by name; a golden file in the tests catches a forgotten entry.
pub fn hub_entries(routes: &[RouteRow]) -> Vec<String> {
    let mut entries: Vec<String> = routes
        .iter()
        .filter(|row| row.area == Area::Setup)
        .filter_map(|row| Some(format!("{} {}", row.name, row.setup_category.as_deref()?)))
        .collect();
    entries.sort();
    entries
}

#[cfg(test)]
mod tests;
