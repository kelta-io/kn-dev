//! End-to-end flows through the router, in process (no TLS, loopback http issuer).

use std::collections::HashMap;
use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use kn_oidc_spike::config::Seed;
use kn_oidc_spike::keys::SigningKeys;
use kn_oidc_spike::util::pkce_s256;
use kn_oidc_spike::{AppState, ROUTES, router};
use serde_json::Value;
use tower::ServiceExt;

const ISSUER: &str = "http://127.0.0.1:8080";
const SPA: &str = "public-spa";
const SPA_REDIRECT: &str = "http://127.0.0.1:5173/auth/callback";
const C1: &str = "conformance-client-1";
const C1_SECRET: &str = "synthetic-secret-1-not-for-production";
const C2: &str = "conformance-client-2";
const C2_SECRET: &str = "synthetic-secret-2-not-for-production";
const C_REDIRECT: &str = "https://localhost.emobix.co.uk:8443/test/a/kn-spike-e/callback";
const USER: &str = "conformance-user";
const PASS: &str = "synthetic-password-not-for-production";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

fn state() -> AppState {
    let keys =
        SigningKeys::from_jwk_set(&std::fs::read_to_string(fixture("jwk_set.json")).unwrap())
            .unwrap();
    let seed = Seed::load(&fixture("seed.json")).unwrap();
    AppState::new(ISSUER.to_owned(), seed, keys)
}

struct Op {
    app: axum::Router,
}

impl Op {
    fn new() -> Self {
        Self {
            app: router(state()),
        }
    }

    async fn send(&self, req: Request<Body>) -> Response {
        self.app.clone().oneshot(req).await.unwrap()
    }

    async fn get(&self, uri: &str, cookie: Option<&str>) -> Response {
        let mut b = Request::get(uri);
        if let Some(c) = cookie {
            b = b.header(header::COOKIE, c);
        }
        self.send(b.body(Body::empty()).unwrap()).await
    }

    async fn post_form(
        &self,
        uri: &str,
        form: &[(&str, &str)],
        basic: Option<(&str, &str)>,
    ) -> Response {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        let mut b =
            Request::post(uri).header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if let Some((id, secret)) = basic {
            b = b.header(
                header::AUTHORIZATION,
                format!("Basic {}", STANDARD.encode(format!("{id}:{secret}"))),
            );
        }
        self.send(b.body(Body::from(body)).unwrap()).await
    }

    /// Authorize, sign in when asked, return (redirect query params, session cookie).
    async fn authorize(
        &self,
        query: &str,
        cookie: Option<&str>,
    ) -> (HashMap<String, String>, Option<String>) {
        let resp = self
            .get(&format!("/oauth2/authorize?{query}"), cookie)
            .await;
        assert_eq!(
            resp.status(),
            StatusCode::FOUND,
            "authorize did not redirect"
        );
        let loc = location(&resp);
        if !loc.starts_with(&format!("{ISSUER}/login")) {
            return (query_of(&loc), cookie.map(str::to_owned));
        }
        let auth_request = query_of(&loc)["auth_request"].clone();
        let form = self
            .get(&format!("/login?auth_request={auth_request}"), None)
            .await;
        assert_eq!(form.status(), StatusCode::OK);
        let resp = self
            .post_form(
                "/login",
                &[
                    ("auth_request", &auth_request),
                    ("username", USER),
                    ("password", PASS),
                ],
                None,
            )
            .await;
        assert_eq!(resp.status(), StatusCode::FOUND);
        let cookie = resp
            .headers()
            .get(header::SET_COOKIE)
            .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
        (query_of(&location(&resp)), cookie)
    }
}

fn location(resp: &Response) -> String {
    resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_owned()
}

fn query_of(url: &str) -> HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

