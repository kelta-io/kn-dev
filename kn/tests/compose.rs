//! The stacks' compose files (spec p1/09a Q8 and §6): only the test override `compose.test.yaml`
//! allows direct login, and its test edge signs with the key `kn` trusts there and calls `kn`
//! with the dev stack's internal token. No database needed.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::path::Path;

use kn_service::assertion::{AssertionKeys, thumbprint};
use p256::pkcs8::DecodePrivateKey as _;
use serde_json::Value;

const DIRECT_LOGIN: &str = "KN_IDENTITY_DIRECT_LOGIN_ALLOWED";

/// A compose file of the repo root, its anchors resolved and `<<` merge keys applied.
fn load(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_saphyr::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every place `name` is set in `value`, as `(dotted path, value)`: a mapping key, or a
/// `NAME=value` (or bare `NAME`) item of a list-form `environment`.
fn settings(value: &Value, name: &str, path: &str, found: &mut Vec<(String, String)>) {
    let join = |key: &str| {
        if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        }
    };
    match value {
        Value::Object(mapping) => {
            for (key, item) in mapping {
                let here = join(key);
                if key == name {
                    let text = match item {
                        Value::String(text) => text.clone(),
                        // A YAML bool or number, which compose would refuse anyway.
                        other => other.to_string(),
                    };
                    found.push((here.clone(), text));
                }
                settings(item, name, &here, found);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                let here = join(&index.to_string());
                if let Value::String(text) = item {
                    if text == name {
                        found.push((here.clone(), String::new()));
                    } else if let Some(rest) = text.strip_prefix(&format!("{name}=")) {
                        found.push((here.clone(), rest.to_owned()));
                    }
                }
                settings(item, name, &here, found);
            }
        }
        _ => {}
    }
}

fn settings_of(value: &Value, name: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    settings(value, name, "", &mut found);
    found
}

fn env<'a>(file: &'a Value, service: &str, name: &str) -> &'a str {
    file["services"][service]["environment"][name]
        .as_str()
        .unwrap_or_else(|| panic!("services.{service}.environment.{name} is not a string"))
}

#[test]
fn only_the_test_override_allows_direct_login() {
    let dev = settings_of(&load("compose.yaml"), DIRECT_LOGIN);
    assert!(
        dev.is_empty(),
        "compose.yaml, which small installs copy, sets {DIRECT_LOGIN}: {dev:?}"
    );

    let test = settings_of(&load("compose.test.yaml"), DIRECT_LOGIN);
    assert_eq!(
        test,
        vec![(format!("services.kn.environment.{DIRECT_LOGIN}"), "true".to_owned())],
        "compose.test.yaml sets {DIRECT_LOGIN} to \"true\" on kn and nowhere else"
    );
}

#[test]
fn the_test_edge_signs_with_the_key_kn_trusts() {
    let test = load("compose.test.yaml");
    let key = p256::SecretKey::from_pkcs8_pem(env(&test, "test-edge", "TEST_EDGE_SIGNING_KEY")).unwrap();
    let trusted = AssertionKeys::from_pems([env(&test, "kn", "KN_ASSERTION_PUBLIC_KEYS")]).unwrap();
    assert_eq!(trusted.kids(), vec![thumbprint(&key.public_key())]);

    // The dev stack's key is not the test key: only the test override lets the test edge in.
    let dev = load("compose.yaml");
    let dev_keys = AssertionKeys::from_pems([env(&dev, "kn", "KN_ASSERTION_PUBLIC_KEYS")]).unwrap();
    assert!(!dev_keys.kids().contains(&thumbprint(&key.public_key()).as_str()));
}

#[test]
fn the_test_edge_shares_the_stack_values() {
    let dev = load("compose.yaml");
    let test = load("compose.test.yaml");
    assert_eq!(
        env(&test, "test-edge", "KN_INTERNAL_TOKEN"),
        env(&dev, "kn", "KN_INTERNAL_TOKEN")
    );
    let issuer = env(&test, "kn", "KELTA_AUTH_ISSUER_URI");
    assert_eq!(env(&test, "test-edge", "KELTA_AUTH_ISSUER_URI"), issuer);
    assert_eq!(env(&test, "kn-bootstrap", "KELTA_AUTH_ISSUER_URI"), issuer);
    // The issuer base is on the test edge's published port, under a path.
    assert_eq!(issuer, "http://localhost:${KN_TEST_EDGE_PORT:-8090}/auth");
    assert_eq!(
        test["services"]["test-edge"]["ports"][0].as_str(),
        Some("127.0.0.1:${KN_TEST_EDGE_PORT:-8090}:8090")
    );
}
