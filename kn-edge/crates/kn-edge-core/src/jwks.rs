//! The JWKS cache (spec p1/10 → Keys; startup task 5).
//!
//! kn-identity's `GET /internal/jwks` on its internal listener is the one key set of Phase 1. A
//! usable key is `kty` `RSA` with a modulus of 2048 to 8192 bits, `use` absent or `sig` and `alg`
//! absent or `RS256`; other keys are ignored. The first load is a startup task and needs one
//! usable key. The set is refreshed every `edge.jwks.refresh-interval-seconds`; an unknown `kid`
//! starts one refresh at most every `edge.jwks.min-refresh-interval-seconds`, and concurrent
//! requests wait for the same refresh whatever `kid` each asked for. A failed or invalid fetch
//! keeps the old set. While the last attempt failed an unknown `kid` is `503`, else `401`.
//!
//! The key set is not configuration: it changes when kn-identity restarts with new keys, and
//! each edge pod pulls it on its own timer (not a `ConfigChanged` registry, rule 3).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwapOption;
use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use tokio::time::Instant;

use crate::clients::{CallError, KeySource};
use crate::metrics::metrics;

const MIN_BITS: usize = 2048;
const MAX_BITS: usize = 8192;

/// One RSA verification key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RsaKey {
    n: Vec<u8>,
    e: Vec<u8>,
}

impl RsaKey {
    /// `true` when `signature` is a valid RS256 signature of `message`.
    pub fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        RsaPublicKeyComponents {
            n: self.n.as_slice(),
            e: self.e.as_slice(),
        }
        .verify(&RSA_PKCS1_2048_8192_SHA256, message, signature)
        .is_ok()
    }
}

/// The usable keys of one fetched set, by `kid`.
#[derive(Clone, Debug, Default)]
pub struct KeySet {
    keys: HashMap<String, RsaKey>,
}

impl KeySet {
    /// The key with `kid`.
    pub fn get(&self, kid: &str) -> Option<&RsaKey> {
        self.keys.get(kid)
    }

    /// The number of usable keys.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// `true` when no key is usable.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

/// Why a fetch gave no usable set.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum JwksError {
    /// kn-identity gave no usable answer.
    #[error("JWKS fetch failed: {0}")]
    Fetch(#[from] CallError),
    /// The body is not `{"keys": [...]}`.
    #[error("the JWKS body is not a key set")]
    NotAKeySet,
    /// No key of the set is usable.
    #[error("the key set has no usable key")]
    NoUsableKey,
}

fn bits(bytes: &[u8]) -> usize {
    let trimmed: &[u8] = match bytes.iter().position(|b| *b != 0) {
        Some(first) => &bytes[first..],
        None => &[],
    };
    match trimmed.first() {
        Some(top) => trimmed.len() * 8 - top.leading_zeros() as usize,
        None => 0,
    }
}

fn usable(key: &Value) -> Option<(String, RsaKey)> {
    let field = |name: &str| key.get(name).and_then(Value::as_str);
    if field("kty") != Some("RSA") {
        return None;
    }
    if key.get("use").is_some() && field("use") != Some("sig") {
        return None;
    }
    if key.get("alg").is_some() && field("alg") != Some("RS256") {
        return None;
    }
    let kid = field("kid").filter(|k| !k.is_empty())?;
    let n = URL_SAFE_NO_PAD.decode(field("n")?).ok()?;
    let e = URL_SAFE_NO_PAD.decode(field("e")?).ok()?;
    if !(MIN_BITS..=MAX_BITS).contains(&bits(&n)) || bits(&e) == 0 {
        return None;
    }
    Some((kid.to_owned(), RsaKey { n, e }))
}

/// The usable keys of a JWKS body.
pub fn parse(body: &Value) -> Result<KeySet, JwksError> {
    let keys = body
        .get("keys")
        .and_then(Value::as_array)
        .ok_or(JwksError::NotAKeySet)?;
    let keys: HashMap<String, RsaKey> = keys.iter().filter_map(usable).collect();
    if keys.is_empty() {
        return Err(JwksError::NoUsableKey);
    }
    Ok(KeySet { keys })
}

/// The answer to a `kid` lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyLookup {
    /// The key.
    Found(RsaKey),
    /// Unknown after a successful (or recent successful) refresh: `401`.
    Unknown,
    /// Unknown while the last refresh attempt failed: `503`.
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default)]
struct Attempt {
    /// When an unknown `kid` last started a refresh (the min-refresh interval's clock).
    unknown_kid_at: Option<Instant>,
    /// Whether the last attempt of any kind succeeded.
    ok: bool,
}

/// The JWKS cache.
#[derive(Clone)]
pub struct Jwks {
    source: Arc<dyn KeySource>,
    keys: Arc<ArcSwapOption<KeySet>>,
    attempt: Arc<tokio::sync::Mutex<Attempt>>,
}

impl std::fmt::Debug for Jwks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jwks")
            .field("keys", &self.keys.load().as_ref().map(|k| k.len()))
            .finish_non_exhaustive()
    }
}

