#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use serde_json::{Value, json};
use uuid::Uuid;

use super::*;

const VECTORS: &str = include_str!("../../tests/vectors/21-field-envelope-v1-vectors.json");

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn key(text: &str) -> [u8; 32] {
    hex(text).try_into().unwrap()
}

fn tag(storage: &str) -> StorageTag {
    match storage {
        "string" => StorageTag::String,
        "text" => StorageTag::Text,
        "integer" => StorageTag::Integer,
        "float" => StorageTag::Float,
        "boolean" => StorageTag::Boolean,
        "decimal" => StorageTag::Decimal,
        "date" => StorageTag::Date,
        "datetime" => StorageTag::Datetime,
        "json" => StorageTag::Json,
        other => panic!("{other}"),
    }
}

fn id(context: &Value, name: &str) -> Uuid {
    context[name].as_str().unwrap().parse().unwrap()
}

fn slot<'a>(context: &Value, part: &'a str, storage: &str) -> Slot<'a> {
    Slot {
        tenant: id(context, "tenant"),
        collection: id(context, "collection"),
        record: id(context, "record"),
        field: id(context, "field"),
        part,
        storage: tag(storage),
    }
}

/// A vector's value as the codec takes it: a long is a JSON number here, text in the file.
fn value_of(case: &Value) -> Value {
    match (case["storage"].as_str(), &case["value"]) {
        (Some("integer"), Value::String(text)) => json!(text.parse::<i64>().unwrap()),
        (_, value) => value.clone(),
    }
}

/// Every frozen vector: 14 positives byte for byte both ways, 17 negatives refused.
#[test]
fn frozen_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let master = key(vectors["masters"]["A"]["keyHex"].as_str().unwrap());
    let ring = FieldKeys::new(master, Vec::new()).unwrap();
    assert_eq!(
        ring.current().to_string(),
        vectors["masters"]["A"]["kidHex"].as_str().unwrap()
    );
    let context = &vectors["context"];
    let tenant_key = crate::keys::tenant_key(&master, id(context, "tenant")).unwrap();
    assert_eq!(
        tenant_key.expose().to_vec(),
        hex(vectors["derived"]["tenantKeyHexForMasterAAndContextTenant"]
            .as_str()
            .unwrap())
    );
    let positive = vectors["positive"].as_array().unwrap();
    assert_eq!(positive.len(), 14);
    for case in positive {
        let name = case["name"].as_str().unwrap();
        let storage = case["storage"].as_str().unwrap();
        let slot = slot(context, case["part"].as_str().unwrap(), storage);
        let value = value_of(case);
        assert_eq!(
            codec::encode(slot.storage, &value).unwrap(),
            hex(case["plaintextHex"].as_str().unwrap()),
            "{name}"
        );
        assert_eq!(
            slot.aad(ring.current()).unwrap(),
            hex(case["aadHex"].as_str().unwrap()),
            "{name}"
        );
        let nonce = hex(case["nonceHex"].as_str().unwrap()).try_into().unwrap();
        let envelope = hex(case["envelopeHex"].as_str().unwrap());
        assert_eq!(ring.seal_with_nonce(&slot, &value, nonce).unwrap(), envelope, "{name}");
        assert_eq!(*ring.open(&slot, &envelope).unwrap().expose(), value, "{name}");
    }
    let negative = vectors["negative"].as_array().unwrap();
    assert_eq!(negative.len(), 17);
    for case in negative {
        let name = case["name"].as_str().unwrap();
        let context = &case["context"];
        let slot = slot(
            context,
            context["part"].as_str().unwrap(),
            context["storage"].as_str().unwrap(),
        );
        let ring = FieldKeys::new(key(case["masterKeyHex"].as_str().unwrap()), Vec::new()).unwrap();
        let envelope = hex(case["envelopeHex"].as_str().unwrap());
        assert!(ring.open(&slot, &envelope).is_err(), "{name}");
    }
}

fn sample() -> Slot<'static> {
    Slot {
        tenant: Uuid::from_u128(1),
        collection: Uuid::from_u128(2),
        record: Uuid::from_u128(3),
        field: Uuid::from_u128(4),
        part: "",
        storage: StorageTag::String,
    }
}

/// R3: a fresh CSPRNG nonce on every seal.
#[test]
fn nonces_are_fresh() {
    let ring = FieldKeys::new([7; 32], Vec::new()).unwrap();
    let nonces: BTreeSet<Vec<u8>> = (0..1000)
        .map(|_| ring.seal(&sample(), &json!("same")).unwrap()[11..23].to_vec())
        .collect();
    assert_eq!(nonces.len(), 1000);
}

