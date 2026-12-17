//! OIDC federation (kn-dev spec p5/06 → Test map, kn-identity rows): the broker flow against a
//! local HTTPS test IdP (kn-egress's test-only certificate for `localhost`), the C9 checks, link
//! resolution, the confirmation, the unlink and the anonymization sweep.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, HashMap};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use uuid::Uuid;

use super::{Answer, ISSUER_BASE, Jar, PASSWORD, REDIRECT, SLUG, Stack, stack_with};
use crate::audit::it::{fast, named};
use crate::claim::MANAGE_USERS;
use crate::store::sql::federation as links;
use crate::testing::{SignInStub, seeded_sign_in};

const CERT: &[u8] =
    include_bytes!("../../../../../kn-sdk-rust/crates/kn-egress/tests/fixtures/localhost.test-only.pem");
const KEY: &[u8] =
    include_bytes!("../../../../../kn-sdk-rust/crates/kn-egress/tests/fixtures/localhost-key.test-only.pem");

pub(super) const METHOD: &str = "corp";
pub(super) const PROVIDER: &str = "corp-idp";
const CLIENT_ID: &str = "kelta-at-corp";
const SECRET: &str = "corp client secret 9";
const KID: &str = "k1";
pub(super) const SUBJECT: &str = "idp-subject-0001";

// -----------------------------------------------------------------------------------------------
// The test IdP
// -----------------------------------------------------------------------------------------------

/// How `POST /token` answers.
#[derive(Clone)]
enum TokenAnswer {
    /// `200` with an ID token of the code's claims.
    Signed,
    /// This status and body.
    Raw(u16, String),
    /// A `302` to the IdP's own token endpoint (never followed).
    Redirect,
    /// The signed answer after this wait.
    Slow(Duration),
}

/// What one authorization code yields.
#[derive(Clone)]
struct Grant {
    challenge: String,
    claims: Value,
}

struct IdpState {
    /// `(path, head, body)` of each request.
    requests: Vec<(String, String, String)>,
    jwks_fetches: usize,
    userinfo_calls: usize,
    answer: TokenAnswer,
    /// Codes by value.
    grants: HashMap<String, Grant>,
    /// Check PKCE at the token endpoint.
    check_pkce: bool,
    /// The protected header's members over `{alg, kid}`.
    header: Value,
    /// Sign with the second key (one the JWKS does not hold).
    other_key: bool,
    /// The JWKS's keys' `kid`s.
    jwks_kids: Vec<String>,
}

#[derive(Clone)]
pub(super) struct Idp {
    issuer: String,
    port: u16,
    key: Arc<EcdsaKeyPair>,
    other: Arc<EcdsaKeyPair>,
    state: Arc<Mutex<IdpState>>,
}

fn ec_jwk(key: &EcdsaKeyPair, kid: &str) -> Value {
    let point = key.public_key().as_ref();
    json!({
        "kty": "EC", "crv": "P-256", "use": "sig", "alg": "ES256", "kid": kid,
        "x": URL_SAFE_NO_PAD.encode(&point[1..33]), "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
    })
}

fn http(status: u16, extra: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{body}",
        body.len()
    )
}

