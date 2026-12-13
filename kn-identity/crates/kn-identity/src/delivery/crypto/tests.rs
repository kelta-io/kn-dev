#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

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

fn vectors_v2() -> Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/intent-v2-vectors.json")).unwrap()
}

/// Envelope version 2 (spec p4/07 C25), frozen: the AAD, the plaintext (the port-call body
/// without `timeoutMs`) and the envelope bytes of each purpose.
#[test]
fn matches_all_reviewed_v2_envelope_vectors() {
    let vectors = vectors_v2();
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
        let envelope = key.seal_raw(identity, VERSION, frozen.bytes(), nonce).unwrap();
        assert_eq!(
            crate::util::hex(envelope.bytes()),
            vector["envelopeHex"].as_str().unwrap()
        );
        assert_eq!(envelope.bytes()[0], 2);
        assert_eq!(key.open(identity, &envelope, 65536).unwrap().bytes(), plaintext);
        let body: Value = serde_json::from_slice(&plaintext).unwrap();
        assert_eq!(body["port"], PORT);
        assert_eq!(body["op"], OP);
        assert_eq!(body["idempotencyKey"], vector["intentId"]);
        assert!(body.get("tenantId").is_none() && body.get("source").is_none());
        assert!(body["input"].get("tenantId").is_none() && body["input"].get("source").is_none());
    }
}

/// `freeze` writes exactly the frozen version-2 shape (`port`, `op`, `input`, `idempotencyKey`).
#[test]
fn freeze_writes_the_v2_body() {
    let vector = &vectors_v2()["vectors"][2];
    let id = identity(vector);
    let frozen = FrozenRequest::freeze(
        id,
        "vector@example.test",
        BTreeMap::from([("changedAt", "2027-01-01T00:00:00Z"), ("firstName", "Renée")]),
        None,
        65536,
    )
    .unwrap();
    let body: Value = serde_json::from_slice(frozen.bytes()).unwrap();
    assert_eq!(
        body.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["port", "op", "input", "idempotencyKey"]
    );
    assert_eq!(
        body["input"].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["to", "templateKey", "variables", "record"]
    );
}

/// Kn-dev spec p9/08 R17: a non-root node is the input's `orgNode`; the root is never sent.
#[test]
fn freeze_carries_a_node_but_never_the_root() {
    let vector = &vectors_v2()["vectors"][2];
    let id = identity(vector);
    let variables = || BTreeMap::from([("changedAt", "2027-01-01T00:00:00Z")]);
    let node = Uuid::now_v7();
    let frozen = FrozenRequest::freeze(id, "vector@example.test", variables(), Some(node), 65536).unwrap();
    let body: Value = serde_json::from_slice(frozen.bytes()).unwrap();
    assert_eq!(body["input"]["orgNode"], node.to_string());
    assert!(FrozenRequest::freeze(id, "vector@example.test", variables(), Some(id.tenant()), 65536).is_err());
    assert!(FrozenRequest::freeze(id, "vector@example.test", variables(), Some(Uuid::nil()), 65536).is_err());
}

