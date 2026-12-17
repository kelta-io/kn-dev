//! The providers' keys (kn-dev spec p5/06 → ID token checks, The JWKS): fetched through
//! `kn-egress` and kept per (tenant, `jwksUri`) for `identity.federation.jwks-max-age-seconds`. A
//! `kid` the kept set lacks refetches it at most once per
//! `identity.federation.jwks-min-refetch-seconds` per (tenant, `jwksUri`). It is a cache of a
//! remote document keyed by its URL, not of configuration (rule 3 does not apply): a changed
//! `jwksUri` misses it. Only `RSA` keys of at least 2048 bits and `EC` `P-256` keys are kept.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::Timestamp;
use serde_json::Value;
use uuid::Uuid;

use super::Outbound;

/// The smallest RSA modulus kept, in bits.
pub const MIN_RSA_BITS: usize = 2048;

/// A key's family, as an algorithm needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kty {
    /// `RSA`: `RS*` and `PS*`.
    Rsa,
    /// `EC` `P-256`: `ES256`.
    Ec,
}

/// A verification key's material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Material {
    /// The modulus and exponent, big-endian.
    Rsa {
        /// `n`.
        n: Vec<u8>,
        /// `e`.
        e: Vec<u8>,
    },
    /// The uncompressed point `04 || x || y`.
    Ec(Vec<u8>),
}

/// One usable key of a provider's set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    /// `kid`, when it has one.
    pub kid: Option<String>,
    /// `alg`, when it has one.
    pub alg: Option<String>,
    /// The material.
    pub material: Material,
}

impl Key {
    /// Its family.
    pub fn kty(&self) -> Kty {
        match self.material {
            Material::Rsa { .. } => Kty::Rsa,
            Material::Ec(_) => Kty::Ec,
        }
    }
}

fn decode(value: Option<&Value>) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(value?.as_str()?).ok()
}

fn bits(bytes: &[u8]) -> usize {
    let Some(first) = bytes.iter().position(|b| *b != 0) else {
        return 0;
    };
    let lead = bytes[first];
    (bytes.len() - first - 1) * 8 + (8 - usize::try_from(lead.leading_zeros()).unwrap_or(8))
}

/// The usable keys of a JWK set document: `use` absent or `sig`, `RSA` of at least
/// [`MIN_RSA_BITS`] or `EC` `P-256`; every other member is skipped. `None`: not a key set.
pub fn parse(body: &[u8]) -> Option<Vec<Key>> {
    let document: Value = serde_json::from_slice(body).ok()?;
    let keys = document.get("keys")?.as_array()?;
    let mut usable = Vec::new();
    for jwk in keys {
        if jwk.get("use").is_some_and(|u| u.as_str() != Some("sig")) {
            continue;
        }
        let kid = jwk.get("kid").and_then(Value::as_str).map(str::to_owned);
        let alg = jwk.get("alg").and_then(Value::as_str).map(str::to_owned);
        let material = match jwk.get("kty").and_then(Value::as_str) {
            Some("RSA") => {
                let (Some(n), Some(e)) = (decode(jwk.get("n")), decode(jwk.get("e"))) else {
                    continue;
                };
                if bits(&n) < MIN_RSA_BITS || e.is_empty() {
                    continue;
                }
                Material::Rsa { n, e }
            }
            Some("EC") if jwk.get("crv").and_then(Value::as_str) == Some("P-256") => {
                let (Some(x), Some(y)) = (decode(jwk.get("x")), decode(jwk.get("y"))) else {
                    continue;
                };
                if x.len() != 32 || y.len() != 32 {
                    continue;
                }
                let mut point = Vec::with_capacity(65);
                point.push(4);
                point.extend_from_slice(&x);
                point.extend_from_slice(&y);
                Material::Ec(point)
            }
            _ => continue,
        };
        usable.push(Key { kid, alg, material });
    }
    Some(usable)
}

