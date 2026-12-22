//! The record routes in the core router (spec p1/08 → Routing contract), the reserved
//! collection names (finding 22), and the answers of a path or method no route serves (R3).
//!
//! One route shape serves every collection: `/{slug}/api/{collection}` and
//! `/{slug}/api/{collection}/{id}`. A static segment wins over a parameter at the same
//! position, so `/api/me` never reaches the record handler. A static route whose first segment
//! is also a collection's name (`collections/_define`) leaves the collection's own paths to the
//! parameter routes: the router falls back to `{collection}` when the static branch has no
//! match (finding 23).

use std::collections::BTreeSet;

use axum::extract::FromRef;
use axum::http::{HeaderValue, Method, header};
use axum::response::Response;
use core_settings::api::RequestHead;
use kn_jsonapi::Policy;
use kn_service::{PayloadTooLarge, RequestId, Routes};
use kn_settings::Settings;

use crate::error::ApiError;
use crate::records::{self, Gate, RecordsState, context};

/// The segments of kn-routes' embedded kn-protocol API-prefix ownership contract.
pub fn contract_prefixes() -> BTreeSet<String> {
    kn_routes::ApiPrefixes::contract().0.keys().cloned().collect()
}

/// The reserved collection names (finding 22): the first segment of every static
/// `/{slug}/api/<segment>` route of the router, kn-protocol's contract prefixes, and the
/// module prefixes of the edge's route registry. A segment that is itself a collection's name
/// (`kernel`) serves that collection and reserves nothing.
pub fn reserved_names<'a>(
    route_paths: impl IntoIterator<Item = &'a str>,
    kernel: &BTreeSet<String>,
    module_prefixes: impl IntoIterator<Item = String>,
) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = route_paths
        .into_iter()
        .filter_map(|path| path.strip_prefix("/{slug}/api/"))
        .filter_map(|rest| rest.split('/').next())
        .filter(|segment| !segment.is_empty() && !segment.starts_with('{') && !kernel.contains(*segment))
        .map(str::to_owned)
        .collect();
    names.extend(contract_prefixes());
    names.extend(module_prefixes);
    names
}

/// The collections that take a reserved name: `(tenant, collection)` pairs, for `migrate`'s
/// report and `serve`'s readiness (finding 22).
pub fn collisions<T: Clone>(
    reserved: &BTreeSet<String>,
    collections: impl IntoIterator<Item = (T, String)>,
) -> Vec<(T, String)> {
    collections
        .into_iter()
        .filter(|(_, name)| reserved.contains(name))
        .collect()
}

/// `GET /api/{collection}`: the list grammar (spec p1/08) and `include` (spec p2/03).
pub const LIST: Policy = Policy::new()
    .include()
    .fields()
    .sort()
    .page()
    .cursor()
    .filter()
    .params(&["withTransitions", "runningBalance"]);
/// `GET /api/{collection}/{id}`: sparse fieldsets and `include` (spec p2/03).
pub const GET: Policy = Policy::new().include().fields().params(&["withTransitions"]);
/// `GET /api/{collection}/_aggregate` (spec p2/03): the list's filters and the aggregate's own
/// parameters; no `include`, `sort`, `page` or `fields`.
pub const AGGREGATE: Policy = Policy::new().filter().params(&core_query::aggregate::ALL_PARAMETERS);
/// `DELETE /api/{collection}/{id}`: a delete guard's confirmation (spec p2/40 A25).
pub const DELETE: Policy = Policy::new().params(&["confirmDestructive"]);
/// `GET /api/{collection}/{id}/_diff` (spec p2/40 A13).
pub const DIFF: Policy = Policy::new().params(&["fromVersion", "toVersion"]);
/// `GET /api/{collection}/{id}/_history` (spec p2/30 C13): pages.
pub const HISTORY: Policy = Policy::new().page();
/// `GET /api/{collection}/_history` (spec p2/30 C15): pages, and two filters it checks itself.
pub const COLLECTION_HISTORY: Policy = Policy::new().page().filter();
/// Every other record route: no parameter.
pub const NONE: Policy = Policy::NONE;

