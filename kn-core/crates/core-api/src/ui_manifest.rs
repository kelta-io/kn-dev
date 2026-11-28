//! `GET /{slug}/api/ui/manifest` (spec p2/09a → `GET /api/ui/manifest`): the shell's route table
//! for one caller, as a JSON:API document (spec p2/40, kn-protocol `ui-manifest.v1`).
//!
//! The `ui-manifests` singleton (`id`: the caller's user id) has two to-many relationships,
//! always included:
//!
//! - `routes`: the tenant's enabled `ui-routes` rows the caller may open ([`may_open`]: an empty
//!   `permissions`, or any one of them held), by `sortOrder`, then `name`. [`visible_routes`] has
//!   already left out rows of an area closed to the caller's type and rows that break the
//!   setup-code boundary (spec p2/33 R17, R19, R20);
//! - `setupCategories`: only the `ui-setup-categories` some returned route names, in the same
//!   order.
//!
//! - `menus` and `favorites` (spec p2/22 → Manifest): the caller's shared `ui-menus`, by
//!   `sortOrder`, then `name`, and their personal menu or `null`, each with `items` filtered for
//!   the caller by [`Menus`]. This is presentation: every route and API check stands as it was.
//! - `slotAssignments` (spec p2/34 R17, R18): the `ui-slot-assignments` rows that apply to this
//!   caller, [`applicable`] and then [`resolve`] around core-authz's view filter. Rows of area
//!   `setup` come only to a caller who gets a setup route, and another profile's row never comes.
//!
//! - `moduleBundles` (kn-dev spec p4/08 C7, Annex C; **security path**, C1 (b)): the tenant's
//!   installs whose UI may run same-origin, as `ui-module-bundles` resources ([`module_bundles`]).
//!   The list comes from the [`ModuleBundles`] port, which names only installs of a registered
//!   version (the platform registry) whose status is `active` or `pending`; a tenant version's UI
//!   never reaches it. Each block's contract is compiled here from the tenant's `components` row
//!   ([`contract`]), never read from the bundle. Safe mode answers it empty.
//!
//! - `isolatedModules` (kn-dev spec p4/14 C9, Annex C; **security path**): the tenant's installs
//!   whose UI runs isolated, as `ui-isolated-modules` resources ([`isolated_modules`]): a tenant
//!   version with a `ui`, `active` or `pending`, only while isolated UI is on. The list comes from
//!   the [`IsolatedModules`] port, whose index holds tenant versions alone, so a module id is in at
//!   most one of the two members. Each `frames` URL is on the isolated origin, never the app's.
//!   Safe mode answers it empty.
//!
//! Each included resource carries the fields of its kn-protocol schema, without `id` and
//! `enabled`, and `links.self` its record URL (a module bundle has no `links`). A member never learns that a setup route exists.
//! `attributes.version` is the document's stamp ([`stamp`], spec p2/33 R25).
//! This module builds the document; core-authz verifies the caller and reads the rows.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;

use core_metadata::menus::UI_MENUS;
use core_metadata::schema::json::{Resources, validate};
use core_model::canonical;
use core_model::ui_routes::{UI_ROUTES, UI_SETUP_CATEGORIES, strings_in};
use kn_jsonapi::{Document, DocumentError, Identifier, LinkBuilder, Relationship, Resource};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The manifest's resource type.
pub const UI_MANIFESTS: &str = "ui-manifests";

/// The included type of `moduleBundles` (kn-dev spec p4/08 C7).
pub const UI_MODULE_BUNDLES: &str = "ui-module-bundles";

/// The included type of `isolatedModules` (kn-dev spec p4/14 C9).
pub const UI_ISOLATED_MODULES: &str = "ui-isolated-modules";

/// The manifest's path under `/{slug}/api`.
pub const PATH: [&str; 2] = ["ui", "manifest"];

/// The attributes of an included route (`ui-route.v1` without `enabled`).
pub const ROUTE_ATTRIBUTES: [&str; 11] = [
    "name",
    "path",
    "area",
    "chrome",
    "target",
    "title",
    "description",
    "icon",
    "permissions",
    "setupCategory",
    "sortOrder",
];

/// The attributes of an included setup category (`ui-setup-category.v1`).
pub const CATEGORY_ATTRIBUTES: [&str; 6] = ["name", "displayName", "description", "icon", "group", "sortOrder"];

/// The attributes of an included menu (`items` as filtered for the caller).
pub const MENU_ATTRIBUTES: [&str; 7] = [
    "name",
    "displayName",
    "description",
    "icon",
    "region",
    "sortOrder",
    "items",
];

/// What a link to a collection's records is, for a `collections` source.
const RECORDS_ROUTE: &str = "core.app.records";

/// The attributes of an included slot assignment: `profile` and `active` are decided before it is
/// served.
pub const SLOT_ATTRIBUTES: [&str; 7] = ["name", "slot", "area", "collection", "target", "title", "sortOrder"];

/// The collection of slot assignments.
pub const UI_SLOT_ASSIGNMENTS: &str = "ui-slot-assignments";

/// The theme collection (spec p2/23).
pub const UI_THEMES: &str = "ui-themes";

/// The setting that names the caller's theme, at tenant or profile scope.
pub const THEME_SETTING: &str = "ui.theme.active";

/// A theme's attributes in the manifest: what the shell applies.
pub const THEME_ATTRIBUTES: [&str; 5] = ["name", "tokens", "logo", "density", "defaultMode"];

/// A slot with one winner per area and collection (spec p2/34 R17).
fn single_slot(slot: &str) -> bool {
    matches!(slot, "detail.page" | "form.page")
}

/// Any stored area but exactly `app` reads as setup (spec p2/41).
fn app_area(row: &Map<String, Value>) -> bool {
    text(row, "area") == "app"
}

