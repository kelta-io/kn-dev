#![allow(clippy::unwrap_used, clippy::expect_used)]
//! The APNs client against an in-process HTTP/2 TLS stand-in (the test-only CA and `localhost`
//! certificate of `tests/fixtures/*.test-only.pem`).
use super::*;
use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _};
use std::sync::Mutex as StdMutex;

const CA: &[u8] = include_bytes!("../../../tests/fixtures/ca.test-only.pem");
const CERT: &[u8] = include_bytes!("../../../tests/fixtures/localhost.test-only.pem");
const KEY: &[u8] = include_bytes!("../../../tests/fixtures/localhost-key.test-only.pem");
const APP: &str = "ABCDE12345.io.example.app";

/// One request the stand-in saw: the path's token, the headers, the body, the HTTP version.
pub(crate) type Request = (String, HeaderMap, Vec<u8>, axum::http::Version);

/// What the stand-in saw.
#[derive(Clone, Default)]
pub(crate) struct Seen {
    pub(crate) requests: Arc<StdMutex<Vec<Request>>>,
}

/// The answer the stand-in gives per device token: `(status, reason, delay)`.
pub(crate) type Answers = Arc<StdMutex<HashMap<String, (u16, Option<&'static str>, Duration)>>>;

#[derive(Clone)]
struct Stand {
    seen: Seen,
    answers: Answers,
}

async fn device(
    State(stand): State<Stand>,
    Path(token): Path<String>,
    request: axum::extract::Request,
) -> (StatusCode, String) {
    let version = request.version();
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, 1 << 16).await.unwrap().to_vec();
    stand
        .seen
        .requests
        .lock()
        .unwrap()
        .push((token.clone(), parts.headers, body, version));
    let answer = stand.answers.lock().unwrap().get(&token).copied();
    let (status, reason, delay) = answer.unwrap_or((200, None, Duration::ZERO));
    tokio::time::sleep(delay).await;
    let body = reason.map_or_else(String::new, |reason| format!("{{\"reason\":\"{reason}\"}}"));
    (StatusCode::from_u16(status).unwrap(), body)
}

/// An HTTP/2-only TLS stand-in on a loopback port; answers its base URL.
pub(crate) async fn stand_in(seen: Seen, answers: Answers) -> url::Url {
    let certs = CertificateDer::pem_slice_iter(CERT)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(KEY).unwrap();
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let router = Router::new()
        .route("/3/device/{token}", post(device))
        .with_state(Stand { seen, answers });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            let router = router.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(socket).await else {
                    return;
                };
                let service = hyper_util::service::TowerToHyperService::new(router);
                let _ = hyper_util::server::conn::auto::Builder::new(
                    hyper_util::rt::TokioExecutor::new(),
                )
                .http2_only()
                .serve_connection(hyper_util::rt::TokioIo::new(tls), service)
                .await;
            });
        }
    });
    url::Url::parse(&format!("https://localhost:{port}")).unwrap()
}

/// The test CA as the client's extra root.
pub(crate) fn roots() -> kn_egress::Roots {
    kn_egress::Roots::with_extra_pem(CA).unwrap()
}

/// A fresh `.p8`-shaped key (PEM) and its public half.
pub(crate) fn p8() -> (Secret<String>, kn_jose::PublicKey) {
    let (key, der) = kn_jose::SigningKey::generate().unwrap();
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        STANDARD.encode(der.expose())
    );
    (Secret::new(pem), key.public_key().clone())
}

fn token(n: u8) -> Secret<String> {
    Secret::new(format!("{n:02x}").repeat(32))
}

