//! Kn-dev spec p9/10 R19, R27–R30: custom hosts over the served routes. The edge forwards a
//! custom host's `/oauth2/token` and `/oauth2/revoke` to the issuer's path with
//! `X-Forwarded-Host` naming the host; the tests send what the edge sends.

use super::*;
use crate::hosts::{CUSTOM_HOSTS, Hosts};
use crate::testing::StubCore;

pub(crate) const HOST: &str = "portal.customer.example";
pub(crate) const HOST_ORIGIN: &str = "https://portal.customer.example";
pub(crate) const HOST_CALLBACK: &str = "https://portal.customer.example/auth/callback";

impl Stack {
    /// The shell's authorize path on the custom host [`HOST`]: its callback, and `extra`.
    pub(crate) fn host_authorize_path(extra: &[(&str, &str)]) -> String {
        let mut pairs = vec![
            ("response_type", "code"),
            ("client_id", CLIENT),
            ("redirect_uri", HOST_CALLBACK),
            ("scope", "openid profile email"),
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

    /// `GET authorize` for the custom host's callback.
    pub(crate) async fn host_authorize(&self, jar: &mut Jar, extra: &[(&str, &str)]) -> Answer {
        let answer = self
            .send(
                "GET",
                &Self::host_authorize_path(extra),
                None,
                &[("cookie", jar.header())],
                None,
            )
            .await;
        jar.take(&answer);
        answer
    }

    /// The sign-in page of a host authorization (its `GET`, branded), then the form post.
    pub(crate) async fn host_sign_in(&self, jar: &mut Jar, email: &str, extra: &[(&str, &str)]) -> Answer {
        let answer = self.host_authorize(jar, extra).await;
        assert_eq!(answer.status, 302, "{}", answer.body);
        let login = answer.location().strip_prefix(ISSUER_BASE).unwrap().to_owned();
        let auth_request = answer.location_query()["auth_request"].clone();
        let page = self.send("GET", &login, None, &[("cookie", jar.header())], None).await;
        assert_eq!(page.status, 200, "{}", page.body);
        let posted = self
            .form(
                &format!("/{SLUG}/login"),
                jar,
                &[
                    ("auth_request", &auth_request),
                    ("authorize_url", &Self::host_authorize_path(extra)),
                    ("username", email),
                    ("password", PASSWORD),
                ],
            )
            .await;
        jar.take(&posted);
        posted
    }

    /// The token endpoint as the edge forwards it: `forwarded` as `X-Forwarded-Host`, `origin`
    /// as `Origin`, and the cookies of `jar`.
    pub(crate) async fn token_via(
        &self,
        forwarded: Option<&str>,
        origin: &str,
        jar: &Jar,
        pairs: &[(&str, &str)],
    ) -> Answer {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let mut headers = vec![("cookie", jar.header()), ("origin", origin.to_owned())];
        if let Some(host) = forwarded {
            headers.push(("x-forwarded-host", host.to_owned()));
        }
        self.send(
            "POST",
            &format!("/{SLUG}/oauth2/token"),
            None,
            &headers,
            Some(("application/x-www-form-urlencoded", body)),
        )
        .await
    }

    /// A code of the custom host's callback, redeemed through `forwarded` from `origin`.
    pub(crate) async fn host_redeem(&self, code: &str, forwarded: Option<&str>, origin: &str) -> Answer {
        self.token_via(
            forwarded,
            origin,
            &Jar::default(),
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", HOST_CALLBACK),
                ("client_id", CLIENT),
                ("code_verifier", VERIFIER),
            ],
        )
        .await
    }

    /// A host sign-in's code (no picker).
    pub(crate) async fn host_code(&self, jar: &mut Jar, email: &str, extra: &[(&str, &str)]) -> String {
        let posted = self.host_sign_in(jar, email, extra).await;
        assert_eq!(posted.status, 303, "{}", posted.body);
        assert!(posted.location().starts_with(HOST_CALLBACK), "{}", posted.location());
        posted.location_query()["code"].clone()
    }
}

/// The `Path` of the refresh cookie an answer set.
fn cookie_path(answer: &Answer) -> String {
    let set = answer
        .headers
        .get_all(SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .find(|v| v.starts_with("__Secure-kn_rt=") || v.starts_with("kn_rt="))
        .unwrap_or_else(|| panic!("no refresh cookie: {:?}", answer.headers));
    assert!(!set.to_ascii_lowercase().contains("domain="), "{set}");
    set.split("; ")
        .find_map(|part| part.strip_prefix("Path="))
        .unwrap()
        .to_owned()
}

fn allow_origin(answer: &Answer) -> Option<String> {
    answer
        .headers
        .get("access-control-allow-origin")
        .map(|v| v.to_str().unwrap().to_owned())
}

/// R19, R29: no host resolves until the first load succeeds; a delivery before it changes nothing
/// (the load reads the change), and a failed load leaves the registry unloaded. The startup task
/// `settings load` runs the load, so kn-identity is not ready until it succeeds.
#[tokio::test]
async fn not_ready_before_the_first_load() {
    let core = Arc::new(StubCore::default());
    let (tenant, node, domain) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    core.put_custom_host(HOST, tenant, domain, node);
    let hosts = Hosts::new(core.clone());
    assert!(!hosts.is_loaded());
    assert!(hosts.of_tenant(tenant, HOST).is_none());
    assert!(hosts.origins_of(tenant).is_empty());
    hosts
        .apply(&kn_nats::testing::config_delivery(
            CUSTOM_HOSTS,
            None,
            domain,
            kn_nats::config::ConfigChange::Created,
        ))
        .await
        .unwrap();
    assert!(!hosts.is_loaded());
    core.fail_custom_hosts(true);
    assert!(hosts.load().await.is_err());
    assert!(!hosts.is_loaded(), "a failed load leaves it not ready");
    core.fail_custom_hosts(false);
    hosts.load().await.unwrap();
    assert_eq!(hosts.node_of(tenant, HOST), Some(node));
}

/// R27, R28: the shell redirects to the tenant's custom host, and its token call from that origin
/// is answered with CORS and credentials; the token, revocation, userinfo, discovery and JWKS
/// answers and the token preflight allow the origin; `iss` stays the issuer's (C7).
#[sqlx::test(migrations = false)]
async fn token_origin_accepts_the_tenants_host(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.h.custom_host(HOST, s.tenant, s.tenant).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let code = s.host_code(&mut jar, "ada@example.test", &[]).await;
    let answer = s.host_redeem(&code, Some(HOST), HOST_ORIGIN).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(allow_origin(&answer).as_deref(), Some(HOST_ORIGIN));
    assert_eq!(answer.headers.get("access-control-allow-credentials").unwrap(), "true");
    let access = answer.json()["access_token"].as_str().unwrap().to_owned();
    assert_eq!(
        claims_of(&access)["iss"],
        format!("{ISSUER_BASE}/{SLUG}"),
        "the issuer never follows the host"
    );

    // The refresh from the same origin, with the cookie the answer set.
    let mut refresh = Jar::default();
    refresh.take(&answer);
    let refreshed = s
        .token_via(
            Some(HOST),
            HOST_ORIGIN,
            &refresh,
            &[("grant_type", "refresh_token"), ("client_id", CLIENT)],
        )
        .await;
    assert_eq!(refreshed.status, 200, "{}", refreshed.body);
    assert_eq!(allow_origin(&refreshed).as_deref(), Some(HOST_ORIGIN));

    let origin = [("origin", HOST_ORIGIN.to_owned())];
    let preflight = s
        .send("OPTIONS", &format!("/{SLUG}/oauth2/token"), None, &origin, None)
        .await;
    assert_eq!(preflight.status, 204);
    assert_eq!(allow_origin(&preflight).as_deref(), Some(HOST_ORIGIN));
    for path in ["/.well-known/openid-configuration", "/oauth2/jwks"] {
        let answer = s.send("GET", &format!("/{SLUG}{path}"), None, &origin, None).await;
        assert_eq!(answer.status, 200, "{path}");
        assert_eq!(allow_origin(&answer).as_deref(), Some(HOST_ORIGIN), "{path}");
    }
    let userinfo = s
        .send(
            "GET",
            &format!("/{SLUG}/userinfo"),
            None,
            &[
                ("authorization", format!("Bearer {access}")),
                ("origin", HOST_ORIGIN.to_owned()),
            ],
            None,
        )
        .await;
    assert_eq!(userinfo.status, 200, "{}", userinfo.body);
    assert_eq!(allow_origin(&userinfo).as_deref(), Some(HOST_ORIGIN));
    let revoked = s
        .send(
            "POST",
            &format!("/{SLUG}/oauth2/revoke"),
            None,
            &[
                ("cookie", refresh.header()),
                ("origin", HOST_ORIGIN.to_owned()),
                ("x-forwarded-host", HOST.to_owned()),
            ],
            Some(("application/x-www-form-urlencoded", format!("client_id={CLIENT}"))),
        )
        .await;
    assert_eq!(revoked.status, 200, "{}", revoked.body);
    assert_eq!(allow_origin(&revoked).as_deref(), Some(HOST_ORIGIN));
    assert_eq!(cookie_path(&revoked), "/oauth2/", "the clear is on the host's path");
}

/// R27, R28: another tenant's custom host is neither a redirect target nor an origin of this
/// tenant: the authorization is the error page, the cookie client's call from it is refused
/// before anything is read, and no CORS answer names it.
#[sqlx::test(migrations = false)]
async fn another_tenants_host_is_not_an_origin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let globex = s.h.tenant("globex").await;
    s.h.custom_host(HOST, globex, globex).await;
    s.user_with_password("ada@example.test", PASSWORD).await;

    let mut jar = Jar::default();
    let asked = s.host_authorize(&mut jar, &[]).await;
    assert_eq!(asked.status, 400, "not a redirect: {}", asked.location());
    assert!(asked.location().is_empty());

    let (_, mut refresh) = s.tokens(&mut jar, "ada@example.test").await;
    let refused = s
        .token_via(
            Some(HOST),
            HOST_ORIGIN,
            &refresh,
            &[("grant_type", "refresh_token"), ("client_id", CLIENT)],
        )
        .await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    assert_eq!(refused.json()["error"], "invalid_request");
    assert!(allow_origin(&refused).is_none());
    // Nothing was spent: the refresh from the issuer still works.
    assert_eq!(s.refresh(&mut refresh).await.status, 200);

    let origin = [("origin", HOST_ORIGIN.to_owned())];
    let preflight = s
        .send("OPTIONS", &format!("/{SLUG}/oauth2/token"), None, &origin, None)
        .await;
    assert!(allow_origin(&preflight).is_none());
    let discovery = s
        .send(
            "GET",
            &format!("/{SLUG}/.well-known/openid-configuration"),
            None,
            &origin,
            None,
        )
        .await;
    assert!(allow_origin(&discovery).is_none());
}

/// R28: the refresh cookie is at `/oauth2/` only when `X-Forwarded-Host` names an `ACTIVE`
/// custom host of the issuer's tenant; otherwise (none, the issuer's own host, another tenant's
/// custom host, a released host) it stays at the issuer's path. Never a `Domain`.
#[sqlx::test(migrations = false)]
async fn cookie_path_follows_a_custom_forwarded_host_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    // Five sign-ins back to back from one address: each holds its admission until the failure
    // floor, so the default four in flight would refuse the last on a slow machine.
    let admission = vec![
        (crate::settings::ADMISSION_ADDRESS, serde_json::json!(64)),
        (crate::settings::ADMISSION_TENANT, serde_json::json!(64)),
    ];
    let s = stack_with(pool, connect, admission, false).await;
    let domain = s.h.custom_host(HOST, s.tenant, s.tenant).await;
    let globex = s.h.tenant("globex").await;
    s.h.custom_host("shop.globex.example", globex, globex).await;
    s.user_with_password("ada@example.test", PASSWORD).await;