/// The rows that may apply to a caller of `profile`: active, with no profile or that one, and of
/// area `setup` only when `setup` (the caller gets a setup route). Spec p2/34 R17, R18.
pub fn applicable(rows: Vec<Map<String, Value>>, profile: Option<&str>, setup: bool) -> Vec<Map<String, Value>> {
    rows.into_iter()
        .filter(|row| row.get("active").and_then(Value::as_bool).unwrap_or(true))
        .filter(|row| {
            let own = row
                .get("profile")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty());
            own.is_none() || own == profile
        })
        .filter(|row| setup || app_area(row))
        .collect()
}

/// What remains of [`applicable`] once the rows whose view the caller may not render are gone: one
/// row per single slot, the profile's before the general one, then every other slot's rows, by
/// `sortOrder`, then `name` (spec p2/34 R17). A view the caller lost leaves the next candidate.
pub fn resolve(rows: Vec<Map<String, Value>>) -> Vec<Map<String, Value>> {
    let scoped = |row: &Map<String, Value>| {
        row.get("profile")
            .and_then(Value::as_str)
            .is_some_and(|n| !n.is_empty())
    };
    let mut rows = rows;
    rows.sort_by(by_order_then_name);
    let mut seen = BTreeSet::new();
    let mut ordered: Vec<&Map<String, Value>> = rows.iter().collect();
    ordered.sort_by_key(|row| !scoped(row));
    let winners: BTreeSet<&str> = ordered
        .into_iter()
        .filter(|row| single_slot(text(row, "slot")))
        .filter(|row| seen.insert((text(row, "slot"), app_area(row), text(row, "collection"))))
        .map(|row| text(row, "name"))
        .collect();
    let winners: BTreeSet<String> = winners.into_iter().map(str::to_owned).collect();
    rows.into_iter()
        .filter(|row| !single_slot(text(row, "slot")) || winners.contains(text(row, "name")))
        .collect()
}

/// The keys of authoring code: the catalog's `surface` says so (kn-dev spec ops/ui-portability R6;
/// before it, `bundle: setup`, spec p2/33 C7). One rule with the writers: `core_views::portability`.
pub fn setup_keys(components: &[Map<String, Value>]) -> BTreeSet<&str> {
    components
        .iter()
        .filter(|row| core_views::portability::is_authoring(row))
        .map(|row| text(row, "key"))
        .collect()
}

/// Spec p2/33 R20: the attribute by which `row`, of an area other than `setup`, names setup code:
/// `chrome`, or `target` for a key the setup bundle owns (as `ref`, or a string of `params`) or a
/// view among `setup_views`. `None` for a setup row and a clean one.
pub fn setup_code_at(
    row: &Map<String, Value>,
    keys: &BTreeSet<&str>,
    setup_views: &BTreeSet<&str>,
) -> Option<&'static str> {
    if text(row, "area") == "setup" {
        return None;
    }
    if text(row, "chrome") == "setup" {
        return Some("chrome");
    }
    let target = row.get("target")?;
    let reference = target.get("ref").and_then(Value::as_str).unwrap_or_default();
    let names_code = match target.get("kind").and_then(Value::as_str) {
        Some("view") => setup_views.contains(reference),
        Some("component") => keys.contains(reference),
        _ => false,
    };
    let mut strings = Vec::new();
    if let Some(params) = target.get("params") {
        strings_in(params, &mut strings);
    }
    (names_code || strings.into_iter().any(|text| keys.contains(text))).then_some("target")
}

/// Spec p2/33 R19: `INTERNAL` callers get `setup` and `app`, `PORTAL` callers `portal`, and any
/// other type no route.
fn area_open(row: &Map<String, Value>, user_type: &str) -> bool {
    matches!(
        (user_type, text(row, "area")),
        ("INTERNAL", "setup" | "app") | ("PORTAL", "portal")
    )
}

/// The rows a caller of `user_type` may receive at all (spec p2/33 R17, R19, R20): the area is
/// open to the type, and the boundary holds. Rows can change outside the validator, so a row of
/// another area naming setup code is dropped here too. Spec p2/41 R6: a setup row keeps only its
/// setup-grade permissions (`setup_grade`, from the embedded catalog), so a member's permission
/// on it is ignored, and a setup row with none left is dropped.
pub fn visible_routes(
    rows: Vec<Map<String, Value>>,
    user_type: &str,
    keys: &BTreeSet<&str>,
    setup_views: &BTreeSet<&str>,
    setup_grade: impl Fn(&str) -> bool,
) -> Vec<Map<String, Value>> {
    rows.into_iter()
        .filter(|row| area_open(row, user_type))
        .filter(|row| setup_code_at(row, keys, setup_views).is_none())
        .filter_map(|mut row| {
            if text(&row, "area") != "setup" {
                return Some(row);
            }
            let kept: Vec<Value> = permissions(&row)
                .into_iter()
                .filter(|name| setup_grade(name))
                .map(|name| Value::String(name.to_owned()))
                .collect();
            if kept.is_empty() {
                return None;
            }
            row.insert("permissions".to_owned(), Value::Array(kept));
            Some(row)
        })
        .collect()
}

