//! Author limits (spec p2/41 R16, "editing grants nothing"; a security path). A view runs as its
//! viewer, so a view grants its author nothing; the risk runs the other way, an author placing a
//! surface in front of a stronger admin. So an author places only what they could do themselves:
//! on a create, `PATCH`, revert or apply of `ui-views`, `ui-routes` or `ui-slot-assignments`, for
//! every view node, view `actions` entry, `target` or `target.params` added or changed,
//!
//! - a component or record action whose catalog entry has `authorPermission` needs the caller to
//!   hold it now;
//! - a prop annotated `x-kn-writes` (`collection` or `configType`) with a literal value needs the
//!   caller to pass that collection's `writePermission` (a route's literal `params` value fed to
//!   such a prop through `{"$route": …}` included);
//! - such a prop given by a binding needs `MODIFY_ALL_DATA`.
//!
//! Kn-dev spec p3/12 C13: adding or changing a view `actions` entry that is a `flow.launch` needs
//! `MANAGE_WORKFLOWS` now. That check is its own hook, bound before the view's save checks, so an
//! author without it learns no flow name and makes no graph edge.
//!
//! The refusal is `403 VIEW_AUTHOR_NOT_PERMITTED` with a pointer at what was placed, and nothing
//! is written. Removing a node is free. Packages, resets and every other trusted actor are exempt:
//! packaged content is trusted. The check is data: the catalog's `authorPermission`, the props
//! schema's `x-kn-writes` and `x-kn-ref`, and each collection's own `writePermission`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use core_model::ui_routes::{UI_ROUTES, strings_in};
use core_views::Descriptor;
use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::{Map, Value};

use crate::slots::by_key;
use crate::views::UI_VIEWS;

/// The refusal's code.
pub const AUTHOR_NOT_PERMITTED: &str = "VIEW_AUTHOR_NOT_PERMITTED";

const SLOT_ASSIGNMENTS: &str = "ui-slot-assignments";
/// What a prop given by a binding needs: it may write any collection.
const ANY_COLLECTION: &str = "MODIFY_ALL_DATA";

/// The caller's profile grants, read in the write's transaction: "holds it now".
const HELD: &str = "SELECT p.permission_name FROM platform_user u \
     JOIN profile_system_permission p ON p.tenant_id = u.tenant_id AND p.profile_id = u.profile_id \
     WHERE u.tenant_id = $1 AND u.id = $2 AND u.status = 'ACTIVE'";

/// What one placement needs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Need {
    /// The caller holds this permission.
    Permission(String),
    /// The caller passes this collection's (or config type's) `writePermission`.
    Writes(String),
}

/// One placement and what it needs, at the attribute path a refusal points to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Ask {
    pub(crate) field: String,
    pub(crate) need: Need,
}

/// One segment appended to an attribute path (RFC 6901 escaping).
fn child(at: &str, segment: &str) -> String {
    format!("{at}/{}", segment.replace('~', "~0").replace('/', "~1"))
}

fn is_binding(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.len() == 1 && map.keys().all(|key| key.starts_with('$')))
}

/// The `$route` parameter a value binds, if it is that binding.
fn route_binding(value: &Value) -> Option<&str> {
    value.as_object().filter(|map| map.len() == 1)?.get("$route")?.as_str()
}

/// Whether `schema` names component keys (`x-kn-ref` of type `components`), directly or as the
/// items of a list.
fn names_components(schema: &Value) -> bool {
    let refers = |schema: &Value| schema["x-kn-ref"]["type"] == "components";
    refers(schema) || schema.get("items").is_some_and(refers)
}

/// The catalog the walk reads.
pub(crate) type Lookup<'a> = &'a dyn Fn(&str) -> Option<&'a Descriptor>;

fn component_asks(keys: &[&str], field: &str, catalog: Lookup<'_>, out: &mut Vec<Ask>) {
    for key in keys {
        if let Some(permission) = catalog(key).and_then(|d| d.author_permission.clone()) {
            out.push(Ask {
                field: field.to_owned(),
                need: Need::Permission(permission),
            });
        }
    }
}