impl Idp {
    async fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let generate = || Arc::new(EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap());
        let idp = Self {
            issuer: format!("https://localhost:{port}"),
            port,
            key: generate(),
            other: generate(),
            state: Arc::new(Mutex::new(IdpState {
                requests: Vec::new(),
                jwks_fetches: 0,
                userinfo_calls: 0,
                answer: TokenAnswer::Signed,
                grants: HashMap::new(),
                check_pkce: true,
                header: json!({}),
                other_key: false,
                jwks_kids: vec![KID.to_owned()],
            })),
        };
        let config =
            rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    CertificateDer::pem_slice_iter(CERT).collect::<Result<_, _>>().unwrap(),
                    PrivateKeyDer::from_pem_slice(KEY).unwrap(),
                )
                .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let server = idp.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let (acceptor, server) = (acceptor.clone(), server.clone());
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut buf = Vec::new();
                    let mut chunk = [0_u8; 4096];
                    let head_end = loop {
                        let Ok(n) = tls.read(&mut chunk).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break at + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    while buf.len() < head_end + length {
                        let Ok(n) = tls.read(&mut chunk).await else { return };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body = String::from_utf8_lossy(&buf[head_end..]).into_owned();
                    let answer = server.answer(&head, &body).await;
                    let _ = tls.write_all(answer.as_bytes()).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        idp
    }

    async fn answer(&self, head: &str, body: &str) -> String {
        let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
        let answer = {
            let mut state = self.state.lock().unwrap();
            state.requests.push((path.clone(), head.to_owned(), body.to_owned()));
            match path.as_str() {
                "/jwks" => {
                    state.jwks_fetches += 1;
                    let keys: Vec<Value> = state.jwks_kids.iter().map(|kid| ec_jwk(&self.key, kid)).collect();
                    return http(200, "", &json!({"keys": keys}).to_string());
                }
                "/userinfo" => {
                    state.userinfo_calls += 1;
                    return http(200, "", &json!({"sub": SUBJECT}).to_string());
                }
                "/token" => state.answer.clone(),
                _ => return http(404, "", "{}"),
            }
        };
        match answer {
            TokenAnswer::Raw(status, body) => http(status, "", &body),
            TokenAnswer::Redirect => http(302, &format!("location: {}/token\r\n", self.issuer), "{}"),
            TokenAnswer::Slow(wait) => {
                tokio::time::sleep(wait).await;
                self.token(body)
            }
            TokenAnswer::Signed => self.token(body),
        }
    }

    fn token(&self, body: &str) -> String {
        let form: BTreeMap<String, String> = form_urlencoded::parse(body.as_bytes()).into_owned().collect();
        let state = self.state.lock().unwrap();
        let Some(grant) = form.get("code").and_then(|c| state.grants.get(c)) else {
            return http(400, "", r#"{"error":"invalid_grant"}"#);
        };
        if state.check_pkce {
            let verifier = form.get("code_verifier").cloned().unwrap_or_default();
            let challenge = URL_SAFE_NO_PAD.encode(crate::util::sha256(verifier.as_bytes()));
            if challenge != grant.challenge {
                return http(400, "", r#"{"error":"invalid_grant"}"#);
            }
        }
        let key = if state.other_key { &self.other } else { &self.key };
        let id_token = sign(key, &state.header, &grant.claims);
        let answer = json!({
            "access_token": {"never": "read"}, "token_type": "Bearer", "expires_in": 300,
            "refresh_token": "idp-refresh-token", "id_token": id_token,
        });
        http(200, "", &answer.to_string())
    }

    fn set(&self, change: impl FnOnce(&mut IdpState)) {
        change(&mut self.state.lock().unwrap());
    }

    fn token_requests(&self) -> Vec<(String, String)> {
        self.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|(path, ..)| path == "/token")
            .map(|(_, head, body)| (head.clone(), body.clone()))
            .collect()
    }

    pub(super) fn provider(&self) -> Value {
        json!({
            "displayName": "Corp", "issuer": self.issuer, "clientId": CLIENT_ID,
            "scopes": ["openid", "email", "profile"], "linkRule": "verified-email", "emailTrust": "claim",
            "authorizationEndpoint": format!("{}/authorize", self.issuer),
            "tokenEndpoint": format!("{}/token", self.issuer),
            "jwksUri": format!("{}/jwks", self.issuer),
            "tokenEndpointAuthMethod": "client_secret_basic",
            "idTokenSigningAlgs": ["ES256"],
            "issParameterSupported": false,
        })
    }
}

fn sign(key: &EcdsaKeyPair, extra: &Value, claims: &Value) -> String {
    let mut header = json!({"alg": "ES256", "kid": KID, "typ": "JWT"});
    for (k, v) in extra.as_object().unwrap() {
        if v.is_null() {
            header.as_object_mut().unwrap().remove(k);
        } else {
            header[k] = v.clone();
        }
    }
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature = key.sign(&SystemRandom::new(), input.as_bytes()).unwrap();
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
}

// -----------------------------------------------------------------------------------------------
// The stack
// -----------------------------------------------------------------------------------------------

pub(super) struct Fed {
    pub(super) s: Stack,
    pub(super) idp: Idp,
}

/// The sign-in data: the seeded password row and the `oidc` method [`METHOD`] of `provider`.
pub(super) fn data(idp: &Idp, change: impl FnOnce(&mut Value)) -> Value {
    let mut data = seeded_sign_in();
    let mut method = json!({
        "name": METHOD, "kind": "oidc", "label": null, "position": 10,
        "userTypes": ["INTERNAL"], "provider": PROVIDER, "mfa": {"required": "never"},
        "oidc": idp.provider(),
    });
    change(&mut method);
    data["methods"].as_array_mut().unwrap().push(method);
    data
}

pub(super) async fn fed_with(pool: PgPoolOptions, connect: PgConnectOptions, extra: Vec<(&'static str, Value)>) -> Fed {
    let idp = Idp::start().await;
    let host: &'static str = Box::leak(format!("localhost:{}", idp.port).into_boxed_str());
    let mut values = fast();
    values.push(("net.egress.allowed-hosts", json!([host])));
    // Each step holds its admission permit until the floor after it answers; a test's steps
    // follow each other faster than that from one address.
    values.push((crate::settings::ADMISSION_TENANT, json!(64)));
    values.push((crate::settings::ADMISSION_ADDRESS, json!(64)));
    values.extend(extra);
    let s = stack_with(pool, connect, values, false).await;
    s.h.core.set_sign_in(SignInStub::Data(data(&idp, |_| {})));
    s.h.core.put_oidc_secret(s.tenant, PROVIDER, SECRET);
    Fed { s, idp }
}

pub(super) async fn fed(pool: PgPoolOptions, connect: PgConnectOptions) -> Fed {
    fed_with(pool, connect, Vec::new()).await
}

/// The start's answer and what it sent to the IdP.
struct Started {
    answer: Answer,
    query: BTreeMap<String, String>,
}

impl Fed {
    pub(super) fn set_method(&self, change: impl FnOnce(&mut Value)) {
        self.s.h.core.set_sign_in(SignInStub::Data(data(&self.idp, change)));
    }

    fn now(&self) -> i64 {
        self.s.h.state.clock.now().as_second()
    }

    /// Claims of a fresh, valid ID token for `nonce`.
    fn claims(&self, nonce: &str) -> Value {
        let now = self.now();
        json!({
            "iss": self.idp.issuer, "aud": CLIENT_ID, "sub": SUBJECT, "nonce": nonce,
            "iat": now, "exp": now + 300, "email": "ada@example.test", "email_verified": true,
        })
    }

    /// Authorize, then `POST I/federation/start`.
    async fn start(&self, jar: &mut Jar, extra: &[(&str, &str)]) -> Started {
        let answer = self.s.authorize_with(jar, extra).await;
        assert_eq!(answer.status, 302, "{}", answer.body);
        let auth_request = answer.location_query()["auth_request"].clone();
        let answer = self
            .s
            .form(
                &format!("/{SLUG}/federation/start"),
                jar,
                &[
                    ("auth_request", &auth_request),
                    ("authorize_url", &Stack::authorize_path(extra)),
                    ("method", METHOD),
                ],
            )
            .await;
        jar.take(&answer);
        let query = if answer.status == 303 {
            answer.location_query()
        } else {
            BTreeMap::new()
        };
        Started { answer, query }
    }

    /// The IdP issues `code` for the start with `claims` (`None`: valid claims).
    fn issue(&self, started: &Started, code: &str, claims: Option<Value>) {
        let claims = claims.unwrap_or_else(|| self.claims(&started.query["nonce"]));
        let grant = Grant {
            challenge: started.query["code_challenge"].clone(),
            claims,
        };
        self.idp.set(|s| {
            s.grants.insert(code.to_owned(), grant);
        });
    }

    /// `GET I/federation/callback/<provider>` with `pairs`.
    async fn callback_at(&self, jar: &mut Jar, provider: &str, pairs: &[(&str, &str)]) -> Answer {
        let query = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let answer = self
            .s
            .send(
                "GET",
                &format!("/{SLUG}/federation/callback/{provider}?{query}"),
                None,
                &[("cookie", jar.header())],
                None,
            )
            .await;
        jar.take(&answer);
        answer
    }

    async fn callback(&self, jar: &mut Jar, started: &Started, code: &str) -> Answer {
        let issuer = self.idp.issuer.clone();
        self.callback_at(
            jar,
            PROVIDER,
            &[("code", code), ("state", &started.query["state"]), ("iss", &issuer)],
        )
        .await
    }

    /// A whole federated sign-in with `claims` (`None`: valid ones).
    pub(super) async fn sign_in(&self, jar: &mut Jar, claims: impl FnOnce(Value) -> Value) -> Answer {
        let started = self.start(jar, &[]).await;
        assert_eq!(started.answer.status, 303, "{}", started.answer.body);
        let code = Uuid::now_v7().to_string();
        self.issue(&started, &code, Some(claims(self.claims(&started.query["nonce"]))));
        self.callback(jar, &started, &code).await
    }

    /// The reasons of every `sign-in.failed` so far.
    pub(super) async fn reasons(&self) -> Vec<Value> {
        named(&self.s, "sign-in.failed")
            .await
            .into_iter()
            .map(|e| e["payload"]["details"].clone())
            .collect()
    }

    /// How many attempts the open `sign-in.failed` windows of `id-token-invalid` with `check`
    /// have observed: a repeat inside a window only counts there, it writes no new entry.
    async fn observed(&self, check: &str) -> i64 {
        let mut admin = self.s.tdb.admin().await;
        let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT w.observed, p.payload FROM identity.audit_window w \
             JOIN identity.audit_pending p ON p.event_id = w.first_event_id \
             WHERE w.event_type = 'sign-in.failed'",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap();
        rows.iter()
            .filter(|(_, payload)| {
                let event: Value = serde_json::from_slice(payload).unwrap();
                let details = &event["payload"]["details"];
                details["reason"] == "id-token-invalid" && details["check"] == check
            })
            .map(|(observed, _)| *observed)
            .sum()
    }

    pub(super) async fn links_of(&self, user: Uuid) -> Vec<links::Link> {
        let mut tx = self
            .s
            .h
            .state
            .db
            .begin_tenant(
                &crate::store::scope(self.s.tenant_id()),
                kn_db::NodeBinding::root("test"),
            )
            .await
            .unwrap();
        let found = links::of_user(&mut tx, user).await.unwrap();
        tx.commit().await.unwrap();
        found
    }
}

pub(super) fn signed_in(answer: &Answer) {
    assert_eq!(answer.status, 303, "{}", answer.body);
    assert!(answer.location().starts_with(REDIRECT), "{}", answer.location());
    assert!(answer.location_query().contains_key("code"));
}

/// The last refusal's details, after `answer` showed the failure page.
pub(super) async fn refused_with(f: &Fed, answer: &Answer) -> Value {
    assert_ne!(answer.status, 303, "{}", answer.location());
    f.reasons().await.pop().expect("a sign-in.failed entry")
}

// -----------------------------------------------------------------------------------------------
// Start and callback
// -----------------------------------------------------------------------------------------------

/// C6: the federation cookie: `-fed`, `SameSite=Lax`, `Path=/`, no `Domain`, `HttpOnly`, the
/// state's TTL; on https the exact `__Host-` form, whatever the session cookie's `SameSite`.
#[sqlx::test(migrations = false)]
async fn the_federation_cookie_is_host_prefixed_lax_and_path_root(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let mut jar = Jar::default();
    let started = f.start(&mut jar, &[]).await;
    assert_eq!(started.answer.status, 303, "{}", started.answer.body);
    let cookie = started
        .answer
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .find(|c| c.contains("-fed="))
        .unwrap();
    let spec = crate::session::CookieSpec::new(
        "kelta_auth_session",
        f.s.tenant,
        true,
        crate::settings::SameSite::Strict,
    );
    let value = cookie.split(';').next().unwrap().split_once('=').unwrap().1;
    assert_eq!(
        cookie,
        crate::federation::set_cookie(&spec, value, Duration::from_secs(600))
    );
    assert!(cookie.contains("; Path=/; Max-Age=600; HttpOnly; SameSite=Lax"));
    assert!(!cookie.to_ascii_lowercase().contains("domain="));
    let secure = crate::session::CookieSpec::new(
        "kelta_auth_session",
        f.s.tenant,
        true,
        crate::settings::SameSite::Strict,
    );
    assert_eq!(
        crate::federation::set_cookie(&secure, "v", Duration::from_secs(600)),
        format!(
            "__Host-kelta_auth_session-{}-fed=v; Path=/; Max-Age=600; HttpOnly; SameSite=Lax; Secure",
            f.s.tenant
        )
    );
}

/// C8: the start sends S256 PKCE, its own state and nonce, and nothing of the pending request.
#[sqlx::test(migrations = false)]
async fn the_start_sends_s256_and_nothing_of_the_pending_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let mut jar = Jar::default();
    let started = f.start(&mut jar, &[]).await;
    assert_eq!(started.answer.status, 303, "{}", started.answer.body);
    let location = started.answer.location();
    assert!(location.starts_with(&format!("{}/authorize?", f.idp.issuer)));
    let keys: Vec<&str> = started.query.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "client_id",
            "code_challenge",
            "code_challenge_method",
            "nonce",
            "redirect_uri",
            "response_type",
            "scope",
            "state"
        ]
    );
    assert_eq!(started.query["code_challenge_method"], "S256");
    assert_eq!(started.query["client_id"], CLIENT_ID);
    assert_eq!(started.query["response_type"], "code");
    assert_eq!(
        started.query["redirect_uri"],
        format!("{ISSUER_BASE}/{SLUG}/federation/callback/{PROVIDER}")
    );
    assert_eq!(started.query["code_challenge"].len(), 43);
    // The pending request's state, nonce, challenge and client never reach the IdP: no
    // parameter of the redirect, duplicates included, is named or valued as one of them. Whole
    // names and values are compared, since the random state, nonce and challenge may hold a
    // short field as a substring.
    let (_, query) = location.split_once('?').expect("a query");
    let pairs: Vec<(String, String)> = form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    assert_eq!(pairs.len(), keys.len(), "{location}");
    for leaked in ["s1", "n1", super::CHALLENGE, super::CLIENT, REDIRECT] {
        assert!(
            !pairs.iter().any(|(name, value)| name == leaked || value == leaked),
            "{leaked} in {location}"
        );
    }
}