/// Spec p2/41 R12: the rows of `kind` that pass `schema`, the config type's generated schema.
/// SQL skips every validator, so a stored row may hold anything: a row that fails is dropped,
/// and its name alone is logged, once per read. The stored row's own columns (`id`, audit
/// fields) and null members are not part of the item form and are not checked. A route's
/// `permissions` must be a list of names, since [`may_open`] would read anything else as empty
/// and open the row.
pub fn conforming(kind: &str, rows: Vec<Map<String, Value>>, schema: &Value) -> Vec<Map<String, Value>> {
    let resources = Resources::new([schema]);
    let base = schema.get("$id").and_then(Value::as_str).unwrap_or_default();
    let properties = schema.get("properties").and_then(Value::as_object);
    rows.into_iter()
        .filter(|row| {
            let item: Map<String, Value> = row
                .iter()
                .filter(|(key, value)| !value.is_null() && properties.is_some_and(|p| p.contains_key(*key)))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let listed = |value: &Value| value.as_array().is_some_and(|list| list.iter().all(Value::is_string));
            let typed = kind != UI_ROUTES || row.get("permissions").is_none_or(|v| v.is_null() || listed(v));
            let passes = typed && validate(&resources, base, schema, &Value::Object(item)).is_empty();
            if !passes {
                tracing::warn!(
                    kind,
                    name = %text(row, "name"),
                    "a stored row fails its schema; the manifest leaves it out"
                );
            }
            passes
        })
        .collect()
}

/// Whether the caller gets a route of area `setup`.
pub fn opens_setup(routes: &[Map<String, Value>], held: impl Fn(&str) -> bool) -> bool {
    routes
        .iter()
        .any(|row| text(row, "area") == "setup" && enabled(row) && may_open(row, &held))
}

fn permissions(row: &Map<String, Value>) -> Vec<&str> {
    row.get("permissions")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Spec p1/11's any-of rule, now in core: no permission listed, or one of them held.
pub fn may_open(row: &Map<String, Value>, held: impl Fn(&str) -> bool) -> bool {
    let needed = permissions(row);
    needed.is_empty() || needed.into_iter().any(held)
}

/// The route an `INTERNAL` caller lands on (kn-dev spec p5/10 C15).
pub const APP_HOME: &str = "core.app";

/// The route a `PORTAL` caller lands on (kn-dev spec p5/10 C15).
pub const PORTAL_HOME: &str = "core.portal";

/// The manifest's `home` (kn-dev spec p5/10 C15, D5): the route name a caller of `user_type` lands
/// on, [`APP_HOME`] or [`PORTAL_HOME`], when that row is among `routes` (the caller's visible rows),
/// enabled and open to `held`; `null` otherwise, and for any other user type.
pub fn home(routes: &[Map<String, Value>], user_type: &str, held: impl Fn(&str) -> bool) -> Value {
    let name = match user_type {
        "INTERNAL" => APP_HOME,
        "PORTAL" => PORTAL_HOME,
        _ => return Value::Null,
    };
    if routes
        .iter()
        .any(|row| text(row, "name") == name && enabled(row) && may_open(row, &held))
    {
        Value::String(name.to_owned())
    } else {
        Value::Null
    }
}

fn enabled(row: &Map<String, Value>) -> bool {
    row.get("enabled").and_then(Value::as_bool).unwrap_or(true)
}

fn text<'a>(row: &'a Map<String, Value>, field: &str) -> &'a str {
    row.get(field).and_then(Value::as_str).unwrap_or_default()
}

/// By `sortOrder` (absent first, as 0), then `name`.
fn by_order_then_name(a: &Map<String, Value>, b: &Map<String, Value>) -> Ordering {
    let order = |row: &Map<String, Value>| row.get("sortOrder").and_then(Value::as_i64).unwrap_or(0);
    order(a)
        .cmp(&order(b))
        .then_with(|| text(a, "name").cmp(text(b, "name")))
}

fn resource(kind: &str, row: &Map<String, Value>, fields: &[&str], links: &LinkBuilder) -> Resource {
    let id = text(row, "id").to_owned();
    let attributes = fields
        .iter()
        .map(|field| ((*field).to_owned(), row.get(*field).cloned().unwrap_or(Value::Null)))
        .collect();
    Resource::new(kind, id.clone())
        .attributes(attributes)
        .self_link(links.resource(kind, &id))
}

/// The rows and decisions a caller's menus are filtered by.
pub struct MenuRows<'a> {
    /// The shared `ui-menus` rows.
    pub shared: &'a [Map<String, Value>],
    /// The caller's personal row.
    pub favorites: Option<&'a Map<String, Value>>,
    /// The tenant's `collections` rows.
    pub collections: &'a [Map<String, Value>],
    /// The tenant's `components` rows: their descriptors say which prop names a collection.
    pub components: &'a [Map<String, Value>],
    /// Whether the caller may read a collection.
    pub readable: &'a dyn Fn(&str) -> bool,
}

/// Whether a component's prop holds a collection's name: its descriptor says so, so no collection
/// name or block key is written here.
fn collection_props(component: &Map<String, Value>) -> BTreeSet<&str> {
    component
        .get("propsSchema")
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, prop)| prop.pointer("/x-kn-ref/type").and_then(Value::as_str) == Some("collections"))
        .map(|(name, _)| name.as_str())
        .collect()
}

/// The route parameters `row` binds to a prop that names a collection.
fn collection_params<'a>(row: &'a Map<String, Value>, components: &'a BTreeMap<&str, BTreeSet<&str>>) -> Vec<&'a str> {
    let Some(target) = row.get("target") else {
        return Vec::new();
    };
    let Some(props) = target
        .get("ref")
        .and_then(Value::as_str)
        .and_then(|c| components.get(c))
    else {
        return Vec::new();
    };
    target
        .get("params")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(prop, _)| props.contains(prop.as_str()))
        .filter_map(|(_, value)| value.get("$route").and_then(Value::as_str))
        .collect()
}

fn path_has_parameter(row: &Map<String, Value>) -> bool {
    text(row, "path").split('/').any(|segment| segment.starts_with(':'))
}

