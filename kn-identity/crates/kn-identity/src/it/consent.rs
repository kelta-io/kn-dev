//! kn-dev spec p5/09 over a migrated database and the served routes: the consent step on every
//! code path (C3, C4), the consent request and its page (C5, C6), the decision (C8), the token
//! endpoint's re-check (C9), the table (C10), the user's consents (C11, C12) and the deletes of
//! the reconcile and the user rule (C12).

use super::*;
use crate::connected_apps::registry::{self, tests::app as app_row};
use crate::consent::{ConsentRequest, request_key};
use crate::core_client::ConnectedApp;
use crate::it::password::hidden;
use crate::store::kv::Bucket;

const JSON_API: &str = "application/vnd.api+json";
pub(crate) const APP: &str = "kca_0123456789abcdefghjkmnpqrs";
const OTHER_APP: &str = "kca_0123456789abcdefghjkmnpqrt";
pub(crate) const APP_REDIRECT: &str = "https://app.example.test/callback";
const EMAIL: &str = "ada@example.test";

/// A public web app (an `https` redirect URI, so a stored consent is remembered) of the stack's
/// tenant that asks for consent, with refresh tokens, loaded into the registry.
pub(crate) async fn web_app(s: &Stack, client: &str) -> ConnectedApp {
    let mut app = app_row(s.tenant, client);
    app.client_type = crate::clients::ClientType::Public;
    app.grant_types = vec!["authorization_code".into(), "refresh_token".into()];
    app.redirect_uris = vec![APP_REDIRECT.into()];
    app.scopes = vec!["openid".into(), "profile".into(), "email".into(), "api".into()];
    app.principal_id = None;
    s.h.app(app.clone()).await;
    app
}

/// The authorization path of `client` for `scope`, with `extra` parameters.
fn app_path(client: &str, scope: &str, extra: &[(&str, &str)]) -> String {
    let mut pairs = vec![
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", APP_REDIRECT),
        ("scope", scope),
        ("state", "s1"),
        ("nonce", "n1"),
        ("code_challenge", CHALLENGE),
        ("code_challenge_method", "S256"),
    ];
    pairs.extend_from_slice(extra);
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    format!("/{SLUG}/oauth2/authorize?{query}")
}

/// The consent request id of a `Location` to the consent page, else `None`.
pub(crate) fn request_of(answer: &Answer) -> Option<String> {
    let location = answer.location();
    let path = location.strip_prefix(ISSUER_BASE)?;
    path.starts_with(&format!("/{SLUG}/consent?"))
        .then(|| answer.location_query().get("request").cloned())
        .flatten()
}

/// The `code` of a `Location` to the app's redirect URI, else `None`.
fn code_of(answer: &Answer) -> Option<String> {
    answer
        .location()
        .starts_with(APP_REDIRECT)
        .then(|| answer.location_query().get("code").cloned())
        .flatten()
}

impl Stack {
    /// `GET authorize` of `client` with the jar's cookies.
    async fn app_authorize(&self, jar: &mut Jar, client: &str, scope: &str, extra: &[(&str, &str)]) -> Answer {
        let answer = self
            .send(
                "GET",
                &app_path(client, scope, extra),
                None,
                &[("cookie", jar.header())],
                None,
            )
            .await;
        jar.take(&answer);
        answer
    }

    /// Authorize `client`, then the sign-in form: the form post's answer.
    pub(crate) async fn app_sign_in(
        &self,
        jar: &mut Jar,
        email: &str,
        client: &str,
        scope: &str,
        extra: &[(&str, &str)],
    ) -> Answer {
        let answer = self.app_authorize(jar, client, scope, extra).await;
        assert_eq!(answer.status, 302, "{}", answer.body);
        let auth_request = answer.location_query()["auth_request"].clone();
        let posted = self
            .form(
                &format!("/{SLUG}/login"),
                jar,
                &[
                    ("auth_request", &auth_request),
                    ("authorize_url", &app_path(client, scope, extra)),
                    ("username", email),
                    ("password", PASSWORD),
                ],
            )
            .await;
        jar.take(&posted);
        posted
    }

    /// `GET I/consent?request=<id>` with the jar's cookies.
    pub(crate) async fn consent_page(&self, jar: &Jar, request: &str) -> Answer {
        self.send(
            "GET",
            &format!("/{SLUG}/consent?request={request}"),
            None,
            &[("cookie", jar.header())],
            None,
        )
        .await
    }

    /// `POST I/consent` from the page (`Origin` the issuer's).
    pub(crate) async fn decide(&self, jar: &Jar, request: &str, decision: &str) -> Answer {
        self.decide_with(jar, request, decision, &[("origin", ISSUER_BASE.to_owned())])
            .await
    }

    async fn decide_with(&self, jar: &Jar, request: &str, decision: &str, headers: &[(&str, String)]) -> Answer {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([("request", request), ("decision", decision)])
            .finish();
        let mut all = vec![("cookie", jar.header())];
        all.extend_from_slice(headers);
        self.send(
            "POST",
            &format!("/{SLUG}/consent"),
            None,
            &all,
            Some(("application/x-www-form-urlencoded", body)),
        )
        .await
    }

    /// A signed-in browser of `email` (a platform client's sign-in: it never asks).
    pub(crate) async fn signed_in(&self, email: &str) -> Jar {
        let mut jar = Jar::default();
        self.code(&mut jar, email).await;
        jar
    }

    /// The signed-in browser authorizes `client`, approves and gets a code.
    async fn approve(&self, jar: &mut Jar, client: &str, scope: &str) -> String {
        let asked = self.app_authorize(jar, client, scope, &[]).await;
        let request = request_of(&asked).unwrap_or_else(|| panic!("no consent page: {}", asked.location()));
        let approved = self.decide(jar, &request, "approve").await;
        assert_eq!(approved.status, 303, "{}", approved.body);
        code_of(&approved).unwrap_or_else(|| panic!("no code: {}", approved.location()))
    }

    /// Redeems `code` of the public app `client`.
    async fn redeem_app(&self, client: &str, code: &str) -> Answer {
        self.form(
            &format!("/{SLUG}/oauth2/token"),
            &Jar::default(),
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", APP_REDIRECT),
                ("client_id", client),
                ("code_verifier", VERIFIER),
            ],
        )
        .await
    }

    /// `user`'s stored consents: client id and scopes, by client id.
    pub(crate) async fn consents(&self, user: Uuid) -> Vec<(String, Vec<String>)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as("SELECT client_id, scopes FROM identity.app_consent WHERE user_id = $1 ORDER BY client_id")
            .bind(user)
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }

    /// `user`'s live grants of `client`.
    pub(crate) async fn live_grants_of(&self, user: Uuid, client: &str) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT count(*) FROM identity.grant WHERE user_id = $1 AND client_id = $2 AND revoked_at IS NULL",
        )
        .bind(user)
        .bind(client)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }

    pub(crate) async fn consent_api(&self, method: &str, user: Uuid, path: &str) -> Answer {
        self.send(
            method,
            &format!("/{SLUG}{path}"),
            Some(user),
            &[("accept", JSON_API.to_owned())],
            None,
        )
        .await
    }

    /// The stored consent request of `id`.
    pub(crate) async fn stored_request(&self, id: &str) -> Option<ConsentRequest> {
        self.h
            .state
            .kv
            .read::<ConsentRequest>(Bucket::Pending, &request_key(id), self.h.state.clock.now())
            .await
            .unwrap()
            .map(|r| r.value)
    }
}