fn urlencode(v: &str) -> String {
    form_urlencoded::byte_serialize(v.as_bytes()).collect()
}

/// R7, C18: the token request goes through kn-egress: the client authenticates by Basic, the
/// verifier matches the challenge; a redirect is not followed, a slow IdP times out and an
/// oversized answer is refused.
#[sqlx::test(migrations = false)]
async fn the_token_request_goes_through_egress(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed_with(
        pool,
        connect,
        vec![
            ("identity.federation.token-timeout-ms", json!(1000)),
            ("identity.federation.max-response-bytes", json!(4096)),
        ],
    )
    .await;
    f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    signed_in(&answer);
    let requests = f.idp.token_requests();
    assert_eq!(requests.len(), 1);
    let (head, body) = &requests[0];
    let form: BTreeMap<String, String> = form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(
        form["redirect_uri"],
        format!("{ISSUER_BASE}/{SLUG}/federation/callback/{PROVIDER}")
    );
    assert!(!form.contains_key("client_secret"));
    let basic = format!(
        "Basic {}",
        STANDARD.encode(format!("{CLIENT_ID}:{}", urlencode(SECRET)))
    );
    assert!(
        head.lines()
            .any(|l| l.eq_ignore_ascii_case(&format!("authorization: {basic}"))),
        "{head}"
    );
    assert_eq!(f.s.h.core.oidc_secret_reads(), 1);

    for (answer, case) in [
        (TokenAnswer::Redirect, "redirect"),
        (TokenAnswer::Slow(Duration::from_secs(3)), "timeout"),
        (
            TokenAnswer::Raw(200, format!(r#"{{"pad":"{}"}}"#, "x".repeat(8192))),
            "cap",
        ),
    ] {
        f.idp.set(|s| {
            s.answer = answer;
            s.requests.clear();
        });
        let mut jar = Jar::default();
        let answer = f.sign_in(&mut jar, |c| c).await;
        let details = refused_with(&f, &answer).await;
        assert_eq!(details["reason"], "idp-token-refused", "{case}");
        // One request: a redirect is not followed.
        assert_eq!(f.idp.token_requests().len(), 1, "{case}");
    }
}

/// R7: the JWKS is fetched once and cached; an unknown `kid` refetches at most once per
/// `jwks-min-refetch-seconds`.
#[sqlx::test(migrations = false)]
async fn jwks_is_cached_and_refetched_once_per_interval(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.s.user("ada@example.test").await;
    for _ in 0..2 {
        let mut jar = Jar::default();
        signed_in(&f.sign_in(&mut jar, |c| c).await);
    }
    let fetches = || f.idp.state.lock().unwrap().jwks_fetches;
    assert_eq!(fetches(), 1);
    f.idp.set(|s| s.header = json!({"kid": "rotated"}));
    for _ in 0..2 {
        let mut jar = Jar::default();
        let answer = f.sign_in(&mut jar, |c| c).await;
        let details = refused_with(&f, &answer).await;
        assert_eq!(details["check"], "signature");
    }
    assert_eq!(fetches(), 2, "one refetch for the unknown kid in the interval");
    f.s.h.clock.advance(Duration::from_secs(31));
    f.idp.set(|s| s.jwks_kids = vec![KID.to_owned(), "rotated".to_owned()]);
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    assert_eq!(fetches(), 3);
}

/// R8, C9: one case per check, in the spec's order; the first failed check names the refusal.
#[sqlx::test(migrations = false)]
async fn id_token_checks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.s.user("ada@example.test").await;
    let now = f.now();
    let hs256 = |claims: &Value| {
        // `HS256` keyed with the client secret: refused at `alg`, never verified.
        let header = URL_SAFE_NO_PAD.encode(json!({"alg": "HS256", "kid": KID}).to_string());
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        let input = format!("{header}.{payload}");
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, SECRET.as_bytes());
        let tag = aws_lc_rs::hmac::sign(&key, input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(tag.as_ref()))
    };
    type Change = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, &str, Value, Change)> = vec![
        ("none", "alg", json!({"alg": "none"}), Box::new(|_| {})),
        ("crit", "alg", json!({"crit": ["exp"]}), Box::new(|_| {})),
        ("foreign kid", "signature", json!({"kid": "nobody"}), Box::new(|_| {})),
        (
            "iss",
            "iss",
            json!({}),
            Box::new(|c| c["iss"] = json!("https://other.test")),
        ),
        ("aud", "aud", json!({}), Box::new(|c| c["aud"] = json!("someone-else"))),
        (
            "two audiences",
            "aud",
            json!({}),
            Box::new(|c| c["aud"] = json!([CLIENT_ID, "someone-else"])),
        ),
        ("azp", "azp", json!({}), Box::new(|c| c["azp"] = json!("someone-else"))),
        ("exp", "exp", json!({}), Box::new(move |c| c["exp"] = json!(now - 120))),
        (
            "iat too old",
            "iat",
            json!({}),
            Box::new(move |c| c["iat"] = json!(now - 3600)),
        ),
        (
            "iat ahead",
            "iat",
            json!({}),
            Box::new(move |c| c["iat"] = json!(now + 600)),
        ),
        (
            "nonce",
            "nonce",
            json!({}),
            Box::new(|c| c["nonce"] = json!("not-the-nonce")),
        ),
        ("empty sub", "sub", json!({}), Box::new(|c| c["sub"] = json!(""))),
        (
            "long sub",
            "sub",
            json!({}),
            Box::new(|c| c["sub"] = json!("s".repeat(256))),
        ),
    ];
    // Two cases of one check share a coalescing window: each counts there.
    for (case, check, header, change) in cases {
        f.idp.set(|s| s.header = header);
        let before = f.observed(check).await;
        let mut jar = Jar::default();
        let answer = f
            .sign_in(&mut jar, |mut c| {
                change(&mut c);
                c
            })
            .await;
        assert_ne!(answer.status, 303, "{case}");
        assert_eq!(f.observed(check).await, before + 1, "{case}");
    }
    // A wrong key under the right `kid`.
    f.idp.set(|s| {
        s.header = json!({});
        s.other_key = true;
    });
    let before = f.observed("signature").await;
    let mut jar = Jar::default();
    assert_ne!(f.sign_in(&mut jar, |c| c).await.status, 303);
    assert_eq!(f.observed("signature").await, before + 1);
    // `HS256` with the secret as its key.
    f.idp.set(|s| s.other_key = false);
    let mut jar = Jar::default();
    let started = f.start(&mut jar, &[]).await;
    let token = hs256(&f.claims(&started.query["nonce"]));
    f.idp.set(|s| {
        s.answer = TokenAnswer::Raw(200, json!({"token_type": "Bearer", "id_token": token}).to_string());
    });
    let before = f.observed("alg").await;
    let answer = f.callback(&mut jar, &started, "any").await;
    assert_ne!(answer.status, 303);
    assert_eq!(f.observed("alg").await, before + 1);
    // No entry holds the subject, a token, the code or the state.
    let text = serde_json::to_string(&named(&f.s, "sign-in.failed").await).unwrap();
    assert!(!text.contains(SUBJECT) && !text.contains(&started.query["state"]));
}

