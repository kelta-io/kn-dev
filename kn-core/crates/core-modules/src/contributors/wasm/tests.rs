#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::installs::grants::CollectionFacts;
use crate::principals::{FieldGrant, ObjectGrant};

fn manifest() -> Value {
    json!({
        "wasmComponents": [
            {"key": "checks", "path": "wasm/checks.wasm", "sha256": "AB".repeat(32),
             "world": "kn:extension/write@1.0.0", "limits": {"fuel": 1_000_000, "memoryMiB": 16}},
            {"key": "rules", "path": "wasm/rules.js", "sha256": "cd".repeat(32),
             "world": "kn:extension/write@1.0.0", "type": "javascript"}
        ],
        "hooks": [
            {"key": "check", "collections": ["accounts"], "events": ["beforeCreate"], "runtime": "wasm",
             "wasm": {"component": "checks"}, "order": 500, "reads": ["contacts"], "writes": ["status"]},
            {"key": "keep", "collections": ["*"], "events": ["beforeDelete"], "runtime": "wasm",
             "wasm": {"component": "rules"}, "failurePolicy": "ignore", "timeoutMs": 500}
        ],
        "validators": [
            {"key": "validate", "runtime": "wasm", "wasm": {"component": "checks"}, "collections": ["accounts"],
             "fields": ["email"], "reads": ["contacts"]}
        ]
    })
}

fn catalog() -> Catalog {
    let mut catalog = Catalog::default();
    for (name, fields) in [
        ("accounts", vec!["status", "email", "name"]),
        ("contacts", vec!["name"]),
    ] {
        catalog.collections.insert(
            name.to_owned(),
            CollectionFacts {
                system: false,
                fields: fields.into_iter().map(str::to_owned).collect(),
                write_permission: Vec::new(),
                writable_by_modules: false,
                agent_writes_directly: false,
            },
        );
    }
    catalog.collections.insert(
        "users".to_owned(),
        CollectionFacts {
            system: true,
            ..CollectionFacts::default()
        },
    );
    catalog
}

fn grants() -> Grants {
    Grants {
        system: Vec::new(),
        objects: vec![
            ObjectGrant {
                collection: "accounts".into(),
                actions: vec![RecordAction::Read, RecordAction::Edit],
            },
            ObjectGrant {
                collection: "contacts".into(),
                actions: vec![RecordAction::Read],
            },
        ],
        fields: Vec::new(),
        ..Grants::default()
    }
}

fn tenant() -> Tenant {
    Tenant {
        max_per_collection: 10,
        user_collections: ["accounts", "contacts"].into_iter().map(str::to_owned).collect(),
        ..Tenant::default()
    }
}

fn codes(planned: &Planned) -> Vec<(&'static str, String)> {
    planned
        .blockers
        .iter()
        .map(|f| (f.code, f.pointer.clone().unwrap_or_default()))
        .collect()
}

#[test]
fn the_manifests_capabilities_are_read_with_their_components() {
    let declared = declared(&manifest());
    assert_eq!(declared.len(), 3);
    let check = &declared[0];
    assert_eq!(
        (check.kind, check.key.as_str(), check.order),
        (BindingKind::Hook, "check", 500)
    );
    assert_eq!((check.spec.fuel, check.spec.memory_mib), (Some(1_000_000), Some(16)));
    assert_eq!(check.spec.world, "kn:extension/write@1.0.0");
    let keep = &declared[1];
    assert_eq!(keep.order, DEFAULT_ORDER);
    assert!(keep.spec.ignore_failure);
    assert_eq!(keep.spec.timeout_ms, Some(500));
    assert_eq!(declared[2].spec.fields, Some(vec!["email".to_owned()]));
    let components = components(&manifest());
    assert_eq!(
        components["checks"].sha256,
        "ab".repeat(32),
        "the digest is read in lower case"
    );
    assert!(components["rules"].javascript);
}

#[test]
fn a_plan_within_the_consent_has_one_entry_per_capability() {
    let planned = plan(&manifest(), &catalog(), &grants(), &tenant());
    assert_eq!(codes(&planned), Vec::<(&str, String)>::new());
    assert_eq!(planned.capabilities.len(), 3);
    let check = &planned.capabilities[0];
    assert_eq!(check["kind"], "hook");
    assert_eq!(check["events"], json!(["beforeCreate"]));
    assert_eq!(check["reads"], json!(["contacts"]));
    assert_eq!(check["writes"], json!(["status"]));
    assert_eq!(check["disclosesReads"], true);
    assert_eq!(planned.capabilities[1]["failurePolicy"], "ignore");
    let validator = &planned.capabilities[2];
    assert_eq!(validator["operations"], json!(["create", "update"]));
    assert_eq!(validator["fields"], json!(["email"]));
}

