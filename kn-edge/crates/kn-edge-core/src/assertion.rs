//! The `Kn-Assertion` signer (spec p1/10 → Forwarding → Assertion; spec 06 Caller identity
//! contract).
//!
//! Every forwarded request to a tenant carries a fresh ES256 compact JWS, signed with
//! `aws-lc-rs`: header `{"alg": "ES256", "typ": "JWT", "kid"}` with `kid` the RFC 7638 thumbprint
//! of the signing key's public key (the same `kid` as `kn_service::assertion::thumbprint`);
//! claims `iss` `kn-edge`, `aud` the route's service, `iat` now, `exp` = `iat` + 30 s, `tid`,
//! `sub` and `amr` when a credential was verified, with `nid` and `aid`, the org node and the
//! assignment the credential is bound to (kn-dev spec p9/02 R26, C13), `htm` the method and `htu` the path and query
//! as forwarded, `cip` the client address the edge resolved (kn-dev spec p2/11 C16; canonical, so
//! an IPv4-mapped address reads as IPv4). On a `ws` or `sse` route also `cexp` and `cjti`, the access token's `exp` and `jti`, so
//! the service can end the socket at expiry and on revocation without seeing the token (kn-dev
//! spec p2/02 E10). On an acting module route (`actsFor: "caller"`, kn-dev spec p5/01 C13) the
//! source credential: `cexp` and `cjti` for an access token, `cexp` and `cpid` (the PAT's id) for
//! a PAT; no other route carries `cpid`. A delegated token signs `amr` `delegated` and `act`, the
//! acting principal (C14). The key is a `Secret`; the assertion value is never logged.

use std::net::IpAddr;
use std::sync::Arc;

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::{SecureRandom as _, SystemRandom};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use kn_config::Secret;
use kn_service::assertion::{Binding, web_enrollment};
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

/// The `amr` of a delegated token (kn-dev spec p5/01 C14): a module's install acting for `sub`.
pub const AMR_DELEGATED: &str = "delegated";

/// The `amr` of a user token issued to a connected app by the code flow (kn-dev spec p5/08 C17):
/// a person acts through an app, so every rule written `amr != "oidc"` binds it.
pub const AMR_APP: &str = "app";

/// The `amr` of a staff impersonation token (kn-dev spec p10/14 R41, R45): a staff user acting as
/// `sub`; every rule written `amr != "oidc"` binds it.
pub const AMR_IMPERSONATION: &str = "impersonation";

/// The header of an edge call (kn-dev spec p9/10 R18): the one call the edge signs for itself,
/// core's `GET /internal/custom-hosts/{host}/certificate`.
pub const EDGE_CALL_HEADER: &str = "kn-system-call";

/// The JOSE `typ` of an edge call.
pub const EDGE_CALL_TYP: &str = "kn-edge-call+jwt";

/// The `aud` of an edge call: the certificate route, fixed.
pub const EDGE_CALL_AUDIENCE: &str = "kn-internal://kn-core/internal/custom-hosts/certificate";

/// An edge call's lifetime (the verifier refuses more than 60 s).
pub const EDGE_CALL_LIFETIME_SECS: i64 = 30;