async fn json(resp: Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

fn spa_query(extra: &str) -> String {
    format!(
        "response_type=code&client_id={SPA}&redirect_uri={}&scope=openid%20profile%20email&state=s1&nonce=n1&code_challenge={}&code_challenge_method=S256{extra}",
        urlenc(SPA_REDIRECT),
        pkce_s256(VERIFIER)
    )
}

fn c1_query(extra: &str) -> String {
    format!(
        "response_type=code&client_id={C1}&redirect_uri={}&scope=openid%20email&state=s1&nonce=n1{extra}",
        urlenc(C_REDIRECT)
    )
}

fn urlenc(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn decode_payload(jwt: &str) -> Value {
    let p = jwt.split('.').nth(1).unwrap();
    serde_json::from_slice(&kn_oidc_spike::util::b64url_decode(p).unwrap()).unwrap()
}

#[tokio::test]
async fn public_client_code_flow_with_pkce() {
    let op = Op::new();
    let (q, cookie) = op.authorize(&spa_query(""), None).await;
    assert_eq!(q["state"], "s1");
    assert_eq!(q["iss"], ISSUER);
    assert!(cookie.is_some());

    let resp = op
        .post_form(
            "/oauth2/token",
            &[
                ("grant_type", "authorization_code"),
                ("code", &q["code"]),
                ("redirect_uri", SPA_REDIRECT),
                ("client_id", SPA),
                ("code_verifier", VERIFIER),
            ],
            None,
        )
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    let tokens = json(resp).await;
    assert_eq!(tokens["token_type"], "Bearer");
    assert!(tokens["refresh_token"].is_string());

    // A third-party verifier (jsonwebtoken on aws-lc, reading our JWKS) accepts the ID token.
    let jwks: jsonwebtoken::jwk::JwkSet =
        serde_json::from_value(json(op.get("/oauth2/jwks", None).await).await).unwrap();
    let header = jsonwebtoken::decode_header(tokens["id_token"].as_str().unwrap()).unwrap();
    assert_eq!(header.alg, jsonwebtoken::Algorithm::RS256);
    assert_eq!(header.typ, None, "today's NimbusJwtEncoder writes no typ");
    let jwk = jwks.find(header.kid.as_deref().unwrap()).unwrap();
    let mut v = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::RS256);
    v.set_audience(&[SPA]);
    v.set_issuer(&[ISSUER]);
    let id = jsonwebtoken::decode::<Value>(
        tokens["id_token"].as_str().unwrap(),
        &jsonwebtoken::DecodingKey::from_jwk(jwk).unwrap(),
        &v,
    )
    .unwrap()
    .claims;
    assert_eq!(id["nonce"], "n1");
    assert_eq!(id["azp"], SPA);
    assert_eq!(id["email"], "user@example.com");
    assert_eq!(id["tenant_id"], "00000000-0000-7000-8000-0000000000aa");
    assert!(id["auth_time"].is_i64());
    assert_eq!(
        id["at_hash"],
        kn_oidc_spike::util::at_hash(tokens["access_token"].as_str().unwrap())
    );

    let at = tokens["access_token"].as_str().unwrap();
    let resp = op
        .send(
            Request::get("/userinfo")
                .header(header::AUTHORIZATION, format!("Bearer {at}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let ui = json(resp).await;
    assert_eq!(ui["sub"], id["sub"]);
    assert_eq!(ui["name"], "Test User");
    assert!(
        ui.get("address").is_none(),
        "address scope was not requested"
    );
}

#[tokio::test]
async fn public_client_without_pkce_is_refused() {
    let op = Op::new();
    let query = format!(
        "response_type=code&client_id={SPA}&redirect_uri={}&scope=openid&state=s1",
        urlenc(SPA_REDIRECT)
    );
    let (q, _) = op.authorize(&query, None).await;
    assert_eq!(q["error"], "invalid_request");
    assert_eq!(q["state"], "s1");

    let plain = format!("{query}&code_challenge={}", pkce_s256(VERIFIER));
    let (q, _) = op.authorize(&plain, None).await;
    assert_eq!(q["error"], "invalid_request", "plain PKCE is refused");
}

#[tokio::test]
async fn wrong_verifier_leaves_code_usable_once() {
    let op = Op::new();
    let (q, _) = op.authorize(&spa_query(""), None).await;
    let token = |v: &'static str| {
        let code = q["code"].clone();
        let op = &op;
        async move {
            op.post_form(
                "/oauth2/token",
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("redirect_uri", SPA_REDIRECT),
                    ("client_id", SPA),
                    ("code_verifier", v),
                ],
                None,
            )
            .await
        }
    };
    let bad = token("x".repeat(43).leak()).await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(bad).await["error"], "invalid_grant");
    assert_eq!(token(VERIFIER).await.status(), StatusCode::OK);
    let again = token(VERIFIER).await;
    assert_eq!(json(again).await["error"], "invalid_grant");
}

#[tokio::test]
async fn code_reuse_revokes_tokens() {
    let op = Op::new();
    let (q, _) = op.authorize(&c1_query(""), None).await;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", q["code"].as_str()),
        ("redirect_uri", C_REDIRECT),
    ];
    let first = op
        .post_form("/oauth2/token", &form, Some((C1, C1_SECRET)))
        .await;
    assert_eq!(first.status(), StatusCode::OK);
    let at = json(first).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let userinfo = |at: String| {
        let op = &op;
        async move {
            op.send(
                Request::get("/userinfo")
                    .header(header::AUTHORIZATION, format!("Bearer {at}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .status()
        }
    };
    assert_eq!(userinfo(at.clone()).await, StatusCode::OK);
    let second = op
        .post_form("/oauth2/token", &form, Some((C1, C1_SECRET)))
        .await;
    assert_eq!(json(second).await["error"], "invalid_grant");
    assert_eq!(userinfo(at).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn client_authentication_rules() {
    let op = Op::new();
    let (q, _) = op.authorize(&c1_query(""), None).await;
    let code = q["code"].as_str();
    let base = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", C_REDIRECT),
    ];

    let wrong = op
        .post_form("/oauth2/token", &base, Some((C1, "wrong")))
        .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    assert!(wrong.headers().contains_key(header::WWW_AUTHENTICATE));

    let mut both = base.to_vec();
    both.push(("client_secret", C1_SECRET));
    let resp = op
        .post_form("/oauth2/token", &both, Some((C1, C1_SECRET)))
        .await;
    assert_eq!(json(resp).await["error"], "invalid_request");

    // Another client cannot redeem it, and the attempt does not burn it.
    let other = op
        .post_form("/oauth2/token", &base, Some((C2, C2_SECRET)))
        .await;
    assert_eq!(json(other).await["error"], "invalid_grant");

    let mut post = base.to_vec();
    post.extend([("client_id", C1), ("client_secret", C1_SECRET)]);
    assert_eq!(
        op.post_form("/oauth2/token", &post, None).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn refresh_rotation_and_reuse_detection() {
    let op = Op::new();
    let (q, _) = op.authorize(&c1_query(""), None).await;
    let t1 = json(
        op.post_form(
            "/oauth2/token",
            &[
                ("grant_type", "authorization_code"),
                ("code", &q["code"]),
                ("redirect_uri", C_REDIRECT),
            ],
            Some((C1, C1_SECRET)),
        )
        .await,
    )
    .await;
    let rt1 = t1["refresh_token"].as_str().unwrap();
    let id1 = decode_payload(t1["id_token"].as_str().unwrap());

    let resp = op
        .post_form(
            "/oauth2/token",
            &[("grant_type", "refresh_token"), ("refresh_token", rt1)],
            Some((C1, C1_SECRET)),
        )
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let t2 = json(resp).await;
    let id2 = decode_payload(t2["id_token"].as_str().unwrap());
    assert_eq!(id2["auth_time"], id1["auth_time"]);
    assert_eq!(id2["sub"], id1["sub"]);
    assert!(id2.get("nonce").is_none());
    assert_ne!(t2["refresh_token"], t1["refresh_token"]);

    // Client 2 cannot use client 1's token.
    let resp = op
        .post_form(
            "/oauth2/token",
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", t2["refresh_token"].as_str().unwrap()),
            ],
            Some((C2, C2_SECRET)),
        )
        .await;
    assert_eq!(json(resp).await["error"], "invalid_grant");

    // Replaying the rotated-out token revokes the whole family.
    let resp = op
        .post_form(
            "/oauth2/token",
            &[("grant_type", "refresh_token"), ("refresh_token", rt1)],
            Some((C1, C1_SECRET)),
        )
        .await;
    assert_eq!(json(resp).await["error"], "invalid_grant");
    let resp = op
        .post_form(
            "/oauth2/token",
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", t2["refresh_token"].as_str().unwrap()),
            ],
            Some((C1, C1_SECRET)),
        )
        .await;
    assert_eq!(json(resp).await["error"], "invalid_grant");
    let at2 = t2["access_token"].as_str().unwrap();
    let resp = op
        .send(
            Request::get("/userinfo")
                .header(header::AUTHORIZATION, format!("Bearer {at2}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn prompt_none_and_max_age() {
    let op = Op::new();
    let (q, _) = op.authorize(&c1_query("&prompt=none"), None).await;
    assert_eq!(q["error"], "login_required");

    let (_, cookie) = op.authorize(&c1_query(""), None).await;
    let cookie = cookie.unwrap();
    let (q, _) = op.authorize(&c1_query("&prompt=none"), Some(&cookie)).await;
    assert!(
        q.contains_key("code"),
        "signed-in prompt=none returns a code"
    );

    let resp = op
        .get(
            &format!("/oauth2/authorize?{}", c1_query("&max_age=0")),
            Some(&cookie),
        )
        .await;
    assert!(
        location(&resp).starts_with(&format!("{ISSUER}/login")),
        "max_age=0 forces sign-in"
    );
    let resp = op
        .get(
            &format!("/oauth2/authorize?{}", c1_query("&prompt=login")),
            Some(&cookie),
        )
        .await;
    assert!(location(&resp).starts_with(&format!("{ISSUER}/login")));
    let (q, _) = op
        .authorize(&c1_query("&prompt=none&max_age=0"), Some(&cookie))
        .await;
    assert_eq!(q["error"], "login_required");
}

#[tokio::test]
async fn untrusted_redirect_is_never_followed() {
    let op = Op::new();
    let q = format!(
        "response_type=code&client_id={C1}&redirect_uri={}&scope=openid",
        urlenc("https://attacker.example/cb")
    );
    let resp = op.get(&format!("/oauth2/authorize?{q}"), None).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(!resp.headers().contains_key(header::LOCATION));

    let resp = op
        .get(
            "/oauth2/authorize?response_type=code&client_id=unknown&redirect_uri=x&scope=openid",
            None,
        )
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(!resp.headers().contains_key(header::LOCATION));
}

#[tokio::test]
async fn request_objects_are_refused() {
    let op = Op::new();
    let (q, _) = op
        .authorize(&c1_query("&request=eyJhbGciOiJub25lIn0.e30."), None)
        .await;
    assert_eq!(q["error"], "request_not_supported");
    let (q, _) = op
        .authorize(
            &c1_query("&request_uri=https%3A%2F%2Fexample.com%2Fr"),
            None,
        )
        .await;
    assert_eq!(q["error"], "request_uri_not_supported");
    let (q, _) = op.authorize(&c1_query("&response_type=token"), None).await;
    assert_eq!(q["error"], "invalid_request", "repeated response_type");
}

#[tokio::test]
async fn claims_parameter_reaches_userinfo_and_id_token() {
    let op = Op::new();
    let claims =
        urlenc(r#"{"userinfo":{"name":{"essential":true}},"id_token":{"phone_number":null}}"#);
    let q = format!(
        "response_type=code&client_id={C1}&redirect_uri={}&scope=openid&claims={claims}",
        urlenc(C_REDIRECT)
    );
    let (q, _) = op.authorize(&q, None).await;
    let t = json(
        op.post_form(
            "/oauth2/token",
            &[
                ("grant_type", "authorization_code"),
                ("code", &q["code"]),
                ("redirect_uri", C_REDIRECT),
            ],
            Some((C1, C1_SECRET)),
        )
        .await,
    )
    .await;
    assert_eq!(
        decode_payload(t["id_token"].as_str().unwrap())["phone_number"],
        "+31 20 000 0000"
    );
    let at = t["access_token"].as_str().unwrap();
    let body = form_urlencoded::Serializer::new(String::new())
        .append_pair("access_token", at)
        .finish();
    let resp = op
        .send(
            Request::post("/userinfo")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
        .await;
    let ui = json(resp).await;
    assert_eq!(ui["name"], "Test User");
    assert!(ui.get("email").is_none());
}

#[tokio::test]
async fn route_table_snapshot() {
    let expected = [
        "GET /.well-known/openid-configuration",
        "GET /oauth2/jwks",
        "GET /oauth2/authorize",
        "POST /oauth2/authorize",
        "GET /login",
        "POST /login",
        "POST /oauth2/token",
        "GET /userinfo",
        "POST /userinfo",
    ];
    let actual: Vec<String> = ROUTES.iter().map(|(m, p)| format!("{m} {p}")).collect();
    assert_eq!(actual, expected);
    let op = Op::new();
    for (m, p) in ROUTES {
        let resp = op
            .send(
                Request::builder()
                    .method(*m)
                    .uri(*p)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert!(
            !matches!(
                resp.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "{m} {p} is not routed"
        );
    }
    let resp = op.get("/oauth2/introspect", None).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}
