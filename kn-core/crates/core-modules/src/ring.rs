//! The signing rings (kn-dev spec p4/02 C1, C2): the `module-call` and `principal-grant` keys,
//! each P-256 and sealed with the vault's platform envelope. **Security path.**
//!
//! A private key exists only sealed in a row's `envelope`, or in memory as the PKCS#8
//! [`Secret`] and the parsed [`SigningKey`] while it is being sealed or opened. Every open derives
//! the public JWK and its RFC 7638 thumbprint from the private key, and a row whose `public_jwk` or
//! `kid` differs is refused ([`KeyError::Mismatch`]): a database write alone cannot publish a key
//! whose private half is not the sealed one.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use core_protection::vault::VaultScope;
use core_protection::{FieldKeys, OpenFailure};
use core_vault::{BindingDigest, SecretValue, Slot};
use kn_config::Secret;
use kn_jose::{PublicKey, SigningKey};
use serde_json::{Value, json};
use uuid::Uuid;

/// The vault type key of a signing key's envelope (spec p2/21 Annex A; C2).
pub const CREDENTIAL_TYPE: &str = "kn-core/module-signing-key";

/// The one member of the sealed secret: the PKCS#8 DER, base64url.
const MEMBER: &str = "pkcs8";

/// The largest secret a signing key seals (a P-256 PKCS#8 is about 140 bytes).
const MAX_SECRET_BYTES: usize = 1024;

/// What a ring's keys sign (D2: one ring per purpose).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Purpose {
    /// Module calls (C7): the module JWKS publishes this ring.
    ModuleCall,
    /// Core's principal grant requests to kn-identity (C20): only kn-identity reads this ring.
    PrincipalGrant,
}

impl Purpose {
    /// Both purposes, in the order core loads and lists them.
    pub const ALL: [Self; 2] = [Self::ModuleCall, Self::PrincipalGrant];

    /// The stored and wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ModuleCall => "module-call",
            Self::PrincipalGrant => "principal-grant",
        }
    }

    /// The purpose `value` names.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|purpose| purpose.as_str() == value)
    }
}

impl std::fmt::Display for Purpose {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A key's place in its ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum State {
    /// Published, signs after the next rotation.
    Next,
    /// Published and signs.
    Current,
    /// Published one more period after it stopped signing.
    Previous,
}

impl State {
    /// The states in the order the JWKS lists them (C6).
    pub const ALL: [Self; 3] = [Self::Next, Self::Current, Self::Previous];

    /// The stored and wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Next => "next",
            Self::Current => "current",
            Self::Previous => "previous",
        }
    }

    /// The state `value` names.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == value)
    }
}

/// Why a key was not generated, sealed or opened. It holds no key material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// The random source or the key encoding failed.
    #[error("the key could not be generated")]
    Generate,
    /// The vault envelope could not be sealed.
    #[error("the key could not be sealed")]
    Seal,
    /// The envelope did not open for this row's slot (another purpose or `kid`, a copied
    /// envelope, an unknown field key).
    #[error("the key does not open: {0:?}")]
    Open(OpenFailure),
    /// The envelope opened, but its secret is not a PKCS#8 P-256 key.
    #[error("the sealed secret is not a signing key")]
    Malformed,
    /// The private key's public half or thumbprint differs from the row's `public_jwk` or `kid`.
    #[error("the row's public key does not match its private key")]
    Mismatch,
}

impl KeyError {
    /// The reason `kn protection` prints for a key that does not open (C2).
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Generate => "generate",
            Self::Seal => "seal",
            Self::Open(failure) => failure.reason(),
            Self::Malformed => "not-a-signing-key",
            Self::Mismatch => "public-key-mismatch",
        }
    }
}

/// A fresh key, sealed for its row: what a ring stores. Its `Debug` names the `kid` only.
#[derive(Clone, PartialEq, Eq)]
pub struct SealedKey {
    /// The row id: the envelope's credential id.
    pub id: Uuid,
    /// The RFC 7638 thumbprint.
    pub kid: String,
    /// The public JWK (`kty`, `crv`, `x`, `y`, `kid`, `use`, `alg`).
    pub public_jwk: Value,
    /// The vault envelope of the PKCS#8.
    pub envelope: Vec<u8>,
}

impl std::fmt::Debug for SealedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedKey")
            .field("id", &self.id)
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

