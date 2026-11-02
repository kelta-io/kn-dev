//! The stacks' compose files (spec p1/09a Q8 and §6, spec p1/10): only the test override
//! `compose.test.yaml` allows direct login; `kn` signs `Kn-Assertion` with the dev stack's edge
//! key, a file, and trusts nothing else in either stack; the issuer base sits under a path on the
//! one published port. The test stack's admin gets first access by claim link, the dev stack's
//! by its dev password (spec p1/09b Q9, X10). No database needed.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::path::{Path, PathBuf};

use p256::pkcs8::DecodePrivateKey as _;
use serde_json::Value;

const DIRECT_LOGIN: &str = "KN_IDENTITY_DIRECT_LOGIN_ALLOWED";
const BOOTSTRAP_PASSWORD: &str = "KELTA_BOOTSTRAP_ADMIN_PASSWORD";
const CLAIM_LINK_OUT: &str = "--claim-link-out";
const SIGNING_KEY_FILE: &str = "KN_EDGE_ASSERTION_SIGNING_KEY_FILE";
const SIGNING_KEY: &str = "KN_EDGE_ASSERTION_SIGNING_KEY";
const PUBLIC_KEYS: &str = "KN_ASSERTION_PUBLIC_KEYS";
const ISSUER: &str = "KELTA_AUTH_ISSUER_URI";
const HASH_KEY: &str = "KN_IDENTITY_HASH_KEY";

