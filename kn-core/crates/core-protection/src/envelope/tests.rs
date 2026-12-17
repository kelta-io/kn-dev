#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use serde_json::{Value, json};
use uuid::Uuid;

use super::*;
use crate::dek::{DekState, Owner, PURPOSE_FIELD};

const VECTORS: &str = include_str!("../../tests/vectors/21-field-envelope-v2-vectors.json");

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

/// The keys of a vector run: one DEK `dek` of the context's tenant, installed as `ACTIVE`.
fn keys_for(vectors: &Value, dek_hex: &str) -> FieldKeys {
    let keys = FieldKeys::new([1; 32], Vec::new()).unwrap();
    let tenant = id(&vectors["context"], "tenant");
    keys.install_dek(
        Owner::Tenant(tenant),
        PURPOSE_FIELD,
        DekId(vectors["dek"]["id"].as_str().unwrap().parse().unwrap()),
        hex(dek_hex).try_into().unwrap(),
    );
    keys
}

/// The cases the vectors file holds: (name, storage, part, value).
fn cases() -> Vec<(&'static str, &'static str, &'static str, Value)> {
    vec![
        ("string-ascii", "string", "", json!("+31 6 1234 5678")),
        ("string-empty", "string", "", json!("")),
        ("text-unicode", "text", "", json!("Zoë 🔐 naïve")),
        ("integer-negative", "integer", "", json!(-42)),
        ("integer-long-max", "integer", "", json!(i64::MAX)),
        ("float", "float", "", json!(1.5)),
        ("boolean-true", "boolean", "", json!(true)),
        ("boolean-false", "boolean", "", json!(false)),
        ("decimal-exact", "decimal", "", json!("12345678901234567890.12")),
        ("date", "date", "", json!("2026-11-06")),
        ("datetime", "datetime", "", json!("2026-11-06T12:34:56.789Z")),
        ("json-object", "json", "", json!({"a": 1, "b": [true, null, "x"]})),
        ("json-null", "json", "", Value::Null),
        ("companion-currency-code", "string", "currency_code", json!("EUR")),
    ]
}

/// Regenerates the vectors file (`KN_UPDATE_VECTORS=1 cargo test ... regenerate_vectors`): the
/// DEK, the nonce and the context are fixed here; the envelope bytes are what the code computes.
#[test]
fn regenerate_vectors() {
    if std::env::var_os("KN_UPDATE_VECTORS").is_none() {
        return;
    }
    let context = json!({
        "tenant": "018f0000-0000-7000-8000-00000000000a",
        "collection": "018f0000-0000-7000-8000-0000000000c1",
        "record": "018f0000-0000-7000-8000-0000000000d1",
        "field": "018f0000-0000-7000-8000-0000000000f1",
    });
    let dek_key = [0x42_u8; 32];
    let dek_id = "018f0000-0000-7000-8000-0000000000e1";
    let mut vectors = json!({
        "_synthetic": "Frozen vectors for the version-2 KF envelope (kn-dev spec p10/18 R7). The key is a fixed test DEK; nothing derives it.",
        "spec": "kn-dev specs/p10/18-envelope-encryption-kms.md R7, Annex A of p2/21",
        "format": {"magic": "KF", "version": 2, "header": 31, "dekIdOffset": 3, "nonceOffset": 19, "tag": 16},
        "dek": {"id": dek_id, "keyHex": to_hex(&dek_key)},
        "context": context,
        "positive": [],
        "negative": [],
    });
    let keys = keys_for(&vectors, &to_hex(&dek_key));
    let nonce = |n: u8| [n; NONCE_LEN];
    let mut positive = Vec::new();
    for (index, (name, storage, part, value)) in cases().into_iter().enumerate() {
        let slot = slot(&context, part, storage);
        let nonce = nonce(index as u8 + 1);
        let envelope = keys.seal_with_nonce(&slot, &value, nonce).unwrap();
        positive.push(json!({
            "name": name, "storage": storage, "part": part, "value": value,
            "plaintextHex": to_hex(&codec::encode(slot.storage, &value).unwrap()),
            "aadHex": to_hex(&slot.aad(DekId(dek_id.parse().unwrap())).unwrap()),
            "nonceHex": to_hex(&nonce),
            "envelopeHex": to_hex(&envelope),
        }));
    }
    let base = slot(&context, "", "string");
    let good = keys.seal_with_nonce(&base, &json!("x"), nonce(0x7f)).unwrap();
    let neg = |name: &str, envelope: Vec<u8>, slot_context: Value, part: &str, storage: &str| {
        json!({"name": name, "envelopeHex": to_hex(&envelope), "context": {
            "tenant": slot_context["tenant"], "collection": slot_context["collection"],
            "record": slot_context["record"], "field": slot_context["field"],
            "part": part, "storage": storage}})
    };
    let mut negative = Vec::new();
    let flip = |mut bytes: Vec<u8>, at: usize| {
        bytes[at] ^= 1;
        bytes
    };
    let last = good.len() - 1;
    negative.push(neg(
        "altered-tag",
        flip(good.clone(), last),
        context.clone(),
        "",
        "string",
    ));
    negative.push(neg(
        "altered-ciphertext",
        flip(good.clone(), HEADER),
        context.clone(),
        "",
        "string",
    ));
    negative.push(neg(
        "altered-nonce",
        flip(good.clone(), 19),
        context.clone(),
        "",
        "string",
    ));
    negative.push(neg(
        "altered-dek-id",
        flip(good.clone(), 5),
        context.clone(),
        "",
        "string",
    ));
    negative.push(neg("bad-magic", flip(good.clone(), 0), context.clone(), "", "string"));
    let mut v1 = good.clone();
    v1[2] = 1;
    negative.push(neg("version-1-header", v1, context.clone(), "", "string"));
    negative.push(neg(
        "truncated-below-minimum",
        good[..MIN - 1].to_vec(),
        context.clone(),
        "",
        "string",
    ));
    negative.push(neg("empty", Vec::new(), context.clone(), "", "string"));
    for (name, member) in [
        ("wrong-tenant", "tenant"),
        ("wrong-collection", "collection"),
        ("wrong-record", "record"),
        ("wrong-field", "field"),
    ] {
        let mut other = context.clone();
        other[member] = json!("018f0000-0000-7000-8000-0000000000ff");
        negative.push(neg(name, good.clone(), other, "", "string"));
    }
    negative.push(neg("wrong-part", good.clone(), context.clone(), "x", "string"));
    negative.push(neg("wrong-storage", good.clone(), context.clone(), "", "text"));
    vectors["positive"] = Value::Array(positive);
    vectors["negative"] = Value::Array(negative);
    let text = serde_json::to_string_pretty(&vectors).unwrap() + "\n";
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::write(dir.join("tests/vectors/21-field-envelope-v2-vectors.json"), &text).unwrap();
    std::fs::write(
        dir.join("../../../specs/p2/fixtures/21-field-envelope-v2-vectors.json"),
        &text,
    )
    .unwrap();
}

