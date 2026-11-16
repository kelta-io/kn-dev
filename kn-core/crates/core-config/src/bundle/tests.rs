#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::*;

const VECTORS: &str = include_str!("../../../../schemas/config/36-bundle-vectors.json");

fn manifest() -> Value {
    json!({"formatVersion": 1, "name": "crm", "version": "1.0.0", "title": "CRM", "requires": {}})
}

/// kn-protocol's vectors fix the digest and the seed ids.
#[test]
fn vectors_match() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    for vector in vectors["digests"].as_array().unwrap() {
        let bundle = parse(json!({"manifest": vector["manifest"], "seed": vector["seed"]})).unwrap();
        assert_eq!(bundle.digest, vector["digest"], "{}", vector["name"]);
    }
    for vector in vectors["seedIds"].as_array().unwrap() {
        let id = seed_id(
            vector["bundle"].as_str().unwrap(),
            vector["collection"].as_str().unwrap(),
            vector["key"].as_str().unwrap(),
        );
        assert_eq!(id.to_string(), vector["id"]);
    }
    assert_eq!(SEED_NAMESPACE.to_string(), vectors["seedNamespace"]);
}

#[test]
fn manifest_is_closed() {
    let mut extra = manifest();
    extra["extra"] = json!(1);
    assert!(matches!(
        parse(json!({"manifest": extra})),
        Err(BundleError::Payload(_))
    ));
    let mut name = manifest();
    name["name"] = json!("CRM");
    assert!(matches!(parse(json!({"manifest": name})), Err(BundleError::Payload(_))));
    let mut version = manifest();
    version["version"] = json!("1.0");
    assert!(matches!(
        parse(json!({"manifest": version})),
        Err(BundleError::Payload(_))
    ));
    assert!(matches!(
        parse(json!({"manifest": manifest(), "archive": "x"})),
        Err(BundleError::Payload(_))
    ));
    assert!(parse(json!({"manifest": manifest()})).is_ok());
}

#[test]
fn seed_references_must_name_seed_records() {
    let seed = json!([{"collection": "contacts", "key": "jane", "attributes": {},
        "relationships": {"account": {"collection": "accounts", "key": "acme"}}}]);
    let Err(BundleError::Invalid(problems)) = parse(json!({"manifest": manifest(), "seed": seed})) else {
        panic!("a dangling seed reference is refused");
    };
    assert!(problems[0].contains("accounts/acme"));
    let twice =
        json!([{"collection": "a", "key": "x", "attributes": {}}, {"collection": "a", "key": "x", "attributes": {}}]);
    assert!(matches!(
        parse(json!({"manifest": manifest(), "seed": twice})),
        Err(BundleError::Invalid(_))
    ));
    let id = json!([{"collection": "a", "key": "x", "attributes": {"id": "1"}}]);
    assert!(matches!(
        parse(json!({"manifest": manifest(), "seed": id})),
        Err(BundleError::Invalid(_))
    ));
}

#[test]
fn requirements_are_checked() {
    let mut m = manifest();
    m["requires"] = json!({"platform": ">=0.36.0", "bundles": [{"name": "base", "version": "1.2.0"}]});
    let bundle = parse(json!({"manifest": m})).unwrap();
    let mut installs = BTreeMap::new();
    assert!(
        matches!(check_requires(&bundle.manifest, "0.35.9", &installs), Err(BundleError::Unmet(t)) if t.contains("0.35.9"))
    );
    assert!(
        matches!(check_requires(&bundle.manifest, "0.36.0", &installs), Err(BundleError::Unmet(t)) if t.contains("base"))
    );
    installs.insert("bundle:base".to_owned(), "1.1.0".to_owned());
    assert!(check_requires(&bundle.manifest, "0.36.0", &installs).is_err());
    installs.insert("bundle:base".to_owned(), "1.10.0".to_owned());
    assert!(check_requires(&bundle.manifest, "0.36.0", &installs).is_ok());
}

#[test]
fn seeds_insert_after_what_they_reference_and_never_twice() {
    let seed = json!([
        {"collection": "contacts", "key": "jane", "attributes": {},
            "relationships": {"account": {"collection": "accounts", "key": "acme"}}},
        {"collection": "accounts", "key": "acme", "attributes": {"name": "Acme"}},
        {"collection": "accounts", "key": "gone", "attributes": {}},
        {"collection": "accounts", "key": "there", "attributes": {}}
    ]);
    let bundle = parse(json!({"manifest": manifest(), "seed": seed})).unwrap();
    let order = insert_order(&bundle.seed).unwrap();
    let position = |key: &str| order.iter().position(|&i| bundle.seed[i].key == key).unwrap();
    assert!(position("acme") < position("jane"));
    let gone = seed_id("crm", "accounts", "gone");
    let there = seed_id("crm", "accounts", "there");
    let acme = seed_id("crm", "accounts", "acme");
    let present: BTreeSet<_> = [there, acme].into();
    let recorded: BTreeSet<_> = [gone, acme].into();
    let plan = decide_seed("crm", &bundle.seed, &order, &present, &recorded);
    assert_eq!(plan.count(SeedAction::Create), 1);
    assert_eq!(plan.count(SeedAction::Keep), 1);
    assert_eq!(plan.count(SeedAction::KeepDeleted), 1);
    assert_eq!(plan.count(SeedAction::Record), 1);
    let jane = bundle.seed.iter().find(|r| r.key == "jane").unwrap();
    assert_eq!(seed_body("crm", jane)["account"], json!(acme.to_string()));
}

#[test]
fn a_seed_cycle_is_refused() {
    let seed = json!([
        {"collection": "a", "key": "x", "attributes": {}, "relationships": {"other": {"collection": "a", "key": "y"}}},
        {"collection": "a", "key": "y", "attributes": {}, "relationships": {"other": {"collection": "a", "key": "x"}}}
    ]);
    let bundle = parse(json!({"manifest": manifest(), "seed": seed})).unwrap();
    assert!(matches!(insert_order(&bundle.seed), Err(BundleError::Invalid(_))));
}
