//! The bot challenge (kn-dev spec p5/11 → Bot challenge): a self-hosted proof of work in the
//! ALTCHA format, so a tenant's frontend can use the open-source widget and nothing calls a third
//! party.
//!
//! - **Issue** (`POST I/bot-challenges`, under p2/11's pre-authentication admission): `salt` is 12
//!   CSPRNG bytes in hex plus `?expires=<unix seconds>`; `number` is uniform in `0..=maxnumber`;
//!   `challenge` = hex(SHA-256(`salt` ‖ decimal `number`)); `signature` = hex(HMAC-SHA-256(key,
//!   tenant id ‖ `challenge`)). The key is HKDF-SHA-256 of `KN_IDENTITY_HASH_KEY` with info
//!   [`KEY_INFO`], so every replica derives the same key and no new secret exists. The route keeps
//!   no state.
//! - **Verify** ([`verify`]), in order: decodable, `algorithm` `SHA-256`, the signature for this
//!   tenant (constant time), the salt's expiry, the solution (constant time), then the challenge is
//!   claimed once: a create-if-absent of `bc.<challenge>` in `KN_IDENTITY_CHALLENGES`, so one
//!   solution passes once across every replica. The KV unreachable fails closed.

use aws_lc_rs::hkdf;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use kn_config::Secret;
use kn_jsonapi::{Document, ErrorObject, Resource};
use kn_service::RequestId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::kv::{Bucket, KvError, KvStore};
use crate::util::{ct_eq, hex, hmac_sha256, random_below, random_bytes, sha256_hex};
use crate::web::{AppState, api_error, create_attributes, resolve};

/// The route's path below `I`.
pub const PATH: &str = "/bot-challenges";
/// The resource type.
pub const TYPE: &str = "bot-challenges";
/// The HKDF info of the signing key.
pub const KEY_INFO: &[u8] = b"kn-identity bot-challenge v1";
/// The only algorithm.
pub const ALGORITHM: &str = "SHA-256";
/// The longest solution read (base64 of a small JSON object).
pub const MAX_SOLUTION_BYTES: usize = 2048;
/// The replay marker's value bound.
const MARKER_BYTES: usize = 128;

/// The signing key, derived from `KN_IDENTITY_HASH_KEY`.
pub struct ChallengeKey(Secret<[u8; 32]>);

impl std::fmt::Debug for ChallengeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChallengeKey(<redacted>)")
    }
}

struct KeyLength;

impl hkdf::KeyType for KeyLength {
    fn len(&self) -> usize {
        32
    }
}

impl ChallengeKey {
    /// HKDF-SHA-256 of `hash_key` (no salt) with info [`KEY_INFO`].
    pub fn derive(hash_key: &Secret<Vec<u8>>) -> Self {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &[]).extract(hash_key.expose());
        let mut key = [0_u8; 32];
        // A 32-byte output of SHA-256's HKDF cannot fail (it is at most 255 hash lengths).
        if let Ok(okm) = prk.expand(&[KEY_INFO], KeyLength) {
            let _ = okm.fill(&mut key);
        }
        Self(Secret::new(key))
    }

    /// hex(HMAC-SHA-256(key, tenant id ‖ challenge)); the tenant id in its hyphenated form.
    pub fn sign(&self, tenant: Uuid, challenge: &str) -> String {
        let mut message = tenant.hyphenated().to_string().into_bytes();
        message.extend_from_slice(challenge.as_bytes());
        hex(&hmac_sha256(self.0.expose(), &message))
    }
}

/// One issued challenge (ALTCHA's `challengejson`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    /// Always [`ALGORITHM`].
    pub algorithm: String,
    /// hex(SHA-256(salt ‖ number)).
    pub challenge: String,
    /// The largest number a solver tries.
    pub maxnumber: u64,
    /// 24 hex characters and `?expires=<unix seconds>`.
    pub salt: String,
    /// The tenant-bound signature of `challenge`.
    pub signature: String,
}

/// A new challenge for `tenant`, expiring at `expires` (unix seconds).
pub fn issue(key: &ChallengeKey, tenant: Uuid, max_number: u64, expires: i64) -> Challenge {
    let salt = format!("{}?expires={expires}", hex(&random_bytes::<12>()));
    let number = random_below(max_number.saturating_add(1));
    let challenge = sha256_hex(format!("{salt}{number}").as_bytes());
    let signature = key.sign(tenant, &challenge);
    Challenge {
        algorithm: ALGORITHM.to_owned(),
        challenge,
        maxnumber: max_number,
        salt,
        signature,
    }
}