/// The key of `keys` a header names: the one whose `kid` is the header's, else (no `kid`) the only
/// key of the family; its `alg` absent or `alg`.
pub fn select<'a>(keys: &'a [Key], kid: Option<&str>, kty: Kty, alg: &str) -> Option<&'a Key> {
    let fits = |k: &&Key| k.kty() == kty && k.alg.as_deref().is_none_or(|a| a == alg);
    match kid {
        Some(kid) => keys.iter().filter(fits).find(|k| k.kid.as_deref() == Some(kid)),
        None => {
            let mut of_kind = keys.iter().filter(fits);
            let first = of_kind.next()?;
            of_kind.next().is_none().then_some(first)
        }
    }
}

struct Entry {
    keys: Vec<Key>,
    fetched_at: Timestamp,
    /// The last refetch for an unknown `kid` (started, failed or not): the refetch limit. The
    /// fetch that loaded or renewed the set is not one.
    refetched_at: Option<Timestamp>,
}

/// Why no key could be had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// The set was never fetched and the fetch failed.
    Fetch,
}

/// The cache, one per process.
#[derive(Default)]
pub struct Cache {
    entries: Mutex<HashMap<(Uuid, String), Entry>>,
    fetches: std::sync::atomic::AtomicUsize,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache").finish_non_exhaustive()
    }
}

/// How long a set is kept and how often an unknown `kid` refetches it.
#[derive(Clone, Copy, Debug)]
pub struct Ages {
    /// `identity.federation.jwks-max-age-seconds`.
    pub max_age: Duration,
    /// `identity.federation.jwks-min-refetch-seconds`.
    pub min_refetch: Duration,
}

fn older_than(at: Timestamp, now: Timestamp, age: Duration) -> bool {
    let age = jiff::SignedDuration::try_from(age).unwrap_or(jiff::SignedDuration::MAX);
    now.duration_since(at) >= age
}