/// The repo root, where the compose files are.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A compose file of the repo root, its anchors resolved and `<<` merge keys applied.
fn load(name: &str) -> Value {
    let path = root().join(name);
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

/// Spec p1/10 → Assertion: the dev stack's edge signs with a key from a file (a compose secret),
/// a P-256 PKCS#8 key; `kn serve` derives the public half, so neither file sets
/// `KN_ASSERTION_PUBLIC_KEYS`, and the test override sets no key of its own: core and identity
/// trust the edge alone.
#[test]
fn the_edge_signs_with_the_dev_key_file_and_kn_trusts_no_other() {
    let dev = load("compose.yaml");
    let test = load("compose.test.yaml");
    let path = env(&dev, "kn", SIGNING_KEY_FILE);
    let secret = path
        .strip_prefix("/run/secrets/")
        .unwrap_or_else(|| panic!("{SIGNING_KEY_FILE} is not a compose secret: {path}"));
    assert!(
        dev["services"]["kn"]["secrets"]
            .as_array()
            .is_some_and(|s| s.iter().any(|v| v.as_str() == Some(secret))),
        "kn does not mount the secret {secret}"
    );
    let file = dev["secrets"][secret]["file"].as_str().unwrap();
    assert!(
        file.contains("test-only"),
        "the dev key's file name says TEST ONLY: {file}"
    );
    let pem = std::fs::read_to_string(root().join(file)).unwrap();
    p256::SecretKey::from_pkcs8_pem(&pem).expect("a P-256 PKCS#8 private key");

    for (name, file) in [("compose.yaml", &dev), ("compose.test.yaml", &test)] {
        for variable in [PUBLIC_KEYS, SIGNING_KEY] {
            let set = settings_of(file, variable);
            assert!(set.is_empty(), "{name} sets {variable}: {set:?}");
        }
    }
    assert!(settings_of(&test, SIGNING_KEY_FILE).is_empty());
}

/// Clients use one port, `kn`'s (the edge's public listener): the issuer base is on it, under
/// `/auth`, for `kn` and `kn-bootstrap` alike, so core's routes answer on the same origin (spec
/// p1/10 → Matching 1). The test override keeps it and adds no service.
#[test]
fn the_issuer_base_is_under_a_path_on_the_one_published_port() {
    let dev = load("compose.yaml");
    let issuer = env(&dev, "kn", ISSUER);
    assert_eq!(issuer, "http://localhost:${KN_DEV_HTTP_PORT:-8080}/auth");
    assert_eq!(env(&dev, "kn-bootstrap", ISSUER), issuer);
    assert_eq!(
        dev["services"]["kn"]["ports"][0].as_str(),
        Some("127.0.0.1:${KN_DEV_HTTP_PORT:-8080}:8080")
    );

    let test = load("compose.test.yaml");
    assert!(
        settings_of(&test, ISSUER).is_empty(),
        "the test override moves the issuer"
    );
    let mut services: Vec<&String> = test["services"].as_object().unwrap().keys().collect();
    services.sort();
    assert_eq!(services, ["kn", "kn-bootstrap"], "the test override adds a service");
}

/// `kn identity-client-secret` runs in a one-off container of `kn-bootstrap` (CLAUDE.md → Dev
/// stack): it stores the secret's hash with identity's hash key, so `kn-bootstrap` has the key
/// `kn` checks secrets with, and the test override changes neither.
#[test]
fn kn_bootstrap_hashes_with_the_key_kn_checks() {
    let dev = load("compose.yaml");
    let key = env(&dev, "kn", HASH_KEY);
    assert!(!key.is_empty());
    assert_eq!(env(&dev, "kn-bootstrap", HASH_KEY), key);
    assert!(settings_of(&load("compose.test.yaml"), HASH_KEY).is_empty());
}

/// The `command` of a service, as strings (empty when the file does not set one).
/// Spec p1/11 → Serving, X1: the edge in `kn` serves the shell on the stack's one origin. The
/// shell is in the default stack (no profile), unpublished, on the same issuer base as `kn`.
#[test]
fn the_edge_serves_the_shell_on_the_stack_origin() {
    let dev = load("compose.yaml");
    let shell = &dev["services"]["kn-shell"];
    assert!(shell.is_object(), "compose.yaml has no kn-shell service");
    assert!(
        shell.get("profiles").is_none(),
        "kn-shell is in a profile: the default stack skips it"
    );
    assert!(
        shell.get("ports").is_none(),
        "kn-shell is published: only the edge reaches it"
    );
    assert_eq!(env(&dev, "kn-shell", ISSUER), env(&dev, "kn", ISSUER));
    assert_eq!(env(&dev, "kn", "KN_SHELL_URL"), "http://kn-shell:8080");
}

fn command(file: &Value, service: &str) -> Vec<String> {
    file["services"][service]["command"]
        .as_array()
        .map(|items| items.iter().map(|i| i.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default()
}

/// Exactly one first credential per stack (spec p1/09b Q9, X10): the test override runs
/// `kn bootstrap --claim-link-out <path>` with the password variable empty (unset: with a
/// password, bootstrap stores it and writes no link), so the setup step can redeem the link with
/// the suites' password; the dev stack keeps its dev password, changed at the first sign-in, and
/// mints no link.
#[test]
fn the_test_stack_gives_first_access_by_claim_link() {
    let test = load("compose.test.yaml");
    let args = command(&test, "kn-bootstrap");
    assert_eq!(args.first().map(String::as_str), Some("bootstrap"), "{args:?}");
    let flag = args.iter().position(|a| a == CLAIM_LINK_OUT);
    let path = flag.and_then(|i| args.get(i + 1));
    assert!(
        path.is_some_and(|p| p.starts_with('/')),
        "compose.test.yaml's kn-bootstrap runs `bootstrap {CLAIM_LINK_OUT} <absolute path>`: {args:?}"
    );
    assert_eq!(
        env(&test, "kn-bootstrap", BOOTSTRAP_PASSWORD),
        "",
        "compose.test.yaml's kn-bootstrap must unset {BOOTSTRAP_PASSWORD}, or no link is written"
    );
    let elsewhere: Vec<_> = settings_of(&test, BOOTSTRAP_PASSWORD)
        .into_iter()
        .filter(|(path, _)| path != &format!("services.kn-bootstrap.environment.{BOOTSTRAP_PASSWORD}"))
        .collect();
    assert!(
        elsewhere.is_empty(),
        "compose.test.yaml sets {BOOTSTRAP_PASSWORD} elsewhere: {elsewhere:?}"
    );

    let dev = load("compose.yaml");
    assert_eq!(command(&dev, "kn-bootstrap"), vec!["bootstrap".to_owned()]);
    assert!(
        !env(&dev, "kn-bootstrap", BOOTSTRAP_PASSWORD).is_empty(),
        "the dev stack's admin signs in with its dev password"
    );
}