fn label(row: &Map<String, Value>) -> &str {
    let name = text(row, "displayName");
    if name.is_empty() { text(row, "name") } else { name }
}

/// Filters a menu's items for one caller (spec p2/22 → Manifest, rules 1 to 4).
struct Menus<'a> {
    routes: BTreeMap<&'a str, &'a Map<String, Value>>,
    components: BTreeMap<&'a str, BTreeSet<&'a str>>,
    collections: BTreeMap<&'a str, &'a Map<String, Value>>,
    categories: Vec<&'a Map<String, Value>>,
    readable: &'a dyn Fn(&str) -> bool,
}

impl<'a> Menus<'a> {
    fn new(routes: &[&'a Map<String, Value>], categories: Vec<&'a Map<String, Value>>, rows: &MenuRows<'a>) -> Self {
        Self {
            routes: routes.iter().map(|row| (text(row, "name"), *row)).collect(),
            components: rows
                .components
                .iter()
                .map(|row| (text(row, "key"), collection_props(row)))
                .collect(),
            collections: rows
                .collections
                .iter()
                .filter(|row| row.get("active").and_then(Value::as_bool).unwrap_or(true))
                .map(|row| (text(row, "name"), row))
                .collect(),
            categories,
            readable: rows.readable,
        }
    }

    fn readable_collection(&self, name: &str) -> Option<&'a Map<String, Value>> {
        self.collections.get(name).copied().filter(|_| (self.readable)(name))
    }

    /// Rule 1 and rule 4: a link the caller may follow, with its label.
    fn link(&self, item: &Map<String, Value>) -> Option<Value> {
        let route = self.routes.get(item.get("route")?.as_str()?)?;
        let bound = collection_params(route, &self.components);
        let params = item.get("params").and_then(Value::as_object);
        let mut bound_label = None;
        for parameter in bound {
            let name = params.and_then(|p| p.get(parameter)).and_then(Value::as_str)?;
            bound_label = Some(label(self.readable_collection(name)?));
        }
        let mut link = item.clone();
        if !link.contains_key("label") {
            let title = route.get("title").and_then(Value::as_str).filter(|t| !t.is_empty());
            let filled = bound_label.or(title).unwrap_or_else(|| text(item, "key"));
            link.insert("label".into(), json!(filled));
        }
        if !link.contains_key("icon")
            && let Some(icon) = route.get("icon").filter(|icon| !icon.is_null())
        {
            link.insert("icon".into(), icon.clone());
        }
        Some(Value::Object(link))
    }

    /// A `collections` source: a link per active data collection the caller may read, by display
    /// name, then name, as the Phase 1 nav listed them.
    fn collection_links(&self, key: &str) -> Vec<Value> {
        if !self.routes.contains_key(RECORDS_ROUTE) {
            return Vec::new();
        }
        let mut shown: Vec<&Map<String, Value>> = self
            .collections
            .iter()
            .filter(|(name, row)| {
                row.get("systemCollection").and_then(Value::as_bool) != Some(true) && (self.readable)(name)
            })
            .map(|(_, row)| *row)
            .collect();
        shown.sort_by(|a, b| {
            label(a)
                .cmp(label(b))
                .then_with(|| text(a, "name").cmp(text(b, "name")))
        });
        shown
            .into_iter()
            .map(|row| {
                let name = text(row, "name");
                json!({
                    "key": format!("{key}.{name}"),
                    "label": label(row),
                    "route": RECORDS_ROUTE,
                    "params": { "collection": name },
                })
            })
            .collect()
    }

    /// A `setup-categories` source: a group per category with a visible route that needs no
    /// parameter.
    fn category_groups(&self, key: &str) -> Vec<Value> {
        self.categories
            .iter()
            .filter_map(|category| {
                let name = text(category, "name");
                let mut entries: Vec<&Map<String, Value>> = self
                    .routes
                    .values()
                    .filter(|row| row.get("setupCategory").and_then(Value::as_str) == Some(name))
                    .filter(|row| !path_has_parameter(row))
                    .copied()
                    .collect();
                entries.sort_by(|a, b| by_order_then_name(a, b));
                let children: Vec<Value> = entries
                    .into_iter()
                    .filter_map(|row| {
                        let route = text(row, "name");
                        let link = json!({ "key": format!("{key}.{route}"), "route": route });
                        self.link(link.as_object()?)
                    })
                    .collect();
                (!children.is_empty()).then(|| {
                    let mut group = json!({
                        "key": format!("{key}.{name}"),
                        "label": label(category),
                        "children": children,
                    });
                    if let Some(icon) = category.get("icon").filter(|icon| !icon.is_null()) {
                        group["icon"] = icon.clone();
                    }
                    group
                })
            })
            .collect()
    }

    /// Rules 2 and 3: sources expanded, and a group kept while one child stays.
    fn items(&self, items: &[Value]) -> Vec<Value> {
        items
            .iter()
            .filter_map(Value::as_object)
            .flat_map(|item| {
                if item.contains_key("route") {
                    return self.link(item).into_iter().collect();
                }
                if let Some(source) = item.get("source").and_then(Value::as_str) {
                    let key = text(item, "key");
                    return if source == "collections" {
                        self.collection_links(key)
                    } else {
                        self.category_groups(key)
                    };
                }
                let Some(children) = item.get("children").and_then(Value::as_array) else {
                    return vec![Value::Object(item.clone())];
                };
                let children = self.items(children);
                if children.is_empty() {
                    return Vec::new();
                }
                let mut group = item.clone();
                group.insert("children".into(), Value::Array(children));
                vec![Value::Object(group)]
            })
            .collect()
    }

