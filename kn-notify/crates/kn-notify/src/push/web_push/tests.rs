#![allow(clippy::unwrap_used)]
use super::*;
use aws_lc_rs::{
    aead, agreement, hmac,
    signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey},
};
use futures::future::BoxFuture;
use std::{
    net::IpAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::UNIX_EPOCH,
};

const ORIGIN: &str = "https://push.example.test";
const ENDPOINT: &str = "https://push.example.test/api/private-capability";
const POINT: &str =
    "BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU";
const UA: &str =
    "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
const UA_PRIVATE: &str = "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94";
const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";

fn key() -> (Properties, Secret<String>) {
    let mut scalar = [0u8; 32];
    scalar[31] = 1;
    let key=Properties::parse(&serde_json::json!({"appId":"kca_00000000000000000000000001","origin":"https://app.example.test","keyVersion":"1","publicKey":POINT,"contact":"mailto:push@example.test","state":"current"})).unwrap();
    (key, Secret::new(URL_SAFE_NO_PAD.encode(scalar)))
}
fn payload() -> Payload<'static> {
    Payload::new(
        Uuid::from_u128(42),
        "Available",
        "A slot has opened",
        "/facility/42",
    )
    .unwrap()
}
fn policy() -> ProviderPolicy {
    ProviderPolicy::synthetic(&[ORIGIN], &[]).unwrap()
}
fn sub() -> Subscription {
    Subscription::checked(ENDPOINT.into(), UA.into(), AUTH.into(), policy().origins()).unwrap()
}

/// Independent RFC receiver derivation uses HMAC directly instead of the sender's HKDF helpers.
fn receiver_hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data)
        .as_ref()
        .to_vec()
}
fn decrypt(body: &[u8]) -> Vec<u8> {
    assert_eq!(u32::from_be_bytes(body[16..20].try_into().unwrap()), 4096);
    assert_eq!(body[20], 65);
    let public = &body[21..86];
    let key = agreement::PrivateKey::from_private_key(
        &agreement::ECDH_P256,
        &URL_SAFE_NO_PAD.decode(UA_PRIVATE).unwrap(),
    )
    .unwrap();
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, public);
    let shared = agreement::agree(&key, peer, (), |shared| Ok(shared.to_vec())).unwrap();
    let ua = URL_SAFE_NO_PAD.decode(UA).unwrap();
    let auth = URL_SAFE_NO_PAD.decode(AUTH).unwrap();
    let prk = receiver_hmac(&auth, &shared);
    let ikm = receiver_hmac(
        &prk,
        &[b"WebPush: info\0".as_slice(), &ua, public, &[1]].concat(),
    );
    let prk = receiver_hmac(&body[..16], &ikm);
    let cek = receiver_hmac(&prk, b"Content-Encoding: aes128gcm\0\x01");
    let nonce = receiver_hmac(&prk, b"Content-Encoding: nonce\0\x01");
    let key =
        aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek[..16]).unwrap());
    let mut ciphertext = body[86..].to_vec();
    let plaintext = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce[..12].try_into().unwrap()),
            aead::Aad::empty(),
            &mut ciphertext,
        )
        .unwrap();
    assert_eq!(plaintext.last(), Some(&2));
    plaintext[..plaintext.len() - 1].to_vec()
}

#[test]
fn independent_receiver_decrypts_closed_payload_and_fresh_attempts() {
    let payload = payload();
    let bytes = payload.encoded().unwrap();
    let one = crypto::encrypt(&bytes, &sub()).unwrap();
    let two = crypto::encrypt(&bytes, &sub()).unwrap();
    assert_ne!(&one[..16], &two[..16]);
    assert_ne!(&one[21..86], &two[21..86]);
    for record in [one, two] {
        let plaintext: serde_json::Value = serde_json::from_slice(&decrypt(&record)).unwrap();
        assert_eq!(
            plaintext,
            serde_json::json!({"messageId":Uuid::from_u128(42),"title":"Available","body":"A slot has opened","route":"/facility/42"})
        );
        assert!(record.len() <= 4096);
    }
    for route in [
        "//evil.test/",
        "https://evil.test/",
        "/../a",
        "/a/./b",
        "/a%2fb",
        "/a%2e%2e/b",
        "/a\\b",
        "/a?x=1",
        "/a#frag",
        "",
        "items/42",
    ] {
        assert!(!is_path(route), "{route}");
        assert!(Payload::new(Uuid::from_u128(42), "a", "b", route).is_err());
    }
    assert!(Payload::new(Uuid::from_u128(42), "a", &"x".repeat(4000), "/dashboard").is_err());
    for title in ["line\nbreak", "line\rbreak", "line\r\nbreak"] {
        assert!(Payload::new(Uuid::from_u128(42), title, "body", "/dashboard").is_err());
    }
}