/// The widget's solution: base64 of `{algorithm, challenge, number, salt, signature}`.
#[derive(Debug, Deserialize)]
struct Solution {
    algorithm: String,
    challenge: String,
    number: u64,
    salt: String,
    signature: String,
}

/// Why a solution failed (`bot-challenge.failed`'s `reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    /// No solution.
    Missing,
    /// Not decodable, another algorithm, a wrong signature or a wrong number.
    Invalid,
    /// The salt's expiry is missing, unparsable or past.
    Expired,
    /// The challenge was claimed before.
    Replayed,
}

impl Failed {
    /// The catalog's reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Invalid => "invalid",
            Self::Expired => "expired",
            Self::Replayed => "replayed",
        }
    }
}

/// What [`verify`] decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The solution passes, once.
    Passed,
    /// It fails, with its reason.
    Failed(Failed),
    /// The KV is unreachable: fail closed (`503`).
    Unavailable,
}

/// The salt's expiry: the unix seconds after `?expires=`, when present and well-formed.
fn expiry_of(salt: &str) -> Option<i64> {
    let (_, query) = salt.split_once('?')?;
    let value = query.split('&').find_map(|pair| pair.strip_prefix("expires="))?;
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// The checks that need no store, in the spec's order: answers the challenge to claim and its
/// expiry, or why the solution fails.
fn check(key: &ChallengeKey, tenant: Uuid, solution: Option<&str>, now: i64) -> Result<(String, i64), Failed> {
    let Some(solution) = solution.filter(|s| !s.is_empty()) else {
        return Err(Failed::Missing);
    };
    if solution.len() > MAX_SOLUTION_BYTES {
        return Err(Failed::Invalid);
    }
    let bytes = STANDARD.decode(solution.trim()).map_err(|_| Failed::Invalid)?;
    let solution: Solution = serde_json::from_slice(&bytes).map_err(|_| Failed::Invalid)?;
    if solution.algorithm != ALGORITHM {
        return Err(Failed::Invalid);
    }
    let expected = key.sign(tenant, &solution.challenge);
    if !ct_eq(expected.as_bytes(), solution.signature.as_bytes()) {
        return Err(Failed::Invalid);
    }
    let expires = expiry_of(&solution.salt).ok_or(Failed::Expired)?;
    if expires <= now {
        return Err(Failed::Expired);
    }
    let computed = sha256_hex(format!("{}{}", solution.salt, solution.number).as_bytes());
    if !ct_eq(computed.as_bytes(), solution.challenge.as_bytes()) {
        return Err(Failed::Invalid);
    }
    Ok((solution.challenge, expires))
}

/// The replay marker of a claimed challenge.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Claimed {
    expires_at: i64,
}

/// Verifies `solution` for `tenant` at `now` (unix seconds) and claims its challenge once in
/// `KN_IDENTITY_CHALLENGES`.
pub async fn verify(kv: &KvStore, key: &ChallengeKey, tenant: Uuid, solution: Option<&str>, now: i64) -> Verdict {
    let (challenge, expires) = match check(key, tenant, solution, now) {
        Ok(found) => found,
        Err(failed) => return Verdict::Failed(failed),
    };
    let ttl = std::time::Duration::from_secs(u64::try_from(expires - now).unwrap_or(1).max(1));
    match kv
        .create(
            Bucket::Challenges,
            &format!("bc.{challenge}"),
            &Claimed { expires_at: expires },
            ttl,
            MARKER_BYTES,
        )
        .await
    {
        Ok(_) => Verdict::Passed,
        Err(KvError::Exists) => Verdict::Failed(Failed::Replayed),
        Err(_) => Verdict::Unavailable,
    }
}

/// `identity_bot_challenge_total{route, outcome}`: `route` `issue`, `sign-in-links` or
/// `portal-signups`; `outcome` `issued`, `passed`, a [`Failed`] reason or `unavailable`.
pub fn count(route: &'static str, verdict: Verdict) {
    let outcome = match verdict {
        Verdict::Passed => "passed",
        Verdict::Failed(failed) => failed.as_str(),
        Verdict::Unavailable => "unavailable",
    };
    crate::metrics::bot_challenge(route, outcome);
}

/// `POST I/bot-challenges`: `201` with a new challenge, `Cache-Control: no-store`.
pub async fn issue_route(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let mut response = issue_answer(&state, &ctx, &request_id, &body).await;
    crate::web::portal_cors(&state, ctx.id(), &headers, false, &mut response);
    response
}