impl Jwks {
    /// An empty cache over `source`.
    pub fn new(source: Arc<dyn KeySource>) -> Self {
        Self {
            source,
            keys: Arc::new(ArcSwapOption::empty()),
            attempt: Arc::new(tokio::sync::Mutex::new(Attempt::default())),
        }
    }

    /// Whether a set with a usable key was loaded.
    pub fn is_loaded(&self) -> bool {
        self.keys.load().is_some()
    }

    fn current(&self, kid: &str) -> Option<RsaKey> {
        self.keys.load().as_ref().and_then(|set| set.get(kid).cloned())
    }

    /// Fetches and, when usable, replaces the set. A failure keeps the old set and is counted.
    async fn fetch(&self) -> Result<(), JwksError> {
        let result = match self.source.jwks().await {
            Ok(body) => parse(&body),
            Err(e) => Err(JwksError::from(e)),
        };
        match result {
            Ok(set) => {
                self.keys.store(Some(Arc::new(set)));
                Ok(())
            }
            Err(error) => {
                tracing::warn!(%error, "JWKS refresh failed; the current keys are kept");
                metrics().jwks_refresh_failed();
                Err(error)
            }
        }
    }

    async fn attempt(&self, attempt: &mut Attempt) -> Result<(), JwksError> {
        let result = self.fetch().await;
        attempt.ok = result.is_ok();
        result
    }

    /// The startup load and the periodic refresh: one attempt.
    pub async fn refresh(&self) -> Result<(), JwksError> {
        let mut attempt = self.attempt.lock().await;
        self.attempt(&mut attempt).await
    }

    /// The key named `kid`. An unknown `kid` refreshes once, unless another unknown `kid`
    /// started a refresh within `min_refresh`; concurrent lookups share that refresh.
    pub async fn key(&self, kid: &str, min_refresh: Duration) -> KeyLookup {
        if let Some(key) = self.current(kid) {
            return KeyLookup::Found(key);
        }
        let mut attempt = self.attempt.lock().await;
        if let Some(key) = self.current(kid) {
            return KeyLookup::Found(key);
        }
        let recent = attempt.unknown_kid_at.is_some_and(|at| at.elapsed() < min_refresh);
        if !recent {
            attempt.unknown_kid_at = Some(Instant::now());
            // The outcome is recorded in `attempt`; the error is logged and counted.
            let _ = self.attempt(&mut attempt).await;
            if let Some(key) = self.current(kid) {
                return KeyLookup::Found(key);
            }
        }
        if attempt.ok {
            KeyLookup::Unknown
        } else {
            KeyLookup::Unavailable
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::testing::{FakeKeys, TestIssuer};

    #[test]
    fn unusable_keys_are_ignored() {
        let good = TestIssuer::new();
        let mut set = good.jwks();
        let keys = set["keys"].as_array_mut().unwrap();
        let base = keys[0].clone();
        let with = |field: &str, value: Value, kid: &str| {
            let mut key = base.clone();
            key[field] = value;
            key["kid"] = json!(kid);
            key
        };
        keys.push(with("use", json!("enc"), "enc"));
        keys.push(with("alg", json!("RS512"), "rs512"));
        keys.push(with("kty", json!("EC"), "ec"));
        keys.push(with("n", json!(URL_SAFE_NO_PAD.encode([0xffu8; 128])), "small"));
        keys.push(with("n", json!("!!"), "garbage"));
        let mut no_kid = base.clone();
        no_kid.as_object_mut().unwrap().remove("kid");
        keys.push(no_kid);
        let parsed = parse(&set).unwrap();
        assert_eq!(parsed.len(), 1);
        assert!(parsed.get(good.kid()).is_some());
        // A set with no usable key is refused.
        let only_bad = json!({"keys": [with("use", json!("enc"), "enc")]});
        assert_eq!(parse(&only_bad).unwrap_err(), JwksError::NoUsableKey);
        assert_eq!(parse(&json!({"nope": []})).unwrap_err(), JwksError::NotAKeySet);
        // `use` and `alg` may be absent.
        let mut bare = base.clone();
        bare.as_object_mut().unwrap().remove("use");
        bare.as_object_mut().unwrap().remove("alg");
        assert_eq!(parse(&json!({"keys": [bare]})).unwrap().len(), 1);
    }

    #[test]
    fn modulus_bits_ignore_leading_zeros() {
        assert_eq!(bits(&[0, 0, 0x80, 0]), 16);
        assert_eq!(bits(&[0x01]), 1);
        assert_eq!(bits(&[0, 0]), 0);
    }

    #[tokio::test]
    async fn verifies_with_the_loaded_key() {
        let issuer = TestIssuer::new();
        let keys = Arc::new(FakeKeys::new(issuer.jwks()));
        let jwks = Jwks::new(keys.clone());
        jwks.refresh().await.unwrap();
        let KeyLookup::Found(key) = jwks.key(issuer.kid(), Duration::from_secs(10)).await else {
            panic!("missing key");
        };
        let signature = issuer.sign_bytes(b"message");
        assert!(key.verify(b"message", &signature));
        assert!(!key.verify(b"other", &signature));
    }
}
