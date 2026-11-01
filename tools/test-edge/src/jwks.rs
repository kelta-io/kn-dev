//! kn-identity's public key set, from `GET {identity}/internal/jwks` with the internal token
//! (spec p1/09a → Internal calls; spec p1/10 → Credentials → Keys).
//!
//! A usable key is `kty` `RSA` with a modulus of at least 2048 bits, `use` absent or `sig` and
//! `alg` absent or `RS256`; other keys are ignored, and a set without a usable key is a failed
//! fetch. The set is reused for [`MAX_AGE`]. An unknown `kid` refetches it once, unless a fetch
//! started after the request arrived (concurrent requests share one fetch). A failed fetch
//! keeps the old set; an unknown `kid` then answers `503`, not `401`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::config::{InternalToken, UpstreamBase};
use crate::upstream::{Client, get_internal};

/// How long a fetched set answers without a refetch (slice 10's default refresh interval).
pub const MAX_AGE: Duration = Duration::from_secs(300);

/// The path of the set on kn-identity.
pub const PATH: &str = "/internal/jwks";

/// The smallest accepted modulus, in bytes (2048 bits).
const MIN_MODULUS_BYTES: usize = 256;

/// An RSA public key: big-endian modulus and exponent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RsaKey {
    /// `n`.
    pub n: Vec<u8>,
    /// `e`.
    pub e: Vec<u8>,
}

/// The answer for one `kid`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyLookup {
    /// The key.
    Found(Arc<RsaKey>),
    /// Not in the set, after a refetch that succeeded: the token is refused (`401`).
    Unknown,
    /// Not in the set, and the last fetch failed: `503`.
    Unavailable,
}

#[derive(Deserialize)]
struct Set {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: Option<String>,
    kid: Option<String>,
    #[serde(rename = "use")]
    use_: Option<String>,
    alg: Option<String>,
    n: Option<String>,
    e: Option<String>,
}

/// Parses a JWKS document into its usable keys by `kid`.
pub fn parse(body: &[u8]) -> Result<HashMap<String, Arc<RsaKey>>, &'static str> {
    let set: Set = serde_json::from_slice(body).map_err(|_| "the key set is not a JWKS document")?;
    let mut keys = HashMap::new();
    for jwk in set.keys {
        if jwk.kty.as_deref() != Some("RSA")
            || jwk.use_.as_deref().is_some_and(|u| u != "sig")
            || jwk.alg.as_deref().is_some_and(|a| a != "RS256")
        {
            continue;
        }
        let (Some(kid), Some(n), Some(e)) = (jwk.kid.filter(|k| !k.is_empty()), jwk.n, jwk.e) else {
            continue;
        };
        let (Ok(n), Ok(e)) = (URL_SAFE_NO_PAD.decode(n), URL_SAFE_NO_PAD.decode(e)) else {
            continue;
        };
        let n: Vec<u8> = n.into_iter().skip_while(|b| *b == 0).collect();
        if n.len() < MIN_MODULUS_BYTES || e.is_empty() {
            continue;
        }
        keys.insert(kid, Arc::new(RsaKey { n, e }));
    }
    if keys.is_empty() {
        return Err("the key set has no usable RSA key");
    }
    Ok(keys)
}

struct Snapshot {
    keys: HashMap<String, Arc<RsaKey>>,
    started: Instant,
}

/// The key cache.
pub struct Jwks {
    client: Client,
    identity: UpstreamBase,
    token: InternalToken,
    timeout: Duration,
    state: Mutex<Option<Snapshot>>,
}

impl Jwks {
    /// A cache reading kn-identity at `identity`.
    pub fn new(client: Client, identity: UpstreamBase, token: InternalToken, timeout: Duration) -> Self {
        Self {
            client,
            identity,
            token,
            timeout,
            state: Mutex::new(None),
        }
    }

    /// The key `kid` for a request that arrived at `arrived`.
    pub async fn key(&self, kid: &str, arrived: Instant) -> KeyLookup {
        let mut snapshot = self.state.lock().await;
        if let Some(current) = snapshot.as_ref() {
            let fresh = current.started.elapsed() < MAX_AGE;
            match current.keys.get(kid) {
                Some(key) if fresh => return KeyLookup::Found(Arc::clone(key)),
                None if current.started >= arrived => return KeyLookup::Unknown,
                _ => {}
            }
        }
        let started = Instant::now();
        match self.fetch().await {
            Ok(keys) => {
                let answer = keys
                    .get(kid)
                    .map_or(KeyLookup::Unknown, |key| KeyLookup::Found(Arc::clone(key)));
                *snapshot = Some(Snapshot { keys, started });
                answer
            }
            Err(reason) => {
                tracing::warn!(%reason, "reading kn-identity's key set failed; keeping the old set");
                snapshot
                    .as_ref()
                    .and_then(|current| current.keys.get(kid))
                    .map_or(KeyLookup::Unavailable, |key| KeyLookup::Found(Arc::clone(key)))
            }
        }
    }

    async fn fetch(&self) -> Result<HashMap<String, Arc<RsaKey>>, String> {
        let body = get_internal(&self.client, &self.identity, PATH, &self.token, self.timeout)
            .await
            .map_err(|e| e.to_string())?;
        parse(&body).map_err(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn b64(bytes: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(bytes)
    }

    #[test]
    fn only_usable_rsa_keys_are_kept() {
        let n = b64(&[0xc5; 256]);
        let short = b64(&[0xc5; 255]);
        let padded = b64(&[[0_u8].as_slice(), &[0xc5; 255]].concat());
        let e = b64(&[1, 0, 1]);
        let doc = json!({ "keys": [
            { "kty": "RSA", "kid": "a", "n": n, "e": e },
            { "kty": "RSA", "kid": "b", "use": "sig", "alg": "RS256", "n": n, "e": e },
            { "kty": "RSA", "kid": "enc", "use": "enc", "n": n, "e": e },
            { "kty": "RSA", "kid": "ps", "alg": "PS256", "n": n, "e": e },
            { "kty": "EC", "kid": "ec", "crv": "P-256", "x": "AA", "y": "AA" },
            { "kty": "RSA", "kid": "small", "n": short, "e": e },
            { "kty": "RSA", "kid": "padded", "n": padded, "e": e },
            { "kty": "RSA", "n": n, "e": e },
        ]});
        let keys = parse(doc.to_string().as_bytes()).unwrap();
        let mut kids: Vec<&str> = keys.keys().map(String::as_str).collect();
        kids.sort_unstable();
        assert_eq!(kids, vec!["a", "b"]);
    }

    #[test]
    fn a_set_without_a_usable_key_is_refused() {
        assert!(parse(br#"{"keys":[]}"#).is_err());
        assert!(parse(b"not json").is_err());
    }
}