/// Spec p4/07 C25: a pending version-1 row (sealed before the upgrade) is opened with its own
/// AAD, checked as version 1 (`source` `kn-identity`, `tenantId` the row's tenant) and mapped
/// once to the version-2 body; every new seal is version 2.
#[test]
fn a_pending_v1_intent_is_sent_as_v2() {
    let v1 = vectors();
    let v2 = vectors_v2();
    let key = key();
    for (old, new) in v1["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .zip(v2["vectors"].as_array().unwrap())
    {
        assert_eq!(old["name"], new["name"]);
        let identity = identity(old);
        assert_eq!(crate::util::hex(&identity.aad_for(1)), old["aadHex"].as_str().unwrap());
        let stored = Envelope::stored(Secret::new(bytes(old["envelopeHex"].as_str().unwrap())), 65536).unwrap();
        // The reviewed version-1 bytes are still what a version-1 seal writes.
        let nonce = bytes(old["nonceHex"].as_str().unwrap()).try_into().unwrap();
        let resealed = key
            .seal_raw(identity, 1, old["plaintextUtf8"].as_str().unwrap().as_bytes(), nonce)
            .unwrap();
        assert!(resealed.bytes() == stored.bytes());
        let opened = key.open(identity, &stored, 65536).unwrap();
        assert_eq!(opened.bytes(), new["plaintextUtf8"].as_str().unwrap().as_bytes());
        // Re-sealing the mapped request writes version 2.
        let sealed = key.seal(identity, &opened).unwrap();
        assert_eq!(sealed.bytes()[0], 2);
        assert_eq!(key.open(identity, &sealed, 65536).unwrap().bytes(), opened.bytes());
    }
    // A version-1 body that is not kn-identity's, or not the row's tenant, is refused.
    let vector = &v1["vectors"][0];
    let id = identity(vector);
    let original = vector["plaintextUtf8"].as_str().unwrap();
    for (from, to) in [
        ("\"source\":\"kn-identity\"", "\"source\":\"api\""),
        (
            "\"tenantId\":\"11111111-1111-4111-8111-111111111111\"",
            "\"tenantId\":\"55555555-5555-4555-8555-555555555555\"",
        ),
        ("\"source\":", "\"port\":\"kn-notify.send\",\"source\":"),
    ] {
        let altered = original.replace(from, to);
        assert!(validate_v1(id, altered.as_bytes(), 65536).is_err(), "{from}");
        let nonce = bytes(vector["nonceHex"].as_str().unwrap()).try_into().unwrap();
        let envelope = key.seal_raw(id, 1, altered.as_bytes(), nonce).unwrap();
        assert!(key.open(id, &envelope, 65536).is_err());
    }
    // A version-1 envelope never opens under the version-2 AAD, and the reverse.
    let stored = Envelope::stored(Secret::new(bytes(vector["envelopeHex"].as_str().unwrap())), 65536).unwrap();
    let mut relabelled = stored.bytes().to_vec();
    relabelled[0] = 2;
    let relabelled = Envelope::stored(Secret::new(relabelled), 65536).unwrap();
    assert!(key.open(id, &relabelled, 65536).is_err());
    let v2_vector = &v2["vectors"][0];
    let mut relabelled = bytes(v2_vector["envelopeHex"].as_str().unwrap());
    relabelled[0] = 1;
    let relabelled = Envelope::stored(Secret::new(relabelled), 65536).unwrap();
    assert!(key.open(id, &relabelled, 65536).is_err());
}

#[test]
fn production_nonce_is_random_and_retry_recovers_identical_frozen_bytes() {
    let vector = &vectors_v2()["vectors"][0];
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
    for vectors in [vectors(), vectors_v2()] {
        let vector = &vectors["vectors"][0];
        let identity = identity(vector);
        let key = key();
        let envelope = Envelope::stored(Secret::new(bytes(vector["envelopeHex"].as_str().unwrap())), 65536).unwrap();
        assert!(key.open(identity, &envelope, 65536).is_ok());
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
            let result =
                Envelope::stored(Secret::new(altered), 65536).and_then(|value| key.open(identity, &value, 65536));
            assert!(result.is_err());
        }
        for altered in [envelope.bytes()[..32].to_vec(), [envelope.bytes(), &[0]].concat()] {
            assert!(Envelope::stored(Secret::new(altered), 65536).is_err());
        }
        let mut unknown = envelope.bytes().to_vec();
        unknown[0] = 3;
        assert!(Envelope::stored(Secret::new(unknown), 65536).is_err());
        let foreign_key = Key::derive(&Secret::new([42; 32])).unwrap();
        assert!(foreign_key.open(identity, &envelope, 65536).is_err());
        assert!(key.open(identity, &envelope, 1).is_err());
    }
}

#[test]
fn link_presence_and_notify_identity_cannot_be_substituted() {
    let vector = &vectors_v2()["vectors"][0];
    let id = identity(vector);
    assert!(Identity::new(id.tenant, id.intent, id.user, None, Purpose::FirstPassword).is_err());
    assert!(Identity::new(id.tenant, id.intent, id.user, id.link, Purpose::PasswordChanged).is_err());
    assert!(Identity::new(Uuid::nil(), id.intent, id.user, id.link, id.purpose).is_err());
    assert!(Purpose::try_from(0).is_err());
    let original = vector["plaintextUtf8"].as_str().unwrap();
    assert!(FrozenRequest::checked(id, Secret::new(original.as_bytes().to_vec()), 65536).is_ok());
    for (from, to) in [
        ("\"kn-notify.send\"", "\"acc-crm.lookup\""),
        ("\"op\":\"send\"", "\"op\":\"find\""),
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
        // A caller-chosen sender, tenant or deadline never enters the frozen bytes.
        ("\"port\":", "\"module\":\"kn-identity\",\"port\":"),
        (
            "\"port\":",
            "\"tenantId\":\"11111111-1111-4111-8111-111111111111\",\"port\":",
        ),
        ("\"port\":", "\"timeoutMs\":5000,\"port\":"),
        ("\"to\":", "\"source\":\"kn-identity\",\"to\":"),
        (
            "\"to\":",
            "\"tenantId\":\"11111111-1111-4111-8111-111111111111\",\"to\":",
        ),
        ("\"port\":", "\"port\":\"kn-notify.send\",\"port\":"),
    ] {
        assert!(original.contains(from), "{from}");
        let bytes = Secret::new(original.replace(from, to).into_bytes());
        assert!(FrozenRequest::checked(id, bytes, 65536).is_err(), "{from}");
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
    let vector = &vectors_v2()["vectors"][0];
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
