//! `GET /{slug}/api/ui/manifest` (spec p2/09a → `GET /api/ui/manifest`): the shell's route table
//! for one caller, as a JSON:API document (spec p2/40, kn-protocol `ui-manifest.v1`).
//!
//! The `ui-manifests` singleton (`id`: the caller's user id) has two to-many relationships,
//! always included:
//!
//! - `routes`: the tenant's enabled `ui-routes` rows the caller may open ([`may_open`]: an empty
//!   `permissions`, or any one of them held), by `sortOrder`, then `name`;
//! - `setupCategories`: only the `ui-setup-categories` some returned route names, in the same
//!   order.
//!
//! Each included resource carries the fields of its kn-protocol schema, without `id` and
//! `enabled`, and `links.self` its record URL. A member never learns that a setup route exists.
//! This module builds the document; core-authz verifies the caller and reads the rows.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use core_model::ui_routes::{UI_ROUTES, UI_SETUP_CATEGORIES};
use kn_jsonapi::{Document, DocumentError, Identifier, LinkBuilder, Relationship, Resource};
use serde_json::{Map, Value};
use uuid::Uuid;

/// The manifest's resource type.
pub const UI_MANIFESTS: &str = "ui-manifests";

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

/// The manifest document for a caller (`user_id`, holding the system permissions `held` admits)
/// of the tenant `slug`, from every `ui-routes` and `ui-setup-categories` row of the tenant.
pub fn document(
    slug: &str,
    user_id: Uuid,
    routes: &[Map<String, Value>],
    categories: &[Map<String, Value>],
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

    let routes: Vec<Resource> = open
        .into_iter()
        .map(|row| resource(UI_ROUTES, row, &ROUTE_ATTRIBUTES, &links))
        .collect();
    let categories: Vec<Resource> = referenced
        .into_iter()
        .map(|row| resource(UI_SETUP_CATEGORIES, row, &CATEGORY_ATTRIBUTES, &links))
        .collect();
    let identifiers =
        |resources: &[Resource]| -> Vec<Identifier> { resources.iter().map(Resource::identifier).collect() };
    let manifest = Resource::new(UI_MANIFESTS, user_id.to_string())
        .relationship("routes", Relationship::to_many(identifiers(&routes)))
        .relationship("setupCategories", Relationship::to_many(identifiers(&categories)))
        .self_link(links.path(&PATH))
        .build()?;
    let included = routes
        .into_iter()
        .chain(categories)
        .map(Resource::build)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Document::resource(manifest).include(included).to_value())
}

#[cfg(test)]
mod tests;
