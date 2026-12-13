//! kn-dev spec p8/07 over a migrated database and the served routes: the authorization request
//! of a URL client with `resource` (C11), its code and resource token (C13), the refresh
//! re-checks (C13) and the revocation endpoint (C13). The client document is seeded in the
//! cache (`Documents::seed`): the fetch itself is `clients::url::it`.

use base64::Engine as _;

use super::*;
use crate::clients::url::Document;
use crate::it::consent as app_consent;
use crate::settings::{PUBLIC_BASE_URL, RESOURCE_MAX_LIVE_GRANTS, URL_CLIENTS_ALLOWED_HOSTS, URL_CLIENTS_ENABLED};
use crate::store::kv::Bucket;

pub(crate) const URL_CLIENT: &str = "https://agent.example.test/oauth/client.json";
pub(crate) const URL_REDIRECT: &str = "https://agent.example.test/callback";
pub(crate) const PUBLIC_BASE: &str = "https://kelta.example.test";
pub(crate) const RESOURCE: &str = "https://kelta.example.test/acme/modules/kn-mcp";
pub(crate) const OTHER_RESOURCE: &str = "https://kelta.example.test/acme/modules/acc-tools";
pub(crate) const EMAIL: &str = "ada@example.test";

/// The client document of `client_id` with one redirect URI.
pub(crate) fn document(client_id: &str, redirect: &str) -> Document {
    Document {
        client_id: client_id.to_owned(),
        client_name: "Acme Agent".to_owned(),
        redirect_uris: vec![redirect.to_owned()],
        client_uri: None,
    }
}

/// A stack with the platform base URL set and `extra` platform values, [`URL_CLIENT`]'s
/// document cached, [`RESOURCE`] served by an install, and a user `ada` with a password.
pub(crate) async fn url_stack(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    extra: Vec<(&str, Value)>,
) -> (Stack, Principal) {
    let mut values = vec![(PUBLIC_BASE_URL, json!(PUBLIC_BASE))];
    values.extend(extra);
    let s = stack_with(pool, connect, values, false).await;
    s.h.state.client_documents.seed(document(URL_CLIENT, URL_REDIRECT));
    s.h.core.add_resource(s.tenant, RESOURCE, Uuid::now_v7());
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    (s, ada)
}

/// The authorization path of `client` redirecting to `redirect`, with `extra` parameters.
pub(crate) fn url_path(client: &str, redirect: &str, extra: &[(&str, &str)]) -> String {
    let mut pairs = vec![
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", redirect),
        ("state", "s1"),
        ("code_challenge", CHALLENGE),
        ("code_challenge_method", "S256"),
    ];
    pairs.extend_from_slice(extra);
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    format!("/{SLUG}/oauth2/authorize?{query}")
}

/// The consent request id of a `Location` to the consent page.
pub(crate) fn consent_request(answer: &Answer) -> Option<String> {
    let location = answer.location();
    let path = location.strip_prefix(ISSUER_BASE)?;
    path.starts_with(&format!("/{SLUG}/consent?"))
        .then(|| answer.location_query().get("request").cloned())
        .flatten()
}

/// Whether `answer` is the `400` error page: no redirect at all.
pub(crate) fn error_page(answer: &Answer) -> bool {
    answer.status == 400 && answer.headers.get("location").is_none()
}

/// The `code` of a `Location` to `redirect`.
pub(crate) fn code_at(answer: &Answer, redirect: &str) -> Option<String> {
    answer
        .location()
        .starts_with(redirect)
        .then(|| answer.location_query().get("code").cloned())
        .flatten()
}

