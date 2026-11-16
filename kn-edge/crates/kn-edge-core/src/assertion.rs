//! The `Kn-Assertion` signer (spec p1/10 → Forwarding → Assertion; spec 06 Caller identity
//! contract).
//!
//! Every forwarded request to a tenant carries a fresh ES256 compact JWS, signed with
//! `aws-lc-rs`: header `{"alg": "ES256", "typ": "JWT", "kid"}` with `kid` the RFC 7638 thumbprint
//! of the signing key's public key (the same `kid` as `kn_service::assertion::thumbprint`);
//! claims `iss` `kn-edge`, `aud` the route's service, `iat` now, `exp` = `iat` + 30 s, `tid`,
//! `sub` and `amr` when a credential was verified, `htm` the method and `htu` the path and query
//! as forwarded, `cip` the client address the edge resolved (kn-dev spec p2/11 C16; canonical, so
//! an IPv4-mapped address reads as IPv4). On a `ws` route also `cexp` and `cjti`, the access token's `exp` and `jti`, so
//! the service can end the socket at expiry and on revocation without seeing the token (kn-dev
//! spec p2/02 E10). The key is a `Secret`; the assertion value is never logged.

use std::net::IpAddr;
use std::sync::Arc;

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use kn_config::Secret;
use serde_json::json;
use uuid::Uuid;

/// The lifetime of every assertion: a protocol constant (the verifier refuses more than 60 s).
pub const LIFETIME_SECS: i64 = 30;

/// The `amr` of a kn-identity sign-in.
pub const AMR_OIDC: &str = "oidc";

/// The `amr` of a personal access token (kn-dev spec p2/01 → Edge, step 6).
pub const AMR_PAT: &str = "pat";

/// The `amr` of a module's service principal token (kn-dev spec p4/02 C23).
pub const AMR_SERVICE: &str = "service";

/// The DER prefix of a P-256 SubjectPublicKeyInfo, before the 65-byte uncompressed point.
const SPKI_P256_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce,
    0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// The claims of one assertion.
#[derive(Clone, Copy, Debug)]
pub struct Claims<'a> {
    /// `aud`: the route's service (`kn-core`, `kn-identity`, `kn-notify`, `kn-shell`).
    pub audience: &'a str,
    /// `tid`: the resolved tenant.
    pub tenant: Uuid,
    /// `sub`, with `amr`: the verified user, `None` for an anonymous request.
    pub subject: Option<Uuid>,
    /// `amr` with `subject`: how the credential was verified, [`AMR_OIDC`], [`AMR_PAT`] or
    /// [`AMR_SERVICE`].
    pub amr: &'a str,
    /// `htm`: the request method.
    pub method: &'a str,
    /// `htu`: the path and query exactly as forwarded.
    pub target: &'a str,
    /// `cip`: the resolved client address, the one value services and audit trust: unlike
    /// `X-Forwarded-For` it is inside the signature.
    pub client: IpAddr,
    /// `iat`, Unix seconds.
    pub now: i64,
    /// `cexp` and `cjti` on a `ws` route, with `subject`: the access token's `exp` and `jti`.
    pub credential: Option<(i64, &'a str)>,
}

/// The edge's signer.
#[derive(Clone)]
pub struct Signer {
    key: Arc<EcdsaKeyPair>,
    kid: Arc<str>,
    header: Arc<str>,
    rng: SystemRandom,
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signer").field("kid", &self.kid).finish_non_exhaustive()
    }
}

/// The RFC 7638 thumbprint of an uncompressed P-256 point.
fn thumbprint(point: &[u8]) -> String {
    let x = URL_SAFE_NO_PAD.encode(&point[1..33]);
    let y = URL_SAFE_NO_PAD.encode(&point[33..65]);
    let jwk = format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#);
    URL_SAFE_NO_PAD.encode(digest(&SHA256, jwk.as_bytes()).as_ref())
}