/// The asks of `props` given to `descriptor`, at `at`: record actions and other component keys
/// a prop names, and every `x-kn-writes` prop. `literal` resolves a `$route` binding to a
/// literal the row supplies (a view route's `params`), with the attribute path to point at.
fn props_asks(
    descriptor: &Descriptor,
    props: &Map<String, Value>,
    at: &str,
    catalog: Lookup<'_>,
    literal: &dyn Fn(&str) -> Option<(String, Value)>,
    out: &mut Vec<Ask>,
) {
    let properties = descriptor.props_schema.get("properties").and_then(Value::as_object);
    for (name, value) in props {
        let Some(schema) = properties.and_then(|known| known.get(name)) else {
            continue;
        };
        let field = child(at, name);
        let (field, value) = match route_binding(value).and_then(literal) {
            Some((pointer, value)) => (pointer, value),
            None => (field, value.clone()),
        };
        if names_components(schema) {
            let mut keys = Vec::new();
            strings_in(&value, &mut keys);
            component_asks(&keys, &field, catalog, out);
        }
        if !matches!(
            schema.get("x-kn-writes").and_then(Value::as_str),
            Some("collection" | "configType")
        ) {
            continue;
        }
        if is_binding(&value) {
            out.push(Ask {
                field,
                need: Need::Permission(ANY_COLLECTION.to_owned()),
            });
            continue;
        }
        let mut names = Vec::new();
        strings_in(&value, &mut names);
        for name in names {
            out.push(Ask {
                field: field.clone(),
                need: Need::Writes(name.to_owned()),
            });
        }
    }
}

/// A node without its children: what this node itself places.
fn own(node: &Value) -> Value {
    let mut node = node.clone();
    if let Some(map) = node.as_object_mut() {
        map.remove("slots");
    }
    node
}

fn index<'a>(nodes: &'a Value, out: &mut BTreeMap<&'a str, &'a Value>) {
    for node in nodes.as_array().map(Vec::as_slice).unwrap_or_default() {
        if let Some(id) = node.get("id").and_then(Value::as_str) {
            out.insert(id, node);
        }
        for children in node
            .get("slots")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|slots| slots.values())
        {
            index(children, out);
        }
    }
}

fn walk_nodes(
    nodes: &Value,
    at: &str,
    before: &BTreeMap<&str, &Value>,
    catalog: Lookup<'_>,
    literal: &dyn Fn(&str) -> Option<(String, Value)>,
    out: &mut Vec<Ask>,
) {
    for (i, node) in nodes
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let node_at = child(at, &i.to_string());
        let id = node.get("id").and_then(Value::as_str).unwrap_or_default();
        let changed = before.get(id).is_none_or(|old| own(old) != own(node));
        let key = node.get("type").and_then(Value::as_str).unwrap_or_default();
        if changed && let Some(descriptor) = catalog(key) {
            component_asks(&[key], &node_at, catalog, out);
            if let Some(props) = node.get("props").and_then(Value::as_object) {
                props_asks(descriptor, props, &child(&node_at, "props"), catalog, literal, out);
            }
        }
        for (slot, children) in node.get("slots").and_then(Value::as_object).into_iter().flatten() {
            walk_nodes(
                children,
                &child(&child(&node_at, "slots"), slot),
                before,
                catalog,
                literal,
                out,
            );
        }
    }
}

/// The asks of a view definition `after` over `before`: each node added or changed, and each
/// `actions` entry added or changed (a component key it names).
pub(crate) fn view_asks(before: Option<&Value>, after: &Value, catalog: Lookup<'_>) -> Vec<Ask> {
    let mut old = BTreeMap::new();
    if let Some(before) = before {
        index(before.get("nodes").unwrap_or(&Value::Null), &mut old);
    }
    let mut out = Vec::new();
    let none = |_: &str| None;
    walk_nodes(
        after.get("nodes").unwrap_or(&Value::Null),
        "definition/nodes",
        &old,
        catalog,
        &none,
        &mut out,
    );
    let previous = before.and_then(|b| b.get("actions")).and_then(Value::as_object);
    for (name, action) in after.get("actions").and_then(Value::as_object).into_iter().flatten() {
        if previous.and_then(|p| p.get(name)) == Some(action) {
            continue;
        }
        let mut keys = Vec::new();
        strings_in(action, &mut keys);
        component_asks(&keys, &child("definition/actions", name), catalog, &mut out);
    }
    out
}

/// The asks of a route's or slot assignment's `target` (spec p2/41 R16). `view`: the definition
/// of the view a `view` target names, whose `$route`-bound props read the target's literal
/// `params`.
pub(crate) fn target_asks(target: &Value, view: Option<&Value>, catalog: Lookup<'_>) -> Vec<Ask> {
    let mut out = Vec::new();
    let reference = target.get("ref").and_then(Value::as_str).unwrap_or_default();
    let params = target.get("params").and_then(Value::as_object);
    match target.get("kind").and_then(Value::as_str) {
        Some("component") => {
            component_asks(&[reference], "target", catalog, &mut out);
            if let (Some(descriptor), Some(params)) = (catalog(reference), params) {
                let none = |_: &str| None;
                props_asks(descriptor, params, "target/params", catalog, &none, &mut out);
            }
        }
        Some("view") => {
            let Some(params) = params else { return out };
            let mut keys = Vec::new();
            params.values().for_each(|value| strings_in(value, &mut keys));
            component_asks(&keys, "target/params", catalog, &mut out);
            if let Some(view) = view {
                let literal = |name: &str| {
                    let value = params.get(name)?;
                    Some((child("target/params", name), value.clone()))
                };
                let mut found = Vec::new();
                walk_nodes(
                    view.get("nodes").unwrap_or(&Value::Null),
                    "target",
                    &BTreeMap::new(),
                    catalog,
                    &literal,
                    &mut found,
                );
                // Only what the params decide: the view's own nodes were its author's to place.
                out.extend(found.into_iter().filter(|ask| ask.field.starts_with("target/params/")));
            }
        }
        _ => {}
    }
    out
}

