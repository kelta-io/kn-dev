//! Kn-dev spec p9/09 → Test map, the kn-identity DB rows of R21, R22 and R23: home-realm
//! discovery by the sign-in page's form and by `login_hint`, against the local HTTPS test IdP of
//! [`super`].
//!
//! The fixture: two `oidc` methods of the one test IdP, [`METHOD`] (provider [`PROVIDER`]) and
//! [`OTHER`] (provider [`OTHER_PROVIDER`]), each bound to a customer node, and the customers'
//! email domains naming them.

use super::*;
use crate::it::hosts::HOST;

/// The second method and its provider.
const OTHER: &str = "partner";
const OTHER_PROVIDER: &str = "partner-idp";

/// The sign-in data: [`METHOD`] at `a` (`None`: tenant-wide), [`OTHER`] at `b`.
fn methods(f: &Fed, a: Option<Uuid>, b: Option<Uuid>) {
    let mut data = data(&f.idp, |m| {
        if let Some(a) = a {
            m["orgNodeId"] = json!(a);
        }
    });
    let mut other = data["methods"].as_array().unwrap().last().unwrap().clone();
    other["name"] = json!(OTHER);
    other["provider"] = json!(OTHER_PROVIDER);
    other["position"] = json!(11);
    if let Some(b) = b {
        other["orgNodeId"] = json!(b);
    }
    data["methods"].as_array_mut().unwrap().push(other);
    f.s.h.core.set_sign_in(SignInStub::Data(data));
    f.s.h.core.put_oidc_secret(f.s.tenant, OTHER_PROVIDER, SECRET);
}

/// The fixture: customers A and B under the root, `a.test` at A naming [`METHOD`] (bound to A)
/// and `b.test` at B naming [`OTHER`] (bound to B).
async fn customers(pool: PgPoolOptions, connect: PgConnectOptions) -> (Fed, Uuid, Uuid) {
    let f = fed(pool, connect).await;
    let a = f.s.h.core.add_node("Customer A", None);
    let b = f.s.h.core.add_node("Customer B", None);
    methods(&f, Some(a), Some(b));
    f.s.h.core.put_email_domain(f.s.tenant, "a.test", a, Some(METHOD), true);
    f.s.h.core.put_email_domain(f.s.tenant, "b.test", b, Some(OTHER), true);
    (f, a, b)
}

/// An authorization (`host`: on the custom host's callback), then its pending request's id.
async fn pending(f: &Fed, jar: &mut Jar, host: bool, extra: &[(&str, &str)]) -> String {
    let answer = if host {
        f.s.host_authorize(jar, extra).await
    } else {
        f.s.authorize_with(jar, extra).await
    };
    assert_eq!(answer.status, 302, "{}", answer.body);
    answer.location_query()["auth_request"].clone()
}

/// `POST I/federation/discover` with `email` for the pending request `auth_request`.
async fn discover_with(f: &Fed, jar: &mut Jar, auth_request: &str, email: &str) -> Answer {
    let answer =
        f.s.form(
            &format!("/{SLUG}/federation/discover"),
            jar,
            &[
                ("auth_request", auth_request),
                ("authorize_url", &Stack::authorize_path(&[])),
                ("email", email),
            ],
        )
        .await;
    jar.take(&answer);
    answer
}

/// A new authorization, then the form posted with `email`.
async fn discover(f: &Fed, email: &str) -> Answer {
    let mut jar = Jar::default();
    let auth_request = pending(f, &mut jar, false, &[]).await;
    discover_with(f, &mut jar, &auth_request, email).await
}

/// The provider a start redirected to (`None`: not a start).
fn started_provider(answer: &Answer) -> Option<String> {
    if !matches!(answer.status, 302 | 303) {
        return None;
    }
    let query = answer.location_query();
    query
        .get("redirect_uri")
        .and_then(|uri| uri.rsplit_once("/federation/callback/"))
        .map(|(_, provider)| provider.to_owned())
}

/// The miss page: `200`, `#username` holding `email`, `#home-realm-none`.
fn missed(answer: &Answer, email: &str) {
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains("id=\"home-realm-none\""), "{}", answer.body);
    let escaped = email.replace('&', "&amp;").replace('"', "&quot;");
    assert!(
        answer.body.contains(&format!("value=\"{escaped}\"")),
        "#username holds the email: {}",
        answer.body
    );
}