    for (forwarded, path) in [
        (Some(HOST), "/oauth2/"),
        (None, "/acme/oauth2/"),
        (Some("auth.example.test"), "/acme/oauth2/"),
        (Some("shop.globex.example"), "/acme/oauth2/"),
    ] {
        let mut jar = Jar::default();
        let code = s.host_code(&mut jar, "ada@example.test", &[]).await;
        let answer = s.host_redeem(&code, forwarded, ISSUER_BASE).await;
        assert_eq!(answer.status, 200, "{forwarded:?}: {}", answer.body);
        assert_eq!(cookie_path(&answer), path, "{forwarded:?}");
    }

    // Released: the delivery drops it, and the host is no longer a redirect target or cookie host.
    s.h.core.remove_custom_host(HOST);
    s.h.state
        .hosts
        .apply(&kn_nats::testing::config_delivery(
            CUSTOM_HOSTS,
            None,
            domain,
            kn_nats::config::ConfigChange::Deleted,
        ))
        .await
        .unwrap();
    let mut jar = Jar::default();
    assert_eq!(s.host_authorize(&mut jar, &[]).await.status, 400);
    let (_, refresh) = s.tokens(&mut jar, "ada@example.test").await;
    let answer = s
        .token_via(
            Some(HOST),
            ISSUER_BASE,
            &refresh,
            &[("grant_type", "refresh_token"), ("client_id", CLIENT)],
        )
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(cookie_path(&answer), "/acme/oauth2/");
}