/// Whether `answer` is spec p1/09a's sign-in error page with no form.
fn refused_page(answer: &Answer) -> bool {
    answer.status == 400 && !answer.body.contains(r#"name="decision""#)
}

/// C3: every path that ends in a code reaches the step: the authorization endpoint's session
/// branch, the password form and the forced change ask before any code. Federation and MFA end
/// in `finish_sign_in`, which calls the step; a magic link resumes the authorization request; and
/// nothing outside `consent` writes `Bucket::Codes`.
#[sqlx::test(migrations = false)]
async fn every_code_path_passes_the_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;

    // The password form.
    let mut fresh = Jar::default();
    let posted = s.app_sign_in(&mut fresh, EMAIL, APP, "openid", &[]).await;
    assert_eq!(posted.status, 303, "{}", posted.body);
    assert!(request_of(&posted).is_some(), "{}", posted.location());
    assert!(code_of(&posted).is_none());

    // The session branch.
    let mut jar = s.signed_in(EMAIL).await;
    let asked = s.app_authorize(&mut jar, APP, "openid", &[]).await;
    assert!(request_of(&asked).is_some(), "{}", asked.location());

    // The forced change.
    let flagged = "flagged@example.test";
    s.flagged_user(flagged, PASSWORD).await;
    let mut forced = Jar::default();
    let form = s.app_sign_in(&mut forced, flagged, APP, "openid", &[]).await;
    assert_eq!(form.status, 200, "{}", form.body);
    let ticket = hidden(&form.body, "change_request");
    let changed = s
        .form(
            &format!("/{SLUG}/change-password"),
            &forced,
            &[
                ("change_request", &ticket),
                ("authorize_url", &app_path(APP, "openid", &[])),
                ("currentPassword", PASSWORD),
                ("newPassword", NEW_PASSWORD),
                ("confirmPassword", NEW_PASSWORD),
            ],
        )
        .await;
    assert_eq!(changed.status, 303, "{}", changed.body);
    assert!(request_of(&changed).is_some(), "{}", changed.location());

    // The rest end in the step by construction.
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for (file, call) in [
        ("mfa/flow.rs", "finish_sign_in("),
        ("federation/flow.rs", "finish_sign_in("),
        ("password/forced.rs", "finish_sign_in("),
        ("oidc/signin.rs", "crate::consent::step("),
        ("oidc/authorize.rs", "crate::consent::step("),
    ] {
        let text = std::fs::read_to_string(src.join(file)).unwrap();
        assert!(text.contains(call), "{file} calls {call}");
    }
    let mut writers = Vec::new();
    let mut stack = vec![src.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if !path.ends_with("it") {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                // Production code only: a test module may seed a code.
                let production = text.split("#[cfg(test)]").next().unwrap_or_default();
                if production.contains(".create(Bucket::Codes") {
                    writers.push(path.strip_prefix(&src).unwrap().display().to_string());
                }
            }
        }
    }
    assert_eq!(writers, ["consent.rs"], "only the step writes a code");
}

/// C3: `prompt=consent` survives the sign-in form: a user who consented is asked again, and the
/// approval is `prompted`.
#[sqlx::test(migrations = false)]
async fn prompt_consent_survives_sign_in(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    s.approve(&mut jar, APP, "openid").await;
    assert_eq!(s.consents(ada.user_id).await.len(), 1);

    let mut fresh = Jar::default();
    let posted = s
        .app_sign_in(&mut fresh, EMAIL, APP, "openid", &[("prompt", "consent")])
        .await;
    let request = request_of(&posted).unwrap_or_else(|| panic!("not asked: {}", posted.location()));
    assert!(s.stored_request(&request).await.unwrap().prompted);
    let approved = s.decide(&fresh, &request, "approve").await;
    assert!(code_of(&approved).is_some(), "{}", approved.location());

    // Without `prompt=consent` the stored consent asks nothing.
    let mut again = Jar::default();
    let posted = s.app_sign_in(&mut again, EMAIL, APP, "openid", &[]).await;
    assert!(code_of(&posted).is_some(), "{}", posted.location());
}

/// C4: `prompt=none` with a step that would ask answers `consent_required` with `state` and
/// `iss`, and stores no request.
#[sqlx::test(migrations = false)]
async fn prompt_none_answers_consent_required(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let answer = s.app_authorize(&mut jar, APP, "openid", &[("prompt", "none")]).await;
    assert!(answer.location().starts_with(APP_REDIRECT), "{}", answer.location());
    let query = answer.location_query();
    assert_eq!(query["error"], "consent_required");
    assert_eq!(query["state"], "s1");
    assert_eq!(query["iss"], format!("{ISSUER_BASE}/{SLUG}"));
    assert!(!query.contains_key("code"));
    let keys = s.h.state.kv.keys(Bucket::Pending, "c.>").await.unwrap();
    assert!(keys.is_empty(), "{keys:?}");
}

