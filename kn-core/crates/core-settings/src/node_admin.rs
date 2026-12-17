//! A node admin's settings (kn-dev spec p9/07 R28–R30; spec p9/08 R6). A caller bound below the
//! tenant's root reaches `/api/admin/setting-values` and `/api/setting-choices` only through the
//! tree gate's `subtree-admin` admission; this module then holds it to:
//!
//! - **What.** `org-node` values of keys whose definitions are `nodeAdminEditable`, read from
//!   `setting_definition` at each request ([`NodeAdmin::of`]). Any other scope or key is
//!   `403 FORBIDDEN` with `meta.reason: "nodeAdmin"`; the definition's write permission is check
//!   4's, on the bound profile.
//! - **Where.** A node in its reach, the binding node included (the one exception to R3: a brand
//!   grants no access): any other node, the root and the binding node's ancestors included, is
//!   `400 orgNodeNotInReach`. The reach is read from `org_node_closure` at each request.
//! - **Which value.** For a key with `nodeAdminChoices`, one of the names the effective value of
//!   that list setting holds at the node (`400 notAChoice`); `null` is always allowed.
//! - **Reads.** It lists and reads only the values it may write; every other value is `404`.
//!
//! A root binding never reaches here: it keeps the settings API's rules unchanged.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use kn_jsonapi::{Document, ErrorObject, INVALID_QUERY, QueryParams, Resource, Source};
use kn_service::Routes;
use kn_settings::{Definition, Scope};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api::{self, ApiState, Call, Errors, RequestHead};
use crate::authz::{self, Level};
use crate::service::StoredValue;

/// The resource type of `GET /api/setting-choices` (R30).
pub const SETTING_CHOICES: &str = "setting-choices";

/// The field code of a value that is not one of the node's choices (R29).
pub const NOT_A_CHOICE: &str = "notAChoice";

/// The field code of a node outside the caller's reach (R29, R30; 03 R24).
pub const NOT_IN_REACH: &str = "orgNodeNotInReach";

/// `meta.reason` of a node admin's refused key or scope (R29).
pub const REASON: &str = "nodeAdmin";

/// Where a write names its node.
const NODE_POINTER: &str = "/data/relationships/orgNodeId";

/// The facts a node admin's settings request is judged on, read once per request.
pub(crate) struct NodeAdmin {
    /// The marked keys, each with the list setting of its choices.
    keys: BTreeMap<String, Option<String>>,
    /// The binding node and every node below it.
    reach: BTreeSet<Uuid>,
}

impl NodeAdmin {
    /// The node admin `call` is, or `None` for a root binding.
    pub(crate) async fn of(state: &ApiState, call: &Call) -> Result<Option<Self>, Errors> {
        let Some(binding) = call.principal.org_node else {
            return Ok(None);
        };
        let failed = |failure| call.fail_all(api::errors_of(failure));
        let keys = state.service.node_admin_keys().await.map_err(failed)?;
        let reach = state
            .service
            .subtree(&call.principal.tenant, binding)
            .await
            .map_err(|failure| call.fail_all(api::errors_of(failure)))?;
        Ok(Some(Self { keys, reach }))
    }

    /// Whether the node admin may read `value`: an `org-node` value of a marked key at a node in
    /// its reach (R29).
    pub(crate) fn sees(&self, value: &StoredValue) -> bool {
        value.scope == Scope::OrgNode
            && self.keys.contains_key(&value.key)
            && value.org_node.is_some_and(|node| self.reach.contains(&node))
    }

    /// Whether `node` is in the reach, the binding node included.
    pub(crate) fn reaches(&self, node: Uuid) -> bool {
        self.reach.contains(&node)
    }

    /// The list setting of `key`'s choices, when `key` is marked and names one.
    fn choices_of(&self, key: &str) -> Option<&str> {
        self.keys.get(key).and_then(Option::as_deref)
    }
}