/// R8: the provider's access token is never read: an answer whose `access_token` is no string
/// still signs in, and nothing calls userinfo.
#[sqlx::test(migrations = false)]
async fn the_access_token_is_never_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    // The test IdP answers `"access_token": {"never": "read"}`.
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    assert_eq!(f.idp.state.lock().unwrap().userinfo_calls, 0);
}

/// R8: identity data comes from the ID token alone: userinfo is never called.
#[sqlx::test(migrations = false)]
async fn userinfo_is_never_called(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let user = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    let paths: Vec<String> = f
        .idp
        .state
        .lock()
        .unwrap()
        .requests
        .iter()
        .map(|r| r.0.clone())
        .collect();
    assert_eq!(paths, ["/token", "/jwks"]);
    assert_eq!(f.links_of(user.user_id).await.len(), 1);
}

/// C7: two callbacks with one state: exactly one is taken and exchanges its code.
#[sqlx::test(migrations = false)]
async fn state_is_taken_once_under_concurrency(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    let started = f.start(&mut jar, &[]).await;
    f.issue(&started, "c1", None);
    let (mut one, mut two) = (Jar(jar.0.clone()), Jar(jar.0.clone()));
    let (a, b) = tokio::join!(
        f.callback(&mut one, &started, "c1"),
        f.callback(&mut two, &started, "c1")
    );
    let successes = [&a, &b].iter().filter(|x| x.status == 303).count();
    assert_eq!(successes, 1, "{} {}", a.status, b.status);
    assert_eq!(f.idp.token_requests().len(), 1);
    let reasons = f.reasons().await;
    assert_eq!(reasons.len(), 1);
    assert_eq!(reasons[0]["reason"], "federation-state-invalid");
}