/// C6: the page answers only this browser's session, with the app, the redirect URI and the
/// scopes as the request has them, and `max_age` still holding; each failed check is the `400`
/// page with no form.
#[sqlx::test(migrations = false)]
async fn page_needs_binding_session_and_app(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    s.user_with_password("bob@example.test", PASSWORD).await;
    let app = web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid api", &[]).await).unwrap();
    let page = s.consent_page(&jar, &request).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains(r#"name="decision""#));

    assert!(
        refused_page(&s.consent_page(&Jar::default(), &request).await),
        "no cookie"
    );
    let same_user = s.signed_in(EMAIL).await;
    assert!(
        refused_page(&s.consent_page(&same_user, &request).await),
        "another session of the user"
    );
    let bob = s.signed_in("bob@example.test").await;
    assert!(refused_page(&s.consent_page(&bob, &request).await), "another user");

    let mut moved = app.clone();
    moved.redirect_uris = vec!["https://app.example.test/other".into()];
    s.h.app(moved).await;
    assert!(
        refused_page(&s.consent_page(&jar, &request).await),
        "a removed redirect URI"
    );
    let mut narrowed = app.clone();
    narrowed.scopes = vec!["openid".into()];
    s.h.app(narrowed).await;
    assert!(refused_page(&s.consent_page(&jar, &request).await), "a narrowed scope");
    s.h.app(app.clone()).await;
    assert_eq!(s.consent_page(&jar, &request).await.status, 200, "the request stays");

    let aged = request_of(&s.app_authorize(&mut jar, APP, "openid", &[("max_age", "60")]).await).unwrap();
    assert_eq!(s.consent_page(&jar, &aged).await.status, 200);
    s.h.clock.advance(Duration::from_secs(120));
    assert!(refused_page(&s.consent_page(&jar, &aged).await), "max_age passed");
}

/// C5: the request's binding is the session cookie set on the sign-in completion's `303`, never
/// the pending cookie; it holds no code or token.
#[sqlx::test(migrations = false)]
async fn binding_is_the_session_cookie_set_at_completion(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = Jar::default();
    let posted = s.app_sign_in(&mut jar, EMAIL, APP, "openid", &[]).await;
    let request = request_of(&posted).unwrap();
    let cookie = jar.session().unwrap();
    let stored = s.stored_request(&request).await.unwrap();
    assert_eq!(stored.binding, crate::session::binding(&cookie));
    for value in jar.0.values().filter(|v| **v != cookie) {
        assert_ne!(stored.binding, crate::session::binding(value), "not the pending cookie");
    }
    let text = serde_json::to_string(&stored).unwrap();
    assert!(!text.contains("\"code\""), "{text}");
    assert_eq!(s.consent_page(&jar, &request).await.status, 200);
}

/// C5, C6: a request past `identity.authorize.pending-ttl-seconds` is the `400` page.
#[sqlx::test(migrations = false)]
async fn expired_request_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid", &[]).await).unwrap();
    let ttl = s.h.state.settings.platform().pending_ttl();
    s.h.clock.advance(ttl + Duration::from_secs(1));
    assert!(refused_page(&s.consent_page(&jar, &request).await));
    assert!(refused_page(&s.decide(&jar, &request, "approve").await));
}

/// C8 (4): approve upserts the row and stages `consent.granted` before the code; the code
/// redeems.
#[sqlx::test(migrations = false)]
async fn approve_writes_before_the_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid api", &[]).await).unwrap();
    assert!(s.consents(ada.user_id).await.is_empty(), "nothing before the decision");
    let approved = s.decide(&jar, &request, "approve").await;
    assert_eq!(approved.status, 303);
    let query = approved.location_query();
    assert_eq!(query["state"], "s1");
    assert_eq!(query["iss"], format!("{ISSUER_BASE}/{SLUG}"));
    assert_eq!(
        s.consents(ada.user_id).await,
        [(APP.to_owned(), vec!["openid".to_owned(), "api".to_owned()])]
    );
    let granted = crate::audit::it::named(&s, crate::consent::audit::GRANTED).await;
    assert_eq!(granted.len(), 1, "{granted:?}");
    let redeemed = s.redeem_app(APP, &query["code"]).await;
    assert_eq!(redeemed.status, 200, "{}", redeemed.body);
}

/// C8 (3): two posts of one request give one code; the second is the `400` page.
#[sqlx::test(migrations = false)]
async fn double_post_gives_one_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid", &[]).await).unwrap();
    let (a, b) = tokio::join!(s.decide(&jar, &request, "approve"), s.decide(&jar, &request, "approve"));
    let codes = [&a, &b].iter().filter(|x| code_of(x).is_some()).count();
    assert_eq!(codes, 1, "{} {}", a.status, b.status);
    assert!(refused_page(if code_of(&a).is_some() { &b } else { &a }));
    assert!(refused_page(&s.decide(&jar, &request, "deny").await), "taken");
}

/// C8 (4): a user who ended after the page gets no code and no row.
#[sqlx::test(migrations = false)]
async fn ended_user_gets_no_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid", &[]).await).unwrap();
    s.h.core.remove_principal(s.tenant, ada.user_id);
    let answer = s.decide(&jar, &request, "approve").await;
    assert!(refused_page(&answer), "{} {}", answer.status, answer.body);
    assert!(s.consents(ada.user_id).await.is_empty());
}

/// C8 (4): deny stores nothing and answers `access_denied` with `state` and `iss`; it is audited.
#[sqlx::test(migrations = false)]
async fn deny_stores_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid", &[]).await).unwrap();
    let denied = s.decide(&jar, &request, "deny").await;
    assert_eq!(denied.status, 303);
    assert!(denied.location().starts_with(APP_REDIRECT));
    let query = denied.location_query();
    assert_eq!(query["error"], "access_denied");
    assert_eq!(query["state"], "s1");
    assert_eq!(query["iss"], format!("{ISSUER_BASE}/{SLUG}"));
    assert!(!query.contains_key("code"));
    assert!(s.consents(ada.user_id).await.is_empty());
    assert_eq!(
        crate::audit::it::named(&s, crate::consent::audit::DENIED).await.len(),
        1
    );
}

/// C8: a decision other than `approve` or `deny` is the `400` page and keeps the request.
#[sqlx::test(migrations = false)]
async fn unknown_decision_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid", &[]).await).unwrap();
    for decision in ["", "yes", "APPROVE"] {
        assert!(refused_page(&s.decide(&jar, &request, decision).await), "{decision}");
    }
    assert!(code_of(&s.decide(&jar, &request, "approve").await).is_some());
}

/// C8 (1): only a post from the page counts: `Sec-Fetch-Site: same-origin`, or without it an
/// `Origin` equal to the issuer's. `same-site`, `cross-site`, `none`, `Origin: null`, another
/// origin and neither header are refused, and the request stays.
#[sqlx::test(migrations = false)]
async fn cross_origin_post_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid", &[]).await).unwrap();
    let cases: [&[(&str, String)]; 7] = [
        &[
            ("sec-fetch-site", "same-site".to_owned()),
            ("origin", ISSUER_BASE.to_owned()),
        ],
        &[("sec-fetch-site", "cross-site".to_owned())],
        &[("sec-fetch-site", "none".to_owned())],
        &[("origin", "null".to_owned())],
        &[("origin", "https://evil.example.test".to_owned())],
        &[("origin", "https://sub.auth.example.test".to_owned())],
        &[],
    ];
    for headers in cases {
        let answer = s.decide_with(&jar, &request, "approve", headers).await;
        assert!(refused_page(&answer), "{headers:?}: {}", answer.status);
    }
    let approved = s
        .decide_with(
            &jar,
            &request,
            "approve",
            &[("sec-fetch-site", "same-origin".to_owned())],
        )
        .await;
    assert!(code_of(&approved).is_some(), "{}", approved.location());
}

