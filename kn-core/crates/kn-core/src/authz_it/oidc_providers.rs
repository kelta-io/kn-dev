//! `oidc-providers` (kn-dev spec p5/06 C1, C2) through the real core router against a real
//! Postgres. The helpers here serve `oidc_discovery`, `vault`'s `oidc_client_*` cases and
//! `auth_methods`' provider cases.

use super::*;

pub(super) const PROVIDERS: &str = "oidc-providers";
const CREDENTIALS: &str = "credentials";

/// The discovery document of `issuer`, whose endpoints are under `base` (an `https` origin).
pub(super) fn document(issuer: &str, base: &str) -> Value {
    json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{base}/authorize"),
        "token_endpoint": format!("{base}/token"),
        "jwks_uri": format!("{base}/jwks"),
        "response_types_supported": ["code"],
        "code_challenge_methods_supported": ["S256"],
        "id_token_signing_alg_values_supported": ["ES256", "RS256", "HS256"],
        "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic"],
        "authorization_response_iss_parameter_supported": true,
    })
}

/// Creates an `oidc-client` credential bound to `issuer` and `client_id` as the tenant's admin:
/// its id.
pub(super) async fn oidc_credential(
    h: &Harness,
    tenant: &T,
    name: &str,
    issuer: &str,
    client_id: &str,
    secret: &str,
) -> String {
    let body = json!({"data": {"type": CREDENTIALS, "attributes": {
        "name": name,
        "credentialType": "oidc-client",
        "properties": {"issuer": issuer, "clientId": client_id},
        "secret": {"clientSecret": secret},
    }}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(tenant, CREDENTIALS),
            tenant,
            Some(tenant.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// A provider create's attributes.
pub(super) fn provider_attributes(name: &str, issuer: &str, client_id: &str, credential: &str) -> Value {
    json!({
        "name": name,
        "displayName": format!("Provider {name}"),
        "issuer": issuer,
        "clientId": client_id,
        "credential": credential,
    })
}

/// Creates a provider as the tenant's admin: its id.
pub(super) async fn provider(
    h: &Harness,
    tenant: &T,
    name: &str,
    issuer: &str,
    client_id: &str,
    credential: &str,
) -> String {
    let (status, body) = h
        .post(
            tenant,
            tenant.admin,
            PROVIDERS,
            provider_attributes(name, issuer, client_id, credential),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// The provider's attributes as its admin reads them.
pub(super) async fn provider_row(h: &Harness, tenant: &T, id: &str) -> Value {
    let (status, body) = h
        .get(&api_path(tenant, &format!("{PROVIDERS}/{id}")), tenant, tenant.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["attributes"].clone()
}

/// The provider's attributes once `done` holds of them (discovery runs on the job workers).
pub(super) async fn provider_until(h: &Harness, tenant: &T, id: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..300 {
        last = provider_row(h, tenant, id).await;
        if done(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never reached: {last}");
}

/// The provider's attributes once its status is `status`.
pub(super) async fn provider_status(h: &Harness, tenant: &T, id: &str, status: &str) -> Value {
    provider_until(h, tenant, id, |row| row["discoveryStatus"] == json!(status)).await
}

/// Creates an `oidc` sign-in method `name` naming `provider` as the tenant's admin: its id.
pub(super) async fn oidc_method(h: &Harness, tenant: &T, name: &str, provider: &str, extra: Value) -> String {
    let mut attributes = json!({"name": name, "kind": "oidc", "provider": provider, "userTypes": ["INTERNAL"]});
    if let Value::Object(extra) = extra {
        attributes.as_object_mut().unwrap().extend(extra);
    }
    let (status, body) = h.post(tenant, tenant.admin, "auth-methods", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// A harness whose egress policy lets `localhost:<port>` through, with `settings` besides.
pub(super) async fn with_issuer_host(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    port: u16,
    settings: &[(&str, &str)],
) -> Harness {
    let hosts = format!("[\"localhost:{port}\"]");
    let mut all = vec![("net.egress.allowed-hosts", hosts.as_str())];
    all.extend_from_slice(settings);
    Harness::with_settings(pool, connect, &all).await
}

/// An `https_routes` server with nothing served yet.
pub(super) async fn issuer_server() -> (u16, crate::testing::ServedRoutes, Arc<std::sync::Mutex<Vec<String>>>) {
    let routes: crate::testing::ServedRoutes = Arc::default();
    let (port, asked) = crate::testing::https_routes(routes.clone()).await;
    (port, routes, asked)
}

/// Serves `document` at `<path>/.well-known/openid-configuration`.
pub(super) fn serve(routes: &crate::testing::ServedRoutes, path: &str, document: &Value) {
    routes.lock().unwrap().insert(
        format!("{path}/.well-known/openid-configuration"),
        crate::testing::Served::json(document.to_string().into_bytes()),
    );
}

/// C1, C2: a provider reads back with its defaults (scopes sorted, `pending`), a saved one is
/// discovered, a change lands in the config history; malformed values, a duplicate issuer, a
/// credential of another type and a discovered field from the API are refused; a provider a
/// method names and the credential a provider names cannot be deleted; another tenant does not
/// find it; a member neither reads nor writes it.
#[sqlx::test(migrations = false)]
async fn crud_and_history(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, routes, _) = issuer_server().await;
    let h = with_issuer_host(pool, connect, port, &[]).await;
    let issuer = format!("https://localhost:{port}/idp");
    serve(
        &routes,
        "/idp",
        &document(&issuer, &format!("https://localhost:{port}/idp")),
    );
    let credential = oidc_credential(&h, &h.a, "idp-client", &issuer, "kn-client", "clientSecretA1").await;
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            PROVIDERS,
            json!({"name": "idp", "displayName": "The IdP", "issuer": issuer, "clientId": "kn-client",
                "credential": "idp-client", "scopes": ["profile", "openid", "email"]}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let created = &body["data"]["attributes"];
    assert_eq!(created["scopes"], json!(["email", "openid", "profile"]), "{body}");
    assert_eq!(created["linkRule"], json!("confirm-password"));
    assert_eq!(created["emailTrust"], json!("claim"));
    assert_eq!(created["discoveredAt"], Value::Null);
    assert!(created.get("redirectUri").is_some(), "{body}");
    assert!(!body.to_string().contains("clientSecretA1"), "{body}");

    let row = provider_status(&h, &h.a, &id, "discovered").await;
    assert_eq!(
        row["tokenEndpoint"],
        json!(format!("https://localhost:{port}/idp/token"))
    );
    assert_eq!(row["tokenEndpointAuthMethod"], json!("client_secret_basic"));
    assert_eq!(row["idTokenSigningAlgs"], json!(["RS256", "ES256"]));
    assert_eq!(row["issParameterSupported"], json!(true));
    assert!(row["discoveredAt"].is_string(), "{row}");

    let (status, body) = h
        .patch(&h.a, h.a.admin, PROVIDERS, &id, json!({"displayName": "Renamed IdP"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = format!(
        "/{}/api/admin/config/audit?filter[configType][eq]={PROVIDERS}&filter[recordUUID][eq]={id}",
        h.a.slug
    );
    let (status, history) = h.get(&audit, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert!(history.to_string().contains("displayName"), "{history}");

    // A discovered field is the discovery's alone.
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            PROVIDERS,
            &id,
            json!({"tokenEndpoint": "https://elsewhere.example.com/token"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    for (attributes, expected) in [
        (
            provider_attributes("plain", "http://plain.example.com", "c", "idp-client"),
            "OIDC_PROVIDER_ISSUER_INVALID",
        ),
        (
            provider_attributes("query", "https://q.example.com/?a=1", "c", "idp-client"),
            "OIDC_PROVIDER_ISSUER_INVALID",
        ),
        (
            provider_attributes("control", "https://c.example.com", "bad\u{7}id", "idp-client"),
            "OIDC_PROVIDER_CLIENT_ID_INVALID",
        ),
        (
            json!({"name": "noopenid", "displayName": "x", "issuer": "https://n.example.com",
                "clientId": "c", "credential": "idp-client", "scopes": ["email"]}),
            "OIDC_PROVIDER_SCOPE_OPENID",
        ),
    ] {
        let (status, body) = h.post(&h.a, h.a.admin, PROVIDERS, attributes.clone()).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, expected),
            "{attributes}: {body}"
        );
    }
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            PROVIDERS,
            provider_attributes("twin", &issuer, "other", "idp-client"),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "OIDC_PROVIDER_DUPLICATE_ISSUER"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["existing"], json!("idp"), "{body}");

    let github = json!({"data": {"type": CREDENTIALS, "attributes": {
        "name": "deploy", "credentialType": "github-token",
        "properties": {"apiBaseUrl": "https://api.github.com", "repository": "acme/site"},
        "secret": {"token": "ghTokenValue1"}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.a, CREDENTIALS),
            &h.a,
            Some(h.a.admin),
            Some(github),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            PROVIDERS,
            provider_attributes("typed", "https://t.example.com", "c", "deploy"),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "OIDC_PROVIDER_CREDENTIAL_TYPE"),
        "{body}"
    );

    // An oidc method names its provider; neither the provider nor its credential can go.
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "auth-methods",
            json!({"name": "unnamed", "kind": "oidc"}),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "AUTH_METHOD_PROVIDER_REQUIRED"),
        "{body}"
    );
    oidc_method(&h, &h.a, "idp-sign-in", "idp", json!({})).await;
    let (status, body) = h.delete(&h.a, h.a.admin, PROVIDERS, &id).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    let (status, body) = h.delete(&h.a, h.a.admin, CREDENTIALS, &credential).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");

    // Another tenant does not find it; a member neither reads nor writes it.
    let (status, _) = h
        .get(&api_path(&h.b, &format!("{PROVIDERS}/{id}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (status, body) = h.get(&api_path(&h.a, PROVIDERS), &h.a, member).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h
        .post(
            &h.a,
            member,
            PROVIDERS,
            provider_attributes("mine", "https://m.example.com", "c", "idp-client"),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}