#[tokio::test]
async fn sends_with_token_auth_and_timeout() {
    let seen = Seen::default();
    let answers: Answers = Arc::default();
    answers.lock().unwrap().insert(
        token(2).expose().clone(),
        (200, None, Duration::from_secs(5)),
    );
    let base = stand_in(seen.clone(), answers).await;
    let client = Client::new(&roots()).unwrap();
    let (auth_key, public) = p8();
    let key = Key::new("ABCDE12345".into(), "KEY1234567".into(), &auth_key).unwrap();
    let provider = client.sign_token(APP, &key).unwrap();
    let device = token(1);
    let notification = Notification {
        base: &base,
        app_id: APP,
        device_token: &device,
        payload: br#"{"aps":{}}"#,
        collapse_id: "0192",
        timeout: Duration::from_secs(5),
    };
    assert_eq!(
        client.send(&notification, &provider).await,
        Outcome::Delivered
    );
    {
        let requests = seen.requests.lock().unwrap();
        let (path_token, headers, body, version) = &requests[0];
        assert_eq!(path_token, device.expose());
        assert_eq!(
            *version,
            axum::http::Version::HTTP_2,
            "APNs speaks HTTP/2 only"
        );
        assert_eq!(headers["apns-topic"], "io.example.app");
        assert_eq!(headers["apns-push-type"], "alert");
        assert_eq!(headers["apns-collapse-id"], "0192");
        assert_eq!(body.as_slice(), br#"{"aps":{}}"#);
        // The provider token: ES256 over `{alg, kid}.{iss, iat}`, verified with the key's public half.
        let bearer = headers["authorization"].to_str().unwrap();
        let jwt = bearer
            .strip_prefix("bearer ")
            .or(bearer.strip_prefix("Bearer "))
            .unwrap();
        let mut segments = jwt.split('.');
        let (header, claims, signature) = (
            segments.next().unwrap(),
            segments.next().unwrap(),
            segments.next().unwrap(),
        );
        let decoded = |part: &str| -> serde_json::Value {
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap()
        };
        assert_eq!(
            decoded(header),
            serde_json::json!({"alg": "ES256", "kid": "KEY1234567"})
        );
        assert_eq!(decoded(claims)["iss"], "ABCDE12345");
        assert!(public.verify(
            format!("{header}.{claims}").as_bytes(),
            &URL_SAFE_NO_PAD.decode(signature).unwrap()
        ));
    }
    // The token is cached for the app.
    assert_eq!(
        client.cached_token(APP).unwrap().expose(),
        provider.expose()
    );
    // A device whose answer is slower than the deadline is temporary, within the deadline.
    let slow = token(2);
    let started = Instant::now();
    let outcome = client
        .send(
            &Notification {
                device_token: &slow,
                timeout: Duration::from_millis(300),
                ..notification
            },
            &provider,
        )
        .await;
    assert_eq!(outcome, Outcome::Temporary);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn prunes_on_410_unregistered() {
    let seen = Seen::default();
    let answers: Answers = Arc::default();
    for (n, answer) in [
        (1, (410, Some("Unregistered"), Duration::ZERO)),
        (2, (400, Some("BadDeviceToken"), Duration::ZERO)),
        (3, (403, Some("InvalidProviderToken"), Duration::ZERO)),
        (4, (429, Some("TooManyRequests"), Duration::ZERO)),
        (5, (400, Some("PayloadTooLarge"), Duration::ZERO)),
    ] {
        answers
            .lock()
            .unwrap()
            .insert(token(n).expose().clone(), answer);
    }
    let base = stand_in(seen, answers).await;
    let client = Client::new(&roots()).unwrap();
    let (auth_key, _) = p8();
    let key = Key::new("ABCDE12345".into(), "KEY1234567".into(), &auth_key).unwrap();
    let provider = client.sign_token(APP, &key).unwrap();
    let mut outcomes = Vec::new();
    for n in 1..=5 {
        let device = token(n);
        outcomes.push(
            client
                .send(
                    &Notification {
                        base: &base,
                        app_id: APP,
                        device_token: &device,
                        payload: b"{}",
                        collapse_id: "x",
                        timeout: Duration::from_secs(5),
                    },
                    &provider,
                )
                .await,
        );
    }
    assert_eq!(
        outcomes,
        [
            Outcome::Unregistered,
            Outcome::Unregistered,
            Outcome::TokenRefused,
            Outcome::Temporary,
            Outcome::Rejected,
        ]
    );
    assert_eq!(outcome(503, b""), Outcome::Temporary);
    assert_eq!(outcome(400, b"not json"), Outcome::Rejected);
    // A refused token is dropped, so the next send signs a new one.
    client.drop_token(APP);
    assert!(client.cached_token(APP).is_none());
}

/// `true` only when `T: Debug` (an inherent const wins over the trait's when its bound holds).
struct Probe<T>(std::marker::PhantomData<T>);
trait NotDebug {
    const DEBUG: bool = false;
}
impl<T> NotDebug for Probe<T> {}
impl<T: std::fmt::Debug> Probe<T> {
    #[allow(dead_code)]
    const DEBUG: bool = true;
}

#[test]
fn the_key_is_a_secret_never_logged() {
    const { assert!(!Probe::<Key>::DEBUG, "the key has no Debug") };
    const {
        assert!(
            !Probe::<Client>::DEBUG,
            "the client (its tokens) has no Debug"
        )
    };
    const { assert!(Probe::<String>::DEBUG, "the probe sees Debug") };
    let (auth_key, _) = p8();
    assert!(
        !format!("{auth_key:?}").contains("PRIVATE KEY"),
        "the vault's answer is a Secret"
    );
    let key = Key::new("ABCDE12345".into(), "KEY1234567".into(), &auth_key).unwrap();
    let token = key.provider_token(1_700_000_000).unwrap();
    let body: String = auth_key
        .expose()
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    assert!(
        !token.contains(&body[..40]),
        "the token never carries the key"
    );
    // Anything that is not a P-256 PKCS#8 key, or a bad id, makes no key.
    assert!(
        Key::new(
            "ABCDE12345".into(),
            "KEY1234567".into(),
            &Secret::new("x".into())
        )
        .is_none()
    );
    assert!(Key::new("abc".into(), "KEY1234567".into(), &auth_key).is_none());
}