/// C8 (2): a post that fails a check (another browser's) leaves the request for its own browser.
#[sqlx::test(migrations = false)]
async fn refused_post_keeps_the_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    s.user_with_password("bob@example.test", PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid", &[]).await).unwrap();
    let bob = s.signed_in("bob@example.test").await;
    for decision in ["approve", "deny"] {
        assert!(refused_page(&s.decide(&bob, &request, decision).await));
        assert!(refused_page(&s.decide(&Jar::default(), &request, decision).await));
    }
    assert!(s.stored_request(&request).await.is_some());
    assert!(code_of(&s.decide(&jar, &request, "approve").await).is_some());
}

/// C9: redemption reads the consent under the user lock: a withdrawal that commits while the
/// redemption waits on the lock makes the code `invalid_grant`.
#[sqlx::test(migrations = false)]
async fn redemption_rechecks_under_the_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let code = s.approve(&mut jar, APP, "openid").await;
    let mut holder = s.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(sql::user_lock_key(s.tenant, ada.user_id))
        .execute(&mut holder)
        .await
        .unwrap();
    let withdraw = async {
        s.wait_for_lock_waiters(1).await;
        sqlx::query("DELETE FROM identity.app_consent WHERE user_id = $1")
            .bind(ada.user_id)
            .execute(&mut holder)
            .await
            .unwrap();
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let (redeemed, ()) = tokio::join!(s.redeem_app(APP, &code), withdraw);
    assert_eq!(redeemed.status, 400, "{}", redeemed.body);
    assert!(redeemed.body.contains("invalid_grant"), "{}", redeemed.body);
    assert_eq!(s.live_grants_of(ada.user_id, APP).await, 0);
}

/// C9: a refresh without a consent (the app turned `requireConsent` on after the grant) revokes
/// the grant (`consent-missing`) and answers `invalid_grant`.
#[sqlx::test(migrations = false)]
async fn refresh_without_consent_revokes_consent_missing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    let app = web_app(&s, APP).await;
    let mut off = app.clone();
    off.require_consent = false;
    s.h.app(off).await;
    let seeded = s.seed_grant(&ada, APP, None).await;
    let refreshed = s.refresh_body(APP, &seeded.refresh.unwrap(), None).await;
    assert_eq!(refreshed.status, 200, "{}", refreshed.body);
    let next = refreshed.json()["refresh_token"].as_str().unwrap().to_owned();

    s.h.app(app).await;
    let refused = s.refresh_body(APP, &next, None).await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    assert!(refused.body.contains("invalid_grant"), "{}", refused.body);
    assert_eq!(s.revoke_reasons(ada.user_id).await, ["consent-missing"]);
    assert!(
        s.marker_subjects()
            .await
            .iter()
            .any(|m| m.contains(&seeded.jti.to_string())),
        "the edge's marker"
    );
}

/// C9, C12: a redemption and a withdrawal racing on the user lock never leave a live grant.
#[sqlx::test(migrations = false)]
async fn withdraw_racing_a_redemption_never_leaves_a_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    for _ in 0..3 {
        let code = s.approve(&mut jar, APP, "openid").await;
        let id: Uuid = {
            let mut admin = s.tdb.admin().await;
            sqlx::query_scalar("SELECT id FROM identity.app_consent WHERE user_id = $1")
                .bind(ada.user_id)
                .fetch_one(&mut admin)
                .await
                .unwrap()
        };
        let path = format!("/app-consents/{id}");
        let (redeemed, withdrawn) = tokio::join!(s.redeem_app(APP, &code), s.consent_api("DELETE", ada.user_id, &path));
        assert_eq!(withdrawn.status, 204, "{}", withdrawn.body);
        assert!(matches!(redeemed.status, 200 | 400), "{}", redeemed.body);
        assert_eq!(
            s.live_grants_of(ada.user_id, APP).await,
            0,
            "redeemed {}",
            redeemed.status
        );
    }
}

/// C10: RLS is forced on the table, and its `CHECK` refuses an unknown, a repeated or no scope.
#[sqlx::test(migrations = false)]
async fn rls_forced_and_scopes_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    let mut admin = s.tdb.admin().await;
    let (rls, forced): (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE oid = 'identity.app_consent'::regclass",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert!(rls && forced);
    let (tenant, user, tdb) = (s.tenant, ada.user_id, &s.tdb);
    let insert = move |scopes: Vec<&'static str>| async move {
        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO identity.app_consent (id, tenant_id, user_id, client_id, scopes, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, now(), now())",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(user)
        .bind(format!("kca_{}", Uuid::now_v7().simple()))
        .bind(scopes)
        .execute(&mut admin)
        .await
    };
    assert!(insert(vec!["openid", "api"]).await.is_ok());
    for bad in [
        vec![],
        vec!["admin"],
        vec!["openid", "openid"],
        vec!["openid", "profile", "email", "api", "x"],
    ] {
        assert!(insert(bad.clone()).await.is_err(), "{bad:?}");
    }
    // Another tenant's transaction sees none of this tenant's rows.
    let other = s.h.tenant("beta").await;
    let mut tx =
        s.h.state
            .db
            .begin_tenant(
                &crate::store::scope(TenantId::from_uuid(other).unwrap()),
                kn_db::NodeBinding::root("test"),
            )
            .await
            .unwrap();
    assert!(sql::consent::of(&mut tx, ada.user_id, APP).await.unwrap().is_none());
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM identity.app_consent")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(seen, 0);
}

/// C10: an upsert keeps the row's id and `granted_at`, unions the scopes and names those it
/// added.
#[sqlx::test(migrations = false)]
async fn upsert_unions_scopes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    let user = ada.user_id;
    let s = &s;
    let upsert = move |scope: Vec<String>| async move {
        let mut tx =
            s.h.state
                .db
                .begin_tenant(&crate::store::scope(s.tenant_id()), kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let lock = sql::lock_user(&mut tx, user).await.unwrap();
        let approval = sql::consent::Approval {
            scopes: &scope,
            resources: &[],
            client_name: None,
        };
        let (row, added, _) = sql::consent::upsert(&mut tx, &lock, APP, approval).await.unwrap();
        tx.commit().await.unwrap();
        (row, added)
    };
    let (first, added) = upsert(vec!["openid".into(), "api".into()]).await;
    assert_eq!(added, ["openid", "api"]);
    let (second, added) = upsert(vec!["email".into(), "openid".into()]).await;
    assert_eq!(added, ["email"]);
    assert_eq!(second.id, first.id);
    assert_eq!(second.granted_at, first.granted_at);
    let mut scopes = second.scopes.clone();
    scopes.sort();
    assert_eq!(scopes, ["api", "email", "openid"]);
    let (third, added) = upsert(vec!["openid".into()]).await;
    assert!(added.is_empty());
    assert!(third.updated_at >= second.updated_at);
}