/// C8: a code another start obtained fails PKCE at the IdP, and, at an IdP that does not check
/// PKCE, the nonce.
#[sqlx::test(migrations = false)]
async fn a_code_from_another_start_fails_pkce_or_nonce(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.s.user("ada@example.test").await;
    let (mut victim, mut attacker) = (Jar::default(), Jar::default());
    let theirs = f.start(&mut attacker, &[]).await;
    f.issue(&theirs, "stolen", None);
    let mine = f.start(&mut victim, &[]).await;
    let answer = f.callback(&mut victim, &mine, "stolen").await;
    assert_eq!(refused_with(&f, &answer).await["reason"], "idp-token-refused");
    f.idp.set(|s| s.check_pkce = false);
    let mine = f.start(&mut victim, &[]).await;
    let answer = f.callback(&mut victim, &mine, "stolen").await;
    let details = refused_with(&f, &answer).await;
    assert_eq!(details["reason"], "id-token-invalid");
    assert_eq!(details["check"], "nonce");
}

/// C8, RFC 9207: a provider that sends `iss` must send its own; a missing one is refused.
#[sqlx::test(migrations = false)]
async fn a_missing_iss_is_refused_when_supported(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.s.user("ada@example.test").await;
    f.set_method(|m| m["oidc"]["issParameterSupported"] = json!(true));
    let mut jar = Jar::default();
    let started = f.start(&mut jar, &[]).await;
    f.issue(&started, "c1", None);
    let answer = f
        .callback_at(
            &mut jar,
            PROVIDER,
            &[("code", "c1"), ("state", &started.query["state"])],
        )
        .await;
    assert_eq!(refused_with(&f, &answer).await["reason"], "idp-mix-up");
    let started = f.start(&mut jar, &[]).await;
    f.issue(&started, "c2", None);
    let answer = f
        .callback_at(
            &mut jar,
            PROVIDER,
            &[
                ("code", "c2"),
                ("state", &started.query["state"]),
                ("iss", "https://other.test"),
            ],
        )
        .await;
    assert_eq!(refused_with(&f, &answer).await["reason"], "idp-mix-up");
    assert!(f.idp.token_requests().is_empty());
    // Not supported: a missing `iss` is fine.
    f.set_method(|_| {});
    let started = f.start(&mut jar, &[]).await;
    f.issue(&started, "c3", None);
    signed_in(
        &f.callback_at(
            &mut jar,
            PROVIDER,
            &[("code", "c3"), ("state", &started.query["state"])],
        )
        .await,
    );
}

/// C8, S5: `prompt=login` and `max_age` reach the IdP, and an `auth_time` older than asked is
/// refused.
#[sqlx::test(migrations = false)]
async fn max_age_and_prompt_login_require_a_fresh_auth_time(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.s.user("ada@example.test").await;
    let now = f.now();
    for (extra, stale, fresh) in [
        (vec![("prompt", "login")], now - 600, now),
        (vec![("max_age", "60")], now - 600, now - 30),
    ] {
        for (auth_time, ok) in [(None, false), (Some(stale), false), (Some(fresh), true)] {
            let mut jar = Jar::default();
            let started = f.start(&mut jar, &extra).await;
            assert_eq!(started.answer.status, 303, "{}", started.answer.body);
            for (k, v) in &extra {
                assert_eq!(started.query[*k], *v);
            }
            let mut claims = f.claims(&started.query["nonce"]);
            if let Some(at) = auth_time {
                claims["auth_time"] = json!(at);
            }
            let code = Uuid::now_v7().to_string();
            f.issue(&started, &code, Some(claims));
            let answer = f.callback(&mut jar, &started, &code).await;
            if ok {
                signed_in(&answer);
            } else {
                assert_eq!(
                    refused_with(&f, &answer).await["check"],
                    "auth_time",
                    "{extra:?} {auth_time:?}"
                );
            }
        }
    }
}

/// C8: the session's `auth_time`, and the ID token kn-identity issues, carry the IdP's.
#[sqlx::test(migrations = false)]
async fn the_session_auth_time_is_the_idps(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let user = f.s.user("ada@example.test").await;
    let at = f.now() - 120;
    let mut jar = Jar::default();
    let answer = f
        .sign_in(&mut jar, |mut c| {
            c["auth_time"] = json!(at);
            c
        })
        .await;
    signed_in(&answer);
    let key = f.s.session_key_of(user.user_id, &jar);
    let session =
        f.s.h
            .state
            .kv
            .read::<crate::session::Session>(crate::store::kv::Bucket::Sessions, &key, f.s.h.state.clock.now())
            .await
            .unwrap()
            .unwrap()
            .value;
    assert_eq!(session.auth_time.as_second(), at);
    assert_eq!(session.auth_method.as_deref(), Some(METHOD));
    assert!(session.federated_identity.is_some());
    assert!(session.acr.is_none());
    let tokens = f.s.redeem(&answer.location_query()["code"]).await;
    assert_eq!(tokens.status, 200, "{}", tokens.body);
    let id_token = tokens.json()["id_token"].as_str().unwrap().to_owned();
    let payload: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1).unwrap()).unwrap()).unwrap();
    assert_eq!(payload["auth_time"], json!(at));
}

// -----------------------------------------------------------------------------------------------
// Linking
// -----------------------------------------------------------------------------------------------

/// C11: the email matches the user's ASCII case-insensitively, and only so.
#[sqlx::test(migrations = false)]
async fn email_match_is_ascii_case_insensitive_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let ada = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    signed_in(
        &f.sign_in(&mut jar, |mut c| {
            c["email"] = json!("ADA@Example.TEST");
            c
        })
        .await,
    );
    let linked = f.links_of(ada.user_id).await;
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].linked_via, "verified-email");
    // A lookup that folds more than ASCII (ß to ss) is no match.
    let strasse = f.s.user("straße@example.test").await;
    f.s.h
        .core
        .answer_lookup_with(f.s.tenant, "strasse@example.test", Some(strasse.user_id));
    let mut jar = Jar::default();
    let answer = f
        .sign_in(&mut jar, |mut c| {
            c["sub"] = json!("another-subject");
            c["email"] = json!("strasse@example.test");
            c
        })
        .await;
    assert_eq!(refused_with(&f, &answer).await["reason"], "no-account");
    assert!(f.links_of(strasse.user_id).await.is_empty());
}

/// The confirmation page of a `confirm-password` callback: `(jar, link_request)`.
async fn confirmation(f: &Fed) -> (Jar, String) {
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    (jar, link_request_of(&answer))
}