/// The claims of a JWT, unverified.
pub(crate) fn claims_of(jwt: &str) -> Value {
    let payload = jwt.split('.').nth(1).unwrap();
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

impl Stack {
    /// `GET authorize` of `client` with the jar's cookies.
    pub(crate) async fn url_authorize(
        &self,
        jar: &mut Jar,
        client: &str,
        redirect: &str,
        extra: &[(&str, &str)],
    ) -> Answer {
        let answer = self
            .send(
                "GET",
                &url_path(client, redirect, extra),
                None,
                &[("cookie", jar.header())],
                None,
            )
            .await;
        jar.take(&answer);
        answer
    }

    /// The signed-in browser authorizes [`URL_CLIENT`] for `resource`, approves when asked and
    /// gets a code.
    pub(crate) async fn url_code(&self, jar: &mut Jar, resource: &str) -> String {
        let asked = self
            .url_authorize(jar, URL_CLIENT, URL_REDIRECT, &[("resource", resource)])
            .await;
        if let Some(code) = code_at(&asked, URL_REDIRECT) {
            return code;
        }
        let request =
            consent_request(&asked).unwrap_or_else(|| panic!("no consent page: {} {}", asked.status, asked.body));
        let approved = self.decide(jar, &request, "approve").await;
        assert_eq!(approved.status, 303, "{}", approved.body);
        code_at(&approved, URL_REDIRECT).unwrap_or_else(|| panic!("no code: {}", approved.location()))
    }

    /// Redeems `code` of [`URL_CLIENT`], with `extra` pairs.
    pub(crate) async fn redeem_url(&self, code: &str, extra: &[(&str, &str)]) -> Answer {
        let mut pairs = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", URL_REDIRECT),
            ("client_id", URL_CLIENT),
            ("code_verifier", VERIFIER),
        ];
        pairs.extend_from_slice(extra);
        self.form(&format!("/{SLUG}/oauth2/token"), &Jar::default(), &pairs)
            .await
    }

    /// A signed-in browser's resource tokens for [`RESOURCE`]: the token answer.
    pub(crate) async fn url_tokens(&self, jar: &mut Jar) -> Value {
        let code = self.url_code(jar, RESOURCE).await;
        let redeemed = self.redeem_url(&code, &[]).await;
        assert_eq!(redeemed.status, 200, "{}", redeemed.body);
        redeemed.json()
    }

    /// `user`'s grants of [`URL_CLIENT`]: resource, session, revoke reason, oldest first.
    pub(crate) async fn url_grants(&self, user: Uuid) -> Vec<(Option<String>, Option<Uuid>, Option<String>)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT resource, session_sid, revoke_reason FROM identity.grant \
             WHERE user_id = $1 AND client_id = $2 ORDER BY created_at, id",
        )
        .bind(user)
        .bind(URL_CLIENT)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    /// Sets tenant values and applies a `reloaded` delivery.
    pub(crate) async fn tenant_values(&self, values: &[(&str, Value)]) {
        self.h.layers.set_tenant(
            self.tenant_id(),
            kn_settings::TenantLayer {
                tenant_id: self.tenant,
                edition: None,
                values: values
                    .iter()
                    .map(|(key, value)| kn_settings::TenantValue {
                        scope: kn_settings::Scope::Tenant,
                        profile_id: None,
                        org_node_id: None,
                        key: (*key).into(),
                        value: value.clone(),
                    })
                    .collect(),
            },
        );
        self.h
            .state
            .settings
            .apply(&kn_nats::testing::reloaded_delivery())
            .await
            .unwrap();
    }
}

/// C11: a URL client without `resource` gets the error page, never its redirect URI.
#[sqlx::test(migrations = false)]
async fn resource_required_for_url_clients(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, _) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let answer = s.url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &[]).await;
    assert!(error_page(&answer), "{} {}", answer.status, answer.location());
}

