#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::Value;

use super::*;
use crate::keys::parse_key;

const VECTORS: &str = include_str!("../../../../schemas/vault/envelope-vectors.json");

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn masters(vectors: &Value) -> ([u8; 32], [u8; 32]) {
    let master = |name: &str| parse_key(vectors["masters"][name].as_str().unwrap()).unwrap();
    (master("current"), master("previous"))
}

fn scope_of(vector: &Value) -> VaultScope {
    match vector["scope"].as_str().unwrap() {
        "tenant" => VaultScope::Tenant(vector["tenantId"].as_str().unwrap().parse().unwrap()),
        _ => VaultScope::Platform,
    }
}

/// Spec p3/05 C5: the vault key and the key id of every published vector (kn-protocol
/// `schemas/vault/envelope-vectors.json`).
#[test]
fn vault_keys_match_the_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let (current, previous) = masters(&vectors);
    let ring = FieldKeys::new(current, vec![previous]).unwrap();
    for vector in vectors["vectors"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let master = if vector["master"] == "current" {
            current
        } else {
            previous
        };
        let kid = KeyId::of(&master);
        assert_eq!(kid.to_string(), vector["kid"].as_str().unwrap(), "{name}");
        let key = vault_key_bytes(&ring, kid, scope_of(vector)).unwrap();
        assert_eq!(key.expose().to_vec(), hex(vector["key"].as_str().unwrap()), "{name}");
    }
}

/// Spec p3/05 C5: the AEAD of each vector seals its plaintext under its nonce and AAD to the
/// envelope's ciphertext and tag, and opens it back.
#[test]
fn the_aead_matches_the_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let (current, previous) = masters(&vectors);
    for vector in vectors["vectors"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        // A previous-key vector seals under a ring whose current key is that master.
        let ring = if vector["master"] == "current" {
            FieldKeys::new(current, vec![previous]).unwrap()
        } else {
            FieldKeys::new(previous, vec![current]).unwrap()
        };
        let aad = hex(vector["aad"].as_str().unwrap());
        let nonce: [u8; 12] = hex(vector["nonce"].as_str().unwrap()).try_into().unwrap();
        let plaintext = vector["plaintext"].as_str().unwrap().as_bytes();
        let scope = scope_of(vector);
        let sealed = ring
            .vault_seal_with_nonce(scope, |_| aad.clone(), plaintext, nonce)
            .unwrap();
        let envelope = hex(vector["envelope"].as_str().unwrap());
        assert_eq!(sealed.sealed, envelope[23..].to_vec(), "{name}");
        let opened = ring
            .vault_open(scope, sealed.kid, &nonce, &aad, &sealed.sealed)
            .unwrap();
        assert_eq!(opened.expose().as_slice(), plaintext, "{name}");
    }
}

/// Spec p3/05 C5: a tenant's key opens nothing of another tenant or of the platform, and a key
/// id outside the ring is named as such.
#[test]
fn a_scope_opens_only_its_own_rows() {
    let ring = FieldKeys::new([7; 32], Vec::new()).unwrap();
    let a = VaultScope::Tenant(Uuid::from_u128(1));
    let b = VaultScope::Tenant(Uuid::from_u128(2));
    let sealed = ring.vault_seal(a, |_| b"aad".to_vec(), b"secret").unwrap();
    assert!(
        ring.vault_open(a, sealed.kid, &sealed.nonce, b"aad", &sealed.sealed)
            .is_ok()
    );
    for other in [b, VaultScope::Platform] {
        assert_eq!(
            ring.vault_open(other, sealed.kid, &sealed.nonce, b"aad", &sealed.sealed)
                .err(),
            Some(OpenFailure::Tag)
        );
    }
    assert_eq!(
        ring.vault_open(a, sealed.kid, &sealed.nonce, b"other", &sealed.sealed)
            .err(),
        Some(OpenFailure::Tag)
    );
    let elsewhere = KeyId::of(&[9; 32]);
    assert_eq!(
        ring.vault_open(a, elsewhere, &sealed.nonce, b"aad", &sealed.sealed)
            .err(),
        Some(OpenFailure::UnknownKey)
    );
}

/// Spec p3/05 C4: every seal draws a fresh nonce, so one secret sealed twice differs.
#[test]
fn every_seal_has_a_fresh_nonce() {
    let ring = FieldKeys::new([7; 32], Vec::new()).unwrap();
    let one = ring.vault_seal(VaultScope::Platform, |_| Vec::new(), b"x").unwrap();
    let two = ring.vault_seal(VaultScope::Platform, |_| Vec::new(), b"x").unwrap();
    assert_ne!(one.nonce, two.nonce);
    assert_ne!(one.sealed, two.sealed);
}