fn link_request_of(answer: &Answer) -> String {
    let marker = r#"name="link_request" value=""#;
    let at = answer.body.find(marker).expect("a confirmation form") + marker.len();
    answer.body[at..at + answer.body[at..].find('"').unwrap()].to_owned()
}

async fn confirm(f: &Fed, jar: &mut Jar, link_request: &str, password: &str) -> Answer {
    let answer =
        f.s.form(
            &format!("/{SLUG}/federation/confirm"),
            jar,
            &[("link_request", link_request), ("password", password)],
        )
        .await;
    jar.take(&answer);
    answer
}

/// C12: the confirmation runs 09a's password path: a wrong password is counted, spends the link
/// request and renders a new one until the account locks, under the failure floor; the right one
/// links (`confirm-password`) and signs in.
#[sqlx::test(migrations = false)]
async fn confirmation_runs_the_password_path(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed_with(pool, connect, vec![(crate::settings::LOCKOUT_THRESHOLD, json!(3))]).await;
    f.set_method(|m| m["oidc"]["linkRule"] = json!("confirm-password"));
    let ada = f.s.user_with_password("ada@example.test", PASSWORD).await;
    let (mut jar, first) = confirmation(&f).await;
    assert!(f.links_of(ada.user_id).await.is_empty());
    let started = std::time::Instant::now();
    let failed = confirm(&f, &mut jar, &first, "wrong password here").await;
    assert!(started.elapsed() >= Duration::from_millis(100));
    assert_eq!(failed.status, 200, "{}", failed.body);
    let second = link_request_of(&failed);
    assert_ne!(first, second);
    assert_eq!(f.s.credential(ada.user_id).await.unwrap().failed_attempts, 1);
    // The spent request is refused.
    let replay = confirm(&f, &mut jar, &first, PASSWORD).await;
    assert_eq!(refused_with(&f, &replay).await["reason"], "federation-state-invalid");
    // The right password on the new request links and signs in.
    let (mut jar, request) = confirmation(&f).await;
    let answer = confirm(&f, &mut jar, &request, PASSWORD).await;
    signed_in(&answer);
    let linked = f.links_of(ada.user_id).await;
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].linked_via, "confirm-password");
    // Lockout: past the threshold no new request is offered.
    let bob = f.s.user_with_password("bob@example.test", PASSWORD).await;
    let mut request = {
        let mut jar2 = Jar::default();
        let answer = f
            .sign_in(&mut jar2, |mut c| {
                c["sub"] = json!("bob-subject");
                c["email"] = json!("bob@example.test");
                c
            })
            .await;
        jar = jar2;
        link_request_of(&answer)
    };
    for _ in 0..3 {
        let answer = confirm(&f, &mut jar, &request, "wrong password here").await;
        if !answer.body.contains(r#"name="link_request""#) {
            assert!(
                f.s.credential(bob.user_id)
                    .await
                    .unwrap()
                    .is_locked(f.s.h.state.clock.now())
            );
            assert!(f.links_of(bob.user_id).await.is_empty());
            return;
        }
        request = link_request_of(&answer);
    }
    panic!("the account never locked");
}

/// C12, B2: a link request past its TTL is refused.
#[sqlx::test(migrations = false)]
async fn an_expired_link_request_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.set_method(|m| m["oidc"]["linkRule"] = json!("confirm-password"));
    let ada = f.s.user_with_password("ada@example.test", PASSWORD).await;
    let (mut jar, request) = confirmation(&f).await;
    f.s.h.clock.advance(Duration::from_secs(301));
    let answer = confirm(&f, &mut jar, &request, PASSWORD).await;
    assert_eq!(refused_with(&f, &answer).await["reason"], "federation-state-invalid");
    assert!(f.links_of(ada.user_id).await.is_empty());
}

/// C13, B4: a user granted platform admin after the link is refused at every sign-in.
#[sqlx::test(migrations = false)]
async fn a_grant_given_after_the_link_refuses_the_link(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let ada = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    f.s.h
        .core
        .change_principal(f.s.tenant, ada.user_id, |p| p.platform_admin = true);
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    assert_eq!(refused_with(&f, &answer).await["reason"], "grant-holder");
    assert!(jar.session().is_none());
}

/// C15, B3: a `PORTAL` user is refused by an `INTERNAL` method, and no link is written.
#[sqlx::test(migrations = false)]
async fn a_portal_user_is_refused_by_an_internal_method_and_not_linked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let portal = f.s.user_with_kind("ada@example.test", "PORTAL").await;
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    assert_eq!(refused_with(&f, &answer).await["reason"], "method-not-offered");
    assert!(f.links_of(portal.user_id).await.is_empty());
}

// -----------------------------------------------------------------------------------------------
// Federated identities
// -----------------------------------------------------------------------------------------------

fn path_of(id: Uuid) -> String {
    format!("/{SLUG}/federated-identities/{id}")
}

async fn api(f: &Fed, method: &str, path: &str, caller: Uuid) -> Answer {
    f.s.send(
        method,
        path,
        Some(caller),
        &[("accept", "application/vnd.api+json".to_owned())],
        None,
    )
    .await
}