/// C11: a platform client or a connected app that sends `resource` gets `invalid_target` at its
/// registered redirect URI.
#[sqlx::test(migrations = false)]
async fn connected_app_and_platform_client_resource_is_invalid_target(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, _) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let platform = s.authorize_with(&mut jar, &[("resource", RESOURCE)]).await;
    assert_eq!(platform.status, 302, "{}", platform.body);
    assert!(platform.location().starts_with(REDIRECT), "{}", platform.location());
    assert_eq!(platform.location_query()["error"], "invalid_target");

    app_consent::web_app(&s, app_consent::APP).await;
    let app = s
        .url_authorize(
            &mut jar,
            app_consent::APP,
            app_consent::APP_REDIRECT,
            &[("scope", "openid"), ("resource", RESOURCE)],
        )
        .await;
    assert_eq!(app.status, 302, "{}", app.body);
    assert!(
        app.location().starts_with(app_consent::APP_REDIRECT),
        "{}",
        app.location()
    );
    assert_eq!(app.location_query()["error"], "invalid_target");
}

/// C2, C11, C13: one trailing `/` of `resource` is removed; the token's audience is the
/// canonical URI.
#[sqlx::test(migrations = false)]
async fn trailing_slash_is_trimmed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, _) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let code = s.url_code(&mut jar, &format!("{RESOURCE}/")).await;
    let redeemed = s.redeem_url(&code, &[]).await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
    let claims = claims_of(redeemed.json()["access_token"].as_str().unwrap());
    assert_eq!(claims["aud"], json!([RESOURCE]));
}

/// C11's order, without a session: (1) the client and (2) the `resource` shape are refused
/// before (3) sign-in; (3) sign-in comes before (4) core's read.
#[sqlx::test(migrations = false)]
async fn checks_run_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, _) = url_stack(pool, connect, vec![]).await;
    let mut anonymous = Jar::default();
    // (2) before (3): a resource of another tenant: the page, no sign-in.
    let shape = s
        .url_authorize(
            &mut anonymous,
            URL_CLIENT,
            URL_REDIRECT,
            &[("resource", "https://kelta.example.test/beta/modules/kn-mcp")],
        )
        .await;
    assert!(error_page(&shape), "{} {}", shape.status, shape.location());
    // (3) before (4): a resource no install serves: the sign-in redirect.
    let unknown = format!("{PUBLIC_BASE}/acme/modules/kn-none");
    let sign_in = s
        .url_authorize(&mut anonymous, URL_CLIENT, URL_REDIRECT, &[("resource", &unknown)])
        .await;
    assert_eq!(sign_in.status, 302, "{}", sign_in.body);
    assert!(
        sign_in.location_query().contains_key("auth_request"),
        "{}",
        sign_in.location()
    );
    // (1) before (3): a client outside `allowed-hosts`: the page, no sign-in.
    s.tenant_values(&[(URL_CLIENTS_ALLOWED_HOSTS, json!(["other.example.test"]))])
        .await;
    let client = s
        .url_authorize(&mut anonymous, URL_CLIENT, URL_REDIRECT, &[("resource", RESOURCE)])
        .await;
    assert!(error_page(&client), "{} {}", client.status, client.location());
}

/// C11: for a URL client every error before the consent page is the `400` page, never its
/// redirect URI.
#[sqlx::test(migrations = false)]
async fn pre_consent_errors_never_redirect(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, _) = url_stack(pool, connect, vec![]).await;
    let unknown = format!("{PUBLIC_BASE}/acme/modules/kn-none");
    // Signed in, each pre-consent error is the page, never the redirect URI.
    let mut jar = s.signed_in(EMAIL).await;
    for extra in [
        vec![("resource", unknown.as_str())],
        vec![("resource", RESOURCE), ("resource", RESOURCE)],
        vec![("resource", RESOURCE), ("prompt", "none")],
        vec![("resource", RESOURCE), ("code_challenge_method", "plain")],
    ] {
        let answer = s.url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &extra).await;
        assert!(
            error_page(&answer),
            "{extra:?}: {} {}",
            answer.status,
            answer.location()
        );
    }
    // A redirect URI the document does not list.
    let foreign = s
        .url_authorize(
            &mut jar,
            URL_CLIENT,
            "https://agent.example.test/other",
            &[("resource", RESOURCE)],
        )
        .await;
    assert!(error_page(&foreign), "{}", foreign.status);
}

