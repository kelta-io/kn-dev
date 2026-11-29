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
use crate::{claim, connected_apps, direct, federation, oidc, preflight};

/// kn-identity's JSON:API routes (spec p2/40 D1): rule 2 of the agent guide covers them.
pub const JSON_API_PATHS: &[&str] = &[
    "/{slug}/auth/password/change",
    "/{slug}/claim-links",
    "/{slug}/user-invitations",
    "/{slug}/admin-password-resets",
    "/{slug}/account-unlocks",
    "/{slug}/email-verifications",
    "/{slug}/user-delivery-work/{operationId}",
    "/{slug}/connected-app-secrets",
    "/{slug}/connected-app-secrets/{id}",
    "/{slug}/connected-app-grants",
    "/{slug}/connected-app-grants/{id}",
    "/{slug}/federated-identities",
    "/{slug}/federated-identities/{id}",
    "/{slug}/mfa-factors",
    "/{slug}/mfa-factors/{id}",
    "/{slug}/app-consents",
    "/{slug}/app-consents/{id}",
    "/{slug}/device-sessions",
    "/{slug}/device-sessions/{id}",
    "/{slug}/user-sign-outs",
    "/{slug}/device-approvals",
    "/{slug}/sign-in-links",
    "/{slug}/portal-signups",
    "/{slug}/bot-challenges",
];

/// How a public route learns who calls it (kn-dev spec p5/01 C12). Every route is listed in
/// [`CREDENTIALS`], so a new route cannot be added without saying which; the test
/// `no_bearer_route_admits_delegated` refuses a `delegated` (and a `service`) caller on every
/// [`Credential::Bearer`] and [`Credential::OidcAssertion`] route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credential {
    /// No bearer token and no signed-in caller: discovery, the sign-in and claim pages, the OAuth
    /// endpoints that authenticate a client, a code, a refresh token or a session cookie, the CORS
    /// preflights. Their own checks are their slices'.
    NoBearer,
    /// A bearer access token, through [`crate::oidc::userinfo::verify_bearer`] alone, which
    /// admits `auth_method` `internal` only.
    Bearer,
    /// The edge's `Kn-Assertion` for a signed-in caller, which these routes admit with `amr`
    /// `oidc` only.
    OidcAssertion,
    /// The edge's `Kn-Assertion` for a signed-in caller or a PAT (`amr` `oidc` or `pat`, kn-dev
    /// spec p5/06 C14); never `service`, `delegated` or `app`.
    UserAssertion,
}