/// `403 FORBIDDEN`, `meta.reason: "nodeAdmin"` (R29).
pub(crate) fn refused() -> ErrorObject {
    api::forbidden().with_meta("reason", json!(REASON))
}

/// `400 orgNodeNotInReach` at the write's node (R29).
fn not_in_reach(node: Uuid) -> ErrorObject {
    api::error(
        StatusCode::BAD_REQUEST,
        NOT_IN_REACH,
        format!("{node} names no org node of your reach"),
    )
    .with_title("Validation Error")
    .with_source(Source::Pointer(NODE_POINTER.into()))
}

/// R29 for a node admin's write of `key` at `scope` and `node`, after write checks 2 to 4:
/// marked key and `org-node` scope (`403`), node in reach (`400 orgNodeNotInReach`), and a
/// non-null `value` among the node's choices (`400 notAChoice`). A delete sends no value.
pub(crate) async fn check_write(
    state: &ApiState,
    call: &Call,
    admin: &NodeAdmin,
    key: &str,
    scope: Scope,
    node: Option<Uuid>,
    value: Option<&Value>,
) -> Result<(), Errors> {
    if scope != Scope::OrgNode || !admin.keys.contains_key(key) {
        return Err(call.fail(refused()));
    }
    let Some(node) = node else {
        return Err(call.fail(api::invalid_payload("An org-node value names its node", NODE_POINTER)));
    };
    if !admin.reaches(node) {
        return Err(call.fail(not_in_reach(node)));
    }
    let (Some(choices), Some(value)) = (admin.choices_of(key), value) else {
        return Ok(());
    };
    if value.is_null() {
        return Ok(());
    }
    let offered = choices_at(state, call, choices, node).await?;
    if value.as_str().is_some_and(|name| offered.iter().any(|c| c == name)) {
        return Ok(());
    }
    Err(call.fail(
        api::error(
            StatusCode::BAD_REQUEST,
            NOT_A_CHOICE,
            format!("'{key}' at this node takes one of the choices placed there ({choices})"),
        )
        .with_title("Validation Error")
        .with_source(Source::Pointer("/data/attributes/value".into()))
        .with_meta("setting", json!(key)),
    ))
}

/// The effective value of the list setting `choices` at `node` (spec p9/08's inheritance through
/// the node's path, nearest first), read now; a node that is gone has none.
async fn choices_at(state: &ApiState, call: &Call, choices: &str, node: Uuid) -> Result<Vec<String>, Errors> {
    let path = state
        .service
        .node_path(&call.principal.tenant, node)
        .await
        .map_err(|failure| call.fail_all(api::errors_of(failure)))?;
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    let view = api::tenant_view(state, call).await?.with_nodes(path);
    Ok(view.get::<Vec<String>>(choices).unwrap_or_default())
}

/// The route `GET /{slug}/api/setting-choices` (R30).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ApiState: FromRef<S>,
{
    routes.get_api("/{slug}/api/setting-choices", &api::LIST, list_choices)
}

/// A query parameter that is missing or names nothing a node admin picks from.
fn bad_parameter(parameter: &str, detail: impl Into<String>) -> ErrorObject {
    api::error(StatusCode::BAD_REQUEST, INVALID_QUERY, detail).with_source(Source::Parameter(parameter.to_owned()))
}

/// The collection a key's value names by key (`x-kn-ref.type`), if any.
fn referenced(definition: &Definition) -> Option<&str> {
    definition.schema.get("x-kn-ref")?.get("type")?.as_str()
}

