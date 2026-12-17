//! CORS preflights (spec p1/09a R24 and §9 item 4; spec 09b → Refresh cookie; spec 11 X20).
//!
//! A browser on the app origin preflights a call that carries a header outside the CORS
//! safelist: the bearer token of userinfo and the claim-link mint, a JSON body for the password
//! change, and the SPA's token and revocation calls. The edge forwards such a preflight without a
//! credential (spec 10 → Preflights on `upstream` routes), so each `OPTIONS` route resolves the
//! tenant from the edge's assertion like every other route, then answers `204` with the path's
//! methods in `Allow`. A listed origin (`identity.cors.allowed-origins`) also gets the CORS
//! headers of the actual request ([`crate::web::cors`]) plus the methods and request headers it
//! may use; any other origin gets no CORS header at all, so the browser drops the call.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

use crate::web::{AppState, Identity, cors, resolve};

/// The request headers a cross-origin caller may send: a bearer token or client credentials,
/// and the body's media type.
pub const ALLOW_HEADERS: &str = "Authorization, Content-Type";

/// What one path's preflight answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preflight {
    /// The methods the path serves besides `OPTIONS` (`Access-Control-Allow-Methods`).
    pub methods: &'static str,
    /// `Access-Control-Allow-Credentials: true` for a listed origin: only the token and
    /// revocation endpoints, which the refresh cookie rides on (spec 09b, 09a R24).
    pub credentials: bool,
    /// Whether the origins of the tenant's active portal apps get CORS too (kn-dev spec p5/11 →
    /// CORS), never with credentials.
    pub portal: bool,
}

/// `POST /{slug}/oauth2/token`.
pub const TOKEN: Preflight = Preflight {
    methods: "POST",
    credentials: true,
    portal: true,
};
/// `POST /{slug}/oauth2/revoke`.
pub const REVOKE: Preflight = Preflight {
    methods: "POST",
    credentials: true,
    portal: true,
};
/// `GET, POST /{slug}/userinfo`.
pub const USERINFO: Preflight = Preflight {
    methods: "GET, POST",
    credentials: false,
    portal: true,
};
/// `POST /{slug}/sign-in-links`, `/{slug}/portal-signups` and `/{slug}/bot-challenges` (kn-dev
/// spec p5/11): a portal app's frontend calls them.
pub const PORTAL: Preflight = Preflight {
    methods: "POST",
    credentials: false,
    portal: true,
};
/// `POST /{slug}/auth/password/change`.
pub const PASSWORD_CHANGE: Preflight = Preflight {
    methods: "POST",
    credentials: false,
    portal: false,
};
/// `POST /{slug}/claim-links`.
pub const CLAIM_LINKS: Preflight = Preflight {
    methods: "POST",
    credentials: false,
    portal: false,
};

/// The preflight answer for `path` (see the module docs).
pub fn answer(
    state: &Identity,
    headers: &HeaderMap,
    method: &Method,
    uri: &Uri,
    slug: &str,
    path: Preflight,
) -> Response {
    let ctx = match resolve(state, headers, method, uri, slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let mut response = StatusCode::NO_CONTENT.into_response();
    let allow = format!("OPTIONS, {}", path.methods);
    if let Ok(value) = HeaderValue::from_str(&allow) {
        response.headers_mut().insert(header::ALLOW, value);
    }
    if path.portal {
        crate::web::portal_cors(state, ctx.id(), headers, path.credentials, &mut response);
    } else {
        cors(
            headers,
            &state.settings.platform().cors_origins(),
            path.credentials,
            &mut response,
        );
    }
    let out = response.headers_mut();
    if out.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN) {
        out.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static(path.methods),
        );
        out.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static(ALLOW_HEADERS),
        );
    }
    response
}

