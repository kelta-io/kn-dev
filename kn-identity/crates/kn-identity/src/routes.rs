//! kn-identity's public router (rule 7).
//!
//! Every public route is added in [`table`], through `kn_service::Routes`, so the snapshot below
//! lists the full table the public listener serves. Accept a deliberate change with
//! `cargo insta review`.
//!
//! The edge forwards every request under the issuer base here with the base's path stripped, so
//! each route is `/{slug}/…` (spec p1/09a → Topology 1). Each handler resolves the tenant from
//! the edge's `Kn-Assertion` and the slug first ([`crate::web::resolve`]). The public listener
//! serves no `/internal/**` route ([`crate::internal`]). The `OPTIONS` routes answer the CORS
//! preflights of the endpoints a browser calls from the app origin ([`crate::preflight`]).
//!
//! The two JSON:API routes ([`JSON_API_PATHS`], spec p2/40 D1) are added with `post_api` and a
//! kn-jsonapi [`Policy`], so negotiation (`406`, `415`, the query check's `400`) answers before
//! the handler resolves the tenant or reads the body (spec p2/40 D3).

use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use kn_jsonapi::{ErrorObject, Policy};
use kn_service::{RequestId, RouteEntry, Routes};

use crate::oidc::{authorize, logout, revocation, signin, token, userinfo};
use crate::password::{change, forced};
use crate::web::{AppState, api_error};
use crate::{claim, direct, oidc, preflight};

/// kn-identity's JSON:API routes (spec p2/40 D1): rule 2 of the agent guide covers them.
pub const JSON_API_PATHS: &[&str] = &[
    "/{slug}/auth/password/change",
    "/{slug}/claim-links",
    "/{slug}/user-invitations",
    "/{slug}/admin-password-resets",
    "/{slug}/user-delivery-work/{operationId}",
];

/// Neither JSON:API route takes a query parameter.
static NO_QUERY: Policy = Policy::NONE;
static WORK_QUERY: Policy = Policy::NONE.params(&["tenantId"]);

fn table(routes: Routes<AppState>) -> Routes<AppState> {
    routes
        .get("/{slug}/.well-known/openid-configuration", oidc::discovery)
        .get("/{slug}/.well-known/oauth-authorization-server", oidc::discovery)
        .get("/{slug}/oauth2/jwks", oidc::jwks)
        .get("/{slug}/oauth2/authorize", authorize::get)
        .post("/{slug}/oauth2/authorize", authorize::post)
        .get("/{slug}/login", signin::page)
        .post("/{slug}/login", signin::submit)
        .post("/{slug}/change-password", forced::submit)
        .post("/{slug}/oauth2/token", token::token)
        .options("/{slug}/oauth2/token", preflight::token)
        .post("/{slug}/oauth2/revoke", revocation::revoke)
        .options("/{slug}/oauth2/revoke", preflight::revoke)
        .get("/{slug}/connect/logout", logout::get)
        .post("/{slug}/connect/logout", logout::post)
        .post("/{slug}/connect/logout/confirm", logout::confirm)
        .get("/{slug}/userinfo", userinfo::userinfo)
        .post("/{slug}/userinfo", userinfo::userinfo)
        .options("/{slug}/userinfo", preflight::userinfo)
        .post("/{slug}/auth/direct-login", direct::direct_login)
        .post_api("/{slug}/auth/password/change", &NO_QUERY, change::change)
        .options("/{slug}/auth/password/change", preflight::password_change)
        .get("/{slug}/claim", claim::page)
        .post("/{slug}/claim", claim::redeem)
        .post_api("/{slug}/claim-links", &NO_QUERY, claim::mint_route)
        .options("/{slug}/claim-links", preflight::claim_links)
        .post_api("/{slug}/user-invitations", &NO_QUERY, crate::delivery::commands::invite)
        .options("/{slug}/user-invitations", preflight::user_invitations)
        .post_api(
            "/{slug}/admin-password-resets",
            &NO_QUERY,
            crate::delivery::commands::reset,
        )
        .options("/{slug}/admin-password-resets", preflight::admin_password_resets)
        .get_api(
            "/{slug}/user-delivery-work/{operationId}",
            &WORK_QUERY,
            crate::delivery::work::get,
        )
        .options(
            "/{slug}/user-delivery-work/{operationId}",
            preflight::user_delivery_work,
        )
        .method_not_allowed_fallback(method_not_allowed)
}