/// R30: the choices of a marked key at a node, as `{name, displayName}`, sorted by name.
async fn list_choices(
    State(state): State<ApiState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, Errors> {
    let call = api::admin(&state, &head, &slug).await?;
    let filters = api::filters(&call, &query, &[("key", ""), ("orgNode", "")])?;
    let named = |field: &str| filters.iter().find(|(f, _, _)| *f == field).map(|(_, _, v)| *v);
    let key = named("key").ok_or_else(|| call.fail(bad_parameter("filter[key]", "filter[key] is required")))?;
    let node =
        named("orgNode").ok_or_else(|| call.fail(bad_parameter("filter[orgNode]", "filter[orgNode] is required")))?;
    let node = api::stored_id(&state, "org-nodes", node).ok_or_else(|| {
        call.fail(bad_parameter(
            "filter[orgNode]",
            "filter[orgNode] must be an org node id",
        ))
    })?;
    let admin = NodeAdmin::of(&state, &call).await?;
    let marks = match &admin {
        Some(admin) => admin.keys.clone(),
        None => state
            .service
            .node_admin_keys()
            .await
            .map_err(|failure| call.fail_all(api::errors_of(failure)))?,
    };
    let view = state.service.settings().platform();
    let definition = view.definition(key).filter(|d| authz::admin_sees(&call.principal, d));
    let (Some(definition), Some(Some(choices))) = (definition, marks.get(key)) else {
        return Err(call.fail(bad_parameter(
            "filter[key]",
            format!("'{key}' is no setting a node admin picks from a list"),
        )));
    };
    if !authz::may_write(&call.principal, definition, Level::OrgNode) {
        return Err(call.fail(api::forbidden()));
    }
    let tenant = &call.principal.tenant;
    let in_reach = match &admin {
        Some(admin) => admin.reaches(node),
        None => {
            node != tenant.id().as_uuid()
                && state
                    .service
                    .node_path(tenant, node)
                    .await
                    .map_err(|failure| call.fail_all(api::errors_of(failure)))?
                    .is_some()
        }
    };
    if !in_reach {
        return Err(call.fail(
            api::error(
                StatusCode::BAD_REQUEST,
                NOT_IN_REACH,
                format!("{node} names no org node of your reach"),
            )
            .with_source(Source::Parameter("filter[orgNode]".into())),
        ));
    }
    let mut names = choices_at(&state, &call, choices, node).await?;
    names.sort();
    names.dedup();
    let displayed = match referenced(definition) {
        Some(collection) => Some(
            state
                .service
                .display_names(tenant, collection, &names)
                .await
                .map_err(|failure| call.fail_all(api::errors_of(failure)))?,
        ),
        None => None,
    };
    let items = names
        .iter()
        .filter_map(|name| match &displayed {
            Some(found) => found.get(name).map(|display| (name, display.as_str())),
            None => Some((name, name.as_str())),
        })
        .map(|(name, display)| {
            call.rendered(
                Resource::new(SETTING_CHOICES, name.as_str())
                    .attribute("name", json!(name))
                    .attribute("displayName", json!(display))
                    .build(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let link = call.links().path(&[SETTING_CHOICES]);
    call.document(
        StatusCode::OK,
        Document::collection(items).links(api::self_link(&link, &query)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(key: &str, scope: Scope, node: Option<Uuid>) -> StoredValue {
        StoredValue {
            id: Uuid::now_v7(),
            key: key.to_owned(),
            scope,
            tier: None,
            profile: None,
            org_node: node,
            value: Value::Null,
            created_at: None,
            updated_at: None,
        }
    }

    /// R29: a node admin reads only org-node values of marked keys at nodes in its reach.
    #[test]
    fn a_node_admin_sees_marked_values_in_reach() {
        let (a, a1, b) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let admin = NodeAdmin {
            keys: BTreeMap::from([("ui.brand.name".to_owned(), None)]),
            reach: BTreeSet::from([a, a1]),
        };
        assert!(admin.sees(&value("ui.brand.name", Scope::OrgNode, Some(a))));
        assert!(admin.sees(&value("ui.brand.name", Scope::OrgNode, Some(a1))));
        assert!(
            !admin.sees(&value("ui.brand.name", Scope::OrgNode, Some(b))),
            "out of reach"
        );
        assert!(
            !admin.sees(&value("ui.brand.name", Scope::Tenant, None)),
            "another scope"
        );
        assert!(
            !admin.sees(&value("notify.from.name", Scope::OrgNode, Some(a1))),
            "unmarked"
        );
    }
}
