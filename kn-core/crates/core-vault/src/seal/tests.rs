#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use serde_json::{Value, json};

use core_protection::DekId;

use super::*;

const VECTORS: &str = include_str!("../../../../schemas/vault/envelope-vectors.json");

fn load() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn dek_of(file: &Value, id: &str) -> ([u8; 32], DekId) {
    let dek = file["deks"].as_array().unwrap().iter().find(|d| d["id"] == id).unwrap();
    (
        hex(dek["key"].as_str().unwrap()).try_into().unwrap(),
        DekId(id.parse().unwrap()),
    )
}

/// Keys holding exactly the DEK `id` of the vector's owner as the active vault key.
fn keys_for(file: &Value, vector: &Value) -> FieldKeys {
    let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
    let (key, id) = dek_of(file, vector["dekId"].as_str().unwrap());
    keys.install_dek(scope(vector).owner(), core_protection::PURPOSE_VAULT, id, key);
    keys
}

/// Keys holding every DEK of the file, each under its owner.
fn all_keys(file: &Value) -> FieldKeys {
    let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
    for dek in file["deks"].as_array().unwrap() {
        let owner = match dek["owner"].as_str().unwrap() {
            "platform" => core_protection::Owner::Platform,
            tenant => core_protection::Owner::Tenant(tenant.parse().unwrap()),
        };
        keys.install_dek(
            owner,
            core_protection::PURPOSE_VAULT,
            DekId(dek["id"].as_str().unwrap().parse().unwrap()),
            hex(dek["key"].as_str().unwrap()).try_into().unwrap(),
        );
    }
    keys
}

fn binding(vector: &Value) -> BTreeMap<String, String> {
    vector["binding"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
        .collect()
}

fn scope(vector: &Value) -> VaultScope {
    match vector["scope"].as_str().unwrap() {
        "tenant" => VaultScope::Tenant(vector["tenantId"].as_str().unwrap().parse().unwrap()),
        _ => VaultScope::Platform,
    }
}

fn slot(vector: &Value) -> (VaultScope, Uuid, String, BindingDigest) {
    (
        scope(vector),
        vector["credentialId"].as_str().unwrap().parse().unwrap(),
        vector["credentialType"].as_str().unwrap().to_owned(),
        BindingDigest::of(&binding(vector)),
    )
}

/// Spec p3/05 C5 (kn-protocol `schemas/vault/envelope-vectors.json`): the binding's RFC 8785
/// form and digest, the plaintext, the AAD and the envelope of every positive vector, each
/// opening back; and every negative vector's outcome.
#[tokio::test]
async fn vectors() {
    let file = load();
    for vector in file["vectors"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let keys = keys_for(&file, vector);
        let (scope, credential, credential_type, digest) = slot(vector);
        let bound: Map<String, Value> = binding(vector)
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        assert_eq!(
            jcs(&Value::Object(bound)).unwrap(),
            vector["bindingJcs"].as_str().unwrap(),
            "{name}"
        );
        assert_eq!(
            digest.0.to_vec(),
            hex(vector["bindingDigest"].as_str().unwrap()),
            "{name}"
        );
        let slot = Slot {
            scope,
            credential,
            credential_type: &credential_type,
            binding: digest,
        };
        let secret = Secret::new(vector["secret"].clone());
        assert_eq!(
            encode(&secret, MAX_PLAINTEXT).unwrap().expose().as_slice(),
            vector["plaintext"].as_str().unwrap().as_bytes(),
            "{name}"
        );
        assert_eq!(
            slot.aad(DekId(vector["dekId"].as_str().unwrap().parse().unwrap()))
                .unwrap(),
            hex(vector["aad"].as_str().unwrap()),
            "{name}"
        );
        let nonce: [u8; 12] = hex(vector["nonce"].as_str().unwrap()).try_into().unwrap();
        let sealed = seal_with_nonce(&keys, &slot, &secret, nonce).unwrap();
        assert_eq!(sealed.envelope, hex(vector["envelope"].as_str().unwrap()), "{name}");
        assert_eq!(sealed.dek.to_string(), vector["dekId"].as_str().unwrap(), "{name}");
        assert_eq!(claimed_dek(&sealed.envelope), Some(sealed.dek));
        let opened = open(&keys, &slot, &sealed.envelope).await.unwrap();
        assert_eq!(opened.expose(), &vector["secret"], "{name}");
    }
    let keys = all_keys(&file);
    for vector in file["negative"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let (scope, credential, credential_type, binding) = slot(vector);
        let slot = Slot {
            scope,
            credential,
            credential_type: &credential_type,
            binding,
        };
        let failure = open(&keys, &slot, &hex(vector["envelope"].as_str().unwrap()))
            .await
            .err();
        assert_eq!(failure.map(OpenFailure::reason), vector["outcome"].as_str(), "{name}");
    }
}

fn github() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("apiBaseUrl".to_owned(), "https://api.github.com".to_owned()),
        ("repository".to_owned(), "example/config".to_owned()),
    ])
}

const TENANT: Uuid = Uuid::from_u128(0x7d3c_3a5e_1f2b_4c6d_8e9f_0a1b_2c3d_4e5f);
const CREDENTIAL: Uuid = Uuid::from_u128(0xc1);