/// C14: a user lists their own links; another user's need core's admission (kn-dev spec p9/07
/// R25: without `MANAGE_USERS` an empty list, an unlink `404`); an unlink ends the sessions the
/// identity opened, with their markers, audited.
#[sqlx::test(migrations = false)]
async fn unlinking_ends_the_sessions_the_identity_opened(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let ada = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    let key = f.s.session_key_of(ada.user_id, &jar);
    let member = f.s.user("member@example.test").await;
    let listing = format!("/{SLUG}/federated-identities?filter%5Buser%5D={}", ada.user_id);
    let own = api(&f, "GET", &listing, ada.user_id).await;
    assert_eq!(own.status, 200, "{}", own.body);
    let data = own.json()["data"].clone();
    assert_eq!(data.as_array().unwrap().len(), 1);
    assert_eq!(data[0]["attributes"]["provider"], PROVIDER);
    assert!(data[0]["attributes"].get("subject").is_none());
    assert!(!own.body.contains(SUBJECT));
    let refused = api(&f, "GET", &listing, member.user_id).await;
    assert_eq!(refused.status, 200, "{}", refused.body);
    assert!(refused.json()["data"].as_array().unwrap().is_empty());
    let id: Uuid = data[0]["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(api(&f, "DELETE", &path_of(id), member.user_id).await.status, 404);
    let mut admin = f.s.user("admin@example.test").await;
    admin.system_permissions = vec![MANAGE_USERS.to_owned()];
    f.s.h.core.put_principal(admin.clone());
    assert!(f.s.has_session(&key).await);
    let deleted = api(&f, "DELETE", &path_of(id), admin.user_id).await;
    assert_eq!(deleted.status, 204, "{}", deleted.body);
    assert!(!f.s.has_session(&key).await);
    assert!(f.links_of(ada.user_id).await.is_empty());
    assert!(
        f.s.revoke_reasons(ada.user_id)
            .await
            .iter()
            .all(|r| r == "identity-unlinked")
    );
    let unlinked = named(&f.s, "federated-identity.unlinked").await;
    assert_eq!(unlinked.len(), 1);
    assert_eq!(unlinked[0]["payload"]["details"]["sessionsEnded"], 1);
    assert_eq!(api(&f, "DELETE", &path_of(id), admin.user_id).await.status, 404);
}

/// C14, spec p1/06 finding 1: a grant holder's link is removed only by them or a platform admin.
#[sqlx::test(migrations = false)]
async fn a_grant_holders_link_is_removed_only_by_them_or_a_platform_admin(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = fed(pool, connect).await;
    let ada = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    let id = f.links_of(ada.user_id).await[0].id;
    f.s.h
        .core
        .change_principal(f.s.tenant, ada.user_id, |p| p.platform_admin = true);
    let mut manager = f.s.user("manager@example.test").await;
    manager.system_permissions = vec![MANAGE_USERS.to_owned()];
    f.s.h.core.put_principal(manager.clone());
    assert_eq!(api(&f, "DELETE", &path_of(id), manager.user_id).await.status, 403);
    let mut platform = f.s.user("platform@example.test").await;
    platform.platform_admin = true;
    f.s.h.core.put_principal(platform.clone());
    assert_eq!(api(&f, "DELETE", &path_of(id), platform.user_id).await.status, 204);
    // And the holder themselves.
    f.s.h
        .core
        .change_principal(f.s.tenant, ada.user_id, |p| p.platform_admin = false);
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    f.s.h
        .core
        .change_principal(f.s.tenant, ada.user_id, |p| p.platform_admin = true);
    let id = f.links_of(ada.user_id).await[0].id;
    assert_eq!(api(&f, "DELETE", &path_of(id), ada.user_id).await.status, 204);
}

/// C14: an anonymized user's links are deleted by the user rule.
#[sqlx::test(migrations = false)]
async fn anonymization_deletes_links(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let ada = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    assert_eq!(f.links_of(ada.user_id).await.len(), 1);
    f.s.h
        .core
        .change_principal(f.s.tenant, ada.user_id, |p| p.status = "INACTIVE".to_owned());
    crate::sweeps::user_rule(&f.s.h.state, f.s.tenant_id(), ada.user_id)
        .await
        .unwrap();
    assert_eq!(f.links_of(ada.user_id).await.len(), 1, "a deactivation keeps the links");
    f.s.h.core.change_principal(f.s.tenant, ada.user_id, |p| {
        p.status = crate::sweeps::ANONYMIZED.to_owned()
    });
    crate::sweeps::user_rule(&f.s.h.state, f.s.tenant_id(), ada.user_id)
        .await
        .unwrap();
    assert!(f.links_of(ada.user_id).await.is_empty());
}

/// C14, S6: an unlink that commits while a callback waits for the user's lock wins: the callback
/// re-reads the link under the lock and refuses.
#[sqlx::test(migrations = false)]
async fn an_unlink_racing_a_callback_wins(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let ada = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    let id = f.links_of(ada.user_id).await[0].id;
    let mut tx =
        f.s.h
            .state
            .db
            .begin_tenant(&crate::store::scope(f.s.tenant_id()), kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let lock = crate::store::sql::lock_user(&mut tx, ada.user_id).await.unwrap();
    let mut jar = Jar::default();
    let callback = f.sign_in(&mut jar, |c| c);
    let unlink = async {
        f.s.wait_for_lock_waiters(1).await;
        assert!(links::delete(&mut tx, &lock, id).await.unwrap());
        tx.commit().await.unwrap();
    };
    let (answer, ()) = tokio::join!(callback, unlink);
    assert_eq!(refused_with(&f, &answer).await["reason"], "no-account");
    assert!(jar.session().is_none());
    assert!(f.links_of(ada.user_id).await.is_empty());
}

/// N6: links are found by (issuer, subject): a new provider row of the same issuer finds them and
/// the sign-in rewrites `provider`.
#[sqlx::test(migrations = false)]
async fn a_new_provider_of_the_same_issuer_finds_the_links(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    let ada = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    signed_in(&f.sign_in(&mut jar, |c| c).await);
    let before = f.links_of(ada.user_id).await;
    f.set_method(|m| m["provider"] = json!("corp-idp-2"));
    f.s.h.core.put_oidc_secret(f.s.tenant, "corp-idp-2", SECRET);
    let mut jar = Jar::default();
    let started = f.start(&mut jar, &[]).await;
    assert!(started.query["redirect_uri"].ends_with("/federation/callback/corp-idp-2"));
    f.issue(&started, "c1", None);
    let issuer = f.idp.issuer.clone();
    signed_in(
        &f.callback_at(
            &mut jar,
            "corp-idp-2",
            &[("code", "c1"), ("state", &started.query["state"]), ("iss", &issuer)],
        )
        .await,
    );
    let after = f.links_of(ada.user_id).await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, before[0].id);
    assert_eq!(after[0].provider, "corp-idp-2");
    assert!(after[0].last_sign_in_at.is_some());
}

/// Kn-dev spec p9/02 R33: the oidc method is judged on the user's live assignments, not the root
/// profile. A method limited to "Engineers": a user holding it only at a node (no root
/// assignment) signs in and the code binds that assignment; a user whose one live assignment is
/// the root of another profile is `method-not-offered`.
#[sqlx::test(migrations = false)]
async fn a_non_root_assignment_signs_in_by_federation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.set_method(|m| m["profiles"] = json!(["Engineers"]));
    let ada = f.s.user("ada@example.test").await;
    let mut jar = Jar::default();
    let refused = f.sign_in(&mut jar, |c| c).await;
    assert_eq!(refused_with(&f, &refused).await["reason"], "method-not-offered");

    f.s.h
        .core
        .remove_assignment(crate::testing::root_assignment(f.s.tenant, ada.user_id));
    let node = f.s.h.core.add_node("Engineering", None);
    let team =
        f.s.h
            .core
            .add_assignment(f.s.tenant, ada.user_id, node, "Engineers", &[]);
    let mut jar = Jar::default();
    let answer = f.sign_in(&mut jar, |c| c).await;
    signed_in(&answer);
    let issued = f.s.redeem(&answer.location_query()["code"]).await;
    assert_eq!(issued.status, 200, "{}", issued.body);
    let claims = super::oauth_resources::claims_of(issued.json()["access_token"].as_str().unwrap());
    assert_eq!(claims["org_assignment"], json!(team));
}