/// R29, R30: the host node is the authorization's own (`host_node`), kept apart from the request's
/// `kn_org_node`: a hint outside the host node's subtree brands nothing (the host node does), a
/// hint below it brands the pages; neither binds the grant, which R31's pick binds at the host.
#[sqlx::test(migrations = false)]
async fn host_node_is_kept_apart_from_the_hint(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let sales = s.h.core.add_node("Sales", None);
    let east = s.h.core.add_node("East", Some(sales));
    let support = s.h.core.add_node("Support", None);
    s.h.custom_host(HOST, s.tenant, sales).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let team = s.h.core.add_assignment(s.tenant, ada.user_id, sales, "Sales", &[]);

    for (hint, brand) in [
        (None, sales),
        (Some(support), sales),
        (Some(east), east),
        (Some(sales), sales),
    ] {
        let hint_text = hint.map(|h| h.to_string()).unwrap_or_default();
        let extra: Vec<(&str, &str)> = hint.map(|_| ("kn_org_node", hint_text.as_str())).into_iter().collect();
        let mut jar = Jar::default();
        let before = s.h.core.sign_in_nodes().len();
        let code = s.host_code(&mut jar, "ada@example.test", &extra).await;
        // Every branded read of this sign-in (the page, the post) took the expected node.
        let read: Vec<Option<Uuid>> = s.h.core.sign_in_nodes()[before..].to_vec();
        assert!(read.contains(&Some(brand)), "hint {hint:?}: {read:?}");
        for other in [sales, east, support].into_iter().filter(|n| *n != brand) {
            assert!(!read.contains(&Some(other)), "hint {hint:?}: {read:?}");
        }
        let answer = s.host_redeem(&code, Some(HOST), HOST_ORIGIN).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let claims = claims_of(answer.json()["access_token"].as_str().unwrap());
        assert_eq!(claims["org_assignment"], json!(team.to_string()), "hint {hint:?}");
        assert_eq!(claims["org_node"], json!(sales.to_string()), "hint {hint:?}");
        let text = claims.to_string();
        assert!(!text.contains("host_node") && !text.contains("hostNode"), "{text}");
    }
}