/// C10, C16: the migrated reason check admits `consent-withdrawn` and `consent-missing` and
/// still refuses an unknown reason.
#[sqlx::test(migrations = false)]
async fn migrate_reason_check_admits_consent_reasons(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut admin = s.tdb.admin().await;
    for (reason, ok) in [
        ("consent-withdrawn", true),
        ("consent-missing", true),
        ("consent-gone", false),
    ] {
        let seeded = s.seed_grant(&ada, APP, None).await;
        let done = sqlx::query("UPDATE identity.grant SET revoked_at = now(), revoke_reason = $1 WHERE id = $2")
            .bind(reason)
            .bind(seeded.grant)
            .execute(&mut admin)
            .await;
        assert_eq!(done.is_ok(), ok, "{reason}");
    }
}

/// C11: the caller's own consents, newest first, by cursor pages; `links.next` is null on the
/// last page; a row of an app the registry does not know is not listed.
#[sqlx::test(migrations = false)]
async fn list_is_own_paged_and_newest_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let clients = [APP, OTHER_APP, "kca_0123456789abcdefghjkmnpqrv"];
    for client in clients {
        web_app(&s, client).await;
    }
    let mut jar = s.signed_in(EMAIL).await;
    for client in clients {
        s.approve(&mut jar, client, "openid").await;
    }
    let mut bobs = s.signed_in("bob@example.test").await;
    s.approve(&mut bobs, APP, "openid").await;

    let first = s.consent_api("GET", ada.user_id, "/app-consents?page[size]=2").await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert_eq!(first.headers["cache-control"], "no-store");
    let doc = first.json();
    let ids: Vec<&str> = doc["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["attributes"]["clientId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [clients[2], clients[1]], "newest first");
    assert_eq!(doc["meta"]["page"]["size"], 2);
    let next = doc["links"]["next"].as_str().unwrap();
    let after = url::Url::parse(next)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "page[after]")
        .unwrap()
        .1
        .into_owned();
    let second = s
        .consent_api(
            "GET",
            ada.user_id,
            &format!("/app-consents?page[size]=2&page[after]={after}"),
        )
        .await
        .json();
    let rest: Vec<&str> = second["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["attributes"]["clientId"].as_str().unwrap())
        .collect();
    assert_eq!(rest, [clients[0]]);
    assert!(second["links"]["next"].is_null());

    let bob_list = s.consent_api("GET", bob.user_id, "/app-consents").await.json();
    assert_eq!(bob_list["data"].as_array().unwrap().len(), 1, "only their own");

    s.h.core.remove_app(s.tenant, clients[2]);
    s.h.reload_apps().await;
    let without = s.consent_api("GET", ada.user_id, "/app-consents").await.json();
    assert_eq!(
        without["data"].as_array().unwrap().len(),
        2,
        "an unknown app is not listed"
    );
}

/// C11, C12: only a user's code-flow token reads or withdraws: a PAT and an app's user token are
/// `403`, no caller `401`; nothing is withdrawn.
#[sqlx::test(migrations = false)]
async fn caller_must_be_code_flow(pool: PgPoolOptions, connect: PgConnectOptions) {
    use kn_service::assertion::Amr;
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    s.approve(&mut jar, APP, "openid").await;
    let id = s.consent_api("GET", ada.user_id, "/app-consents").await.json()["data"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let call = |method: &'static str, path: String, assertion: String| {
        let request = s
            .http
            .request(method.parse().unwrap(), format!("http://{}{path}", s.served.addr))
            .header("kn-assertion", assertion)
            .header("accept", JSON_API);
        async move { request.send().await.unwrap().status().as_u16() }
    };
    for (method, path) in [
        ("GET", format!("/{SLUG}/app-consents")),
        ("GET", format!("/{SLUG}/app-consents/{id}")),
        ("DELETE", format!("/{SLUG}/app-consents/{id}")),
    ] {
        for amr in [Amr::Pat, Amr::App] {
            let assertion =
                s.h.signer
                    .for_request_as(crate::AUDIENCE, s.tenant, ada.user_id, amr, method, &path);
            assert_eq!(
                call(method, path.clone(), assertion).await,
                403,
                "{amr:?} {method} {path}"
            );
        }
        let anonymous = s.h.assertion(s.tenant, None, method, &path);
        assert_eq!(call(method, path.clone(), anonymous).await, 401, "{method} {path}");
    }
    assert_eq!(s.consents(ada.user_id).await.len(), 1, "nothing withdrawn");
}

/// C11, C12: another user's consent and another tenant's are `404` to read and to withdraw.
#[sqlx::test(migrations = false)]
async fn other_user_and_tenant_are_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    s.approve(&mut jar, APP, "openid").await;
    let id = s.consent_api("GET", ada.user_id, "/app-consents").await.json()["data"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for method in ["GET", "DELETE"] {
        let path = format!("/app-consents/{id}");
        assert_eq!(s.consent_api(method, bob.user_id, &path).await.status, 404, "{method}");
        let unknown = format!("/app-consents/{}", Uuid::now_v7());
        assert_eq!(s.consent_api(method, ada.user_id, &unknown).await.status, 404);
        assert_eq!(s.consent_api(method, ada.user_id, "/app-consents/x").await.status, 404);
    }
    let other = s.h.tenant("beta").await;
    let stranger = s.h.core.put_user(other, Uuid::now_v7(), "beta@example.test");
    for method in ["GET", "DELETE"] {
        let path = format!("/beta/app-consents/{id}");
        let assertion = s.h.assertion(other, Some(stranger.user_id), method, &path);
        let status = s
            .http
            .request(method.parse().unwrap(), format!("http://{}{path}", s.served.addr))
            .header("kn-assertion", assertion)
            .header("accept", JSON_API)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16();
        assert_eq!(status, 404, "{method}");
    }
    assert_eq!(s.consents(ada.user_id).await.len(), 1);
    let own = s.consent_api("GET", ada.user_id, &format!("/app-consents/{id}")).await;
    assert_eq!(own.status, 200, "{}", own.body);
    let linked = own.json()["data"]["relationships"]["connectedApp"]["data"].clone();
    assert_eq!(linked["type"], "connected-apps");
    // The app's wire id, the one core serves (kn-dev spec p8/06 R18a).
    let id = linked["id"].as_str().unwrap();
    assert!(crate::wire::stored(crate::wire::CONNECTED_APP, id).is_some(), "{id}");
}

/// C11: `sort=-updatedAt` is the one sort; another sort, `include` and `page[number]` are `400`;
/// `fields[app-consents]` is a sparse fieldset.
#[sqlx::test(migrations = false)]
async fn sort_include_and_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    s.approve(&mut jar, APP, "openid").await;
    let get = |path: &'static str| s.consent_api("GET", ada.user_id, path);
    assert_eq!(get("/app-consents?sort=-updatedAt").await.status, 200);
    for bad in [
        "/app-consents?sort=updatedAt",
        "/app-consents?sort=clientId",
        "/app-consents?include=connectedApp",
        "/app-consents?page[number]=2",
        "/app-consents?page[size]=0",
        "/app-consents?page[size]=101",
        "/app-consents?page[after]=nope",
    ] {
        let answer = get(bad).await;
        assert_eq!(answer.status, 400, "{bad}: {}", answer.body);
    }
    let sparse = get("/app-consents?fields[app-consents]=clientId").await.json();
    let attributes = sparse["data"][0]["attributes"].as_object().unwrap();
    assert_eq!(attributes.keys().collect::<Vec<_>>(), ["clientId"]);
}