async fn issue_answer(
    state: &crate::web::Identity,
    ctx: &crate::web::TenantCtx,
    request_id: &RequestId,
    body: &str,
) -> Response {
    let path = PATH;
    if !body.trim().is_empty()
        && let Err(error) = create_attributes(body, TYPE)
    {
        return api_error(request_id, path, error);
    }
    let Some(tenant) = ctx.tenant_id() else {
        return unavailable(request_id, path);
    };
    // P2/11's pre-authentication admission: the client address's permit.
    let Some(_permit) = state.admission.admit(tenant, ctx.assertion.client_ip).await else {
        return unavailable(request_id, path);
    };
    let Ok(values) = state.settings.tenant(tenant).await else {
        return unavailable(request_id, path);
    };
    let now = jiff::Timestamp::now().as_second();
    let ttl = i64::try_from(values.bot_challenge_ttl().as_secs()).unwrap_or(600);
    let key = ChallengeKey::derive(&state.hash_key);
    let challenge = issue(&key, ctx.id(), values.bot_challenge_max_number(), now + ttl);
    crate::metrics::bot_challenge("issue", "issued");
    let resource = Resource::new(TYPE, challenge.challenge.clone())
        .attribute("algorithm", challenge.algorithm)
        .attribute("challenge", challenge.challenge)
        .attribute("maxnumber", challenge.maxnumber)
        .attribute("salt", challenge.salt)
        .attribute("signature", challenge.signature);
    match resource.build() {
        Ok(data) => {
            let mut response = Document::resource(data).render(StatusCode::CREATED).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(_) => unavailable(request_id, path),
    }
}

/// The JSON:API `503`, with `Retry-After: 1`.
pub fn unavailable(request_id: &RequestId, path: &str) -> Response {
    let mut response = api_error(
        request_id,
        path,
        ErrorObject::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "The service is unavailable",
        )
        .with_title("Service Unavailable"),
    );
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response
}