/// Spec p3/05 C5: an envelope opens only in its own slot: not as another credential, another
/// tenant, a platform row (or a platform envelope as a tenant row), or another type.
#[tokio::test]
async fn a_copied_envelope_fails_to_open() {
    let keys = FieldKeys::ephemeral([3; 32], Vec::new()).unwrap();
    let binding = BindingDigest::of(&github());
    let home = Slot {
        scope: VaultScope::Tenant(TENANT),
        credential: CREDENTIAL,
        credential_type: "github-token",
        binding,
    };
    let secret = Secret::new(json!({"token": "canary-token"}));
    let sealed = seal(&keys, &home, &secret, 16384).await.unwrap();
    assert_eq!(
        open(&keys, &home, &sealed.envelope).await.unwrap().expose(),
        secret.expose()
    );
    let elsewhere = [
        Slot {
            credential: Uuid::from_u128(0xc2),
            ..home
        },
        Slot {
            scope: VaultScope::Tenant(Uuid::from_u128(2)),
            ..home
        },
        Slot {
            scope: VaultScope::Platform,
            ..home
        },
        Slot {
            credential_type: "smtp-login",
            ..home
        },
    ];
    // Another credential or type: the AEAD refuses (`tag`). Another tenant or the platform: that
    // owner holds no DEK with this id (`unknown-key`).
    let expected = [
        OpenFailure::Tag,
        OpenFailure::UnknownKey,
        OpenFailure::UnknownKey,
        OpenFailure::Tag,
    ];
    for (slot, expected) in elsewhere.into_iter().zip(expected) {
        assert_eq!(
            open(&keys, &slot, &sealed.envelope).await.err(),
            Some(expected),
            "{slot:?}"
        );
    }
    let platform = Slot {
        scope: VaultScope::Platform,
        ..home
    };
    let sealed = seal(&keys, &platform, &secret, 16384).await.unwrap();
    assert_eq!(
        open(&keys, &home, &sealed.envelope).await.err(),
        Some(OpenFailure::UnknownKey)
    );
    assert!(open(&keys, &platform, &sealed.envelope).await.is_ok());
    // No error and no debug form holds the secret.
    assert!(!format!("{sealed:?} {secret:?}").contains("canary-token"));
}

/// Spec p3/05 C5, C7: a secret sealed under one destination does not open under another, and a
/// normalized spelling of the same destination is the same binding.
#[tokio::test]
async fn a_changed_binding_fails_to_open() {
    let keys = FieldKeys::ephemeral([3; 32], Vec::new()).unwrap();
    let home = Slot {
        scope: VaultScope::Tenant(TENANT),
        credential: CREDENTIAL,
        credential_type: "github-token",
        binding: BindingDigest::of(&github()),
    };
    let secret = Secret::new(json!({"token": "canary-token"}));
    let sealed = seal(&keys, &home, &secret, 16384).await.unwrap();
    for (name, value) in [
        ("repository", "example/elsewhere"),
        ("apiBaseUrl", "https://evil.example.com"),
    ] {
        let mut moved = github();
        moved.insert(name.to_owned(), value.to_owned());
        let slot = Slot {
            binding: BindingDigest::of(&moved),
            ..home
        };
        assert_eq!(
            open(&keys, &slot, &sealed.envelope).await.err(),
            Some(OpenFailure::Tag),
            "{name}"
        );
    }
    let mut respelled = github();
    respelled.insert(
        "apiBaseUrl".to_owned(),
        Normalization::Uri.apply("https://API.GitHub.com:443/").unwrap(),
    );
    let slot = Slot {
        binding: BindingDigest::of(&respelled),
        ..home
    };
    assert!(open(&keys, &slot, &sealed.envelope).await.is_ok());
}

/// Spec p3/05 C7 (the vectors' `normalization` list): hostname case and trailing dot, URL
/// default port and trailing slash, any other property exact.
#[tokio::test]
async fn normalization_vectors() {
    let file = load();
    for case in file["normalization"].as_array().unwrap() {
        let format = case["format"].as_str().unwrap();
        let input = case["input"].as_str().unwrap();
        let normalization = Normalization::of_format(Some(format));
        assert_eq!(
            normalization.apply(input).as_deref(),
            case["output"].as_str(),
            "{format} {input}"
        );
        // Normalizing is idempotent.
        let once = normalization.apply(input).unwrap();
        assert_eq!(normalization.apply(&once).unwrap(), once, "{format} {input}");
    }
    assert_eq!(Normalization::Uri.apply("not a url"), None);
}

/// Spec p3/05 C22: a secret over `vault.secret.max-bytes` (in its RFC 8785 form) is refused, and
/// codec 1 takes only an object of strings.
#[tokio::test]
async fn the_codec_takes_an_object_of_strings_within_the_limit() {
    let keys = FieldKeys::ephemeral([3; 32], Vec::new()).unwrap();
    let slot = Slot {
        scope: VaultScope::Platform,
        credential: CREDENTIAL,
        credential_type: "smtp-login",
        binding: BindingDigest::of(&BTreeMap::new()),
    };
    let long = Secret::new(json!({"password": "x".repeat(300)}));
    assert_eq!(seal(&keys, &slot, &long, 256).await.err(), Some(SealError::TooLarge));
    assert!(seal(&keys, &slot, &long, 16384).await.is_ok());
    for refused in [json!("text"), json!({"password": 1}), json!(["a"])] {
        assert_eq!(
            seal(&keys, &slot, &Secret::new(refused), 16384).await.err(),
            Some(SealError::NotAnObject)
        );
    }
}

/// RFC 8785: members sorted by UTF-16 code units (an astral character sorts below U+E000),
/// lowercase `\u` escapes, no whitespace.
#[tokio::test]
async fn jcs_follows_rfc_8785() {
    let value = json!({"b": "\u{1f}", "a": [1, true, null], "\u{e000}": "x", "\u{1f511}": "y"});
    assert_eq!(
        jcs(&value).unwrap(),
        "{\"a\":[1,true,null],\"b\":\"\\u001f\",\"\u{1f511}\":\"y\",\"\u{e000}\":\"x\"}"
    );
    assert_eq!(jcs(&json!(1.5)), None);
}
