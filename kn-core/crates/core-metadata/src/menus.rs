//! The rules of `ui-menus` (spec p2/22): the item tree, the closed regions and their lockout guard.
//!
//! kn-protocol's `ui-menu-items.v1` states an item's shape. These rules check it with one error
//! per item (R9), so `source.pointer` names the item and a bad tree writes nothing. A link's
//! `route` is a config reference: G1 reports a route that does not exist, and G2 keeps a route a
//! shared menu names. A region's row is the chrome's only menu, so it may not lose the way out.
//!
//! Kn-dev spec p3/12 C10: a link may carry a `count` badge. These rules check its shape (`enum`
//! for an operator other than `eq`, `invalidToken` for a value object other than
//! `{"$user": "id"}`) and the setting `ui.menus.max-counts` (`maxItems` at `items`). Its
//! `collection` is a config reference (G1, G2), and core-authz's count hook checks the collection
//! and fields under the author's read scope.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_model::Collection;
use core_model::ui_routes::UI_ROUTES;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::{FieldError, WriteError};
use crate::guards::references::{IN_USE, UNIQUE_VIOLATION};
use crate::hooks::{DefaultsHook, DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::personal;
use crate::store::{self, Record, Tx};

/// The collection.
pub const UI_MENUS: &str = "ui-menus";

/// The hook name in the binding snapshot.
pub const NAME: &str = "ui-menu-rules";

/// Links and groups in one shared menu.
pub const MAX_ITEMS_SETTING: &str = "ui.menus.max-items";
/// Its default.
pub const MAX_ITEMS_DEFAULT: u64 = 100;
/// Items in a personal menu.
pub const MAX_FAVORITES_SETTING: &str = "ui.favorites.max";
/// Its default.
pub const MAX_FAVORITES_DEFAULT: u64 = 25;
/// Count badges in one menu (kn-dev spec p3/12 C14).
pub const MAX_COUNTS_SETTING: &str = "ui.menus.max-counts";
/// Its default.
pub const MAX_COUNTS_DEFAULT: u64 = 5;

/// The item code of every shape error.
const ITEM: &str = "menuItem";
/// The code of a write that would lock people out of a region.
const LOCKOUT: &str = "menuLockout";

const SETUP_ROUTE: &str = "core.setup";
const SIGN_OUT: &str = "shell.sign-out";
const SETUP_REGION: &str = "setup";
const USER_REGION: &str = "user";

const ACTIONS: [&str; 8] = [
    "shell.profile",
    "shell.switch-workspace",
    "shell.switch-assignment",
    "shell.api-tokens",
    "shell.impersonate",
    "shell.theme-mode",
    "shell.density",
    SIGN_OUT,
];
const AREAS: [&str; 2] = ["app", "setup"];
const COLLECTIONS_SOURCE: &str = "collections";
const CATEGORIES_SOURCE: &str = "setup-categories";

/// Members every kind may carry, and the members of each kind beyond those.
const COMMON: [&str; 1] = ["key"];
const DECORATION: [&str; 3] = ["label", "icon", "areas"];
const LINK: [&str; 4] = ["route", "params", "query", "count"];
const COUNT: [&str; 2] = ["collection", "filters"];
const FILTER: [&str; 3] = ["field", "op", "value"];
/// The code of a count filter's operator other than `eq`.
const ENUM: &str = "enum";
/// The code of a count filter's value object other than `{"$user": "id"}`.
const INVALID_TOKEN: &str = "invalidToken";
const MAX_COUNT_FILTERS: usize = 3;
const MAX_NAME: usize = 100;
const GROUP: [&str; 1] = ["children"];
const SOURCE: [&str; 1] = ["source"];
const ACTION: [&str; 1] = ["action"];

const MAX_KEY: usize = 100;
const MAX_LABEL: usize = 100;
const MAX_ICON: usize = 50;
const MAX_PARAM: usize = 200;
const MAX_QUERY: usize = 8;
const MAX_QUERY_VALUE: usize = 500;

/// Whether the region has at most one shared row, which the chrome cannot do without.
fn locked_region(region: Option<&str>) -> bool {
    matches!(region, Some(SETUP_REGION | USER_REGION))
}

fn text<'a>(record: &'a Record, name: &str) -> Option<&'a str> {
    record.get(name).and_then(Value::as_str)
}

