#![allow(clippy::unwrap_used)]

use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::*;

const ENC_V1: &str = include_str!("../../tests/vectors/encryption_service.json");
const TENANT: &str = include_str!("../../tests/vectors/field_encryption.json");

fn b64(text: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(text).unwrap()
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// The frozen files, unchanged (spec p2/21 §4).
#[test]
fn vector_files_match_their_sha256() {
    let digest = |text: &str| {
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    assert_eq!(
        digest(ENC_V1),
        "e8f1a0aceb26deb358876d9c63697eb6374d3d07ef67d529cb31f0682329e1ed"
    );
    assert_eq!(
        digest(TENANT),
        "50b68847ffad3664a39fbb1e99eccaa96d3d3dc133130a28f80cd1137d212969"
    );
}

#[test]
fn enc_v1_vectors() {
    let vectors: Value = serde_json::from_str(ENC_V1).unwrap();
    let key = RawKey::new(b64(vectors["key_b64"].as_str().unwrap()).try_into().unwrap());
    for case in vectors["cases"].as_array().unwrap() {
        let plaintext = open_enc_v1(&key, case["stored"].as_str().unwrap()).unwrap();
        assert_eq!(plaintext.expose(), case["plaintext"].as_str().unwrap());
    }
    for case in vectors["java_lenient_inputs"].as_array().unwrap() {
        let plaintext = open_enc_v1(&key, case["stored"].as_str().unwrap()).unwrap();
        assert_eq!(plaintext.expose(), case["java_plaintext"].as_str().unwrap());
    }
    for case in vectors["invalid"].as_array().unwrap() {
        let stored = case["stored"].as_str().unwrap();
        assert!(open_enc_v1(&key, stored).is_err(), "{}", case["why"]);
    }
}

/// Both master lengths, Unicode and empty plaintexts; a wrong tenant and a tamper refused.
#[test]
fn tenant_field_vectors() {
    let vectors: Value = serde_json::from_str(TENANT).unwrap();
    for set in vectors["sets"].as_array().unwrap() {
        let master = b64(set["master_key_b64"].as_str().unwrap());
        for case in set["cases"].as_array().unwrap() {
            let tenant = case["tenant_id"].as_str().unwrap();
            let blob = hex(case["blob_hex"].as_str().unwrap());
            let plaintext = open_tenant_field(&master, tenant, &blob).unwrap();
            assert_eq!(
                plaintext.expose().as_slice(),
                case["plaintext"].as_str().unwrap().as_bytes()
            );
            assert!(open_tenant_field(&master, "another-tenant", &blob).is_err());
            let mut tampered = blob.clone();
            *tampered.last_mut().unwrap() ^= 1;
            assert!(open_tenant_field(&master, tenant, &tampered).is_err());
        }
    }
    assert!(open_tenant_field(b"k", "t", &[0; 5]).is_err());
}

/// R5: a refusal holds nothing, and a key prints nothing.
#[test]
fn diagnostics_hold_no_key_or_plaintext() {
    let vectors: Value = serde_json::from_str(ENC_V1).unwrap();
    let raw = b64(vectors["key_b64"].as_str().unwrap());
    let key = RawKey::new(raw.clone().try_into().unwrap());
    assert_eq!(format!("{key:?}"), "RawKey(<redacted>)");
    let refused = open_enc_v1(&key, "tamper-me").unwrap_err();
    assert_eq!(refused.to_string(), "a legacy value did not open");
    assert_eq!(format!("{refused:?}"), "Refused");
    let opened = open_enc_v1(&key, vectors["cases"][1]["stored"].as_str().unwrap()).unwrap();
    assert_eq!(format!("{opened:?}"), "<redacted>");
}