impl Cache {
    /// The fetches made so far (tests).
    pub fn fetches(&self) -> usize {
        self.fetches.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The key of (`tenant`, `uri`) a header names. A kept set younger than `max_age` answers
    /// from memory; an unknown `kid` refetches once per `min_refetch`. A failed fetch keeps the
    /// old set. `Ok(None)`: no key fits.
    ///
    /// # Errors
    ///
    /// [`Unavailable::Fetch`]: no set was ever had and the fetch failed.
    #[allow(clippy::too_many_arguments)]
    pub async fn key(
        &self,
        out: &Outbound<'_>,
        tenant: Uuid,
        uri: &str,
        kid: Option<&str>,
        kty: Kty,
        alg: &str,
        now: Timestamp,
        ages: Ages,
    ) -> Result<Option<Key>, Unavailable> {
        let id = (tenant, uri.to_owned());
        let refetch = {
            let mut entries = self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match entries.get_mut(&id) {
                Some(entry) if !older_than(entry.fetched_at, now, ages.max_age) => {
                    if let Some(key) = select(&entry.keys, kid, kty, alg) {
                        return Ok(Some(key.clone()));
                    }
                    if entry
                        .refetched_at
                        .is_some_and(|at| !older_than(at, now, ages.min_refetch))
                    {
                        return Ok(None);
                    }
                    entry.refetched_at = Some(now);
                    true
                }
                Some(_) | None => false,
            }
        };
        self.fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let fetched = out.get(uri).await.and_then(|body| parse(&body));
        let mut entries = self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match fetched {
            Some(keys) => {
                let key = select(&keys, kid, kty, alg).cloned();
                entries.insert(
                    id,
                    Entry {
                        keys,
                        fetched_at: now,
                        refetched_at: refetch.then_some(now),
                    },
                );
                Ok(key)
            }
            // Kn-dev spec p10/14 R62: with the provider down, a key the kept set holds still
            // verifies; a `kid` it lacks cannot be told from a key the provider has not published
            // yet, so it is unavailable, never "no key" and never skipped.
            None => match entries.get(&id).and_then(|entry| select(&entry.keys, kid, kty, alg)) {
                Some(key) => Ok(Some(key.clone())),
                None => Err(Unavailable::Fetch),
            },
        }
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

    /// Only RSA ≥ 2048 bits and EC P-256 signing keys are kept.
    #[test]
    fn only_strong_signing_keys_are_kept() {
        let mut n2048 = vec![0x80_u8];
        n2048.extend(vec![1_u8; 255]);
        let mut n1024 = vec![0x80_u8];
        n1024.extend(vec![1_u8; 127]);
        let set = json!({"keys": [
            {"kty": "RSA", "kid": "ok", "n": b64(&n2048), "e": "AQAB"},
            {"kty": "RSA", "kid": "short", "n": b64(&n1024), "e": "AQAB"},
            {"kty": "RSA", "kid": "enc", "use": "enc", "n": b64(&n2048), "e": "AQAB"},
            {"kty": "EC", "kid": "ec", "crv": "P-256", "x": b64(&[1; 32]), "y": b64(&[2; 32])},
            {"kty": "EC", "kid": "p384", "crv": "P-384", "x": b64(&[1; 48]), "y": b64(&[2; 48])},
            {"kty": "oct", "kid": "hmac", "k": "c2VjcmV0"},
        ]});
        let keys = parse(set.to_string().as_bytes()).unwrap();
        let kids: Vec<_> = keys.iter().map(|k| k.kid.clone().unwrap()).collect();
        assert_eq!(kids, ["ok", "ec"]);
        assert_eq!(bits(&n2048), 2048);
        assert_eq!(
            select(&keys, Some("ok"), Kty::Rsa, "RS256").unwrap().kid.as_deref(),
            Some("ok")
        );
        assert!(select(&keys, Some("ok"), Kty::Ec, "ES256").is_none());
        assert!(select(&keys, None, Kty::Ec, "ES256").is_some(), "the only EC key");
    }

    /// A set of one RSA key `kid`, fetched at `at`.
    fn kept(kid: &str, at: Timestamp) -> Entry {
        Entry {
            keys: vec![Key {
                kid: Some(kid.to_owned()),
                alg: None,
                material: Material::Ec(vec![4; 65]),
            }],
            fetched_at: at,
            refetched_at: None,
        }
    }

    const AGES: Ages = Ages {
        max_age: Duration::from_secs(3600),
        min_refetch: Duration::from_secs(300),
    };

    /// Kn-dev spec p10/14 R62: with the broker down (every destination refused here), a known
    /// `kid` is served from the kept set without a call, a stale set still answers a known `kid`
    /// when the refetch fails, and an unknown `kid` is `Unavailable`, never "no key".
    #[tokio::test]
    async fn an_unknown_kid_with_the_provider_down_is_unavailable() {
        let client = crate::federation::Client::new(&crate::testing::test_idp_roots()).unwrap();
        let down = client.outbound(None, Duration::from_secs(1), 1024);
        let (tenant, uri) = (Uuid::from_u128(1), "https://idp.example/jwks");
        let now: Timestamp = "2030-01-01T00:00:00Z".parse().unwrap();
        let cache = Cache::default();
        cache
            .entries
            .lock()
            .unwrap()
            .insert((tenant, uri.to_owned()), kept("old", now));
        let ask = |kid: &'static str, at: Timestamp| {
            let (cache, down) = (&cache, &down);
            async move {
                cache
                    .key(down, tenant, uri, Some(kid), Kty::Ec, "ES256", at, AGES)
                    .await
            }
        };
        assert!(ask("old", now).await.unwrap().is_some());
        assert_eq!(cache.fetches(), 0, "a known kid in a fresh set calls nobody");
        assert_eq!(ask("new", now).await, Err(Unavailable::Fetch));
        assert_eq!(cache.fetches(), 1);
        // Inside the refetch interval nothing is called again, and it is "no key", not an outage.
        assert_eq!(ask("new", now).await, Ok(None));
        assert_eq!(cache.fetches(), 1);
        // Past the maximum age the set is stale: the refetch fails and the kept key still answers.
        let later: Timestamp = "2030-01-01T03:00:00Z".parse().unwrap();
        assert!(ask("old", later).await.unwrap().is_some());
        assert_eq!(ask("new", later).await, Err(Unavailable::Fetch));
        // A provider never fetched is unavailable.
        let empty = Cache::default();
        assert_eq!(
            empty
                .key(&down, tenant, uri, Some("old"), Kty::Ec, "ES256", now, AGES)
                .await,
            Err(Unavailable::Fetch)
        );
    }
}