/// Whether a caller holding `held` passes `ask`.
fn passes(ask: &Ask, held: &BTreeSet<String>, registry: &core_model::SystemCollectionRegistry) -> bool {
    match &ask.need {
        Need::Permission(name) => held.contains(name),
        // A user collection has no `writePermission`: its writes are its object grants'.
        Need::Writes(name) => registry
            .get(name)
            .and_then(|collection| collection.spec.write_permission.as_deref())
            .is_none_or(|names| names.iter().any(|name| held.contains(name))),
    }
}

fn refusal(ask: &Ask) -> FieldError {
    let message = match &ask.need {
        Need::Permission(name) => format!("Placing this needs {name}, which you do not hold"),
        Need::Writes(name) => format!("This writes {name}, which you may not write"),
    };
    FieldError::new(&ask.field, AUTHOR_NOT_PERMITTED, message)
}

/// What the writer holds: `None` for a trusted actor. Under an apply, the permissions pinned at
/// admission decide (spec p2/31 R37): for a delegated apply that is the meet, never the caller's
/// own profile (kn-dev spec p5/15 C7 (b)). A delegated write without pinned evidence holds
/// nothing, so it is refused, never decided one-sided.
pub(crate) async fn held(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
) -> Result<Option<BTreeSet<String>>, WriteError> {
    let Actor::User { tenant_id, user_id, .. } = context.actor else {
        return Ok(None);
    };
    if let Some(pinned) = context
        .user_authorization
        .and_then(|evidence| evidence.pinned_permissions())
    {
        return Ok(Some(pinned.clone()));
    }
    if crate::delegated::is_delegated_write(context) {
        return Ok(Some(BTreeSet::new()));
    }
    held_by(tx, *tenant_id, *user_id).await.map(Some)
}

/// The permissions `user` holds now, read in `tx`; none outside the user's own tenant.
async fn held_by(
    tx: &mut Tx<'_, '_>,
    tenant: kn_db::TenantId,
    user: uuid::Uuid,
) -> Result<BTreeSet<String>, WriteError> {
    if tx.tenant() != Some(tenant) {
        return Ok(BTreeSet::new());
    }
    let query = sqlx::query_scalar::<_, String>(HELD).bind(tenant.as_uuid()).bind(user);
    let names = match tx {
        Tx::Tenant(t) => query.fetch_all(t.conn()).await,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_all(t.conn()).await,
    }
    .map_err(WriteError::Database)?;
    Ok(names.into_iter().collect())
}

/// Whether `user` holds `permission` now (kn-dev spec p3/12 C13).
pub(crate) async fn holds_now(
    tx: &mut Tx<'_, '_>,
    tenant: kn_db::TenantId,
    user: uuid::Uuid,
    permission: &str,
) -> Result<bool, WriteError> {
    Ok(held_by(tx, tenant, user).await?.contains(permission))
}

/// The `flow.launch` actions of `after` added or changed over `before` (C13).
pub(crate) fn flow_launch_asks(before: Option<&Value>, after: &Value) -> Vec<Ask> {
    let previous = before.and_then(|b| b.get("actions")).and_then(Value::as_object);
    core_views::flow_launches(after)
        .into_iter()
        .filter(|(name, _)| {
            let now = after.pointer(&format!("/actions/{name}"));
            previous.and_then(|p| p.get(*name)) != now
        })
        .map(|(name, _)| Ask {
            field: child("definition/actions", name),
            need: Need::Permission(crate::views::MANAGE_WORKFLOWS.to_owned()),
        })
        .collect()
}

/// C13: a view's added or changed `flow.launch` needs `MANAGE_WORKFLOWS`, before the save checks.
#[derive(Debug, Default)]
pub struct FlowLaunchAuthor;