/// C11 (4): a user without the route's permission is refused before the consent page.
#[sqlx::test(migrations = false)]
async fn caller_without_permission_is_access_denied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    s.h.core.deny_resource(ada.user_id, true);
    let mut jar = s.signed_in(EMAIL).await;
    let answer = s
        .url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &[("resource", RESOURCE)])
        .await;
    assert!(consent_request(&answer).is_none(), "never asked");
    assert!(error_page(&answer), "{} {}", answer.status, answer.location());
    assert!(s.consents(ada.user_id).await.is_empty());
}

/// C11 (4): core down is "temporarily unavailable", never the redirect URI.
#[sqlx::test(migrations = false)]
async fn core_down_is_temporarily_unavailable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, _) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    s.h.core.fail_resources(true);
    let answer = s
        .url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &[("resource", RESOURCE)])
        .await;
    assert_eq!(answer.status, 503, "{}", answer.body);
    assert!(answer.headers.get("location").is_none());
}

/// C11 (amendment 2026-12-03): a URL client's `scope` is ignored. No scope, an empty one, the
/// issuer's whole `scopes_supported` and an unknown value all reach the consent page; the pending
/// request, the code, the grant and the consent row hold no scope, and the token none either.
#[sqlx::test(migrations = false)]
async fn url_client_scope_is_ignored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let mut last = None;
    for scope in [None, Some(""), Some("openid profile email api"), Some("admin")] {
        let mut extra = vec![("resource", RESOURCE)];
        if let Some(scope) = scope {
            extra.push(("scope", scope));
        }
        let asked = s.url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &extra).await;
        let request = consent_request(&asked)
            .unwrap_or_else(|| panic!("{scope:?}: no consent page: {} {}", asked.status, asked.location()));
        let stored = s.stored_request(&request).await.expect("the pending request");
        assert!(stored.grant.scope.is_empty(), "{scope:?}: {:?}", stored.grant.scope);
        assert!(stored.approved.is_empty(), "{scope:?}: {:?}", stored.approved);
        let page = s.consent_page(&jar, &request).await;
        assert_eq!(page.status, 200, "{scope:?}: {}", page.body);
        last = Some(request);
    }
    // Approve the request that asked for the issuer's every scope.
    let approved = s.decide(&jar, &last.unwrap(), "approve").await;
    assert_eq!(approved.status, 303, "{}", approved.body);
    let code = code_at(&approved, URL_REDIRECT).unwrap_or_else(|| panic!("no code: {}", approved.location()));
    let stored =
        s.h.state
            .kv
            .read::<crate::oidc::Code>(Bucket::Codes, &crate::oidc::code_key(&code), s.h.state.clock.now())
            .await
            .unwrap()
            .expect("the code")
            .value;
    assert!(stored.grant.scope.is_empty(), "{:?}", stored.grant.scope);
    let redeemed = s.redeem_url(&code, &[]).await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
    let answer = redeemed.json();
    assert!(answer.get("id_token").is_none(), "{answer}");
    let claims = claims_of(answer["access_token"].as_str().unwrap());
    assert_eq!(claims["scope"], json!([]));
    let mut admin = s.tdb.admin().await;
    let grant_scopes: Vec<Vec<String>> =
        sqlx::query_scalar("SELECT scope FROM identity.grant WHERE user_id = $1 AND client_id = $2")
            .bind(ada.user_id)
            .bind(URL_CLIENT)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(grant_scopes, vec![Vec::<String>::new()]);
    assert_eq!(s.consents(ada.user_id).await, vec![(URL_CLIENT.to_owned(), Vec::new())]);
}