macro_rules! preflight_route {
    ($(#[$doc:meta])* $name:ident => $path:expr) => {
        $(#[$doc])*
        pub async fn $name(
            State(state): State<AppState>,
            Path(slug): Path<String>,
            method: Method,
            uri: Uri,
            headers: HeaderMap,
        ) -> Response {
            answer(&state, &headers, &method, &uri, &slug, $path)
        }
    };
}

preflight_route!(
    /// `OPTIONS /{slug}/oauth2/token`.
    token => TOKEN
);
preflight_route!(
    /// `OPTIONS /{slug}/oauth2/revoke`.
    revoke => REVOKE
);
preflight_route!(
    /// `OPTIONS /{slug}/userinfo`.
    userinfo => USERINFO
);
preflight_route!(
    /// `OPTIONS /{slug}/auth/password/change`.
    password_change => PASSWORD_CHANGE
);
preflight_route!(
    /// `OPTIONS /{slug}/claim-links`.
    claim_links => CLAIM_LINKS
);

preflight_route!(
    /// `OPTIONS /{slug}/sign-in-links` (kn-dev spec p5/11).
    sign_in_links => PORTAL
);
preflight_route!(
    /// `OPTIONS /{slug}/portal-signups` (kn-dev spec p5/11).
    portal_signups => PORTAL
);
preflight_route!(
    /// `OPTIONS /{slug}/bot-challenges` (kn-dev spec p5/11).
    bot_challenges => PORTAL
);

preflight_route!(
    /// `OPTIONS /{slug}/user-invitations`.
    user_invitations => CLAIM_LINKS
);
preflight_route!(
    /// `OPTIONS /{slug}/admin-password-resets`.
    admin_password_resets => CLAIM_LINKS
);
preflight_route!(
    /// `OPTIONS /{slug}/account-unlocks` (kn-dev spec p5/04 C10).
    account_unlocks => CLAIM_LINKS
);
preflight_route!(
    /// `OPTIONS /{slug}/email-verifications` (kn-dev spec p5/03 C11).
    email_verifications => CLAIM_LINKS
);

preflight_route!(
    /// `OPTIONS /{slug}/connected-app-secrets` (kn-dev spec p5/08 C6, C7).
    connected_app_secrets => Preflight {
        methods: "GET, POST",
        credentials: false,
        portal: false,
    }
);
preflight_route!(
    /// `OPTIONS /{slug}/connected-app-grants` (kn-dev spec p5/08 C20).
    connected_app_grants => Preflight {
        methods: "GET",
        credentials: false,
        portal: false,
    }
);

preflight_route!(
    /// `OPTIONS /{slug}/federated-identities` (kn-dev spec p5/06 C14).
    federated_identities => Preflight {
        methods: "GET",
        credentials: false,
        portal: false,
    }
);

preflight_route!(
    /// `OPTIONS /{slug}/app-consents` (kn-dev spec p5/09 C11).
    app_consents => Preflight {
        methods: "GET",
        credentials: false,
        portal: false,
    }
);

preflight_route!(
    /// `OPTIONS /{slug}/device-sessions` (kn-dev spec p8/03 R21).
    device_sessions => Preflight {
        methods: "GET",
        credentials: false,
        portal: false,
    }
);
preflight_route!(
    /// `OPTIONS /{slug}/user-sign-outs` (kn-dev spec p8/03 R23).
    user_sign_outs => CLAIM_LINKS
);
preflight_route!(
    /// `OPTIONS /{slug}/impersonations` (kn-dev spec p10/14 R39, R42): the list and the request.
    impersonations => Preflight {
        methods: "GET, POST",
        credentials: false,
        portal: false,
    }
);
preflight_route!(
    /// `OPTIONS /{slug}/device-approvals` (kn-dev spec p8/03 R17).
    device_approvals => CLAIM_LINKS
);

preflight_route!(
    /// `OPTIONS /{slug}/mfa-factors` (kn-dev spec p5/05 C11).
    mfa_factors => Preflight {
        methods: "GET",
        credentials: false,
        portal: false,
    }
);

/// `OPTIONS I/federated-identities/{id}` (kn-dev spec p5/06 C14) and `I/mfa-factors/{id}` (kn-dev
/// spec p5/05 C11): a delete.
pub async fn federated_identity_item(
    State(state): State<AppState>,
    Path((slug, _id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    answer(
        &state,
        &headers,
        &method,
        &uri,
        &slug,
        Preflight {
            methods: "DELETE",
            credentials: false,
            portal: false,
        },
    )
}

/// `OPTIONS I/connected-app-secrets/{id}`, `I/connected-app-grants/{id}` (kn-dev spec p5/08
/// C7, C20, C21) and `I/app-consents/{id}` (kn-dev spec p5/09 C11, C12): a read or a delete.
pub async fn connected_app_item(
    State(state): State<AppState>,
    Path((slug, _id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    answer(
        &state,
        &headers,
        &method,
        &uri,
        &slug,
        Preflight {
            methods: "GET, DELETE",
            credentials: false,
            portal: false,
        },
    )
}

/// `OPTIONS I/user-delivery-work/{operationId}`: a read-only progress request.
pub async fn user_delivery_work(
    State(state): State<AppState>,
    Path((slug, _operation)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    answer(
        &state,
        &headers,
        &method,
        &uri,
        &slug,
        Preflight {
            methods: "GET",
            credentials: false,
            portal: false,
        },
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::settings::CORS_ORIGINS;
    use crate::testing::{Harness, Served, harness_with, lazy_db};

    const LISTED: &str = "https://app.example.test";

    /// One preflight of `path` through the served router, with `origin` and, when `assert`, the
    /// edge's assertion for it.
    async fn preflight(
        h: &Harness,
        served: &Served,
        tenant: Uuid,
        path: &str,
        origin: Option<&str>,
        assert: bool,
    ) -> reqwest::Response {
        let mut request = reqwest::Client::new()
            .request(Method::OPTIONS, format!("http://{}{path}", served.addr))
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "authorization, content-type");
        if assert {
            request = request.header("kn-assertion", h.assertion(tenant, None, "OPTIONS", path));
        }
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        request.send().await.unwrap()
    }

    fn header<'a>(response: &'a reqwest::Response, name: &str) -> Option<&'a str> {
        response.headers().get(name).map(|v| v.to_str().unwrap())
    }

    /// R24, spec 09b → Refresh cookie, spec 11 X20: each preflight route answers a listed origin
    /// with its methods, the request headers and credentials only on token and revocation; an
    /// unlisted origin, `null` or no origin gets `204` and no CORS header at all.
    #[tokio::test]
    async fn preflights_answer_only_listed_origins() {
        let h = harness_with(lazy_db(), vec![(CORS_ORIGINS, json!([LISTED]))], false).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        for (path, methods, credentials) in [
            ("/acme/oauth2/token", "POST", true),
            ("/acme/oauth2/revoke", "POST", true),
            ("/acme/userinfo", "GET, POST", false),
            ("/acme/auth/password/change", "POST", false),
            ("/acme/claim-links", "POST", false),
            ("/acme/user-invitations", "POST", false),
            ("/acme/admin-password-resets", "POST", false),
            ("/acme/account-unlocks", "POST", false),
            ("/acme/email-verifications", "POST", false),
            ("/acme/sign-in-links", "POST", false),
            ("/acme/portal-signups", "POST", false),
            ("/acme/bot-challenges", "POST", false),
            (
                "/acme/user-delivery-work/00000000-0000-0000-0000-000000000001",
                "GET",
                false,
            ),
        ] {
            let listed = preflight(&h, &served, tenant, path, Some(LISTED), true).await;
            assert_eq!(listed.status(), 204, "{path}");
            assert_eq!(
                header(&listed, "allow"),
                Some(format!("OPTIONS, {methods}").as_str()),
                "{path}"
            );
            assert_eq!(header(&listed, "access-control-allow-origin"), Some(LISTED), "{path}");
            assert_eq!(header(&listed, "access-control-allow-methods"), Some(methods), "{path}");
            assert_eq!(
                header(&listed, "access-control-allow-headers"),
                Some(ALLOW_HEADERS),
                "{path}"
            );
            assert_eq!(header(&listed, "vary"), Some("Origin"), "{path}");
            assert_eq!(
                header(&listed, "access-control-allow-credentials"),
                credentials.then_some("true"),
                "{path}"
            );
            assert!(listed.headers().get("access-control-max-age").is_none(), "{path}");
            for origin in [Some("https://evil.example.test"), Some("null"), None] {
                let other = preflight(&h, &served, tenant, path, origin, true).await;
                assert_eq!(other.status(), 204, "{path} {origin:?}");
                assert_eq!(header(&other, "allow"), Some(format!("OPTIONS, {methods}").as_str()));
                let cors: Vec<_> = other
                    .headers()
                    .keys()
                    .filter(|name| name.as_str().starts_with("access-control-"))
                    .collect();
                assert!(cors.is_empty(), "{path} {origin:?}: {cors:?}");
            }
        }
        served.stop().await;
    }

    /// C22, Topology 3: a preflight resolves the tenant like any route. Without the edge's
    /// assertion it is `401`, and an unknown slug is `404`; neither carries a CORS header.
    #[tokio::test]
    async fn a_preflight_needs_the_edge_assertion_and_a_known_tenant() {
        let h = harness_with(lazy_db(), vec![(CORS_ORIGINS, json!([LISTED]))], false).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let unasserted = preflight(&h, &served, tenant, "/acme/userinfo", Some(LISTED), false).await;
        assert_eq!(unasserted.status(), 401);
        assert!(unasserted.headers().get("access-control-allow-origin").is_none());
        let unknown = preflight(&h, &served, tenant, "/nobody/userinfo", Some(LISTED), true).await;
        assert_eq!(unknown.status(), 404);
        assert!(unknown.headers().get("access-control-allow-origin").is_none());
        served.stop().await;
    }

    /// A method none of a JSON:API route's handlers serves is a JSON:API error with `Allow`
    /// (spec p2/40 C11); the OAuth and HTML routes keep axum's empty `405`.
    #[tokio::test]
    async fn a_wrong_method_on_a_json_api_route_is_a_json_api_error() {
        let h = harness_with(lazy_db(), vec![(CORS_ORIGINS, json!([LISTED]))], false).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        for path in [
            "/acme/auth/password/change",
            "/acme/claim-links",
            "/acme/user-invitations",
            "/acme/admin-password-resets",
            "/acme/account-unlocks",
            "/acme/email-verifications",
            "/acme/sign-in-links",
            "/acme/portal-signups",
            "/acme/bot-challenges",
            "/acme/user-delivery-work/00000000-0000-0000-0000-000000000001",
        ] {
            let (status, headers, body) = h.call(&served, tenant, "PUT", path, None).await;
            assert_eq!(status, 405, "{path}");
            assert_eq!(
                headers.get("content-type").and_then(|v| v.to_str().ok()),
                Some(kn_jsonapi::MEDIA_TYPE),
                "{path}"
            );
            assert!(headers.get("allow").is_some_and(|v| !v.is_empty()), "{path}: Allow");
            let document: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert!(kn_jsonapi::check::document(&document).is_empty(), "{path}: {body}");
            assert_eq!(document["errors"][0]["status"], "405", "{path}");
            assert_eq!(document["errors"][0]["code"], "METHOD_NOT_ALLOWED", "{path}");
        }
        let (status, headers, body) = h.call(&served, tenant, "PUT", "/acme/login", None).await;
        assert_eq!(status, 405);
        assert!(headers.get("content-type").is_none(), "an HTML route's 405 stays empty");
        assert!(body.is_empty(), "{body}");
        served.stop().await;
    }

    /// Kn-dev spec p5/11 finding 12: an active portal app's redirect-URI origin gets the CORS
    /// headers on token, revocation, userinfo and the headless routes, never
    /// `Access-Control-Allow-Credentials`; an app that stops being a portal app loses its origin.
    #[tokio::test]
    async fn portal_origins_never_get_credentials() {
        const PORTAL: &str = "https://portal.example.test";
        let h = harness_with(lazy_db(), vec![(CORS_ORIGINS, json!([LISTED]))], false).await;
        let tenant = h.tenant("acme").await;
        let mut app =
            crate::connected_apps::registry::tests::app(tenant, crate::connected_apps::registry::tests::CLIENT);
        app.client_type = crate::clients::ClientType::Public;
        app.grant_types = vec!["authorization_code".into()];
        app.redirect_uris = vec![format!("{PORTAL}/cb")];
        app.principal_id = None;
        app.sign_in_links = true;
        h.app(app.clone()).await;
        let served = Served::start(h.state.clone()).await;
        let paths = [
            "/acme/oauth2/token",
            "/acme/oauth2/revoke",
            "/acme/userinfo",
            "/acme/sign-in-links",
            "/acme/portal-signups",
            "/acme/bot-challenges",
        ];
        for path in paths {
            let answer = preflight(&h, &served, tenant, path, Some(PORTAL), true).await;
            assert_eq!(answer.status(), 204, "{path}");
            assert_eq!(header(&answer, "access-control-allow-origin"), Some(PORTAL), "{path}");
            assert_eq!(header(&answer, "access-control-allow-credentials"), None, "{path}");
        }
        // Another route keeps the platform's list only.
        let other = preflight(&h, &served, tenant, "/acme/claim-links", Some(PORTAL), true).await;
        assert!(other.headers().get("access-control-allow-origin").is_none());
        app.active = false;
        h.app(app).await;
        for path in paths {
            let answer = preflight(&h, &served, tenant, path, Some(PORTAL), true).await;
            assert!(answer.headers().get("access-control-allow-origin").is_none(), "{path}");
        }
        served.stop().await;
    }

    /// Kn-dev spec p10/15 R8: the origin of an active public code-flow app's web redirect URI gets
    /// CORS on token, revoke and userinfo, never with credentials; another origin, a confidential
    /// app's origin and an inactive app's get none.
    #[tokio::test]
    async fn public_app_origins_get_cors_without_credentials() {
        const WEB: &str = "https://customer-app.example.test";
        const CONFIDENTIAL: &str = "https://server.example.test";
        let h = harness_with(lazy_db(), vec![(CORS_ORIGINS, json!([LISTED]))], false).await;
        let tenant = h.tenant("acme").await;
        let mut app =
            crate::connected_apps::registry::tests::app(tenant, crate::connected_apps::registry::tests::CLIENT);
        app.client_type = crate::clients::ClientType::Public;
        app.grant_types = vec!["authorization_code".into(), "refresh_token".into()];
        app.redirect_uris = vec![format!("{WEB}/cb"), "com.example.app:/cb".into()];
        app.principal_id = None;
        h.app(app.clone()).await;
        let mut server = crate::connected_apps::registry::tests::app(tenant, "kca_0123456789abcdefghjkmnpqrt");
        server.name = "server".into();
        server.grant_types = vec!["authorization_code".into()];
        server.redirect_uris = vec![format!("{CONFIDENTIAL}/cb")];
        server.principal_id = None;
        h.app(server).await;
        let served = Served::start(h.state.clone()).await;
        for path in ["/acme/oauth2/token", "/acme/oauth2/revoke", "/acme/userinfo"] {
            let answer = preflight(&h, &served, tenant, path, Some(WEB), true).await;
            assert_eq!(answer.status(), 204, "{path}");
            assert_eq!(header(&answer, "access-control-allow-origin"), Some(WEB), "{path}");
            assert_eq!(header(&answer, "access-control-allow-credentials"), None, "{path}");
            let other = preflight(&h, &served, tenant, path, Some("https://elsewhere.example.test"), true).await;
            assert!(other.headers().get("access-control-allow-origin").is_none(), "{path}");
            let confidential = preflight(&h, &served, tenant, path, Some(CONFIDENTIAL), true).await;
            assert!(
                confidential.headers().get("access-control-allow-origin").is_none(),
                "{path}"
            );
        }
        app.active = false;
        h.app(app).await;
        let gone = preflight(&h, &served, tenant, "/acme/oauth2/token", Some(WEB), true).await;
        assert!(gone.headers().get("access-control-allow-origin").is_none());
        served.stop().await;
    }

    /// The other methods of a preflighted path still answer; a path without a preflight route
    /// keeps answering `OPTIONS` with `405`.
    #[tokio::test]
    async fn only_the_listed_paths_have_a_preflight() {
        let h = harness_with(lazy_db(), vec![(CORS_ORIGINS, json!([LISTED]))], false).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let login = preflight(&h, &served, tenant, "/acme/login", Some(LISTED), true).await;
        assert_eq!(login.status(), 405);
        assert!(login.headers().get("access-control-allow-origin").is_none());
        let (status, _, _) = h.call(&served, tenant, "GET", "/acme/userinfo", None).await;
        assert_eq!(status, 401, "userinfo without a token still answers");
        served.stop().await;
    }
}