fn is_key(value: &str) -> bool {
    (1..=MAX_KEY).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_query_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase()) && bytes.all(|b| b.is_ascii_alphanumeric())
}

fn too_long(value: &str, max: usize) -> bool {
    value.encode_utf16().count() > max
}

/// What the tree is checked against.
pub struct Tree<'a> {
    /// A route's `:parameter` names, by route name. A missing name is G1's error.
    pub routes: &'a BTreeMap<String, Vec<String>>,
    /// Personal menus hold links only.
    pub personal: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Top,
    Child,
}

struct Checker<'a> {
    tree: &'a Tree<'a>,
    keys: BTreeMap<String, String>,
    errors: Vec<FieldError>,
}

impl Checker<'_> {
    fn error(&mut self, at: &str, message: impl Into<String>) {
        self.errors.push(FieldError::new(at, ITEM, message));
    }

    fn string(&mut self, item: &Map<String, Value>, at: &str, member: &str, max: usize) {
        match item.get(member) {
            None => {}
            Some(Value::String(value)) if !value.is_empty() && !too_long(value, max) => {}
            Some(_) => self.error(
                &format!("{at}/{member}"),
                format!("{member} is text of 1 to {max} characters"),
            ),
        }
    }

    fn only(&mut self, item: &Map<String, Value>, at: &str, allowed: &[&[&str]]) {
        for member in item.keys() {
            if !allowed.iter().any(|set| set.contains(&member.as_str())) {
                self.error(
                    &format!("{at}/{member}"),
                    format!("{member} does not belong on this item"),
                );
            }
        }
    }

    fn key(&mut self, item: &Map<String, Value>, at: &str) {
        let pointer = format!("{at}/key");
        let Some(key) = item.get("key").and_then(Value::as_str).filter(|k| is_key(k)) else {
            self.error(&pointer, "key is 1 to 100 letters, digits, - or _");
            return;
        };
        if let Some(first) = self.keys.get(key) {
            let detail = format!("key '{key}' is already used at {first}");
            self.error(&pointer, detail);
        } else {
            self.keys.insert(key.to_owned(), at.to_owned());
        }
    }

    fn areas(&mut self, item: &Map<String, Value>, at: &str) {
        let Some(areas) = item.get("areas") else {
            return;
        };
        let known = areas
            .as_array()
            .is_some_and(|list| list.iter().all(|a| a.as_str().is_some_and(|a| AREAS.contains(&a))));
        if !known {
            self.error(&format!("{at}/areas"), "areas lists app and setup only");
        }
    }

    fn params(&mut self, item: &Map<String, Value>, at: &str, route: &str) {
        let Some(expected) = self.tree.routes.get(route) else {
            return;
        };
        let pointer = format!("{at}/params");
        let empty = Map::new();
        let params = match item.get("params") {
            None => &empty,
            Some(Value::Object(params)) => params,
            Some(_) => {
                self.error(&pointer, "params is an object of the route's parameters");
                return;
            }
        };
        let values = params
            .values()
            .all(|v| v.as_str().is_some_and(|v| !v.is_empty() && !too_long(v, MAX_PARAM)));
        let names = params.len() == expected.len() && expected.iter().all(|name| params.contains_key(name));
        if !values || !names {
            let wanted = expected.join(", ");
            self.error(
                &pointer,
                format!("Route '{route}' takes exactly these parameters: [{wanted}]"),
            );
        }
    }

    fn query(&mut self, item: &Map<String, Value>, at: &str) {
        let Some(query) = item.get("query") else {
            return;
        };
        let good = query.as_object().is_some_and(|query| {
            query.len() <= MAX_QUERY
                && query.iter().all(|(name, value)| {
                    is_query_name(name) && value.as_str().is_some_and(|v| !too_long(v, MAX_QUERY_VALUE))
                })
        });
        if !good {
            self.error(
                &format!("{at}/query"),
                "query holds at most 8 named text values of at most 500 characters",
            );
        }
    }

    fn item(&mut self, value: &Value, at: &str, level: Level) {
        let Some(item) = value.as_object() else {
            self.error(at, "An item is an object");
            return;
        };
        self.key(item, at);
        let kinds = ["route", "children", "source", "action"]
            .iter()
            .filter(|kind| item.contains_key(**kind))
            .count();
        if kinds != 1 {
            self.error(at, "An item is exactly one of a link, a group, a source or an action");
            return;
        }
        if self.tree.personal && !item.contains_key("route") {
            self.error(at, "A personal menu holds links only");
            return;
        }
        if item.contains_key("source") {
            self.source(item, at, level);
            return;
        }
        self.string(item, at, "label", MAX_LABEL);
        self.string(item, at, "icon", MAX_ICON);
        self.areas(item, at);
        if let Some(route) = item.get("route") {
            self.only(item, at, &[&COMMON, &DECORATION, &LINK]);
            if let Some(route) = route.as_str() {
                self.params(item, at, route);
            }
            self.query(item, at);
            if let Some(count) = item.get("count") {
                self.count(count, &format!("{at}/count"));
            }
        } else if item.contains_key("children") {
            self.group(item, at, level);
        } else {
            self.only(item, at, &[&COMMON, &DECORATION, &ACTION]);
            if level == Level::Child {
                self.error(at, "A group holds links and collections sources");
            }
            if !item
                .get("action")
                .and_then(Value::as_str)
                .is_some_and(|a| ACTIONS.contains(&a))
            {
                self.error(
                    &format!("{at}/action"),
                    format!("action is one of {}", ACTIONS.join(", ")),
                );
            }
        }
    }

    /// A link's `count` (kn-dev spec p3/12 C10): its shape; the collection and fields are the
    /// reference guard's and the author's read scope's.
    fn count(&mut self, count: &Value, at: &str) {
        let Some(count) = count.as_object() else {
            self.error(at, "count is an object of a collection and its filters");
            return;
        };
        for member in count.keys().filter(|m| !COUNT.contains(&m.as_str())) {
            self.error(
                &format!("{at}/{member}"),
                format!("{member} does not belong on a count"),
            );
        }
        let named = count
            .get("collection")
            .and_then(Value::as_str)
            .is_some_and(|c| !c.is_empty() && !too_long(c, MAX_NAME));
        if !named {
            self.error(&format!("{at}/collection"), "collection names a collection");
        }
        let filters = count
            .get("filters")
            .and_then(Value::as_array)
            .filter(|f| (1..=MAX_COUNT_FILTERS).contains(&f.len()));
        let Some(filters) = filters else {
            self.error(&format!("{at}/filters"), "filters holds one to three filters");
            return;
        };
        for (index, filter) in filters.iter().enumerate() {
            self.count_filter(filter, &format!("{at}/filters/{index}"));
        }
    }

    fn count_filter(&mut self, filter: &Value, at: &str) {
        let Some(filter) = filter.as_object() else {
            self.error(at, "A filter is an object of field, op and value");
            return;
        };
        for member in filter.keys().filter(|m| !FILTER.contains(&m.as_str())) {
            self.error(
                &format!("{at}/{member}"),
                format!("{member} does not belong on a filter"),
            );
        }
        let field = filter
            .get("field")
            .and_then(Value::as_str)
            .is_some_and(|f| !f.is_empty() && !too_long(f, MAX_NAME));
        if !field {
            self.error(&format!("{at}/field"), "field names an attribute");
        }
        let op = filter.get("op").and_then(Value::as_str);
        if !matches!(op, Some("eq" | "isnull")) {
            self.errors.push(FieldError::new(
                &format!("{at}/op"),
                ENUM,
                "Value must be one of: eq, isnull",
            ));
        }
        let pointer = format!("{at}/value");
        // Kn-dev spec p8/27 R14: `isnull` takes a boolean (`true` matches null).
        if op == Some("isnull") {
            if !matches!(filter.get("value"), Some(Value::Bool(_))) {
                self.error(&pointer, "value of isnull is a boolean");
            }
            return;
        }
        match filter.get("value") {
            Some(Value::String(text)) if !too_long(text, MAX_QUERY_VALUE) => {}
            Some(Value::Number(_) | Value::Bool(_)) => {}
            Some(value @ Value::Object(_)) if is_user_token(value) => {}
            // Kn-dev spec p9/13 R5: a menu is not tree-scoped, so it keeps `id` only.
            Some(value @ Value::Object(_)) if is_org_node_token(value) => self.errors.push(FieldError::new(
                &pointer,
                INVALID_TOKEN,
                "A menu count takes {\"$user\": \"id\"}, never {\"$user\": \"orgNode\"}",
            )),
            Some(Value::Object(_)) => self.errors.push(FieldError::new(
                &pointer,
                INVALID_TOKEN,
                "A value object is exactly {\"$user\": \"id\"}",
            )),
            _ => self.error(
                &pointer,
                "value is text of at most 500 characters, a number, a boolean or {\"$user\": \"id\"}",
            ),
        }
    }

    fn source(&mut self, item: &Map<String, Value>, at: &str, level: Level) {
        self.only(item, at, &[&COMMON, &SOURCE]);
        let pointer = format!("{at}/source");
        match item.get("source").and_then(Value::as_str) {
            Some(COLLECTIONS_SOURCE) => {}
            Some(CATEGORIES_SOURCE) if level == Level::Top => {}
            Some(CATEGORIES_SOURCE) => self.error(&pointer, "setup-categories is top level only"),
            _ => self.error(&pointer, "source is collections or setup-categories"),
        }
    }

    fn group(&mut self, item: &Map<String, Value>, at: &str, level: Level) {
        self.only(item, at, &[&COMMON, &DECORATION, &GROUP]);
        if level == Level::Child {
            self.error(at, "A group holds links and collections sources, one level deep");
            return;
        }
        if !item.contains_key("label") {
            self.error(&format!("{at}/label"), "A group needs a label");
        }
        let children = item.get("children").and_then(Value::as_array).filter(|c| !c.is_empty());
        let Some(children) = children else {
            self.error(&format!("{at}/children"), "A group holds one or more items");
            return;
        };
        for (index, child) in children.iter().enumerate() {
            let child_at = format!("{at}/children/{index}");
            if child.get("children").is_some() {
                self.error(&child_at, "A group holds links and collections sources, one level deep");
                continue;
            }
            self.item(child, &child_at, Level::Child);
        }
    }
}