    /// The row with `items` filtered, as the manifest serves it.
    fn filtered(&self, row: &Map<String, Value>) -> Map<String, Value> {
        let items = row
            .get("items")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut served = row.clone();
        served.insert("items".into(), Value::Array(self.items(items)));
        served
    }
}

fn has_items(row: &Map<String, Value>) -> bool {
    row.get("items")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
}

// ---------------------------------------------------------------------------------------------
// Module bundles (kn-dev spec p4/08 C1 (b), C7, Annex C). Security path.

/// The kind of a module expose the shell may load (spec p4/08 C14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExposeKind {
    /// A React component a view, a slot or a record detail places.
    Block,
    /// A record action.
    Action,
}

impl ExposeKind {
    /// The wire form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Action => "action",
        }
    }

    /// The kind of a UI manifest expose; `None` for `page`, `chrome` and anything else.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "block" => Some(Self::Block),
            "action" => Some(Self::Action),
            _ => None,
        }
    }
}

/// The UI of a registered version, as the process's UI file index holds it (spec p4/08 C6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleUi {
    /// The lowercase hex SHA-256 of the stored `ui-manifest.json`.
    pub ui_sha256: String,
    /// Each expose of the stored UI manifest of a kind the shell loads, by key.
    pub exposes: BTreeMap<String, ExposeKind>,
}

/// One install of the tenant, with what decides whether its UI runs (spec p4/08 C1 (b), C7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledBundle {
    /// The install's id (`tenant-modules/{id}`).
    pub install_id: Uuid,
    /// The module.
    pub module_id: String,
    /// The installed version.
    pub version: String,
    /// The install's `status` (spec p4/03 C21).
    pub status: String,
    /// Whether the installed version is a row of the platform registry
    /// (`tenant_module.module_version_id` is set).
    pub registered: bool,
    /// The version's UI from the index; `None` for a version without one, and always for a
    /// tenant version (the index holds registry versions only).
    pub ui: Option<BundleUi>,
}

impl InstalledBundle {
    /// C1 (b), C7, R3: a registered version with a `ui`, `active` or `pending`.
    pub fn runs_same_origin(&self) -> bool {
        self.registered && self.ui.is_some() && matches!(self.status.as_str(), "active" | "pending")
    }
}

/// The port the manifest reads its module bundles through (spec p4/08 C7): the tenant's installs
/// read in the request's `TenantTx`, joined to the process's UI file index, so the manifest reads
/// no blob. Core-modules implements it; only installs of a registered version reach the answer.
pub trait ModuleBundles: Send + Sync + 'static {
    /// The tenant's installs: [`module_bundles`] keeps those whose UI may run.
    fn installed<'a>(&'a self, tx: &'a mut TenantTx<'_>) -> BoxFuture<'a, Result<Vec<InstalledBundle>, String>>;
}

/// Author-only JSON Schema keywords (kn-protocol `component-contract-vectors.json`): `title`,
/// `description`, `examples` and every `x-kn-*` but `x-kn-bindable`, a validation keyword.
fn author_only(name: &str) -> bool {
    matches!(name, "title" | "description" | "examples") || (name.starts_with("x-kn-") && name != "x-kn-bindable")
}