/// R7, R8: every frozen vector, byte for byte both ways; every negative refused.
#[test]
fn v2_frozen_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let keys = keys_for(&vectors, vectors["dek"]["keyHex"].as_str().unwrap());
    let context = &vectors["context"];
    let dek_id = DekId(vectors["dek"]["id"].as_str().unwrap().parse().unwrap());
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
            slot.aad(dek_id).unwrap(),
            hex(case["aadHex"].as_str().unwrap()),
            "{name}"
        );
        let nonce = hex(case["nonceHex"].as_str().unwrap()).try_into().unwrap();
        let envelope = hex(case["envelopeHex"].as_str().unwrap());
        assert_eq!(keys.seal_with_nonce(&slot, &value, nonce).unwrap(), envelope, "{name}");
        assert_eq!(claimed_dek(&envelope), Some(dek_id), "{name}");
        assert_eq!(*keys.open(&slot, &envelope).unwrap().expose(), value, "{name}");
    }
    let negative = vectors["negative"].as_array().unwrap();
    assert_eq!(negative.len(), 14);
    for case in negative {
        let name = case["name"].as_str().unwrap();
        let context = &case["context"];
        let slot = slot(
            context,
            context["part"].as_str().unwrap(),
            context["storage"].as_str().unwrap(),
        );
        let envelope = hex(case["envelopeHex"].as_str().unwrap());
        assert!(keys.open(&slot, &envelope).is_err(), "{name}");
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

/// R3 of p2/21: a fresh CSPRNG nonce on every seal.
#[test]
fn nonces_are_fresh() {
    let ring = FieldKeys::ephemeral([7; 32], Vec::new()).unwrap();
    let nonces: BTreeSet<Vec<u8>> = (0..1000)
        .map(|_| ring.seal(&sample(), &json!("same")).unwrap()[19..31].to_vec())
        .collect();
    assert_eq!(nonces.len(), 1000);
}

/// R7: a version-1 header (8-byte key id) is malformed on open, and so is anything that is not a
/// `KF` envelope.
#[test]
fn a_v1_header_is_malformed() {
    let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
    let slot = sample();
    let sealed = keys.seal(&slot, &json!("x")).unwrap();
    let mut v1 = sealed.clone();
    v1[2] = 1;
    assert_eq!(keys.open(&slot, &v1).unwrap_err(), OpenFailure::Malformed);
    assert_eq!(claimed_dek(&v1), None);
    assert_eq!(keys.open(&slot, &sealed[..38]).unwrap_err(), OpenFailure::Malformed);
    assert_eq!(keys.open(&slot, b"enc:v1:abc:def").unwrap_err(), OpenFailure::Malformed);
    assert_eq!(claimed_dek(b"KF\x02abc"), None);
}

/// R8: the DEK id in the header picks the key, never a trial: a value opens under its own DEK
/// after a rotation, and an id with no row is `unknown-key`.
#[test]
fn dek_id_picks_the_key_never_a_trial() {
    let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
    let slot = sample();
    let first = keys.seal(&slot, &json!("one")).unwrap();
    let first_id = claimed_dek(&first).unwrap();
    // Rotate: a new ACTIVE key, the old DECRYPT_ONLY.
    let memory = keys.memory().unwrap().clone();
    let second_id = memory.rotate(Owner::Tenant(slot.tenant), PURPOSE_FIELD).unwrap();
    keys.cache().clear();
    let second = keys.seal(&slot, &json!("two")).unwrap();
    assert_eq!(claimed_dek(&second), Some(second_id));
    assert_ne!(first_id, second_id);
    assert_eq!(*keys.open(&slot, &first).unwrap().expose(), json!("one"));
    assert_eq!(*keys.open(&slot, &second).unwrap().expose(), json!("two"));
    // An id with no row.
    let mut stray = first.clone();
    stray[3..19].copy_from_slice(&DekId::new().bytes());
    assert_eq!(keys.open(&slot, &stray).unwrap_err(), OpenFailure::UnknownKey);
    // A different tenant's keys do not open this one's value.
    let other = Slot {
        tenant: Uuid::from_u128(77),
        ..slot
    };
    assert!(keys.open(&other, &first).is_err());
}

/// R8, R9: a revoked or destroyed DEK does not open and says why; restored, it opens again.
#[test]
fn revoked_and_destroyed_keys_do_not_open() {
    let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
    let slot = sample();
    let sealed = keys.seal(&slot, &json!("x")).unwrap();
    let id = claimed_dek(&sealed).unwrap();
    let memory = keys.memory().unwrap().clone();
    memory.set_state(id, DekState::Revoked);
    keys.cache().clear();
    assert_eq!(keys.open(&slot, &sealed).unwrap_err(), OpenFailure::KeyRevoked);
    memory.set_state(id, DekState::Active);
    keys.cache().clear();
    assert_eq!(*keys.open(&slot, &sealed).unwrap().expose(), json!("x"));
    memory.set_state(id, DekState::Destroyed);
    keys.cache().clear();
    assert_eq!(keys.open(&slot, &sealed).unwrap_err(), OpenFailure::KeyDestroyed);
}

/// R10: a keyless set of keys (no directory) seals nothing and opens nothing, with a stated reason.
#[test]
fn keys_with_no_directory_are_unavailable() {
    let keys = FieldKeys::new([1; 32], Vec::new()).unwrap();
    assert_eq!(keys.seal(&sample(), &json!("x")), Err(SealFailure::KeyUnavailable));
}

/// Annex A's domain table: kn-notify's unsubscribe token key is a domain of the ring's master.
#[test]
fn the_unsubscribe_key_is_a_domain_of_the_master() {
    use aws_lc_rs::hkdf;
    struct Len;
    impl hkdf::KeyType for Len {
        fn len(&self) -> usize {
            32
        }
    }
    let master = [9_u8; 32];
    let ring = FieldKeys::new(master, Vec::new()).unwrap();
    let token = ring.unsubscribe_token_key(ring.current()).unwrap();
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

/// R24: a rewrap moves a value to the owner's `ACTIVE` DEK, under a new nonce.
#[test]
fn rewrap_seals_under_the_active_dek() {
    let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
    let slot = sample();
    let sealed = keys.seal(&slot, &json!("x")).unwrap();
    let memory = keys.memory().unwrap().clone();
    let new = memory.rotate(Owner::Tenant(slot.tenant), PURPOSE_FIELD).unwrap();
    keys.cache().clear();
    let moved = keys.rewrap(&slot, &sealed).unwrap();
    assert_eq!(claimed_dek(&moved), Some(new));
    assert_ne!(moved[19..31], sealed[19..31]);
    assert_eq!(*keys.open(&slot, &moved).unwrap().expose(), json!("x"));
    let other = Slot {
        record: Uuid::from_u128(9),
        ..slot
    };
    assert_eq!(keys.rewrap(&other, &sealed), Err(RewrapFailure::Open(OpenFailure::Tag)));
}

/// R5 of p2/21: no plaintext in a value's `Debug`, in an error or in an envelope.
#[test]
fn debug_and_errors_hold_no_sentinel() {
    let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
    let slot = sample();
    let sealed = keys.seal(&slot, &json!("kn-sentinel")).unwrap();
    assert!(!sealed.windows(11).any(|w| w == b"kn-sentinel"));
    let opened = keys.open(&slot, &sealed).unwrap();
    assert!(!format!("{opened:?}").contains("kn-sentinel"));
    let wrong = Slot {
        storage: StorageTag::Integer,
        ..slot
    };
    assert_eq!(keys.seal(&wrong, &json!("kn-sentinel")), Err(SealFailure::Value));
    assert!(!SealFailure::Value.to_string().contains("kn-sentinel"));
    assert!(!format!("{keys:?}").contains("4242"));
}