/// The credential an assertion names (kn-dev spec p2/02 E10, p5/01 C13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credential<'a> {
    /// `cexp` and `cjti`: an access token's `exp` and `jti` (`amr` `oidc`).
    AccessToken {
        /// `exp`, Unix seconds.
        expires_at: i64,
        /// `jti`.
        jti: &'a str,
    },
    /// `cexp` and `cpid`: a PAT's `expiresAt` and id (`amr` `pat`), only on an acting route.
    Pat {
        /// `expiresAt`, Unix seconds.
        expires_at: i64,
        /// The PAT's id.
        id: Uuid,
    },
}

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
    /// `nid` and `aid`, exactly with `subject` (kn-dev spec p9/02 R26, C13): the org node and the
    /// assignment the credential is bound to. A subject without one is never signed.
    pub binding: Option<Binding>,
    /// `amr` with `subject`: how the credential was verified, [`AMR_OIDC`], [`AMR_PAT`],
    /// [`AMR_SERVICE`] or [`AMR_DELEGATED`].
    pub amr: &'a str,
    /// `act` with `subject` and `amr` `delegated`: the acting principal (kn-dev spec p5/01 C14).
    pub actor: Option<Uuid>,
    /// `ro` with `amr` `impersonation` (kn-dev spec p10/14 R45): a read-only impersonation.
    pub read_only: bool,
    /// `htm`: the request method.
    pub method: &'a str,
    /// `htu`: the path and query exactly as forwarded.
    pub target: &'a str,
    /// `cip`: the resolved client address, the one value services and audit trust: unlike
    /// `X-Forwarded-For` it is inside the signature.
    pub client: IpAddr,
    /// `iat`, Unix seconds.
    pub now: i64,
    /// `cexp` with `cjti` or `cpid`, with `subject`: the stream's credential on a `ws` or `sse`
    /// route, the source credential on an acting route.
    pub credential: Option<Credential<'a>>,
    /// `rsrc` with `subject`, `amr` `app` and an access-token credential: the resource URI the
    /// edge checked a resource token's audience against (kn-dev spec p8/07 C5), on that resource
    /// route only.
    pub resource: Option<&'a str>,
    /// `capp` with `subject` and `amr` `app`: the connected app's client id the token was issued
    /// to, on every route (kn-dev spec p10/15 R15: core's per-app budget and its realtime
    /// handshake read it; p6/09 C2: a bulk job records the app that created it).
    pub app: Option<&'a str>,
    /// `rk` `ws`, with `subject`, `amr` `app` and an access-token credential: the route is a
    /// `ws` route, which is what lets kn-service admit an `app` token's `cexp` and `cjti` (kn-dev
    /// spec p10/15 R12).
    pub ws_app: bool,
    /// `hnid`: the org node of the custom host the request arrived on (kn-dev spec p9/10 R23),
    /// on a custom host only. It never changes `nid`/`aid`.
    pub host_node: Option<Uuid>,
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

    /// A fresh assertion. `None` if the signing primitive fails, or for a subject without a
    /// binding (or a binding without a subject), which the caller answers with `503`.
    pub fn sign(&self, claims: &Claims<'_>) -> Option<String> {
        self.sign_with_proofs(claims, None, None)
    }

    /// Sign only the exact web-discriminated native app POST. The transport must supply the
    /// complete bounded identity-encoded body it will replay verbatim to notify.
    pub(crate) fn sign_web_enrollment(&self, claims: &Claims<'_>, body: &[u8]) -> Option<String> {
        if claims.audience != web_enrollment::AUDIENCE
            || claims.method != "POST"
            || web_enrollment::target_slug(claims.target).is_none()
            || claims.amr != AMR_APP
            || claims.subject.is_none()
            || claims.binding.is_none()
            || claims.actor.is_some()
            || claims.read_only
            || claims.resource.is_some()
            || claims.ws_app
            || !matches!(claims.credential, Some(Credential::AccessToken { expires_at, .. }) if expires_at > claims.now)
            || !web_enrollment::parse_body(body).is_some_and(|parsed| claims.app == Some(parsed.app_id.as_str()))
        {
            return None;
        }
        let mut nonce = [0_u8; 16];
        self.rng.fill(&mut nonce).ok()?;
        let proof = web_enrollment::Proof::bind(nonce, body);
        self.sign_with_proofs(claims, Some(&proof), None)
    }

    /// Called only after the exact native route's Guest ledger debit has succeeded.
    pub(crate) fn sign_guest_media(
        &self,
        claims: &Claims<'_>,
        operation: kn_service::assertion::GuestMediaAdmission,
    ) -> Option<String> {
        if claims.audience != "kn-core"
            || claims.subject.is_some()
            || claims.binding.is_some()
            || claims.actor.is_some()
            || claims.credential.is_some()
            || claims.resource.is_some()
            || claims.app.is_some()
            || claims.host_node.is_some_and(|node| node != claims.tenant)
            || operation.edge_target(claims.method, claims.target).is_none()
        {
            return None;
        }
        self.sign_with_proofs(claims, None, Some(operation))
    }

    fn sign_with_proofs(
        &self,
        claims: &Claims<'_>,
        proof: Option<&web_enrollment::Proof>,
        guest_media: Option<kn_service::assertion::GuestMediaAdmission>,
    ) -> Option<String> {
        if claims.subject.is_some() != claims.binding.is_some() {
            return None;
        }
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
        if let Some(node) = claims.host_node {
            body["hnid"] = json!(node.to_string());
        }
        if let (Some(subject), Some(binding)) = (claims.subject, claims.binding) {
            body["sub"] = json!(subject.to_string());
            body["amr"] = json!(claims.amr);
            body["nid"] = json!(binding.node.to_string());
            body["aid"] = json!(binding.assignment.to_string());
            if let Some(actor) = claims.actor {
                body["act"] = json!(actor.to_string());
            }
            if claims.read_only && claims.amr == AMR_IMPERSONATION {
                body["ro"] = json!(true);
            }
            match claims.credential {
                Some(Credential::AccessToken { expires_at, jti }) => {
                    body["cexp"] = json!(expires_at);
                    body["cjti"] = json!(jti);
                }
                Some(Credential::Pat { expires_at, id }) => {
                    body["cexp"] = json!(expires_at);
                    body["cpid"] = json!(id.to_string());
                }
                None => {}
            }
            if let (Some(resource), Some(Credential::AccessToken { .. })) = (claims.resource, claims.credential) {
                body["rsrc"] = json!(resource);
            }
            if let (Some(app), AMR_APP) = (claims.app, claims.amr) {
                body["capp"] = json!(app);
            }
            if claims.ws_app
                && claims.amr == AMR_APP
                && matches!(claims.credential, Some(Credential::AccessToken { .. }))
            {
                body["rk"] = json!("ws");
            }
        }
        if let Some(proof) = proof {
            body["webEnrollment"] = json!(proof);
        }
        if let Some(guest_media) = guest_media {
            body["guestMediaAdmission"] = json!(guest_media);
        }
        self.compact(&self.header, &body)
    }

    /// An edge call for `GET path` (kn-dev spec p9/10 R18): header `{"alg": "ES256", "typ":
    /// "kn-edge-call+jwt", "kid"}` with the assertion key's `kid`, claims `iss` and `sub`
    /// `kn-edge`, `aud` [`EDGE_CALL_AUDIENCE`], `htm` `GET`, `htu` the exact path, a fresh `jti`,
    /// `iat` now and `exp` 30 s later. No `tid`: the call is the edge's own. The value is never
    /// logged.
    pub fn sign_edge_call(&self, path: &str, now: i64) -> Option<String> {
        let header = URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&json!({"alg": "ES256", "typ": EDGE_CALL_TYP, "kid": &*self.kid})).ok()?);
        let body = json!({
            "iss": kn_service::assertion::ISSUER,
            "sub": kn_service::assertion::ISSUER,
            "aud": EDGE_CALL_AUDIENCE,
            "htm": "GET",
            "htu": path,
            "jti": Uuid::new_v4().to_string(),
            "iat": now,
            "exp": now + EDGE_CALL_LIFETIME_SECS,
        });
        self.compact(&header, &body)
    }

    fn compact(&self, header: &str, body: &serde_json::Value) -> Option<String> {
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(body).ok()?);
        let signing_input = format!("{header}.{payload}");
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
            binding: subject.map(|subject| kn_service::assertion::testing::default_binding(tenant, subject)),
            method: "GET",
            target: "/acme/api/users?sort=-id",
            client: "203.0.113.7".parse().unwrap(),
            now: NOW,
            credential: None,
            amr: AMR_OIDC,
            actor: None,
            read_only: false,
            resource: None,
            app: None,
            ws_app: false,
            host_node: None,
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
        // Kn-dev spec p9/02 R26: the binding goes with `sub`, and never without it.
        let binding = kn_service::assertion::testing::default_binding(tenant, user);
        assert_eq!(body["nid"], binding.node.to_string());
        assert_eq!(body["aid"], binding.assignment.to_string());
        let unbound = Claims {
            binding: None,
            ..claims(tenant, Some(user))
        };
        assert_eq!(
            signer.sign(&unbound),
            None,
            "a subject is never signed without its binding"
        );
        let anonymous = Claims {
            binding: Some(binding),
            ..claims(tenant, None)
        };
        assert_eq!(
            signer.sign(&anonymous),
            None,
            "a binding is never signed without a subject"
        );
        let (_, body) = decode(&signer.sign(&claims(tenant, None)).unwrap());
        assert!(body.get("nid").is_none() && body.get("aid").is_none());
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
            binding: Some(Binding {
                node: Uuid::now_v7(),
                assignment: Uuid::now_v7(),
            }),
            method: "OPTIONS",
            target: &target,
            client: "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff".parse().unwrap(),
            now: NOW,
            credential: None,
            amr: AMR_OIDC,
            actor: None,
            read_only: false,
            resource: None,
            app: None,
            ws_app: false,
            // A custom host's `hnid` (kn-dev spec p9/10 R23) is part of the longest assertion.
            host_node: Some(Uuid::now_v7()),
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
        assert_eq!(
            verified.credential,
            Some(kn_service::assertion::Credential::AccessToken { expires_at: exp, jti })
        );
        // An http route: neither claim.
        let head = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        let Decision::Forward(plan) = edge.decide(&head, Phase::Ready).await else {
            panic!("not forwarded");
        };
        let (_, body) = decode(plan.assertion().unwrap());
        assert!(body.get("cexp").is_none() && body.get("cjti").is_none());
    }

    /// Kn-dev spec p5/05 C11: a `credential-issuance` route's assertion carries an access token's
    /// `cexp` and `cjti` (the service reads the token's grant), a PAT's none.
    #[tokio::test]
    async fn credential_issuance_route_adds_cjti() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let exp = jiff::Timestamp::now().as_second() + 300;
        let jti = Uuid::now_v7().to_string();
        let token = builder.token_with(|c| {
            c["exp"] = json!(exp);
            c["jti"] = json!(jti);
        });
        let head = testing::head(
            "POST",
            "/acme/api/me/tokens",
            &[("authorization", &format!("Bearer {token}"))],
        );
        let Decision::Forward(plan) = edge.decide(&head, Phase::Ready).await else {
            panic!("not forwarded");
        };
        let (_, body) = decode(plan.assertion().unwrap());
        assert_eq!(body["cexp"], exp);
        assert_eq!(body["cjti"], jti.as_str());
        assert!(body.get("cpid").is_none());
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

    // Acting routes (kn-dev spec p5/01 C13).

    /// An edge whose tenant `acme` serves [`testing::acting_module_routes`].
    async fn acting_edge(builder: &testing::EdgeBuilder) -> crate::Edge {
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::acting_module_routes()));
        builder.build_loaded().await
    }

    fn request(method: &str, path: &str, token: &str) -> crate::pipeline::RequestHead {
        testing::head(method, path, &[("authorization", &format!("Bearer {token}"))])
    }

    /// The assertion of a forwarded request, and kn-service's reading of it.
    fn forwarded(
        builder: &testing::EdgeBuilder,
        decision: Decision,
        method: &str,
        path: &str,
    ) -> (Value, kn_service::assertion::Assertion) {
        let Decision::Forward(plan) = decision else {
            panic!("not forwarded: {decision:?}");
        };
        let token = plan.assertion().unwrap();
        let (_, body) = decode(token);
        let keys =
            AssertionKeys::from_pems([Signer::from_pem(&builder.signing_key()).unwrap().public_key_pem()]).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(HEADER, HeaderValue::from_str(token).unwrap());
        let verified = Verifier::new(keys, "kn-core")
            .verify(
                &headers,
                &Method::from_bytes(method.as_bytes()).unwrap(),
                &path.parse::<Uri>().unwrap(),
            )
            .unwrap();
        (body, verified)
    }

    #[tokio::test]
    async fn an_acting_route_signs_the_source() {
        let builder = testing::EdgeBuilder::new();
        let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1);
        let (pat, _, doc) = builder.core.add_pat(builder.tenant, builder.user, expires);
        let edge = acting_edge(&builder).await;
        let exp = jiff::Timestamp::now().as_second() + 300;
        let jti = Uuid::now_v7().to_string();
        let token = builder.token_with(|c| {
            c["exp"] = json!(exp);
            c["jti"] = json!(jti);
        });
        for (method, path) in [
            ("POST", "/acme/modules/acc-x/act"),
            ("GET", "/acme/modules/acc-x/stream"),
        ] {
            // An access token: `cexp` and `cjti`, `amr` `oidc`.
            let (body, verified) = forwarded(
                &builder,
                edge.decide(&request(method, path, &token), Phase::Ready).await,
                method,
                path,
            );
            assert_eq!(
                (body["cexp"].clone(), body["cjti"].clone()),
                (json!(exp), json!(jti)),
                "{path}"
            );
            assert!(body.get("cpid").is_none(), "{path}");
            assert_eq!(
                verified.credential,
                Some(kn_service::assertion::Credential::AccessToken {
                    expires_at: exp,
                    jti: jti.clone()
                })
            );
            // A PAT: `cexp` and `cpid`, the PAT's id from the lookup, `amr` `pat`.
            let (body, verified) = forwarded(
                &builder,
                edge.decide(&request(method, path, &pat), Phase::Ready).await,
                method,
                path,
            );
            assert_eq!(body["amr"], "pat", "{path}");
            assert_eq!(body["cpid"], doc.id.to_string(), "{path}");
            assert_eq!(body["cexp"], doc.expires_at.as_second(), "{path}");
            assert!(body.get("cjti").is_none(), "{path}");
            assert_eq!(
                verified.credential,
                Some(kn_service::assertion::Credential::Pat {
                    expires_at: doc.expires_at.as_second(),
                    id: doc.id
                })
            );
        }
    }

    /// Kn-dev spec p6/09 C2: a `credential-source` route names the creating credential, a PAT's
    /// `cpid` and an app token's `capp`; a session's access token is named by nothing, and no
    /// other route names either.
    #[tokio::test]
    async fn a_credential_source_route_names_the_creating_credential() {
        let builder = testing::EdgeBuilder::new();
        let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1);
        let (pat, _, doc) = builder.core.add_pat(builder.tenant, builder.user, expires);
        let edge = builder.build_loaded().await;
        let client = "kca_01jz0000000000000000000000";
        let app = builder.token_with(|c| {
            c["auth_method"] = json!("app");
            c["client_id"] = json!(client);
        });
        let path = "/acme/api/bulk-jobs";
        let (body, verified) = forwarded(
            &builder,
            edge.decide(&request("POST", path, &pat), Phase::Ready).await,
            "POST",
            path,
        );
        assert_eq!(body["cpid"], doc.id.to_string());
        assert_eq!(
            verified.credential,
            Some(kn_service::assertion::Credential::Pat {
                expires_at: doc.expires_at.as_second(),
                id: doc.id
            })
        );
        assert_eq!(verified.app, None);
        let (body, verified) = forwarded(
            &builder,
            edge.decide(&request("POST", path, &app), Phase::Ready).await,
            "POST",
            path,
        );
        assert_eq!(
            (body["amr"].clone(), body["capp"].clone()),
            (json!("app"), json!(client))
        );
        assert_eq!((verified.app.as_deref(), verified.credential), (Some(client), None));
        let session = builder.token();
        let (body, _) = forwarded(
            &builder,
            edge.decide(&request("POST", path, &session), Phase::Ready).await,
            "POST",
            path,
        );
        for claim in ["cexp", "cjti", "cpid", "capp"] {
            assert!(body.get(claim).is_none(), "{claim}");
        }
        for token in [&pat, &app] {
            let other = "/acme/api/users";
            let (body, verified) = forwarded(
                &builder,
                edge.decide(&request("POST", other, token), Phase::Ready).await,
                "POST",
                other,
            );
            assert!(body.get("cpid").is_none(), "{body}");
            assert_eq!(verified.credential, None);
            // Kn-dev spec p10/15 R15: `capp` goes on every route for an `app` token, never for a PAT.
            assert_eq!(body.get("capp").is_some(), token == &app, "{body}");
            assert_eq!(verified.app.is_some(), token == &app);
        }
    }

    /// Kn-dev spec p10/15 R15: an `app` token's assertion names its app on every route the edge
    /// forwards, whatever the route's tags; no other caller's does.
    #[tokio::test]
    async fn capp_on_every_app_route() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let client = "kca_01jz0000000000000000000000";
        let app = builder.token_with(|c| {
            c["auth_method"] = json!("app");
            c["client_id"] = json!(client);
        });
        let session = builder.token();
        for path in ["/acme/api/users", "/acme/api/me", "/acme/api/bulk-jobs"] {
            let (body, verified) = forwarded(
                &builder,
                edge.decide(&request("GET", path, &app), Phase::Ready).await,
                "GET",
                path,
            );
            assert_eq!(body["capp"], client, "{path}");
            assert_eq!(verified.app.as_deref(), Some(client), "{path}");
            let (body, _) = forwarded(
                &builder,
                edge.decide(&request("GET", path, &session), Phase::Ready).await,
                "GET",
                path,
            );
            assert!(body.get("capp").is_none(), "{path}");
        }
    }

    /// Kn-dev spec p10/15 R12, R15: an `app` token on the realtime socket is forwarded with
    /// `capp`, `cexp`, `cjti` and `rk` `ws`, which kn-service reads back as the socket's
    /// credential; on an `sse` stream it stays refused.
    #[tokio::test]
    async fn app_ws_carries_capp() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let exp = jiff::Timestamp::now().as_second() + 300;
        let jti = Uuid::now_v7().to_string();
        let client = "kca_01jz0000000000000000000000";
        let token = builder.token_with(|c| {
            c["exp"] = json!(exp);
            c["jti"] = json!(jti);
            c["auth_method"] = json!("app");
            c["client_id"] = json!(client);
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
        assert_eq!(
            (&body["amr"], &body["capp"], &body["rk"], &body["cexp"], &body["cjti"]),
            (&json!("app"), &json!(client), &json!("ws"), &json!(exp), &json!(jti))
        );
        let keys =
            AssertionKeys::from_pems([Signer::from_pem(&builder.signing_key()).unwrap().public_key_pem()]).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(HEADER, HeaderValue::from_str(assertion).unwrap());
        let verified = Verifier::new(keys, "kn-core")
            .verify(&headers, &Method::GET, &"/acme/ws/realtime".parse::<Uri>().unwrap())
            .unwrap();
        assert_eq!(verified.app.as_deref(), Some(client));
        assert_eq!(
            verified.credential,
            Some(kn_service::assertion::Credential::AccessToken { expires_at: exp, jti })
        );
    }

    #[tokio::test]
    async fn no_other_route_signs_cpid() {
        let builder = testing::EdgeBuilder::new();
        let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1);
        let pat = builder.core.add_pat(builder.tenant, builder.user, expires).0;
        let edge = acting_edge(&builder).await;
        // A PAT on a core route and on a module `http` route that does not act: no credential.
        for path in ["/acme/api/users", "/acme/modules/acc-x/plans"] {
            let (body, verified) = forwarded(
                &builder,
                edge.decide(&request("GET", path, &pat), Phase::Ready).await,
                "GET",
                path,
            );
            assert_eq!(body["amr"], "pat", "{path}");
            for absent in ["cexp", "cjti", "cpid"] {
                assert!(body.get(absent).is_none(), "{path}: {absent}");
            }
            assert_eq!(verified.credential, None);
        }
        // An access token on a stream that does not act keeps `cjti`, never `cpid`.
        let token = builder.token();
        let (body, _) = forwarded(
            &builder,
            edge.decide(&request("GET", "/acme/modules/acc-x/events", &token), Phase::Ready)
                .await,
            "GET",
            "/acme/modules/acc-x/events",
        );
        assert!(body["cjti"].is_string() && body.get("cpid").is_none());
        // The signer itself: `cpid` only from a PAT credential.
        let signer = signer();
        let id = Uuid::now_v7();
        let pat_claims = Claims {
            amr: AMR_PAT,
            credential: Some(Credential::Pat {
                expires_at: NOW + 60,
                id,
            }),
            ..claims(Uuid::now_v7(), Some(Uuid::now_v7()))
        };
        let (_, body) = decode(&signer.sign(&pat_claims).unwrap());
        assert_eq!(body["cpid"], id.to_string());
        let (_, body) = decode(&signer.sign(&claims(Uuid::now_v7(), Some(Uuid::now_v7()))).unwrap());
        assert!(body.get("cpid").is_none());
    }

    #[tokio::test]
    async fn only_acting_sse_routes_admit_a_pat() {
        let builder = testing::EdgeBuilder::new();
        let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1);
        let pat = builder.core.add_pat(builder.tenant, builder.user, expires).0;
        let edge = acting_edge(&builder).await;
        // The acting `sse` route admits it.
        assert!(matches!(
            edge.decide(&request("GET", "/acme/modules/acc-x/stream", &pat), Phase::Ready)
                .await,
            Decision::Forward(_)
        ));
        // Any other `sse` route refuses it before a lookup, and so does the realtime socket.
        let lookups = builder.core.pat_calls();
        let Decision::Reply(reply) = edge
            .decide(&request("GET", "/acme/modules/acc-x/events", &pat), Phase::Ready)
            .await
        else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, 401);
        let socket = testing::head(
            "GET",
            "/acme/ws/realtime",
            &[
                ("upgrade", "websocket"),
                ("connection", "Upgrade"),
                ("sec-websocket-version", "13"),
                ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
                ("authorization", &format!("Bearer {pat}")),
            ],
        );
        let Decision::Reply(reply) = edge.decide(&socket, Phase::Ready).await else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, 401);
        assert_eq!(builder.core.pat_calls(), lookups, "no lookup");
    }

    /// Kn-dev spec p5/01 C14: a delegated token signs `amr` `delegated` and `act`, which
    /// kn-service's verifier reads; `act` goes only with `amr` `delegated`.
    #[test]
    fn a_delegated_token_signs_amr_delegated_and_act() {
        let signer = signer();
        let (tenant, user, actor) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let delegated = Claims {
            amr: AMR_DELEGATED,
            actor: Some(actor),
            ..claims(tenant, Some(user))
        };
        let token = signer.sign(&delegated).unwrap();
        let (_, body) = decode(&token);
        assert_eq!(body["amr"], "delegated");
        assert_eq!(body["act"], actor.to_string());
        assert!(verify(
            &signer,
            "kn-core",
            &token,
            "GET",
            "/acme/api/users?sort=-id",
            NOW + 1
        ));
        let (_, body) = decode(&signer.sign(&claims(tenant, Some(user))).unwrap());
        assert!(body.get("act").is_none());
    }

    /// Kn-dev spec p8/07 C5: a resource token's assertion signs `rsrc` beside `cexp` and `cjti`,
    /// which kn-service's verifier reads back; without an access-token credential nothing is
    /// signed.
    #[test]
    fn a_resource_token_signs_rsrc() {
        let signer = signer();
        let uri = "https://app.example.test/acme/modules/kn-mcp";
        let resource = Claims {
            amr: AMR_APP,
            credential: Some(Credential::AccessToken {
                expires_at: NOW + 600,
                jti: "0190a0b0-0000-7000-8000-000000000001",
            }),
            resource: Some(uri),
            ..claims(Uuid::now_v7(), Some(Uuid::now_v7()))
        };
        let token = signer.sign(&resource).unwrap();
        let (_, body) = decode(&token);
        assert_eq!(body["rsrc"], uri);
        assert_eq!(body["amr"], "app");
        assert!(verify(
            &signer,
            "kn-core",
            &token,
            "GET",
            "/acme/api/users?sort=-id",
            NOW + 1
        ));
        let bare = Claims {
            credential: None,
            ..resource
        };
        let (_, body) = decode(&signer.sign(&bare).unwrap());
        assert!(body.get("rsrc").is_none());
    }

    /// Kn-dev spec p6/09 C2: an `app` caller's client id is signed as `capp`, which kn-service's
    /// verifier reads back; with any other `amr` nothing is signed.
    #[test]
    fn an_app_signs_capp() {
        let signer = signer();
        let client = "kca_01jz0000000000000000000000";
        let app = Claims {
            amr: AMR_APP,
            app: Some(client),
            ws_app: false,
            ..claims(Uuid::now_v7(), Some(Uuid::now_v7()))
        };
        let token = signer.sign(&app).unwrap();
        let (_, body) = decode(&token);
        assert_eq!(body["capp"], client);
        assert!(verify(
            &signer,
            "kn-core",
            &token,
            "GET",
            "/acme/api/users?sort=-id",
            NOW + 1
        ));
        let (_, body) = decode(&signer.sign(&Claims { amr: AMR_PAT, ..app }).unwrap());
        assert!(body.get("capp").is_none());
    }

    /// Kn-dev spec p9/10 R23: `hnid` (the custom host's org node) is signed on a request that came
    /// through a custom host, and only there; the platform host's assertion has none.
    #[tokio::test]
    async fn hnid_on_custom_host_routes_only() {
        let builder = testing::EdgeBuilder::new();
        let node = Uuid::now_v7();
        builder
            .core
            .add_custom_host_at(testing::CUSTOM_HOST, builder.tenant, node);
        let edge = builder.build_loaded().await;
        let custom = edge
            .decide(
                &testing::authorized(&builder, "GET", "/api/users", &[("host", testing::CUSTOM_HOST)]),
                Phase::Ready,
            )
            .await;
        let claims = testing::assertion_claims(&custom).unwrap();
        assert_eq!(claims["hnid"], node.to_string());
        // The caller's own binding is unchanged beside it.
        assert_eq!(claims["nid"], builder.tenant.to_string());
        let platform = edge
            .decide(
                &testing::authorized(&builder, "GET", "/acme/api/users", &[]),
                Phase::Ready,
            )
            .await;
        let claims = testing::assertion_claims(&platform).unwrap();
        assert!(claims.get("hnid").is_none());
        assert!(matches!(platform, Decision::Forward(_)));
    }
}