/// The widget's work: the number whose hash is the challenge, as the solution's base64.
#[cfg(test)]
pub(crate) fn solve(c: &Challenge) -> String {
    let number = (0..=c.maxnumber)
        .find(|n| sha256_hex(format!("{}{n}", c.salt).as_bytes()) == c.challenge)
        .expect("a challenge has a solution");
    STANDARD.encode(
        serde_json::json!({
            "algorithm": c.algorithm, "challenge": c.challenge, "number": number,
            "salt": c.salt, "signature": c.signature,
        })
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use super::*;
    use crate::store::kv::MemoryKv;

    const TENANT: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001);
    const OTHER: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0002);

    fn key() -> ChallengeKey {
        ChallengeKey::derive(&Secret::new(vec![7_u8; 32]))
    }

    use super::solve;

    fn kv() -> (KvStore, Arc<MemoryKv>) {
        let memory = Arc::new(MemoryKv::new());
        (KvStore::new(memory.clone()), memory)
    }

    /// RFC 5869's test case 1 pins aws-lc's HKDF; the challenge is ALTCHA's: SHA-256 of the salt
    /// and the decimal number, hex. Signatures and solutions compare in constant time
    /// ([`ct_eq`]: equal-length inputs are folded byte by byte, no early exit).
    #[tokio::test]
    async fn rfc_vectors_and_constant_time() {
        let ikm = [0x0b_u8; 22];
        let salt: Vec<u8> = (0x00_u8..=0x0c).collect();
        let info: Vec<u8> = (0xf0_u8..=0xf9).collect();
        struct L42;
        impl hkdf::KeyType for L42 {
            fn len(&self) -> usize {
                42
            }
        }
        let mut okm = [0_u8; 42];
        hkdf::Salt::new(hkdf::HKDF_SHA256, &salt)
            .extract(&ikm)
            .expand(&[&info], L42)
            .unwrap()
            .fill(&mut okm)
            .unwrap();
        assert_eq!(
            hex(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
        // ALTCHA's challenge: SHA-256("<salt><number>").
        assert_eq!(
            sha256_hex(b"abc123"),
            "6ca13d52ca70c883e0f0bb101e425a89e8624de51db2d2392593af6a84118090"
        );
        assert!(ct_eq(b"abcd", b"abcd"));
        assert!(!ct_eq(b"abcd", b"abce"));
        assert!(!ct_eq(b"abcd", b"abc"));

        let now = 1_800_000_000;
        let c = issue(&key(), TENANT, 2000, now + 600);
        assert_eq!(c.algorithm, "SHA-256");
        assert_eq!(c.challenge.len(), 64);
        assert_eq!(c.signature.len(), 64);
        assert_eq!(c.salt.len(), 24 + "?expires=".len() + 10);
        assert_eq!(c.signature, key().sign(TENANT, &c.challenge));
        let (kv, _) = kv();
        let solution = solve(&c);
        assert_eq!(verify(&kv, &key(), TENANT, Some(&solution), now).await, Verdict::Passed);
        // One solution passes once.
        assert_eq!(
            verify(&kv, &key(), TENANT, Some(&solution), now).await,
            Verdict::Failed(Failed::Replayed)
        );
        // Another tenant's challenge fails at the signature, before anything is claimed.
        let other = issue(&key(), OTHER, 2000, now + 600);
        assert_eq!(
            verify(&kv, &key(), TENANT, Some(&solve(&other)), now).await,
            Verdict::Failed(Failed::Invalid)
        );
        assert_eq!(
            verify(&kv, &key(), TENANT, None, now).await,
            Verdict::Failed(Failed::Missing)
        );
        assert_eq!(
            verify(&kv, &key(), TENANT, Some("not base64!"), now).await,
            Verdict::Failed(Failed::Invalid)
        );
        // A wrong number with a valid signature.
        let fresh = issue(&key(), TENANT, 2000, now + 600);
        let wrong = STANDARD.encode(
            serde_json::json!({
                "algorithm": "SHA-256", "challenge": fresh.challenge, "number": 2001,
                "salt": fresh.salt, "signature": fresh.signature,
            })
            .to_string(),
        );
        assert_eq!(
            verify(&kv, &key(), TENANT, Some(&wrong), now).await,
            Verdict::Failed(Failed::Invalid)
        );
        // Another algorithm.
        let md5 = STANDARD.encode(
            serde_json::json!({
                "algorithm": "SHA-1", "challenge": fresh.challenge, "number": 0,
                "salt": fresh.salt, "signature": fresh.signature,
            })
            .to_string(),
        );
        assert_eq!(
            verify(&kv, &key(), TENANT, Some(&md5), now).await,
            Verdict::Failed(Failed::Invalid)
        );
    }

    /// The expiry is part of the signed challenge (the salt is hashed into it), so a solver
    /// cannot extend it; a missing, unparsable or past expiry is `expired`.
    #[tokio::test]
    async fn expiry_is_inside_the_signed_salt() {
        let now = 1_800_000_000;
        let (kv, _) = kv();
        let past = issue(&key(), TENANT, 1000, now - 1);
        assert_eq!(
            verify(&kv, &key(), TENANT, Some(&solve(&past)), now).await,
            Verdict::Failed(Failed::Expired)
        );
        // Moving the expiry changes the salt: the challenge no longer matches it.
        let c = issue(&key(), TENANT, 1000, now + 60);
        let solved: serde_json::Value = serde_json::from_slice(&STANDARD.decode(solve(&c)).unwrap()).unwrap();
        let (head, _) = c.salt.split_once('?').unwrap();
        let mut moved = solved.clone();
        moved["salt"] = format!("{head}?expires={}", now + 86_400).into();
        let moved = STANDARD.encode(moved.to_string());
        assert_eq!(
            verify(&kv, &key(), TENANT, Some(&moved), now).await,
            Verdict::Failed(Failed::Invalid)
        );
        // No expiry at all: a challenge signed for a salt without one.
        let salt = hex(&random_bytes::<12>());
        let challenge = sha256_hex(format!("{salt}0").as_bytes());
        let bare = STANDARD.encode(
            serde_json::json!({
                "algorithm": "SHA-256", "challenge": challenge, "number": 0,
                "salt": salt, "signature": key().sign(TENANT, &challenge),
            })
            .to_string(),
        );
        assert_eq!(
            verify(&kv, &key(), TENANT, Some(&bare), now).await,
            Verdict::Failed(Failed::Expired)
        );
        assert_eq!(expiry_of("ab?expires=12"), Some(12));
        assert_eq!(expiry_of("ab?expires=-12"), None);
        assert_eq!(expiry_of("ab?expires="), None);
        assert_eq!(expiry_of("ab"), None);
    }

    /// The KV unreachable fails closed: no solution passes, and nothing else is read.
    #[tokio::test]
    async fn kv_down_fails_closed() {
        let now = 1_800_000_000;
        let (kv, memory) = kv();
        let c = issue(&key(), TENANT, 1000, now + 600);
        memory.set_failing(true);
        assert_eq!(
            verify(&kv, &key(), TENANT, Some(&solve(&c)), now).await,
            Verdict::Unavailable
        );
        memory.set_failing(false);
        assert_eq!(
            verify(&kv, &key(), TENANT, Some(&solve(&c)), now).await,
            Verdict::Passed
        );
    }
}