/// C11: an app set inactive whose consents the reconcile has not deleted yet is still listed,
/// by the name the registry knows.
#[sqlx::test(migrations = false)]
async fn paused_app_is_still_listed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    let app = web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    s.approve(&mut jar, APP, "openid").await;
    let mut paused = app.clone();
    paused.active = false;
    s.h.app(paused).await;
    let listed = s.consent_api("GET", ada.user_id, "/app-consents").await.json();
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);
    assert_eq!(listed["data"][0]["attributes"]["appName"], "Acme sync");
}

/// C12: a withdrawal deletes the row and revokes that app's grants of the user
/// (`consent-withdrawn`, markers out), audits `consent.withdrawn`, and leaves the user's session
/// and another app's grants; a second delete is `404`, and the next authorization asks again.
#[sqlx::test(migrations = false)]
async fn withdraw_revokes_only_that_client(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    web_app(&s, OTHER_APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let code = s.approve(&mut jar, APP, "openid").await;
    assert_eq!(s.redeem_app(APP, &code).await.status, 200);
    let other = s.approve(&mut jar, OTHER_APP, "openid").await;
    assert_eq!(s.redeem_app(OTHER_APP, &other).await.status, 200);
    let session = s.session_key_of(ada.user_id, &jar);

    let listed = s.consent_api("GET", ada.user_id, "/app-consents").await.json();
    let id = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["attributes"]["clientId"] == APP)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let markers = s.marker_subjects().await.len();
    let withdrawn = s
        .consent_api("DELETE", ada.user_id, &format!("/app-consents/{id}"))
        .await;
    assert_eq!(withdrawn.status, 204, "{}", withdrawn.body);
    assert_eq!(s.live_grants_of(ada.user_id, APP).await, 0);
    assert_eq!(
        s.live_grants_of(ada.user_id, OTHER_APP).await,
        1,
        "another app's grant stays"
    );
    assert!(
        s.revoke_reasons(ada.user_id)
            .await
            .contains(&"consent-withdrawn".to_owned())
    );
    assert!(s.marker_subjects().await.len() > markers, "a marker for the edge");
    assert!(s.has_session(&session).await, "the user's session stays");
    let audited = crate::audit::it::named(&s, crate::consent::audit::WITHDRAWN).await;
    assert_eq!(audited.len(), 1);
    assert_eq!(audited[0]["payload"]["details"]["grantsRevoked"], 1);
    assert_eq!(
        s.consent_api("DELETE", ada.user_id, &format!("/app-consents/{id}"))
            .await
            .status,
        404
    );
    assert_eq!(
        s.consents(ada.user_id).await,
        [(OTHER_APP.to_owned(), vec!["openid".to_owned()])]
    );
    let asked = s.app_authorize(&mut jar, APP, "openid", &[]).await;
    assert!(request_of(&asked).is_some(), "asked again: {}", asked.location());
}

/// C12: the reconcile deletes an app's consents when it is set inactive and when it is deleted;
/// a reactivated app asks again.
#[sqlx::test(migrations = false)]
async fn app_delete_and_deactivate_delete_consents(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    let app = web_app(&s, APP).await;
    let other = web_app(&s, OTHER_APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    s.approve(&mut jar, APP, "openid").await;
    s.approve(&mut jar, OTHER_APP, "openid").await;

    let mut off = app.clone();
    off.active = false;
    s.h.app(off).await;
    let done = registry::reconcile(&s.h.state, s.tenant).await.unwrap();
    assert_eq!(done.consents_deleted, 1);
    assert_eq!(
        s.consents(ada.user_id).await,
        [(OTHER_APP.to_owned(), vec!["openid".to_owned()])]
    );
    s.h.app(app.clone()).await;
    let asked = s.app_authorize(&mut jar, APP, "openid", &[]).await;
    assert!(request_of(&asked).is_some(), "asked again: {}", asked.location());

    s.h.core.remove_app(s.tenant, &other.client_id);
    s.h.reload_apps().await;
    registry::reconcile(&s.h.state, s.tenant).await.unwrap();
    assert!(s.consents(ada.user_id).await.is_empty());
}

/// C12: a user who is gone loses their consents in the user rule's transaction.
#[sqlx::test(migrations = false)]
async fn gone_user_loses_consents(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password(EMAIL, PASSWORD).await;
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    s.approve(&mut jar, APP, "openid").await;
    let mut bobs = s.signed_in("bob@example.test").await;
    s.approve(&mut bobs, APP, "openid").await;
    s.h.core.remove_principal(s.tenant, ada.user_id);
    crate::sweeps::user_rule(&s.h.state, s.tenant_id(), ada.user_id)
        .await
        .unwrap();
    assert!(s.consents(ada.user_id).await.is_empty());
    assert_eq!(s.consents(bob.user_id).await.len(), 1, "another user's stay");
}

/// C5, secrets: the consent request id and the code it leads to reach no tracing event or span,
/// through the page, a refused post and the approval.
#[sqlx::test(migrations = false)]
async fn request_id_is_never_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tracing_subscriber::Layer as _;
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(
        captured
            .clone()
            .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
    );
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _guard = tracing::subscriber::set_default(subscriber);

    let s = stack(pool, connect).await;
    s.user_with_password(EMAIL, PASSWORD).await;
    web_app(&s, APP).await;
    let mut jar = s.signed_in(EMAIL).await;
    let request = request_of(&s.app_authorize(&mut jar, APP, "openid", &[]).await).unwrap();
    assert_eq!(s.consent_page(&jar, &request).await.status, 200);
    assert!(refused_page(&s.decide_with(&jar, &request, "approve", &[]).await));
    let approved = s.decide(&jar, &request, "approve").await;
    let code = code_of(&approved).unwrap();
    let lines = captured.0.lock().unwrap().clone();
    assert!(!lines.is_empty(), "tracing captured nothing");
    for value in [&request, &code] {
        assert!(!lines.iter().any(|l| l.contains(value.as_str())), "{value} logged");
    }
}

mod url_clients {
    //! kn-dev spec p8/07 C12: consent for a URL client and a resource.

    use super::*;
    use crate::it::oauth_resources::{
        OTHER_RESOURCE, RESOURCE, URL_CLIENT, URL_REDIRECT, code_at, consent_request, document, url_stack,
    };
    use crate::settings::URL_CLIENTS_ENABLED;