/// Every public route and the credential it takes (kn-dev spec p5/01 C12).
pub const CREDENTIALS: &[(&str, &str, Credential)] = &[
    ("GET", "/{slug}/.well-known/openid-configuration", Credential::NoBearer),
    (
        "GET",
        "/{slug}/.well-known/oauth-authorization-server",
        Credential::NoBearer,
    ),
    ("GET", "/{slug}/oauth2/jwks", Credential::NoBearer),
    ("GET", "/{slug}/oauth2/authorize", Credential::NoBearer),
    ("POST", "/{slug}/oauth2/authorize", Credential::NoBearer),
    ("GET", "/{slug}/login", Credential::NoBearer),
    ("POST", "/{slug}/login", Credential::NoBearer),
    ("POST", "/{slug}/change-password", Credential::NoBearer),
    ("POST", "/{slug}/oauth2/token", Credential::NoBearer),
    ("OPTIONS", "/{slug}/oauth2/token", Credential::NoBearer),
    ("POST", "/{slug}/oauth2/revoke", Credential::NoBearer),
    ("OPTIONS", "/{slug}/oauth2/revoke", Credential::NoBearer),
    ("GET", "/{slug}/connect/logout", Credential::NoBearer),
    ("POST", "/{slug}/connect/logout", Credential::NoBearer),
    ("POST", "/{slug}/connect/logout/confirm", Credential::NoBearer),
    ("GET", "/{slug}/userinfo", Credential::Bearer),
    ("POST", "/{slug}/userinfo", Credential::Bearer),
    ("OPTIONS", "/{slug}/userinfo", Credential::NoBearer),
    ("POST", "/{slug}/auth/direct-login", Credential::NoBearer),
    ("POST", "/{slug}/auth/password/change", Credential::Bearer),
    ("OPTIONS", "/{slug}/auth/password/change", Credential::NoBearer),
    ("GET", "/{slug}/claim", Credential::NoBearer),
    ("POST", "/{slug}/claim", Credential::NoBearer),
    ("POST", "/{slug}/magic-link", Credential::NoBearer),
    ("GET", "/{slug}/magic-link/continue", Credential::NoBearer),
    ("POST", "/{slug}/magic-link/redeem", Credential::NoBearer),
    ("POST", "/{slug}/sign-in-links", Credential::NoBearer),
    ("OPTIONS", "/{slug}/sign-in-links", Credential::NoBearer),
    ("POST", "/{slug}/portal-signups", Credential::NoBearer),
    ("OPTIONS", "/{slug}/portal-signups", Credential::NoBearer),
    ("POST", "/{slug}/bot-challenges", Credential::NoBearer),
    ("OPTIONS", "/{slug}/bot-challenges", Credential::NoBearer),
    ("POST", "/{slug}/claim-links", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/claim-links", Credential::NoBearer),
    ("POST", "/{slug}/user-invitations", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/user-invitations", Credential::NoBearer),
    ("POST", "/{slug}/admin-password-resets", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/admin-password-resets", Credential::NoBearer),
    ("POST", "/{slug}/account-unlocks", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/account-unlocks", Credential::NoBearer),
    ("POST", "/{slug}/email-verifications", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/email-verifications", Credential::NoBearer),
    ("GET", "/{slug}/forgot-password", Credential::NoBearer),
    ("POST", "/{slug}/forgot-password", Credential::NoBearer),
    ("GET", "/{slug}/verify-email", Credential::NoBearer),
    ("POST", "/{slug}/verify-email", Credential::NoBearer),
    (
        "GET",
        "/{slug}/user-delivery-work/{operationId}",
        Credential::OidcAssertion,
    ),
    (
        "OPTIONS",
        "/{slug}/user-delivery-work/{operationId}",
        Credential::NoBearer,
    ),
    ("POST", "/{slug}/connected-app-secrets", Credential::OidcAssertion),
    ("GET", "/{slug}/connected-app-secrets", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/connected-app-secrets", Credential::NoBearer),
    ("GET", "/{slug}/connected-app-secrets/{id}", Credential::OidcAssertion),
    (
        "DELETE",
        "/{slug}/connected-app-secrets/{id}",
        Credential::OidcAssertion,
    ),
    ("OPTIONS", "/{slug}/connected-app-secrets/{id}", Credential::NoBearer),
    ("GET", "/{slug}/connected-app-grants", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/connected-app-grants", Credential::NoBearer),
    ("GET", "/{slug}/connected-app-grants/{id}", Credential::OidcAssertion),
    ("DELETE", "/{slug}/connected-app-grants/{id}", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/connected-app-grants/{id}", Credential::NoBearer),
    ("POST", "/{slug}/federation/start", Credential::NoBearer),
    ("GET", "/{slug}/federation/callback/{provider}", Credential::NoBearer),
    ("POST", "/{slug}/federation/confirm", Credential::NoBearer),
    ("GET", "/{slug}/federated-identities", Credential::UserAssertion),
    ("OPTIONS", "/{slug}/federated-identities", Credential::NoBearer),
    ("DELETE", "/{slug}/federated-identities/{id}", Credential::UserAssertion),
    ("OPTIONS", "/{slug}/federated-identities/{id}", Credential::NoBearer),
    ("POST", "/{slug}/mfa/challenge", Credential::NoBearer),
    ("POST", "/{slug}/mfa/recovery", Credential::NoBearer),
    ("POST", "/{slug}/mfa/enrol", Credential::NoBearer),
    ("POST", "/{slug}/mfa/continue", Credential::NoBearer),
    ("POST", "/{slug}/mfa/cancel", Credential::NoBearer),
    ("GET", "/{slug}/mfa-factors", Credential::UserAssertion),
    ("OPTIONS", "/{slug}/mfa-factors", Credential::NoBearer),
    ("DELETE", "/{slug}/mfa-factors/{id}", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/mfa-factors/{id}", Credential::NoBearer),
    ("GET", "/{slug}/consent", Credential::NoBearer),
    ("POST", "/{slug}/consent", Credential::NoBearer),
    ("GET", "/{slug}/app-consents", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/app-consents", Credential::NoBearer),
    ("GET", "/{slug}/app-consents/{id}", Credential::OidcAssertion),
    ("DELETE", "/{slug}/app-consents/{id}", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/app-consents/{id}", Credential::NoBearer),
    ("POST", "/{slug}/oauth2/device_authorization", Credential::NoBearer),
    ("GET", "/{slug}/device-sessions", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/device-sessions", Credential::NoBearer),
    ("GET", "/{slug}/device-sessions/{id}", Credential::OidcAssertion),
    ("DELETE", "/{slug}/device-sessions/{id}", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/device-sessions/{id}", Credential::NoBearer),
    ("POST", "/{slug}/user-sign-outs", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/user-sign-outs", Credential::NoBearer),
    ("POST", "/{slug}/device-approvals", Credential::OidcAssertion),
    ("OPTIONS", "/{slug}/device-approvals", Credential::NoBearer),
];

/// The JSON:API routes that take no query parameter.
static NO_QUERY: Policy = Policy::NONE;
static WORK_QUERY: Policy = Policy::NONE.params(&["tenantId"]);
/// The secrets list: `filter[connectedApp]` (kn-dev spec p5/08 C7).
static SECRETS_QUERY: Policy = Policy::NONE.filter();
/// The grants list: `filter[connectedApp]`, `filter[active]`, `sort=-createdAt`, `page[after]`,
/// `page[size]` (kn-dev spec p5/08 C20).
static GRANTS_QUERY: Policy = Policy::NONE.filter().sort().cursor();
/// The federated identities list: `filter[user]` (kn-dev spec p5/06 C14).
static IDENTITIES_QUERY: Policy = Policy::NONE.filter();
/// The consents list: `sort=-updatedAt`, `page[after]`, `page[size]`, `fields[app-consents]`
/// (kn-dev spec p5/09 C11); `include` is refused.
static CONSENTS_QUERY: Policy = Policy::NONE.fields().sort().cursor();
/// One consent: `fields[app-consents]` (kn-dev spec p5/09 C11).
static CONSENT_QUERY: Policy = Policy::NONE.fields();
/// The device sessions list: `filter[user]`, `sort=-lastUsedAt`, `page[after]`, `page[size]`,
/// `fields[device-sessions]` (kn-dev spec p8/03 R21).
static DEVICE_SESSIONS_QUERY: Policy = Policy::NONE.filter().fields().sort().cursor();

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
        .post("/{slug}/magic-link", crate::magic_link::request)
        .get("/{slug}/magic-link/continue", crate::magic_link::landing)
        .post("/{slug}/magic-link/redeem", crate::magic_link::redeem)
        .post_api("/{slug}/sign-in-links", &NO_QUERY, crate::headless::sign_in_links)
        .options("/{slug}/sign-in-links", preflight::sign_in_links)
        .post_api(
            "/{slug}/portal-signups",
            &NO_QUERY,
            crate::headless::signup::portal_signups,
        )
        .options("/{slug}/portal-signups", preflight::portal_signups)
        .post_api("/{slug}/bot-challenges", &NO_QUERY, crate::bot_challenge::issue_route)
        .options("/{slug}/bot-challenges", preflight::bot_challenges)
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
        .post_api("/{slug}/account-unlocks", &NO_QUERY, crate::unlock::unlock)
        .options("/{slug}/account-unlocks", preflight::account_unlocks)
        .post_api(
            "/{slug}/email-verifications",
            &NO_QUERY,
            crate::delivery::commands::verify,
        )
        .options("/{slug}/email-verifications", preflight::email_verifications)
        .get("/{slug}/forgot-password", crate::recovery::forgot_page)
        .post("/{slug}/forgot-password", crate::recovery::forgot_submit)
        .get("/{slug}/verify-email", crate::recovery::verify_page)
        .post("/{slug}/verify-email", crate::recovery::verify_submit)
        .get_api(
            "/{slug}/user-delivery-work/{operationId}",
            &WORK_QUERY,
            crate::delivery::work::get,
        )
        .options(
            "/{slug}/user-delivery-work/{operationId}",
            preflight::user_delivery_work,
        )
        .post_api(
            "/{slug}/connected-app-secrets",
            &NO_QUERY,
            connected_apps::routes::create_secret,
        )
        .get_api(
            "/{slug}/connected-app-secrets",
            &SECRETS_QUERY,
            connected_apps::routes::list_secrets,
        )
        .options("/{slug}/connected-app-secrets", preflight::connected_app_secrets)
        .get_api(
            "/{slug}/connected-app-secrets/{id}",
            &NO_QUERY,
            connected_apps::routes::get_secret,
        )
        .delete_api(
            "/{slug}/connected-app-secrets/{id}",
            &NO_QUERY,
            connected_apps::routes::delete_secret,
        )
        .options("/{slug}/connected-app-secrets/{id}", preflight::connected_app_item)
        .get_api(
            "/{slug}/connected-app-grants",
            &GRANTS_QUERY,
            connected_apps::routes::list_grants,
        )
        .options("/{slug}/connected-app-grants", preflight::connected_app_grants)
        .get_api(
            "/{slug}/connected-app-grants/{id}",
            &NO_QUERY,
            connected_apps::routes::get_grant,
        )
        .delete_api(
            "/{slug}/connected-app-grants/{id}",
            &NO_QUERY,
            connected_apps::routes::delete_grant,
        )
        .options("/{slug}/connected-app-grants/{id}", preflight::connected_app_item)
        .post("/{slug}/federation/start", federation::flow::start)
        .get("/{slug}/federation/callback/{provider}", federation::flow::callback)
        .post("/{slug}/federation/confirm", federation::flow::confirm)
        .get_api("/{slug}/federated-identities", &IDENTITIES_QUERY, federation::api::list)
        .options("/{slug}/federated-identities", preflight::federated_identities)
        .delete_api("/{slug}/federated-identities/{id}", &NO_QUERY, federation::api::delete)
        .options("/{slug}/federated-identities/{id}", preflight::federated_identity_item)
        .post("/{slug}/mfa/challenge", crate::mfa::flow::challenge)
        .post("/{slug}/mfa/recovery", crate::mfa::flow::recovery_post)
        .post("/{slug}/mfa/enrol", crate::mfa::flow::enrol)
        .post("/{slug}/mfa/continue", crate::mfa::flow::continue_post)
        .post("/{slug}/mfa/cancel", crate::mfa::flow::cancel)
        .get_api("/{slug}/mfa-factors", &IDENTITIES_QUERY, crate::mfa::api::list)
        .options("/{slug}/mfa-factors", preflight::mfa_factors)
        .delete_api("/{slug}/mfa-factors/{id}", &NO_QUERY, crate::mfa::api::delete)
        .options("/{slug}/mfa-factors/{id}", preflight::federated_identity_item)
        .get("/{slug}/consent", crate::consent::page)
        .post("/{slug}/consent", crate::consent::decide_post)
        .get_api("/{slug}/app-consents", &CONSENTS_QUERY, crate::consent::api::list)
        .options("/{slug}/app-consents", preflight::app_consents)
        .get_api("/{slug}/app-consents/{id}", &CONSENT_QUERY, crate::consent::api::get)
        .delete_api("/{slug}/app-consents/{id}", &NO_QUERY, crate::consent::api::delete)
        .options("/{slug}/app-consents/{id}", preflight::connected_app_item)
        // kn-dev spec p8/03.
        .post("/{slug}/oauth2/device_authorization", oidc::device::authorization)
        .get_api(
            "/{slug}/device-sessions",
            &DEVICE_SESSIONS_QUERY,
            crate::device_sessions::list,
        )
        .options("/{slug}/device-sessions", preflight::device_sessions)
        .get_api(
            "/{slug}/device-sessions/{id}",
            &CONSENT_QUERY,
            crate::device_sessions::get,
        )
        .delete_api(
            "/{slug}/device-sessions/{id}",
            &NO_QUERY,
            crate::device_sessions::delete,
        )
        .options("/{slug}/device-sessions/{id}", preflight::connected_app_item)
        .post_api(
            "/{slug}/user-sign-outs",
            &NO_QUERY,
            crate::device_sessions::sign_out_everywhere,
        )
        .options("/{slug}/user-sign-outs", preflight::user_sign_outs)
        .post_api("/{slug}/device-approvals", &NO_QUERY, oidc::device::approvals)
        .options("/{slug}/device-approvals", preflight::device_approvals)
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

    /// Spec p2/40: every JSON:API route (and any `/api` route, of which there is none) carries a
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
                    == (if *path == "/{slug}/federated-identities/{id}" || *path == "/{slug}/mfa-factors/{id}" {
                        "DELETE"
                    } else if *path == "/{slug}/user-delivery-work/{operationId}"
                        || path.starts_with("/{slug}/connected-app-grants")
                        || *path == "/{slug}/federated-identities"
                        || *path == "/{slug}/mfa-factors"
                        || *path == "/{slug}/app-consents"
                        || *path == "/{slug}/device-sessions"
                        || path.ends_with("/{id}")
                    {
                        "GET"
                    } else {
                        "POST"
                    })
                    && e.path == *path),
                "{path} is not a route"
            );
        }
    }

    /// Every route that takes the edge's `Kn-Assertion` has a package route with auth `required`
    /// for its method (and its preflight's `OPTIONS`). Without one the edge forwards the call
    /// through the public `identity.tenant` route with no assertion, and the route answers `401`
    /// to every caller (kn-dev spec p5/03 C11's `email-verifications` did).
    #[test]
    fn assertion_routes_have_a_package_route() {
        use super::{CREDENTIALS, Credential};

        let package: serde_json::Value =
            serde_json::from_str(include_str!("../package/routes.json")).expect("the package routes parse");
        let routes = package["routes"].as_array().expect("routes");
        let edge_path = |path: &str| -> String {
            let rest = path
                .strip_prefix("/{slug}")
                .expect("every public route is under the slug");
            rest.split('/')
                .map(|segment| if segment.starts_with('{') { "*" } else { segment })
                .collect::<Vec<_>>()
                .join("/")
        };
        let covered = |method: &str, path: &str| {
            routes.iter().any(|r| {
                r["base"] == "issuer"
                    && r["tenant"] == true
                    && r["auth"] == "required"
                    && r["target"]["service"] == "kn-identity"
                    && r["path"] == path
                    && r["methods"]
                        .as_array()
                        .is_some_and(|methods| methods.iter().any(|m| m == method))
            })
        };
        let mut missing = Vec::new();
        for (method, path, credential) in CREDENTIALS {
            if !matches!(credential, Credential::OidcAssertion | Credential::UserAssertion) {
                continue;
            }
            let edge = edge_path(path);
            if !covered(method, &edge) {
                missing.push(format!("{method} {path}"));
            }
            let preflight = CREDENTIALS.iter().any(|(m, p, _)| *m == "OPTIONS" && p == path);
            if preflight && !covered("OPTIONS", &edge) {
                missing.push(format!("OPTIONS {path}"));
            }
        }
        assert!(
            missing.is_empty(),
            "assertion routes without a package route: {missing:?}"
        );
    }

    /// kn-dev spec p5/01 C12: every public route says which credential it takes, and no route that
    /// takes a bearer token or a signed-in caller admits a `delegated` one (nor a `service` one).
    /// The bearer routes take only an `internal` token (a positive control passes the bearer check
    /// and reaches the lazy pool's `503`); the signed-in routes take only `amr` `oidc`. And no code
    /// but the bearer check and the revocation endpoint verifies an access token.
    #[tokio::test]
    async fn no_bearer_route_admits_delegated() {
        use std::collections::BTreeSet;

        use kn_service::assertion::Amr;
        use uuid::Uuid;

        use super::{CREDENTIALS, Credential};
        use crate::oidc::claims::{
            DelegatedIssue, DelegationSource, Issue, ServiceIssue, Subject, issue, issue_delegated, issue_service,
        };
        use crate::testing::{ISSUER_BASE, Served, harness, lazy_db};

        let listed: BTreeSet<(String, String)> = CREDENTIALS
            .iter()
            .map(|(method, path, _)| ((*method).to_owned(), (*path).to_owned()))
            .collect();
        let served: BTreeSet<(String, String)> = super::route_table()
            .into_iter()
            .map(|e| (e.method.to_string(), e.path.to_string()))
            .collect();
        assert_eq!(listed, served, "every public route is in CREDENTIALS");

        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let issuer = format!("{ISSUER_BASE}/acme");
        let caller = Uuid::now_v7();
        let principal = Uuid::now_v7();
        let subject = Subject {
            user_id: caller,
            email: Some("ada@example.test".to_owned()),
            profile_id: Some(Uuid::now_v7()),
            profile_name: Some("Standard".to_owned()),
            user_type: "INTERNAL".to_owned(),
            display_name: "Ada".to_owned(),
            email_verified: false,
        };
        let now = jiff::Timestamp::now();
        let delegated = issue_delegated(
            &h.state.keys,
            &DelegatedIssue {
                issuer: &issuer,
                tenant_id: tenant,
                subject: &subject,
                actor: principal,
                source: DelegationSource::AccessToken("019a7a10-0000-7000-8000-0000000002b0"),
                issued_at: now,
                ttl: std::time::Duration::from_secs(300),
            },
        );
        let service = issue_service(
            &h.state.keys,
            &ServiceIssue {
                issuer: &issuer,
                tenant_id: tenant,
                subject: &Subject {
                    user_id: principal,
                    email: None,
                    user_type: "SERVICE".to_owned(),
                    ..subject.clone()
                },
                issued_at: now,
                ttl: std::time::Duration::from_secs(300),
            },
        );
        let client = crate::oidc::claims::tests::client(true, &[]);
        let scope = vec!["openid".to_owned(), "email".to_owned()];
        let internal = issue(
            &h.state.keys,
            &Issue {
                issuer: &issuer,
                tenant_id: tenant,
                client: &client,
                scope: &scope,
                subject: &subject,
                auth_time: now,
                nonce: None,
                sid: None,
                acr: None,
                amr: &[],
                issued_at: now,
            },
        )
        .access_token;
        let served = Served::start(h.state.clone()).await;
        let http = reqwest::Client::new();
        let send = |method: &str, path: &str, assertion: String, bearer: Option<&str>| {
            let mut request = http
                .request(method.parse().unwrap(), format!("http://{}{path}", served.addr))
                .header("kn-assertion", assertion)
                .header("accept", "application/vnd.api+json");
            if let Some(token) = bearer {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            if method == "POST" {
                request = request
                    .header("content-type", "application/vnd.api+json")
                    .body("{\"data\":{\"type\":\"x\",\"attributes\":{}}}");
            }
            async move { request.send().await.unwrap().status().as_u16() }
        };
        for (method, template, credential) in CREDENTIALS {
            let path = template
                .replace("{slug}", "acme")
                .replace("{operationId}", &Uuid::now_v7().to_string());
            let plain = || h.assertion(tenant, None, method, &path);
            match credential {
                Credential::NoBearer => {}
                Credential::Bearer => {
                    for (case, token) in [
                        ("delegated", delegated.access_token.expose()),
                        ("service", service.access_token.expose()),
                    ] {
                        let status = send(method, &path, plain(), Some(token)).await;
                        assert_eq!(status, 401, "{method} {template}: a {case} bearer");
                    }
                    let status = send(method, &path, plain(), Some(&internal)).await;
                    assert_ne!(status, 401, "{method} {template}: an internal bearer passes the check");
                }
                Credential::OidcAssertion | Credential::UserAssertion => {
                    let as_delegated =
                        h.signer
                            .for_request_delegated(crate::AUDIENCE, tenant, caller, principal, method, &path);
                    let as_service =
                        h.signer
                            .for_request_as(crate::AUDIENCE, tenant, principal, Amr::Service, method, &path);
                    for (case, assertion) in [("delegated", as_delegated), ("service", as_service)] {
                        let status = send(method, &path, assertion, None).await;
                        assert!(
                            status == 401 || status == 403,
                            "{method} {template}: a {case} caller answers {status}"
                        );
                    }
                }
            }
        }
        served.stop().await;

        // Only the bearer check and the revocation endpoint verify an access token.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut verifying = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && !path.components().any(|c| c.as_os_str() == "it")
                    && !["tests.rs", "it.rs", "testing.rs"].iter().any(|n| path.ends_with(n))
                {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                    if code.contains("verify(Typ::AccessToken") {
                        verifying.push(path.strip_prefix(&root).unwrap().display().to_string());
                    }
                }
            }
        }
        verifying.sort();
        assert_eq!(verifying, ["oidc/revocation.rs", "oidc/userinfo.rs"]);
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