/// Every problem of `items` (R5, R9), one error per position, at `items/...`.
pub fn check_items(items: &Value, tree: &Tree<'_>) -> Vec<FieldError> {
    let Some(list) = items.as_array() else {
        return vec![FieldError::new("items", ITEM, "items is an array")];
    };
    let mut checker = Checker {
        tree,
        keys: BTreeMap::new(),
        errors: Vec::new(),
    };
    for (index, item) in list.iter().enumerate() {
        checker.item(item, &format!("items/{index}"), Level::Top);
    }
    checker.errors
}

/// Whether `value` is the closed token `{"$user": "id"}` (kn-dev spec p3/12 D4).
pub fn is_user_token(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|members| members.len() == 1 && members.get("$user").and_then(Value::as_str) == Some("id"))
}

/// Whether `value` is `{"$user": "orgNode"}` (kn-dev spec p9/13 R5), which a menu refuses.
fn is_org_node_token(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|members| members.len() == 1 && members.get("$user").and_then(Value::as_str) == Some("orgNode"))
}

/// The links of `items` that carry a `count`, children included.
pub fn counts(items: &Value) -> u64 {
    fn walk(items: &[Value]) -> u64 {
        items
            .iter()
            .map(|item| {
                u64::from(item.get("route").is_some() && item.get("count").is_some())
                    + item.get("children").and_then(Value::as_array).map_or(0, |c| walk(c))
            })
            .sum()
    }
    items.as_array().map_or(0, |items| walk(items))
}