    /// `user`'s consent row of `client`: scopes, resources, client name.
    async fn row(s: &Stack, user: Uuid, client: &str) -> Option<(Vec<String>, Vec<String>, Option<String>)> {
        let mut admin = s.tdb.admin().await;
        sqlx::query_as(
            "SELECT scopes, resources, client_name FROM identity.app_consent WHERE user_id = $1 AND client_id = $2",
        )
        .bind(user)
        .bind(client)
        .fetch_optional(&mut admin)
        .await
        .unwrap()
    }

    /// A URL client always asks the first time, and the approval stores its name and the
    /// resource without a scope.
    #[sqlx::test(migrations = false)]
    async fn url_client_always_consents(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, ada) = url_stack(pool, connect, vec![]).await;
        let mut jar = s.signed_in(EMAIL).await;
        let asked = s
            .url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &[("resource", RESOURCE)])
            .await;
        let request = consent_request(&asked).unwrap_or_else(|| panic!("asked: {}", asked.location()));
        let page = s.consent_page(&jar, &request).await;
        assert_eq!(page.status, 200, "{}", page.body);
        assert!(page.body.contains("agent.example.test"), "the publisher's host");
        let approved = s.decide(&jar, &request, "approve").await;
        assert_eq!(approved.status, 303, "{}", approved.body);
        assert!(code_at(&approved, URL_REDIRECT).is_some());
        assert_eq!(approved.location_query()["state"], "s1");
        assert_eq!(
            row(&s, ada.user_id, URL_CLIENT).await,
            Some((vec![], vec![RESOURCE.to_owned()], Some("Acme Agent".to_owned())))
        );
    }

    /// Kn-dev spec p8/07 C15: each approval that adds a resource is its own `consent.granted`,
    /// never coalesced, and one that adds nothing is. Core's audit writer accepts them and the
    /// denial.
    #[sqlx::test(migrations = false)]
    async fn resource_decisions_fit_the_audit_catalog(pool: PgPoolOptions, connect: PgConnectOptions) {
        use crate::consent::audit::{DENIED, GRANTED};
        let (s, _) = url_stack(pool, connect, vec![]).await;
        s.h.core.add_resource(s.tenant, OTHER_RESOURCE, Uuid::now_v7());
        let mut jar = s.signed_in(EMAIL).await;
        for (resource, prompt, decision) in [
            (RESOURCE, "", "approve"),
            (OTHER_RESOURCE, "", "approve"),
            (RESOURCE, "consent", "approve"),
            (RESOURCE, "consent", "deny"),
        ] {
            let mut extra = vec![("resource", resource)];
            if !prompt.is_empty() {
                extra.push(("prompt", prompt));
            }
            let asked = s.url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &extra).await;
            let request = consent_request(&asked).unwrap_or_else(|| panic!("asked: {}", asked.location()));
            assert_eq!(s.decide(&jar, &request, decision).await.status, 303);
        }
        let schemas = kn_core::audit::DetailsSchemas::load().unwrap();
        let granted = crate::audit::it::named(&s, GRANTED).await;
        let denied = crate::audit::it::named(&s, DENIED).await;
        assert_eq!((granted.len(), denied.len()), (3, 1));
        for event in granted.iter().chain(&denied) {
            let details = &event["payload"]["details"];
            let event_type = event["eventType"].as_str().unwrap();
            assert!(schemas.accepts(event_type, details), "{event_type} {details}");
        }
        let mut seen: Vec<(String, bool)> = granted
            .iter()
            .map(|event| {
                let details = &event["payload"]["details"];
                assert_eq!(details["added"], json!([]));
                (
                    details["resource"].as_str().unwrap().to_owned(),
                    details.get("coalescing").is_some(),
                )
            })
            .collect();
        seen.sort();
        let mut expected = vec![
            (RESOURCE.to_owned(), false),
            (OTHER_RESOURCE.to_owned(), false),
            (RESOURCE.to_owned(), true),
        ];
        expected.sort();
        assert_eq!(seen, expected);
    }

    /// A resource not in the row asks; an approved one does not.
    #[sqlx::test(migrations = false)]
    async fn resource_not_approved_asks(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, _) = url_stack(pool, connect, vec![]).await;
        s.h.core.add_resource(s.tenant, OTHER_RESOURCE, Uuid::now_v7());
        let mut jar = s.signed_in(EMAIL).await;
        s.url_code(&mut jar, RESOURCE).await;
        let again = s
            .url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &[("resource", RESOURCE)])
            .await;
        assert!(
            code_at(&again, URL_REDIRECT).is_some(),
            "approved: {}",
            again.location()
        );
        let other = s
            .url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &[("resource", OTHER_RESOURCE)])
            .await;
        assert!(consent_request(&other).is_some(), "not approved: {}", other.location());
    }

    /// An approval adds the resource to the row's (a union).
    #[sqlx::test(migrations = false)]
    async fn approval_unions_resources(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, ada) = url_stack(pool, connect, vec![]).await;
        s.h.core.add_resource(s.tenant, OTHER_RESOURCE, Uuid::now_v7());
        let mut jar = s.signed_in(EMAIL).await;
        s.url_code(&mut jar, RESOURCE).await;
        s.url_code(&mut jar, OTHER_RESOURCE).await;
        let (_, mut resources, _) = row(&s, ada.user_id, URL_CLIENT).await.unwrap();
        resources.sort();
        assert_eq!(resources, [OTHER_RESOURCE, RESOURCE]);
    }

    /// A URL client whose redirect URI is loopback asks every time.
    #[sqlx::test(migrations = false)]
    async fn loopback_url_client_asks_every_time(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, _) = url_stack(pool, connect, vec![]).await;
        let client = "https://agent.example.test/oauth/loopback.json";
        let redirect = "http://127.0.0.1/callback";
        s.h.state.client_documents.seed(document(client, redirect));
        let mut jar = s.signed_in(EMAIL).await;
        let at = "http://127.0.0.1:49152/callback";
        for _ in 0..2 {
            let asked = s.url_authorize(&mut jar, client, at, &[("resource", RESOURCE)]).await;
            let request =
                consent_request(&asked).unwrap_or_else(|| panic!("asked: {} {}", asked.status, asked.location()));
            let approved = s.decide(&jar, &request, "approve").await;
            assert_eq!(approved.status, 303, "{}", approved.body);
            assert!(code_at(&approved, at).is_some(), "{}", approved.location());
        }
    }

    /// The consent request holds the document's snapshot, the resource and its title.
    #[sqlx::test(migrations = false)]
    async fn request_holds_the_document_snapshot(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, _) = url_stack(pool, connect, vec![]).await;
        let mut jar = s.signed_in(EMAIL).await;
        let asked = s
            .url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &[("resource", RESOURCE)])
            .await;
        let stored = s.stored_request(&consent_request(&asked).unwrap()).await.unwrap();
        assert_eq!(stored.grant.resource.as_deref(), Some(RESOURCE));
        let snapshot = stored.grant.url_client.expect("the snapshot");
        assert_eq!(snapshot.client_name, "Acme Agent");
        assert_eq!(snapshot.host, "agent.example.test");
        assert_eq!(snapshot.title, "Acme MCP");
        assert_eq!(stored.grant.redirect_uri, URL_REDIRECT);
    }

    /// The page's re-checks use the snapshot (no fetch) and re-check the setting and the
    /// resource.
    #[sqlx::test(migrations = false)]
    async fn rechecks_never_refetch(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, ada) = url_stack(pool, connect, vec![]).await;
        let mut jar = s.signed_in(EMAIL).await;
        let asked = s
            .url_authorize(&mut jar, URL_CLIENT, URL_REDIRECT, &[("resource", RESOURCE)])
            .await;
        let request = consent_request(&asked).unwrap();
        // The cache entry goes: a re-check that fetched would now fail.
        s.h.state
            .client_documents
            .seed(document("https://agent.example.test/x.json", URL_REDIRECT));
        assert_eq!(s.consent_page(&jar, &request).await.status, 200);
        assert_eq!(s.h.state.client_documents.fetches(), 0);
        s.tenant_values(&[(URL_CLIENTS_ENABLED, json!(false))]).await;
        let refused = s.decide(&jar, &request, "approve").await;
        assert!(refused_page(&refused), "{} {}", refused.status, refused.body);
        assert!(row(&s, ada.user_id, URL_CLIENT).await.is_none());
        assert_eq!(s.h.state.client_documents.fetches(), 0);
    }

    /// The user's list shows a URL client's row: its name, the URL, no connected app, the
    /// resources.
    #[sqlx::test(migrations = false)]
    async fn list_shows_url_clients(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, ada) = url_stack(pool, connect, vec![]).await;
        let mut jar = s.signed_in(EMAIL).await;
        s.url_code(&mut jar, RESOURCE).await;
        let listed = s.consent_api("GET", ada.user_id, "/app-consents").await;
        assert_eq!(listed.status, 200, "{}", listed.body);
        let body = listed.json();
        let rows = body["data"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{body}");
        let attributes = &rows[0]["attributes"];
        assert_eq!(attributes["clientId"], URL_CLIENT);
        assert_eq!(attributes["clientName"], "Acme Agent");
        assert_eq!(attributes["resources"], json!([RESOURCE]));
        assert_eq!(rows[0]["relationships"]["connectedApp"]["data"], Value::Null);
    }

    /// The consent re-check at redemption and at refresh includes the resource.
    #[sqlx::test(migrations = false)]
    async fn redemption_and_refresh_recheck_the_resource(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, ada) = url_stack(pool, connect, vec![]).await;
        let mut jar = s.signed_in(EMAIL).await;
        let code = s.url_code(&mut jar, RESOURCE).await;
        let drop_resource = || async {
            let mut admin = s.tdb.admin().await;
            sqlx::query("UPDATE identity.app_consent SET resources = '{}', scopes = '{openid}' WHERE user_id = $1")
                .bind(ada.user_id)
                .execute(&mut admin)
                .await
                .unwrap();
        };
        drop_resource().await;
        let refused = s.redeem_url(&code, &[]).await;
        assert_eq!(refused.status, 400, "{}", refused.body);
        assert_eq!(refused.json()["error"], "invalid_grant");

        let answer = s.url_tokens(&mut jar).await;
        drop_resource().await;
        let refresh = s
            .refresh_body(URL_CLIENT, answer["refresh_token"].as_str().unwrap(), None)
            .await;
        assert_eq!(refresh.status, 400, "{}", refresh.body);
        assert!(
            s.revoke_reasons(ada.user_id)
                .await
                .contains(&"consent-missing".to_owned())
        );
    }

    /// Migration 0017: a 512-character `client_id`, `resources` without `scopes`, neither is
    /// refused, and both new reasons in the revoke check.
    #[sqlx::test(migrations = false)]
    async fn migrate_url_client_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
        let (s, ada) = url_stack(pool, connect, vec![]).await;
        let mut admin = s.tdb.admin().await;
        let long = format!("https://agent.example.test/{}", "a".repeat(512 - 27));
        assert_eq!(long.len(), 512);
        let mut insert = async |client: &str, scopes: Vec<&str>, resources: Vec<&str>| {
            sqlx::query(
                "INSERT INTO identity.app_consent (id, tenant_id, user_id, client_id, scopes, resources, client_name) \
                 VALUES ($1, $2, $3, $4, $5, $6, 'Acme Agent')",
            )
            .bind(Uuid::now_v7())
            .bind(s.tenant)
            .bind(ada.user_id)
            .bind(client)
            .bind(scopes)
            .bind(resources)
            .execute(&mut admin)
            .await
        };
        assert!(insert(&long, vec![], vec![RESOURCE]).await.is_ok());
        assert!(
            insert(&format!("{long}b"), vec![], vec![RESOURCE]).await.is_err(),
            "513"
        );
        assert!(insert(URL_CLIENT, vec![], vec![]).await.is_err(), "approves nothing");
        let seeded = s.seed_grant(&ada, CLIENT, None).await;
        let mut admin = s.tdb.admin().await;
        for (reason, ok) in [
            ("client-not-allowed", true),
            ("resource-gone", true),
            ("resource-lost", false),
        ] {
            let done = sqlx::query("UPDATE identity.grant SET revoked_at = now(), revoke_reason = $1 WHERE id = $2")
                .bind(reason)
                .bind(seeded.grant)
                .execute(&mut admin)
                .await;
            assert_eq!(done.is_ok(), ok, "{reason}");
        }
    }
}

/// Kn-dev spec p9/02 R11: the pick comes before consent: a user with two live assignments sees
/// the picker first, then the consent page; the approved code is bound to the pick.
#[sqlx::test(migrations = false)]
async fn the_pick_comes_before_consent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    web_app(&s, APP).await;
    let (_, team, node) = s.ada_with_two().await;
    let mut jar = Jar::default();
    let posted = s.app_sign_in(&mut jar, EMAIL, APP, "openid email", &[]).await;
    assert_eq!(posted.status, 303, "{}", posted.body);
    assert!(request_of(&posted).is_none(), "no consent before the pick");
    let picker = crate::it::picker::picker_of(&posted).expect("the picker first");
    let picked = s.pick(&mut jar, &picker, team).await;
    let request = request_of(&picked).unwrap_or_else(|| panic!("then consent: {}", picked.location()));
    let approved = s.decide(&jar, &request, "approve").await;
    let code = code_of(&approved).unwrap_or_else(|| panic!("no code: {}", approved.location()));
    let answer = s.redeem_app(APP, &code).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let access = claims_of(answer.json()["access_token"].as_str().unwrap());
    assert_eq!(access["org_assignment"], json!(team));
    assert_eq!(access["org_node"], json!(node));
}