#[test]
fn vapid_signature_binds_exact_origin_and_contact() {
    let (properties, private) = key();
    let now = UNIX_EPOCH + Duration::from_secs(1000);
    let auth = crypto::vapid(&properties, &private, ORIGIN, now).unwrap();
    let (jwt, point) = auth
        .expose()
        .strip_prefix("vapid t=")
        .unwrap()
        .split_once(", k=")
        .unwrap();
    assert_eq!(point, POINT);
    let (input, signature) = jwt.rsplit_once('.').unwrap();
    let (header, claims) = input.split_once('.').unwrap();
    let header: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).unwrap()).unwrap();
    let claims: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).unwrap()).unwrap();
    assert_eq!(header, serde_json::json!({"alg":"ES256","typ":"JWT"}));
    assert_eq!(
        claims,
        serde_json::json!({"aud":ORIGIN,"exp":4600,"sub":"mailto:push@example.test"})
    );
    UnparsedPublicKey::new(
        &ECDSA_P256_SHA256_FIXED,
        URL_SAFE_NO_PAD.decode(POINT).unwrap(),
    )
    .verify(
        input.as_bytes(),
        &URL_SAFE_NO_PAD.decode(signature).unwrap(),
    )
    .unwrap();
    let wrong = Secret::new(URL_SAFE_NO_PAD.encode([4; 32]));
    assert_eq!(
        crypto::vapid(&properties, &wrong, ORIGIN, now),
        Err(Error::Crypto)
    );
    let request = prepare(
        Url::parse(ENDPOINT).unwrap(),
        Delivery {
            subscription: &sub(),
            key: &properties,
            private_key: &private,
            payload: &payload(),
            ttl: 60,
        },
        now,
    )
    .unwrap();
    assert_eq!(request.headers()[header::CONTENT_ENCODING], "aes128gcm");
    assert_eq!(request.headers()["ttl"], "60");
    assert_eq!(
        request.headers()["topic"],
        URL_SAFE_NO_PAD.encode(Uuid::from_u128(42).as_bytes())
    );
    assert!(request.headers()[header::AUTHORIZATION].is_sensitive());
    assert!(!format!("{request:?}").contains("private-capability"));
    assert!(!format!("{request:?}").contains("vapid t="));
}

#[derive(Clone)]
struct Answers {
    calls: Arc<AtomicUsize>,
    answers: Vec<Vec<IpAddr>>,
}
impl kn_egress::Lookup for Answers {
    fn lookup(&self, host: String, port: u16) -> BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
        assert_eq!(host, "push.example.test");
        assert_eq!(port, 443);
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.answers[index].clone();
        Box::pin(async move { Ok(answer) })
    }
}
fn resolver(answers: &[&[&str]]) -> (Egress, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let answers = answers
        .iter()
        .map(|answer| answer.iter().map(|s| s.parse().unwrap()).collect())
        .collect();
    let egress = Egress::new(&kn_egress::Roots::webpki())
        .unwrap()
        .with_lookup(Answers {
            calls: calls.clone(),
            answers,
        });
    (egress, calls)
}

#[tokio::test]
async fn enrollment_preflight_and_delivery_rebind_fail_closed() {
    let (egress, calls) = resolver(&[&["8.8.8.8"], &["8.8.8.8", "169.254.169.254"]]);
    let policy = policy();
    let subscription = policy
        .enrollment(&egress, ENDPOINT.into(), UA.into(), AUTH.into())
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let (properties, private) = key();
    assert_eq!(
        send(
            &egress,
            &policy,
            Delivery {
                subscription: &subscription,
                key: &properties,
                private_key: &private,
                payload: &payload(),
                ttl: 60
            },
            UNIX_EPOCH
        )
        .await,
        Err(Error::Destination)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // An origin that is not on the reviewed list is refused before any lookup.
    assert!(
        Providers::reviewed()
            .policy(&[])
            .unwrap()
            .enrollment(&egress, ENDPOINT.into(), UA.into(), AUTH.into())
            .await
            .is_err()
    );
    for endpoint in [
        "https://push.example.test.evil.test/token",
        "https://push.example.test:444/token",
        "https://@push.example.test/token",
        "https://169.254.169.254/token",
    ] {
        assert!(
            policy
                .enrollment(&egress, endpoint.into(), UA.into(), AUTH.into())
                .await
                .is_err()
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    for address in [
        "127.0.0.1",
        "10.0.0.1",
        "::ffff:127.0.0.1",
        "fc00::1",
        "fe80::1",
        "fec0::1",
        "192.88.99.1",
        "224.0.0.1",
    ] {
        let (egress, _) = resolver(&[&[address]]);
        assert!(
            policy
                .enrollment(&egress, ENDPOINT.into(), UA.into(), AUTH.into())
                .await
                .is_err()
        );
    }
    let extended = ProviderPolicy::synthetic(&[ORIGIN], &["8.8.8.0/24".into()]).unwrap();
    let (egress, _) = resolver(&[&["8.8.8.8"]]);
    assert!(
        extended
            .enrollment(&egress, ENDPOINT.into(), UA.into(), AUTH.into())
            .await
            .is_err()
    );
}

#[test]
fn provider_outcomes_are_static_and_retry_delay_is_bounded() {
    let mut headers = HeaderMap::new();
    headers.insert(header::RETRY_AFTER, HeaderValue::from_static("99999999"));
    assert_eq!(
        classify(StatusCode::TOO_MANY_REQUESTS, &headers, UNIX_EPOCH),
        Outcome::Retry(MAX_RETRY)
    );
    assert_eq!(
        classify(
            StatusCode::SERVICE_UNAVAILABLE,
            &HeaderMap::new(),
            UNIX_EPOCH
        ),
        Outcome::Retry(Duration::ZERO)
    );
    assert_eq!(
        classify(StatusCode::CREATED, &headers, UNIX_EPOCH),
        Outcome::Accepted
    );
    assert_eq!(
        classify(StatusCode::GONE, &headers, UNIX_EPOCH),
        Outcome::Gone
    );
    assert_eq!(
        classify(StatusCode::NOT_FOUND, &headers, UNIX_EPOCH),
        Outcome::Gone
    );
    assert_eq!(
        classify(StatusCode::TEMPORARY_REDIRECT, &headers, UNIX_EPOCH),
        Outcome::Rejected
    );
    assert_eq!(
        classify(StatusCode::UNAUTHORIZED, &headers, UNIX_EPOCH),
        Outcome::Rejected
    );
}