/// Links and groups, children included.
fn counted(items: &[Value]) -> u64 {
    items
        .iter()
        .map(|item| {
            let own = u64::from(item.get("route").is_some() || item.get("children").is_some());
            own + item
                .get("children")
                .and_then(Value::as_array)
                .map_or(0, |children| counted(children))
        })
        .sum()
}

/// The lockout guard: the row of a closed region keeps its way out.
pub fn lockout(region: Option<&str>, items: &Value) -> Option<FieldError> {
    let list = items.as_array()?;
    let has = |member: &str, value: &str| {
        list.iter().any(|item| {
            item.get(member).and_then(Value::as_str) == Some(value)
                || item.get("children").and_then(Value::as_array).is_some_and(|c| {
                    c.iter()
                        .any(|child| child.get(member).and_then(Value::as_str) == Some(value))
                })
        })
    };
    match region {
        Some(USER_REGION) if !has("action", SIGN_OUT) => Some(FieldError::new(
            "items",
            LOCKOUT,
            format!("The user menu keeps the {SIGN_OUT} action"),
        )),
        Some(SETUP_REGION) if !has("route", SETUP_ROUTE) && !has("source", CATEGORIES_SOURCE) => Some(FieldError::new(
            "items",
            LOCKOUT,
            format!("The setup menu keeps {SETUP_ROUTE} or a {CATEGORIES_SOURCE} source"),
        )),
        _ => None,
    }
}

