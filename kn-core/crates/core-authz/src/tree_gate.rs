//! Core's tree gate (kn-dev spec p9/04 R14, R15): a credential bound below the tenant's root
//! reaches only the operations the contract tags `reach`, `self` or `subtree-admin`
//! (`x-kn-tree`), before any handler, extractor or other layer of core's runs.
//!
//! The table is kn-protocol's `generated/tree-operations.json`, embedded through this crate's
//! link `tree-operations.json` (R10): the edge reads the same file at the same commit and asks
//! the same question ([`kn_routes::tree::TreeTable::scope_of`] with the concrete path, C5).
//!
//! [`layer`] is the outermost layer of core's `/{slug}/…` routes (`kn-core` `routes.rs`). For a
//! request whose verified assertion binds a node other than the tenant's root it asks the table;
//! an answer that admits a non-root binding runs the rest of the request inside a task-local
//! [`Admitted`], anything else is `403 ORG_NODE_NOT_ENFORCED`. A module route call of a module
//! with no entry at all (an out-of-tree module, kn-dev spec p9/06 R45) is admitted to its
//! handler, which decides by the matched route's own `tree` ([`module_route_admits`]). Everything else passes untouched:
//! no assertion, one that fails verification (the handler answers `401`), one without a binding
//! (a guest's), a root binding, and every route outside `/{slug}/…` (`/internal/**`, the module
//! JWKS).
//!
//! The second key (R15): [`crate::caller::Authenticator::tenant`] and `asserted_tenant`, the one
//! place core verifies an assertion, refuse a non-root binding unless [`admitted`] says this gate
//! let that binding's request in. A route mounted without the gate therefore refuses every
//! non-root caller. The mark is a task-local rather than a request extension (a deviation from
//! the spec's wording, recorded there): `RequestHead`, which the handlers pass on, carries no
//! extensions, and nothing outside this module can set a task-local it does not name.

use std::sync::{Arc, LazyLock};

use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use kn_routes::tree::{Scope, TreeTable};
use kn_routes::{Base, Method};
use kn_service::RequestId;
use kn_service::assertion::{Assertion, Verifier};
use uuid::Uuid;

use crate::caller::Authenticator;

/// The embedded table, parsed once; [`table`] is asked when the router is built.
static TREE: LazyLock<Result<TreeTable, String>> =
    LazyLock::new(|| TreeTable::parse(include_str!("../tree-operations.json")).map_err(|e| e.to_string()));

/// The parsed table, or why it does not load. Core's router is not built without it.
pub fn table() -> Result<&'static TreeTable, String> {
    TREE.as_ref().map_err(Clone::clone)
}

/// What the gate admitted: the tenant and the assignment of a non-root binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admitted {
    tenant: Uuid,
    assignment: Uuid,
}

tokio::task_local! {
    static ADMITTED: Admitted;
}

/// Whether this task runs inside the gate's admission of `assertion`'s binding in `tenant`.
pub(crate) fn admitted(tenant: Uuid, assertion: &Assertion) -> bool {
    let Some(binding) = assertion.binding else {
        return true;
    };
    binding.is_root(tenant)
        || ADMITTED
            .try_with(|a| a.tenant == tenant && a.assignment == binding.assignment)
            .unwrap_or(false)
}

/// The gate's state: the verifier core's handlers use, and the settings its error answer reads.
#[derive(Clone)]
pub struct TreeGate {
    verifier: Arc<Verifier>,
    settings: kn_settings::Settings,
}

impl TreeGate {
    /// A gate verifying with `auth`'s verifier.
    pub fn new(auth: &Authenticator, settings: kn_settings::Settings) -> Self {
        Self {
            verifier: auth.verifier(),
            settings,
        }
    }
}

/// The owner and the segments after the slug a request on `path` is asked with: `module:<id>`
/// under `/{slug}/modules/<id>/…` (core's catch-all forwards there, R14), else `core`. Each
/// segment is percent-decoded, as the handlers' `Path` extractors see it, so an encoded `_` is
/// still a sub-resource. `None` for a path without a slug.
pub(crate) fn question(path: &str) -> Option<(String, Vec<String>)> {
    let mut segments = path.strip_prefix('/')?.split('/');
    let slug = segments.next()?;
    if slug.is_empty() {
        return None;
    }
    let rest: Vec<String> = segments
        .map(|s| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned())
        .collect();
    let owner = match rest.as_slice() {
        [modules, id, ..] if modules == "modules" && !id.is_empty() => format!("module:{id}"),
        _ => "core".to_owned(),
    };
    Some((owner, rest))
}