#[test]
fn declarations_are_bounded_by_the_consent() {
    // A system collection never binds.
    let mut system = manifest();
    system["hooks"][0]["collections"] = json!(["users"]);
    assert!(
        codes(&plan(&system, &catalog(), &grants(), &tenant()))
            .contains(&(DECLARATION_INVALID, "/hooks/0/collections/0".to_owned()))
    );

    // A collection the principal cannot read: bound, or in `reads`.
    let mut unreadable = grants();
    unreadable.objects.pop();
    let found = codes(&plan(&manifest(), &catalog(), &unreadable, &tenant()));
    assert!(found.contains(&(DECLARATION_INVALID, "/hooks/0/reads/0".to_owned())));
    assert!(found.contains(&(DECLARATION_INVALID, "/validators/0/reads/0".to_owned())));

    // A validator's field the principal cannot read.
    let mut hidden = grants();
    hidden.fields.push(FieldGrant {
        collection: "accounts".into(),
        field: "email".into(),
        visibility: Visibility::Hidden,
    });
    assert!(
        codes(&plan(&manifest(), &catalog(), &hidden, &tenant()))
            .contains(&(DECLARATION_INVALID, "/validators/0/fields/0".to_owned()))
    );

    // A `writes` field the principal cannot write: no edit, or a restricted field.
    let mut read_only = grants();
    read_only.fields.push(FieldGrant {
        collection: "accounts".into(),
        field: "status".into(),
        visibility: Visibility::ReadOnly,
    });
    assert!(
        codes(&plan(&manifest(), &catalog(), &read_only, &tenant()))
            .contains(&(DECLARATION_INVALID, "/hooks/0/writes/0".to_owned()))
    );
    let mut no_edit = grants();
    no_edit.objects[0].actions = vec![RecordAction::Read];
    assert!(
        codes(&plan(&manifest(), &catalog(), &no_edit, &tenant()))
            .contains(&(DECLARATION_INVALID, "/hooks/0/writes/0".to_owned()))
    );

    // A field the collection lacks.
    let mut missing = manifest();
    missing["hooks"][0]["writes"] = json!(["nope"]);
    assert!(
        codes(&plan(&missing, &catalog(), &grants(), &tenant()))
            .contains(&(DECLARATION_INVALID, "/hooks/0/writes/0".to_owned()))
    );
}

#[test]
fn the_capability_limit_counts_every_install_and_star() {
    // accounts: check + validate + this manifest's `*` hook = 3; another install binds 1 to it
    // and 1 to `*`: 5.
    let mut crowded = tenant();
    crowded.bound.insert("accounts".to_owned(), 1);
    crowded.bound.insert(EVERY_COLLECTION.to_owned(), 1);
    crowded.max_per_collection = 5;
    assert!(codes(&plan(&manifest(), &catalog(), &grants(), &crowded)).is_empty());
    crowded.max_per_collection = 4;
    let planned = plan(&manifest(), &catalog(), &grants(), &crowded);
    let limits: Vec<_> = planned.blockers.iter().filter(|f| f.code == CAPABILITY_LIMIT).collect();
    assert_eq!(limits.len(), 1);
    assert_eq!(limits[0].meta.as_ref().unwrap()["collection"], "accounts");
    // A `*` hook past the limit on a collection this manifest does not name.
    crowded.bound.insert("contacts".to_owned(), 3);
    let planned = plan(&manifest(), &catalog(), &grants(), &crowded);
    let named: Vec<&str> = planned
        .blockers
        .iter()
        .filter(|f| f.code == CAPABILITY_LIMIT)
        .map(|f| f.meta.as_ref().unwrap()["collection"].as_str().unwrap())
        .collect();
    assert_eq!(named, ["accounts", "contacts"]);
}

#[test]
fn an_http_capability_is_not_a_binding() {
    let manifest = json!({"hooks": [{"key": "h", "collections": ["accounts"], "runtime": "http"}]});
    assert!(declared(&manifest).is_empty());
    assert!(named_collections(&manifest).is_empty());
}