/// R21 (C7): a discovered domain starts its method; every miss (an unknown domain, a pending one,
/// one without a method, an email over 320 characters or without `@`, a disabled method) answers
/// the same page with `#username` filled and `#home-realm-none`. Only the domain reaches core.
#[sqlx::test(migrations = false)]
async fn the_same_page_for_every_miss(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, a, _) = customers(pool, connect).await;
    let found = discover(&f, "ada@A.test").await;
    assert_eq!(started_provider(&found).as_deref(), Some(PROVIDER), "{}", found.body);
    assert!(
        found.location_query().values().all(|v| !v.contains('@')),
        "nothing of the email reaches the provider: {}",
        found.location()
    );
    let domains: Vec<Option<String>> = f.s.h.core.sign_in_queries().into_iter().map(|(_, d)| d).collect();
    assert!(domains.contains(&Some("a.test".to_owned())), "{domains:?}");
    assert!(
        !domains.iter().flatten().any(|d| d.contains('@')),
        "only the domain is sent: {domains:?}"
    );

    f.s.h
        .core
        .put_email_domain(f.s.tenant, "pending.test", a, Some(METHOD), false);
    f.s.h.core.put_email_domain(f.s.tenant, "plain.test", a, None, true);
    let long = format!("{}@a.test", "a".repeat(320));
    for email in [
        "ada@unknown.test",
        "ada@pending.test",
        "ada@plain.test",
        long.as_str(),
        "no-at-sign.a.test",
    ] {
        missed(&discover(&f, email).await, email);
    }
    // A disabled method is not in the sign-in data.
    let mut data = data(&f.idp, |m| m["orgNodeId"] = json!(a));
    data["methods"]
        .as_array_mut()
        .unwrap()
        .retain(|m| m["name"] != json!(METHOD));
    f.s.h.core.set_sign_in(SignInStub::Data(data));
    missed(&discover(&f, "ada@a.test").await, "ada@a.test");
}

/// R21: a tenant with no `ACTIVE` email domain naming a method renders no form, and the route
/// answers its sign-in page with `#home-realm-none`.
#[sqlx::test(migrations = false)]
async fn no_form_without_a_discovered_domain(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let node = f.s.h.core.add_node("Customer", None);
    f.s.h.core.put_email_domain(f.s.tenant, "a.test", node, None, true);
    f.s.h
        .core
        .put_email_domain(f.s.tenant, "p.test", node, Some(METHOD), false);
    let mut jar = Jar::default();
    let auth_request = pending(&f, &mut jar, false, &[]).await;
    let page =
        f.s.send(
            "GET",
            &format!("/{SLUG}/login?auth_request={auth_request}"),
            None,
            &[("cookie", jar.header())],
            None,
        )
        .await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(!page.body.contains("id=\"home-realm\""), "{}", page.body);
    missed(
        &discover_with(&f, &mut jar, &auth_request, "ada@a.test").await,
        "ada@a.test",
    );

    f.s.h
        .core
        .put_email_domain(f.s.tenant, "a.test", node, Some(METHOD), true);
    let page =
        f.s.send(
            "GET",
            &format!("/{SLUG}/login?auth_request={auth_request}"),
            None,
            &[("cookie", jar.header())],
            None,
        )
        .await;
    assert!(page.body.contains("id=\"home-realm\""), "{}", page.body);
    assert!(page.body.contains("id=\"home-realm-email\""), "{}", page.body);
    assert!(page.body.contains("id=\"home-realm-submit\""), "{}", page.body);
}

/// R21: the post is bound to the browser as the start is: another browser's post starts nothing.
#[sqlx::test(migrations = false)]
async fn the_post_is_bound_to_the_browser(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _, _) = customers(pool, connect).await;
    let mut jar = Jar::default();
    let auth_request = pending(&f, &mut jar, false, &[]).await;
    let other = discover_with(&f, &mut Jar::default(), &auth_request, "ada@a.test").await;
    assert_eq!(started_provider(&other), None, "{}", other.location());
    assert_ne!(other.status, 200, "{}", other.body);
    let own = discover_with(&f, &mut jar, &auth_request, "ada@a.test").await;
    assert_eq!(started_provider(&own).as_deref(), Some(PROVIDER));
}