/// R27, R29: a post-logout URI on the tenant's custom host is the shell's to use; the sign-out
/// confirmation is branded by the host's node, and a hinted sign-out returns to it. Another
/// tenant's host is the error page.
#[sqlx::test(migrations = false)]
async fn end_session_is_branded_by_the_post_logout_host(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let sales = s.h.core.add_node("Sales", None);
    s.h.core.set_brand(sales, "Sales Brand");
    s.h.custom_host(HOST, s.tenant, sales).await;
    let globex = s.h.tenant("globex").await;
    s.h.custom_host("shop.globex.example", globex, globex).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let back = format!("{HOST_ORIGIN}/signed-out?from=shell");

    // Unhinted: the confirmation, branded by the host node.
    let mut jar = Jar::default();
    let page = s
        .end_session(
            &mut jar,
            "GET",
            &[("client_id", CLIENT), ("post_logout_redirect_uri", &back)],
        )
        .await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains("<title>Sales Brand</title>"), "{}", page.body);
    assert_eq!(*s.h.core.sign_in_nodes().last().unwrap(), Some(sales));

    // Hinted: back to the host.
    let (tokens, _) = s.tokens(&mut jar, "ada@example.test").await;
    let hint = tokens["id_token"].as_str().unwrap();
    let answer = s
        .end_session(
            &mut jar,
            "GET",
            &[
                ("id_token_hint", hint),
                ("post_logout_redirect_uri", &back),
                ("state", "x"),
            ],
        )
        .await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    assert_eq!(answer.location(), format!("{back}&state=x"));

    // Another tenant's host.
    let refused = s
        .end_session(
            &mut Jar::default(),
            "GET",
            &[
                ("client_id", CLIENT),
                ("post_logout_redirect_uri", "https://shop.globex.example/"),
            ],
        )
        .await;
    assert_eq!(refused.status, 400, "{}", refused.body);
}