/// Kn-dev spec p9/02 R33: a federated sign-in's MFA rule is the profile of the assignment the
/// grant will bind, not the root's: a rule that asks a factor of "Engineers" only enrols a user
/// whose one live assignment holds it, though the root profile would not.
#[sqlx::test(migrations = false)]
async fn the_step_is_judged_on_the_bound_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = fed(pool, connect).await;
    f.set_method(|m| m["mfa"] = json!({"required": "profiles", "profiles": ["Engineers"]}));
    let ada = f.s.user("ada@example.test").await;
    signed_in(&f.sign_in(&mut Jar::default(), |c| c).await);

    f.s.h
        .core
        .remove_assignment(crate::testing::root_assignment(f.s.tenant, ada.user_id));
    let node = f.s.h.core.add_node("Engineering", None);
    f.s.h
        .core
        .add_assignment(f.s.tenant, ada.user_id, node, "Engineers", &[]);
    let page = f.sign_in(&mut Jar::default(), |c| c).await;
    assert!(crate::mfa::it::is_enrol_page(&page), "{}", page.body);
}

// -----------------------------------------------------------------------------------------------
// The MFA step (kn-dev spec p5/05 C1, C3, C6)
// -----------------------------------------------------------------------------------------------

mod backchannel;
mod discover;
mod node;

mod mfa {
    use super::*;
    use crate::it::password::hidden;
    use crate::mfa::flow::{CHALLENGE, CONTINUE, ENROL};
    use crate::mfa::it::{base32_decode, between, is_challenge_page, is_enrol_page, next_code, now_step, restarted};
    use crate::mfa::totp;

    /// The oidc method's rule `mfa`.
    fn rule(f: &Fed, mfa: Value) {
        f.set_method(|m| m["mfa"] = mfa);
    }

    fn with_amr(amr: &[&str]) -> impl FnOnce(Value) -> Value {
        let amr = json!(amr);
        move |mut claims| {
            claims["amr"] = amr;
            claims
        }
    }

    /// C3: `always` with an `acceptAmr` value the IdP's `amr` holds signs a user without a factor
    /// in with no enrolment; the entry's second factor is `idp`.
    #[sqlx::test(migrations = false)]
    async fn accepted_amr_skips_the_enrolment(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fed(pool, connect).await;
        f.s.user("ada@example.test").await;
        rule(&f, json!({"required": "always", "acceptAmr": ["hwk", "mfa"]}));
        let mut jar = Jar::default();
        signed_in(&f.sign_in(&mut jar, with_amr(&["mfa", "pwd"])).await);
        let succeeded = named(&f.s, "sign-in.succeeded").await;
        assert_eq!(succeeded.last().unwrap()["payload"]["details"]["secondFactor"], "idp");
    }

    /// C3: an `amr` with no listed value, or none, enrols.
    #[sqlx::test(migrations = false)]
    async fn amr_not_listed_enrols(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fed(pool, connect).await;
        f.s.user("ada@example.test").await;
        rule(&f, json!({"required": "always", "acceptAmr": ["hwk"]}));
        let page = f.sign_in(&mut Jar::default(), with_amr(&["pwd", "otp"])).await;
        assert!(is_enrol_page(&page), "{}", page.body);
        let page = f.sign_in(&mut Jar::default(), |c| c).await;
        assert!(is_enrol_page(&page), "{}", page.body);
    }

    /// C3, R1: an enrolled user is challenged whatever the IdP's `amr` says.
    #[sqlx::test(migrations = false)]
    async fn an_enrolled_user_is_challenged_whatever_the_amr(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fed(pool, connect).await;
        let ada = f.s.user("ada@example.test").await;
        f.s.seed_factor(ada.user_id).await;
        rule(&f, json!({"required": "always", "acceptAmr": ["mfa"]}));
        let page = f.sign_in(&mut Jar::default(), with_amr(&["mfa"])).await;
        assert!(is_challenge_page(&page), "{}", page.body);
    }

    /// C1, C6: with the rule `never`, an enrolled user's federated sign-in is challenged, and the
    /// code completes it.
    #[sqlx::test(migrations = false)]
    async fn an_enrolled_users_federated_sign_in_is_challenged(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fed(pool, connect).await;
        let ada = f.s.user("ada@example.test").await;
        let seed = f.s.seed_factor(ada.user_id).await;
        let mut jar = Jar::default();
        let page = f.sign_in(&mut jar, |c| c).await;
        assert!(is_challenge_page(&page), "{}", page.body);
        assert!(jar.session().is_none());
        let ticket = hidden(&page.body, "mfa_request");
        signed_in(
            &f.s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&seed))))
                .await,
        );
        assert!(jar.session().is_some());
        let succeeded = named(&f.s, "sign-in.succeeded").await;
        assert_eq!(succeeded.last().unwrap()["payload"]["details"]["secondFactor"], "totp");
    }

    /// C6: a pending link (by the verified email) is written only by the completion.
    #[sqlx::test(migrations = false)]
    async fn a_pending_link_is_written_only_at_completion(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fed(pool, connect).await;
        let ada = f.s.user("ada@example.test").await;
        rule(&f, json!({"required": "always"}));
        let mut jar = Jar::default();
        let page = f.sign_in(&mut jar, |c| c).await;
        assert!(is_enrol_page(&page), "{}", page.body);
        assert!(f.links_of(ada.user_id).await.is_empty());
        let ticket = hidden(&page.body, "mfa_request");
        let seed = base32_decode(between(&page.body, r#"id="mfa-secret">"#, "<"));
        let codes =
            f.s.mfa_post(
                &mut jar,
                ENROL,
                &ticket,
                Some(("code", &totp::code_of_step(&seed, now_step()))),
            )
            .await;
        assert_eq!(codes.status, 200, "{}", codes.body);
        assert!(f.links_of(ada.user_id).await.is_empty(), "not at the enrolment either");
        signed_in(&f.s.mfa_post(&mut jar, CONTINUE, &ticket, None).await);
        assert_eq!(f.links_of(ada.user_id).await.len(), 1);
    }

    /// C6: an identity unlinked while the ticket was open restarts the sign-in.
    #[sqlx::test(migrations = false)]
    async fn an_unlinked_identity_meanwhile_restarts(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = fed(pool, connect).await;
        let ada = f.s.user("ada@example.test").await;
        signed_in(&f.sign_in(&mut Jar::default(), |c| c).await);
        let seed = f.s.seed_factor(ada.user_id).await;
        let mut jar = Jar::default();
        let page = f.sign_in(&mut jar, |c| c).await;
        assert!(is_challenge_page(&page), "{}", page.body);
        let ticket = hidden(&page.body, "mfa_request");
        let mut admin = f.s.tdb.admin().await;
        sqlx::query("DELETE FROM identity.federated_identity WHERE tenant_id = $1 AND user_id = $2")
            .bind(f.s.tenant)
            .bind(ada.user_id)
            .execute(&mut admin)
            .await
            .unwrap();
        restarted(
            &f.s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&seed))))
                .await,
        );
    }
}
