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
//! [`Admitted`], anything else is `403 ORG_NODE_NOT_ENFORCED`. Everything else passes untouched:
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

/// What the gate admitted: the tenant and the assignment of a non-root binding, and the scope of
/// the operation it matched (kn-dev spec p9/07 R33: only a `subtree-admin` operation opens
/// [`crate::node_admin`]'s collections).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admitted {
    tenant: Uuid,
    assignment: Uuid,
    scope: Scope,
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

/// The scope of the operation the gate admitted this task's non-root binding on: `None` at the
/// root, without a binding, or outside the gate.
pub(crate) fn admitted_scope() -> Option<Scope> {
    ADMITTED.try_with(|a| a.scope).ok()
}

/// Kn-dev spec p9/07 R31: a delegated (kn-mcp) request bound below the root is refused every
/// `subtree-admin` operation, reads included, until slice p9/06 decides delegated administration.
pub(crate) fn delegated_refused(scope: Scope, amr: Option<kn_service::assertion::Amr>) -> bool {
    scope == Scope::SubtreeAdmin && amr == Some(kn_service::assertion::Amr::Delegated)
}

/// `403 FORBIDDEN` with `meta.reason` `delegated` (R31).
pub(crate) fn delegated_error() -> core_api::ApiError {
    core_api::ApiError::new(
        axum::http::StatusCode::FORBIDDEN,
        "FORBIDDEN",
        "A delegated request does not administer below the root",
    )
    .with_meta(serde_json::Map::from_iter([(
        "reason".to_owned(),
        serde_json::json!("delegated"),
    )]))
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

/// The scope the table admits a non-root binding with on `method` `path`, if any.
pub(crate) fn admits(method: &axum::http::Method, path: &str) -> Option<Scope> {
    let (Ok(table), Some(method), Some((owner, rest))) = (table(), Method::parse(method.as_str()), question(path))
    else {
        return None;
    };
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    table
        .scope_of(&owner, Base::Root, method, &rest)
        .filter(|scope| scope.admits_non_root())
}

/// The layer (R14). Apply it last, so it is the outermost of the `/{slug}/…` routes.
pub async fn layer(State(gate): State<TreeGate>, request: Request, next: Next) -> Response {
    let tenant_route = request
        .extensions()
        .get::<MatchedPath>()
        .is_some_and(|matched| matched.as_str().starts_with("/{slug}/"));
    if !tenant_route {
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
    let admitted_scope = admits(request.method(), request.uri().path());
    let refused = match admitted_scope {
        None => Some(core_api::ApiError::org_node_not_enforced()),
        Some(scope) if delegated_refused(scope, assertion.amr) => Some(delegated_error()),
        Some(_) => None,
    };
    let (Some(scope), None) = (admitted_scope, &refused) else {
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
        let error = refused.unwrap_or_else(core_api::ApiError::org_node_not_enforced);
        return core_api::records::context(request_id, &head, &gate.settings).error(error);
    };
    let admitted = Admitted {
        tenant: assertion.tenant,
        assignment: binding.assignment,
        scope,
    };
    ADMITTED.scope(admitted, next.run(request)).await
}

/// Runs `f` as the gate runs an admitted request: inside the admission of `assertion`'s binding.
#[cfg(test)]
pub(crate) async fn within_admission<F: std::future::Future>(assertion: &Assertion, f: F) -> F::Output {
    within_scope(assertion, Scope::Reach, f).await
}

/// [`within_admission`] on an operation of `scope`.
#[cfg(test)]
pub(crate) async fn within_scope<F: std::future::Future>(assertion: &Assertion, scope: Scope, f: F) -> F::Output {
    let binding = assertion.binding.expect("a bound assertion");
    let admitted = Admitted {
        tenant: assertion.tenant,
        assignment: binding.assignment,
        scope,
    };
    ADMITTED.scope(admitted, f).await
}

#[cfg(test)]
mod tests;