/// C13: the code and its grant bind the resource.
#[sqlx::test(migrations = false)]
async fn code_binds_resource(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    s.url_tokens(&mut jar).await;
    let grants = s.url_grants(ada.user_id).await;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].0.as_deref(), Some(RESOURCE));
}

/// C13: a `resource` at redemption that differs from the code's is `invalid_target`.
#[sqlx::test(migrations = false)]
async fn token_resource_must_match(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let code = s.url_code(&mut jar, RESOURCE).await;
    let refused = s.redeem_url(&code, &[("resource", OTHER_RESOURCE)]).await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_target");
    assert!(s.url_grants(ada.user_id).await.is_empty());
}

/// C2, C13: the code's resource with one trailing `/` matches.
#[sqlx::test(migrations = false)]
async fn token_resource_trailing_slash_matches(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, _) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let code = s.url_code(&mut jar, RESOURCE).await;
    let redeemed = s.redeem_url(&code, &[("resource", &format!("{RESOURCE}/"))]).await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
}

/// C13: the resource token's claims: the resource as audience, no scope, `app`, no email and no
/// ID token; a refresh token is issued.
#[sqlx::test(migrations = false)]
async fn resource_token_claims(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let answer = s.url_tokens(&mut jar).await;
    assert!(answer.get("id_token").is_none(), "{answer}");
    assert!(answer["refresh_token"].is_string(), "{answer}");
    let claims = claims_of(answer["access_token"].as_str().unwrap());
    assert_eq!(claims["aud"], json!([RESOURCE]));
    assert_eq!(claims["scope"], json!([]));
    assert_eq!(claims["auth_method"], "app");
    assert_eq!(claims["client_id"], URL_CLIENT);
    assert_eq!(claims["sub"], ada.user_id.to_string());
    assert!(claims.get("email").is_none(), "{claims}");
    let lifetime = claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap();
    assert_eq!(lifetime, answer["expires_in"].as_i64().unwrap());
}

/// C13: a refresh keeps the resource; another `resource` is `invalid_target`.
#[sqlx::test(migrations = false)]
async fn refresh_keeps_resource(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, _) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let answer = s.url_tokens(&mut jar).await;
    let refreshed = s
        .refresh_body(URL_CLIENT, answer["refresh_token"].as_str().unwrap(), None)
        .await;
    assert_eq!(refreshed.status, 200, "{}", refreshed.body);
    let next = refreshed.json();
    assert_eq!(
        claims_of(next["access_token"].as_str().unwrap())["aud"],
        json!([RESOURCE])
    );
    let other = s
        .form(
            &format!("/{SLUG}/oauth2/token"),
            &Jar::default(),
            &[
                ("grant_type", "refresh_token"),
                ("client_id", URL_CLIENT),
                ("refresh_token", next["refresh_token"].as_str().unwrap()),
                ("resource", OTHER_RESOURCE),
            ],
        )
        .await;
    assert_eq!(other.status, 400, "{}", other.body);
    assert_eq!(other.json()["error"], "invalid_target");
}

/// C13: a refresh after the tenant turned URL clients off is `invalid_grant` and revokes the
/// family `client-not-allowed`; so is one after the host leaves `allowed-hosts`.
#[sqlx::test(migrations = false)]
async fn refresh_rechecks_setting_and_hosts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let first = s.url_tokens(&mut jar).await;
    let second = s.url_tokens(&mut s.signed_in(EMAIL).await).await;

    s.tenant_values(&[(URL_CLIENTS_ENABLED, json!(false))]).await;
    let off = s
        .refresh_body(URL_CLIENT, first["refresh_token"].as_str().unwrap(), None)
        .await;
    assert_eq!(off.status, 400, "{}", off.body);
    assert_eq!(off.json()["error"], "invalid_grant");

    s.tenant_values(&[(URL_CLIENTS_ALLOWED_HOSTS, json!(["other.example.test"]))])
        .await;
    let outside = s
        .refresh_body(URL_CLIENT, second["refresh_token"].as_str().unwrap(), None)
        .await;
    assert_eq!(outside.status, 400, "{}", outside.body);
    assert_eq!(outside.json()["error"], "invalid_grant");
    let reasons: Vec<_> = s
        .url_grants(ada.user_id)
        .await
        .into_iter()
        .map(|(_, _, reason)| reason)
        .collect();
    assert_eq!(
        reasons,
        [
            Some("client-not-allowed".to_owned()),
            Some("client-not-allowed".to_owned())
        ]
    );
}