/// `schema` without its author-only keywords, at every level; `properties` keeps its names, and
/// `default`, `enum` and `const` keep their values as they are (kn-shell's `blockContracts` rule).
pub fn compiled_schema(schema: &Value) -> Value {
    match schema {
        Value::Array(items) => Value::Array(items.iter().map(compiled_schema).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(name, _)| !author_only(name))
                .map(|(name, value)| {
                    let value = match (name.as_str(), value) {
                        ("properties", Value::Object(props)) => Value::Object(
                            props
                                .iter()
                                .map(|(prop, inner)| (prop.clone(), compiled_schema(inner)))
                                .collect(),
                        ),
                        ("default" | "enum" | "const", value) => value.clone(),
                        (_, value) => compiled_schema(value),
                    };
                    (name.clone(), value)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The contract of a `components` row (spec p2/29 R5's `ViewComponentContract` without its key):
/// `version`, `propsSchema` compiled as `props`, each slot's `name` and `multiple`, each event's
/// `name`.
pub fn contract(component: &Map<String, Value>) -> Value {
    let list = |name: &str| {
        component
            .get(name)
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
    };
    let slots: Vec<Value> = list("slots")
        .iter()
        .map(|slot| {
            json!({
                "name": slot.get("name").cloned().unwrap_or(Value::Null),
                "multiple": slot.get("multiple").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();
    let events: Vec<Value> = list("events")
        .iter()
        .filter_map(|event| event.get("name").cloned())
        .collect();
    json!({
        "version": component.get("version").cloned().unwrap_or(Value::Null),
        "props": compiled_schema(component.get("propsSchema").unwrap_or(&json!({}))),
        "slots": slots,
        "events": events,
    })
}

/// The SRI form of a lowercase hex SHA-256; `None` for anything else.
pub fn integrity(sha256_hex: &str) -> Option<String> {
    if sha256_hex.len() != 64 || !sha256_hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let bytes: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&sha256_hex[i * 2..i * 2 + 2], 16))
        .collect::<Result<_, _>>()
        .ok()?;
    Some(format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

/// One `ui-module-bundles` or `ui-isolated-modules` resource, ready to include.
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleBundle {
    /// [`UI_MODULE_BUNDLES`] or [`UI_ISOLATED_MODULES`]: the member it joins.
    pub kind: &'static str,
    /// The install's id.
    pub id: Uuid,
    /// Its attributes (Annex C).
    pub attributes: Map<String, Value>,
}

/// The `moduleBundles` of a tenant (spec p4/08 C7): one per install whose UI may run
/// ([`InstalledBundle::runs_same_origin`]), ordered by module id, each block's contract compiled from `components`, the tenant's `components` rows. A bundle
/// whose block has no row (a catalog that changed under the install) is left out whole and logged,
/// since the shell refuses a ref whose exposes differ from its manifest's (L5).
pub fn module_bundles(installed: &[InstalledBundle], components: &[Map<String, Value>]) -> Vec<ModuleBundle> {
    let rows: BTreeMap<&str, &Map<String, Value>> = components.iter().map(|row| (text(row, "key"), row)).collect();
    let mut installed: Vec<&InstalledBundle> = installed.iter().filter(|b| b.runs_same_origin()).collect();
    installed.sort_by(|a, b| a.module_id.cmp(&b.module_id).then(a.install_id.cmp(&b.install_id)));
    installed
        .into_iter()
        .filter_map(|bundle| {
            let ui = bundle.ui.as_ref()?;
            let integrity = integrity(&ui.ui_sha256)?;
            let mut exposes = Map::new();
            for (key, kind) in &ui.exposes {
                let contract = match kind {
                    ExposeKind::Action => Value::Null,
                    ExposeKind::Block => match rows.get(key.as_str()) {
                        Some(row) => contract(row),
                        None => {
                            tracing::warn!(
                                module = %bundle.module_id,
                                key = %key,
                                "a module block has no components row; the manifest leaves its bundle out"
                            );
                            return None;
                        }
                    },
                };
                exposes.insert(key.clone(), json!({ "kind": kind.as_str(), "contract": contract }));
            }
            let mut attributes = Map::new();
            attributes.insert("moduleId".into(), json!(bundle.module_id));
            attributes.insert("version".into(), json!(bundle.version));
            attributes.insert(
                "manifest".into(),
                json!(format!(
                    "/ui/modules/{}/{}/ui-manifest.json",
                    bundle.module_id, ui.ui_sha256
                )),
            );
            attributes.insert("integrity".into(), json!(integrity));
            attributes.insert("exposes".into(), Value::Object(exposes));
            Some(ModuleBundle {
                kind: UI_MODULE_BUNDLES,
                id: bundle.install_id,
                attributes,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Isolated modules (kn-dev spec p4/14 C1, C9, Annex C). Security path.

/// One install whose UI runs isolated, as the [`IsolatedModules`] port reads it: the install's
/// facts from the request's `TenantTx`, its UI from the process's isolated index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsolatedInstall {
    /// The install's id.
    pub install_id: Uuid,
    /// The module.
    pub module_id: String,
    /// The installed version.
    pub version: String,
    /// The module's display name (the attribution line, C18).
    pub name: String,
    /// The install's `status`.
    pub status: String,
    /// `{isolated origin}/{slug}/module-ui/{moduleId}/{uiSha256}/frames/`.
    pub frames: String,
    /// The `block` keys of the stored UI manifest.
    pub blocks: BTreeSet<String>,
}

impl IsolatedInstall {
    /// C9: `active` or `pending`.
    pub fn runs(&self) -> bool {
        matches!(self.status.as_str(), "active" | "pending")
    }
}

/// The port the manifest reads its isolated modules through (C9). Core-modules implements it; it
/// answers nothing while isolated UI is off, and only tenant versions the index holds.
pub trait IsolatedModules: Send + Sync + 'static {
    /// The installs of `tx`'s tenant (`slug`) whose UI runs isolated.
    fn installed<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        slug: &'a str,
    ) -> BoxFuture<'a, Result<Vec<IsolatedInstall>, String>>;
}

/// The `isolatedModules` of a tenant (C9, Annex C): one per install that [`IsolatedInstall::runs`],
/// ordered by module id, each block's contract compiled from the tenant's `components` row with
/// `slots: []` (I3). An install whose block has no row is left out whole and logged.
pub fn isolated_modules(installed: &[IsolatedInstall], components: &[Map<String, Value>]) -> Vec<ModuleBundle> {
    let rows: BTreeMap<&str, &Map<String, Value>> = components.iter().map(|row| (text(row, "key"), row)).collect();
    let mut installed: Vec<&IsolatedInstall> = installed.iter().filter(|i| i.runs()).collect();
    installed.sort_by(|a, b| a.module_id.cmp(&b.module_id).then(a.install_id.cmp(&b.install_id)));
    installed
        .into_iter()
        .filter_map(|install| {
            let mut exposes = Map::new();
            for key in &install.blocks {
                let Some(row) = rows.get(key.as_str()) else {
                    tracing::warn!(
                        module = %install.module_id,
                        key = %key,
                        "an isolated block has no components row; the manifest leaves its module out"
                    );
                    return None;
                };
                let mut contract = contract(row);
                contract["slots"] = json!([]);
                exposes.insert(
                    key.clone(),
                    json!({"kind": ExposeKind::Block.as_str(), "contract": contract}),
                );
            }
            let mut attributes = Map::new();
            attributes.insert("moduleId".into(), json!(install.module_id));
            attributes.insert("version".into(), json!(install.version));
            attributes.insert("name".into(), json!(install.name));
            attributes.insert("frames".into(), json!(install.frames));
            attributes.insert("exposes".into(), Value::Object(exposes));
            Some(ModuleBundle {
                kind: UI_ISOLATED_MODULES,
                id: install.install_id,
                attributes,
            })
        })
        .collect()
}

/// The manifest document for a caller (`user_id`, holding the system permissions `held` admits)
/// of the tenant `slug`, from every `ui-routes` and `ui-setup-categories` row of the tenant, the
/// caller's `menus`, the `slots` [`resolve`] kept and the `theme` row the caller's effective
/// `ui.theme.active` names (spec p2/23), if any, and the tenant's `modules` ([`module_bundles`],
/// spec p4/08 C7, and [`isolated_modules`], kn-dev spec p4/14 C9, each joining the member its
/// `kind` names; empty in safe mode).
#[allow(clippy::too_many_arguments)]
pub fn document(
    slug: &str,
    user_id: Uuid,
    routes: &[Map<String, Value>],
    categories: &[Map<String, Value>],
    menus: &MenuRows<'_>,
    slots: &[Map<String, Value>],
    theme: Option<&Map<String, Value>>,
    modules: &[ModuleBundle],
    held: impl Fn(&str) -> bool,
) -> Result<Value, DocumentError> {
    let links = LinkBuilder::new(slug);
    let mut open: Vec<&Map<String, Value>> = routes
        .iter()
        .filter(|row| enabled(row) && may_open(row, &held))
        .collect();
    open.sort_by(|a, b| by_order_then_name(a, b));
    let named: BTreeSet<&str> = open
        .iter()
        .filter_map(|row| row.get("setupCategory").and_then(Value::as_str))
        .collect();
    let mut referenced: Vec<&Map<String, Value>> = categories
        .iter()
        .filter(|row| named.contains(text(row, "name")))
        .collect();
    referenced.sort_by(|a, b| by_order_then_name(a, b));

    let filter = Menus::new(&open, referenced.clone(), menus);
    let mut shared: Vec<Map<String, Value>> = menus
        .shared
        .iter()
        .filter(|row| enabled(row))
        .map(|row| filter.filtered(row))
        .filter(has_items)
        .collect();
    shared.sort_by(by_order_then_name);
    let shared: Vec<Resource> = shared
        .iter()
        .map(|row| resource(UI_MENUS, row, &MENU_ATTRIBUTES, &links))
        .collect();
    let favorites = menus.favorites.map(|row| {
        let id = text(row, "id");
        resource(UI_MENUS, &filter.filtered(row), &MENU_ATTRIBUTES, &links).self_link(links.path(&["me", UI_MENUS, id]))
    });

    let routes: Vec<Resource> = open
        .into_iter()
        .map(|row| resource(UI_ROUTES, row, &ROUTE_ATTRIBUTES, &links))
        .collect();
    let categories: Vec<Resource> = referenced
        .into_iter()
        .map(|row| resource(UI_SETUP_CATEGORIES, row, &CATEGORY_ATTRIBUTES, &links))
        .collect();
    let slots: Vec<Resource> = slots
        .iter()
        .map(|row| resource(UI_SLOT_ASSIGNMENTS, row, &SLOT_ATTRIBUTES, &links))
        .collect();
    let theme = theme.map(|row| resource(UI_THEMES, row, &THEME_ATTRIBUTES, &links));
    let of_kind = |kind: &str| -> Vec<Resource> {
        modules
            .iter()
            .filter(|bundle| bundle.kind == kind)
            .map(|bundle| Resource::new(bundle.kind, bundle.id.to_string()).attributes(bundle.attributes.clone()))
            .collect()
    };
    let isolated = of_kind(UI_ISOLATED_MODULES);
    let modules = of_kind(UI_MODULE_BUNDLES);
    let identifiers =
        |resources: &[Resource]| -> Vec<Identifier> { resources.iter().map(Resource::identifier).collect() };
    let manifest = Resource::new(UI_MANIFESTS, user_id.to_string())
        .relationship("routes", Relationship::to_many(identifiers(&routes)))
        .relationship("setupCategories", Relationship::to_many(identifiers(&categories)))
        .relationship("menus", Relationship::to_many(identifiers(&shared)))
        .relationship(
            "favorites",
            Relationship::to_one(favorites.as_ref().map(Resource::identifier)),
        )
        .relationship("slotAssignments", Relationship::to_many(identifiers(&slots)))
        .relationship("theme", Relationship::to_one(theme.as_ref().map(Resource::identifier)))
        .relationship("moduleBundles", Relationship::to_many(identifiers(&modules)))
        .relationship("isolatedModules", Relationship::to_many(identifiers(&isolated)))
        .self_link(links.path(&PATH))
        .build()?;
    let included = routes
        .into_iter()
        .chain(categories)
        .chain(shared)
        .chain(favorites)
        .chain(slots)
        .chain(theme)
        .chain(modules)
        .chain(isolated)
        .map(Resource::build)
        .collect::<Result<Vec<_>, _>>()?;
    let mut body = Document::resource(manifest).include(included).to_value();
    let version = stamp(&body);
    body["data"]["attributes"] = json!({ "version": version });
    Ok(body)
}

/// Sets `attributes.messagesVersion` (spec p2/41 → Liveness: the hash of the caller's message
/// catalog) and stamps the document again, so the stamp moves with any copy change.
pub fn with_messages_version(body: &mut Value, messages_version: &str) {
    body["data"]["attributes"]["messagesVersion"] = json!(messages_version);
    let version = stamp(body);
    body["data"]["attributes"]["version"] = json!(version);
}

/// The text of a `ui-messages` overlay row: a string, or a plural map's `other`.
fn overlay_text<'a>(messages: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    core_metadata::ui_messages::label_text(messages.get(key)?)
}

fn overlay(
    row: &mut Map<String, Value>,
    config_type: &str,
    natural_key: &str,
    fields: &[&str],
    messages: &Map<String, Value>,
) {
    for field in fields {
        let key = core_metadata::ui_messages::label_key(config_type, natural_key, field);
        if let Some(text) = overlay_text(messages, &key) {
            row.insert((*field).to_owned(), json!(text));
        }
    }
}

fn overlay_items(items: &mut [Value], menu: &str, messages: &Map<String, Value>) {
    for item in items.iter_mut().filter_map(Value::as_object_mut) {
        if let Some(key) = item.get("key").and_then(Value::as_str).map(str::to_owned) {
            overlay(item, UI_MENUS, &format!("{menu}.{key}"), &["label"], messages);
        }
        if let Some(children) = item.get_mut("children").and_then(Value::as_array_mut) {
            overlay_items(children, menu, messages);
        }
    }
}

/// Design call 9's label overlay (spec p2/41 → In rows): a `ui-messages` row
/// `label.<type>.<natural key>.<field>` of the caller's catalog replaces a route's `title` and
/// `description` (`label.ui-routes.<route name>.title`), a setup category's `displayName` and
/// `description` (`label.ui-setup-categories.<name>.displayName`) and a shared menu item's
/// `label` (`label.ui-menus.<menu name>.<item key>.label`, at any depth). The rows themselves are
/// unchanged; only the served copy is.
pub fn overlay_labels(
    routes: &mut [Map<String, Value>],
    categories: &mut [Map<String, Value>],
    menus: &mut [Map<String, Value>],
    messages: &Map<String, Value>,
) {
    if !messages.keys().any(|key| key.starts_with("label.")) {
        return;
    }
    for row in routes.iter_mut() {
        let name = text(row, "name").to_owned();
        overlay(row, UI_ROUTES, &name, &["title", "description"], messages);
    }
    for row in categories.iter_mut() {
        let name = text(row, "name").to_owned();
        overlay(
            row,
            UI_SETUP_CATEGORIES,
            &name,
            &["displayName", "description"],
            messages,
        );
    }
    for row in menus.iter_mut() {
        let name = text(row, "name").to_owned();
        if let Some(items) = row.get_mut("items").and_then(Value::as_array_mut) {
            overlay_items(items, &name, messages);
        }
    }
}

/// One stored module route of a tenant's install, as the manifest reads it (kn-dev spec p4/12
/// C34): the install's module and `status`, the route's key, its derived route and its declared
/// answer.
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleRouteRow {
    /// The install's module id.
    pub module: String,
    /// The install's `status`: only an `active` install serves routes.
    pub status: String,
    /// The route's key in the version's `module-routes.json`.
    pub key: String,
    /// The derived route (kn-routes), as stored.
    pub definition: Value,
    /// The route's declared answer (`{"kind": "redirect", "hosts"}`), if any.
    pub answer: Option<Value>,
}

/// The permission every signed-in API caller holds: a `required` route without one needs it.
const API_ACCESS: &str = "API_ACCESS";

/// The manifest's `moduleRoutes` (kn-dev spec p4/12 C34): the `required` routes of the tenant's
/// `active` installs whose permission the caller holds (`held`), ordered by module then key. Each
/// has `module`, `key`, `path` (below `/{slug}/modules/{module}`; `/` for the prefix itself),
/// `methods`, and `answer` when the route declares one. No `public` route and no route of an
/// install that is not `active` is listed.
pub fn module_routes(rows: &[ModuleRouteRow], held: impl Fn(&str) -> bool) -> Vec<Value> {
    let mut out: Vec<(&str, &str, Value)> = rows
        .iter()
        .filter(|row| row.status == "active")
        .filter(|row| row.definition.get("auth").and_then(Value::as_str) == Some("required"))
        .filter(|row| {
            held(
                row.definition
                    .get("permission")
                    .and_then(Value::as_str)
                    .unwrap_or(API_ACCESS),
            )
        })
        .filter_map(|row| {
            let prefix = format!("/modules/{}", row.module);
            let below = row.definition.get("path")?.as_str()?.strip_prefix(&prefix)?;
            let path = if below.is_empty() { "/" } else { below };
            let mut entry = json!({
                "module": row.module,
                "key": row.key,
                "path": path,
                "methods": row.definition.get("methods").cloned().unwrap_or_else(|| json!([])),
            });
            if let Some(answer) = &row.answer {
                entry["answer"] = answer.clone();
            }
            Some((row.module.as_str(), row.key.as_str(), entry))
        })
        .collect();
    out.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    out.into_iter().map(|(_, _, entry)| entry).collect()
}

/// `body` (a [`document`]) with `extra` attributes beside `version`, stamped again over the
/// document that holds them (spec p2/41: `safeModeAvailable`, `messagesVersion`), so the stamp
/// moves with them.
pub fn with_attributes(mut body: Value, extra: Map<String, Value>) -> Value {
    let mut attributes = match body["data"]["attributes"].take() {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    attributes.remove("version");
    attributes.extend(extra);
    body["data"]["attributes"] = Value::Object(attributes);
    let version = stamp(&body);
    body["data"]["attributes"]["version"] = json!(version);
    body
}

/// The stamp of a document (spec p2/33 R25): the lowercase hex SHA-256 of its canonical form
/// without `links`, which hold the URL and no row, and without `attributes.version` itself. It depends on nothing but the document, so a
/// caller's stamp discloses nothing and equal documents get equal stamps.
pub fn stamp(document: &Value) -> String {
    let mut body = document.clone();
    let unlink = |resource: &mut Value| {
        if let Some(resource) = resource.as_object_mut() {
            resource.remove("links");
        }
    };
    unlink(&mut body);
    unlink(&mut body["data"]);
    if let Some(data) = body["data"].as_object_mut() {
        let attributes = data.get_mut("attributes").and_then(Value::as_object_mut);
        if attributes.is_some_and(|attributes| {
            attributes.remove("version");
            attributes.is_empty()
        }) {
            data.remove("attributes");
        }
    }
    if let Some(included) = body.get_mut("included").and_then(Value::as_array_mut) {
        included.iter_mut().for_each(unlink);
    }
    canonical::sha256_hex(canonical::to_canonical_string(&body).as_bytes())
}

#[cfg(test)]
mod tests;