/// What the table answers for a non-root binding on a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// An entry admits it.
    Admitted,
    /// A module route of an owner with no entry at all (an out-of-tree module, kn-dev spec p9/06
    /// R45): the module-route handler decides by the matched route's own `tree`
    /// ([`module_route_admits`]), the one read that knows the route.
    Deferred,
    /// Refused.
    Refused,
}

/// The core route of module route calls, where [`Verdict::Deferred`] may apply.
const MODULE_ROUTES_PATH: &str = "/{slug}/modules/{*rest}";

/// What the table answers for a non-root binding on `method` `path`, matched to `matched`.
pub(crate) fn verdict(method: &axum::http::Method, path: &str, matched: &str) -> Verdict {
    let (Ok(table), Some(method), Some((owner, rest))) = (table(), Method::parse(method.as_str()), question(path))
    else {
        return Verdict::Refused;
    };
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    if table
        .scope_of(&owner, Base::Root, method, &rest)
        .is_some_and(Scope::admits_non_root)
    {
        return Verdict::Admitted;
    }
    if matched == MODULE_ROUTES_PATH
        && owner.starts_with(kn_routes::tree::MODULE_OWNER_PREFIX)
        && !table.has_owner(&owner)
    {
        return Verdict::Deferred;
    }
    Verdict::Refused
}

/// Whether the table admits a non-root binding on `method` `path`.
#[cfg(test)]
pub(crate) fn admits(method: &axum::http::Method, path: &str) -> bool {
    verdict(method, path, "") == Verdict::Admitted
}

/// Kn-dev spec p9/06 R45: whether a binding below the root may call the module route `route_tree`
/// declares, matched for `method` `path` (the request's path, `/{slug}/modules/<id>/…`). The
/// table's entry decides an in-tree module; an out-of-tree one passes only on a `self` route
/// ([`TreeTable::route_scope`]). Core's module-route handler asks it once the route is known;
/// a root binding never needs it.
pub fn module_route_admits(method: &axum::http::Method, path: &str, route_tree: Option<Scope>) -> bool {
    let (Ok(table), Some(method), Some((owner, rest))) = (table(), Method::parse(method.as_str()), question(path))
    else {
        return false;
    };
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    table
        .route_scope(&owner, Base::Root, method, &rest, route_tree)
        .is_some_and(Scope::admits_non_root)
}

/// The layer (R14). Apply it last, so it is the outermost of the `/{slug}/…` routes.
pub async fn layer(State(gate): State<TreeGate>, request: Request, next: Next) -> Response {
    let matched = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_default();
    if !matched.starts_with("/{slug}/") {
        return next.run(request).await;
    }
    let Ok(assertion) = gate.verifier.verify(request.headers(), request.method(), request.uri()) else {
        return next.run(request).await;
    };
    let Some(binding) = assertion.binding else {
        return next.run(request).await;
    };
    if binding.is_root(assertion.tenant) {
        return next.run(request).await;
    }
    if verdict(request.method(), request.uri().path(), &matched) == Verdict::Refused {
        let head = core_settings::api::RequestHead {
            method: request.method().clone(),
            uri: request.uri().clone(),
            headers: request.headers().clone(),
        };
        let request_id = request
            .extensions()
            .get::<RequestId>()
            .cloned()
            .unwrap_or_else(RequestId::generate);
        return core_api::records::context(request_id, &head, &gate.settings)
            .error(core_api::ApiError::org_node_not_enforced());
    }
    let admitted = Admitted {
        tenant: assertion.tenant,
        assignment: binding.assignment,
    };
    ADMITTED.scope(admitted, next.run(request)).await
}

/// Runs `f` as the gate runs an admitted request: inside the admission of `assertion`'s binding.
#[cfg(test)]
pub(crate) async fn within_admission<F: std::future::Future>(assertion: &Assertion, f: F) -> F::Output {
    let binding = assertion.binding.expect("a bound assertion");
    let admitted = Admitted {
        tenant: assertion.tenant,
        assignment: binding.assignment,
    };
    ADMITTED.scope(admitted, f).await
}

#[cfg(test)]
mod tests;