/// The vault slot of a key (C2): the platform scope, the row id, [`CREDENTIAL_TYPE`] and the
/// binding `{purpose, kid}`. An envelope moved to another row, purpose or `kid` does not open.
fn slot(id: Uuid, purpose: Purpose, kid: &str) -> Slot<'static> {
    let binding = BTreeMap::from([
        ("kid".to_owned(), kid.to_owned()),
        ("purpose".to_owned(), purpose.as_str().to_owned()),
    ]);
    Slot {
        scope: VaultScope::Platform,
        credential: id,
        credential_type: CREDENTIAL_TYPE,
        binding: BindingDigest::of(&binding),
    }
}

/// The public JWK core stores and publishes for `key`.
pub fn public_jwk(key: &PublicKey) -> Value {
    serde_json::to_value(key.jwk()).unwrap_or(Value::Null)
}

/// A fresh P-256 key for `purpose`, sealed under the field-key ring's current key (C1, C2), and
/// the key itself for a caller that signs with it at once.
pub fn generate(keys: &FieldKeys, purpose: Purpose) -> Result<(SealedKey, SigningKey), KeyError> {
    let (key, pkcs8) = SigningKey::generate().map_err(|_| KeyError::Generate)?;
    let id = Uuid::now_v7();
    let envelope = seal(keys, id, purpose, key.kid(), &pkcs8)?;
    let sealed = SealedKey {
        id,
        kid: key.kid().to_owned(),
        public_jwk: public_jwk(key.public_key()),
        envelope,
    };
    Ok((sealed, key))
}

/// The envelope of `pkcs8` for the row `id` of `purpose` whose `kid` is `kid`.
pub fn seal(
    keys: &FieldKeys,
    id: Uuid,
    purpose: Purpose,
    kid: &str,
    pkcs8: &Secret<Vec<u8>>,
) -> Result<Vec<u8>, KeyError> {
    let secret: SecretValue = Secret::new(json!({ MEMBER: URL_SAFE_NO_PAD.encode(pkcs8.expose()) }));
    core_vault::seal_cached(keys, &slot(id, purpose, kid), &secret, MAX_SECRET_BYTES)
        .map(|sealed| sealed.envelope)
        .map_err(|_| KeyError::Seal)
}

/// A stored key's identity: what [`open`] and [`published`] check.
#[derive(Clone, Copy, Debug)]
pub struct Stored<'a> {
    /// The row id.
    pub id: Uuid,
    /// Its purpose.
    pub purpose: Purpose,
    /// Its `kid` column.
    pub kid: &'a str,
    /// Its `public_jwk` column.
    pub public_jwk: &'a Value,
    /// Its `envelope` column.
    pub envelope: &'a [u8],
}

/// The PKCS#8 sealed in `stored`, opened under its own slot (rewrap reseals it).
pub fn open_secret(keys: &FieldKeys, stored: Stored<'_>) -> Result<Secret<Vec<u8>>, KeyError> {
    let secret = core_vault::open_cached(keys, &slot(stored.id, stored.purpose, stored.kid), stored.envelope)
        .map_err(KeyError::Open)?;
    let encoded = secret
        .expose()
        .get(MEMBER)
        .and_then(Value::as_str)
        .ok_or(KeyError::Malformed)?;
    URL_SAFE_NO_PAD
        .decode(encoded)
        .map(Secret::new)
        .map_err(|_| KeyError::Malformed)
}

/// The signing key sealed in `stored` (C1): opened under its slot, its public half and
/// thumbprint compared with the row's.
pub fn open(keys: &FieldKeys, stored: Stored<'_>) -> Result<SigningKey, KeyError> {
    let pkcs8 = open_secret(keys, stored)?;
    let key = SigningKey::from_pkcs8(&pkcs8).map_err(|_| KeyError::Malformed)?;
    if key.kid() != stored.kid || public_jwk(key.public_key()) != *stored.public_jwk {
        return Err(KeyError::Mismatch);
    }
    Ok(key)
}