/// R20, R21: on a customer's custom host, only that customer's domains (at or below its node)
/// are discovered; at the root every customer's are.
#[sqlx::test(migrations = false)]
async fn discovers_only_below_a_customer_host(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, a, _) = customers(pool, connect).await;
    let child = f.s.h.core.add_node("A's subsidiary", Some(a));
    f.s.h
        .core
        .put_email_domain(f.s.tenant, "child.test", child, Some(METHOD), true);
    f.s.h.custom_host(HOST, f.s.tenant, a).await;
    let on_host = async |email: &str| {
        let mut jar = Jar::default();
        let auth_request = pending(&f, &mut jar, true, &[]).await;
        discover_with(&f, &mut jar, &auth_request, email).await
    };
    missed(&on_host("bob@b.test").await, "bob@b.test");
    assert_eq!(
        started_provider(&on_host("ada@a.test").await).as_deref(),
        Some(PROVIDER)
    );
    assert_eq!(
        started_provider(&on_host("cy@child.test").await).as_deref(),
        Some(PROVIDER)
    );
    let nodes: Vec<Option<Uuid>> = f.s.h.core.sign_in_queries().into_iter().map(|(n, _)| n).collect();
    assert!(
        nodes.contains(&Some(a)),
        "the host's node is the discovery node: {nodes:?}"
    );
    // At the root.
    assert_eq!(
        started_provider(&discover(&f, "bob@b.test").await).as_deref(),
        Some(OTHER_PROVIDER)
    );
}

/// R22: `idp_hint` wins over a `login_hint` that would discover another method.
#[sqlx::test(migrations = false)]
async fn idp_hint_wins(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _, _) = customers(pool, connect).await;
    let mut jar = Jar::default();
    let answer =
        f.s.authorize_with(&mut jar, &[("login_hint", "ada@a.test"), ("idp_hint", OTHER)])
            .await;
    assert_eq!(
        started_provider(&answer).as_deref(),
        Some(OTHER_PROVIDER),
        "{}",
        answer.location()
    );
    let answer =
        f.s.authorize_with(&mut Jar::default(), &[("login_hint", "ada@a.test")])
            .await;
    assert_eq!(
        started_provider(&answer).as_deref(),
        Some(PROVIDER),
        "{}",
        answer.location()
    );
    // A hint that discovers nothing shows the page, `#username` filled.
    let answer =
        f.s.authorize_with(&mut Jar::default(), &[("login_hint", "ada@unknown.test")])
            .await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    assert!(
        answer.location().contains("/login?auth_request="),
        "{}",
        answer.location()
    );
}

/// R22: a browser session that satisfies the request signs in from the session; `login_hint`
/// discovers nothing then.
#[sqlx::test(migrations = false)]
async fn a_session_signs_in_without_discovery(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _, _) = customers(pool, connect).await;
    f.s.user_with_password("ada@a.test", PASSWORD).await;
    let mut jar = Jar::default();
    let posted = f.s.sign_in(&mut jar, "ada@a.test", PASSWORD).await;
    assert_eq!(posted.status, 303, "{}", posted.body);
    let answer = f.s.authorize_with(&mut jar, &[("login_hint", "ada@a.test")]).await;
    assert!(answer.location().starts_with(REDIRECT), "{}", answer.location());
    assert!(answer.location_query().contains_key("code"), "{}", answer.location());
}

/// R22: `prompt=none` never redirects to a provider: without a session it is `login_required`.
#[sqlx::test(migrations = false)]
async fn prompt_none_never_redirects(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _, _) = customers(pool, connect).await;
    let answer =
        f.s.authorize_with(&mut Jar::default(), &[("login_hint", "ada@a.test"), ("prompt", "none")])
            .await;
    assert!(answer.location().starts_with(REDIRECT), "{}", answer.location());
    assert_eq!(answer.location_query()["error"], "login_required");
    assert!(f.s.h.core.sign_in_queries().iter().all(|(_, d)| d.is_none()));
}

/// R23: a domain whose `signInMethod` names a method below the domain (after a node move)
/// discovers nothing.
#[sqlx::test(migrations = false)]
async fn a_broken_method_discovers_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let a = f.s.h.core.add_node("Customer A", None);
    let below = f.s.h.core.add_node("A's subsidiary", Some(a));
    methods(&f, Some(below), None);
    f.s.h.core.put_email_domain(f.s.tenant, "a.test", a, Some(METHOD), true);
    missed(&discover(&f, "ada@a.test").await, "ada@a.test");
    let answer =
        f.s.authorize_with(&mut Jar::default(), &[("login_hint", "ada@a.test")])
            .await;
    assert!(
        answer.location().contains("/login?auth_request="),
        "{}",
        answer.location()
    );
}