impl ValidatorHook for FlowLaunchAuthor {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let null = Value::Null;
            let new = after.get("definition").unwrap_or(&null);
            let asks = flow_launch_asks(before.and_then(|row| row.get("definition")), new);
            if asks.is_empty() {
                return Ok(Vec::new());
            }
            // Packages, resets and the other trusted actors are exempt.
            let Some(held) = held(&context, tx).await? else {
                return Ok(Vec::new());
            };
            let errors: Vec<FieldError> = asks
                .iter()
                .filter(|ask| !passes(ask, &held, context.registry))
                .map(refusal)
                .collect();
            if errors.is_empty() {
                return Ok(Vec::new());
            }
            Err(WriteError::View { status: 403, errors })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyUpdate, UI_VIEWS, &["definition"])
    }
}

/// C13's hook, bound before `views::hooks` so it answers before the view's save checks.
pub fn flow_launch_hooks(builder: HooksBuilder) -> HooksBuilder {
    builder.validator(UI_VIEWS, "flow-launch-author", Arc::new(FlowLaunchAuthor))
}

/// Every component a placement can name is a string value in the target, its params, or
/// the referenced view definition. Fetch matching descriptors on this write's tenant transaction.
pub(crate) async fn referenced_components(
    tx: &mut Tx<'_, '_>,
    placement: &Value,
    view: Option<&Value>,
) -> Result<Vec<Record>, WriteError> {
    let mut keys = Vec::new();
    strings_in(placement, &mut keys);
    if let Some(view) = view {
        strings_in(view, &mut keys);
    }
    keys.sort_unstable();
    keys.dedup();
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("component lookup needs a tenant".into()))?;
    let query = sqlx::query_scalar::<_, sqlx::types::Json<Record>>(
        "SELECT jsonb_build_object('key',key,'version',version,'placements',placements,'bundle',bundle,'surface',surface,'renderers',renderers, \
         'propsSchema',props_schema,'events',events,'slots',slots,'authorPermission',author_permission) \
         FROM component WHERE tenant_id = $1 AND key = ANY($2)",
    )
    .bind(tenant.as_uuid())
    .bind(keys);
    let rows = match tx {
        Tx::Tenant(t) => query.fetch_all(t.conn()).await,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_all(t.conn()).await,
    }
    .map_err(WriteError::Database)?;
    Ok(rows.into_iter().map(|row| row.0).collect())
}

/// The R16 hook of the three collections that place code.
#[derive(Debug, Default)]
pub struct AuthorLimits;

impl ValidatorHook for AuthorLimits {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            // Packages, resets and the other trusted actors are exempt.
            let Some(held) = held(&context, tx).await? else {
                return Ok(Vec::new());
            };
            let name = context.collection.name();
            let field = if name == UI_VIEWS { "definition" } else { "target" };
            let old = before.and_then(|row| row.get(field));
            let new = after.get(field).unwrap_or(&Value::Null);
            if old == Some(new) {
                return Ok(Vec::new());
            }
            let view = if name != UI_VIEWS
                && new.get("kind").and_then(Value::as_str) == Some("view")
                && new.get("params").is_some()
            {
                let reference = new.get("ref").and_then(Value::as_str).unwrap_or_default();
                by_key(&context, tx, UI_VIEWS, "name", reference).await?
            } else {
                None
            };
            let definition = view.as_ref().and_then(|row| row.get("definition"));
            let descriptors: BTreeMap<_, _> = referenced_components(tx, new, definition)
                .await?
                .into_iter()
                .filter_map(|row| Descriptor::from_record(&Value::Object(row)))
                .map(|descriptor| (descriptor.key.clone(), descriptor))
                .collect();
            let lookup = |key: &str| descriptors.get(key);
            let asks = if name == UI_VIEWS {
                view_asks(old, new, &lookup)
            } else {
                target_asks(new, definition, &lookup)
            };
            let errors: Vec<FieldError> = asks
                .iter()
                .filter(|ask| !passes(ask, &held, context.registry))
                .map(refusal)
                .collect();
            if errors.is_empty() {
                return Ok(Vec::new());
            }
            Err(WriteError::View { status: 403, errors })
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // `before` is the stored row; `after` holds the stored definition or target on an update
        // that does not send it, so an unchanged one asks nothing.
        let field = if collection.name() == UI_VIEWS {
            "definition"
        } else {
            "target"
        };
        StoredRead::each(&Trigger::AnyUpdate, collection.name(), &[field])
    }
}

/// This module's hooks.
pub fn hooks(builder: HooksBuilder) -> HooksBuilder {
    let limits = Arc::new(AuthorLimits);
    builder
        .validator(UI_VIEWS, "author-limits", limits.clone())
        .validator(UI_ROUTES, "author-limits", limits.clone())
        .validator(SLOT_ASSIGNMENTS, "author-limits", limits)
}

#[cfg(test)]
mod tests;