/// The public key of a stored key that is not opened (`previous`, C1): a usable P-256 JWK whose
/// thumbprint is the row's `kid`, with exactly the members core writes.
pub fn published(stored: Stored<'_>) -> Result<PublicKey, KeyError> {
    let key = PublicKey::from_jwk(stored.public_jwk).ok_or(KeyError::Mismatch)?;
    if key.thumbprint() != stored.kid || key.kid() != stored.kid || public_jwk(&key) != *stored.public_jwk {
        return Err(KeyError::Mismatch);
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn keys() -> FieldKeys {
        FieldKeys::ephemeral([7; 32], Vec::new()).unwrap()
    }

    fn stored(sealed: &SealedKey, purpose: Purpose) -> Stored<'_> {
        Stored {
            id: sealed.id,
            purpose,
            kid: &sealed.kid,
            public_jwk: &sealed.public_jwk,
            envelope: &sealed.envelope,
        }
    }

    #[test]
    fn a_generated_key_is_sealed_and_opens_only_for_its_purpose_and_kid() {
        let keys = keys();
        let (sealed, key) = generate(&keys, Purpose::ModuleCall).unwrap();
        assert_eq!(sealed.kid, key.kid());
        assert_eq!(sealed.kid, key.public_key().thumbprint());
        let opened = open(&keys, stored(&sealed, Purpose::ModuleCall)).unwrap();
        assert_eq!(opened.kid(), key.kid());

        // Another purpose, another row, another kid: the binding refuses each.
        assert!(matches!(
            open(&keys, stored(&sealed, Purpose::PrincipalGrant)),
            Err(KeyError::Open(_))
        ));
        let moved = Stored {
            id: Uuid::now_v7(),
            ..stored(&sealed, Purpose::ModuleCall)
        };
        assert!(matches!(open(&keys, moved), Err(KeyError::Open(_))));
        let (other, _) = generate(&keys, Purpose::ModuleCall).unwrap();
        let renamed = Stored {
            kid: &other.kid,
            ..stored(&sealed, Purpose::ModuleCall)
        };
        assert!(matches!(open(&keys, renamed), Err(KeyError::Open(_))));

        // Another field key opens nothing.
        let foreign = FieldKeys::ephemeral([8; 32], Vec::new()).unwrap();
        assert!(matches!(
            open(&foreign, stored(&sealed, Purpose::ModuleCall)),
            Err(KeyError::Open(_))
        ));
    }

    #[test]
    fn a_row_whose_public_jwk_or_kid_differs_is_refused() {
        let keys = keys();
        let (sealed, _) = generate(&keys, Purpose::PrincipalGrant).unwrap();
        let (other, _) = generate(&keys, Purpose::PrincipalGrant).unwrap();
        // The envelope opens (its binding names its own kid), but the published half is another key's.
        let swapped = Stored {
            public_jwk: &other.public_jwk,
            ..stored(&sealed, Purpose::PrincipalGrant)
        };
        assert_eq!(open(&keys, swapped).unwrap_err(), KeyError::Mismatch);
        assert_eq!(published(swapped).unwrap_err(), KeyError::Mismatch);
        let mut extra = sealed.public_jwk.clone();
        extra["d"] = json!("AAAA");
        let with_private = Stored {
            public_jwk: &extra,
            ..stored(&sealed, Purpose::PrincipalGrant)
        };
        assert_eq!(published(with_private).unwrap_err(), KeyError::Mismatch);
        assert_eq!(
            published(stored(&sealed, Purpose::PrincipalGrant)).unwrap().kid(),
            sealed.kid
        );
    }

    #[test]
    fn the_private_key_never_serializes() {
        let keys = keys();
        let (sealed, key) = generate(&keys, Purpose::ModuleCall).unwrap();
        let printed = format!("{sealed:?} {key:?}");
        assert!(printed.contains(&sealed.kid), "{printed}");
        assert!(!printed.contains("envelope"), "{printed}");
        let pkcs8 = open_secret(&keys, stored(&sealed, Purpose::ModuleCall)).unwrap();
        let encoded = URL_SAFE_NO_PAD.encode(pkcs8.expose());
        assert!(!printed.contains(&encoded));
        assert!(!sealed.public_jwk.to_string().contains(&encoded));
        let mut members: Vec<&str> = sealed
            .public_jwk
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        assert_eq!(members, ["alg", "crv", "kid", "kty", "use", "x", "y"]);
        // `Secret` and `SigningKey` have no `Serialize` impl: `serde_json::to_value(&pkcs8)` and
        // `serde_json::to_value(&key)` do not compile.
    }
}