/// C13: a refresh after the route is gone revokes the family `resource-gone`.
#[sqlx::test(migrations = false)]
async fn refresh_without_the_route_revokes_resource_gone(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let answer = s.url_tokens(&mut jar).await;
    s.h.core.remove_resources(s.tenant);
    let refused = s
        .refresh_body(URL_CLIENT, answer["refresh_token"].as_str().unwrap(), None)
        .await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_grant");
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["resource-gone"]);
}

/// C13: core down at a refresh is `temporarily_unavailable` and revokes nothing.
#[sqlx::test(migrations = false)]
async fn refresh_core_down_revokes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let answer = s.url_tokens(&mut jar).await;
    s.h.core.fail_resources(true);
    let refused = s
        .refresh_body(URL_CLIENT, answer["refresh_token"].as_str().unwrap(), None)
        .await;
    assert_eq!(refused.status, 503, "{}", refused.body);
    assert!(s.revoke_reasons(ada.user_id).await.is_empty());
    s.h.core.fail_resources(false);
    let again = s
        .refresh_body(URL_CLIENT, answer["refresh_token"].as_str().unwrap(), None)
        .await;
    assert_eq!(again.status, 200, "{}", again.body);
}

/// C13: the grant records the browser session it came from, and ends with it.
#[sqlx::test(migrations = false)]
async fn grant_is_browser_session_bound(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    let mut jar = Jar::default();
    let (platform, _) = s.tokens(&mut jar, EMAIL).await;
    s.url_tokens(&mut jar).await;
    let grants = s.url_grants(ada.user_id).await;
    assert!(grants[0].1.is_some(), "the session is recorded");
    let hint = platform["id_token"].as_str().unwrap().to_owned();
    let signed_out = s.end_session(&mut jar, "POST", &[("id_token_hint", &hint)]).await;
    assert!(signed_out.status < 400, "{} {}", signed_out.status, signed_out.body);
    let grants = s.url_grants(ada.user_id).await;
    assert!(grants[0].2.is_some(), "ended with the session: {grants:?}");
}

/// C13: past the cap of live grants per URL client, the oldest is revoked `grant-limit`.
#[sqlx::test(migrations = false)]
async fn grant_cap_revokes_the_oldest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![(RESOURCE_MAX_LIVE_GRANTS, json!(2))]).await;
    for _ in 0..3 {
        s.url_tokens(&mut s.signed_in(EMAIL).await).await;
    }
    let reasons: Vec<_> = s
        .url_grants(ada.user_id)
        .await
        .into_iter()
        .map(|(_, _, reason)| reason)
        .collect();
    assert_eq!(reasons, [Some("grant-limit".to_owned()), None, None]);
}

/// C13: `POST I/oauth2/revoke` takes a URL client's `client_id` as a public client's.
#[sqlx::test(migrations = false)]
async fn revoke_takes_url_client(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (s, ada) = url_stack(pool, connect, vec![]).await;
    let mut jar = s.signed_in(EMAIL).await;
    let answer = s.url_tokens(&mut jar).await;
    let revoked = s
        .revoke_with(
            &[
                ("token", answer["refresh_token"].as_str().unwrap()),
                ("client_id", URL_CLIENT),
            ],
            &[],
        )
        .await;
    assert_eq!(revoked.status, 200, "{}", revoked.body);
    assert_eq!(s.live_grants_of(ada.user_id, URL_CLIENT).await, 0);
}