const TAKEN_NAME: &str = "SELECT EXISTS (SELECT 1 FROM ui_menu WHERE tenant_id = $1 AND owner_id IS NULL \
     AND name = $2 AND id IS DISTINCT FROM $3)";
const TAKEN_REGION: &str = "SELECT EXISTS (SELECT 1 FROM ui_menu WHERE tenant_id = $1 AND owner_id IS NULL \
     AND region = $2 AND id IS DISTINCT FROM $3)";
const TAKEN_OWNER: &str = "SELECT EXISTS (SELECT 1 FROM ui_menu WHERE tenant_id = $1 AND owner_id = $2 \
     AND id IS DISTINCT FROM $3)";

fn taken(detail: String, field: &str) -> WriteError {
    let mut meta = Map::new();
    meta.insert("fields".into(), Value::Array(vec![Value::String(field.to_owned())]));
    WriteError::Conflict {
        code: UNIQUE_VIOLATION,
        detail,
        meta,
    }
}

fn tenant_of(tx: &Tx<'_, '_>) -> Result<kn_db::TenantId, WriteError> {
    tx.tenant()
        .ok_or_else(|| WriteError::Internal("a menu write needs a tenant".into()))
}

/// Whether a row other than `id` answers `sql` for the tenant and `value`.
async fn exists<T>(tx: &mut Tx<'_, '_>, sql: &'static str, value: T, id: Option<Uuid>) -> Result<bool, WriteError>
where
    T: for<'q> sqlx::Encode<'q, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send,
{
    let query = sqlx::query_scalar::<_, bool>(sql)
        .bind(tenant_of(tx)?.as_uuid())
        .bind(value)
        .bind(id);
    match tx {
        Tx::Tenant(t) => query.fetch_one(t.conn()).await,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_one(t.conn()).await,
    }
    .map_err(WriteError::Database)
}

/// The rules, bound before the reference guards.
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// Binds the rules on `ui-menus`.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        let rules = Arc::new(Self(settings.clone()));
        builder
            .defaults(UI_MENUS, NAME, rules.clone())
            .validator(UI_MENUS, NAME, rules.clone())
            .delete_guard(UI_MENUS, NAME, rules)
    }

    async fn limit(&self, tx: &Tx<'_, '_>, personal: bool) -> Result<(u64, u64), WriteError> {
        let view = self
            .0
            .tenant(tenant_of(tx)?)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        let items = if personal {
            view.u64_or(MAX_FAVORITES_SETTING, MAX_FAVORITES_DEFAULT)
        } else {
            view.u64_or(MAX_ITEMS_SETTING, MAX_ITEMS_DEFAULT)
        };
        Ok((items, view.u64_or(MAX_COUNTS_SETTING, MAX_COUNTS_DEFAULT)))
    }

    /// One writer at a time per scope, so the checks below answer `409` and no write reaches the
    /// indexes that back them.
    async fn unique(
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        after: &Record,
        owner: Option<&str>,
    ) -> Result<(), WriteError> {
        let id = before
            .and_then(|row| text(row, "id"))
            .and_then(|id| Uuid::parse_str(id).ok());
        if let Some(owner) = owner {
            store::advisory_lock(tx, &format!("{UI_MENUS}:{owner}")).await?;
            let owner = Uuid::parse_str(owner).map_err(|e| WriteError::Internal(e.to_string()))?;
            return if exists(tx, TAKEN_OWNER, owner, id).await? {
                Err(taken("A user has at most one personal menu".to_owned(), "ownerId"))
            } else {
                Ok(())
            };
        }
        store::advisory_lock(tx, UI_MENUS).await?;
        let name = text(after, "name").unwrap_or_default();
        if exists(tx, TAKEN_NAME, name.to_owned(), id).await? {
            return Err(taken(format!("{UI_MENUS} '{name}' already exists"), "name"));
        }
        let region = text(after, "region");
        if let Some(region) = region.filter(|r| locked_region(Some(r)))
            && exists(tx, TAKEN_REGION, region.to_owned(), id).await?
        {
            return Err(taken(format!("The {region} region already has its row"), "region"));
        }
        Ok(())
    }
}