/// Whether `path` is one of `template`'s paths (`{…}` stands for one non-empty segment).
fn fits(template: &str, path: &str) -> bool {
    let template: Vec<&str> = template.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    template.len() == path.len()
        && template
            .iter()
            .zip(&path)
            .all(|(want, got)| (want.starts_with('{') && !got.is_empty()) || want == got)
}

/// The answer to a method none of a path's routes serves. On a JSON:API route it is a JSON:API
/// error (spec p2/40 C11, rule 2 of the agent guide), with the `Allow` header the router adds;
/// on any other route (OAuth, HTML) it stays axum's empty `405`.
async fn method_not_allowed(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
) -> Response {
    let path = uri.path();
    if !JSON_API_PATHS.iter().any(|template| fits(template, path)) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let shown = path
        .strip_prefix('/')
        .and_then(|rest| rest.split_once('/'))
        .and_then(|(slug, rest)| state.tenants.by_slug(slug).map(|_| format!("/{rest}")))
        .unwrap_or_else(|| path.to_owned());
    api_error(
        &request_id,
        &shown,
        ErrorObject::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "METHOD_NOT_ALLOWED",
            format!("Method {method} is not allowed on this path"),
        )
        .with_title("Method Not Allowed"),
    )
}

/// The public routes over `state`.
pub fn routes(state: AppState) -> Routes {
    table(Routes::new()).with_state(state)
}

/// The public route table.
pub fn route_table() -> Vec<RouteEntry> {
    table(Routes::new()).table().to_vec()
}

#[cfg(test)]
mod tests {
    use kn_service::{Process, Routes, check_api_routes_have_a_policy, check_no_wildcard_under_api};

    fn listener_table() -> Vec<kn_service::RouteEntry> {
        let mut table = Process::new(crate::BUILD).route_table();
        table.extend(super::route_table());
        table
    }

    #[test]
    fn route_table() {
        let lines: Vec<String> = listener_table().iter().map(ToString::to_string).collect();
        insta::assert_snapshot!(lines.join("\n"));
    }

    #[test]
    fn no_wildcard_under_api() {
        let allowed: &[&str] = &[];
        if let Err(offending) = check_no_wildcard_under_api(&listener_table(), allowed) {
            panic!("catch-all routes under /api shadow specific routes: {offending:?}");
        }
    }

    /// Spec p2/40: both JSON:API routes (and any `/api` route, of which there is none) carry a
    /// negotiation policy.
    #[test]
    fn api_routes_have_a_policy() {
        if let Err(offending) = check_api_routes_have_a_policy(&super::table(Routes::new()), super::JSON_API_PATHS) {
            panic!("JSON:API routes without a negotiation policy: {offending:?}");
        }
        let table = super::route_table();
        for path in super::JSON_API_PATHS {
            assert!(
                table.iter().any(|e| e.method
                    == (if *path == "/{slug}/user-delivery-work/{operationId}" {
                        "GET"
                    } else {
                        "POST"
                    })
                    && e.path == *path),
                "{path} is not a route"
            );
        }
    }

    /// Spec p1/09a → Internal calls: the public listener serves no `/internal/**` route.
    #[test]
    fn public_listener_serves_no_internal_route() {
        let internal: Vec<_> = super::route_table()
            .into_iter()
            .filter(|e| e.path.starts_with("/internal"))
            .collect();
        assert!(internal.is_empty(), "{internal:?}");
        assert!(
            super::route_table().iter().all(|e| e.path.starts_with("/{slug}/")),
            "every public route is under the tenant issuer"
        );
    }
}