/// Adds the record routes for gate `G` to `routes`, each negotiated by its policy (spec p2/40). A static segment that is also a
/// collection's name needs nothing more: its record paths reach these routes (finding 23).
pub fn add<S, G>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    G: Gate,
    RecordsState<G>: FromRef<S>,
{
    routes
        .post_api("/{slug}/api/formula-checks", &NONE, records::formula_check::<G>)
        // Kn-dev spec p10/01 R14: the transition engine's one route.
        .post_api("/{slug}/api/record-transitions", &NONE, records::record_transition::<G>)
        .get_api(
            "/{slug}/api/record-transitions",
            &LIST,
            records::record_transitions_list::<G>,
        )
        // Kn-dev spec p10/20 R18: a calendar evaluation, a creation resource that is not stored.
        .post_api(
            "/{slug}/api/calendar-evaluations",
            &NONE,
            crate::calendars::evaluate::<G>,
        )
        // Kn-dev spec p10/05 R31: a dry run of a decision table, a creation resource that is not stored.
        .post_api(
            "/{slug}/api/decision-table-evaluations",
            &NONE,
            crate::decisions::evaluate::<G>,
        )
        // Kn-dev spec p10/02 R1: the Atomic Operations extension, on this route only.
        .post_api(
            crate::atomic::PATH,
            &crate::atomic::POLICY,
            crate::atomic::operations::<G>,
        )
        // Kn-dev spec p10/04 R10, R16: a ledger's postings and reversals.
        .post_api(
            crate::atomic::ledger::POSTINGS,
            &NONE,
            crate::atomic::ledger::postings::<G>,
        )
        .post_api(
            crate::atomic::ledger::REVERSALS,
            &NONE,
            crate::atomic::ledger::reversals::<G>,
        )
        .get_api("/{slug}/api/{collection}", &LIST, records::list::<G>)
        .post_api("/{slug}/api/{collection}", &NONE, records::create::<G>)
        .get_api(
            "/{slug}/api/{collection}/_aggregate",
            &AGGREGATE,
            records::aggregate::<G>,
        )
        // Kn-dev spec p8/26 R21: not `get_api`: the route answers CSV too, so it negotiates
        // `Accept` and checks its own parameters (`export`).
        .get(crate::export::EXPORT_PATH, crate::export::export::<G>)
        .get_api(
            "/{slug}/api/{collection}/_history",
            &COLLECTION_HISTORY,
            records::collection_history::<G>,
        )
        .get_api("/{slug}/api/{collection}/{id}", &GET, records::get::<G>)
        .patch_api("/{slug}/api/{collection}/{id}", &NONE, records::update::<G>)
        .delete_api("/{slug}/api/{collection}/{id}", &DELETE, records::delete::<G>)
        .get_api(
            "/{slug}/api/{collection}/{id}/_history",
            &HISTORY,
            records::history::<G>,
        )
        .get_api(
            "/{slug}/api/{collection}/{id}/_history/{version}",
            &NONE,
            records::version::<G>,
        )
        .get_api("/{slug}/api/{collection}/{id}/_diff", &DIFF, records::diff::<G>)
        .post_api("/{slug}/api/{collection}/{id}/_revert", &NONE, records::revert::<G>)
}

/// `404 NOT_FOUND` `No handler for <METHOD> <path>` (R3, C2): the process's fallback.
pub async fn not_found(settings: Settings, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, &settings);
    let error = ApiError::no_route(head.method.as_str(), &ctx.path);
    ctx.error(error)
}

/// `413 PAYLOAD_TOO_LARGE` `The request body is larger than <n> bytes` (spec p1/10 X13): the
/// process's answer to a body over core's limit (kn-service's body-limit layer), on every core
/// route.
pub async fn payload_too_large(
    settings: Settings,
    request_id: RequestId,
    head: RequestHead,
    too_large: PayloadTooLarge,
) -> Response {
    let ctx = context(request_id, &head, &settings);
    let mut response = ctx.error(ApiError::payload_too_large(too_large.max_bytes));
    response
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `405 METHOD_NOT_ALLOWED` (R3, C3): the routes' method fallback.
pub async fn method_not_allowed(settings: Settings, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, &settings);
    // A transient check has no retained resource or GET/list operation, per P2.16; any other
    // unsupported method is the 405 of every listed path (spec p2/40 C11).
    if ctx.path == "/api/formula-checks" && matches!(head.method, Method::GET | Method::HEAD) {
        let mut response = ctx.error(ApiError::no_route(head.method.as_str(), &ctx.path));
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    }
    ctx.error(ApiError::method_not_allowed(head.method.as_str()))
}

#[cfg(test)]
mod tests;
