#![allow(clippy::unwrap_used)]

use serde_json::Value;

use super::*;

fn bytes(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/intent-v1-vectors.json")).unwrap()
}

fn identity(vector: &Value) -> Identity {
    Identity::new(
        vector["tenantId"].as_str().unwrap().parse().unwrap(),
        vector["intentId"].as_str().unwrap().parse().unwrap(),
        "44444444-4444-4444-8444-444444444444".parse().unwrap(),
        vector["linkId"].as_str().map(|id| id.parse().unwrap()),
        Purpose::try_from(u8::try_from(vector["purpose"].as_u64().unwrap()).unwrap()).unwrap(),
    )
    .unwrap()
}

fn key() -> Key {
    Key::derive(&Secret::new(
        bytes(vectors()["masterKeyHex"].as_str().unwrap()).try_into().unwrap(),
    ))
    .unwrap()
}

#[test]
fn matches_all_reviewed_hkdf_aad_envelope_vectors() {
    let vectors = vectors();
    let key = key();
    assert_eq!(
        crate::util::hex(key.0.expose()),
        vectors["derivedKeyHex"].as_str().unwrap()
    );
    for vector in vectors["vectors"].as_array().unwrap() {
        let identity = identity(vector);
        assert_eq!(crate::util::hex(&identity.aad()), vector["aadHex"].as_str().unwrap());
        let plaintext = vector["plaintextUtf8"].as_str().unwrap().as_bytes().to_vec();
        let frozen = FrozenRequest::checked(identity, Secret::new(plaintext.clone()), 65536).unwrap();
        let nonce = bytes(vector["nonceHex"].as_str().unwrap()).try_into().unwrap();
        let envelope = key.seal_nonce(identity, &frozen, nonce).unwrap();
        assert_eq!(
            crate::util::hex(envelope.bytes()),
            vector["envelopeHex"].as_str().unwrap()
        );
        assert_eq!(key.open(identity, &envelope, 65536).unwrap().bytes(), plaintext);
    }
}

#[test]
fn production_nonce_is_random_and_retry_recovers_identical_frozen_bytes() {
    let vector = &vectors()["vectors"][0];
    let identity = identity(vector);
    let request = FrozenRequest::checked(
        identity,
        Secret::new(vector["plaintextUtf8"].as_str().unwrap().as_bytes().to_vec()),
        65536,
    )
    .unwrap();
    let key = key();
    let a = key.seal(identity, &request).unwrap();
    let b = key.seal(identity, &request).unwrap();
    assert_ne!(&a.bytes()[1..13], &b.bytes()[1..13]);
    assert_eq!(key.open(identity, &a, 65536).unwrap().bytes(), request.bytes());
    assert_eq!(key.open(identity, &b, 65536).unwrap().bytes(), request.bytes());
}

#[test]
fn all_bound_identities_and_ciphertext_framing_fail_closed() {
    let vector = &vectors()["vectors"][0];
    let identity = identity(vector);
    let key = key();
    let envelope = Envelope::stored(Secret::new(bytes(vector["envelopeHex"].as_str().unwrap())), 65536).unwrap();
    for altered in [
        Identity {
            tenant: Uuid::new_v4(),
            ..identity
        },
        Identity {
            intent: Uuid::new_v4(),
            ..identity
        },
        Identity {
            user: Uuid::new_v4(),
            ..identity
        },
        Identity {
            link: Some(Uuid::new_v4()),
            ..identity
        },
        Identity {
            purpose: Purpose::AdminReset,
            ..identity
        },
    ] {
        assert!(key.open(altered, &envelope, 65536).is_err());
    }
    for offset in [0, 1, 13, 17, envelope.bytes().len() - 1] {
        let mut altered = envelope.bytes().to_vec();
        altered[offset] ^= 1;
        let result = Envelope::stored(Secret::new(altered), 65536).and_then(|value| key.open(identity, &value, 65536));
        assert!(result.is_err());
    }
    for altered in [envelope.bytes()[..32].to_vec(), [envelope.bytes(), &[0]].concat()] {
        assert!(Envelope::stored(Secret::new(altered), 65536).is_err());
    }
    let foreign_key = Key::derive(&Secret::new([42; 32])).unwrap();
    assert!(foreign_key.open(identity, &envelope, 65536).is_err());
    assert!(key.open(identity, &envelope, 1).is_err());
}

#[test]
fn link_presence_and_notify_identity_cannot_be_substituted() {
    let vector = &vectors()["vectors"][0];
    let id = identity(vector);
    assert!(Identity::new(id.tenant, id.intent, id.user, None, Purpose::FirstPassword).is_err());
    assert!(Identity::new(id.tenant, id.intent, id.user, id.link, Purpose::PasswordChanged).is_err());
    assert!(Identity::new(Uuid::nil(), id.intent, id.user, id.link, id.purpose).is_err());
    assert!(Purpose::try_from(0).is_err());
    let original = vector["plaintextUtf8"].as_str().unwrap();
    for (from, to) in [
        ("kn-identity", "api"),
        ("user.invite", "user.password_reset"),
        (
            "44444444-4444-4444-8444-444444444444",
            "55555555-5555-4555-8555-555555555555",
        ),
        (
            "22222222-2222-4222-8222-222222222222",
            "55555555-5555-4555-8555-555555555555",
        ),
        ("\"firstName\":\"Renée\"", "\"firstName\":null"),
        ("\"source\":", "\"templateVersion\":1,\"source\":"),
        ("\"source\":", "\"source\":\"kn-identity\",\"source\":"),
    ] {
        let bytes = Secret::new(original.replace(from, to).into_bytes());
        assert!(FrozenRequest::checked(id, bytes, 65536).is_err());
    }
}

#[test]
fn secret_containers_have_redacted_debug_and_no_serialize() {
    macro_rules! no_serialize {
        ($ty:ty) => {
            const _: fn() = || {
                trait Ambiguous<A> {
                    fn check() {}
                }
                impl<T: ?Sized> Ambiguous<()> for T {}
                struct Serializes;
                impl<T: ?Sized + serde::Serialize> Ambiguous<Serializes> for T {}
                let _ = <$ty as Ambiguous<_>>::check;
            };
        };
    }
    no_serialize!(Key);
    no_serialize!(Envelope);
    no_serialize!(FrozenRequest);
    let vector = &vectors()["vectors"][0];
    let id = identity(vector);
    let request = FrozenRequest::checked(
        id,
        Secret::new(vector["plaintextUtf8"].as_str().unwrap().as_bytes().to_vec()),
        65536,
    )
    .unwrap();
    let key = key();
    let envelope = key.seal(id, &request).unwrap();
    for debug in [format!("{request:?}"), format!("{key:?}"), format!("{envelope:?}")] {
        assert!(!debug.contains("PUBLIC-SYNTHETIC-TOKEN"));
        assert!(!debug.contains("vector@example.test"));
        assert!(!debug.contains("fd6d3a1e"));
        assert!(debug.contains("redacted"));
    }
}