impl Signer {
    /// The signer of a PEM PKCS#8 P-256 private key (the bootstrap value, already checked).
    pub fn from_pem(pem: &Secret<String>) -> Result<Self, String> {
        let der = crate::bootstrap::pem_der(pem.expose(), "PRIVATE KEY")
            .ok_or_else(|| "the assertion signing key is not a PKCS#8 PEM block".to_owned())?;
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der)
            .map_err(|_| "the assertion signing key is not a P-256 private key".to_owned())?;
        let point = key.public_key().as_ref();
        if point.len() != 65 || point[0] != 0x04 {
            return Err("the assertion signing key has no uncompressed public point".into());
        }
        let kid = thumbprint(point);
        let header = URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&json!({"alg": "ES256", "typ": "JWT", "kid": kid})).unwrap_or_default());
        Ok(Self {
            key: Arc::new(key),
            kid: Arc::from(kid),
            header: Arc::from(header),
            rng: SystemRandom::new(),
        })
    }

    /// The `kid`: the RFC 7638 thumbprint of the public key.
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The public key as an SPKI `PUBLIC KEY` PEM block: what `KN_ASSERTION_PUBLIC_KEYS` lists,
    /// and what `kn serve` hands to its in-process verifiers.
    pub fn public_key_pem(&self) -> String {
        let mut der = SPKI_P256_PREFIX.to_vec();
        der.extend_from_slice(self.key.public_key().as_ref());
        let body = STANDARD.encode(der);
        let lines: Vec<&str> = body
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap_or_default())
            .collect();
        format!(
            "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
            lines.join("\n")
        )
    }

    /// A fresh assertion. `None` only if the signing primitive fails, which the caller answers
    /// with `503`.
    pub fn sign(&self, claims: &Claims<'_>) -> Option<String> {
        let mut body = json!({
            "iss": kn_service::assertion::ISSUER,
            "aud": claims.audience,
            "iat": claims.now,
            "exp": claims.now + LIFETIME_SECS,
            "tid": claims.tenant.to_string(),
            "htm": claims.method,
            "htu": claims.target,
            "cip": crate::client_ip::canonical(claims.client).to_string(),
        });
        if let Some(subject) = claims.subject {
            body["sub"] = json!(subject.to_string());
            body["amr"] = json!(claims.amr);
            if let Some((expires_at, jti)) = claims.credential {
                body["cexp"] = json!(expires_at);
                body["cjti"] = json!(jti);
            }
        }
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&body).ok()?);
        let signing_input = format!("{}.{payload}", self.header);
        let signature = self.key.sign(&self.rng, signing_input.as_bytes()).ok()?;
        Some(format!(
            "{signing_input}.{}",
            URL_SAFE_NO_PAD.encode(signature.as_ref())
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::{HeaderMap, HeaderValue, Method, Uri};
    use kn_service::assertion::{AssertionKeys, HEADER, Verifier};
    use serde_json::Value;

    use super::*;
    use crate::pipeline::{Decision, Phase};
    use crate::testing;

    const NOW: i64 = 1_800_000_000;

    fn signer() -> Signer {
        Signer::from_pem(&Secret::new(testing::signing_key_pem())).unwrap()
    }

    fn decode(token: &str) -> (Value, Value) {
        let mut parts = token.split('.');
        let header = URL_SAFE_NO_PAD.decode(parts.next().unwrap()).unwrap();
        let claims = URL_SAFE_NO_PAD.decode(parts.next().unwrap()).unwrap();
        (
            serde_json::from_slice(&header).unwrap(),
            serde_json::from_slice(&claims).unwrap(),
        )
    }

    fn verify(signer: &Signer, audience: &str, token: &str, method: &str, target: &str, now: i64) -> bool {
        let keys = AssertionKeys::from_pems([signer.public_key_pem()]).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(HEADER, HeaderValue::from_str(token).unwrap());
        Verifier::new(keys, audience)
            .verify_at(
                &headers,
                &Method::from_bytes(method.as_bytes()).unwrap(),
                &target.parse::<Uri>().unwrap(),
                now,
            )
            .is_ok()
    }

    fn claims<'a>(tenant: Uuid, subject: Option<Uuid>) -> Claims<'a> {
        Claims {
            audience: "kn-core",
            tenant,
            subject,
            method: "GET",
            target: "/acme/api/users?sort=-id",
            client: "203.0.113.7".parse().unwrap(),
            now: NOW,
            credential: None,
            amr: AMR_OIDC,
        }
    }

    #[test]
    fn claims_and_lifetime() {
        let signer = signer();
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        let token = signer.sign(&claims(tenant, Some(user))).unwrap();
        let (header, body) = decode(&token);
        assert_eq!(header["alg"], "ES256");
        assert_eq!(header["kid"], signer.kid());
        assert_eq!(body["iss"], "kn-edge");
        assert_eq!(body["aud"], "kn-core");
        assert_eq!(body["iat"], NOW);
        assert_eq!(body["exp"], NOW + 30);
        assert_eq!(body["tid"], tenant.to_string());
        assert_eq!(body["sub"], user.to_string());
        assert_eq!(body["amr"], "oidc");
        // kn-service's verifier accepts it, within its lifetime only.
        assert!(verify(
            &signer,
            "kn-core",
            &token,
            "GET",
            "/acme/api/users?sort=-id",
            NOW + 1
        ));
        assert!(!verify(
            &signer,
            "kn-core",
            &token,
            "GET",
            "/acme/api/users?sort=-id",
            NOW + 36
        ));
    }

    #[test]
    fn kid_is_rfc7638_thumbprint() {
        let signer = signer();
        let keys = AssertionKeys::from_pems([signer.public_key_pem()]).unwrap();
        assert_eq!(keys.kids(), [signer.kid()]);
        // RFC 7638 §3.1's member order and no whitespace, by hand.
        let pem = signer.public_key_pem();
        let der = crate::bootstrap::pem_der(&pem, "PUBLIC KEY").unwrap();
        let point = &der[SPKI_P256_PREFIX.len()..];
        let jwk = format!(
            r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#,
            URL_SAFE_NO_PAD.encode(&point[1..33]),
            URL_SAFE_NO_PAD.encode(&point[33..65])
        );
        assert_eq!(
            signer.kid(),
            URL_SAFE_NO_PAD.encode(digest(&SHA256, jwk.as_bytes()).as_ref())
        );
    }

    #[tokio::test]
    async fn tid_only_on_public_routes() {
        let signer = signer();
        let token = signer.sign(&claims(Uuid::now_v7(), None)).unwrap();
        let (_, body) = decode(&token);
        assert!(body.get("sub").is_none() && body.get("amr").is_none(), "{body}");
        assert!(verify(
            &signer,
            "kn-core",
            &token,
            "GET",
            "/acme/api/users?sort=-id",
            NOW
        ));
        // Through the pipeline: a public identity route and an anonymous optional route carry a
        // tid-only assertion; an authenticated route carries sub and amr.
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        for (head, authenticated) in [
            (
                testing::head("GET", "/acme/authorize", &[("host", "auth.example.test")]),
                false,
            ),
            (testing::head("GET", "/acme/api/tenants", &[]), false),
            (testing::authorized(&builder, "GET", "/acme/api/users", &[]), true),
        ] {
            let Decision::Forward(plan) = edge.decide(&head, Phase::Ready).await else {
                panic!("not forwarded");
            };
            let (_, body) = decode(plan.assertion().unwrap());
            assert_eq!(body["tid"], builder.tenant.to_string());
            assert_eq!(body.get("sub").is_some(), authenticated, "{body}");
            assert_eq!(body.get("amr").is_some(), authenticated, "{body}");
        }
    }

    #[tokio::test]
    async fn aud_is_the_route_service() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        for (head, service) in [
            (testing::authorized(&builder, "GET", "/acme/api/users", &[]), "kn-core"),
            (
                testing::head("GET", "/acme/authorize", &[("host", "auth.example.test")]),
                "kn-identity",
            ),
            (testing::head("GET", "/acme/home", &[]), "kn-shell"),
        ] {
            let Decision::Forward(plan) = edge.decide(&head, Phase::Ready).await else {
                panic!("not forwarded");
            };
            let (_, body) = decode(plan.assertion().unwrap());
            assert_eq!(body["aud"], service);
        }
    }

    /// The longest target `edge.request.max-target-bytes` allows (4096 bytes) signs an assertion
    /// under kn-service's 8 KiB cap, with the longest audience, method and a subject, and
    /// kn-service's verifier accepts it.
    #[tokio::test]
    async fn longest_target_fits_the_assertion_cap() {
        const CAP: usize = 8 * 1024;
        let prefix = "/acme/api/users?q=";
        let target = format!("{prefix}{}", "a%2Fb&c=".repeat(600))[..4096].to_owned();
        assert_eq!(target.len(), 4096);
        let signer = signer();
        let claims = Claims {
            audience: "kn-identity",
            tenant: Uuid::now_v7(),
            subject: Some(Uuid::now_v7()),
            method: "OPTIONS",
            target: &target,
            client: "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff".parse().unwrap(),
            now: NOW,
            credential: None,
            amr: AMR_OIDC,
        };
        let token = signer.sign(&claims).unwrap();
        assert!(token.len() < CAP, "{} bytes", token.len());
        assert!(verify(&signer, "kn-identity", &token, "OPTIONS", &target, NOW));
        // Through the pipeline: the setting's maximum is the default.
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let head = testing::authorized(&builder, "GET", &target, &[]);
        let Decision::Forward(plan) = edge.decide(&head, Phase::Ready).await else {
            panic!("not forwarded");
        };
        let token = plan.assertion().unwrap();
        assert!(token.len() < CAP, "{} bytes", token.len());
        let signer = Signer::from_pem(&builder.signing_key()).unwrap();
        let now = jiff::Timestamp::now().as_second();
        assert!(verify(&signer, "kn-core", token, "GET", &target, now));
    }

    /// Spec p2/11 C16: `cip` is the address step 4 resolved, signed. A client's `X-Forwarded-For`
    /// counts only behind a trusted proxy, and an IPv4-mapped address is signed as IPv4.
    #[tokio::test]
    async fn signs_the_resolved_client_address() {
        let builder = testing::EdgeBuilder::new();
        builder
            .layers
            .set_platform_value(crate::settings::TRUSTED_PROXIES, json!(["10.0.0.0/8"]));
        let edge = builder.build_loaded().await;
        let signer = Signer::from_pem(&builder.signing_key()).unwrap();
        let keys = AssertionKeys::from_pems([signer.public_key_pem()]).unwrap();
        let forwarded = "198.51.100.1, 203.0.113.9";
        for (peer, want) in [
            ("192.0.2.4", "192.0.2.4"),  // an untrusted peer: its header is ignored
            ("10.0.0.5", "203.0.113.9"), // a trusted proxy: the first untrusted hop
            ("::ffff:192.0.2.4", "192.0.2.4"),
        ] {
            let mut head = testing::authorized(&builder, "GET", "/acme/api/users", &[("x-forwarded-for", forwarded)]);
            head.peer = format!("[{peer}]:443")
                .parse()
                .unwrap_or_else(|_| format!("{peer}:443").parse().unwrap());
            let Decision::Forward(plan) = edge.decide(&head, Phase::Ready).await else {
                panic!("not forwarded");
            };
            let token = plan.assertion().unwrap();
            let (_, body) = decode(token);
            assert_eq!(body["cip"], want, "{peer}");
            let mut headers = HeaderMap::new();
            headers.insert(HEADER, HeaderValue::from_str(token).unwrap());
            let verified = Verifier::new(keys.clone(), "kn-core")
                .verify(&headers, &Method::GET, &"/acme/api/users".parse::<Uri>().unwrap())
                .unwrap();
            assert_eq!(verified.client_ip, Some(want.parse().unwrap()), "{peer}");
        }
        // A public route signs it too: kn-identity's admission keys on it before any credential.
        let Decision::Forward(plan) = edge
            .decide(
                &testing::head("GET", "/acme/authorize", &[("host", "auth.example.test")]),
                Phase::Ready,
            )
            .await
        else {
            panic!("not forwarded");
        };
        let (_, body) = decode(plan.assertion().unwrap());
        assert!(body["cip"].is_string(), "{body}");
    }

    /// kn-dev spec p2/02 E10: a `ws` route's assertion carries the token's `exp` and `jti` as
    /// `cexp` and `cjti`, which kn-service's verifier reads as the socket's credential; an `http`
    /// route's carries neither.
    #[tokio::test]
    async fn ws_route_adds_cexp_and_cjti() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let exp = jiff::Timestamp::now().as_second() + 300;
        let jti = Uuid::now_v7().to_string();
        let token = builder.token_with(|c| {
            c["exp"] = json!(exp);
            c["jti"] = json!(jti);
        });
        let entry = format!("kn.realtime.v1, kn.bearer.{token}");
        let head = testing::head(
            "GET",
            "/acme/ws/realtime",
            &[
                ("upgrade", "websocket"),
                ("connection", "Upgrade"),
                ("sec-websocket-version", "13"),
                ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
                ("sec-websocket-protocol", &entry),
            ],
        );
        let Decision::Forward(plan) = edge.decide(&head, Phase::Ready).await else {
            panic!("not forwarded");
        };
        let assertion = plan.assertion().unwrap();
        let (_, body) = decode(assertion);
        assert_eq!(body["cexp"], exp);
        assert_eq!(body["cjti"], jti.as_str());
        assert_eq!(body["amr"], "oidc");
        let keys =
            AssertionKeys::from_pems([Signer::from_pem(&builder.signing_key()).unwrap().public_key_pem()]).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(HEADER, HeaderValue::from_str(assertion).unwrap());
        let verified = Verifier::new(keys, "kn-core")
            .verify(&headers, &Method::GET, &"/acme/ws/realtime".parse::<Uri>().unwrap())
            .unwrap();
        let credential = verified.credential.unwrap();
        assert_eq!((credential.expires_at, credential.jti), (exp, jti));
        // An http route: neither claim.
        let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        let Decision::Forward(plan) = edge.decide(&head, Phase::Ready).await else {
            panic!("not forwarded");
        };
        let (_, body) = decode(plan.assertion().unwrap());
        assert!(body.get("cexp").is_none() && body.get("cjti").is_none());
    }

    #[tokio::test]
    async fn htm_and_htu_match_the_forwarded_request() {
        let builder = testing::EdgeBuilder::new().issuer("https://app.example.test/auth");
        let edge = builder.build_loaded().await;
        let signer = Signer::from_pem(&builder.signing_key()).unwrap();
        let now = jiff::Timestamp::now().as_second();
        for (head, method, target, audience) in [
            (
                testing::authorized(&builder, "DELETE", "/acme/api/users/u1?force=true", &[]),
                "DELETE",
                "/acme/api/users/u1?force=true",
                "kn-core",
            ),
            (
                testing::head("GET", "/auth/acme/authorize?client_id=spa", &[]),
                "GET",
                "/acme/authorize?client_id=spa",
                "kn-identity",
            ),
        ] {
            let Decision::Forward(plan) = edge.decide(&head, Phase::Ready).await else {
                panic!("not forwarded");
            };
            assert_eq!(plan.target, target.as_bytes());
            let token = plan.assertion().unwrap();
            let (_, body) = decode(token);
            assert_eq!(body["htm"], method);
            assert_eq!(body["htu"], target);
            assert!(verify(&signer, audience, token, method, target, now));
            // Another method or target is refused by the verifier.
            assert!(!verify(&signer, audience, token, "PUT", target, now));
            assert!(!verify(&signer, audience, token, method, "/acme/api/other", now));
        }
    }
}