/// Annex A's domain table: identity's delivery key is another HKDF domain of one master.
#[test]
fn key_domains_differ_from_identity() {
    use aws_lc_rs::hkdf;
    struct Len;
    impl hkdf::KeyType for Len {
        fn len(&self) -> usize {
            32
        }
    }
    let master = [9_u8; 32];
    let tenant = Uuid::from_u128(1);
    let mut identity = [0_u8; 32];
    hkdf::Salt::new(hkdf::HKDF_SHA256, b"kn-identity/delivery-intent/v1")
        .extract(&master)
        .expand(&[b"aes-256-gcm\0".as_slice(), tenant.as_bytes().as_slice()], Len)
        .unwrap()
        .fill(&mut identity)
        .unwrap();
    let field = crate::keys::tenant_key(&master, tenant).unwrap();
    assert_ne!(*field.expose(), identity);
    assert_ne!(*field.expose(), master);
    // Kn-dev spec p5/13 C7: kn-notify's unsubscribe token key is a domain of its own.
    let ring = FieldKeys::new(master, Vec::new()).unwrap();
    let token = ring.unsubscribe_token_key(ring.current()).unwrap();
    assert_ne!(*token.expose(), identity);
    assert_ne!(*token.expose(), *field.expose());
    assert_ne!(*token.expose(), master);
    let mut expected = [0_u8; 32];
    hkdf::Salt::new(hkdf::HKDF_SHA256, b"kn-notify/unsubscribe/v1")
        .extract(&master)
        .expand(&[b"token-key".as_slice()], Len)
        .unwrap()
        .fill(&mut expected)
        .unwrap();
    assert_eq!(*token.expose(), expected);
    let other = FieldKeys::new([8; 32], Vec::new()).unwrap();
    assert!(ring.unsubscribe_token_key(other.current()).is_none());
}

/// Each failure reason, and a value that opens through a ring entry.
#[test]
fn a_ring_entry_opens_and_each_failure_has_its_reason() {
    let old = FieldKeys::new([1; 32], Vec::new()).unwrap();
    let ring = FieldKeys::new([2; 32], vec![[1; 32]]).unwrap();
    let outside = FieldKeys::new([3; 32], Vec::new()).unwrap();
    let slot = sample();
    let sealed = old.seal(&slot, &json!("x")).unwrap();
    assert_eq!(*ring.open(&slot, &sealed).unwrap().expose(), json!("x"));
    assert_eq!(outside.open(&slot, &sealed).unwrap_err(), OpenFailure::UnknownKey);
    let mut altered = sealed.clone();
    *altered.last_mut().unwrap() ^= 1;
    assert_eq!(old.open(&slot, &altered).unwrap_err(), OpenFailure::Tag);
    assert_eq!(old.open(&slot, &sealed[..38]).unwrap_err(), OpenFailure::Malformed);
    assert_eq!(old.open(&slot, b"enc:v1:abc:def").unwrap_err(), OpenFailure::Malformed);
    assert_eq!(claimed_kid(&sealed), Some(old.current()));
    assert_eq!(claimed_kid(b"KF\x01abc"), None);
}

/// R19: a rewrap moves a value to the current key, under a new nonce.
#[test]
fn rewrap_seals_under_the_current_key() {
    let old = FieldKeys::new([1; 32], Vec::new()).unwrap();
    let ring = FieldKeys::new([2; 32], vec![[1; 32]]).unwrap();
    let slot = sample();
    let sealed = old.seal(&slot, &json!("x")).unwrap();
    let moved = ring.rewrap(&slot, &sealed).unwrap();
    assert_eq!(claimed_kid(&moved), Some(ring.current()));
    assert_ne!(moved[11..23], sealed[11..23]);
    assert_eq!(*ring.open(&slot, &moved).unwrap().expose(), json!("x"));
    let other = Slot {
        record: Uuid::from_u128(9),
        ..slot
    };
    assert_eq!(ring.rewrap(&other, &sealed), Err(RewrapFailure::Open(OpenFailure::Tag)));
}

/// R5: no plaintext in a value's `Debug`, in an error or in an envelope.
#[test]
fn debug_and_errors_hold_no_sentinel() {
    let ring = FieldKeys::new([1; 32], Vec::new()).unwrap();
    let slot = sample();
    let sealed = ring.seal(&slot, &json!("kn-sentinel")).unwrap();
    assert!(!sealed.windows(11).any(|w| w == b"kn-sentinel"));
    let opened = ring.open(&slot, &sealed).unwrap();
    assert!(!format!("{opened:?}").contains("kn-sentinel"));
    let wrong = Slot {
        storage: StorageTag::Integer,
        ..slot
    };
    assert_eq!(ring.seal(&wrong, &json!("kn-sentinel")), Err(SealFailure::Value));
    assert!(!SealFailure::Value.to_string().contains("kn-sentinel"));
}