/// The routes a tree may name, with their parameters.
async fn routes(context: &HookContext<'_>, tx: &mut Tx<'_, '_>) -> Result<BTreeMap<String, Vec<String>>, WriteError> {
    let collection = context
        .registry
        .get(UI_ROUTES)
        .ok_or_else(|| WriteError::Internal("the ui-routes collection is missing".into()))?;
    Ok(store::list(tx, collection)
        .await?
        .iter()
        .filter_map(|row| {
            let parameters = text(row, "path")?
                .split('/')
                .filter_map(|segment| segment.strip_prefix(':'))
                .map(str::to_owned)
                .collect();
            Some((text(row, "name")?.to_owned(), parameters))
        })
        .collect())
}

impl DefaultsHook for Rules {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            // A personal menu drives no region, so the field's default does not apply.
            if context.pipeline.personal_owner().is_some() {
                record.entry("region").or_insert(Value::Null);
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Fills a create from the route it came through, no stored field.
        Vec::new()
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let owner = personal::owner(context.collection, after);
            let personal = owner.is_some();
            let region = text(after, "region");
            let null = Value::Null;
            let items = after.get("items").unwrap_or(&null);
            let routes = routes(&context, tx).await?;
            let mut errors = check_items(
                items,
                &Tree {
                    routes: &routes,
                    personal,
                },
            );
            if personal && region.is_some() {
                errors.push(FieldError::new("region", ITEM, "A personal menu has no region"));
            }
            if !personal && region.is_none() {
                errors.push(FieldError::new("region", ITEM, "A shared menu has a region"));
            }
            let moved = before.is_some_and(|b| locked_region(text(b, "region")) && text(b, "region") != region);
            if moved {
                errors.push(FieldError::new(
                    "region",
                    LOCKOUT,
                    "The setup and user rows keep their region",
                ));
            }
            if let Some(list) = items.as_array() {
                let count = if personal {
                    u64::try_from(list.len()).unwrap_or(u64::MAX)
                } else {
                    counted(list)
                };
                let (limit, max_counts) = self.limit(tx, personal).await?;
                if count > limit {
                    errors.push(FieldError::new(
                        "items",
                        "maxItems",
                        format!("A menu holds at most {limit} items"),
                    ));
                }
                // C10: a lowered setting refuses no saved menu, only a write that adds counts.
                let after_counts = counts(items);
                let before_counts = before.and_then(|b| b.get("items")).map_or(0, counts);
                if after_counts > max_counts && after_counts > before_counts {
                    errors.push(FieldError::new(
                        "items",
                        "maxItems",
                        format!("A menu holds at most {max_counts} count badges"),
                    ));
                }
            }
            errors.extend(lockout(region, items));
            if errors.is_empty() {
                Self::unique(tx, before, after, owner).await?;
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored row on an update that does not send them, and `before` the
        // region. The route catalog takes no field grants and every member has it in the manifest.
        StoredRead::each(&Trigger::AnyUpdate, UI_MENUS, &["items", "name", "ownerId", "region"])
    }
}

impl DeleteGuard for Rules {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if context.actor.is_api_caller()
                && !personal::is_personal(context.collection, record)
                && locked_region(text(record, "region"))
            {
                return Err(WriteError::Conflict {
                    code: IN_USE,
                    detail: "The chrome needs the setup and user menus".to_owned(),
                    meta: Map::new(),
                });
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, UI_MENUS, &["ownerId", "region"])
    }
}

#[cfg(test)]
mod tests;
